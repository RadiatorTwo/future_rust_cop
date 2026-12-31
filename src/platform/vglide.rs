//! Glide's GPU side on the Vulkan renderer (PLAN-RTX.md step 6, `vkr.rs`): what `glide.rs`'s
//! `GlBack` does with OpenGL. The target (RGBA8, RGBA16F with tone mapping) drawn into, with
//! MSAA a multisampled one resolved at grBufferSwap; with the depth wanted the G-buffer
//! attachment (RG32F: depth, mask) and the depth buffer (D32F). The textures in two arrays
//! (rgb and coverage, the alpha) with mipmaps made by blits of the layers downloaded into;
//! the replacements in a third. Batches go into a vertex ring per picture in flight; one
//! pipeline per blending, depth and attachment state, made when first needed; the rest of a
//! batch's state as push constants. Vulkan's y points down: the target's first row is its top.

use super::glide::{Draw, HD_LAYERS, LAYERS, LEVELS, VERTEX};
use super::vkr::{Attachments, Buf, Img, Trash, Vkr, err, graphics_pipeline};
use ash::vk;
use std::collections::HashMap;

const VERT: &[u8] = include_bytes!("../../shaders/glide_vert.spv");
const FRAG: &[u8] = include_bytes!("../../shaders/glide_frag.spv");
const SHADOW_VERT: &[u8] = include_bytes!("../../shaders/shadow_vert.spv");
const SHADOW_FRAG: &[u8] = include_bytes!("../../shaders/shadow_frag.spv");

/// The sun's shadow a view gets in `Gpu::ao` (as `ao::Sun` for OpenGL).
pub enum Sun {
    None,
    /// screen-space: toward the sun in view space (y up, as GL's)
    Ray([f32; 3]),
    /// the view's shadow map, drawn by `Gpu::shadow_map`
    Map(super::shadows::Fit),
    /// traced by rays (`Gpu::sun_rays` ran for the view): toward the sun in view space (y up, as
    /// GL's), and whether the rays' image holds the AO too (`ao::traced`)
    Traced([f32; 3], bool),
}

/// Bytes of a batch's push constants (`shaders/glide.*`).
const PUSH: u32 = 96;

/// The z of depth 1 given to DLSS (depth = `DLSS_NEAR` / z, inverted: 0 far, 1 at the near plane).
const DLSS_NEAR: f32 = 8.0;
/// What DLSS's images are made for: Streamline is told, and reads and writes them as it likes.
const DLSS_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::STORAGE.as_raw()
        | vk::ImageUsageFlags::SAMPLED.as_raw()
        | vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw()
        | vk::ImageUsageFlags::TRANSFER_SRC.as_raw()
        | vk::ImageUsageFlags::TRANSFER_DST.as_raw(),
);

/// The vertex ring of a picture in flight.
const RING: u64 = 16 << 20;

/// What a pipeline is made for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    /// GL's blend factors, None: off
    blend: Option<(u32, u32)>,
    /// the depth attachment's writes (`Draw::gmode`); None without the attachment
    gmode: Option<i32>,
    /// the depth buffer: 0 none (or not attached), 1 tested, 2 the depth pass (written, no colour)
    depth: u8,
    points: bool,
    samples: u32,
    hdr: bool,
    attached: bool,
}

/// The target and what is drawn with it.
struct Target {
    w: u32,
    h: u32,
    hdr: bool,
    samples: u32,
    /// the picture shown (resolved into with MSAA)
    colour: Img,
    /// with MSAA: the picture drawn into
    ms: Option<Img>,
    /// the depth attachment and the depth buffer, when the depth is wanted
    gbuf: Option<(Img, Img)>,
}

pub struct Gpu {
    set_layout: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    pipelines: HashMap<Key, vk::Pipeline>,
    array: Img,
    alpha: Img,
    /// replacements (`hd.rs`), or a 1x1 stand-in
    hd: Img,
    hd_scale: u32,
    /// layers downloaded into since their mipmaps were made (bit per layer)
    stale: u64,
    hd_stale: u64,
    sampler: vk::Sampler,
    aniso: f32,
    ring: [Buf; 2],
    /// the picture the ring's offset is for, and the offset
    ring_at: (u64, u64),
    target: Option<Target>,
    /// the post passes (`vpost.rs`)
    post: super::vpost::Post,
    /// the AO's images: the half-resolution values (two, for the blur) and the quarter-size
    /// nearest depth
    ao: Option<([Img; 2], Img)>,
    /// the dynamic lights of the view (`lights`): places and reach, colours
    light_tex: Option<Img>,
    /// the sun's shadow map (`shadow_map`): the casters' layout and pipeline, the depth image
    /// (1x1 until the first map: the passes' binding always has an image) and the sampler
    /// that compares
    smap_layout: vk::PipelineLayout,
    smap_pipeline: vk::Pipeline,
    smap: Img,
    smap_sampler: vk::Sampler,
    /// the rays (`sun_rays`): the scene's acceleration structures and shaders, made at the first
    /// view traced
    rt: Option<super::raytrace::Rt>,
    /// the rays' image, as large as the target: R the view's depth, G and B what the rays found
    rays: Option<Img>,
    /// the picture whose views were traced last, and how many of them
    rays_at: (u64, usize),
    /// bloom's levels (`bloom`), the half-resolution one first
    bloom: Vec<Img>,
    /// the motion vectors (`motion`: RG16F, the target's size), what they need from the last
    /// picture, and for `FCOP_GBUFFER=reproject` the last picture itself
    motion: Option<Img>,
    motion_kept: super::motion::Kept,
    motion_last: Option<Img>,
    /// DLSS's images, all the target's size (`dlss`): the picture in (RGBA16F), its depth (R32F,
    /// `DLSS_NEAR` / z), the picture out (RGBA16F)
    dlss: Option<[Img; 3]>,
    /// the heat shimmer's sources (`heat`), and its clock
    heat_tex: Option<Img>,
    heat_start: std::time::Instant,
    /// lit smoke: the lights the batches' fragment shader reads (places and reach, colours), and
    /// what is in it
    smoke_tex: Img,
    smoke_now: Vec<f32>,
}

/// GL's blend factor as Vulkan's.
fn factor(f: u32) -> vk::BlendFactor {
    match f {
        glow::ZERO => vk::BlendFactor::ZERO,
        glow::SRC_COLOR => vk::BlendFactor::SRC_COLOR,
        glow::ONE_MINUS_SRC_COLOR => vk::BlendFactor::ONE_MINUS_SRC_COLOR,
        glow::DST_COLOR => vk::BlendFactor::DST_COLOR,
        glow::ONE_MINUS_DST_COLOR => vk::BlendFactor::ONE_MINUS_DST_COLOR,
        glow::SRC_ALPHA => vk::BlendFactor::SRC_ALPHA,
        glow::ONE_MINUS_SRC_ALPHA => vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
        glow::DST_ALPHA => vk::BlendFactor::DST_ALPHA,
        glow::ONE_MINUS_DST_ALPHA => vk::BlendFactor::ONE_MINUS_DST_ALPHA,
        _ => vk::BlendFactor::ONE,
    }
}

fn colour_format(hdr: bool) -> vk::Format {
    if hdr { vk::Format::R16G16B16A16_SFLOAT } else { vk::Format::R8G8B8A8_UNORM }
}

const GBUF: vk::Format = vk::Format::R32G32_SFLOAT;
const DEPTH: vk::Format = vk::Format::D32_SFLOAT;
/// The shadow map's image: drawn into, then looked up.
const SMAP_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT.as_raw() | vk::ImageUsageFlags::SAMPLED.as_raw());
/// Bytes of the casters' push constants (shaders/shadow.vert).
const SMAP_PUSH: u32 = 88;

impl Gpu {
    pub fn open(v: &mut Vkr) -> Result<Gpu, String> {
        // "Ray Traced" shadows: on a device with ray queries (else the shadow map)
        super::shadows::set_rays_ready(v.ray_query);
        unsafe {
            let d = &v.device;
            let bindings: Vec<_> = (0..4)
                .map(|b| {
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(b)
                        .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::FRAGMENT)
                })
                .collect();
            let set_layout = d
                .create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR).bindings(&bindings), None)
                .map_err(err("descriptor set layout"))?;
            let ranges = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT).size(PUSH)];
            let sets = [set_layout];
            let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&sets).push_constant_ranges(&ranges), None).map_err(err("pipeline layout"))?;
            let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC;
            let one = vk::SampleCountFlags::TYPE_1;
            let array = v.image(256, 256, vk::Format::R8G8B8A8_UNORM, usage, LEVELS as u32, LAYERS, one, true)?;
            let alpha = v.image(256, 256, vk::Format::R8G8_UNORM, usage, LEVELS as u32, LAYERS, one, true)?;
            let hd_scale = super::hd::scale();
            let hd = match hd_scale {
                0 => v.image(1, 1, vk::Format::R8G8B8A8_UNORM, usage, 1, 1, one, true)?,
                k => v.image(256 * k, 256 * k, vk::Format::R8G8B8A8_UNORM, usage, LEVELS as u32 + k.trailing_zeros(), HD_LAYERS, one, true)?,
            };
            // all empty to start with
            for img in [&array, &alpha, &hd] {
                v.transition(img, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
                let cmd = v.cmd();
                let range = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(img.levels).layer_count(img.layers);
                v.device.cmd_clear_color_image(cmd, img.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &vk::ClearColorValue { float32: [0.0; 4] }, &[range]);
                v.transition(img, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            }
            let ring = [v.buffer(RING, vk::BufferUsageFlags::VERTEX_BUFFER, true)?, v.buffer(RING, vk::BufferUsageFlags::VERTEX_BUFFER, true)?];
            let sampler = sampler(v, 1.0)?;
            // the shadow map: the casters' vertices with the texture arrays, only the depth written
            let ranges = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::VERTEX).size(SMAP_PUSH)];
            let smap_layout = v.device.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&sets).push_constant_ranges(&ranges), None).map_err(err("pipeline layout"))?;
            let ds = vk::PipelineDepthStencilStateCreateInfo::default().depth_test_enable(true).depth_write_enable(true).depth_compare_op(vk::CompareOp::LESS);
            let (vb, attrs) = vertex_input();
            // (the caster's shader takes no colour and no effect)
            let attrs: Vec<_> = attrs.into_iter().filter(|a| a.location != 1 && a.location != 7).collect();
            let smap_pipeline = graphics_pipeline(&v.device, smap_layout, SHADOW_VERT, SHADOW_FRAG, &vb, &attrs, vk::PrimitiveTopology::TRIANGLE_LIST, &[], &[], DEPTH, one, Some(ds))?;
            let smap = v.image(1, 1, DEPTH, SMAP_USAGE, 1, 1, one, false)?;
            v.transition(&smap, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            let smap_sampler = v
                .device
                .create_sampler(
                    &vk::SamplerCreateInfo::default()
                        .mag_filter(vk::Filter::LINEAR)
                        .min_filter(vk::Filter::LINEAR)
                        .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                        .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                        .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                        .compare_enable(true)
                        .compare_op(vk::CompareOp::LESS_OR_EQUAL)
                        .max_lod(0.25),
                    None,
                )
                .map_err(err("sampler"))?;
            Ok(Gpu {
                set_layout,
                layout,
                pipelines: HashMap::new(),
                array,
                alpha,
                hd,
                hd_scale,
                stale: 0,
                hd_stale: 0,
                sampler,
                aniso: 1.0,
                ring,
                ring_at: (u64::MAX, 0),
                target: None,
                post: super::vpost::Post::new(v)?,
                ao: None,
                light_tex: None,
                smap_layout,
                smap_pipeline,
                smap,
                smap_sampler,
                rt: None,
                rays: None,
                rays_at: (u64::MAX, 0),
                bloom: Vec::new(),
                motion: None,
                motion_kept: Default::default(),
                motion_last: None,
                dlss: None,
                heat_tex: None,
                heat_start: std::time::Instant::now(),
                smoke_tex: v.image(32, 2, vk::Format::R32G32B32A32_SFLOAT, vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST, 1, 1, vk::SampleCountFlags::TYPE_1, false)?,
                smoke_now: Vec::new(),
            })
        }
    }

    pub fn has_depth(&self) -> bool {
        self.target.as_ref().is_some_and(|t| t.gbuf.is_some())
    }

    pub fn has_hd(&self) -> bool {
        self.hd_scale != 0
    }

    /// The target at w x h, its format, samples and depth as wanted (made anew when one changed).
    pub fn resize(&mut self, v: &mut Vkr, (w, h): (u32, u32), hdr: bool, samples: u32, depth: bool) -> Result<(), String> {
        // the most samples the device has for every attachment, at most those wanted
        let l = &v.limits;
        let can = l.framebuffer_color_sample_counts & l.framebuffer_depth_sample_counts;
        let samples = [8u32, 4, 2, 1].into_iter().find(|&n| n <= samples && can.contains(vk::SampleCountFlags::from_raw(n))).unwrap_or(1);
        if let Some(t) = &self.target {
            if (t.w, t.h, t.hdr, t.samples, t.gbuf.is_some()) == (w, h, hdr, samples, depth) {
                return Ok(());
            }
        }
        v.end_rendering();
        if let Some(t) = self.target.take() {
            v.trash(Trash::Img(t.colour));
            if let Some(m) = t.ms {
                v.trash(Trash::Img(m));
            }
            if let Some((g, z)) = t.gbuf {
                v.trash(Trash::Img(g));
                v.trash(Trash::Img(z));
            }
        }
        let one = vk::SampleCountFlags::TYPE_1;
        let n = vk::SampleCountFlags::from_raw(samples);
        let attach = vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC;
        let colour = v.image(w, h, colour_format(hdr), attach | vk::ImageUsageFlags::SAMPLED, 1, 1, one, false)?;
        let ms = if samples > 1 { Some(v.image(w, h, colour_format(hdr), attach, 1, 1, n, false)?) } else { None };
        let gbuf = if depth {
            let g = v.image(w, h, GBUF, attach | vk::ImageUsageFlags::SAMPLED, 1, 1, n, false)?;
            let z = v.image(w, h, DEPTH, vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::SAMPLED, 1, 1, n, false)?;
            Some((g, z))
        } else {
            None
        };
        let t = Target { w, h, hdr, samples, colour, ms, gbuf };
        // black, and the depth emptied
        for img in [Some(&t.colour), t.ms.as_ref()].into_iter().flatten() {
            clear_colour(v, img, [0.0, 0.0, 0.0, 1.0]);
        }
        clear_depth(v, &t);
        // shown until the first picture of its own
        v.transition(&t.colour, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        v.show_scene(t.colour.view, w, h, 1.0);
        self.target = Some(t);
        Ok(())
    }

    /// Rows of a texture layer: rgb premultiplied by coverage and the coverage, and the alpha.
    #[allow(clippy::too_many_arguments)]
    pub fn upload(&mut self, v: &mut Vkr, layer: u32, r0: u32, w: u32, rows: u32, rgb: &[u8], alpha: &[u8]) {
        for (img, px) in [(&self.array, rgb), (&self.alpha, alpha)] {
            if let Err(e) = v.upload(img, layer, (0, r0, w, rows), px) {
                super::log!("error: vulkan: texture: {e}");
            }
        }
        self.stale |= 1 << layer;
    }

    /// A replacement (straight alpha) into rows from `r0` (of the original) of `hd_layer`.
    pub fn hd_put(&mut self, v: &mut Vkr, hd_layer: u32, r0: u32, img: &super::hd::Image) {
        let px: Vec<u8> = img
            .rgba
            .chunks(4)
            .flat_map(|p| {
                let a = p[3] as u32;
                let m = |c: u8| ((c as u32 * a + 127) / 255) as u8;
                [m(p[0]), m(p[1]), m(p[2]), p[3]]
            })
            .collect();
        if let Err(e) = v.upload(&self.hd, hd_layer, (0, r0 * self.hd_scale, img.w, img.h), &px) {
            super::log!("error: vulkan: replacement: {e}");
        }
        self.hd_stale |= 1 << hd_layer;
    }

    /// Rows `r0..=r1` of the original texture (`w` wide, in `layer`) scaled up into the
    /// replacement's `hd_layer`.
    pub fn hd_scale_up(&mut self, v: &mut Vkr, layer: u32, hd_layer: u32, w: u32, (r0, r1): (u32, u32)) {
        let k = self.hd_scale;
        v.transition(&self.array, vk::ImageLayout::GENERAL);
        v.transition(&self.hd, vk::ImageLayout::GENERAL);
        let cmd = v.cmd();
        let sub = |l| vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).base_array_layer(l).layer_count(1);
        let o = |x: u32, y: u32| vk::Offset3D { x: x as i32, y: y as i32, z: 0 };
        let o1 = |x: u32, y: u32| vk::Offset3D { x: x as i32, y: y as i32, z: 1 };
        let blit = vk::ImageBlit::default()
            .src_subresource(sub(layer))
            .src_offsets([o(0, r0), o1(w, r1 + 1)])
            .dst_subresource(sub(hd_layer))
            .dst_offsets([o(0, r0 * k), o1(w * k, (r1 + 1) * k)]);
        unsafe { v.device.cmd_blit_image(cmd, self.array.image, vk::ImageLayout::GENERAL, self.hd.image, vk::ImageLayout::GENERAL, &[blit], vk::Filter::LINEAR) };
        self.hd_stale |= 1 << hd_layer;
    }

    /// The pipeline for a key, made at its first use.
    fn pipeline(&mut self, v: &Vkr, k: Key) -> Result<vk::Pipeline, String> {
        if let Some(&p) = self.pipelines.get(&k) {
            return Ok(p);
        }
        let all = vk::ColorComponentFlags::RGBA;
        let none = vk::ColorComponentFlags::empty();
        let blend = |b: Option<(u32, u32)>, mask| match b {
            None => vk::PipelineColorBlendAttachmentState::default().color_write_mask(mask),
            Some((s, d)) => vk::PipelineColorBlendAttachmentState::default()
                .blend_enable(true)
                .src_color_blend_factor(factor(s))
                .dst_color_blend_factor(factor(d))
                .color_blend_op(vk::BlendOp::ADD)
                .src_alpha_blend_factor(factor(s))
                .dst_alpha_blend_factor(factor(d))
                .alpha_blend_op(vk::BlendOp::ADD)
                .color_write_mask(mask),
        };
        let depth_pass = k.depth == 2;
        let mut blends = vec![blend(k.blend, if depth_pass { none } else { all })];
        let mut formats = vec![colour_format(k.hdr)];
        if let Some(g) = k.gmode {
            // as GL's per-buffer masks: depth (R) and mask (A) blended as the colour, the
            // additive and blended ones' mask (G) not blended, the rest untouched
            let (b, mask) = match g {
                _ if depth_pass => (None, none),
                1 => (k.blend, vk::ColorComponentFlags::R | vk::ColorComponentFlags::A),
                2 | 3 => (None, vk::ColorComponentFlags::G),
                _ => (None, none),
            };
            blends.push(blend(b, mask));
            formats.push(GBUF);
        }
        let ds = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(k.depth != 0)
            .depth_write_enable(depth_pass)
            .depth_compare_op(vk::CompareOp::LESS_OR_EQUAL);
        let (vb, attrs) = vertex_input();
        let topology = if k.points { vk::PrimitiveTopology::POINT_LIST } else { vk::PrimitiveTopology::TRIANGLE_LIST };
        let depth_format = if k.attached { DEPTH } else { vk::Format::UNDEFINED };
        let p = graphics_pipeline(&v.device, self.layout, VERT, FRAG, &vb, &attrs, topology, &blends, &formats, depth_format, vk::SampleCountFlags::from_raw(k.samples), Some(ds))?;
        self.pipelines.insert(k, p);
        Ok(p)
    }

    /// Mipmaps for the layers in `mask` of `img`, by blits level to level; then all of it is
    /// ready to sample.
    fn mipmaps(v: &mut Vkr, img: &Img, mask: u64) {
        v.transition(img, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
        let cmd = v.cmd();
        let d = &v.device;
        let barrier = |level: u32, layer: u32, from, to, src, dst| {
            vk::ImageMemoryBarrier::default()
                .image(img.image)
                .old_layout(from)
                .new_layout(to)
                .src_access_mask(src)
                .dst_access_mask(dst)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .subresource_range(vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).base_mip_level(level).level_count(1).base_array_layer(layer).layer_count(1))
        };
        let t = vk::PipelineStageFlags::TRANSFER;
        let (dst_l, src_l) = (vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
        let (w_acc, r_acc) = (vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::TRANSFER_READ);
        for layer in (0..img.layers).filter(|l| mask >> l & 1 != 0) {
            for level in 1..img.levels {
                let (sw, sh) = ((img.w >> (level - 1)).max(1) as i32, (img.h >> (level - 1)).max(1) as i32);
                let (dw, dh) = ((img.w >> level).max(1) as i32, (img.h >> level).max(1) as i32);
                unsafe {
                    d.cmd_pipeline_barrier(cmd, t, t, vk::DependencyFlags::empty(), &[], &[], &[barrier(level - 1, layer, dst_l, src_l, w_acc, r_acc)]);
                    let sub = |l| vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).mip_level(l).base_array_layer(layer).layer_count(1);
                    let blit = vk::ImageBlit::default()
                        .src_subresource(sub(level - 1))
                        .src_offsets([vk::Offset3D::default(), vk::Offset3D { x: sw, y: sh, z: 1 }])
                        .dst_subresource(sub(level))
                        .dst_offsets([vk::Offset3D::default(), vk::Offset3D { x: dw, y: dh, z: 1 }]);
                    d.cmd_blit_image(cmd, img.image, src_l, img.image, dst_l, &[blit], vk::Filter::LINEAR);
                    // back, so that the whole image is in one layout again
                    d.cmd_pipeline_barrier(cmd, t, t, vk::DependencyFlags::empty(), &[], &[], &[barrier(level - 1, layer, src_l, dst_l, r_acc, w_acc)]);
                }
            }
        }
        v.transition(img, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
    }

    /// The attachments drawn into, rendering into them begun.
    fn begin(&self, v: &mut Vkr) -> Option<()> {
        let t = self.target.as_ref()?;
        let drawn = t.ms.as_ref().unwrap_or(&t.colour);
        let (g, z) = match &t.gbuf {
            Some((g, z)) => (g.view, z.view),
            None => (vk::ImageView::null(), vk::ImageView::null()),
        };
        let a = Attachments { colour: [drawn.view, g], depth: z, w: t.w, h: t.h };
        let mut imgs = vec![drawn];
        if let Some((g, z)) = &t.gbuf {
            imgs.push(g);
            imgs.push(z);
        }
        v.begin_rendering(a, &imgs);
        Some(())
    }

    /// The scissor box of a drawing in Vulkan's terms (from the top), None when empty.
    fn scissor(d: &Draw) -> Option<vk::Rect2D> {
        rect(d.scissor, d.target)
    }

    /// The AO and the sun's shadow over the view's box (GL's, from below), as `ao::Ssao::run`
    /// (`sun`: screen-space or the shadow map just drawn; `show` as its last pass takes it).
    /// A view's rays (`raytrace.rs`), in this picture's commands, nothing waited for: its depth
    /// into the rays' image, then the scene of `frame`
    /// built and the rays toward the sun (`sun`, view space, y up as GL's) and `lights`
    /// (`lights::casters`) shot, with `ao` the AO's too. True: the image is ready for `ao`
    /// (`Sun::Traced`) and `lights`.
    pub fn sun_rays(&mut self, v: &mut Vkr, frame: &super::scene::Frame, sun: [f32; 3], lights: &[[f32; 4]], ao: bool) -> bool {
        self.trace(v, frame, Some((sun, lights, ao)))
    }

    /// `FCOP_GBUFFER=rt`: what the rays meet in the scene of `frame`, seen from its camera,
    /// instead of the view's picture (in its box).
    pub fn rt_debug(&mut self, v: &mut Vkr, frame: &super::scene::Frame, clip: [i32; 4]) {
        use super::vpost::{Blend, Frag};
        if !self.trace(v, frame, None) {
            return;
        }
        let (Some(t), Some(img)) = (&self.target, &self.rays) else { return };
        let Some(r) = rect(clip, (t.w, t.h)) else { return };
        let drawn = t.ms.as_ref().unwrap_or(&t.colour);
        match self.post.pipeline(v, Frag::Show, drawn.format, t.samples, Blend::None) {
            Ok(p) => self.post.draw(v, p, drawn, r, &[(0, img.view, v.nearest)], &[]),
            Err(e) => super::log!("error: vulkan: the rays' picture: {e}"),
        }
    }

    /// The rays of a view into the rays' image, which is then ready to sample: the sun's
    /// (`sun_rays`: toward the sun, the lights, with the AO's), or without them the debug picture.
    fn trace(&mut self, v: &mut Vkr, frame: &super::scene::Frame, shadows: Option<([f32; 3], &[[f32; 4]], bool)>) -> bool {
        use super::raytrace::{Rt, SUN_SLOTS};
        use super::vpost::{Blend, Frag, words};
        const FORMAT: vk::Format = vk::Format::R32G32B32A32_SFLOAT;
        let Gpu { target, post, rt, rays, rays_at, .. } = self;
        let Some(t) = target else { return false };
        if !v.ray_query || shadows.is_some() && t.gbuf.is_none() {
            return false;
        }
        // what the CPU writes for the rays is read when the picture's commands run: a set of
        // buffers for each view of each picture in flight
        if rays_at.0 != v.pictures {
            *rays_at = (v.pictures, 0);
        }
        let per_picture = SUN_SLOTS / 2;
        if rays_at.1 >= per_picture {
            return false;
        }
        let slot = v.picture_slot() * per_picture + rays_at.1;
        rays_at.1 += 1;
        let (w, h) = (t.w, t.h);
        let mut run = |v: &mut Vkr| -> Result<(), String> {
            if rt.is_none() {
                *rt = Some(Rt::new(&v.instance, &v.device, v.phys)?);
            }
            if rays.as_ref().is_none_or(|i| (i.w, i.h) != (w, h)) {
                let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::SAMPLED;
                let i = v.image(w, h, FORMAT, usage, 1, 1, vk::SampleCountFlags::TYPE_1, false)?;
                if let Some(old) = rays.replace(i) {
                    v.trash(Trash::Img(old));
                }
            }
            let img = rays.as_ref().unwrap();
            if let (Some(_), Some((g, _))) = (shadows, &t.gbuf) {
                // the depth into R
                v.transition(g, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
                let p = post.pipeline(v, Frag::RtDepth(t.samples > 1), FORMAT, 1, Blend::None)?;
                let all = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: w, height: h } };
                let focal = 4096.0 * h as f32 / 1920.0;
                post.draw(v, p, img, all, &[(0, g.view, v.nearest)], &words(&[w, h, focal.to_bits()]));
                v.end_rendering();
            }
            // the rays write beside it
            v.transition(img, vk::ImageLayout::GENERAL);
            let cmd = v.cmd();
            let rt = rt.as_mut().unwrap();
            rt.picture(v.pictures);
            match shadows {
                Some((sun, lights, ao)) => rt.shadow(cmd, img.view, w, h, frame, sun, lights, ao, slot)?,
                None => rt.record(cmd, img.view, w, h, frame, slot)?,
            }
            v.transition(img, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            Ok(())
        };
        match run(v) {
            Ok(()) => true,
            Err(e) => {
                // (what was recorded stays in the picture's commands: its objects are kept)
                super::log!("error: vulkan: rays: {e}");
                super::shadows::set_rays_ready(false);
                false
            }
        }
    }

    pub fn ao(&mut self, v: &mut Vkr, clip: [i32; 4], ao: bool, sun: &Sun, show: i32) {
        use super::vpost::{Blend, Frag, words};
        let Some(t) = &self.target else { return };
        let Some((g, _)) = &t.gbuf else { return };
        let Some(r) = rect(clip, (t.w, t.h)) else { return };
        let (w, h) = (t.w, t.h);
        let (hs, qs) = (((w + 1) / 2, (h + 1) / 2), ((w + 3) / 4, (h + 3) / 4));
        if self.ao.as_ref().is_none_or(|a| (a.0[0].w, a.0[0].h, a.1.w, a.1.h) != (hs.0, hs.1, qs.0, qs.1)) {
            let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::SAMPLED;
            let one = vk::SampleCountFlags::TYPE_1;
            let made = (|| -> Result<_, String> {
                let half = [v.image(hs.0, hs.1, vk::Format::R8G8_UNORM, usage, 1, 1, one, false)?, v.image(hs.0, hs.1, vk::Format::R8G8_UNORM, usage, 1, 1, one, false)?];
                Ok((half, v.image(qs.0, qs.1, vk::Format::R32_SFLOAT, usage, 1, 1, one, false)?))
            })();
            match made {
                Ok(a) => {
                    if let Some(([a0, a1], n)) = self.ao.replace(a) {
                        for i in [a0, a1, n] {
                            v.trash(Trash::Img(i));
                        }
                    }
                }
                Err(e) => return super::log!("error: vulkan: AO: {e}"),
            }
        }
        let Some((half, near)) = &self.ao else { return };
        // a pass that does not run leaves its image as it is: still bound to the next one, so
        // in the layout a binding names (new ones: their contents are never read then)
        for i in [&half[0], &half[1], near] {
            if i.layout.get() == vk::ImageLayout::UNDEFINED {
                v.transition(i, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            }
        }
        // the AO by rays: in the last pass, not at half resolution
        let rtao = matches!(sun, Sun::Traced(_, true));
        let ao = ao && !rtao;
        // the rays' image; without rays an image that is there, for the binding
        let rmask = (4, self.rays.as_ref().filter(|_| matches!(sun, Sun::Traced(..))).map_or(half[0].view, |i| i.view), v.nearest);
        let ms = t.samples > 1;
        let drawn = t.ms.as_ref().unwrap_or(&t.colour);
        let focal = 4096.0 * h as f32 / 1920.0;
        let size = [w, h, focal.to_bits()];
        let full = |i: &Img| vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: i.w, height: i.h } };
        // the sun's shadow in the half-resolution pass (1 screen-space, 2 the map at Low
        // quality), or the map per pixel in the last
        let look = super::shadows::look();
        let (sun_half, sun_full) = match sun {
            Sun::Ray(_) => (1u32, false),
            Sun::Map(_) if !look.full => (2, false),
            Sun::Map(_) => (0, true),
            Sun::Traced(..) | Sun::None => (0, false),
        };
        let use_sun = if matches!(sun, Sun::Traced(..)) { 2 } else { sun_full as u32 };
        let half_pass = ao || sun_half != 0;
        let sun_k = super::shadows::sun_strength();
        // the map's values for a pass: the axes (y flipped: view space here has y down) with the
        // reach, the taps' spacing and `w` in their fourth places, then the box
        let map = |w: f32| -> [u32; 16] {
            let Sun::Map(f) = sun else { return [0; 16] };
            let [x, y, z] = f.axes;
            [x[0], -x[1], x[2], super::shadows::far(), y[0], -y[1], y[2], look.step, z[0], -z[1], z[2], w, f.rect[0], f.rect[1], f.rect[2], f.rect[3]].map(f32::to_bits)
        };
        let sdepth = if let Sun::Map(f) = sun { f.depth } else { [0.0, 1.0] }.map(f32::to_bits);
        let smap = (2, self.smap.view, self.smap_sampler);
        let post = &mut self.post;
        let mut run = |v: &mut Vkr| -> Result<(), String> {
            v.transition(g, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            let depth = (0, g.view, v.nearest);
            if ao {
                // the occluders' nearest depth
                let p = post.pipeline(v, Frag::AoNear(ms), vk::Format::R32_SFLOAT, 1, Blend::None)?;
                post.draw(v, p, near, full(near), &[depth], &words(&size));
                v.end_rendering();
                v.transition(near, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            }
            if half_pass {
                // the AO (and the sun's shadow) at half resolution; view space here has y down
                let p = post.pipeline(v, Frag::Ao(ms), vk::Format::R8G8_UNORM, 1, Blend::None)?;
                let d = if let Sun::Ray(d) = sun { *d } else { [0.0, 1.0, 0.0] };
                let mut push = vec![
                    w,
                    h,
                    focal.to_bits(),
                    super::ao::RADIUS.to_bits(),
                    (h as f32 / 4.0).to_bits(),
                    ao as u32,
                    sun_half,
                    super::shadows::SUN_LENGTH.to_bits(),
                    d[0].to_bits(),
                    (-d[1]).to_bits(),
                    d[2].to_bits(),
                    sun_k.to_bits(),
                    super::ao::step().to_bits(),
                    look.taps as u32,
                    sdepth[0],
                    sdepth[1],
                ];
                push.extend(map(0.0));
                post.draw(v, p, &half[0], full(&half[0]), &[depth, (3, near.view, v.nearest), smap], &words(&push));
                // blurred across, then down
                let p = post.pipeline(v, Frag::AoBlur(ms), vk::Format::R8G8_UNORM, 1, Blend::None)?;
                for (from, to, dir) in [(0, 1, [1u32, 0]), (1, 0, [0, 1])] {
                    v.end_rendering();
                    v.transition(&half[from], vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
                    post.draw(v, p, &half[to], full(&half[to]), &[depth, (1, half[from].view, v.nearest)], &words(&[w, h, focal.to_bits(), 0, dir[0], dir[1]]));
                }
                v.end_rendering();
                v.transition(&half[0], vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            }
            // the picture times the AO and the sun's shadow
            let blend = if show == 0 { Blend::Multiply } else { Blend::None };
            let p = post.pipeline(v, Frag::AoApply(ms), drawn.format, t.samples, blend)?;
            let mut push = vec![w, h, focal.to_bits(), super::ao::STRENGTH.to_bits(), show as u32, half_pass as u32, use_sun, look.taps as u32];
            push.extend(map(sun_k));
            push.extend(sdepth);
            // the rays': toward the sun (y flipped) and the shadow's strength
            let d = if let Sun::Traced(d, _) = sun { *d } else { [0.0, 1.0, 0.0] };
            push.extend([rtao as u32, 0, d[0].to_bits(), (-d[1]).to_bits(), d[2].to_bits(), sun_k.to_bits()]);
            post.draw(v, p, drawn, r, &[depth, (1, half[0].view, v.nearest), smap, rmask], &words(&push));
            Ok(())
        };
        if let Err(e) = run(v) {
            super::log!("error: vulkan: AO: {e}");
        }
    }

    /// The dynamic lights over the view's box (GL's, from below), as `lights::Lighting::run`:
    /// `merged` as `lights::merged` gives them (view space, y up as GL's); `traced`: the first
    /// lights' shadows are the bits in the rays' image (`sun_rays` ran for the view with them).
    pub fn lights(&mut self, v: &mut Vkr, clip: [i32; 4], merged: &[super::lights::Merged], traced: bool) {
        use super::vpost::{Blend, Frag, words};
        let show = super::ao::debug_view();
        if merged.is_empty() && show != 3 || matches!(show, 1 | 2 | 4) {
            return;
        }
        let Some(t) = &self.target else { return };
        let Some((g, _)) = &t.gbuf else { return };
        let Some(r) = rect(clip, (t.w, t.h)) else { return };
        if self.light_tex.is_none() {
            let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
            match v.image(32, 2, vk::Format::R32G32B32A32_SFLOAT, usage, 1, 1, vk::SampleCountFlags::TYPE_1, false) {
                Ok(i) => self.light_tex = Some(i),
                Err(e) => return super::log!("error: vulkan: lights: {e}"),
            }
        }
        let tex = self.light_tex.as_ref().unwrap();
        // places (y flipped: view space here has y down) and reach, then colours
        let n = merged.len().min(32);
        let mut texels = vec![0f32; 32 * 2 * 4];
        for (i, l) in merged.iter().take(n).enumerate() {
            texels[4 * i..4 * i + 4].copy_from_slice(&[l.0[0], -l.0[1], l.0[2], l.1]);
            texels[128 + 4 * i..128 + 4 * i + 4].copy_from_slice(&[l.2[0], l.2[1], l.2[2], 0.0]);
        }
        let bytes: Vec<u8> = texels.iter().flat_map(|x| x.to_le_bytes()).collect();
        if let Err(e) = v.upload(tex, 0, (0, 0, 32, 2), &bytes) {
            return super::log!("error: vulkan: lights: {e}");
        }
        v.transition(tex, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        v.transition(g, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let ms = t.samples > 1;
        let drawn = t.ms.as_ref().unwrap_or(&t.colour);
        let focal = 4096.0 * t.h as f32 / 1920.0;
        let shadowed = if super::shadows::enabled() { super::lights::SHADOWED } else { 0 };
        let traced = self.rays.as_ref().filter(|_| traced);
        let push = |added: f32| words(&[t.w, t.h, focal.to_bits(), n as u32, super::lights::STRENGTH.to_bits(), show as u32, added.to_bits(), shadowed as u32, traced.is_some() as u32]);
        // (without the rays' image one that is there, for the binding)
        let inputs = [(0, g.view, v.nearest), (5, tex.view, v.nearest), (4, traced.map_or(tex.view, |i| i.view), v.nearest)];
        let post = &mut self.post;
        let mut run = |v: &mut Vkr| -> Result<(), String> {
            if show == 0 {
                // picture * (1 + light), then + a share of the light
                let p = post.pipeline(v, Frag::Lights(ms), drawn.format, t.samples, Blend::MulAdd)?;
                post.draw(v, p, drawn, r, &inputs, &push(1.0));
                let p = post.pipeline(v, Frag::Lights(ms), drawn.format, t.samples, Blend::Add)?;
                post.draw(v, p, drawn, r, &inputs, &push(super::lights::ADDED));
            } else {
                let p = post.pipeline(v, Frag::Lights(ms), drawn.format, t.samples, Blend::None)?;
                post.draw(v, p, drawn, r, &inputs, &push(1.0));
            }
            Ok(())
        };
        if let Err(e) = run(v) {
            super::log!("error: vulkan: lights: {e}");
        }
    }

    /// The heat shimmer over the view's box (GL's, from below), as `heat::Heat::run`: pixels
    /// near a source (`sources` as GL has them, pixels from the bottom left) read the view's
    /// copied picture a few pixels off.
    pub fn heat(&mut self, v: &mut Vkr, clip: [i32; 4], sources: &[super::heat::Source]) {
        use super::vpost::{Blend, Frag, words};
        if sources.is_empty() || super::ao::debug_view() != 0 {
            return;
        }
        let Gpu { target, post, heat_tex, heat_start, .. } = self;
        let Some(t) = target else { return };
        let Some((g, _)) = &t.gbuf else { return };
        let Some(r) = rect(clip, (t.w, t.h)) else { return };
        let drawn = t.ms.as_ref().unwrap_or(&t.colour);
        let merged = super::heat::merge(sources);
        let mut texels = vec![0f32; 32 * 2 * 4];
        for (i, s) in merged.iter().take(32).enumerate() {
            texels[4 * i..4 * i + 4].copy_from_slice(&[s.at[0], s.at[1], s.z, s.radius]);
            texels[128 + 4 * i] = s.fire as u8 as f32;
        }
        let bytes: Vec<u8> = texels.iter().flat_map(|x| x.to_le_bytes()).collect();
        let mut run = |v: &mut Vkr| -> Result<(), String> {
            if heat_tex.is_none() {
                let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
                *heat_tex = Some(v.image(32, 2, vk::Format::R32G32B32A32_SFLOAT, usage, 1, 1, vk::SampleCountFlags::TYPE_1, false)?);
            }
            let tex = heat_tex.as_ref().unwrap();
            v.upload(tex, 0, (0, 0, 32, 2), &bytes)?;
            v.transition(tex, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            let copy = post.copy(v, drawn, r)?;
            v.transition(g, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            let p = post.pipeline(v, Frag::Heat(t.samples > 1), drawn.format, t.samples, Blend::None)?;
            let focal = 4096.0 * t.h as f32 / 1920.0;
            let time = heat_start.elapsed().as_secs_f32() % 1000.0;
            let push = words(&[t.w, t.h, focal.to_bits(), merged.len().min(32) as u32, time.to_bits(), (t.h as f32 * super::heat::AMPLITUDE).to_bits()]);
            post.draw(v, p, drawn, r, &[(0, g.view, v.nearest), (1, copy, v.linear), (5, tex.view, v.nearest)], &push);
            Ok(())
        };
        if let Err(e) = run(v) {
            super::log!("error: vulkan: heat shimmer: {e}");
        }
    }

    /// Bloom over the view's box (GL's, from below), as `bloom::Bloom::run`: the bright part
    /// of the view's picture at half resolution, down a chain of levels and up again, added.
    pub fn bloom(&mut self, v: &mut Vkr, clip: [i32; 4]) {
        use super::bloom::{EFFECT_THRESHOLD, KNEE, LEVELS, SPREAD, STRENGTH, THRESHOLD};
        use super::vpost::{Blend, Frag, words};
        const FORMAT: vk::Format = vk::Format::R16G16B16A16_SFLOAT;
        if super::ao::debug_view() != 0 {
            return;
        }
        let Gpu { target, post, bloom, .. } = self;
        let Some(t) = target else { return };
        let Some((g, _)) = &t.gbuf else { return };
        let Some(r) = rect(clip, (t.w, t.h)) else { return };
        let drawn = t.ms.as_ref().unwrap_or(&t.colour);
        let all = |i: &Img| vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: i.w, height: i.h } };
        let mut run = |v: &mut Vkr| -> Result<(), String> {
            let half = ((t.w / 2).max(1), (t.h / 2).max(1));
            if bloom.first().is_none_or(|l| (l.w, l.h) != half) {
                for i in bloom.drain(..) {
                    v.trash(Trash::Img(i));
                }
                let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
                let (mut w, mut h) = (t.w, t.h);
                for _ in 0..=LEVELS {
                    (w, h) = ((w / 2).max(1), (h / 2).max(1));
                    bloom.push(v.image(w, h, FORMAT, usage, 1, 1, vk::SampleCountFlags::TYPE_1, false)?);
                }
            }
            let copy = post.copy(v, drawn, r)?;
            v.transition(g, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            // the bright part at half resolution, only inside the view
            let l0 = &bloom[0];
            clear_colour(v, l0, [0.0; 4]);
            let inside = vk::Rect2D {
                offset: vk::Offset2D { x: r.offset.x / 2, y: r.offset.y / 2 },
                extent: vk::Extent2D { width: (r.extent.width / 2).min(l0.w), height: (r.extent.height / 2).min(l0.h) },
            };
            let p = post.pipeline(v, Frag::BloomPre(t.samples > 1), FORMAT, 1, Blend::None)?;
            let focal = 4096.0 * t.h as f32 / 1920.0;
            let push = words(&[t.w, t.h, focal.to_bits(), THRESHOLD.to_bits(), KNEE.to_bits(), EFFECT_THRESHOLD.to_bits()]);
            post.draw(v, p, l0, inside, &[(0, g.view, v.nearest), (1, copy, v.nearest)], &push);
            // down the chain
            let p = post.pipeline(v, Frag::BloomDown, FORMAT, 1, Blend::None)?;
            for i in 1..bloom.len() {
                v.end_rendering();
                v.transition(&bloom[i - 1], vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
                post.draw(v, p, &bloom[i], all(&bloom[i]), &[(1, bloom[i - 1].view, v.linear)], &[]);
            }
            // back up, each level adding the one below
            let p = post.pipeline(v, Frag::BloomUp, FORMAT, 1, Blend::Add)?;
            for i in (0..bloom.len() - 1).rev() {
                v.end_rendering();
                v.transition(&bloom[i + 1], vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
                let push = words(&[(bloom[i].w as f32).to_bits(), (bloom[i].h as f32).to_bits(), SPREAD.to_bits()]);
                post.draw(v, p, &bloom[i], all(&bloom[i]), &[(1, bloom[i + 1].view, v.linear)], &push);
            }
            // onto the picture, inside the view (FCOP_GBUFFER=bloom: instead of it)
            v.end_rendering();
            v.transition(&bloom[0], vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            let showing = super::bloom::showing();
            let p = post.pipeline(v, Frag::BloomUp, drawn.format, t.samples, if showing { Blend::None } else { Blend::Add })?;
            // the levels' sum (weights SPREAD^k) brought back to one, times the strength
            let sum: f32 = (0..=LEVELS).map(|k| SPREAD.powi(k as i32)).sum();
            let k = (LEVELS + 1) as f32 / sum;
            let push = words(&[(t.w as f32).to_bits(), (t.h as f32).to_bits(), (if showing { k } else { STRENGTH * k }).to_bits()]);
            post.draw(v, p, drawn, r, &[(1, bloom[0].view, v.linear)], &push);
            Ok(())
        };
        if let Err(e) = run(v) {
            super::log!("error: vulkan: bloom: {e}");
        }
    }

    /// `FCOP_GBUFFER=scene`: the view's scene as lines over the picture (`scene::lines`: ends in
    /// clip space with y up, the models' first, the terrain's from `ground_from`).
    pub fn scene_lines(&mut self, v: &mut Vkr, lines: &[[f32; 2]], ground_from: usize) {
        use super::vpost::{Blend, Frag, words};
        let ends: Vec<u32> = lines.iter().flat_map(|p| [p[0].to_bits(), (-p[1]).to_bits()]).collect();
        if ends.is_empty() {
            return;
        }
        let Some((buf, at)) = self.ring_put(v, &ends) else { return };
        let Some(t) = &self.target else { return };
        let drawn = t.ms.as_ref().unwrap_or(&t.colour);
        let all = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: t.w, height: t.h } };
        let p = match self.post.pipeline(v, Frag::Lines, drawn.format, t.samples, Blend::None) {
            Ok(p) => p,
            Err(e) => return super::log!("error: vulkan: scene lines: {e}"),
        };
        let parts = [(0, ground_from, super::scene::MODEL_TINT), (ground_from, lines.len() - ground_from, super::scene::TERRAIN_TINT)];
        for (from, count, tint) in parts {
            if count > 0 {
                self.post.draw_mesh(v, p, drawn, all, &[], &words(&tint.map(f32::to_bits)), Some((buf, at + 8 * from as u64, count as u32)));
            }
        }
    }

    /// The motion vectors of view `view` (its camera `cam`) inside the view's box (GL's, from
    /// below), as `motion::Motion::run`: per pixel where its point was in the last picture, in
    /// pixels (rows from the top), into `self.motion`; shown or checked over the picture with
    /// `FCOP_GBUFFER=motion` / `reproject`.
    pub fn motion(&mut self, v: &mut Vkr, clip: [i32; 4], view: usize, cam: super::motion::Camera) {
        use super::vpost::{Blend, Frag, MOVED_VERTEX, words};
        const FORMAT: vk::Format = vk::Format::R16G16_SFLOAT;
        let step = self.motion_kept.step(view, cam);
        let Some((tw, th, samples)) = self.target.as_ref().map(|t| (t.w, t.h, t.samples)) else { return };
        let Some(r) = rect(clip, (tw, th)) else { return };
        let focal = 4096.0 * th as f32 / 1920.0;
        // the jitter in pixels, rows from the top
        let flip = |j: [f32; 2]| [j[0], -j[1]];
        let (jn, jl) = (flip(super::jitter::now()), flip(super::jitter::last()));
        let f = f32::to_bits;
        // the moved things' corners: where the picture has them (jittered as it is; the near
        // plane at z = 16) and their place in the last picture's camera space
        let corners: Vec<u32> = step
            .moved
            .iter()
            .flat_map(|c| {
                let x = c[0] * cam.k * focal / (tw as f32 * 0.5) + 2.0 * jn[0] / tw as f32 * c[2];
                let y = -c[1] * focal / (th as f32 * 0.5) + 2.0 * jn[1] / th as f32 * c[2];
                [x, y, c[2] - 16.0, c[2], c[3], c[4], c[5], 0.0].map(f)
            })
            .collect();
        let mesh = match corners.is_empty() {
            true => None,
            false => self.ring_put(v, &corners).map(|(buf, at)| (buf, at, corners.len() as u32 * 4 / MOVED_VERTEX)),
        };
        let Gpu { target, post, motion, motion_last, .. } = self;
        let Some(t) = target else { return };
        let Some((g, _)) = &t.gbuf else { return };
        let drawn = t.ms.as_ref().unwrap_or(&t.colour);
        let ms = samples > 1;
        let mut run = |v: &mut Vkr| -> Result<(), String> {
            if motion.as_ref().is_none_or(|m| (m.w, m.h) != (tw, th)) {
                let m = v.image(tw, th, FORMAT, DLSS_USAGE, 1, 1, vk::SampleCountFlags::TYPE_1, false)?;
                if let Some(old) = motion.replace(m) {
                    v.trash(Trash::Img(old));
                }
            }
            let mv = motion.as_ref().unwrap();
            v.end_rendering();
            v.transition(g, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            // the camera's
            let p = post.pipeline(v, Frag::Motion(ms), FORMAT, 1, Blend::None)?;
            let (m, off) = (step.m, step.off);
            #[rustfmt::skip]
            let push = words(&[
                tw, th, f(focal), 0,
                f(m[0]), f(m[1]), f(m[2]), 0,
                f(m[3]), f(m[4]), f(m[5]), 0,
                f(m[6]), f(m[7]), f(m[8]), 0,
                f(off[0]), f(off[1]), f(off[2]), 0,
                f(cam.k), f(step.last.k), f(jn[0]), f(jn[1]),
            ]);
            post.draw(v, p, mv, r, &[(0, g.view, v.nearest)], &push);
            // the moved things over them
            if let Some(mesh) = mesh {
                let p = post.pipeline(v, Frag::MotionMoved(ms), FORMAT, 1, Blend::None)?;
                let push = words(&[tw, th, f(focal), 0, f(cam.k), f(step.last.k), f(jn[0]), f(jn[1])]);
                post.draw_mesh(v, p, mv, r, &[(0, g.view, v.nearest)], &push, Some(mesh));
            }
            v.end_rendering();
            v.transition(mv, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            if super::motion::showing() {
                let p = post.pipeline(v, Frag::MotionShow, drawn.format, samples, Blend::None)?;
                post.draw(v, p, drawn, r, &[(1, mv.view, v.nearest)], &[]);
            }
            if super::motion::checking() {
                // this picture against the last moved by the vectors; then this one is the last
                if motion_last.as_ref().is_none_or(|l| (l.w, l.h, l.format) != (tw, th, drawn.format)) {
                    let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::SAMPLED;
                    let l = v.image(tw, th, drawn.format, usage, 1, 1, vk::SampleCountFlags::TYPE_1, false)?;
                    if let Some(old) = motion_last.replace(l) {
                        v.trash(Trash::Img(old));
                    }
                }
                let last = motion_last.as_ref().unwrap();
                let now = post.copy(v, drawn, r)?;
                v.transition(last, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
                let p = post.pipeline(v, Frag::MotionCheck, drawn.format, samples, Blend::None)?;
                let push = words(&[tw, th, f(jn[0]), f(jn[1]), f(jl[0]), f(jl[1])]);
                post.draw(v, p, drawn, r, &[(1, mv.view, v.nearest), (2, now, v.nearest), (3, last.view, v.linear)], &push);
                v.end_rendering();
                let p = post.pipeline(v, Frag::Show, drawn.format, 1, Blend::None)?;
                post.draw(v, p, last, r, &[(0, now, v.nearest)], &[]);
                v.end_rendering();
            }
            Ok(())
        };
        if let Err(e) = run(v) {
            super::log!("error: vulkan: motion vectors: {e}");
        }
    }

    /// DLSS over the view's box (GL's, from below; PLAN-RTX.md step 4), before bloom and tone
    /// mapping: the lit picture (resolved), its depth and this view's motion vectors (`motion`,
    /// run before) go to Streamline in the picture's own commands, its output is drawn back over
    /// the view. DLAA: in and out the same size. False when it did not run (an error: logged,
    /// off for good).
    #[cfg(windows)]
    pub fn dlss(&mut self, v: &mut Vkr, clip: [i32; 4], view: usize) -> bool {
        use super::streamline;
        use super::vpost::{Blend, Frag, words};
        const FORMAT: vk::Format = vk::Format::R16G16B16A16_SFLOAT;
        let Gpu { target, post, motion, dlss, .. } = self;
        let (Some(t), Some(mv)) = (target, motion) else { return false };
        let Some((g, _)) = &t.gbuf else { return false };
        let Some(r) = rect(clip, (t.w, t.h)) else { return false };
        let drawn = t.ms.as_ref().unwrap_or(&t.colour);
        let focal = 4096.0 * t.h as f32 / 1920.0;
        let mut run = |v: &mut Vkr| -> Result<(), String> {
            if dlss.as_ref().is_none_or(|d| (d[0].w, d[0].h) != (t.w, t.h)) {
                let make = |v: &Vkr, format| v.image(t.w, t.h, format, DLSS_USAGE, 1, 1, vk::SampleCountFlags::TYPE_1, false);
                let new = [make(v, FORMAT)?, make(v, vk::Format::R32_SFLOAT)?, make(v, FORMAT)?];
                for old in dlss.replace(new).into_iter().flatten() {
                    v.trash(Trash::Img(old));
                }
            }
            let [colour, depth, out] = dlss.as_ref().unwrap();
            // the picture, resolved; the depth as DLSS takes it
            let copy = post.copy(v, drawn, r)?;
            let p = post.pipeline(v, Frag::Show, FORMAT, 1, Blend::None)?;
            post.draw(v, p, colour, r, &[(0, copy, v.nearest)], &[]);
            v.transition(g, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            let p = post.pipeline(v, Frag::DlssDepth(t.samples > 1), vk::Format::R32_SFLOAT, 1, Blend::None)?;
            post.draw(v, p, depth, r, &[(0, g.view, v.nearest)], &words(&[t.w, t.h, focal.to_bits(), DLSS_NEAR.to_bits()]));
            v.end_rendering();
            for i in [colour, depth, mv, out] {
                v.transition(i, vk::ImageLayout::GENERAL);
            }
            let sl = |i: &Img| streamline::Image {
                image: vk::Handle::as_raw(i.image),
                memory: vk::Handle::as_raw(i.memory),
                view: vk::Handle::as_raw(i.view),
                w: i.w,
                h: i.h,
                format: i.format.as_raw() as u32,
                usage: DLSS_USAGE.as_raw(),
            };
            // the view's box in the images (rows from the top, as the jitter then)
            let b = [r.offset.x as u32, r.offset.y as u32, r.extent.width, r.extent.height];
            let j = super::jitter::now();
            let frame = streamline::Frame {
                index: super::jitter::picture(),
                view: view as u32,
                rect: b,
                out: b,
                mode: streamline::Mode::Dlaa,
                jitter: [j[0], -j[1]],
                focal,
                near: DLSS_NEAR,
                hdr: drawn.format == FORMAT,
                reset: false,
            };
            let cmd = v.cmd();
            streamline::evaluate(vk::Handle::as_raw(cmd) as *mut std::ffi::c_void, &frame, sl(colour), sl(depth), sl(mv), sl(out))?;
            // its output over the view (Streamline leaves no state of ours bound: every pass
            // and batch binds its own)
            v.transition(out, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            let p = post.pipeline(v, Frag::Show, drawn.format, t.samples, Blend::None)?;
            post.draw(v, p, drawn, r, &[(0, out.view, v.nearest)], &[]);
            Ok(())
        };
        match run(v) {
            Ok(()) => true,
            Err(e) => {
                super::log!("error: vulkan: DLSS: {e}");
                super::vkr::set_dlss_ready(false);
                false
            }
        }
    }

    /// The view's box (GL's, from below) after its 3D picture: tone mapped (the HUD follows unmapped).
    pub fn tonemap(&mut self, v: &mut Vkr, clip: [i32; 4], curve: super::tonemap::Curve) {
        let Some(t) = &self.target else { return };
        let Some(r) = rect(clip, (t.w, t.h)) else { return };
        let drawn = t.ms.as_ref().unwrap_or(&t.colour);
        let run = |post: &mut super::vpost::Post, v: &mut Vkr| -> Result<(), String> {
            let copy = post.copy(v, drawn, r)?;
            let p = post.pipeline(v, super::vpost::Frag::Tonemap, drawn.format, t.samples, super::vpost::Blend::None)?;
            let push = super::vpost::words(&[curve as u32, super::tonemap::KNEE.to_bits()]);
            post.draw(v, p, drawn, r, &[(0, copy, v.nearest)], &push);
            Ok(())
        };
        if let Err(e) = run(&mut self.post, v) {
            super::log!("error: vulkan: tone mapping: {e}");
        }
    }

    /// Clears the clip window's box: the colour, and the depth attachment and buffer.
    pub(super) fn clear(&mut self, v: &mut Vkr, d: &Draw, colour: [f32; 4]) {
        let Some(rect) = Self::scissor(d) else { return };
        if self.begin(v).is_none() {
            return;
        }
        let cmd = v.cmd();
        let mut clears = vec![vk::ClearAttachment { aspect_mask: vk::ImageAspectFlags::COLOR, color_attachment: 0, clear_value: vk::ClearValue { color: vk::ClearColorValue { float32: colour } } }];
        if self.has_depth() {
            clears.push(vk::ClearAttachment { aspect_mask: vk::ImageAspectFlags::COLOR, color_attachment: 1, clear_value: vk::ClearValue { color: vk::ClearColorValue { float32: [0.0; 4] } } });
            clears.push(vk::ClearAttachment { aspect_mask: vk::ImageAspectFlags::DEPTH, color_attachment: 0, clear_value: vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue { depth: 1.0, stencil: 0 } } });
        }
        let r = vk::ClearRect { rect, base_array_layer: 0, layer_count: 1 };
        unsafe { v.device.cmd_clear_attachments(cmd, &clears, &[r]) };
    }

    /// Vertices into this picture's ring: the buffer and where they are in it. None: full.
    fn ring_put(&mut self, v: &mut Vkr, batch: &[u32]) -> Option<(vk::Buffer, u64)> {
        // (the picture begun first: the ring was free when its fence was)
        v.cmd();
        let bytes = unsafe { std::slice::from_raw_parts(batch.as_ptr() as *const u8, batch.len() * 4) };
        if self.ring_at.0 != v.pictures {
            self.ring_at = (v.pictures, 0);
        }
        let at = self.ring_at.1;
        if at + bytes.len() as u64 > RING {
            super::log!("warn: vulkan: Glide's vertex ring is full this picture");
            return None;
        }
        let ring = &self.ring[(v.pictures & 1) as usize];
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), ring.ptr.add(at as usize), bytes.len()) };
        self.ring_at.1 = (at + bytes.len() as u64).next_multiple_of(4 * VERTEX as u64);
        Some((ring.buf, at))
    }

    /// The sun's shadow map of a view (as `shadows::ShadowMap::render` for OpenGL): the casters
    /// (`glide`'s batched vertices, triangles; x, y in `space` units) drawn from the sun into
    /// the map `f` describes. False: not drawn.
    pub fn shadow_map(&mut self, v: &mut Vkr, casters: &[u32], f: &super::shadows::Fit, space: (f32, f32)) -> bool {
        let Some(t) = &self.target else { return false };
        let (tw, th) = (t.w as f32, t.h as f32);
        let size = f.size as u32;
        if self.smap.w != size {
            match v.image(size, size, DEPTH, SMAP_USAGE, 1, 1, vk::SampleCountFlags::TYPE_1, false) {
                Ok(i) => v.trash(Trash::Img(std::mem::replace(&mut self.smap, i))),
                Err(e) => {
                    super::log!("error: vulkan: shadow map: {e}");
                    return false;
                }
            }
        }
        // (texels are fetched from level 0: no mipmaps needed)
        for img in [&self.array, &self.alpha] {
            v.transition(img, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        }
        let Some((ring, at)) = self.ring_put(v, casters) else { return false };
        v.end_rendering();
        v.transition(&self.smap, vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL);
        let cmd = v.cmd();
        // view space here has y down: the axes' y flipped, their products as OpenGL's
        let [ax, ay, az] = f.axes;
        let focal = 4096.0 * th / 1920.0;
        let push: Vec<u8> = [
            space.0, space.1, tw, th,
            ax[0], -ax[1], ax[2], focal,
            ay[0], -ay[1], ay[2], 0.0,
            az[0], -az[1], az[2], 0.0,
            f.rect[0], f.rect[1], f.rect[2], f.rect[3],
            f.depth[0], f.depth[1],
        ]
        .iter()
        .flat_map(|x| x.to_le_bytes())
        .collect();
        debug_assert_eq!(push.len() as u32, SMAP_PUSH);
        let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: size, height: size } };
        unsafe {
            let dev = &v.device;
            let depth = vk::RenderingAttachmentInfo::default()
                .image_view(self.smap.view)
                .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue { depth: 1.0, stencil: 0 } });
            dev.cmd_begin_rendering(cmd, &vk::RenderingInfo::default().render_area(area).layer_count(1).depth_attachment(&depth));
            dev.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.smap_pipeline);
            dev.cmd_set_viewport(cmd, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: size as f32, height: size as f32, min_depth: 0.0, max_depth: 1.0 }]);
            dev.cmd_set_scissor(cmd, 0, &[area]);
            let info = |view| [vk::DescriptorImageInfo::default().sampler(self.sampler).image_view(view).image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            let (i0, i1) = (info(self.array.view), info(self.alpha.view));
            let ty = vk::DescriptorType::COMBINED_IMAGE_SAMPLER;
            let writes = [
                vk::WriteDescriptorSet::default().dst_binding(0).descriptor_type(ty).image_info(&i0),
                vk::WriteDescriptorSet::default().dst_binding(1).descriptor_type(ty).image_info(&i1),
            ];
            v.push_fn.cmd_push_descriptor_set(cmd, vk::PipelineBindPoint::GRAPHICS, self.smap_layout, 0, &writes);
            dev.cmd_push_constants(cmd, self.smap_layout, vk::ShaderStageFlags::VERTEX, 0, &push);
            dev.cmd_bind_vertex_buffers(cmd, 0, &[ring], &[at]);
            dev.cmd_draw(cmd, (casters.len() / VERTEX) as u32, 1, 0, 0);
            dev.cmd_end_rendering(cmd);
        }
        v.transition(&self.smap, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        true
    }

    /// Draws a batch.
    pub(super) fn draw(&mut self, v: &mut Vkr, d: &Draw, batch: &[u32]) {
        let Some(t) = &self.target else { return };
        let Some(rect) = Self::scissor(d) else { return };
        let (samples, hdr, attached) = (t.samples, t.hdr, t.gbuf.is_some());
        // the textures: mipmaps of the layers downloaded into (replacements always have them)
        let levels = d.mipmaps || self.hd_scale != 0;
        if levels && self.stale != 0 {
            Self::mipmaps(v, &self.array, self.stale);
            Self::mipmaps(v, &self.alpha, self.stale);
            self.stale = 0;
        }
        if self.hd_stale != 0 {
            Self::mipmaps(v, &self.hd, self.hd_stale);
            self.hd_stale = 0;
        }
        for img in [&self.array, &self.alpha, &self.hd] {
            v.transition(img, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        }
        let aniso = if v.limits.max_sampler_anisotropy > 1.0 { d.aniso.min(v.limits.max_sampler_anisotropy) } else { 1.0 };
        if aniso != self.aniso {
            match sampler(v, aniso) {
                Ok(s) => {
                    v.trash(Trash::Sampler(std::mem::replace(&mut self.sampler, s)));
                    self.aniso = aniso;
                }
                Err(e) => super::log!("error: vulkan: {e}"),
            }
        }
        // lit smoke: the view's last lights where the fragment shader reads them (places with
        // y down, as view space is here), sent when they changed
        let mut smoke = (0u32, 0f32);
        if let Some((pos, col, focal)) = d.smoke {
            let n = (pos.len() / 4).min(col.len() / 3).min(32);
            let mut texels = vec![0f32; 32 * 2 * 4];
            for i in 0..n {
                texels[4 * i..4 * i + 4].copy_from_slice(&[pos[4 * i], -pos[4 * i + 1], pos[4 * i + 2], pos[4 * i + 3]]);
                texels[128 + 4 * i..128 + 4 * i + 3].copy_from_slice(&col[3 * i..3 * i + 3]);
            }
            if texels != self.smoke_now {
                let bytes: Vec<u8> = texels.iter().flat_map(|x| x.to_le_bytes()).collect();
                match v.upload(&self.smoke_tex, 0, (0, 0, 32, 2), &bytes) {
                    Ok(()) => self.smoke_now = texels,
                    Err(e) => super::log!("error: vulkan: lit smoke: {e}"),
                }
            }
            smoke = (n as u32, focal);
        }
        v.transition(&self.smoke_tex, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let Some((ring, at)) = self.ring_put(v, batch) else { return };
        let key = |depth| Key {
            blend: if depth == 2 { None } else { d.blend },
            gmode: attached.then_some(d.gmode),
            depth: if attached { depth } else { 0 },
            points: d.topology == glow::POINTS,
            samples,
            hdr,
            attached,
        };
        let colour_pass = match self.pipeline(v, key(if d.zk != 0 { 1 } else { 0 })) {
            Ok(p) => p,
            Err(e) => return super::log!("error: vulkan: {e}"),
        };
        let depth_pass = if d.zwrite && attached { self.pipeline(v, key(2)).ok() } else { None };
        if self.begin(v).is_none() {
            return;
        }
        let cmd = v.cmd();
        let dev = &v.device;
        let [vx, vy, vw, vh] = d.viewport;
        let mut pc = [0u32; PUSH as usize / 4];
        let f = |x: f32| x.to_bits();
        pc[0] = f(d.space[0]);
        pc[1] = f(d.space[1]);
        pc[2] = f(d.jitter[0]);
        pc[3] = f(d.jitter[1]);
        pc[4] = f(d.key[0]);
        pc[5] = f(d.key[1]);
        pc[6] = f(d.key[2]);
        pc[8] = d.clamp[0] as u32;
        pc[9] = d.clamp[1] as u32;
        pc[10] = d.mipmaps as u32;
        pc[11] = d.chroma as u32;
        pc[12] = d.linear as u32;
        pc[13] = d.edge as u32;
        pc[14] = d.gmode as u32;
        pc[15] = (d.zk != 0) as u32;
        pc[16] = f(if d.zk != 0 && !d.zwrite { super::zbuffer::TEST_BIAS } else { 0.0 });
        pc[17] = 0;
        pc[18] = d.show_effects as u32;
        pc[19] = smoke.0;
        pc[20] = f(d.target.0 as f32);
        pc[21] = f(d.target.1 as f32);
        pc[22] = f(smoke.1);
        pc[23] = f(super::lights::SMOKE_STRENGTH);
        let push = |pc: &[u32; PUSH as usize / 4]| unsafe {
            let b = std::slice::from_raw_parts(pc.as_ptr() as *const u8, PUSH as usize);
            dev.cmd_push_constants(cmd, self.layout, vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT, 0, b);
        };
        let count = (batch.len() / VERTEX) as u32;
        unsafe {
            dev.cmd_set_viewport(cmd, 0, &[vk::Viewport { x: vx, y: vy, width: vw, height: vh, min_depth: 0.0, max_depth: 1.0 }]);
            dev.cmd_set_scissor(cmd, 0, &[rect]);
            let info = |view| [vk::DescriptorImageInfo::default().sampler(self.sampler).image_view(view).image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            let (i0, i1, i2) = (info(self.array.view), info(self.alpha.view), info(self.hd.view));
            let i3 = [vk::DescriptorImageInfo::default().sampler(v.nearest).image_view(self.smoke_tex.view).image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            let ty = vk::DescriptorType::COMBINED_IMAGE_SAMPLER;
            let writes = [
                vk::WriteDescriptorSet::default().dst_binding(0).descriptor_type(ty).image_info(&i0),
                vk::WriteDescriptorSet::default().dst_binding(1).descriptor_type(ty).image_info(&i1),
                vk::WriteDescriptorSet::default().dst_binding(2).descriptor_type(ty).image_info(&i2),
                vk::WriteDescriptorSet::default().dst_binding(3).descriptor_type(ty).image_info(&i3),
            ];
            v.push_fn.cmd_push_descriptor_set(cmd, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &writes);
            dev.cmd_bind_vertex_buffers(cmd, 0, &[ring], &[at]);
            if let Some(p) = depth_pass {
                // first the depth alone, where the alpha is at least 0.75 when it counts
                // (keyed holes and soft edges leave what is behind visible)
                let mut z = pc;
                z[16] = f(-super::zbuffer::slack());
                z[17] = d.zonly as u32;
                dev.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, p);
                push(&z);
                dev.cmd_draw(cmd, count, 1, 0, 0);
            }
            dev.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, colour_pass);
            push(&pc);
            dev.cmd_draw(cmd, count, 1, 0, 0);
        }
    }

    /// grBufferSwap: the picture resolved (MSAA) into the image shown, the depth emptied for the
    /// next one; the image shown, ready to sample.
    pub fn finish(&mut self, v: &mut Vkr) -> Option<vk::ImageView> {
        let t = self.target.as_ref()?;
        v.end_rendering();
        if let Some(ms) = &t.ms {
            v.transition(ms, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
            v.transition(&t.colour, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
            let cmd = v.cmd();
            let sub = vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1);
            let region = vk::ImageResolve::default().src_subresource(sub).dst_subresource(sub).extent(vk::Extent3D { width: t.w, height: t.h, depth: 1 });
            unsafe { v.device.cmd_resolve_image(cmd, ms.image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, t.colour.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &[region]) };
        }
        clear_depth(v, t);
        v.transition(&t.colour, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        Some(t.colour.view)
    }

    pub fn close(&mut self, v: &mut Vkr) {
        v.end_rendering();
        self.post.close(v);
        if let Some(([a, b], n)) = self.ao.take() {
            for i in [a, b, n] {
                v.trash(Trash::Img(i));
            }
        }
        for i in self.light_tex.take().into_iter().chain(self.heat_tex.take()).chain(self.rays.take()).chain(self.motion.take()).chain(self.motion_last.take()).chain(self.dlss.take().into_iter().flatten()).chain(self.bloom.drain(..)) {
            v.trash(Trash::Img(i));
        }
        if let Some(t) = self.target.take() {
            v.trash(Trash::Img(t.colour));
            if let Some(m) = t.ms {
                v.trash(Trash::Img(m));
            }
            if let Some((g, z)) = t.gbuf {
                v.trash(Trash::Img(g));
                v.trash(Trash::Img(z));
            }
        }
        for (_, p) in self.pipelines.drain() {
            v.trash(Trash::Pipeline(p));
        }
        let dummy = || Img {
            image: vk::Image::null(),
            memory: vk::DeviceMemory::null(),
            view: vk::ImageView::null(),
            w: 0,
            h: 0,
            format: vk::Format::UNDEFINED,
            levels: 0,
            layers: 0,
            samples: vk::SampleCountFlags::TYPE_1,
            layout: std::cell::Cell::new(vk::ImageLayout::UNDEFINED),
        };
        for img in [std::mem::replace(&mut self.array, dummy()), std::mem::replace(&mut self.alpha, dummy()), std::mem::replace(&mut self.hd, dummy())] {
            v.trash(Trash::Img(img));
        }
        for b in std::mem::replace(&mut self.ring, [dummy_buf(), dummy_buf()]) {
            v.trash(Trash::Buf(b));
        }
        v.trash(Trash::Sampler(self.sampler));
        v.trash(Trash::Sampler(self.smap_sampler));
        v.trash(Trash::Pipeline(self.smap_pipeline));
        v.trash(Trash::Img(std::mem::replace(&mut self.smap, dummy())));
        // (the layouts are few and small: kept)
        let _ = (self.set_layout, self.smap_layout);
    }
}

/// The batched vertices' layout (`VERTEX` words each; as `glide::vertex_layout` for OpenGL).
fn vertex_input() -> ([vk::VertexInputBindingDescription; 1], [vk::VertexInputAttributeDescription; 8]) {
    let vb = [vk::VertexInputBindingDescription::default().binding(0).stride(4 * VERTEX as u32).input_rate(vk::VertexInputRate::VERTEX)];
    let a = |location, format, offset| vk::VertexInputAttributeDescription::default().location(location).binding(0).format(format).offset(offset);
    let f2 = vk::Format::R32G32_SFLOAT;
    let f4 = vk::Format::R32G32B32A32_SFLOAT;
    let attrs = [
        a(0, f2, 0),
        a(1, f4, 8),
        a(2, f2, 24),
        a(3, f4, 32),
        a(4, vk::Format::R32G32B32A32_UINT, 48),
        a(5, f4, 64),
        a(6, vk::Format::R32_SFLOAT, 80),
        a(7, vk::Format::R32_UINT, 84),
    ];
    (vb, attrs)
}

fn dummy_buf() -> Buf {
    Buf { buf: vk::Buffer::null(), memory: vk::DeviceMemory::null(), size: 0, ptr: std::ptr::null_mut() }
}

/// The textures' sampler: trilinear, clamped, with this anisotropy (1: none).
fn sampler(v: &Vkr, aniso: f32) -> Result<vk::Sampler, String> {
    unsafe {
        v.device
            .create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .anisotropy_enable(aniso > 1.0)
                    .max_anisotropy(aniso)
                    .max_lod(vk::LOD_CLAMP_NONE),
                None,
            )
            .map_err(err("sampler"))
    }
}

fn clear_colour(v: &mut Vkr, img: &Img, c: [f32; 4]) {
    v.transition(img, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
    let cmd = v.cmd();
    let range = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1);
    unsafe { v.device.cmd_clear_color_image(cmd, img.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &vk::ClearColorValue { float32: c }, &[range]) };
}

/// The depth attachment and buffer emptied (no depth: nothing to occlude).
fn clear_depth(v: &mut Vkr, t: &Target) {
    let Some((g, z)) = &t.gbuf else { return };
    clear_colour(v, g, [0.0; 4]);
    v.transition(z, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
    let cmd = v.cmd();
    let range = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::DEPTH).level_count(1).layer_count(1);
    unsafe { v.device.cmd_clear_depth_stencil_image(cmd, z.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &vk::ClearDepthStencilValue { depth: 1.0, stencil: 0 }, &[range]) };
}

/// A box of the target (GL's: x, y from below, w, h) in Vulkan's terms, cut to the target; None
/// when empty.
pub(super) fn rect(b: [i32; 4], (tw, th): (u32, u32)) -> Option<vk::Rect2D> {
    let [x, y, w, h] = b;
    let top = th as i32 - y - h;
    let (x0, y0) = (x.max(0), top.max(0));
    let w = (w - (x0 - x)).min(tw as i32 - x0);
    let h = (h - (y0 - top)).min(th as i32 - y0);
    (w > 0 && h > 0).then(|| vk::Rect2D { offset: vk::Offset2D { x: x0, y: y0 }, extent: vk::Extent2D { width: w as u32, height: h as u32 } })
}

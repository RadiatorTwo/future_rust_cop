#version 450
// The sun's shadow map: a caster's texels that let the light through are cut (shadows.rs's
// CASTER_FS for OpenGL). Only the depth is written.
// glslc -O shaders/shadow.frag -o shaders/shadow_frag.spv
layout(set = 0, binding = 0) uniform sampler2DArray tex;     // rgb * coverage, coverage
layout(set = 0, binding = 1) uniform sampler2DArray tex_a;   // alpha * coverage, alpha * (1 - coverage)
layout(location = 0) noperspective in vec2 st;
layout(location = 1) flat in vec4 key;      // the chroma key (rgb) and whether it is on (a)
layout(location = 2) flat in uvec4 vmode;
layout(location = 3) flat in vec4 st_box;
void main() {
    if (((vmode.z >> 2) & 1u) == 0u) return;
    int layer = int((vmode.z >> 8) & 0xffu);
    ivec2 s = ivec2(vmode.w & 0xffffu, vmode.w >> 16);
    ivec2 lo = ivec2(floor(st_box.xy));
    ivec2 p = clamp(ivec2(floor(st)), lo, max(ivec2(ceil(st_box.zw)) - 1, lo));
    p = ((p % s) + s) % s;
    vec4 c = texelFetch(tex, ivec3(p, layer), 0);
    vec4 a = texelFetch(tex_a, ivec3(p, layer), 0);
    // keyed out: no coverage where keying is on
    if (key.a > 0.5 && c.a < 0.5) discard;
    // the alpha combine takes the texture's alpha: cut where it is low
    uint other = (vmode.y >> 24) & 255u;
    if (other == 1u && a.r + a.g < 0.5) discard;
}

#version 450
// A picture over the view's box as it is (`vglide::Gpu::rt_debug`: the rays' debug picture).
// glslc -O shaders/show.frag -o shaders/show_frag.spv
layout(set = 0, binding = 0) uniform sampler2D tex;
layout(location = 0) out vec4 o;
void main() {
    o = vec4(texelFetch(tex, ivec2(gl_FragCoord.xy), 0).rgb, 1.0);
}

#version 450
#extension GL_GOOGLE_include_directive : require
// The view's depth into the rays' image (`vglide::Gpu::sun_rays`): R the depth (multisampled:
// sample 0), where rt_shadow.comp reads it and writes its shares beside it.
// glslc -O shaders/rt_depth.frag -o shaders/rt_depth_frag.spv; with -DMS: shaders/rt_depth_ms_frag.spv
layout(push_constant) uniform PC {
    ivec2 size;
    float focal;
} pc;
#include "post_common.glsl"
layout(location = 0) out vec4 o;
void main() {
    o = vec4(G(ivec2(gl_FragCoord.xy)).r, 0.0, 1.0, 0.0);
}

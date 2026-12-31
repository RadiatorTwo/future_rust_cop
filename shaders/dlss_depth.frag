#version 450
#extension GL_GOOGLE_include_directive : require
// DLSS's depth (`vglide::Gpu::dlss`): near / z from the G-buffer's z, inverted (0 far or
// nothing drawn, 1 at the near plane).
// glslc -O shaders/dlss_depth.frag -o shaders/dlss_depth_frag.spv; with -DMS: shaders/dlss_depth_ms_frag.spv
layout(push_constant) uniform PC {
    ivec2 size;
    float focal;
    float near;
} pc;
#include "post_common.glsl"
layout(location = 0) out vec4 o;
void main() {
    float z = G(ivec2(gl_FragCoord.xy)).r;
    o = vec4(z > 0.0 ? min(pc.near / z, 1.0) : 0.0);
}

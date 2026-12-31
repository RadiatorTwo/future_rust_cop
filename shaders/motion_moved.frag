#version 450
#extension GL_GOOGLE_include_directive : require
// motion.rs's MOVED_FS: a moved thing's vector, where the game's depth is the triangle's.
// glslc -O shaders/motion_moved.frag -o shaders/motion_moved_frag.spv; with -DMS: shaders/motion_moved_ms_frag.spv
layout(push_constant) uniform PC {
    ivec2 size;
    float focal;
    float pad;
    vec2 ks;
    vec2 jn;
} pc;
#include "post_common.glsl"
layout(location = 0) in vec3 l;
layout(location = 1) in float z;
layout(location = 0) out vec4 o;
void main() {
    float d = G(ivec2(gl_FragCoord.xy)).r;
    // the game shows something else here (in front of it)
    if (d <= 0.0 || abs(d - z) > 0.01 * z + 4.0) discard;
    vec2 s = gl_FragCoord.xy - pc.jn;
    vec2 s0 = l.z > 1.0 ? vec2(l.x * pc.ks.y, -l.y) * pc.focal / l.z + vec2(pc.size) * 0.5 : s;
    o = vec4(s0 - s, 0.0, 1.0);
}

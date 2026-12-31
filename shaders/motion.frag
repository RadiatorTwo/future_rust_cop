#version 450
#extension GL_GOOGLE_include_directive : require
// The camera's motion vectors (motion.rs's MOTION_FS): per pixel where the point it shows was in
// the last picture, in pixels (last minus now; rows from the top, as the pictures here).
// glslc -O shaders/motion.frag -o shaders/motion_frag.spv; with -DMS: shaders/motion_ms_frag.spv
layout(push_constant) uniform PC {
    ivec2 size;
    float focal;
    float pad;
    // from this picture's camera space into the last's (columns; the cameras' space: y up, x
    // unscaled), and its offset
    vec4 m0;
    vec4 m1;
    vec4 m2;
    vec4 off;
    vec2 ks;        // widescreen's k now, in the last picture
    vec2 jn;        // this picture's jitter in pixels: taken out
} pc;
#include "post_common.glsl"
layout(location = 0) out vec4 o;
void main() {
    ivec2 q = ivec2(gl_FragCoord.xy);
    float z = G(q).r;
    // the place on the screen without the jitter of the point the pixel shows
    vec2 s = vec2(q) + 0.5 - pc.jn;
    // camera space (unscaled x, y up); no depth: infinitely far
    vec3 c = z > 0.0 ? P(s, z) : P(s, 1.0) * 1.0e6;
    c.x /= pc.ks.x;
    c.y = -c.y;
    vec3 c0 = mat3(pc.m0.xyz, pc.m1.xyz, pc.m2.xyz) * c + (z > 0.0 ? pc.off.xyz : vec3(0.0));
    vec2 s0 = c0.z > 1.0 ? vec2(c0.x * pc.ks.y, -c0.y) * pc.focal / c0.z + vec2(pc.size) * 0.5 : s;
    o = vec4(s0 - s, 0.0, 1.0);
}

#version 450
// FCOP_GBUFFER=reproject (motion.rs's CHECK_FS): the last picture moved by the vectors, less
// this one (4 times): black where they are right.
// glslc -O shaders/motion_check.frag -o shaders/motion_check_frag.spv
layout(push_constant) uniform PC {
    ivec2 size;
    vec2 jn;        // the jitter of this picture and the last (pixels)
    vec2 jl;
} pc;
layout(set = 0, binding = 1) uniform sampler2D mv;
layout(set = 0, binding = 2) uniform sampler2D now;
layout(set = 0, binding = 3) uniform sampler2D last;
layout(location = 0) out vec4 o;
void main() {
    ivec2 q = ivec2(gl_FragCoord.xy);
    // the vectors are without jitter: the last picture was drawn with its own
    vec2 s = (vec2(q) + 0.5 - pc.jn + pc.jl + texelFetch(mv, q, 0).rg) / vec2(pc.size);
    vec3 c = texelFetch(now, q, 0).rgb;
    vec3 l = texture(last, s).rgb;
    o = vec4(any(lessThan(s, vec2(0.0))) || any(greaterThan(s, vec2(1.0))) ? vec3(0.0, 0.0, 0.3) : abs(c - l) * 4.0, 1.0);
}

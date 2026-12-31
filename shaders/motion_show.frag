#version 450
// FCOP_GBUFFER=motion (motion.rs's SHOW_FS): the vectors' direction as a hue (as GL shows it:
// up is up), their length (up to 16 pixels) as brightness; still: grey.
// glslc -O shaders/motion_show.frag -o shaders/motion_show_frag.spv
layout(set = 0, binding = 1) uniform sampler2D mv;
layout(location = 0) out vec4 o;
vec3 hue(float h) {
    return clamp(abs(fract(h + vec3(0.0, 2.0, 1.0) / 3.0) * 6.0 - 3.0) - 1.0, 0.0, 1.0);
}
void main() {
    vec2 v = texelFetch(mv, ivec2(gl_FragCoord.xy), 0).rg;
    float len = length(v);
    vec3 c = len < 0.05 ? vec3(0.2) : hue(atan(-v.y, v.x) / 6.2831853 + 0.5) * clamp(len / 16.0, 0.15, 1.0);
    o = vec4(c, 1.0);
}

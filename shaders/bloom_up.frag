#version 450
// Bloom's way up (bloom.rs's UP_FS): a 3x3 tent of the level below, added to this one (or to
// the picture) by the pass's blending; `strength` scales.
// glslc -O shaders/bloom_up.frag -o shaders/bloom_up_frag.spv
layout(push_constant) uniform PC {
    vec2 dst_size;  // this level's size
    float strength;
} pc;
layout(set = 0, binding = 1) uniform sampler2D src;
layout(location = 0) out vec4 o;
void main() {
    vec2 uv = gl_FragCoord.xy / pc.dst_size;
    vec2 t = 1.0 / vec2(textureSize(src, 0));
    vec3 r = texture(src, uv).rgb * 4.0;
    r += (texture(src, uv + vec2(t.x, 0.0)).rgb + texture(src, uv - vec2(t.x, 0.0)).rgb
        + texture(src, uv + vec2(0.0, t.y)).rgb + texture(src, uv - vec2(0.0, t.y)).rgb) * 2.0;
    r += texture(src, uv + t).rgb + texture(src, uv - t).rgb
        + texture(src, uv + vec2(t.x, -t.y)).rgb + texture(src, uv + vec2(-t.x, t.y)).rgb;
    o = vec4(r / 16.0 * pc.strength, 1.0);
}

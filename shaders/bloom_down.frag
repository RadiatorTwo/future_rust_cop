#version 450
// Bloom's way down (bloom.rs's DOWN_FS): 13 taps (Jimenez 2014) of the level above.
// glslc -O shaders/bloom_down.frag -o shaders/bloom_down_frag.spv
layout(set = 0, binding = 1) uniform sampler2D src;
layout(location = 0) out vec4 o;
void main() {
    vec2 t = 1.0 / vec2(textureSize(src, 0));
    vec2 uv = gl_FragCoord.xy * t * 2.0;
    vec3 a = texture(src, uv + t * vec2(-2.0, 2.0)).rgb;
    vec3 b = texture(src, uv + t * vec2(0.0, 2.0)).rgb;
    vec3 c = texture(src, uv + t * vec2(2.0, 2.0)).rgb;
    vec3 d = texture(src, uv + t * vec2(-2.0, 0.0)).rgb;
    vec3 e = texture(src, uv).rgb;
    vec3 f = texture(src, uv + t * vec2(2.0, 0.0)).rgb;
    vec3 g = texture(src, uv + t * vec2(-2.0, -2.0)).rgb;
    vec3 h = texture(src, uv + t * vec2(0.0, -2.0)).rgb;
    vec3 i = texture(src, uv + t * vec2(2.0, -2.0)).rgb;
    vec3 j = texture(src, uv + t * vec2(-1.0, 1.0)).rgb;
    vec3 k = texture(src, uv + t * vec2(1.0, 1.0)).rgb;
    vec3 l = texture(src, uv + t * vec2(-1.0, -1.0)).rgb;
    vec3 m = texture(src, uv + t * vec2(1.0, -1.0)).rgb;
    vec3 r = e * 0.125 + (a + c + g + i) * 0.03125 + (b + d + f + h) * 0.0625 + (j + k + l + m) * 0.125;
    o = vec4(r, 1.0);
}

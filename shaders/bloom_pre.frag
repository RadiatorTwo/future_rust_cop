#version 450
#extension GL_GOOGLE_include_directive : require
// Bloom's first pass (bloom.rs's PRE_FS): the bright part of the view's picture at half
// resolution, by a soft threshold that is lower where an additive effect was drawn (the depth
// attachment's mask).
// glslc -O shaders/bloom_pre.frag -o shaders/bloom_pre_frag.spv; with -DMS: shaders/bloom_pre_ms_frag.spv
layout(push_constant) uniform PC {
    ivec2 size;
    float focal;
    float threshold;
    float knee;
    float effect_threshold;
} pc;
#include "post_common.glsl"
layout(set = 0, binding = 1) uniform sampler2D picture;
layout(location = 0) out vec4 o;
float bright(vec3 c, float t) {
    float b = max(c.r, max(c.g, c.b));
    float s = clamp(b - t + pc.knee, 0.0, 2.0 * pc.knee);
    s = s * s / (4.0 * pc.knee + 1e-4);
    return max(s, b - t) / max(b, 1e-4);
}
void main() {
    // one half-resolution pixel: 2x2 full-resolution pixels, each by its own threshold
    ivec2 q = ivec2(gl_FragCoord.xy) * 2;
    vec3 sum = vec3(0.0);
    for (int i = 0; i < 4; i++) {
        ivec2 p = q + ivec2(i & 1, i >> 1);
        vec3 c = texelFetch(picture, clamp(p, ivec2(0), pc.size - 1), 0).rgb;
        float m = clamp(G(p).g, 0.0, 1.0);
        float t = mix(pc.threshold, pc.effect_threshold, m);
        // weighted by 1 / (1 + brightness): one bright pixel does not flicker as a blob
        float w = 1.0 / (1.0 + max(c.r, max(c.g, c.b)));
        sum += c * bright(c, t) * w;
    }
    o = vec4(sum * 0.25 * 2.0, 1.0);
}

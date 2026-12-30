#version 450
#extension GL_GOOGLE_include_directive : require
// The picture times the AO and the sun's light (ao.rs's APPLY_FS): the half-resolution pass's,
// and per pixel the shadow map's, or the rays' (raytrace.rs: the sun's share and the AO's).
// glslc -O shaders/ao_apply.frag -o shaders/ao_apply_frag.spv; with -DMS: shaders/ao_apply_ms_frag.spv
layout(push_constant) uniform PC {
    ivec2 size;
    float focal;
    float strength;
    int show;       // 0 the AO as a factor, 1 the depth, 2 the AO alone
    int use_half;   // the half-resolution pass ran
    int use_sun;    // the sun's shadow per pixel: 1 the map (sun_map.glsl), 2 traced by rays
    int staps;
    vec4 sx;
    vec4 sy;
    vec4 sz;        // w: the map's shadow's strength
    vec4 srect;
    vec2 sdepth;
    layout(offset = 104) int use_rtao;  // the AO from rmask's B
    layout(offset = 112) vec4 rsun;     // traced: toward the sun (view space, y down), w the shadow's strength
} pc;
#include "post_common.glsl"
#include "sun_map.glsl"
layout(set = 0, binding = 1) uniform sampler2D ao;
// traced: R the depth, G the share of rays toward the sun blocked plus 2 * the lights' bits,
// B the AO's share open (already blurred by the rays' pass)
layout(set = 0, binding = 4) uniform sampler2D rmask;
layout(location = 0) out vec4 o;
// traced: the share of rays blocked, filtered over 5x5 pixels on this surface (each pixel turns
// its rays into the sun disc otherwise: noise); x the sun's share, y the AO's share open
float share(float g) { return g - 2.0 * floor(g * 0.5); }
vec2 traced(ivec2 q, float z) {
    ivec2 size = textureSize(rmask, 0);
    float tol = 0.02 * z + 4.0;
    vec2 sum = vec2(0.0);
    float wsum = 0.0;
    for (int j = -2; j <= 2; j++)
        for (int i = -2; i <= 2; i++) {
            vec3 m = texelFetch(rmask, clamp(q + ivec2(i, j), ivec2(0), size - 1), 0).rgb;
            float w = m.r > 0.0 ? max(1.0 - abs(m.r - z) / tol, 0.0) : 0.0;
            sum += vec2(share(m.g), m.b) * w;
            wsum += w;
        }
    vec3 m = texelFetch(rmask, q, 0).rgb;
    return wsum > 1e-4 ? sum / wsum : vec2(share(m.g), m.b);
}
void main() {
    ivec2 q = ivec2(gl_FragCoord.xy);
    vec2 g = G(q);
    float z = g.r;
    if (pc.show == 1) { o = vec4(vec3(z > 0.0 ? exp(-z / 6000.0) : 0.0), 1.0); return; }
    float v = 1.0;
    if (z > 0.0 && pc.use_half != 0) {
        float zr = G(q + ivec2(1, 0)).r, zl = G(q - ivec2(1, 0)).r;
        float zu = G(q + ivec2(0, 1)).r, zd = G(q - ivec2(0, 1)).r;
        float dr = zr > 0.0 ? abs(zr - z) : 1e9, dl = zl > 0.0 ? abs(zl - z) : 1e9;
        float du = zu > 0.0 ? abs(zu - z) : 1e9, dd = zd > 0.0 ? abs(zd - z) : 1e9;
        float tol = 0.02 * z + 2.0 * min(min(dr, dl) + min(du, dd), 0.1 * z);
        ivec2 hs = textureSize(ao, 0);
        vec2 h = (vec2(q) + 0.5) * 0.5 - 0.5;
        ivec2 b = ivec2(floor(h));
        vec2 f = h - floor(h);
        vec2 sum = vec2(0.0);
        float wsum = 0.0;
        for (int k = 0; k < 4; k++) {
            ivec2 o2 = ivec2(k & 1, k >> 1);
            ivec2 c = clamp(b + o2, ivec2(0), hs - 1);
            float zc = G(c * 2).r;
            float w = (o2.x == 1 ? f.x : 1.0 - f.x) * (o2.y == 1 ? f.y : 1.0 - f.y);
            w *= zc > 0.0 ? max(1.0 - abs(zc - z) / tol, 0.0) : 0.0;
            sum += texelFetch(ao, c, 0).rg * w;
            wsum += w;
        }
        vec2 a = sum / max(wsum, 1e-6);
        if (wsum < 1e-4) {
            float best = 1e30;
            for (int j = -1; j <= 2; j++)
                for (int i = -1; i <= 2; i++) {
                    ivec2 c = clamp(b + ivec2(i, j), ivec2(0), hs - 1);
                    float zc = G(c * 2).r;
                    float d = zc > 0.0 ? abs(zc - z) : 1e29;
                    if (d < best) { best = d; a = texelFetch(ao, c, 0).rg; }
                }
            if (best >= 1e29) a = vec2(1.0);
        }
        v = a.r * a.g;
    }
    if (z > 0.0 && pc.use_sun != 0) {
        vec3 p = P(vec2(q), z);
        vec3 n = N(q, z, p, 1);
        if (pc.use_sun == 2) {
            // faces turned away and those the sun grazes are the game's own shading, as the map's
            vec2 t = traced(q, z);
            v *= 1.0 - pc.rsun.w * t.x * smoothstep(0.02, 0.15, dot(n, normalize(pc.rsun.xyz)));
            // (squared: the plain share open was much weaker than the SSAO it replaces)
            if (pc.use_rtao != 0) v *= t.y * t.y;
        } else {
            v *= 1.0 - pc.sz.w * sun_shadow(p, n);
        }
    }
    if (pc.show == 2) { o = vec4(vec3(v), 1.0); return; }
    o = vec4(vec3(mix(1.0, v, pc.strength * (1.0 - clamp(g.g, 0.0, 1.0)))), 1.0);
}

#version 450
#extension GL_GOOGLE_include_directive : require
// The heat shimmer (heat.rs's HEAT_FS): pixels near a source read the view's copied picture a
// few pixels off. The sources are GL's (pixels from the bottom left): `f` counts as GL does.
// glslc -O shaders/heat.frag -o shaders/heat_frag.spv; with -DMS: shaders/heat_ms_frag.spv
layout(push_constant) uniform PC {
    ivec2 size;
    float focal;
    int count;
    float t;        // seconds
    float amp;      // the largest offset in pixels
} pc;
#include "post_common.glsl"
layout(set = 0, binding = 1) uniform sampler2D picture;
// row 0: x, y (pixels from the bottom left), z, radius (pixels); row 1: r not 0 for a fire
layout(set = 0, binding = 5) uniform sampler2D sources;
layout(location = 0) out vec4 o;
void main() {
    vec2 f = vec2(gl_FragCoord.x, float(pc.size.y) - gl_FragCoord.y);
    float zq = G(ivec2(gl_FragCoord.xy)).r;
    vec2 off = vec2(0.0);
    for (int i = 0; i < pc.count; i++) {
        vec4 src = texelFetch(sources, ivec2(i, 0), 0);
        vec2 d = f - src.xy;
        float r = src.w;
        bool hot = texelFetch(sources, ivec2(i, 1), 0).r != 0.0;
        // heat rises: above a fire, a taller shimmer
        if (hot) {
            d.y -= 0.7 * r;
            d.y *= 0.6;
            r *= 1.3;
        }
        float w = 1.0 - length(d) / r;
        if (w <= 0.0) continue;
        // in front of the source: sharp
        float rw = src.w * src.z / pc.focal;
        if (zq > 0.0 && zq < src.z - rw) continue;
        // the waves move with the source (on the screen they ran past a moving one: faster)
        vec2 p = (f - src.xy) / max(src.w * 0.35, 6.0);
        float rise = hot ? pc.t * 4.0 : 0.0;
        vec2 n = vec2(sin(p.y * 2.3 - rise * 2.0 + pc.t * 11.0) + sin(p.x * 1.1 + pc.t * 7.0),
                      cos(p.x * 1.9 - pc.t * 9.8) + sin(p.y * 1.4 - rise * 3.0 + pc.t * 8.3)) * 0.25;
        off += n * w * w * pc.amp;
    }
    if (dot(off, off) < 0.09) discard;
    // (back to rows from the top)
    vec2 s = f + off;
    s.y = float(pc.size.y) - s.y;
    // not a nearer thing pulled into the shimmer
    float zs = G(ivec2(s)).r;
    if (zs > 0.0 && (zq <= 0.0 || zs < zq * 0.9)) discard;
    o = vec4(texture(picture, s / vec2(pc.size)).rgb, 1.0);
}

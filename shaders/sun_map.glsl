// The sun's shadow from its map (as shadows.rs's SUN_GLSL for OpenGL), after post_common.glsl.
// Needs the pass's push constants `pc` with sx, sy, sz (xyz: the sun's axes in view space, y
// down; sx.w: how far shadows reach, sy.w: the taps' spacing in texels), srect (the map's box),
// sdepth (its depth range) and staps (the lookup's taps: (2 staps + 1)²).
layout(set = 0, binding = 2) uniform sampler2DShadow smap;
// how much of p (normal n) is in the sun's shadow, 0...1
float sun_shadow(vec3 p, vec3 n) {
    // faces turned away are the game's own shading
    float ndl = dot(n, -pc.sz.xyz);
    if (ndl <= 0.02) return 0.0;
    vec2 texel = (pc.srect.zw - pc.srect.xy) / vec2(textureSize(smap, 0));
    // off the surface by a texel or two (against acne), more where the sun grazes it
    vec3 o = p + n * (2.0 * max(texel.x, texel.y) / max(ndl, 0.25));
    vec3 l = vec3(dot(o, pc.sx.xyz), dot(o, pc.sy.xyz), dot(o, pc.sz.xyz));
    vec2 uv = (l.xy - pc.srect.xy) / (pc.srect.zw - pc.srect.xy);
    if (any(lessThan(uv, vec2(0.0))) || any(greaterThan(uv, vec2(1.0)))) return 0.0;
    float d = (l.z - pc.sdepth.x) / (pc.sdepth.y - pc.sdepth.x) - 0.001;
    vec2 t = pc.sy.w / vec2(textureSize(smap, 0));
    float lit = 0.0;
    for (int j = -pc.staps; j <= pc.staps; j++)
        for (int i = -pc.staps; i <= pc.staps; i++)
            lit += texture(smap, vec3(uv + vec2(i, j) * t, d));
    float k = float(2 * pc.staps + 1);
    // faces the sun grazes are mostly the game's own shading: faded in (they striped)
    return (1.0 - lit / (k * k)) * smoothstep(0.02, 0.15, ndl) * (1.0 - smoothstep(0.8 * pc.sx.w, pc.sx.w, p.z));
}

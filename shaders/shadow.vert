#version 450
// The sun's shadow map (`vglide.rs`): a caster's vertex seen from the sun, as shadows.rs's
// CASTER_VS for OpenGL. View space has y down here, as in the other Vulkan passes: the axes come
// with their y flipped by the CPU, so the map's box and depth range are the same as OpenGL's.
// glslc -O shaders/shadow.vert -o shaders/shadow_vert.spv
layout(push_constant) uniform PC {
    vec2 space;     // the vertices' units
    vec2 size;      // the target in pixels
    vec4 ax;        // the sun's axes in view space; ax.w: the focal length
    vec4 ay;
    vec4 az;
    vec4 rect;
    vec2 drange;
} pc;
layout(location = 0) in vec2 pos;
layout(location = 2) in vec2 tc;
layout(location = 3) in vec4 kc;
layout(location = 4) in uvec4 mode;
layout(location = 5) in vec4 box;
layout(location = 6) in float z;
layout(location = 0) noperspective out vec2 st;
layout(location = 1) flat out vec4 key;
layout(location = 2) flat out uvec4 vmode;
layout(location = 3) flat out vec4 st_box;
void main() {
    st = tc;
    key = kc;
    vmode = mode;
    st_box = box;
    // as post_common.glsl's P: target pixels from the top, the camera at the centre
    vec2 q = pos / pc.space * pc.size;
    vec3 p = vec3((q - 0.5 * pc.size) * z / pc.ax.w, z);
    vec3 l = vec3(dot(p, pc.ax.xyz), dot(p, pc.ay.xyz), dot(p, pc.az.xyz));
    vec2 xy = (l.xy - pc.rect.xy) / (pc.rect.zw - pc.rect.xy) * 2.0 - 1.0;
    gl_Position = vec4(xy, (l.z - pc.drange.x) / (pc.drange.y - pc.drange.x), 1.0);
}

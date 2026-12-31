#version 450
// FCOP_GBUFFER=scene: the view's scene as lines (`scene::lines`), their ends in clip space.
// glslc -O shaders/lines.vert -o shaders/lines_vert.spv
layout(location = 0) in vec2 pos;
void main() {
    gl_Position = vec4(pos, 0.0, 1.0);
}

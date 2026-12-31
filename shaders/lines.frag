#version 450
// glslc -O shaders/lines.frag -o shaders/lines_frag.spv
layout(push_constant) uniform PC {
    vec4 tint;
} pc;
layout(location = 0) out vec4 o;
void main() {
    o = pc.tint;
}

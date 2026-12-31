#version 450
// A moved thing's triangles over the camera's motion vectors (motion.rs's MOVED_VS): the corner
// as the picture has it (clip space, made by `vglide::Gpu::motion`) and in the last picture's
// camera space (x unscaled, y up).
// glslc -O shaders/motion_moved.vert -o shaders/motion_moved_vert.spv
layout(location = 0) in vec4 clip;
layout(location = 1) in vec3 last;
layout(location = 0) out vec3 l;
layout(location = 1) out float z;
void main() {
    l = last;
    z = clip.w;
    gl_Position = clip;
}

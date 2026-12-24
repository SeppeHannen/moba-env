#version 330
uniform mat4 projection;
uniform float extent;
out vec2 uv;
void main(){
    uv=vec2(gl_VertexID%2,gl_VertexID/2)*2.-.5;
    gl_Position=projection*vec4(uv*extent,0.,1.);
}

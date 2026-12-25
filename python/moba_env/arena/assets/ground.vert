#version 330
uniform mat4 projection;
uniform vec4 fogTransform;
out vec2 fogUV;
uniform float extent;
out vec2 uv;
void main(){
    uv=vec2(gl_VertexID%2,gl_VertexID/2)*2.-.5;
    fogUV=uv*extent*fogTransform.xy+fogTransform.zw;
    gl_Position=projection*vec4(uv*extent,0.,1.);
}

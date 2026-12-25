#version 330
uniform sampler2D scene;
in vec2 uv;
out vec4 result;
void main(){
    result=texture(scene,uv);
}

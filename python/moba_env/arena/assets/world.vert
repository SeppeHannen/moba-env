#version 330
uniform mat4 projection;
uniform vec4 fogTransform;
out vec2 fogUV;
uniform mat4 bones[9];
uniform bool shadow;
uniform float outline;
in vec3 vertex;
in vec3 normal;
in vec3 pigment;
in float joint;
in vec4 placement;
in vec4 appearance;
out vec3 color;
out vec3 direction;
out float height;
void main(){
    mat4 bone=bones[int(joint)];
    vec3 local=(bone*vec4(vertex,1.)).xyz;
    vec3 n=mat3(bone)*normal;
    float c=cos(appearance.x),s=sin(appearance.x);
    mat2 yaw=mat2(c,s,-s,c);
    local.xy=yaw*local.xy;
    n.xy=yaw*n.xy;
    vec3 p=placement.xyz+placement.w*(local+outline*n);
    if(shadow){
        p.xy+=vec2(.36,-.21)*p.z;
        p.z=0.;
    }
    fogUV=p.xy*fogTransform.xy+fogTransform.zw;
    gl_Position=projection*vec4(p,1.);
    direction=n;
    color=pigment.r<0.?appearance.yzw:pigment;
    height=local.z;
}

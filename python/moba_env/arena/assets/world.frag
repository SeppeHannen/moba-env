#version 330
uniform sampler2D sight;
uniform vec2 size;
uniform vec3 sun;
uniform bool shadow;
uniform float outline;
uniform vec3 edge;
uniform bool scenery;
in vec3 color;
in vec3 direction;
in float height;
out vec4 result;
void main(){
    if(shadow){result=vec4(.047,.105,.15,.38);return;}
    if(outline>0.){result=vec4(edge,1.);return;}
    vec3 n=normalize(direction);
    float lit=dot(n,sun);
    float top=smoothstep(-.4,.74,lit);
    float rim=pow(1.-abs(dot(n,vec3(0.,-.6,.8))),3.);
    vec3 light=mix(vec3(.48,.54,.75),vec3(1.24,1.14,.99),top);
    vec3 finalColor=color*light*(.78+.22*smoothstep(0.,1.5,height)) + vec3(.2,.19,.16)*rim;
    if(scenery) finalColor=mix(.28*finalColor+vec3(.01,.036,.081),finalColor,texture(sight,gl_FragCoord.xy/size).r);
    result=vec4(finalColor,1.);
}

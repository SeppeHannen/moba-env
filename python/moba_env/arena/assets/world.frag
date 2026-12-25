#version 330
uniform sampler2D sight;
uniform vec2 size;
uniform vec3 sun;
uniform bool shadow;
uniform float outline;
uniform vec3 edge;
uniform bool scenery;
uniform bool inBrush;
in vec3 color;
in vec3 direction;
in float height;
out vec4 result;
void main(){
    if(shadow){result=vec4(.045,.065,.12,mix(.58,.24,smoothstep(.02,2.5,height)));return;}
    // Keep two of each pixel's four depth-tested samples, even on overlapping meshes.
    if(inBrush && ((int(gl_FragCoord.x) + int(gl_FragCoord.y)) & 1) == 0) discard;
    if(outline>0.){result=vec4(edge,1.);return;}
    vec3 n=normalize(direction);
    vec3 key=normalize(sun);
    float lit=dot(n,key);
    float top=smoothstep(-.4,.74,lit);
    float rim=pow(1.-abs(dot(n,vec3(0.,-.6,.8))),3.);
    vec3 light=mix(vec3(.48,.54,.75),vec3(1.24,1.14,.99),top);
    float metallic=smoothstep(.5,.8,color.r)*smoothstep(.48,.78,color.g);
    vec3 halfVector=normalize(key+vec3(0.,-.6,.8));
    float polish=pow(max(0.,dot(n,halfVector)),18.);
    float bounce=smoothstep(.15,.83,-n.z);
    vec3 finalColor=color*light*(.66+.36*smoothstep(.0,1.5,height));
    finalColor+=vec3(.09,.12,.17)*bounce+vec3(.95,.83,.62)*polish*(.065+.36*metallic);
    finalColor+=mix(vec3(.07,.13,.17),vec3(.3,.27,.15),top)*rim;
    if(!scenery) finalColor=mix(finalColor,finalColor*vec3(1.09,1.06,1.12),smoothstep(.5,2.,height));
    if(scenery) finalColor=mix(.28*finalColor+vec3(.01,.036,.081),finalColor,texture(sight,gl_FragCoord.xy/size).r);
    if(inBrush) finalColor=finalColor*vec3(.76,.91,1.)+vec3(.04,.18,.15)*rim;
    result=vec4(finalColor,1.);
}

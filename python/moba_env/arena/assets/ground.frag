#version 330
uniform sampler2D atlas;
uniform sampler2D sight;
uniform sampler2D textureDetail;
uniform vec2 size;
uniform float light;
uniform float time;
in vec2 uv;
out vec4 result;
void main(){
    vec3 base=texture(atlas,uv).rgb;
    float broad=texture(textureDetail,uv*2.).r;
    float grain=texture(textureDetail,uv*18.).r;
    float moss=texture(textureDetail,uv*5.).g;
    vec3 color=base*(.79+.16*broad+.08*grain+.1*moss)*light;
    color+=vec3(.038,.044,-.026)*smoothstep(.68,.92,moss);
    // Low-frequency light and quiet mineral veins keep the fighting surface subdued.
    float pool=texture(textureDetail,uv*.45).g;
    color*=mix(vec3(.84,.9,.99),vec3(1.06,1.02,.92),smoothstep(.08,.98,pool));
    float vein=abs(fract(moss*.69+broad*.36)-.56);
    color+=vec3(.026,.029,.023)*(1.-smoothstep(.003,.055,vein));
    if(base.b>base.r*1.6){
        float wake=sin(uv.y*850.+time*2.7+grain*3.+uv.x*42.);
        float caustic=sin(uv.x*302.-time+sin(uv.y*215.+time*.7)*1.6);
        color+=vec3(.065,.13,.12)*smoothstep(.86,1.,wake)*moss;
        color+=vec3(.02,.068,.071)*smoothstep(.81,1.,caustic)*broad;
    }
    // A coastal shelf outside the authored playable square.
    float coast=max(abs(uv.x-.5),abs(uv.y-.5))-.5;
    if(coast>0.){
        float depth=coast+.007*(broad-.5)+.004*grain;
        float foam=sin(depth*740.-time*2.7+grain*3.);
        color=mix(vec3(.12,.38,.38),vec3(.024,.095,.15),smoothstep(.0,.095,depth));
        color+=vec3(.32,.54,.48)*smoothstep(.62,1.,foam)*(1.-smoothstep(.0,.035,depth));
        color+=vec3(.01,.072,.077)*moss;
        if(coast<.003)color=vec3(.58,.49,.35)*(.44+.51*grain);
        result=vec4(color,1.);
        return;
    }
    float seen=texture(sight,gl_FragCoord.xy/size).r;
    color=mix(color*vec3(.22,.31,.38)+vec3(.018,.035,.075),color,seen);
    result=vec4(color,1.);
}

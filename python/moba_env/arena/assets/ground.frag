#version 330
uniform sampler2D atlas;
uniform sampler2D sight;
uniform sampler2D shadows;
uniform sampler2D textureDetail;
in vec2 fogUV;
uniform float light;
uniform float time;
in vec2 uv;
out vec4 result;
// Four bilinear samples soften subpixel changes along the projected silhouette.
float shadowOpacity(){
    vec2 texel=1./vec2(textureSize(shadows,0));
    vec2 center=gl_FragCoord.xy*texel;
    vec2 offset=texel*.85;
    return .25*(texture(shadows,center+offset).r+texture(shadows,center-offset).r
               +texture(shadows,center+vec2(offset.x,-offset.y)).r
               +texture(shadows,center+vec2(-offset.x,offset.y)).r);
}
void main(){
    // Break up the banks and moss in map space. Leave masonry edges sharp.
    vec2 eddies=texture(textureDetail,uv*.19).rg-.5;
    vec2 flecks=texture(textureDetail,uv*2.7).rg-.5;
    vec3 flatColor=texture(atlas,uv).rgb;
    float foliage=smoothstep(-.05,.08,flatColor.g-flatColor.r);
    vec2 drift=(eddies*.004+flecks*.0018)*foliage;
    vec3 base=texture(atlas,uv+drift).rgb;
    float broad=texture(textureDetail,uv*2.).r;
    float grain=texture(textureDetail,uv*13.).r;
    float moss=texture(textureDetail,uv*5.).g;
    vec3 color=base*(.79+.16*broad+.08*grain+.1*moss)*light;
    color+=vec3(.038,.044,-.026)*smoothstep(.68,.92,moss);
    float grass=smoothstep(.04,.19,base.g-base.r)*(1.-smoothstep(.25,.5,base.b));
    float blades=texture(textureDetail,vec2(uv.x*10.,uv.y*3.)+eddies*.02).r;
    color+=grass*(blades-.5)*vec3(.10,.125,.043);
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
    float seen=texture(sight,fogUV).r;
    color=mix(color*vec3(.39,.46,.54)+vec3(.014,.028,.058),color,seen);
    result=vec4(mix(color,vec3(.045,.065,.12),shadowOpacity()),1.);
}

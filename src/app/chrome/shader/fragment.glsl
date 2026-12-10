#version 300 es
precision highp float;
precision highp int;
out vec4 fragColor;
uniform vec2 uResolution,uCenter;
uniform float uTime,uPlaying;
uniform int uNucleiCount,uRayCount,uDebug;
uniform vec4 uNuclei[6],uShape[6];
uniform vec4 uRays[64],uRayMeta[64],uRayRoots[64];
uniform float uDeformation,uContourThickness,uContourContrast,uArcCoverage;
uniform float uRayThickness,uRayCurvature,uRaySharpness,uRayGlow;
uniform float uRefraction,uDomainWarp,uDistortionScale;
uniform float uGlobalGlow,uAmbientGlow,uExposure,uContrast,uDarkLevel;
uniform vec3 uIdleColorA,uIdleColorB,uColorA,uColorB;
mat2 rotate(float a) {
    float c=cos(a),s=sin(a);
    return mat2(c,-s,s,c);
}
float gauss(float d,float w) {
    float x=d/max(w,.0001);
    return exp2(-1.442695*x*x);
}
float smoothUnion(float a,float b,float k) {
    float h=max(k-abs(a-b),0.0)/k;
    return min(a,b)-h*h*k*.25;
}
vec3 sourceColor(int i) {
    float b=smoothstep(.10,.90,.5+.50*sin(uShape[i].z+uTime*.047));
    vec3 idleC=mix(uIdleColorA,uIdleColorB,b);
    vec3 activeC=mix(uColorA,uColorB,b);
    return mix(idleC,activeC,uPlaying);
}
// All membrane and scattering coordinates pass through the same flowing medium.
// Curl-like cross derivatives keep the folds coherent over several seconds.
vec2 warp(vec2 p) {
    vec2 x=(p-uCenter)*uDistortionScale;
    float t=uTime;
    vec2 w=vec2(sin(x.y*5.1+t*.18)+.48*cos(x.x*3.7+x.y*2.4-t*.11),
    cos(x.x*4.8-t*.14)-.48*cos(x.x*3.7+x.y*2.4-t*.11));
    vec2 f=vec2(sin(x.y*10.1+w.x*.8-t*.13),cos(x.x*9.7+w.y*.6+t*.10));
    return p+uDomainWarp*uDeformation*(w*.043+f*.016)/(1.0+dot(x,x)*.8);
}
// Kept equivalent to surfaceDistance() in JS: ray roots are solved on this surface.
float surface(vec2 q,int i) {
    vec2 v=rotate(uShape[i].x)*(q-uNuclei[i].xy);
    float r=uNuclei[i].z;
    v*=vec2(1.0/uShape[i].y,uShape[i].y);
    float phase=uShape[i].z;
    v.x+=r*.27*uDeformation*sin(v.y/max(r,.02)*2.5+phase+uTime*.13);
    float fold=sin(v.x*13.0+phase+uTime*.19)*cos(v.y*11.0-phase*.7-uTime*.14);
    float d=length(v)-r*(1.0+.22*uDeformation*fold);
    // Neighbour potentials bend each membrane while preserving its identity.
    float pressure=0.0;
    for(int j=0;j<6;j++) {
        if(j>=uNucleiCount)break;
        if(j==i)continue;
        vec2 dv=q-uNuclei[j].xy;
        float rr=uNuclei[j].z;
        pressure+=rr*exp(-dot(dv,dv)/(rr*rr*.85+.0001))*uNuclei[j].w;
    }
    return d+-pressure*.14*uRefraction+pow(1.0-uNuclei[i].w,2.0)*.085;
}
float arcLight(vec2 q,int i) {
    vec2 v=q-uNuclei[i].xy;
    float phase=uShape[i].z;
    float a=dot(v,vec2(cos(phase+uTime*.10),sin(phase+uTime*.10)))/max(uNuclei[i].z,.02);
    float modulation=.51+.37*a+.16*sin(q.x*13.0-q.y*9.0+phase-uTime*.15);
    return smoothstep(1.0-uArcCoverage-.24,1.0-uArcCoverage+.20,modulation);
}
void main() {
    float px=1.0/uResolution.x;
    vec2 p=vec2(gl_FragCoord.x/uResolution.x-.5,(uResolution.y-gl_FragCoord.y)/uResolution.x);
    float frameHeight=uResolution.y/uResolution.x;
    vec2 q=warp(p);
    float ds[6],aa[6],field=4.0;
    vec3 cs[6];
    vec2 center=vec2(0);
    float total=0.0;
    vec3 pigment=vec3(0);
    float pigmentWeight=0.0;
    for(int i=0;i<6;i++) {
        if(i>=uNucleiCount)break;
        ds[i]=surface(q,i);
        aa[i]=max(fwidth(ds[i])*.65,px*.55);
        field=smoothUnion(field,ds[i],.050);
        cs[i]=sourceColor(i);
        float weight=uNuclei[i].w*uNuclei[i].z;
        center+=uNuclei[i].xy*weight;
        total+=weight;
        vec2 v=q-uNuclei[i].xy;
        float cw=uNuclei[i].w*exp(-dot(v,v)*7.0);
        pigment+=cs[i]*cw;
        pigmentWeight+=cw;
    }
    center/=max(total,.001);
    pigment/=max(pigmentWeight,.001);
    vec3 contours=vec3(0),glow=vec3(0),rays=vec3(0),volume=vec3(0);
    for(int i=0;i<6;i++) {
        if(i>=uNucleiCount)break;
        float d=ds[i],life=uNuclei[i].w;
        float other=4.0;
        for(int j=0;j<6;j++) {
            if(j>=uNucleiCount)break;
            if(i!=j)other=min(other,ds[j]);
        }
        float owner=exp(-max(d-field,0.0)*52.0);
        float front=.25+.75*smoothstep(-.085,.045,other);
        float arc=arcLight(q,i);
        float opacity=life*(.018+.982*arc);
        // Subpixel core + small halo: the diffuse light cannot erase the membrane.
        float width=max(.0018*uContourThickness,aa[i]);
        vec3 highlight=mix(cs[i],vec3(1.0,.91,.77),.38);
        float outerLine=owner*gauss(field,width);
        float innerLine=(1.0-owner)*gauss(d,width*1.4)*.46;
        float core=outerLine+innerLine;
        float fringe=owner*gauss(field+.0025,.010+width)+(1.0-owner)*gauss(d,.009)*.32;
        contours+=(highlight*core*.64+cs[i]*fringe*.31)*opacity*uContourContrast;
        glow+=cs[i]*(gauss(d,.020)*.19+gauss(d,.075)*.20)*life*(.24+.76*arc)*front;
        // Absorption inside each lens leaves room for internal membranes and folds.
        float inner=1.0-smoothstep(-.035,.025,d);
        float folds=.62+.24*sin(q.x*8.0+q.y*9.0+uShape[i].z+uTime*.11);
        volume+=cs[i]*(gauss(d+.018,.11)*.21+inner*.075*folds)*life;
    }
    // Each sheet originates at an actual membrane point, following its outward
    // normal. A shared domain bends both the emitting surface and the resulting light.
    // Unequal companion folds produce broad fans with a fine refracted edge.
    for(int j=0;j<64;j++) {
        if(j>=uRayCount)break;
        vec4 ray=uRays[j],meta=uRayMeta[j],root=uRayRoots[j];
        if(ray.w<.001)continue;
        vec2 delta=q-root.xy;
        vec2 direction=root.zw,side=vec2(-direction.y,direction.x);
        float along=dot(delta,direction),len=ray.y;
        float s=clamp(along/max(len,.02),0.0,1.0);
        float tail=1.0-smoothstep(.10,1.0,s);
        float head=smoothstep(-.045,.020,along);
        float curl=uRayCurvature*meta.y*.12*along*along/(.22+abs(along));
        float across=dot(delta,side)-curl;
        float rootWidth=(.006+.045*ray.z)*uRayThickness;
        float width=max(rootWidth*pow(1.0-s,.78)*(1.0+.28*sin(s*3.0+meta.z)),px*.65);
        float spectralSide=meta.w>.5?1.0:-1.0;
        float edge=across-spectralSide*width*.58;
        float edgeWidth=max(width*(.10+.10/uRaySharpness),px*.7);
        float ribbon=gauss(across,width);
        float ridge=gauss(edge,edgeWidth);
        float split=gauss(across+spectralSide*width*.6,width*.35);
        float energy=ray.w*head*tail*(.16+.84*smoothstep(-.045,.045,field));
        vec3 idleC=mix(uIdleColorA,uIdleColorB,meta.x);
        vec3 activeC=mix(uColorA,uColorB,meta.x);
        vec3 c=mix(idleC,activeC,uPlaying);
        rays+=(c*(ribbon*.39+split*.065)+mix(c,vec3(1.0,.9,.80),.20)*ridge*.27)*energy;
        glow+=c*(gauss(across,width*2.3)*.18+gauss(across,width*4.5)*.025)*energy*uRayGlow;
    }
    float h=uResolution.y/uResolution.x;
    float lowerFade=1.0;
    vec2 air=(p-center)*vec2(.65,0.42);
    float falloff=exp(-dot(air,air)*0.65);
    float activeFill=mix(0.18,0.35,uPlaying);
    // Wide screen-fill: a very soft base tint that covers the full canvas
    // so the bottom doesn't appear dead black.
    vec2 airWide=(p-vec2(0.0,h*0.5))*vec2(0.30,0.18);
    float wideFill=exp(-dot(airWide,airWide)*0.45)*0.55;
    vec3 atmosphere=pigment*(falloff*0.75+wideFill+activeFill)*(mix(uAmbientGlow*0.75,uAmbientGlow,uPlaying))*(.35+.65*smoothstep(-.48,.33,p.x));
    vec3 color=(rays+(glow+volume+atmosphere)*uGlobalGlow)*lowerFade;
    if(uDebug==1)color=vec3(1.0-smoothstep(-.025,.025,field))*vec3(.55,.36,.95);
    if(uDebug==2)color=contours;
    if(uDebug==3)color=rays;
    if(uDebug==4)color=(glow+volume+atmosphere)*uGlobalGlow;
    if(uDebug==5) {
        vec2 grid=abs(fract(q*12.0-.5)-.5)/max(fwidth(q*12.0),vec2(.0001));
        color=vec3(.04,.02,.1)+vec3(.40,.22,.8)*(1.0-min(min(grid.x,grid.y),1.0));
    }
    vec3 radiance=max(color,vec3(0))*uExposure*mix(0.75,1.16,uPlaying);
    float peak=max(radiance.r,max(radiance.g,radiance.b));
    color=radiance*((1.0-exp(-peak))/max(peak,.0001));
    if(uDebug==0)color=1.0-(1.0-color)*exp(-contours*uExposure*lowerFade);
    color=pow(max(color,vec3(0)),vec3(uContrast));
    color=max(vec3(0),color-vec3(uDarkLevel*.018*(1.0-uPlaying*0.5)));
    float dither=fract(52.9829189*fract(dot(gl_FragCoord.xy,vec2(.06711056,.00583715))))-.5;
    fragColor=vec4(clamp(color+dither/255.0,0.0,1.0),1.0);
}

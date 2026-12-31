const {sqrt, exp, min, max, floor, sin, cos, imul} = Math
const smooth = t => t*t*(3-2*t)
function hash(x,z) {
  let q=imul(x,73856093)^imul(z,19349663)
  q=imul(q^(q>>>15),0x7feb352d)
  return ((q^(q>>>13))>>>0)/4294967296
}
function noise(x,z) {
  const i=floor(x),j=floor(z), a=smooth(x-i), b=smooth(z-j)
  return ((1-a)*hash(i,j)+a*hash(i+1,j))*(1-b)+((1-a)*hash(i,j+1)+a*hash(i+1,j+1))*b-.5
}

function sky(ctx,w,h,pole) {
  for(let i=0;i<w*.062;i++){
    const x=hash(i,1)*w, y=hash(i,2)*h
    if(x<w*.53 && y<h*.6)continue
    ctx.fillStyle='rgba(183,213,255,'+(.2+hash(i,4)*.63)+')'
    ctx.fillRect(x,y,h*(.0009+.0014*hash(i,3)),h*(.0009+.0014*hash(i,3)))
  }
  const r=Math.ceil(.032*h), size=r*2+1, disc=ctx.createImageData(size,size)
  for(let j=-r;j<=r;j++)for(let i=-r;i<=r;i++){
    const x=i/r,y=j/r,d=1-x*x-y*y
    if(d<0)continue
    const z=sqrt(d), l=max(0,-.48*x-.72*y-.5*z)
    const cloud=max(0,noise(8*x+z*3,14*y)+noise(21*x,26*y)*.6+.1)
    const air=exp(-z*6)*min(1,l*4)
    const m=220*sqrt(l)*cloud+220*air
    const k=((j+r)*size+i+r)*4
    disc.data[k]=m+30*l
    disc.data[k+1]=m+143*l+65*air
    disc.data[k+2]=m+255*l+120*air
    disc.data[k+3]=255*min(1,d*r)
  }
  ctx.putImageData(disc,Math.round(pole-h*(w>2*h?.235:.34)-r),floor(h*.43)-r)
}

// Orthographic columns. Advance away from the horizon towards the camera,
// retaining the topmost blocker along each grazing ray from the upper left.
function soil(ctx,w,h,pole) {
  const top=floor(h*.58), rows=h-top, start=h*.757
  const count=Math.ceil(h*1.03)
  const project=z=>start+z*(.216+.067*z/count)
  const height=new Float32Array(w*count)
  const foot=floor(count*.31)
  for(let x=0;x<w;x++){
    const a=(x-pole)/h
    const hills=(noise(a*2+5,20)*.091+noise(a*8,33)*.022+noise(a*32,17)*.008+a*.044)*h
    for(let z=0,p=x;z<count;z++,p+=w){
      const b=(z-foot)/h
      const rough=.011*noise(a*9+14,b*6)+.0025*noise(a*32,b*24+2)+.001*noise(a*75,b*68)
      const ridge=max(0,1-z/foot)
      const strata=noise(7*a+2*b,7*b+10)+.4*noise(19*a-14*b,23*b)
      height[p]=(hills+h*(.028+.038*strata))*ridge**1.37
        + h*(rough+.013*noise(a*3,b*13)+.00055*noise(a*174,b*160))+.22*(.19+z/count)*(hash(x,z)-.5)
    }
  }
  // Displace the same surface for impact bowls, raised rims, stones and tracks.
  function stamp(cx,cz,r,depth,ratio=1){
    const rz=r*ratio, tilt=hash(floor(cx),floor(cz))-.5
    for(let z=max(0,floor(cz-rz));z<min(count,cz+rz);z++)
      for(let x=max(0,floor(cx-r));x<min(w,cx+r);x++){
        const p=z*w+x
        const u=(x-cx)/r, v=(z-cz)/rz, d=u*u+v*v
        if(d>1)continue
        if(depth>0){
          const facet=min(1+tilt*u-.1*v,1.55-1.7*u-.65*v,1.68+1.54*u+v,1.69+1.9*v-.54*u)
          const chip=.19*noise(3.2*u+tilt,3.4*v)+.12*noise(11*u,9*v)+.08*(hash(x,z)-.5)
          height[p]+=depth*max(0,min(facet,2.2*(1-d))+chip)
        }else{
          const impact=d*(1+.26*noise(4*u+tilt,4*v)+.12*noise(u*14,v*12))
          const rim=exp(-((impact-.43)**2)*19)
          height[p]+=depth*(max(0,1-2.1*impact)**2-.24*rim-.08*max(0,1-impact))
        }
      }
  }
  for(const [x,z,r] of [[-1.37,.31,.137],[-.79,.04,.088],[-.42,.39,.044],[.51,.07,.12],[-.04,.53,.064],[-1.56,.43,.067]]){
    stamp(pole+h*x,foot+h*z,h*r,-h*r*.072)
  }
  for(let i=0;i<w*.28;i++){
    const r=h*(.0009+hash(i,16)**12*.012), z=hash(i,83)*count
    stamp(w*hash(i,28),z,r*2,-r*.235)
  }
  for(let i=0;i<w*1.15;i++){
    const t=hash(i,8),r=(.00065+hash(i,9)**16*.0068)*h*(.42+t)
    stamp(w*hash(i,7),t*count,r,r*(.25+hash(i,11)*.85),.8)
  }
  for(const [x,z,r] of [[-1.49,.13,.018],[-.93,.36,.031],[-.89,.35,.010],[-.87,.395,.006],[-.75,.29,.005],[.275,.165,.018],[.295,.16,.007],[.57,.395,.033],[-.035,.027,.015],[-.18,.27,.006]]){
    stamp(pole+h*x,foot+h*z,h*r,h*r*.7,.95)
  }
  for(let i=0;i<36;i++){
    const a=i*8.67, size=h*(.004+hash(i,14)*.01)
    stamp(pole+cos(a)*h*.043*hash(i,15),foot+sin(a)*h*.046,size,size*.62)
  }
  for(let i=0;i<9;i++){
    const t=i/8, x=pole-h*(.1+.63*t+.094*t*t)+h*.022*(i%2),
      z=foot+h*(.053+.62*t+.045*(i%2)), r=h*(.012+.013*t)
    stamp(x,z,r,-r*.37,1.19)
    for(let j=-1;j<=1;j++)stamp(x+r*(1.22+j*.26),z+r*(j*.87-.49),r*.41,-r*.38)
  }
  const base=height[foot*w+pole], pad=project(foot)-base
  const pixels=ctx.createImageData(w,rows), data=pixels.data
  const shadow=new Float32Array(count), previous=new Int32Array(w)
  shadow.fill(-h)
  const fall=.236
  for(let x=0;x<w;x++){
    let blocker=-h
    for(let z=0,p=x;z<count;z++,p+=w){
      const y=height[p], dx=x-pole, dz=z-foot
      const high=blocker-fall
      blocker=shadow[z]
      shadow[z]=max(high,y)
      const sx=(height[x<w-1?p+1:p]-height[x?p-1:p])*.5
      const sz=(height[z<count-1?p+w:p]-height[z?p-w:p])*.5
      const diffuse=max(0,(sx+sz+fall)/sqrt(1+sx*sx+sz*sz))
      const blocked=max(.018,min(1,.7+(y-high)*1.45))
      const shade=dx>-h*.01 && Math.abs(dz-dx)<h*.012+dx*.009
      const occlusion=max(.12,min(1,(dx*dx+dz*dz)/(h*h*.003)))
      const sun=shade?.03:blocked
      const albedo=(.88+hash(x,z)*.236)*(.81+.25*z/count+.41*noise(6*x/h,6*z/h))
      const light=(10+min(246,236*sqrt(diffuse))*sun)*albedo*occlusion
      const out=min(rows-1,Math.round(project(z)-y)-top)
      const begin=z?min(out,previous[x]+1):out
      for(let j=max(0,begin);j<=out;j++){
        const k=(j*w+x)*4
        data[k]=light*.984
        data[k+1]=light*.992
        data[k+2]=light*1.034+2
        data[k+3]=255
      }
      previous[x]=out
    }
  }
  const offset=ctx.canvas.height-h
  ctx.putImageData(pixels,0,top+offset)
  return pad+offset
}

function mast(c,x,h,pad) {
  c.save()
  c.translate(x,0)
  c.scale(h/1000,h/1000)
  function cylinder(y,height,r) {
    const g=c.createLinearGradient(-r,0,r,0)
    for(const [stop,color] of [[0,'#b6cfff'],[.09,'#fbffff'],[.21,'#b1b8cb'],[.36,'#555864'],[.46,'#20232d'],[.71,'#050811'],[.91,'#52596a'],[1,'#9eacc7']])g.addColorStop(stop,color)
    c.fillStyle=g
    c.fillRect(-r,y,2*r,height)
    c.fillStyle='#050912'
    c.fillRect(-r,y+height-2,r*2,2)
    c.fillStyle='#e1ecff'
    c.fillRect(-r,y,r*2,1.35)
  }
  cylinder(211,pad/h*1000-211,8.5)
  cylinder(204,6,8.5)
  cylinder(208,16,11)
  cylinder(221,4,11)
  cylinder(566,18,10.5)
  cylinder(576,4,11)
  cylinder(pad/h*1000-27,24,10.5)
  for(const y of [237,544]){
    cylinder(y-7,15,10.5)
    c.fillStyle='#838999'
    c.fillRect(8,y-3,25,5)
    c.fillStyle='#f0f5ff'
    c.fillRect(9,y-3,25,1.5)
  }
  c.restore()
}

export function landscape(canvas,pole) {
  const c=canvas.getContext('2d'),w=canvas.width,h=Math.round(canvas.height*.7)
  sky(c,w,h,pole)
  mast(c,pole,h,soil(c,w,h,pole))
}

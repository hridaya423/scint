const {sqrt, sin, cos, min, max, exp, PI} = Math
const cols=96, rows=64, stride=cols+1, size=stride*(rows+1)
const seam=3
// The two eyelets sit 18 texels inside the hem and meet the mast at y=167 and 474.
const clothHeight=(474-167)/(1-36/576), hoistTop=167-clothHeight*18/576
const clamp=x=>max(0,min(1,x))
export const floats=8

// Tension from the two grommets fans out across the fabric.
function crease(u,v){
  function fold(d,w){
    const q=d/w
    return q*exp(-q*q*.5)
  }
  const top=v-.028-u*(.63-.23*u)-.036*sin(7*u)
  const bottom=.974-v-u*(.36+.32*u)+.024*sin(8*u)
  const fan=25*fold(top,.032+.113*u)-8*fold(top+.07+.12*u,.03+.05*u)
    +14*fold(top-.09-.72*u,.034+.081*u)
    -21*fold(bottom,.032+.09*u)+8*fold(bottom+.067,.016+.05*u)
  const hem=exp(-v*14)+exp((v-1)*14)
  return (1-exp(-u*21))*(fan*exp(-1.6*u)
    +hem*(1.52*sin(43*u-6*v)+.47*sin(108*u+13*v))
    +1.9*sin(16*u-15*v+sin(6*v))+.96*sin(14*u+33*v+2*cos(4*u+4*v)))
}

export function fabric(){
  const vertices=new Float32Array(size*floats), base=new Float32Array(size)
  const index=new Uint16Array(cols*rows*6)
  const displacement=new Float32Array(size), speed=new Float32Array(size)
  const x=new Float32Array(size), y=new Float32Array(size), z=new Float32Array(size)
  const horizon=new Float32Array(size)
  const warp=new Float32Array(cols+1)
  for(let j=0,k=0;j<=rows;j++)for(let i=0;i<=cols;i++){
    const p=j*stride+i, u=i/cols,v=j/rows
    vertices[p*floats+2]=u
    vertices[p*floats+3]=v
    base[p]=crease(max(0,(i-seam)/(cols-seam)),v)
    if(i<cols && j<rows){
      index[k++]=p;index[k++]=p+stride;index[k++]=p+1
      index[k++]=p+1;index[k++]=p+stride;index[k++]=p+stride+1
    }
  }
  let pullX=0, pullY=0, vx=0, vy=0, grabU=0, grabV=0
  let settled=true
  function pluck(u,v,power){
    settled=false
    for(let j=0;j<=rows;j++)for(let i=seam+1;i<=cols;i++){
      const x=i/cols-u,y=j/rows-v
      speed[j*stride+i]+=power*exp(-62*x*x-24*y*y)
    }
  }
  function step(grab){
    if(grab){grabU=grab.u;grabV=grab.v;settled=false}
    if(settled)return
    vx=(vx+((grab?.x??0)-pullX)*.024)*.86
    vy=(vy+((grab?.y??0)-pullY)*.024)*.86
    pullX+=vx
    pullY+=vy
    // Discrete membrane at 120 Hz. The hoist is fixed and the other edges are free.
    const d=displacement
    for(let j=0;j<=rows;j++)for(let i=seam+1,p=j*stride+i;i<=cols;i++,p++){
      const dx=d[p-1]+d[i===cols?p:p+1]-2*d[p]
      const dy=d[j?p-stride:p]+d[j===rows?p:p+stride]-2*d[p]
      speed[p]=.976*(speed[p]+.141*dx+.122*dy-.0028*d[p])
    }
    let energy=pullX*pullX+pullY*pullY+vx*vx+vy*vy
    for(let p=0;p<size;p++){
      d[p]+=speed[p]
      energy+=d[p]*d[p]+speed[p]*speed[p]
    }
    if(!grab && energy<.001)reset()
  }
  function project(aspect,time){
    const width=590*aspect, pitch=(width-62)/cols
    const phase=3.03*time+.59*sin(1.12*time)+.23*sin(.58*time)
    const gust=.95+.14*sin(1.34*time+.6)+.095*sin(.71*time-1.7)
    const lean=-15+17*sin(.68*phase-.78)+9*sin(.31*phase+.4)
    warp.fill(0)
    for(let j=0;j<=rows;j++){
      const v=j/rows, center=v-.5
      const flap=sin(5*v-1.1*phase)+.54*sin(11.4*v-1.6*phase+.37)
      let span=34+4*sin(PI*v)**2, depth=0, rise=0
      for(let i=0;i<=cols;i++){
        const p=j*stride+i,u=i/cols
        const f=max(0,(i-seam)/(cols-seam)),fly=f*f*f
        const loose=f*(2-f)
        const stretch=(pullX||pullY)?loose*exp(-3*(u-grabU)**2-1.3*(v-grabV)**2):0
        const curl=sin(5.2*f-1.82*time+2.3*v)
        const wave=9.17*f-phase-1.25+center*(1.35+.61*curl)+.48*curl
        const twist=sin(11*f-1.42*phase+3.63*v+.9*curl)
        const ripple=sin(21*f-2.1*phase-5.3*v+.54*curl)
        const flutter=sin(24*f-2.84*phase+4.1*v+.64*curl)
        const bend=loose*(2-loose)*gust*((.62+.235*f)*sin(wave)+.185*sin(2*wave-.61)
          +.136*twist+.074*ripple+.235*fly*flutter)
        const angle=bend/sqrt(1+(.25+.24*fly)*bend*bend)
        const sag=23*sin(PI*f)+f*lean+loose*(11.9*sin(wave-1.78)+4*twist)+fly*(3.9*flutter+6.2*flap)
        // Integrate the direction of each thread so a crest shortens its
        // apparent length while the distance along the fabric stays fixed.
        if(i){
          const side=sqrt(max(0,pitch*pitch-(sag-rise)**2))
          span+=side*cos(angle)
          depth+=side*sin(angle)
        }
        rise=sag
        const bias=sin(15*f+12*v-1.4*phase+1.8*curl)+sin(19*f-8*v-1.68*phase+curl)
        warp[i]+=span/(rows+1)
        x[p]=.78*span+stretch*pullX
        y[p]=hoistTop+clothHeight*v+rise+stretch*pullY
        z[p]=depth+base[p]+displacement[p]+stretch*(pullX*.5-pullY*.43)+
          loose*(5.2*bias+8*twist+1.7*sin(29*f+19*v-2.3*phase+1.7*curl))+fly*(9*flutter+12*flap)
      }
    }
    // The weft keeps adjacent rows from sliding past each other at the fly.
    for(let p=0;p<size;p++)x[p]+=.22*warp[p%stride]
    for(let j=0,p=0;j<=rows;j++)for(let i=0;i<=cols;i++,p++){
      const a=i?p-1:p,b=i===cols?p:p+1,c=j?p-stride:p,d=j===rows?p:p+stride
      const rx=x[b]-x[a],ry=y[b]-y[a],rz=z[b]-z[a]
      const tx=x[d]-x[c],ty=y[d]-y[c],tz=z[d]-z[c]
      const nx=ry*tz-rz*ty,ny=rz*tx-rx*tz,nz=rx*ty-ry*tx
      const norm=1/sqrt(max(.0001,nx*nx+ny*ny+nz*nz))
      // The sun is above and to the left. Carry its shadow through the mesh.
      const blocker=i&&j ? .56*horizon[a]+.44*horizon[c]-.41*pitch : z[p]
      horizon[p]=max(z[p],blocker)
      const occlusion=exp((z[p]-horizon[p])*.079)
      const diffuse=clamp((-.66*nx-.5*ny+.56*nz)*norm)
      const half=clamp((-.37*nx-.28*ny+.885*nz)*norm)
      const fourth=half*half*half*half
      const specular=fourth*fourth*fourth*occlusion
      const light=sqrt(.068+.084*clamp(nz*norm)+.86*diffuse*occlusion)
      const k=p*floats
      vertices[k]=2*(x[p]+.03*z[p])/width-1
      vertices[k+1]=1-2*(y[p]+.157*z[p])/590
      vertices[k+4]=6+19*light*light+22*specular
      vertices[k+5]=73*light+22*specular
      vertices[k+6]=230*light+20*specular
      vertices[k+7]=52+196*light+7*specular
    }
  }
  function hit(px,py){
    const sx=2*px-1, sy=1-2*py, m=vertices
    // Invert the projected triangle under the pointer to grab the same
    // piece of cloth throughout a drag, including the moving corners.
    for(let k=0;k<index.length;k+=3){
      const a=index[k]*floats,b=index[k+1]*floats,c=index[k+2]*floats
      if(sy<min(m[a+1],m[b+1],m[c+1]) || sy>max(m[a+1],m[b+1],m[c+1]))continue
      const bx=m[b]-m[a],by=m[b+1]-m[a+1],cx=m[c]-m[a],cy=m[c+1]-m[a+1]
      const det=bx*cy-cx*by
      if(det<=0)continue
      const r=((sx-m[a])*cy-(sy-m[a+1])*cx)/det
      const s=((sy-m[a+1])*bx-(sx-m[a])*by)/det
      if(r<0 || s<0 || r+s>1)continue
      return {
        u:(1-r-s)*m[a+2]+r*m[b+2]+s*m[c+2],
        v:(1-r-s)*m[a+3]+r*m[b+3]+s*m[c+3]
      }
    }
  }
  function reset(){
    settled=true
    speed.fill(0)
    displacement.fill(0)
    vx=vy=pullX=pullY=0
  }
  return {vertices,index,step,project,hit,pluck,reset}
}

// Red carries the ink mask, green the reflectance of the weave and seams.
export function weave(){
  const tile=document.createElement('canvas')
  tile.width=1024
  tile.height=576
  const c=tile.getContext('2d')
  c.fillStyle='black'
  c.fillRect(0,0,1024,576)
  c.translate(176,108)
  c.scale(24,24)
  c.fillStyle='red'
  c.fill(new Path2D(document.querySelector('#scint-mark path').getAttribute('d')),'evenodd')
  const data=c.getImageData(0,0,1024,576).data
  for(let j=0,k=0;j<576;j++)for(let i=0;i<1024;i++,k+=4){
    const b=min(j,575-j), h=min(1023-i,b)
    const along=b<1023-i?i:j
    const thread=((i-j)&3)===0 ? .022 : -.008
    const grain=(Math.imul(i^j*5741,2654435761)>>>22)/1024-.5
    let value=1+thread+grain*.132+.012*sin(.42*i)+.009*sin(.28*j)+.012*sin(.84*i-.38*j)
    if(i<42)value*=.77+.11*cos(i*.33)
    if(i+b<114)value*=.85
    if(i+b===114||i===42)value*=.68
    if(i+b===112||i===40)value*=1.14
    if(h<17)value*=.91+.074*cos(h*.48)
    if(h<2)value*=1.07
    if(h===3||h===16||h===9)value*=.71
    if(((h===4||h===10||h===14)&&along%11<8)||(i===36&&j%11<8))value*=1.43
    data[k+1]=value*128
    if(i<2||h<2)data[k+3]=min(i,h)*128+76
    const dx=i-20,dy=b-18,r=sqrt(dx*dx+dy*dy)
    if(r<14){
      const sun=(dx+dy*.65)/max(1,r)
      data[k]=255
      data[k+1]=r<6?8:r>12?27:109+sun*(r<8?64:-68)+44*cos((r-9)*1.6)
    }
    if(i<21 && Math.abs(dy)<=3){
      data[k]=255
      data[k+1]=[21,108,192,128,71,49,19][dy+3]
    }
  }
  return data
}

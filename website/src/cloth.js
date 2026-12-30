const {sqrt, sin, cos, min, max, exp, PI} = Math
const cols=128, rows=72, stride=cols+1, size=stride*(rows+1)
const clamp=x=>max(0,min(1,x))
export const floats=8

// Rest creases radiate out of the two eyelets. The free edge carries the largest folds.
function crease(u,v){
  function fold(distance,width){
    const d=distance/width
    return d*exp(-d*d*.5)
  }
  const seam=exp(-v*12)+exp((v-1)*12)
  const upper=v-u*(.74-.21*u)-.02*sin(7*u)
  const lower=1-v-u*(.46+.14*u)+.03*sin(5*u)
  const fan=24*fold(upper,.029+.09*u)+11*fold(upper-.1-.28*u,.022+.058*u)
    -18*fold(lower,.025+.088*u)+8*fold(lower+.088,.017+.047*u)
  return (1-exp(-u*19))*(fan*exp(-1.53*u)+
    seam*(1.08*sin(51*u-7*v)+.56*sin(105*u+13*v))+
    2.04*sin(8*u-13*v+sin(6*v))+1.3*sin(12*u+30*v+2*cos(4*u+4*v)))
}

export function fabric(){
  const vertices=new Float32Array(size*floats), base=new Float32Array(size)
  const index=new Uint16Array(cols*rows*6)
  const displacement=new Float32Array(size), speed=new Float32Array(size)
  const z=new Float32Array(size), horizon=new Float32Array(size)
  const warp=new Float32Array(cols+1)
  for(let j=0,k=0;j<=rows;j++)for(let i=0;i<=cols;i++){
    const p=j*stride+i, u=i/cols,v=j/rows
    vertices[p*floats+2]=u
    vertices[p*floats+3]=v
    base[p]=crease(u,v)
    if(i<cols && j<rows){
      index[k++]=p;index[k++]=p+stride;index[k++]=p+1
      index[k++]=p+1;index[k++]=p+stride;index[k++]=p+stride+1
    }
  }
  let pullX=0, pullY=0, vx=0, vy=0, grabU=0, grabV=0
  function pluck(u,v,power){
    for(let j=1;j<=rows;j++)for(let i=1;i<=cols;i++){
      const x=i/cols-u,y=j/rows-v
      speed[j*stride+i]+=power*exp(-62*x*x-24*y*y)
    }
  }
  function step(grab){
    if(grab){grabU=grab.u;grabV=grab.v}
    vx=(vx+((grab?.x??0)-pullX)*.024)*.86
    vy=(vy+((grab?.y??0)-pullY)*.024)*.86
    pullX+=vx
    pullY+=vy
    // Discrete membrane at 120 Hz. Reflect waves at the two free edges.
    const d=displacement
    for(let j=1;j<=rows;j++)for(let i=1,p=j*stride+1;i<=cols;i++,p++){
      const dx=d[p-1]+d[i===cols?p:p+1]-2*d[p]
      const dy=d[p-stride]+d[j===rows?p:p+stride]-2*d[p]
      speed[p]=.976*(speed[p]+.25*dx+.155*dy-.0028*d[p])
    }
    for(let p=0;p<size;p++)d[p]+=speed[p]
  }
  function project(aspect,time){
    const width=590*aspect, m=vertices
    const pitch=(width-68)/cols
    warp.fill(0)
    const gust=.87+.16*sin(time*1.33)+.095*sin(time*.72-.8)
    const phase=time*3.32+.43*sin(time*1.31)+.16*sin(time*.64)
    for(let j=0;j<=rows;j++){
      const v=j/rows
      let span=0
      for(let i=0;i<=cols;i++){
        const p=j*stride+i,k=p*floats,u=i/cols
        const influence=(1-exp(-7*u))*(1-exp(-5*v))*exp(-2*(u-grabU)**2-1.1*(v-grabV)**2)
        const twist=sin(3.4*u-1.52*time+v)+.31*sin(4.2*v+time)
        const t=phase-8.85*u+1.6*v+.58*twist
        const billow=sin(t)*38+sin(2*t+.72)*7+sin(1.42*phase-12*u-2.85*v+twist)*11
        const diagonal=sin(10*u+15*v-phase+2*twist)*4.3+sin(17*u-9*v-1.6*phase+twist)*4.4
        const hem=u*u*(sin(29*u-2.84*phase+6*v)*3.3+sin(5*v-.62*phase)*7)
        const flutter=.9*sin(25*u+17*v-2*phase+twist)+1.2*u*sin(39*u-8*v-3.1*phase+twist)
        const wind=(1-exp(-u*7))*((.45+.73*u)*gust*billow+diagonal+hem+flutter)
        const depth=z[p]=base[p]+wind+displacement[p]+influence*(pullX*.53-pullY*.47)
        // Folds shorten the span. Integrate along each thread to keep the
        // printed hare attached to the moving fabric.
        if(i)span+=pitch*sqrt(max(.32,1-.65*((depth-z[p-1])/pitch)**2))
        const lift=u*(sin(t-.62)*11+sin(.57*phase-3*u)*12+hem*.72)+4*sin(PI*v)*(1-u)
        warp[i]+=span/(rows+1)
        m[k]=34+span*.24+depth*.24+influence*pullX
        m[k+1]=151+331*v-21*u+sin(PI*u)*(21+10*v)+depth*(.075+.06*v)+lift+influence*pullY
      }
    }
    for(let j=0;j<=rows;j++)for(let i=0;i<=cols;i++){
      const p=j*stride+i,k=p*floats,u=i/cols,v=j/rows
      const a=i?p-1:p,b=i===cols?p:p+1,c=j?p-stride:p,d=j===rows?p:p+stride
      const x=(z[b]-z[a])/max(.55*pitch*(b-a),warp[b%stride]-warp[a%stride])
      const y=(z[d]-z[c])*rows*stride/((d-c)*331)
      const n=1/sqrt(1+x*x+y*y)
      // The print and the blue dye share a diffuse light field. Trace the
      // sun toward the upper left to shade cloth hidden behind a fold.
      const blocker=i && j ? .54*horizon[a]+.46*horizon[c]-.33*pitch : z[p]
      horizon[p]=max(z[p],blocker)
      const occlusion=exp((z[p]-horizon[p])*.092)
      const daylight=clamp((.57+.72*x+.59*y)*n)
      const fill=.044+.087*n+.033*v
      const light=sqrt(fill+.97*daylight*occlusion)*(.8+.2*clamp(24*u))
      const rim=clamp(1-n)*occlusion
      m[k+4]=8+24*light*light+9*rim
      m[k+5]=76*light+7*rim
      m[k+6]=226*light+6*rim
      m[k+7]=51+195*light
      m[k]=2*(m[k]+warp[i]*.76)/width-1
      m[k+1]=1-2*m[k+1]/590
    }
  }
  function reset(){
    speed.fill(0)
    displacement.fill(0)
    vx=vy=pullX=pullY=0
  }
  return {vertices,index,step,project,pluck,reset}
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
    const a=min(i,1023-i),b=min(j,575-j), h=min(a,b)
    const along=a<b?j:i
    const stitch=along%13
    const fiber=(i%2===j%2?1:-1)*.036+.018*sin(.42*i)+.015*sin(.29*j)
    const grain=((Math.imul(i^j*5741,2654435761)>>>22)/1024-.5)
    let value=1+fiber+grain*.134
    if(i%33===0||j%33===0)value*=.935
    if(i<40)value*=.76+.067*cos(i*.32)
    if(i<96 && i+b<119)value*=.87
    if(i+b===118||i===40)value*=.55
    if(i+b===116||i===38)value*=1.18
    if(h<18)value*=.84+.082*cos(h*.54)
    if(h<2)value*=1.23
    if(h===4||h===16)value*=.63
    if((h===5||h===6||h===14||h===15)&&stitch<9)value*=1.22
    data[k+1]=value*128
    const hole=(i-20)**2+(b-18)**2
    if(hole<169){
      data[k]=255
      data[k+1]=hole<45?8:hole>130?39:129-8*(i-20)-4*(b-18)+53*cos(sqrt(hole)*2)
    }
  }
  return data
}

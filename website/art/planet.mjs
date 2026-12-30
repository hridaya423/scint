import { deflateSync, crc32 } from 'node:zlib'
import { writeFileSync } from 'node:fs'

// Orthographic rays through a thin ring plane, a spherical cloud deck and its atmosphere.
const {sin,cos,hypot,sqrt,exp,max,min,pow}=Math
const clamp = a => min(1,max(0,a))
const shade = (a,b,t) => a.map((v,i)=>v+(b[i]-v)*clamp(t))
function ray(x,y) {
  const a=.39, tilt=.21
  const u=cos(a)*x-sin(a)*y, v=sin(a)*x+cos(a)*y
  const r=hypot(u,v), z=sqrt(max(0,1-r*r))
  const light=[-.89,-.41,.19]
  let c=[0,0,0], alpha=0
  if (r<=1) {
    const lat=v*sqrt(1-tilt*tilt) - tilt*z
    const bands = lat + .014*sin(8*u+lat*14)+.008*cos(19*u-35*lat)+.004*sin(58*lat+35*z)
    const storm=.095*sin(22*bands+z*4)+.053*sin(43*bands+1.6)+.048*sin(87*bands+2)+.04*sin(183*bands+u*4)+.055*sin(321*bands)
    const facing=clamp(u*light[0]+v*light[1]+z*light[2]+.07)
    const diffuse=pow(facing,.56)
    const shadow=exp(-(((lat-.17)*21)**2))
    c=shade([1,5,30],[23,86,255],diffuse*1.23+storm)
    c=shade(c,[115,204,255],clamp(diffuse-.49)*1.64+storm*diffuse*1.22)
    c=shade(c,[10,21,112],.6*shadow*(u+.8))
    const fresnel=pow(1-z,2.7)
    c=shade(c,[69,125,255],.46*fresnel+fresnel*facing)
    c=shade(c,[245,253,255],clamp(diffuse*2.25 * exp(-z*3.9)))
    alpha=1
  } else {
    const edge = clamp((u*light[0]+v*light[1])/r+.28)
    alpha = clamp((.22+edge)*exp(-28*(r-1))+.26*exp(-5*(r-1)))
    c=shade([20,50,255],[200,246,255],edge*exp(-35*(r-1)))
  }
  const d=hypot(u,v/tilt)
  if (d>1.23 && d<1.97 && (r>1 || v>0)) {
    const ringZ = v*sqrt(1-tilt*tilt)/tilt
    const along=max(0,-(u*light[0]+v*light[1]+ringZ*light[2]))
    const shadow=clamp((hypot(u+along*light[0],v+along*light[1],ringZ+along*light[2])-.953)*13)
    const ice = .72+.14*cos(d*117)+.09*sin(d*59)+.12*cos(d*203)
    let opacity = d<1.41 ? .20 : d<1.675 ? 1 : d<1.72 ? .03 : d<1.86 ? .81 : d<1.93 ? .05 : .55
    opacity=clamp(opacity*(ice+.23))
    const glint=clamp(.59-.38*u+.21*cos(d*41))
    const ring=shade([14,42,126],shade([78,138,255],[240,252,255],glint),shadow)
    c=shade(c,ring,opacity/(opacity+alpha*(1-opacity)))
    alpha=opacity+alpha*(1-opacity)
  }
  return [...c,255*alpha]
}
const size=448
const scanlines=Buffer.alloc((1+size*4)*size)
for(let y=0;y<size;y++)for(let x=0;x<size;x++) {
  const rgba=ray(((x+.5)/size-.5)*4, ((y+.5)/size-.5)*4)
  scanlines.set(rgba.map(Math.round),y*(size*4+1)+1+x*4)
}
function chunk(name,data) {
  const block=Buffer.alloc(data.length+12)
  block.writeUInt32BE(data.length)
  block.write(name,4,4,'ascii')
  block.set(data,8)
  block.writeUInt32BE(crc32(block.subarray(4,-4)),block.length-4)
  return block
}
const header=Buffer.from([0,0,0,0,0,0,0,0,8,6,0,0,0])
header.writeUInt32BE(size,0)
header.writeUInt32BE(size,4)
writeFileSync(new URL('planet.png',import.meta.url),Buffer.concat([
  Buffer.from([137,80,78,71,13,10,26,10]),chunk('IHDR',header),
  chunk('IDAT',deflateSync(scanlines)),chunk('IEND',Buffer.alloc(0))
]))

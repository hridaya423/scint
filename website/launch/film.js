import {vent} from './vent.js'
import {PerspectiveCamera,Vector3} from 'three/webgpu'
import {createRocket} from '../src/rocket.js'
import {detail} from '../src/finish.js'
import {createPlume} from '../plume/plume.js'
import volume from '../plume/cumulus.bin.gz'
import {readback,box,flare,noise,lerp,ramp,out} from './optics.js'

const W=1600,H=1040
const lettering=Array.from(document.querySelectorAll('.lettering path'),p=>new Path2D(p.getAttribute('d')))
const rng=noise(18336)
const stars=Array.from({length:310},()=>[rng()*W,rng()*H,.38+rng()**4*1.1,rng()*.66+.14])
const frost=Array.from({length:1230},()=>({
 x:(rng()-.5)*.253,y:rng()*.79,z:.11+rng()*.078,loss:rng()*.29,
 size:.34+.98*rng()**3,dx:(rng()-.5)*.31,vy:.16+rng()*.33,rot:rng()*8
}))

window.init=async width=>{
 const height=Math.round(width*.65)
 const plate=box(width,height),ship=box(width,height)
 const c=plate.getContext('2d',{alpha:false})
 const result=box(width,height).getContext('2d',{alpha:false})
 c.scale(width/W,height/H)
 const {scene,renderer,webgpu,shipPivot,under}=await createRocket(ship,true)
 if(!webgpu)throw Error('WebGPU needed to render launch master')
 renderer.setSize(width,height,false)
 const device=renderer.backend.device
 device.addEventListener('uncapturederror',e=>console.error(e.error.message))
 const craft=readback(device,ship)
 const vapour=box(width,Math.round(width*.26))
 const jet=await createPlume(vapour,device,volume,true)
 const mist=readback(device,vapour)
 const close=await vent(device,jet.noise,Math.round(width*.6),Math.round(height*.6))
 const view=new PerspectiveCamera(18,W/H,.025,350)
 const [key,edge,top]=scene.children.filter(m=>m.isDirectionalLight)
 const kicker=edge.clone()
 kicker.color.setHex(0xb1d3ff)
 scene.add(kicker)
 const mats={}
 scene.traverse(part=>{
  if(part.isMesh){
   detail(part)
   mats[part.material.name]=part.material
  }
 })
 const paint=mats.Hare
 paint.emissive.setHex(0xadcfff)
 const exit=mats['Exit plane'],chamber=mats['Chamber']
 const origin=new Vector3()

 function traject(t){
  const pan=ramp(t,.542,.96)
  const rise=ramp(t,1.17,2.32)
  const move=ramp(t,.041,.407)
  const flash=ramp(t,.96,1.14)
  const jolt=Math.sin(t*85)*Math.sin(t*36)*flash*(1-ramp(t,1.21,1.5))
  const roll=.06*Math.sin(pan*Math.PI)*Math.sin(3.8*pan+.28)
  const span=lerp(lerp(.428,1.22,move),.636,ramp(t,.595,.953))+.016*ramp(t,1,1.23)
  const field=span*Math.exp(Math.log(4.20/.652)*rise)
  const lens=lerp(.315,.091,ramp(t,1.45,2.32))
  const fovH=lens*H/W
  view.fov=2*Math.atan(fovH/2)*180/Math.PI
  const y=lerp(lerp(31/52-.5,.225,move),-.43,pan)-.019*ramp(t,.91,1.16)
  const aim=lerp(y,-.5+(.325-.18798)*field,rise)
  const z=field/lens+.0878*(1-pan)
  view.near=Math.max(.025,z-.22)
  view.far=z+.23
  view.position.set(.00025*jolt,aim+.00051*jolt,z)
  view.rotation.set(0,0,roll+.00082*jolt)
  view.updateProjectionMatrix()
  view.updateMatrixWorld()
  shipPivot.rotation.y=-.60*ramp(t,.088,.577)+.77*ramp(t,.53,1.05)-.515*ramp(t,1.06,2.28)
  const reveal=ramp(t,.045,.29)
  const bounce=flash*(1-ramp(t,1.19,1.54))
  const alive=ramp(t,.89,1.08)
  paint.emissiveIntensity=lerp(2.03,.48,ramp(t,.025,.31))
  exit.emissiveIntensity=1.4*alive
  chamber.emissiveIntensity=4*alive
  scene.environmentIntensity=reveal*lerp(.47,.56,rise)
  edge.intensity=4.1*ramp(t,.032,.25)+2.7*Math.sin(Math.PI*pan)+5.6*ramp(t,.075,.31)*(1-ramp(t,.61,.77)+ramp(t,1.9,2.32))
  kicker.position.set(-3,1.2,-1.85)
  kicker.intensity=9.6*ramp(t,.08,.32)*(1-ramp(t,.57,.73)+.81*ramp(t,1.88,2.24))
  edge.position.set(3,.28,-2.1+.3*rise)
  top.intensity=2.2*reveal
  key.position.set(lerp(-4.1,-3.25,reveal)-.75*rise,lerp(.3,2.1,move),lerp(-1.02,1.37,reveal)+.73*rise)
  key.color.setHex(0x9fbdfd).lerp({r:1,g:.94,b:.86},rise)
  key.intensity=(3.3+1.25*rise)*reveal
  under.intensity=.079*alive+.19*bounce
  const bell=origin.set(0,-.5,0).project(view)
  const nozzle=(1-bell.y)*.5*H
  const tail=(H-nozzle)/.723
  return {aim,roll,field,flash,rise,bounce,nozzle,tail,alive}
 }

 function sky(t){
  const light=ramp(t,.07,.69)
  const grad=c.createRadialGradient(800,810,0,800,810,960)
  grad.addColorStop(0,'#102961')
  grad.addColorStop(.44,'#05112b')
  grad.addColorStop(1,'#01040b')
  c.fillStyle='#000';c.fillRect(0,0,W,H)
  c.save();c.globalAlpha=light
  c.fillStyle=grad;c.fillRect(0,0,W,H)
  const rim=c.createRadialGradient(800,510,8,800,510,640)
  rim.addColorStop(0,'#477ecd')
  rim.addColorStop(.59,'#152d6199')
  rim.addColorStop(1,'#11276400')
  c.globalAlpha=ramp(t,.08,.34)*(1-ramp(t,.56,.79)+.90*ramp(t,1.86,2.31))
  c.fillStyle=rim;c.fillRect(0,0,W,H)
  c.fillStyle='#c5dfff'
  for(const [x,y,r,b] of stars){
   const pos=y-173*(1-ramp(t,.25,.98))+64*(1-ramp(t,1.17,2.28))
   c.globalAlpha=b*ramp(t,.26,.87)
   c.beginPath();c.arc(x,pos,r,0,Math.PI*2);c.fill()
  }
  c.restore()
 }
 function text(t){
  if(t<=1.54)return
  c.save()
  c.translate(800,1040-.136*W)
  c.scale(.96*W/1671,.96*W/1671)
  c.translate(-835.5,-450)
  c.fillStyle='#f9fbff'
  for(let i=0;i<4;i++){
   const delay=i===1||i===2?0:.04
   const tr=out(t,1.54+delay,2.28+delay)
   c.save()
   c.globalAlpha=ramp(t,1.54+delay,2.07+delay)
   c.translate((i<2?-1:1)*138*(1-tr),64*(1-tr))
   c.fill(lettering[i]);c.restore()
  }
  c.restore()
 }
 function flecks(t){
  c.save()
  const opacity=ramp(t,1.49,1.64)*(1-ramp(t,1.93,2.49))
  c.fillStyle='#d3e7ff'
  for(const chip of frost){
   const a=t-1.385-chip.loss
   if(a<0)continue
   const pos=origin.set(chip.x+chip.dx*a,-.48+chip.y-a*chip.vy-.54*a*a,chip.z+.32*a).project(view)
   const x=(1+pos.x)*W*.5,y=(1-pos.y)*H*.5
   if(y<0||y>H||x<0||x>W)continue
   const k=chip.size*(1+2.1*ramp(t,1.5,1.97))*(1-ramp(t,1.93,2.4))
   c.globalAlpha=opacity*(.18+.61*Math.sin(chip.rot+13*a)**2)
   c.fillRect(x,y,k*1.32,k*1.84)
  }
  c.restore()
 }
 let steam
 async function sample(t){
   const {bounce,nozzle,tail,field,flash,alive}=traject(t)
   sky(t)
   text(t)
   renderer.render(scene,view)
   c.drawImage(await craft(),0,0,W,H)
   if(t<.42){
    const mask=c.createLinearGradient(0,0,0,H)
    mask.addColorStop(.65,'#0000');mask.addColorStop(.805,'#000')
    c.save();c.globalAlpha=1-ramp(t,.07,.25)
    c.fillStyle=mask;c.fillRect(0,0,W,H);c.restore()
   }
   if(t>.83&&steam&&tail>0){
    const coverage=tail/.26
    c.save()
    c.globalAlpha=ramp(t,.83,1.01)
    c.drawImage(steam,(W-coverage)*.5,H-tail,coverage,tail)
    c.restore()
   }
   const vapourTime=t<.96?t*1.55:1.488+(t-.96)*1.12
   if(t>.18&&t<1.75)c.drawImage(await close(vapourTime,traject(t)),0,0,W,H)
   if(t>.89&&t<1.89){
    c.save()
    const heat=alive*(1-ramp(t,1.2,1.64))
    const r=110/field
    flare(c,800,nozzle+11,r*1.95,.1*heat)
    flare(c,800,nozzle+21,1520,.16*bounce,.034)
    flare(c,800,nozzle+144,1730,.15*bounce,.64)
    flare(c,800,nozzle+68,448,.43*flash*(1-ramp(t,1.12,1.32)))
    c.restore()
    flecks(vapourTime)
   }
 }
 window.expose=async (t,steps)=>{
  const {flash,tail,field}=traject(t)
  if(t>.8&&tail>0){
   const thrust=(.001+.999*flash**2)*(1+.11*Math.sin(49*t)*(1-ramp(t,1.17,1.54)))
   const unit=W*(9/52)/field/tail
   jet.render(4.3+t-2.8,thrust,0,shipPivot.rotation.y,unit,ramp(t,.96,1.38))
   steam=await mist()
  }
  const shutter=.004+.003*ramp(t,.41,.59)-.003*ramp(t,.81,.94)
  for(let i=0;i<steps;i++){
   await sample(Math.max(0,t+((i+.5)/steps-.5)*shutter))
   result.globalAlpha=1/(i+1)
   result.drawImage(plate,0,0)
  }
  return result.canvas.toDataURL('image/jpeg',.977).split(',')[1]
 }
 await window.expose(0,1)
 return 'Initialized'
}

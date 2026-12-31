import {createRocket} from './rocket.js'
import {createPlume} from '../plume/plume.js'
import volume from '../plume/cumulus.bin.gz'

async function engine(model,vapour,lost) {
  const {renderer,webgpu,scene,shipPivot,camera,under}=await createRocket(model)
  const device=webgpu && renderer.backend.device
  const budget=device?.adapterInfo?.vendor==='intel'?960:1728
  let fx
  if(device){
    device.lost.then(lost)
    try{fx=await createPlume(vapour,device,volume)}
    catch(error){console.warn('Using the captured plume',error)}
  }
  const draw=({w,h,width,height,scale,t,x,scroll})=>{
    const density=Math.min(2.5,Math.max(1.6,scale))
    const mw=Math.ceil(w*density),mh=Math.ceil(h*density)
    if(model.width!==mw || model.height!==mh){
      renderer.setSize(mw,mh,false)
      camera.right=.501*w/h
      camera.left=-camera.right
      camera.updateProjectionMatrix()
    }
    const thrust=1+.028*Math.sin(t*13)+.016*Math.sin(t*23)+.14*scroll
    shipPivot.rotation.y=-.345+x*.215+Math.sin((t-4.3)*.43)*.047+scroll*.235
    under.intensity=.079*thrust
    renderer.render(scene,camera)
    if(!fx)return false
    const ratio=Math.min(scale*1.12,budget/width,2)
    const pw=Math.round(width*ratio),ph=Math.round(height*ratio)
    if(vapour.width!==pw || vapour.height!==ph){
      vapour.width=pw
      vapour.height=ph
    }
    // Match the last film frame before picking up the outward steam flow.
    const age=Math.max(0,t-4.3)
    const cloudTime=t+age+Math.exp(-age)-1
    fx.render(t,thrust,x*.08,shipPivot.rotation.y,(9/52)/4.2/.26,1,cloudTime)
    return true
  }
  return {draw,device}
}

if(typeof document==='undefined'){
  const model=new OffscreenCanvas(1,1),vapour=new OffscreenCanvas(1,1)
  const ready=engine(model,vapour,()=>postMessage(null))
  let first=true
  onmessage=async({data})=>{
    try{
      const {draw,device}=await ready
      const live=draw(data)
      const pair=[model.transferToImageBitmap()]
      if(live)pair.push(vapour.transferToImageBitmap())
      if(first && device)await device.queue.onSubmittedWorkDone()
      first=false
      postMessage(pair,pair)
    }catch(error){
      postMessage({error:error.message})
    }
  }
}else{
  document.querySelector('#flight-engine').engine=engine
}

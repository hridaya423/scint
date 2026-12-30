export const bound=x=>Math.min(1,Math.max(0,x))
export function ramp(t,a,b){
 const v=bound((t-a)/(b-a))
 return v*v*(3-2*v)
}
export const out=(t,a,b)=>1-(1-bound((t-a)/(b-a)))**3
export const noise=seed=>()=>((seed=Math.imul(1664525,seed)+1013904223>>>0)/4294967296)
export const lerp=(a,b,t)=>a+(b-a)*t
export const box=(width,height)=>Object.assign(document.createElement('canvas'),{width,height})
export function flare(c,x,y,size,energy,ratio=1){
 if(energy<=0)return
 c.save()
 c.translate(x,y);c.scale(1,ratio)
 c.globalCompositeOperation='lighter'
 c.globalAlpha=bound(energy)
 const g=c.createRadialGradient(0,0,0,0,0,size)
 g.addColorStop(0,'#ffffff');g.addColorStop(.055,'#a2e3ff');g.addColorStop(.21,'#2a96ffac')
 g.addColorStop(.56,'#1958ff36');g.addColorStop(1,'#0d3aca00')
 c.fillStyle=g;c.fillRect(-size,-size,size*2,size*2)
 c.restore()
}

// Copy the texture before presentation. Capturing a composited GPU canvas can return a cleared frame in headless Chrome.
export function readback(device,canvas){
 const context=canvas.getContext('webgpu')
 const {width,height}=canvas
 const cpu=box(width,height).getContext('2d')
 const image=cpu.createImageData(width,height),pitch=Math.ceil(width/64)*256
 const buffer=device.createBuffer({size:pitch*height,usage:GPUBufferUsage.MAP_READ|GPUBufferUsage.COPY_DST})
 return async()=>{
  const src=context.getCurrentTexture()
  const cmd=device.createCommandEncoder()
  cmd.copyTextureToBuffer({texture:src},{buffer,bytesPerRow:pitch},[width,height])
  device.queue.submit([cmd.finish()])
  await buffer.mapAsync(GPUMapMode.READ)
  const pixels=new Uint8Array(buffer.getMappedRange()),d=image.data
  const b=src.format.startsWith('bgra')?2:0
  for(let y=0;y<height;y++)for(let x=0,i=pitch*y,j=width*y*4;x<width;x++,i+=4,j+=4){
    const a=pixels[i+3]
    d[j+3]=a
    if(a===0)continue
    const k=255/a
    d[j]=pixels[i+b]*k;d[j+1]=pixels[i+1]*k;d[j+2]=pixels[i+2-b]*k
  }
  buffer.unmap()
  cpu.putImageData(image,0,0)
  return cpu.canvas
 }
}

// Some Windows compositors present a clear surface even when a direct WebGPU
// canvas contains a complete frame. Transfer ownership of each finished frame.
export function surface(target){
  const screen=globalThis.OffscreenCanvas && target.getContext('bitmaprenderer')
  if(!screen)return {canvas:target,present(){}}
  const canvas=new OffscreenCanvas(target.width,target.height)
  function present(){
    if(target.width!==canvas.width || target.height!==canvas.height){
      target.width=canvas.width
      target.height=canvas.height
    }
    screen.transferFromImageBitmap(canvas.transferToImageBitmap())
  }
  return {canvas,present}
}

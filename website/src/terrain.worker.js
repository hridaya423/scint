import { landscape } from './regolith.js'

onmessage=({data:{width,height,pole}})=>{
  const map=new OffscreenCanvas(width,height)
  landscape(map,pole)
  const bitmap=map.transferToImageBitmap()
  postMessage(bitmap,[bitmap])
}

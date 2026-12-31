import { landscape } from './regolith.js'
import { fabric, weave } from './cloth.js'
import { hardware, software } from './silk.js'

const moon=document.querySelector('.moon')
const ground=moon.querySelector('.landscape')
const inline=document.documentElement.hasAttribute("data-inline")
const motion=matchMedia('(prefers-reduced-motion: reduce)')
let reduced=motion.matches
let flag=moon.querySelector('.flag')
let mesh, tile, draw, width, height, frame, grab, visible=false
let last=0, time=0, accumulator=0

function paint(){
  mesh.project(width/height,time)
  draw(width,height)
}

function tick(now){
  frame=0
  if(!visible || document.hidden || reduced)return
  const dt=Math.max(0,Math.min(.06,(now-last)/1000))
  if(moon.dataset.renderer==='software' && dt<.03){
    frame=requestAnimationFrame(tick)
    return
  }
  last=now
  time+=dt
  accumulator+=dt
  while(accumulator>=1/120){
    mesh.step(grab)
    accumulator-=1/120
  }
  paint()
  frame=requestAnimationFrame(tick)
}

let worker, terrainSize
function terrain(width,height,pole){
  if(terrainSize?.width===width && terrainSize.height===height && terrainSize.pole===pole)return
  terrainSize={width,height,pole}
  worker?.terminate()
  function finish(bitmap){
    ground.width=width
    ground.height=height
    if(bitmap){
      ground.getContext('2d').drawImage(bitmap,0,0)
      bitmap.close()
    }else landscape(ground,pole)
    worker?.terminate()
    worker=null
    moon.classList.add('landed')
    sync()
  }
  if(inline || !window.OffscreenCanvas || !window.Worker)return finish()
  const url=URL.createObjectURL(new Blob([TERRAIN_WORKER],{type:'text/javascript'}))
  try{
    worker=new Worker(url)
    worker.onmessage=e=>finish(e.data)
    worker.onerror=()=>finish()
    worker.postMessage(terrainSize)
  }catch{finish()}
  finally{URL.revokeObjectURL(url)}
}
function resize(){
  const w=moon.clientWidth, h=moon.clientHeight
  if(!w || !h || !mesh)return
  const scale=Math.min(2400/w,Math.max(1.55,devicePixelRatio))
  const gw=Math.round(w*scale),gh=Math.round(h*scale)
  const nextWidth=Math.round(flag.clientWidth*scale),nextHeight=Math.round(flag.clientHeight*scale)
  if(!nextWidth || !nextHeight)return
  if(width!==nextWidth || height!==nextHeight){
    width=nextWidth
    height=nextHeight
    paint()
  }
  terrain(gw,gh,Math.round((flag.offsetLeft+.021*h*.7)*scale))
}
const clamp=x=>Math.max(-1,Math.min(1,x))
function touch(e){
  const r=flag.getBoundingClientRect()
  return mesh.hit((e.clientX-r.left)/r.width,(e.clientY-r.top)/r.height)
}
moon.addEventListener('pointerdown',e=>{
  if(e.target!==flag || !e.isPrimary || e.button!==0 || reduced || !mesh)return
  const hit=touch(e)
  if(!hit)return
  moon.setPointerCapture(e.pointerId)
  moon.classList.add('dragging')
  grab={...hit,id:e.pointerId,startX:e.clientX,startY:e.clientY,x:0,y:0}
  mesh.pluck(hit.u,hit.v,1.05)
})
moon.addEventListener('pointermove',e=>{
  if(!e.isPrimary || reduced || !mesh)return
  if(grab){
    grab.x=clamp((e.clientX-grab.startX)/(.13*flag.clientWidth))*31
    grab.y=clamp((e.clientY-grab.startY)/(.2*flag.clientHeight))*40
  }else if(e.target===flag && e.pointerType==='mouse'){
    const hit=touch(e)
    flag.classList.toggle('over-cloth',!!hit)
    if(!hit)return
    mesh.pluck(hit.u,hit.v,clamp((e.movementX+e.movementY)*.018)*.68)
  }
})
function release(){
  const id=grab?.id
  grab=null
  if(id!==undefined && moon.hasPointerCapture(id))moon.releasePointerCapture(id)
  moon.classList.remove('dragging')
  flag.classList.remove('over-cloth')
}
moon.addEventListener('lostpointercapture',e=>{
  if(!grab || grab.id!==e.pointerId)return
  mesh.pluck(grab.u,grab.v,-1.4)
  release()
})

async function initialize(){
  mesh=fabric()
  tile=weave()
  draw=software(flag,mesh,tile)
  resize()
  const sizeObserver=new ResizeObserver(resize)
  sizeObserver.observe(moon)
  sizeObserver.observe(flag)
  if(inline || !navigator.gpu || !width)return
  const target=flag.cloneNode()
  function fallback(){
    if(flag!==target)return
    flag=target.cloneNode()
    target.replaceWith(flag)
    moon.dataset.renderer='software'
    draw=software(flag,mesh,tile)
    release()
    paint()
  }
  try{
    const render=await hardware(target,mesh,tile,fallback)
    if(!render)return
    render(width,height)
    sizeObserver.unobserve(flag)
    flag.replaceWith(target)
    flag=target
    draw=render
    moon.dataset.renderer='webgpu'
  }catch(e){console.warn("Using software cloth",e);fallback()}
}

function sync(){
  if(!mesh)return
  if(visible && !document.hidden && !reduced && moon.classList.contains('landed')){
    if(!frame){
      last=performance.now()
      frame=requestAnimationFrame(tick)
    }
    return
  }
  cancelAnimationFrame(frame)
  frame=0
  release()
  mesh.reset()
  if(reduced && time){
    time=0
    paint()
  }
}
function prepare(){
  moon.dataset.renderer='software'
  initialize()
}
new IntersectionObserver(([entry],observer)=>{
  if(!entry.isIntersecting)return
  observer.disconnect()
  prepare()
},{rootMargin:'720px'}).observe(moon)
new IntersectionObserver(([entry])=>{
  visible=entry.isIntersecting
  sync()
}).observe(moon)
motion.addEventListener('change',e=>{
  reduced=e.matches
  sync()
})
document.addEventListener('visibilitychange',sync)

import {surface} from './surface.js'

const hero=document.querySelector('.hero')
const film=document.querySelector('#take')
const ship=hero.querySelector('.ship')
const jet=hero.querySelector('.exhaust')
const dot=hero.querySelector('.sun')
const motion=matchMedia('(prefers-reduced-motion: reduce)')
const launching=()=>document.documentElement.classList.contains('launching')
const model=ship.querySelector('canvas'),vapour=jet.querySelector('canvas')

function drift(){
  if (jet.querySelector('.bank')) return
  for (const side of ['left','right']) {
    const bank=jet.querySelector('img').cloneNode()
    bank.className='bank '+side
    jet.append(bank)
  }
}

function start(){
  if(!navigator.gpu && !document.createElement('canvas').getContext('webgl2'))return drift()
  const source=document.querySelector('#flight-engine')
  const url=source.dataset.src || URL.createObjectURL(new Blob([source.textContent],{type:'text/javascript'}))
  const events=new AbortController(),{signal}=events
  const state={x:0,scroll:0,t:launching()?3.82:4.3}
  let target=0,goal=0,stamp=0,frame,worker,draw,pending=false,inView=true
  let backend='poster', reduced=motion.matches
  function size(){
    state.w=ship.clientWidth
    state.h=ship.clientHeight
    state.width=jet.clientWidth
    state.height=jet.clientHeight
    state.scale=devicePixelRatio
  }
  function display(){
    hero.dataset.renderer=reduced?'poster':backend
    const live=hero.dataset.renderer!=='poster'
    ship.classList.toggle('live',live)
    jet.classList.toggle('live',live && hero.dataset.renderer==='webgpu')
    if(!reduced && backend!=='webgpu')drift()
    if(!live)ship.style.transform=jet.style.transform=dot.style.transform=''
  }
  function lose(error){
    if(signal.aborted)return
    if(error)console.warn('Using the rendered still',error)
    events.abort()
    worker?.terminate()
    URL.revokeObjectURL(url)
    cancelAnimationFrame(frame)
    observer.disconnect()
    resize.disconnect()
    backend='poster'
    display()
  }
  function present(live){
    if(backend==='poster'){
      URL.revokeObjectURL(url)
      backend=live?'webgpu':'mesh'
      display()
    }
    if(live && !reduced){
      const lift=state.scroll*state.height*.126
      ship.style.transform='translateY('+(-lift)+'px)'
      jet.style.transform='scaleY('+(1+state.scroll*.126/.723)+')'
      dot.style.transform=ship.style.transform
    }
    pending=false
  }
  function tick(now){
    frame=0
    if(signal.aborted || !inView || document.hidden || reduced)return
    if(launching() && !document.documentElement.classList.contains('arriving'))return
    if(!pending){
      const dt=stamp?Math.min(.06,(now-stamp)/1000):0
      stamp=now
      state.t=launching()?4.3+film.currentTime-film.duration:state.t+dt
      const mix=1-Math.exp(-dt*5.5)
      state.x+=(target-state.x)*mix
      state.scroll+=(goal-state.scroll)*mix
      draw()
    }
    frame=requestAnimationFrame(tick)
  }
  function resume(){
    stamp=0
    if(draw && !frame)frame=requestAnimationFrame(tick)
  }
  const resize=new ResizeObserver(size)
  const observer=new IntersectionObserver(([entry])=>{inView=entry.isIntersecting;resume()})
  size()
  resize.observe(hero)
  observer.observe(hero)
  hero.addEventListener('pointermove',e=>{
    if(e.pointerType==='mouse')target=(e.clientX/hero.clientWidth-.5)*2
  },{signal})
  hero.addEventListener('pointerleave',()=>{target=0},{signal})
  function onScroll(){goal=Math.min(1,Math.max(0,scrollY/hero.clientHeight))}
  onScroll()
  addEventListener('scroll',onScroll,{passive:true,signal})
  hero.addEventListener('flight-blend',resume,{signal})
  hero.addEventListener('flight-ready',()=>{state.t=4.3;resume()},{signal})
  document.addEventListener('visibilitychange',resume,{signal})
  motion.addEventListener('change',e=>{reduced=e.matches;display();resume()},{signal})

  async function local(){
    try{
      await import(url)
      const rocket=surface(model),smoke=surface(vapour)
      const {draw:render}=await source.engine(rocket.canvas,smoke.canvas,lose)
      draw=()=>{
        const live=render(state)
        rocket.present()
        if(live)smoke.present()
        present(live)
      }
      resume()
    }catch(error){lose(error)}
  }
  if(!window.OffscreenCanvas || !window.Worker || !navigator.gpu || !window.ImageBitmapRenderingContext){
    local()
    return
  }
  try{worker=new Worker(url)}catch{local();return}
  function fallback(message){
    if(backend!=='poster')return lose(message)
    worker.terminate()
    draw=null
    pending=false
    local()
  }
  worker.onerror=event=>{
    event.preventDefault()
    fallback(event.message)
  }
  worker.onmessage=({data})=>{
    if(!data)return lose()
    if(data.error)return fallback(data.error)
    for(let i=0;i<data.length;i++){
      const canvas=i?vapour:model,bitmap=data[i]
      if(canvas.width!==bitmap.width || canvas.height!==bitmap.height){
        canvas.width=bitmap.width
        canvas.height=bitmap.height
      }
      canvas.getContext('bitmaprenderer').transferFromImageBitmap(bitmap)
    }
    present(data.length===2)
  }
  // Compile the pipelines behind the film. Keep at most one pair of frames in flight.
  draw=()=>{pending=true;worker.postMessage(state)}
  draw()
  resume()
}

hero.dataset.renderer='poster'
if(motion.matches)motion.addEventListener('change',start,{once:true})
else start()

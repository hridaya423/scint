import {surface} from './surface.js'
import { OrbitControls } from 'three/addons/controls/OrbitControls.js'
import { PerspectiveCamera, Spherical, Vector3 } from 'three/webgpu'
import { createRocket } from './rocket.js'
import { detail } from './finish.js'

async function open() {
  const canvas = document.querySelector('canvas')
  const output=surface(canvas)
  const { scene, renderer, under } = await createRocket(output.canvas,true)
  scene.traverse(detail)
  const camera = new PerspectiveCamera(27,innerWidth/innerHeight,.004,10)
  const controls = new OrbitControls(camera,canvas)
  controls.minDistance = .126
  controls.maxDistance = 6
  controls.zoomToCursor = true
  under.color.set(0xa6caff)
  under.intensity = .018
  const sections = [
    // target, azimuth, elevation, vertical span, horizontal span
    [0, .32, -.09, 1.29, .43],
    [.315, .24, .05, .51, .38],
    [-.29, .53, .14, .55, .42],
    [-.46, -.29, -1.09, .345, .43]
  ]
  const buttons = [...document.querySelectorAll('button')]
  const draw = () => {
    renderer.render(scene,camera)
    output.present()
  }
  let current = 0, frame
  const front = new Vector3()
  const stop = () => cancelAnimationFrame(frame)
  controls.addEventListener('start',stop)
  function select(index, immediate=false) {
    stop()
    const [y,az,el,h,w] = sections[index]
    current = index
    const from = new Spherical().setFromVector3(camera.position.clone().sub(controls.target))
    const center = controls.target.clone()
    const distance = Math.max(h,w/camera.aspect) / (2*Math.tan(Math.PI*camera.fov/360))
    const angle = Math.atan2(Math.sin(az-from.theta),Math.cos(az-from.theta))
    const time = performance.now()
    const duration = immediate || matchMedia('(prefers-reduced-motion: reduce)').matches ? 0 : 430
    const move = now=>{
      const t = duration ? Math.min(1,(now-time)/duration) : 1
      const a = t*t*(3-2*t)
      controls.target.lerpVectors(center,front.set(0,y,0),a)
      camera.position.setFromSphericalCoords(
        from.radius*(1-a)+distance*a,from.phi*(1-a)+(Math.PI/2-el)*a,from.theta+angle*a
      ).add(controls.target)
      controls.update()
      if (t<1) frame=requestAnimationFrame(move)
      else draw()
    }
    move(time)
    buttons.forEach((b,i)=>b.setAttribute('aria-pressed',String(i===index)))
  }
  function resize(){
    const ratio = Math.min(2,Math.max(1.5,devicePixelRatio),2688/Math.max(innerWidth,innerHeight))
    renderer.setSize(Math.round(innerWidth*ratio),Math.round(innerHeight*ratio),false)
    camera.aspect=innerWidth/innerHeight
    camera.updateProjectionMatrix()
    select(current,true)
  }
  resize()
  controls.addEventListener('change',draw)
  addEventListener('resize',resize)
  buttons.forEach((b,i)=>b.addEventListener('click',()=>select(i)))
  addEventListener('keydown',e=>{
    if(!e.altKey && !e.metaKey && !e.ctrlKey && /^[1-4]$/.test(e.key))select(Number(e.key)-1)
  })
  document.querySelector('img').hidden=true
  document.querySelector('footer').hidden=false
  if (renderer.backend.isWebGPUBackend) renderer.backend.device.lost.then(()=>{
    document.querySelector('img').hidden=false
    document.querySelector('footer').hidden=true
    canvas.hidden=true
  })
}
open().catch(error=>console.warn('Using the Blender still',error))

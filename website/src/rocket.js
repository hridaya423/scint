import * as THREE from 'three/webgpu'
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js'
import vehicle from '../vehicle/rocket.glb'

// Four strip lights in the vehicle's reflection probe reveal the cylindrical skin.
function studio(){
  const w = 256, h = 128
  const pixels = new Float32Array(w*h*4)
  for (let y=0;y<h;y++) for (let x=0;x<w;x++) {
    const u=x/w, v=y/h
    const panel=(c,s) => Math.exp(-(((u-c)/s)**4 + ((v-.52)/.29)**6))
    const base=.05+v*.13+panel(.58,.05)*3.6+panel(.94,.014)*6.1+panel(.82,.032)*2.3+panel(.698,.009)*1.4
    const rim=panel(.22,.044)*6.8+panel(.43,.026)*2.1
    pixels.set([base+.19*rim,base+.4*rim,base+rim,1],(y*w+x)*4)
  }
  const t = new THREE.DataTexture(pixels,w,h,THREE.RGBAFormat,THREE.FloatType)
  t.mapping = THREE.EquirectangularReflectionMapping
  t.needsUpdate = true
  return t
}

export async function createRocket(modelCanvas, inspect=false){
  const renderer = new THREE.WebGPURenderer({canvas:modelCanvas,antialias:true,alpha:true})
  const [gltf] = await Promise.all([new GLTFLoader().parseAsync(vehicle.buffer,''),renderer.init()])
  const webgpu = renderer.backend.isWebGPUBackend
  const scene = new THREE.Scene()
  const shipPivot = new THREE.Group()
  const bounds = new THREE.Box3().setFromObject(gltf.scene,true)
  const length = bounds.max.y-bounds.min.y
  gltf.scene.position.sub(bounds.getCenter(new THREE.Vector3()))
  shipPivot.scale.setScalar(1/length)
  shipPivot.add(gltf.scene)
  scene.add(shipPivot)
  const camera = new THREE.OrthographicCamera(-.2,.2,.501,-.501,.1,10)
  camera.position.set(0,0,3)
  renderer.setClearColor(0,0)
  renderer.toneMapping = THREE.NeutralToneMapping
  renderer.toneMappingExposure = 1.12
  scene.environment = studio()
  scene.environmentIntensity = .29
  function light(hex,power,x,y,z) {
    const l = new THREE.DirectionalLight(hex,power)
    l.position.set(x,y,z)
    scene.add(l)
    return l
  }
  const key = light(0xfff8ef,3.45,-4,2.1,2.1)
  const rim = light(0x82aeff,4.1,3,.2,-1.8)
  light(0xc8dcff,2.2,1,4,-1)
  if (webgpu) {
    renderer.shadowMap.enabled=true
    renderer.shadowMap.type=THREE.PCFShadowMap
    key.castShadow=true
    key.shadow.mapSize.set(inspect?2048:512,inspect?4096:1024)
    Object.assign(key.shadow.camera,{left:-.21,right:.21,top:.56,bottom:-.56,near:4,far:6.5})
    key.shadow.camera.updateProjectionMatrix()
    key.shadow.normalBias=.00022
    key.shadow.bias=-.00014
    gltf.scene.traverse(o=>{if (o.isMesh) o.receiveShadow=o.castShadow=true})
  }
  const under = new THREE.PointLight(0x589dff,.079,1.45,2)
  under.position.set(.01,-.56,.079)
  scene.add(under)
  if (!inspect) {
    scene.environmentIntensity=.56
    key.intensity=4.55
    rim.intensity=9.7
    light(0xb1d3ff,7.78,-3,1.2,-1.85)
    shipPivot.rotation.y=-.345
    gltf.scene.traverse(o=>{
      if(o.material?.name==='Hare'){
        o.material.emissive.setHex(0xadcfff)
        o.material.emissiveIntensity=.48
      }
    })
  }
  return {renderer,webgpu,scene,shipPivot,camera,under}
}

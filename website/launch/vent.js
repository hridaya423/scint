import {box,readback} from './optics.js'

// Near-field vapour rolling from the fairing seam, then out of the flame trench.
export async function vent(device,noise,width,height){
 const screen=box(width,height)
 const ctx=screen.getContext('webgpu')
 const format=navigator.gpu.getPreferredCanvasFormat()
 ctx.configure({device,format,alphaMode:'premultiplied',usage:GPUTextureUsage.COPY_SRC|GPUTextureUsage.RENDER_ATTACHMENT})
 const frame=readback(device,screen)
 const buf=device.createBuffer({size:32,usage:GPUBufferUsage.COPY_DST|GPUBufferUsage.UNIFORM})
 const module=device.createShaderModule({code:`
 struct P{size:vec2f,t:f32,nozzle:f32,span:f32,aim:f32,roll:f32,thrust:f32}
 @group(0) @binding(0) var<uniform> u:P;
 @group(0) @binding(1) var noise:texture_3d<f32>;
 @group(0) @binding(2) var rep:sampler;
 @vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{
  return vec4f(2.*vec2f(f32((i<<1u)&2u),f32(i&2u))-1.,0.,1.);
 }
 fn n(p:vec3f)->vec4f{return textureSampleLevel(noise,rep,p,0.);}
 @fragment fn fs(@builtin(position) pix:vec4f)->@location(0) vec4f{
  let uv=(pix.xy/u.size-.5)*vec2f(1.,-.65);
  let axis=mat2x2f(cos(u.roll),sin(u.roll),-sin(u.roll),cos(u.roll))*uv*u.span;
  let t=u.t;
  let x=axis.x;
  let y=axis.y+u.aim;
  let elapsed=max(t-1.49,0.);
  let pre=1.-smoothstep(.92,1.63,t);
  let ht=select(u.nozzle+uv.y-.325,y-.312,t<1.16);
  let a=abs(x);
  let side=sign(x);
  let spread=.055+.62*elapsed;
  let radius=.08+.18*elapsed;
  let c=vec2f(a-spread,ht+.054+.024*sin(x*19.)-a*.15);
  let trench=exp(-dot(c,c)/(radius*radius))*(1.-pre);
  let fall=(ht+.074)*9.;
  let vent=exp(-abs(x+.069-.11*ht)*39.)*exp(-fall*fall)*pre;
  let strength=(vent*1.78+trench*2.33)*smoothstep(.29,.65,t)*(1.-smoothstep(1.75,2.37,t));
  if(strength<.002){return vec4f(0.);}
  let phase=select(vec2f(-.46*side*t,.19*t),vec2f(t*.062,t*.089),t<1.16);
  let glow=exp(-abs(uv.x)*6.)*u.thrust;
  let base=mix(vec3f(.29,.43,.74),vec3f(1.,1.,1.),glow);
  var color=vec3f(0.);var tau=1.;
  for(var i=0;i<26;i++){
   let z=f32(i)/26.-.5;
   let p=vec3f((vec2f(x,ht)+phase)*mix(2.16,5.1,pre),z*.65);
   let q=n(p+vec3f(0.,0.,.13*t));
   let k=p+vec3f(q.wyz-.5)*.154;
   let v=n(k*2.1).yzx;
   let w=n(k*5.+.26*v).w;
   let raw=.52*q.x+.26*q.y+.28*v.y+.16*w-.602;
   let a1=clamp(raw*strength*(.84-z*z*3.)*.13,0.,1.);
   color+=base*a1*tau*(.62+v.z*.71);
   tau*=1.-a1;
  }
  return vec4f(min(color,vec3f(1.-tau)),1.-tau);
 }`})
 const pipe=await device.createRenderPipelineAsync({layout:'auto',vertex:{module,entryPoint:'vs'},fragment:{module,entryPoint:'fs',targets:[{format}]}})
 const sampler=device.createSampler({magFilter:'linear',minFilter:'linear',addressModeU:'repeat',addressModeV:'repeat',addressModeW:'repeat'})
 const bind=device.createBindGroup({layout:pipe.getBindGroupLayout(0),entries:[{binding:0,resource:{buffer:buf}},{binding:1,resource:noise.createView()},{binding:2,resource:sampler}]})
 return async (t,{field,aim,roll,nozzle,flash})=>{
  device.queue.writeBuffer(buf,0,new Float32Array([width,height,t,nozzle/1600,field,aim,roll,flash]))
  const e=device.createCommandEncoder()
  const p=e.beginRenderPass({colorAttachments:[{view:ctx.getCurrentTexture().createView(),loadOp:'clear',storeOp:'store',clearValue:[0,0,0,0]}]})
  p.setPipeline(pipe);p.setBindGroup(0,bind);p.draw(3);p.end()
  device.queue.submit([e.finish()])
  return frame()
 }
}

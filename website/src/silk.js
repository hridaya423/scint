import { surface } from './surface.js'
import { floats } from './cloth.js'

export async function hardware(target,mesh,tile,onLost){
  const adapter=await navigator.gpu?.requestAdapter()
  if(!adapter)return
  const device=await adapter.requestDevice()
  const format=navigator.gpu.getPreferredCanvasFormat()
  const vertex=device.createBuffer({size:mesh.vertices.byteLength,usage:GPUBufferUsage.COPY_DST|GPUBufferUsage.VERTEX})
  const index=device.createBuffer({size:mesh.index.byteLength,usage:GPUBufferUsage.COPY_DST|GPUBufferUsage.INDEX})
  device.queue.writeBuffer(index,0,mesh.index)
  const tex=device.createTexture({size:[1024,576],format:'rgba8unorm',usage:GPUTextureUsage.COPY_DST|GPUTextureUsage.TEXTURE_BINDING})
  device.queue.writeTexture({texture:tex},tile,{bytesPerRow:4096},[1024,576])
  const module=device.createShaderModule({code:`
    struct Vertex {
      @builtin(position) position: vec4f,
      @location(0) uv: vec2f,
      @location(1) color: vec4f
    }
    @vertex fn vs(@location(0) pos: vec4f,@location(1) color: vec4f) -> Vertex {
      return Vertex(vec4f(pos.xy,0.,1.),pos.zw,color/255.);
    }
    @group(0) @binding(0) var cloth: texture_2d<f32>;
    @group(0) @binding(1) var thread: sampler;
    @fragment fn fs(f: Vertex) -> @location(0) vec4f {
      let sample = textureSample(cloth,thread,f.uv);
      let silk = mix(f.color.rgb,f.color.www,sample.r);
      return vec4f(silk*sample.g*1.992,1.);
    }`})
  const pipeline=await device.createRenderPipelineAsync({
    layout:'auto',vertex:{module,entryPoint:'vs',buffers:[{arrayStride:floats*4,attributes:[
      {shaderLocation:0,offset:0,format:'float32x4'},{shaderLocation:1,offset:16,format:'float32x4'}
    ]}]},fragment:{module,entryPoint:'fs',targets:[{format}]}
  })
  const group=device.createBindGroup({layout:pipeline.getBindGroupLayout(0),entries:[
    {binding:0,resource:tex.createView()},
    {binding:1,resource:device.createSampler({magFilter:'linear',minFilter:'linear'})}
  ]})
  const {canvas,present}=surface(target)
  const context=canvas.getContext('webgpu')
  context.configure({device,format,alphaMode:'premultiplied'})
  device.lost.then(onLost)
  return (w,h)=>{
    if(canvas.width!==w || canvas.height!==h){canvas.width=w;canvas.height=h}
    device.queue.writeBuffer(vertex,0,mesh.vertices)
    const encoder=device.createCommandEncoder()
    const pass=encoder.beginRenderPass({colorAttachments:[{
      view:context.getCurrentTexture().createView(),clearValue:[0,0,0,0],loadOp:'clear',storeOp:'store'
    }]})
    pass.setPipeline(pipeline)
    pass.setBindGroup(0,group)
    pass.setVertexBuffer(0,vertex)
    pass.setIndexBuffer(index,'uint16')
    pass.drawIndexed(mesh.index.length)
    pass.end()
    device.queue.submit([encoder.finish()])
    present()
  }
}

// The inline viewer has no GPU adapter. Interpolate the same triangles there.
export function software(canvas,{vertices:m,index},tile){
  const c=canvas.getContext('2d')
  let frame
  return (w,h)=>{
    if(!frame || frame.width!==w || frame.height!==h){
      canvas.width=w;canvas.height=h
      frame=c.createImageData(w,h)
    }
    const out=frame.data
    out.fill(0)
    for(let k=0;k<index.length;k+=3){
      const a=index[k]*floats,b=index[k+1]*floats,d=index[k+2]*floats
      const ax=(m[a]+1)*w*.5, ay=(1-m[a+1])*h*.5
      const bx=(m[b]+1)*w*.5, by=(1-m[b+1])*h*.5
      const cx=(m[d]+1)*w*.5, cy=(1-m[d+1])*h*.5
      const det=(by-cy)*(ax-cx)+(cx-bx)*(ay-cy)
      if(Math.abs(det)<1e-6)continue
      const x0=Math.max(0,Math.floor(Math.min(ax,bx,cx))),x1=Math.min(w,Math.ceil(Math.max(ax,bx,cx)))
      const y0=Math.max(0,Math.floor(Math.min(ay,by,cy))),y1=Math.min(h,Math.ceil(Math.max(ay,by,cy)))
      for(let y=y0;y<y1;y++)for(let x=x0;x<x1;x++){
        const r=((by-cy)*(x+.5-cx)+(cx-bx)*(y+.5-cy))/det
        const s=((cy-ay)*(x+.5-cx)+(ax-cx)*(y+.5-cy))/det
        const t=1-r-s
        if(r<-.00001||s<-.00001||t<-.00001)continue
        const u=(m[a+2]*r+m[b+2]*s+m[d+2]*t)*1023
        const v=(m[a+3]*r+m[b+3]*s+m[d+3]*t)*575
        const i=((v|0)*1024+(u|0))*4, j=(y*w+x)*4
        const ink=tile[i]/255, light=tile[i+1]/128
        const white=ink*(m[a+7]*r+m[b+7]*s+m[d+7]*t)
        for(let n=4;n<=6;n++)out[j+n-4]=light*(white+(1-ink)*(m[a+n]*r+m[b+n]*s+m[d+n]*t))
        out[j+3]=255
      }
    }
    c.putImageData(frame,0,0)
  }
}

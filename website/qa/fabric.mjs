import assert from 'node:assert/strict'
import {fabric, floats} from '../src/cloth.js'

for(const aspect of [1.115,1.13,1.356,1.37]){
  const mesh=fabric(), v=mesh.vertices
  mesh.project(aspect,0)
  const rest=v.slice()
  const index=mesh.index
  let ymin=1,ymax=-1
  for(let i=0;i<130;i++){
    const grab=i<40 || i>96 ? null : {u:.99,v:i<68?.02:.98,x:i<68?-31:31,y:i<68?-40:40}
    if(i===41 || i===69)mesh.pluck(grab.u,grab.v,1)
    mesh.step(grab)
    mesh.step(grab)
    mesh.project(aspect,[23.59,48.86,127.72,152.15][i-94]??i*.117)
    for(let t=0;t<index.length;t+=3){
      const a=index[t]*floats,b=index[t+1]*floats,c=index[t+2]*floats
      const area=(v[b]-v[a])*(v[c+1]-v[a+1])-(v[c]-v[a])*(v[b+1]-v[a+1])
      assert.ok(area>0,'Crossed threads at the free edge')
    }
    const corner=v.length-floats
    ymin=Math.min(ymin,v[corner+1])
    ymax=Math.max(ymax,v[corner+1])
    const t=(i*193%(index.length/3))*3
    const mid=n=>(v[index[t]*floats+n]+v[index[t+1]*floats+n]+v[index[t+2]*floats+n])/3
    const hit=mesh.hit((1+mid(0))/2,(1-mid(1))/2)
    assert.ok(hit && Math.abs(hit.u-mid(2))<1e-5 && Math.abs(hit.v-mid(3))<1e-5)
    assert.equal(mesh.hit(.01,.98),undefined)
    for(let k=0;k<v.length;k+=floats){
      assert.ok(Math.abs(v[k])<=1 && Math.abs(v[k+1])<=1,'Hem clipped by the canvas')
      if(v[k+2]<.03)assert.ok(v[k]===rest[k] && v[k+1]===rest[k+1],'Hoist moved away from the mast')
      if(v[k+2]>0)assert.ok(v[k]>v[k-floats],'Fold reversed a row of the print')
      const green=v[k+5],blue=v[k+6]
      assert.ok(blue>0 && blue<=255,'Dye clipped before applying the weave')
      assert.ok(green<blue*.48,'Moving cyan glint on matte fabric')
    }
  }
  assert.ok(ymax-ymin>.15,'The fly stayed rigid')
  mesh.reset()
  mesh.project(aspect,0)
  assert.deepEqual(v,rest)
}

import assert from 'node:assert/strict'
import {fabric, floats} from '../src/cloth.js'

for(const aspect of [1.13,1.54]){
  const mesh=fabric(), v=mesh.vertices
  for(let i=0;i<80;i++){
    mesh.project(aspect,i*.117)
    for(let k=0;k<v.length;k+=floats){
      assert.ok(Math.abs(v[k])<=1 && Math.abs(v[k+1])<=1,'Hem clipped by the canvas')
      if(v[k+2]>0)assert.ok(v[k]>v[k-floats],'Fold reversed a row of the print')
      const green=v[k+5],blue=v[k+6]
      assert.ok(blue>0 && blue<=255,'Dye clipped before applying the weave')
      assert.ok(green<blue*.48,'Moving cyan glint on matte fabric')
    }
  }
}

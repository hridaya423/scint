import {open} from './gpu.mjs'
import assert from 'node:assert/strict'
import {pathToFileURL} from 'node:url'
import {readFile, writeFile, mkdir} from 'node:fs/promises'

const dir='qa/output/air'
await mkdir(dir,{recursive:true})
const browser=await open()
try{
  const page=await browser.newPage()
  page.on('console',msg=>console.log(msg.text().slice(0,280)))
  await page.goto(pathToFileURL('plume/plume.js').href)
  const results=await page.evaluate(async ([code,volume])=>{
    const {createPlume}=await import(URL.createObjectURL(new Blob([code],{type:'text/javascript'})))
    const adapter=await navigator.gpu.requestAdapter()
    const device=await adapter.requestDevice()
    const w=1344,h=350
    const canvas=new OffscreenCanvas(w,h)
    const fx=await createPlume(canvas,device,Uint8Array.from(atob(volume),c=>c.charCodeAt(0)))
    const out=document.createElement('canvas')
    out.width=w;out.height=h
    const ctx=out.getContext('2d',{willReadFrequently:true})
    const results=[]
    const wrap=50*Math.PI/.49
    let last
    for(const t of [4.3,30,90,99.999,100.001,240,wrap-.001,wrap+.001,900,3600,86400]){
      // Complete both sides of the temporal blend at the chosen clock time.
      for(let i=0;i<(results.length?18:1);i++)fx.render(t)
      await device.queue.onSubmittedWorkDone()
      const bitmap=canvas.transferToImageBitmap()
      ctx.drawImage(bitmap,0,0)
      bitmap.close()
      const data=ctx.getImageData(0,0,w,h).data
      let total=0,bright=0,across=0,along=0
      for(let y=Math.round(.63*h);y<h*.96;y++){
        for(let x=w/2-48;x<w/2+48;x++){
          const p=(y*w+x)*4
          across+=Math.abs(data[p]-data[p-4])
          along+=Math.abs(data[p]-data[p-w*4])
          bright+=data[p]
          total++
        }
      }
      if(last && t-last.t<.01){
        let difference=0
        for(let i=0;i<data.length;i+=4)difference+=Math.abs(data[i]-last.data[i])
        if(difference/(w*h)>2)throw Error('Clock discontinuity at '+t)
      }
      last={t,data}
      results.push({t,mean:bright/total,across:across/total,along:along/total,image:out.toDataURL().split(',')[1]})
    }
    fx.destroy()
    device.destroy()
    return results
  },[await readFile('plume/plume.js','utf8'),await readFile('plume/cumulus.bin.gz','base64')])
  for(const {t,mean,across,along,image} of results){
    console.log(t,...[mean,across,along].map(n=>n.toFixed(2)))
    await writeFile(dir+'/'+t+'.png',Buffer.from(image,'base64'))
  }
  for(const {t,mean,across,along} of results){
    assert.ok(mean>40,'Dark or empty exhaust at '+t)
    assert.ok(across<along*1.6,'Vertical streaks at '+t+'s')
  }
}finally{await browser.close()}

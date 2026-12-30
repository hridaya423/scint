import {open} from './gpu.mjs'
import {pathToFileURL} from 'node:url'
import {mkdir} from 'node:fs/promises'
import assert from 'node:assert/strict'

const out='qa/output/cut/opening'
await mkdir(out,{recursive:true})
const url=pathToFileURL(process.argv[2]||'qa/output/liftoff.html').href
const browser=await open()
try{
  for(const [width,height] of [[390,844],[1280,1024],[1600,740]]){
    const page=await browser.newPage({viewport:{width,height}})
    const errors=[]
    page.on('pageerror',e=>errors.push(e.message))
    const now=Date.now()
    await page.clock.install({time:new Date(now)})
    await page.clock.pauseAt(new Date(now+1000))
    const films=new Set()
    page.on('request',request=>{
      if(request.url().endsWith('.mp4'))films.add(request.url().split('/').pop())
    })
    await page.goto(url)
    const film=page.locator('#take')
    await film.evaluate(async el=>{
      if(!el.readyState)await new Promise(resolve=>el.addEventListener('loadeddata',resolve,{once:true}))
      el.pause()
      el.currentTime=0
    })
    await page.clock.runFor(50)
    const stage=page.locator('.launch-screen')
    const dims=await stage.boundingBox()
    assert.equal(await film.evaluate(v=>v.playbackRate),1)
    assert.equal(await film.evaluate(v=>v.duration),2.8)
    if(await film.getAttribute('data-mobile-src')){
      assert.deepEqual([...films],[width<=800?'intro.mp4':'liftoff.mp4'])
    }
    console.log(width,height,dims)
    await page.screenshot({path:out+'/'+width+'-start.jpg',quality:92})
    assert.ok(Math.abs(dims.y)<1 && Math.abs(dims.x)<1 && Math.abs(dims.height-height)<1 && Math.abs(dims.width-width)<1,'The launch must fill the viewport')
    let locked, horizon=Infinity
    for(const t of [.25,.62,.92,1.16,1.56,1.84,1.92,1.94,2.01,2.15,2.32,2.55,2.79]){
      await film.evaluate((el,t)=>new Promise(resolve=>{
        el.addEventListener('seeked',resolve,{once:true})
        el.currentTime=t
      }),t)
      await page.clock.runFor(50)
      await page.screenshot({path:out+'/'+width+'-'+t+'.jpg',quality:94})
      if(t>=.51 && t<1.17){
        const rect=await film.boundingBox()
        assert.ok(rect.x<1 && rect.y<1 && rect.x+rect.width>=width-1 && rect.y+rect.height>=height-1)
      }
      const box=await film.boundingBox()
      if(t>=1.16 && t<=1.94)assert.ok(box.y<1,'Top of the video cuts across the rocket')
      if(width===390 && t>=1.56){
        assert.ok(box.y+box.height<=horizon+1,'Cloud line reversed during the pullback')
        horizon=box.y+box.height
      }
      if(t>=2.32){
        locked??=box
        assert.deepEqual(box,locked,'Camera moved during the dissolve')
        const opacity=await stage.evaluate(el=>+getComputedStyle(el).opacity)
        if(t===2.55)assert.ok(Math.abs(opacity-.5)<.02,'Missing midpoint of dissolve')
        if(t===2.79)assert.equal(opacity,0)
      }
    }
    if(width===390){
      await page.clock.runFor(2300)
      assert.equal(await stage.isVisible(),false,'Stalled intro still covers the page at 3 seconds')
    }else await page.keyboard.press('Escape')
    assert.equal(await stage.isVisible(),false)
    assert.equal(await page.locator('.pitch').isVisible(),true)
    await page.screenshot({path:out+'/'+width+'-after.jpg',quality:94})
    assert.deepEqual(errors,[])
    await page.close()
  }
}finally{await browser.close()}

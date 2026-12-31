import assert from 'node:assert/strict'
import {pathToFileURL} from 'node:url'
import {mkdir} from 'node:fs/promises'
import {open} from './gpu.mjs'

const out='qa/output/moon/'
await mkdir(out,{recursive:true})
const url=pathToFileURL(process.argv[2]||'qa/output/liftoff.html').href
const browser=await open()
try{
  for(const mode of ['webgpu','software']){
    const p=await browser.newPage({viewport:{width:1440,height:900}})
    const errors=[]
    p.on('pageerror',e=>errors.push(e.message.slice(0,220)))
    p.on('console',m=>{if(m.type()==='warning')console.log(m.text().slice(0,250));if(m.type()==='error')errors.push(m.text().slice(0,220))})
    if(mode==='software')await p.addInitScript(()=>{
      Object.defineProperty(navigator,'gpu',{value:undefined})
      document.addEventListener('DOMContentLoaded',()=>document.querySelector('.flag').style.width='0')
    })
    await p.goto(url+'#get-started')
    const section=p.locator('#get-started'), moon=p.locator('.moon'), flag=p.locator('.flag')
    if(mode==='software'){
      await p.waitForFunction(()=>document.querySelector('.moon').dataset.renderer==='software')
      await flag.evaluate(el=>el.style.removeProperty('width'))
    }
    await section.scrollIntoViewIfNeeded()
    await p.waitForFunction(mode=>document.querySelector('.moon.landed')?.dataset.renderer===mode,mode,{timeout:7500})
    console.log(mode,await moon.getAttribute('data-renderer'),errors)
    assert.equal(await section.locator('img,video').count(),0)
    assert.equal(await p.locator('video').evaluate(v=>v.currentTime),0)
    const shot=name=>section.screenshot({path:out+mode+'-'+name+'.png'})
    await p.waitForTimeout(2900)
    const blueRim=await p.locator('.landscape').evaluate(c=>{
      const {width:w,height:h}=c,ctx=c.getContext('2d')
      const pixels=ctx.getImageData(0,Math.floor(.56*h),w,Math.ceil(.36*h)).data
      let blue=0
      for(let x=0;x<w;x++){
        // Follow the solid ground up to its edge, skipping isolated stars above it.
        let i=pixels.length-4*w+4*x
        if(!pixels[i+3]) throw Error('Missing ground at '+x)
        while(i>=4*w && pixels[i-4*w+3]) i-=4*w
        if(pixels[i+2]-pixels[i]>24)blue++
      }
      return blue/w
    })
    assert.ok(blueRim<.02,'Blue outline along the lunar horizon')
    const sample=await shot('wave')
    await p.waitForTimeout(620)
    const later=await shot('wave-later')
    assert.ok(!sample.equals(later),'Flag stopped waving without input')
    const box=await flag.boundingBox()
    const cursor=()=>flag.evaluate(el=>getComputedStyle(el).cursor)
    await p.mouse.move(box.x+box.width*.5,box.y+box.height*.06)
    assert.notEqual(await cursor(),'grab','Empty sky caught the pointer')
    await p.mouse.move(box.x+box.width*.66,box.y+box.height*.55)
    assert.equal(await cursor(),'grab')
    await p.mouse.down()
    assert.equal(await cursor(),'grabbing')
    await p.mouse.move(box.x+box.width*.49,box.y+box.height*.82,{steps:8})
    await p.waitForTimeout(250)
    const pulled=await shot('drag')
    assert.ok(!pulled.equals(later))
    await p.mouse.up()
    assert.notEqual(await cursor(),'grabbing')
    await p.mouse.move(40,200)
    await p.waitForTimeout(2900)
    const after=await shot('release')
    await p.waitForTimeout(450)
    assert.ok(!after.equals(await section.screenshot()),'Wind must resume after a drag')
    await p.mouse.move(box.x+box.width*.55,box.y+box.height*.5)
    await p.mouse.down()
    assert.equal(await cursor(),'grabbing')
    await p.emulateMedia({reducedMotion:'reduce'})
    await p.waitForTimeout(180)
    assert.equal(await moon.evaluate(el=>el.classList.contains('dragging')),false,'Reduced motion left a drag active')
    await p.mouse.up()
    const rest=await shot('rest')
    await p.mouse.move(box.x+box.width*.7,box.y+box.height*.5,{steps:7})
    assert.ok(rest.equals(await section.screenshot()))
    const toggle=section.locator('summary').first()
    await toggle.click()
    assert.ok(await section.locator('pre').first().isVisible())
    await toggle.click()
    await p.setViewportSize({width:390,height:844})
    await section.scrollIntoViewIfNeeded()
    await p.waitForFunction(()=>document.querySelector('.landscape').width / document.querySelector('.landscape').height<1.6)
    await p.emulateMedia({reducedMotion:'no-preference'})
    const narrow=await shot('phone')
    await p.waitForTimeout(550)
    assert.ok(!narrow.equals(await shot('phone-later')),'No wind on mobile')
    assert.equal(await p.evaluate(()=>document.documentElement.scrollWidth),390)
    // The fabric can keep the same pixel size when the ground gets wider.
    for (const width of [402,425]){
      await p.setViewportSize({width,height:744})
      await p.waitForFunction(()=>{
        const c=document.querySelector('.landscape')
        return Math.abs(c.width/c.height-c.clientWidth/c.clientHeight)<.01
      },null,{timeout:3500})
    }
    assert.deepEqual(errors,[])
    await p.close()
  }
}finally{await browser.close()}

import { open } from './gpu.mjs'
import { pathToFileURL } from 'node:url'
import { mkdir } from 'node:fs/promises'
import {linux, programs, memory, wsl, mac, macBuilds, macM4, macPrograms, macReport} from '../benchmarks/data.mjs'
import assert from 'node:assert/strict'

const {commands,compiler} = linux
const traces=memory.filter(sample=>sample.group_kib!=null)
const timings=memory.filter(sample=>sample.group_kib==null)
const median=(times,n=6)=>{
  assert.equal(times.length,n)
  const sorted=[...times].sort((a,b)=>a-b)
  return (sorted[n/2-1]+sorted[n/2])/2
}
const ms=n=>n.toLocaleString('en-US',{minimumFractionDigits:1,maximumFractionDigits:1})
function comparison(samples,metric,baseline,tool){
  const projects=Object.keys(commands.release)
  const ratios=projects.map(project=>{
    const value=arm=>median(samples.filter(row=>row.project===project && row.tool===arm).map(row=>row[metric]),metric==='group_kib'?8:6)
    return value(tool)/value(baseline)
  })
  const change=ratios.reduce((a,b)=>a*b,1)**(1/projects.length)-1
  return (100*Math.abs(change)).toFixed(1)+'% '+(change>0?'more':'less')
}
const races=['release','edit-dev','check-after-build','repeat-check'].map(key=>{
  const {scint,stock}=commands[key][key==='release'?'just':'ripgrep']
  const a=median(scint),b=median(stock)
  return {
    reach:a/b, times:[ms(a),ms(b)], labels:[b,a].map(t=>t>=1000?(t/1000).toFixed(2)+' s':ms(t)+' ms'),
    ratio:(b/a).toPrecision(3)
  }
})
const url=pathToFileURL(process.argv[2] || 'qa/output/liftoff.html').href
const output='qa/output/'
await mkdir(output,{recursive:true})
const browser=await open()
try {
  const errors=[]
  const page=await browser.newPage({viewport:{width:1440,height:900}})
  page.on('console',m=>{
    if(['error','warning'].includes(m.type())) console.log(m.text().slice(0,360))
    if(m.type()==='error')errors.push(m.text().slice(0,320))
  })
  page.on('pageerror',e=>{console.error(e.message.slice(0,320));errors.push(e.message)})
  const shot=(name,selector='.hero')=>page.locator(selector).screenshot({path:output+name+'.png',timeout:9000})
  await page.goto(url)
  const state=()=>page.locator('.hero').getAttribute('data-renderer')
  const take=page.locator('#take')
  await page.waitForFunction(()=>document.querySelector('#take').currentTime>0,null,{timeout:7500})
  await page.waitForFunction(()=>document.querySelector('#take').ended,null,{timeout:9500})
  const quality=await take.evaluate(v=>[v.duration,v.videoWidth,v.getVideoPlaybackQuality().totalVideoFrames,v.getVideoPlaybackQuality().droppedVideoFrames])
  console.log('Autoplay',quality)
  assert.equal(quality[1],1800)
  assert.equal(quality[0],2.8)
  assert.equal(quality[2],168)
  await page.waitForFunction(()=>document.querySelector('.hero').dataset.renderer==='webgpu',null,{timeout:6000})
  await page.evaluate(()=>document.fonts.ready)
  await page.waitForTimeout(390)
  await page.evaluate(()=>document.fonts.load("14px Departure"))
  assert.ok(await page.evaluate(()=>[...document.fonts].filter(font=>font.status==='loaded' && /^(Flight|Pixel|Departure)$/.test(font.family)).length===3))
  const speedups=Object.values(commands.release).map(s=>median(s.stock)/median(s.scint))
  const average=(speedups.reduce((a,b)=>a*b,1)**(1/speedups.length)).toFixed(2)
  assert.equal(races[0].ratio,Math.max(...speedups).toPrecision(3))
  assert.equal(await page.locator('.pitch p').innerText(),`Up to ${Math.round(Math.max(...speedups))}× faster cold builds`)
  assert.ok((await page.locator('#result-0 .results-note').innerText()).includes(average+'×'))
  assert.equal(await page.locator('.instructions pre').first().textContent(),'curl -fsSL https://github.com/hridaya423/scint/releases/download/v0.1.0/install.sh | sh')
  assert.equal(await page.locator('footer .star').getAttribute('href'),'https://github.com/hridaya423/scint')
  const checkPixels=async name=>{
    const image=await shot(name)
    const counts=await page.evaluate(async encoded=>{
      const blob=await (await fetch('data:image/png;base64,'+encoded)).blob()
      const img=await createImageBitmap(blob)
      const c=document.createElement('canvas')
      c.width=img.width;c.height=img.height
      const ctx=c.getContext('2d',{willReadFrequently:true});ctx.drawImage(img,0,0)
      const w=c.width
      function light(x,y,r,h){
        const d=ctx.getImageData(w*x,c.height-w*y,w*r,w*h).data
        let lit=0
        for(let j=0;j<d.length;j+=4)if(d[j]>92&&d[j+1]>112&&d[j+2]>132)lit++
        return lit/(d.length/4)
      }
      function blue(x,y,r,h){
        const d=ctx.getImageData(w*x,c.height-w*y,w*r,w*h).data
        let b=0
        for(let i=2;i<d.length;i+=4)b+=d[i]
        return b/(d.length/4)
      }
      return {
        shield:blue(.492,.288,.016,.046),
        sky:blue(.468,.345,.007,.025),
        hare:light(.484,.35,.03,.044),
        fire:light(.49,.15,.02,.082),
        steam:light(.04,.124,.92,.091)
      }
    },image.toString('base64'))
    console.log(name,counts)
    assert.ok(counts.shield+35 < counts.sky,'The black ship must stand out against the sky')
    assert.ok(counts.hare>.025,'The hare must be visible on the heat shield')
    assert.ok(counts.fire>.21&&counts.steam>.03)
  }
  await checkPixels('desktop')
  console.log('Live',await state(),await page.evaluate(async()=>{
    const adapter=await navigator.gpu?.requestAdapter()
    const times=[]
    for(let i=0;i<38;i++) times.push(await new Promise(r=>requestAnimationFrame(r)))
    const ms=times.slice(1).map((n,i)=>n-times[i]).sort((a,b)=>a-b)
    return [adapter?.info.vendor,adapter?.info.architecture,'RAF median / p90',ms[18],ms[33]]
  }))
  assert.equal(await state(),'webgpu')
  await page.mouse.move(1280,640)
  await page.waitForTimeout(510)
  await page.screenshot({path:output+'turn.png',clip:{x:528,y:165,width:384,height:635}})
  if(process.argv.includes('--flight-only')) {
    await browser.close()
    process.exit(0)
  }
  await page.emulateMedia({reducedMotion:'reduce'})
  await page.waitForTimeout(120)
  assert.equal(await state(),'poster')
  await page.emulateMedia({reducedMotion:'no-preference'})
  await page.waitForTimeout(120)
  assert.equal(await state(),'webgpu')
  assert.equal(await page.locator('.replay').count(),0)
  const intro=()=>page.waitForFunction(()=>document.documentElement.classList.contains('launching')&&!document.querySelector('video').paused)
  await page.reload()
  await intro()
  await page.waitForFunction(()=>document.querySelector('video').currentTime>.18)
  await shot('fairing-light')
  await take.evaluate(video=>{video.pause();video.currentTime=2.16})
  await page.waitForFunction(()=>!document.querySelector('video').seeking)
  await page.waitForTimeout(120)
  assert.equal(await page.locator('.pitch').isVisible(),false)
  assert.equal(await page.locator('.sun').isVisible(),false)
  await take.evaluate(video=>{video.currentTime=2.35})
  await page.waitForFunction(()=>document.documentElement.classList.contains('arriving'))
  assert.equal(await page.locator('.sun').isVisible(),false)
  await page.keyboard.press('Escape')
  assert.equal(await page.locator('.skip').isVisible(),false)
  await page.reload()
  await intro()
  await page.locator('.skip').click()
  assert.equal(await page.locator('.skip').isVisible(),false)
  assert.equal(await page.locator('nav a[href="how-it-works.html"]').count(),0)
  await page.locator('#faq a[href="how-it-works.html"]').click()
  await page.waitForURL(/how-it-works.html$/)
  await page.evaluate(()=>document.fonts.ready)
  assert.equal(await page.locator('article tbody tr').count(),6)
  assert.deepEqual(await page.locator('article tfoot td').allTextContents(),races[2].times.toReversed())
  assert.deepEqual(await page.locator('figure strong').allTextContents(),races[2].times.toReversed().map(t=>t+' ms'))
  await page.screenshot({path:output+'story.png'})
  await page.locator('.home').click()
  await page.waitForURL(url)
  await intro()
  await page.locator('.skip').click()
  assert.equal(await page.locator('.skip').isVisible(),false)
  await page.evaluate(()=>document.querySelector('a[href="#benchmarks"]').click())
  await page.waitForTimeout(850)
  await page.screenshot({path:output+'sprint.png'})
  await page.waitForTimeout(1000)
  await shot('finish','#benchmarks')
  const race=page.locator('.bm-race')
  assert.equal(await page.locator('.race-replay,.race-finish').count(),0)
  assert.deepEqual(await page.locator('.bm-tasks button').allInnerTexts(),['Cold builds','Rebuild after an edit','Check after a build','Repeat check'])
  assert.deepEqual(await page.locator('[data-time]').allTextContents(),races[0].labels)

  for(const i of [1,2,3,0]){
    const {labels,ratio}=races[i]
    const button=page.locator('[data-task="'+i+'"]')
    await button.click()
    assert.match(await page.locator('.bm-sub').innerText(),i===0?/“just”/:/ripgrep/)
    assert.deepEqual(await page.locator('[data-time]').allTextContents(),labels)
    assert.equal(await page.locator('[data-ratio]').innerText(),ratio)
    assert.equal(await page.locator('#result-select').inputValue(),'result-'+[0,2,6,8][i])
    assert.equal(await button.getAttribute('aria-checked'),'true')
  }
  await page.locator('.bm-race[data-running]').waitFor()
  await page.locator('[data-task="0"]').focus()
  await page.keyboard.press('End')
  assert.deepEqual(await page.locator('[data-time]').allTextContents(),races[3].labels)
  await page.keyboard.press('Home')
  await page.emulateMedia({reducedMotion:'reduce'})
  await page.locator('.bm-race:not([data-running])').waitFor()
  assert.equal(await race.getAttribute('data-running'),null)
  for(const i of [1,2,3,0]){
    await page.locator('[data-task="'+i+'"]').click()
    const positions=await page.locator('.lane canvas').evaluateAll(lanes=>lanes.map((canvas,lane)=>{
      const {width:w,height:h}=canvas
      const pixels=canvas.getContext('2d').getImageData(0,0,w,h).data
      const unit=Math.min(h/180,w/237)
      const start=36*unit, end=w-start
      const painted=(x,y)=>pixels[4*(Math.round(y)*w+Math.round(x))+3]>40
      if(!painted(start+1,h*.68) || !painted(end-1,h*.68)) throw Error('Missing shared endpoint')
      // The eye sits 17 pixels ahead of the contact point in the sprite.
      // Undo its horizontal offset, including the slope of the flight path.
      let eye=-1
      for(let k=0;k<pixels.length;k+=4){
        if(pixels[k]===2 && pixels[k+1]===8 && pixels[k+2]===16 && pixels[k+3]===255) eye=Math.max(eye,k/4%w)
      }
      const lift=h*(lane ? .035 : .353)
      let reach=(eye-17*unit-start)/(end-start)
      for(let i=0;i<3;i++){
        const angle=Math.max(-.46,Math.min(.46,Math.atan(4*lift*(2*reach-1)/(end-start))))
        reach=(eye-(17*Math.cos(angle)+19*Math.sin(angle))*unit-start)/(end-start)
      }
      return reach
    }))
    assert.ok(Math.abs(positions[0]-races[i].reach)<.016,'Cargo position at the finish for task '+i)
    assert.ok(Math.abs(positions[1]-1)<.016,'Scint must be at the finish')
  }
  await page.locator('link[rel=icon]').evaluate(async link=>{
    const icon=new Image()
    icon.src=link.href
    await icon.decode()
  })
  const menu=page.locator('#result-button')
  const picker=page.locator('#result-menu')
  const choose=async i=>{
    const platform=i>=23?'mac':i>=16?'wsl':'linux'
    const host=page.locator(`.platforms [data-platform="${platform}"]`)
    if(await host.getAttribute('aria-pressed')!=='true') await host.click()
    await menu.click()
    const anchor=await menu.boundingBox()
    const bounds=await picker.boundingBox()
    assert.ok(Math.abs(anchor.x-bounds.x)<1 && Math.abs(anchor.width-bounds.width)<1)
    assert.ok(bounds.height<=300 && bounds.y>=0 && bounds.y+bounds.height<=page.viewportSize().height)
    const choice=picker.locator('[value="result-'+i+'"]')
    const category=await choice.locator('..').getAttribute('aria-labelledby')
    await picker.locator('#'+category).click()
    await choice.click()
    assert.equal(await menu.getAttribute('aria-expanded'),'false')
  }
  assert.ok((await page.locator('#result-0 .method').textContent()).includes(compiler.slice(0,8)))
  assert.equal(await page.locator('.instructions').getByText(compiler.slice(0,8),{exact:true}).count(),1)
  const rowCounts=[9,9,1,9,9,9,1,1,9,2,2,2,10,7,9,9,4,3,3,3,3,3,3,3,3,3,3,3,3,3,3,1,1,3,9]
  assert.equal(await picker.locator('[value]').count(),rowCounts.length)
  await menu.click()
  await picker.getByRole('tab',{name:'Test'}).click()
  await menu.click()
  assert.ok(await picker.isHidden())
  await menu.focus()
  await page.keyboard.press('ArrowDown')
  await picker.locator('[value="result-0"]:focus').waitFor()
  await page.keyboard.press('ArrowRight')
  await page.keyboard.press('ArrowDown')
  await page.keyboard.press('Enter')
  assert.equal(await menu.locator('.selection').innerText(),'First check')
  await page.keyboard.press('Enter')
  await picker.locator('[value="result-5"]:focus').waitFor()
  await page.keyboard.type('whole')
  await picker.locator('[value="result-14"]:focus').waitFor()
  await page.keyboard.press('Escape')
  assert.equal(await menu.getAttribute('aria-expanded'),'false')
  assert.equal(await menu.locator('.selection').innerText(),'First check')
  assert.ok(await menu.evaluate(el=>el===document.activeElement))
  await choose(0)
  const release=Object.values(commands.release).sort((a,b)=>median(b.stock)-median(a.stock)).map(({scint})=>(median(scint)/1000).toFixed(2)+'s')
  assert.deepEqual(await page.locator('#result-0 tbody td:nth-last-child(2)').allTextContents(),release)
  const factors=Object.values(commands.release).sort((a,b)=>median(b.stock)-median(a.stock)).map(s=>(median(s.stock)/median(s.scint)).toFixed(2)+'×')
  assert.deepEqual(await page.locator('#result-0 tbody td:last-child').allTextContents(),factors)
  const speedup=Object.values(commands.release).reduce((x,s)=>x*median(s.stock)/median(s.scint),1)**(1/release.length)
  assert.equal(await page.locator('#result-0 strong').innerText(),speedup.toFixed(2)+'× as fast')
  for (const [i, count] of rowCounts.entries()) {
    await choose(i)
    assert.equal(await page.locator('.result-panel:visible').count(),1)
    assert.equal(await page.locator('#result-'+i+':visible tbody tr').count(),count)
    const tools=i===16 || i===17 ? 3 : 2
    assert.equal(await page.locator('#result-'+i+' thead th').count(),tools+3)
    assert.equal(await page.locator('#result-'+i+' th:last-child').first().textContent(),[13,14,15,33].includes(i)?'vs Rust':'Speedup')
    const unit=[13,14,15,33].includes(i)?'MiB':[2,3,6,7,8,12,16,17,21,22,26,27,28,29,30,32,34].includes(i)?'ms':'s'
    const units=await page.locator('#result-'+i+' tbody small').allTextContents()
    assert.equal(units.length,count*tools)
    assert.ok(units.every(u=>u===unit))
    const bars=await page.locator('#result-'+i+' tbody i').evaluateAll(items=>items.map(bar=>({
      width:bar.getBoundingClientRect().width/bar.parentElement.getBoundingClientRect().width,
      value:parseFloat(bar.closest('td').parentNode.cells[2+[...bar.parentElement.children].indexOf(bar)].textContent)
    })))
    const max=Math.max(...bars.map(bar=>bar.value))
    for(const bar of bars) assert.ok(Math.abs(bar.width - bar.value/max)<.005,'shared scale for result '+i)
    if(i===12){
      const neutral=Object.values(programs.workloads).filter(({vsStock:[,lo,hi]})=>lo<=0 && hi>=0)
      const names=await page.locator('#result-12 tr:has(.neutral) th').allTextContents()
      assert.deepEqual(names,neutral.map(s=>s.label))
      await shot('runtime','#results')
    }
    if(i===14 || i===15){
      const label=i===14 ? 'Whole-build memory' : 'Memory · THP off'
      const arm=i===14 ? 'scint' : 'no-thp'
      assert.equal(await menu.locator('.selection').innerText(),label)
      const view=page.locator('#result-'+i)
      assert.match(await view.locator('.method').textContent(),/Cargo.*PSS/)
      const expected=Object.keys(commands.release).map(project=>['stock',arm].map(tool=>{
        const sample=traces.filter(row=>row.project===project && row.tool===tool)
        return (median(sample.map(row=>row.group_kib),8)/1024).toFixed(2)
      })).sort((a,b)=>b[0]-a[0])
      const values=await view.locator('tbody tr').evaluateAll(rows=>
        rows.map(r=>[r.cells[2].firstChild.data,r.cells[3].firstChild.data]))
      assert.deepEqual(values,expected)
      const note=await view.locator('.results-note').innerText()
      const delta=comparison(traces,'group_kib','stock',arm)
      assert.ok(note.includes(delta+' peak RAM'))
      if(arm==='no-thp'){
        assert.ok(note.includes('MIMALLOC_ALLOW_THP=0'))
        assert.ok(note.includes(comparison(timings,'ns','scint','no-thp')+' time'))
      }else{
        assert.ok(note.includes('default settings') && note.includes('2 MiB'))
        assert.ok(!note.includes('MIMALLOC_ALLOW_THP=0'))
      }
      await shot(arm==='no-thp' ? 'memory-thp-off' : 'memory','#results')
    }
    if(i===16) await shot('forge','#results')
    if(i>=23){
      const panel=page.locator('#result-'+i)
      assert.equal(await panel.locator('.article-link').getAttribute('href'),macReport)
      assert.ok((await panel.locator('.method').textContent()).includes(mac.compiler.slice(0,8)))
      const metric = {
        23:['release','release'], 24:['dev','dev'], 25:['check','check'], 26:['dev','after'],
        27:['dev','repeat'], 28:['check','repeat'], 29:['dev','broken'], 30:['dev','repair'],
        31:['test','test'], 32:['test','test-repeat'], 33:['release','bytes']
      }[i]
      if(metric) {
        const [task,field] = metric
        if (i<=25) {
          const ratios = ['hexyl','ripgrep','just'].map(project=>{
            const time = tool => median(macM4.filter(r=>r.project===project && r.tool===tool && r.task===task).map(r=>r[field]),2)
            return time('stock') / time('scint')
          })
          const speed = Math.cbrt(ratios.reduce((a,b)=>a*b,1)).toFixed(2)
          assert.ok((await panel.locator('.method').textContent()).includes('M4 Pro with two Cargo jobs, Scint ran this command '+speed+'× as fast'))
        }
        const divisor = unit==='s' ? 1000 : unit==='MiB' ? 1024**2 : 1
        for (const row of await panel.locator('tbody tr').all()) {
          const label=await row.locator('th').innerText()
          for(const [n,tool] of ['stock','scint'].entries()) {
            const samples=macBuilds.filter(r=>r.project===label && r.tool===tool && r.task===task)
            assert.equal(await row.locator('td').nth(n+1).textContent(),(median(samples.map(r=>r[field]))/divisor).toFixed(2)+unit)
          }
        }
      }
      if(i===34) {
        const tasks=new Map([
          ['rg · literal','literal'], ['rg · regex','regex'], ['rg · alternation','alt'], ['rg · Unicode','unicode'],
          ['just · list','list'], ['just · summary','summary'], ['just · dump','dump'], ['just · dry run','dry-run'],
          ['hexyl · dump','hexdump']
        ])
        const rows=await panel.locator('tbody tr').all()
        assert.equal(rows.length,tasks.size)
        for(const row of rows) {
          const label=await row.locator('th').innerText()
          const task=tasks.get(label)
          assert.ok(tasks.delete(label), 'Unknown or duplicate runtime row '+label)
          const samples=macPrograms.filter(r=>r.task===task)
          const times=['stock','scint'].map(tool=>median(samples.filter(r=>r.tool===tool).map(r=>r.ns),24)/1e6)
          const cells=await row.locator('td:not(.tracks)').allTextContents()
          assert.deepEqual(cells,[...times.map(t=>t.toFixed(2)+'ms'), (times[0]/times[1]).toFixed(2)+'×'])
        }
        await shot('apple-silicon-runtime','#results')
      }
      if(i===23) await shot('apple-silicon','#results')
    }
    if(i>=18 && i<=22){
      const task=['release','dev','check','dev','check'][i-18]
      const field=i>=21?'repeat':task
      const rows=page.locator('#result-'+i+' tbody tr')
      for(const row of await rows.all()){
        const label=await row.locator('th').innerText()
        const runs=wsl.filter(r=>r.task===task && r.project===label)
        const time=tool=>median(runs.filter(r=>r.tool===tool).map(r=>r[field]))
        assert.equal(await row.locator('td').last().innerText(),(time('stock')/time('scint')).toFixed(2)+'×')
      }
      if(i===18) await shot('wsl','#results')
    }
  }
  await choose(0)
  await page.emulateMedia({reducedMotion:'no-preference'})
  await page.getByRole('link',{name:'FAQ',exact:true}).click()
  await page.waitForTimeout(790)
  const question=page.locator('#faq summary').first()
  await question.focus()
  await page.keyboard.press('Enter')
  assert.equal(await page.locator('#faq details[open]').count(),1)
  await page.keyboard.press('Enter')
  await page.evaluate(()=>document.querySelector('a[href="#get-started"]').click())
  await page.waitForTimeout(900)
  await shot('landing','#get-started')
  assert.equal(await page.locator('footer a[href="#top"]').count(),0)
  await page.evaluate(()=>scrollTo({top:0,behavior:'instant'}))
  await page.setViewportSize({width:390,height:844})
  await page.waitForTimeout(850)
  await checkPixels('phone')
  await page.screenshot({path:output+'full.png',fullPage:true})
  await page.emulateMedia({reducedMotion:'reduce'})
  await page.goto(url)
  await page.reload()
  await page.waitForTimeout(160)
  assert.equal(await state(),'poster')
  assert.equal(await take.evaluate(v=>v.paused&&v.currentTime===0),true)
  await shot('still-phone')
  await page.locator('.menu').click()
  await page.locator('#site-links a[href="#benchmarks"]').click()
  assert.equal(await page.locator('#site-links').isVisible(),false)
  assert.equal(new URL(page.url()).hash,'#benchmarks')
  await page.evaluate(()=>history.replaceState(null,'',location.href.split('#')[0]))
  const imagesReady=()=>page.evaluate(async()=>{
    const imgs=[...document.images]
    await Promise.all(imgs.map(i=>i.decode()))
    return imgs.every(i=>i.naturalWidth>0)
  })
  assert.ok(await imagesReady())
  for (const width of [320,360,375,390,414,600,601,720,768,980,1280,1920]){
    await page.setViewportSize({width,height:width<601?844:960})
    const warnings=await page.evaluate(()=>{
      const b=s=>document.querySelector(s).getBoundingClientRect()
      const list=[]
      if (b('.signature').right+2>b('nav').left) list.push('header')
      if (b('.pitch').bottom+1>=b('.sun').top || b('.pitch').top<b('header').bottom) list.push('headline')
      for (const el of document.querySelectorAll('.page,nav,#faq,.bm-wrap,.instructions,.pitch,pre,.foot-links')) if(el.scrollWidth-el.clientWidth>1)list.push(el.className||el.nodeName)
      return list
    })
    if(warnings.length)errors.push([width,warnings])
    if(width===320 || width===375){
      for(const i of [0,12,13,14,15,16,17,18,22,23,26,29,33,34]){
        await choose(i)
        assert.ok(await page.locator('#results').evaluate(el=>el.scrollWidth<=el.clientWidth+1))
        if(i>=18) assert.ok(await menu.evaluate(el=>el.offsetHeight<=48),'Platform label wraps')
        if(i===12) await shot('runtime-'+width,'#results')
        if(i===14) await shot('memory-'+width,'#results')
        if(i===15) await shot('memory-thp-off-'+width,'#results')
        if(i===18) await shot('wsl-'+width,'#results')
        if(i===23) await shot('apple-silicon-'+width,'#results')
      }
      await choose(0)
    }
    if (width===320 || width===601) await shot('small-'+width)
    if (width===375) for(const d of await page.locator('summary:visible').all()){
      await d.click()
      assert.ok(await d.evaluate(el=>el.parentElement.open))
      await d.click()
    }
  }
  await page.setViewportSize({width:1440,height:900})
  await page.emulateMedia({reducedMotion:'no-preference'})
  await page.addInitScript(()=>{
    Object.defineProperty(navigator,'gpu',{value:undefined})
    const getContext=HTMLCanvasElement.prototype.getContext
    HTMLCanvasElement.prototype.getContext=function(type,...args){
      return type==='2d' ? getContext.call(this,type,...args) : null
    }
  })
  await page.reload()
  await page.evaluate(()=>scrollTo({top:0,behavior:'instant'}))
  await intro()
  await page.keyboard.press('Escape')
  assert.equal(await state(),'poster')
  assert.ok(await imagesReady())
  await checkPixels('still-wide')
  const bank=page.locator('.exhaust .bank.left')
  const transform=()=>bank.evaluate(el=>getComputedStyle(el).transform)
  const start=await transform()
  await page.waitForTimeout(350)
  assert.notEqual(await transform(),start,'Fallback clouds are stationary')
  await page.emulateMedia({reducedMotion:'reduce'})
  assert.ok(await bank.isHidden())
  await page.emulateMedia({reducedMotion:'no-preference'})
  await page.setViewportSize({width:375,height:812})
  await page.reload()
  await intro()
  await page.waitForFunction(()=>document.querySelector('video').currentTime>1.14)
  await page.screenshot({path:output+'ignite-phone.png'})
  await page.mouse.wheel(0,640)
  await page.waitForFunction(()=>!document.documentElement.classList.contains('launching'))
  assert.ok(await take.evaluate(v=>v.paused))
  console.log('Layout and interaction exceptions',errors)
  assert.deepEqual(errors,[])
}finally{
  await browser.close()
}

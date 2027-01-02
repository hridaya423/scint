import assert from 'node:assert/strict'
import {pathToFileURL} from 'node:url'
import {open} from './gpu.mjs'

const browser=await open()
try {
  const page=await browser.newPage({viewport:{width:1280,height:720}})
  const url=pathToFileURL(process.argv[2] || 'qa/output/liftoff.html').href
  await page.goto(url+'#headline')
  const jump = page.locator('nav .primary')
  await jump.click()
  await page.waitForFunction(()=>scrollY>150)
  await page.mouse.wheel(0,-120)
  await page.waitForTimeout(1000)
  assert.equal(await page.evaluate(()=>location.hash),'#headline','Wheel input should cancel the jump')
  await page.evaluate(()=>scrollTo({top:0,behavior:'instant'}))
  await jump.click()
  await page.waitForFunction(()=>location.hash==='#get-started')
  assert.equal(await page.evaluate(()=>document.activeElement.id),'get-started')
  await page.goBack()
  await page.waitForFunction(()=>location.hash==='#headline')
  await page.goto(url+'#get-started')
  await page.evaluate(()=>document.fonts.ready)
  const panels=page.locator('.instructions details')
  const first=panels.first()
  const other=panels.last()
  const heights=async(el,times)=>el.evaluate(async(d,times)=>{
    const samples=[]
    const measure=()=>samples.push(d.getBoundingClientRect().height)
    measure()
    for(const delay of times){
      d.querySelector('summary').click()
      measure()
      const start=performance.now()
      do{
        await new Promise(requestAnimationFrame)
        measure()
      }while(performance.now()-start<delay)
    }
    return samples
  },times)
  await page.locator('#get-started').evaluate(el=>el.scrollIntoView({behavior:'instant'}))
  await page.waitForTimeout(90)
  const heading=()=>page.locator('#start-title').evaluate(el=>el.getBoundingClientRect().top)
  const baseline=await heading()
  const opening=await heights(first,[350])
  assert.ok(Math.abs(await heading()-baseline)<=1,'Opening the install panel shifted the heading')
  assert.ok((await page.locator('#start-title').boundingBox()).y>=8,'Opening the install panel clipped the heading')
  const closed=opening[0],opened=opening.at(-1)
  assert.ok(opened>closed+100)
  const moves=s=>s.filter(x=>x>closed+1 && x<opened-1)
  assert.equal(opening[1],closed)
  assert.ok(moves(opening).length>=2,'Opening jumped to full height')
  const closing=await heights(first,[350])
  assert.ok(moves(closing).length>=2,'Closing jumped to zero height')
  assert.equal(closing.at(-1),closed)
  assert.ok(Math.abs(await heading()-baseline)<=1,'Heading moved on close')
  assert.equal((await heights(first,[70,45,350])).at(-1),opened)
  await other.locator('summary').focus()
  await page.keyboard.press('Enter')
  await page.waitForTimeout(350)
  assert.equal(await first.evaluate(el=>el.open),false)
  assert.equal(await other.evaluate(el=>el.open),true)
  assert.ok(Math.abs(await heading()-baseline)<=1,'Switching panels shifted the heading')
  assert.equal(await first.evaluate(el=>el.getBoundingClientRect().height),closed)
  await page.keyboard.press('Space')
  await page.waitForTimeout(350)
  assert.equal(await other.evaluate(el=>el.open),false)
  await page.emulateMedia({reducedMotion:'reduce'})
  assert.deepEqual(await heights(first,[0]),[closed,opened,opened])
  await first.locator('summary').click()
  assert.equal(await page.locator('nav .sponsor').getAttribute('href'),'https://github.com/sponsors/hridaya423')
  assert.equal(await page.locator('nav .star').getAttribute('href'),'https://github.com/hridaya423/scint')
  assert.equal(await page.locator('footer .star').getAttribute('href'),'https://github.com/hridaya423/scint')
  assert.equal(await page.locator('footer .sponsor').getAttribute('href'),'https://github.com/sponsors/hridaya423')
  assert.equal(await page.locator('.instructions .copy').count(),6)
  const mac=page.locator('#mac-install')
  await mac.locator('summary').click()
  assert.ok(await mac.evaluate(el=>el.open))
  assert.equal(await mac.locator('pre').first().textContent(),'curl -fsSL https://github.com/hridaya423/scint/releases/download/v0.1.0/install-macos.sh | sh')
  await mac.locator('summary').click()
  assert.equal(await page.locator('nav [href="#faq"]').count(),0)
  assert.equal(await page.locator('footer [href="#faq"]').count(),1)
  assert.equal(await page.evaluate(()=>getComputedStyle(document.documentElement).overscrollBehaviorY),'none')
  for (const [width,height] of [[320,568],[390,844],[1280,720]]) {
    await page.evaluate(()=>scrollTo({top:0,behavior:'instant'}))
    await page.setViewportSize({width,height})
    await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))))
    await page.locator('#get-started').evaluate(el=>el.scrollIntoView({behavior:'instant'}))
    const y=await heading()
    const top=(await first.boundingBox()).y
    for(let i=0;i<2;i++){
      await first.locator('summary').click()
      await page.waitForTimeout(60)
      assert.ok(Math.abs(await heading()-y)<=1,'Heading moved at '+width)
      assert.ok(Math.abs((await first.boundingBox()).y-top)<=1,'Install control moved at '+width)
    }
  }
  for(const width of [320,1280]){
    await page.setViewportSize({width,height:880})
    await mac.locator('summary').click()
    await mac.evaluate(el=>el.scrollIntoView({block:'center',behavior:'instant'}))
    assert.ok(await mac.evaluate(el=>el.open && el.scrollWidth<=el.clientWidth+1))
    await page.waitForFunction(()=>{
      const moon=document.querySelector('.moon')
      const canvas=moon.querySelector('.landscape')
      return moon.classList.contains('landed') &&
        Math.abs(canvas.width/canvas.height-moon.clientWidth/moon.clientHeight)<.01
    })
    await page.screenshot({path:`qa/output/install-mac-${width}.png`})
    await mac.locator('summary').click()
  }
  await page.goto(url+'#apple-silicon')
  assert.equal(await page.locator('#apple-silicon').getAttribute('aria-pressed'),'true')
  assert.equal(await page.locator('#result-button .selection').textContent(),'Clean release')
  for(const width of [320,360,390,480,600,601,720,800,1024,1440]){
    await page.setViewportSize({width,height:810})
    const valid=await page.locator('header').first().evaluate(header=>{
      const mark=header.querySelector('.signature').getBoundingClientRect()
      const links=[...header.querySelectorAll('nav a')].filter(el=>el.clientWidth)
      const mobile=innerWidth<=600
      return header.getBoundingClientRect().right<=innerWidth+1 &&
        !!header.querySelector('.menu').clientWidth===mobile &&
        (mobile ? ['Get started'] : ['Benchmarks','Sponsor','Star','Get started']).every(name=>links.some(a=>a.textContent.trim().startsWith(name))) &&
        links.every(a=>getComputedStyle(a).fontFamily.startsWith('Pixel') && a.getBoundingClientRect().left>=mark.right && a.getBoundingClientRect().right<=innerWidth)
    })
    assert.ok(valid,'Header layout or type at '+width)
    assert.ok(await first.evaluate(d=>d.scrollWidth<=d.clientWidth+1))
    await page.evaluate(()=>scrollTo(0,document.documentElement.scrollHeight))
    const gap=await page.locator('footer').evaluate(el=>innerHeight-el.getBoundingClientRect().bottom)
    assert.ok(Math.abs(gap)<=1,'Footer gap at '+width)
  }
} finally {
  await browser.close()
}

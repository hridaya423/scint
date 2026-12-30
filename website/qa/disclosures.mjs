import assert from 'node:assert/strict'
import {pathToFileURL} from 'node:url'
import {open} from './gpu.mjs'

const browser=await open()
try {
  const page=await browser.newPage({viewport:{width:1280,height:720}})
  const url=pathToFileURL(process.argv[2] || 'qa/output/liftoff.html').href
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
  await page.evaluate(()=>window.scrollTo({top:document.documentElement.scrollHeight,behavior:'instant'}))
  await page.waitForTimeout(90)
  const end=()=>page.locator('footer').evaluate(el=>el.getBoundingClientRect().bottom)
  const baseline=await end()
  const opening=await heights(first,[350])
  assert.ok(Math.abs(await end()-baseline)<=1,'Opening the install panel pushed the footer down')
  assert.ok((await page.locator('#start-title').boundingBox()).y>=8,'Opening the install panel clipped the heading')
  const closed=opening[0],opened=opening.at(-1)
  assert.ok(opened>closed+100)
  const moves=s=>s.filter(x=>x>closed+1 && x<opened-1)
  assert.equal(opening[1],closed)
  assert.ok(moves(opening).length>=2,'Opening jumped to full height')
  const closing=await heights(first,[350])
  assert.ok(moves(closing).length>=2,'Closing jumped to zero height')
  assert.equal(closing.at(-1),closed)
  assert.ok(Math.abs(await end()-baseline)<=1,'Footer moved on close')
  assert.equal((await heights(first,[70,45,350])).at(-1),opened)
  await other.locator('summary').focus()
  await page.keyboard.press('Enter')
  await page.waitForTimeout(350)
  assert.equal(await first.evaluate(el=>el.open),false)
  assert.equal(await other.evaluate(el=>el.open),true)
  assert.ok(Math.abs(await end()-baseline)<=1,'Switching panels moved the footer')
  assert.equal(await first.evaluate(el=>el.getBoundingClientRect().height),closed)
  await page.keyboard.press('Space')
  await page.waitForTimeout(350)
  assert.equal(await other.evaluate(el=>el.open),false)
  await page.emulateMedia({reducedMotion:'reduce'})
  assert.deepEqual(await heights(first,[0]),[closed,opened,opened])
  assert.equal(await page.locator('nav .sponsor').getAttribute('href'),'https://github.com/sponsors/hridaya423')
  assert.equal(await page.locator('nav .star').getAttribute('href'),'https://github.com/hridaya423/scint')
  assert.match(await page.locator('nav .star-count').innerText(),/^\d/)
  assert.equal(await page.locator('nav [href="#faq"]').count(),0)
  assert.equal(await page.locator('footer [href="#faq"]').count(),1)
  assert.equal(await page.evaluate(()=>getComputedStyle(document.documentElement).overscrollBehaviorY),'none')
  await page.setViewportSize({width:320,height:568})
  await page.evaluate(()=>scrollTo(0,document.documentElement.scrollHeight))
  const bottom=await end()
  assert.ok((await first.boundingBox()).y>=8,'Install summary hidden above the screen')
  await first.locator('summary').click()
  await page.waitForTimeout(60)
  assert.ok(Math.abs(await end()-bottom)<=1,'Footer moved on a small phone')
  await first.locator('summary').click()
  await page.waitForTimeout(60)
  assert.ok(Math.abs(await end()-bottom)<=1,'Footer moved on reopen')
  assert.ok((await first.boundingBox()).y>=8,'Install summary scrolled off screen')
  for(const width of [320,360,390,480,600,601,720,800,1024,1440]){
    await page.setViewportSize({width,height:810})
    const valid=await page.locator('header').first().evaluate(header=>{
      const mark=header.querySelector('.signature').getBoundingClientRect()
      const links=[...header.querySelectorAll('nav a')].filter(el=>el.clientWidth)
      return ['Sponsor','Star','Get started'].every(name=>links.some(a=>a.textContent.trim().startsWith(name))) &&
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

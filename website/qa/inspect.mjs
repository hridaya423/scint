import { open } from './gpu.mjs'
import { pathToFileURL } from 'node:url'
import { mkdir } from 'node:fs/promises'
import assert from 'node:assert/strict'

const url = pathToFileURL(process.argv[2] || 'qa/output/rocket.html').href
await mkdir('qa/output',{recursive:true})
const browser = await open()
try {
  const page = await browser.newPage({viewport:{width:1100,height:800}})
  const errors = []
  page.on('console',m=>{
    if (m.type()==='error') errors.push(m.text().slice(0,220))
    if (m.type()==='warning') console.log(m.text().slice(0,220))
  })
  page.on('pageerror',e=>errors.push(e.message.slice(0,200)))
  await page.goto(url)
  const shot = async name=>{
    await page.waitForTimeout(560)
    return page.screenshot({path:'qa/output/'+name+'.png'})
  }
  await page.locator('nav').waitFor({timeout:10000})
  const base=await shot('vehicle')
  await page.mouse.move(620,520)
  await page.mouse.down()
  await page.mouse.move(430,430,{steps:8})
  await page.mouse.up()
  const rotated = await shot('orbit')
  assert.ok(!base.equals(rotated))
  await page.mouse.wheel(0,-375)
  assert.ok(!rotated.equals(await shot('zoom')))
  await page.keyboard.press('2')
  await shot('nose')
  for (const name of ['Aft flaps','Engines']) {
    const b = page.getByRole('button',{name})
    await b.click()
    assert.equal(await b.getAttribute('aria-pressed'),'true')
    await shot(name.toLowerCase())
  }
  await page.setViewportSize({width:375,height:812})
  await shot('engines-phone')
  await page.keyboard.press('1')
  await shot('vehicle-phone')
  assert.deepEqual(errors,[])
  console.log('Vehicle, orbit, zoom, camera presets and mobile passed')
} finally {
  await browser.close()
}

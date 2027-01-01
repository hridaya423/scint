import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {chromium} from 'playwright-core'

const read = name => readFileSync('dist/' + name)
const origin = 'https://tryscint.dev'
const browser = await chromium.launch({channel:'chrome'})
try {
  const context = await browser.newContext({reducedMotion:'reduce'})
  const events = []
  await context.route('**/*', async route => {
    const request = route.request()
    const {origin: host, pathname} = new URL(request.url())
    if (host === 'https://us.i.posthog.com') {
      assert.equal(request.url(),'https://us.i.posthog.com/e/')
      const {api_key,batch} = request.postDataJSON()
      assert.equal(batch.length,1)
      assert.equal(batch[0].properties.token,api_key)
      assert.equal(batch[0].properties.$raw_user_agent,request.headers()['user-agent'])
      events.push({headers:request.headers(), data:batch[0]})
      return route.fulfill({headers:{'Access-Control-Allow-Origin':'*'},body:'{}'})
    }
    if (request.resourceType()==='document') return route.fulfill({
      contentType:'text/html',body:read((pathname.slice(1)||'index') + '.html')
    })
    if (pathname === '/analytics.js') return route.fulfill({contentType:'text/javascript',body:read('analytics.js')})
    return route.abort()
  })
  const visit = async (url, prefs={}) => {
    const page = await context.newPage()
    await page.addInitScript(prefs=>{
      for (const [key,value] of Object.entries({webdriver:false,...prefs}))
        Object.defineProperty(navigator,key,{get:()=>value})
    },prefs)
    await page.goto(url,{referer:'https://private.example/path?secret=123'})
    return page
  }
  const page = await visit(origin+'/?secret=123#faq')
  const click = selector => page.locator(selector).first().click()
  await click('#faq summary')
  await click('[data-task="1"]')
  await click('.instructions summary')
  await click('.instructions .copy')
  await page.locator('a.star').first().evaluate(a => a.addEventListener('click',e=>e.preventDefault()))
  await click('a.star')
  await click('a.primary')
  await page.waitForTimeout(300)
  const names = events.map(e=>e.data.event)
  console.log(names)
  for (const name of ['$pageview','Benchmark selected','FAQ opened','Get started clicked','Install instructions opened','Install copy clicked','GitHub clicked'])
    assert.equal(names.filter(n=>n===name).length,1,name)
  assert.ok(names.includes('Section viewed'))
  assert.deepEqual(await context.cookies(),[])
  assert.deepEqual(await page.evaluate(()=>[localStorage.length,sessionStorage.length]),[0,0])
  for (const {headers,data} of events) {
    assert.equal(headers.cookie,undefined)
    assert.equal(headers.referer,undefined)
    assert.doesNotMatch(JSON.stringify(data),/secret|private.example|#faq|curl |install.sh|@/)
    assert.equal(data.properties.$cookieless_mode,true)
    assert.equal(data.properties.distinct_id,'$posthog_cookieless')
    assert.equal(data.properties.$process_person_profile,false)
    assert.equal(data.properties.source,'Other')
  }
  await page.close()
  const count=events.length
  for (const prefs of [{globalPrivacyControl:true},{doNotTrack:'1'},{webdriver:true}])
    await (await visit(origin+'/how-it-works',prefs)).close()
  await (await visit('https://preview.tryscint.pages.dev/how-it-works')).close()
  assert.equal(events.length,count)
  for (const path of ['how-it-works','faster-rust-builds','scint-vs-forge','cargo-build-memory']) {
    const guide=await visit(origin+'/'+path)
    await guide.waitForTimeout(100)
    assert.equal(events.at(-1).data.properties.$pathname,'/'+path)
    await guide.close()
  }
  assert.equal(events.length,count+4)
} finally {
  await browser.close()
}

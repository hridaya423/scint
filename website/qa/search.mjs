import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {readFileSync} from 'node:fs'

const read = path => readFileSync('dist/'+path,'utf8')
const origin = 'https://tryscint.dev'
const urls = [...read('sitemap.xml').matchAll(/<loc>([^<]+)<\/loc>/g)].map(match=>match[1])
assert.deepEqual(urls,['/','/how-it-works','/faster-rust-builds','/scint-vs-forge'].map(path=>origin+path))
assert.ok(read('robots.txt').includes('Sitemap: '+origin+'/sitemap.xml'))
assert.ok(read('rocket.html').includes('noindex'))
assert.ok(read('404.html').includes('Page not found'))
const guide = read('llms-full.txt')
const installer = createHash('sha256').update(readFileSync('../scripts/install-preview.sh')).digest('hex')
assert.ok(guide.includes(installer+'  install.sh'))
assert.ok(guide.includes('sha256sum -c - && sh install.sh'))
assert.ok(guide.includes('cargo +scint-0.1.0 check\n    cargo +scint-0.1.0 test --locked\n    cargo +scint-0.1.0 build --release --locked'))
const titles = new Set()
for(const url of urls) {
  const path = new URL(url).pathname.slice(1)
  const html = read((path||'index')+'.html')
  const head = html.slice(0,html.indexOf('</head>'))
  assert.equal(head.match(/rel="canonical"/g).length,1)
  assert.ok(head.includes('rel="canonical" href="'+url+'"'))
  assert.ok(head.includes('property="og:url" content="'+url+'"'))
  assert.ok(!head.includes('noindex'))
  assert.equal(html.match(/<h1\b/g).length,1)
  assert.ok(!html.includes('{{clean'))
  titles.add(head.match(/<title>([^<]+)<\/title>/)[1])
  const graph = JSON.parse(head.match(/<script type="application\/ld\+json">([^]*?)<\/script>/)[1])['@graph']
  if (path) {
    assert.equal(graph[0]['@type'],'TechArticle')
    assert.equal(graph[0].url,url)
    assert.ok(read('llms.txt').includes('('+url+')'))
    assert.ok(read('index.html').includes(path))
  } else {
    const tool = graph.find(node=>node['@type']==='SoftwareApplication')
    assert.equal(tool.softwareVersion,'0.1.0')
    assert.ok(tool.sameAs.includes('https://github.com/hridaya423/scint'))
    assert.ok(head.includes('Scint Rust toolchain'))
    assert.ok(guide.includes('Apache 2.0') && guide.includes('hridaya423/scint'))
    for (const q of graph.find(node=>node['@type']==='FAQPage').mainEntity)
      assert.ok(html.includes('<summary>'+q.name+'</summary>') && q.acceptedAnswer.text)
  }
}
assert.equal(titles.size,urls.length)
assert.ok(read('scint-vs-forge.html').includes('2.455 seconds'))
assert.ok(read('scint-vs-forge.html').includes('<td>65.20</td>'))

const home = read('index.html')
assert.ok(home.includes('data-mobile-src="launch/intro.mp4"'))
assert.ok(home.includes('data-desktop-src="launch/liftoff.mp4"'))
for(const file of ['vehicle/rocket.webp','art/planet.webp','art/vapor-wide.webp']) {
  assert.ok(home.includes(file))
  assert.ok(read(file).startsWith('RIFF'))
}

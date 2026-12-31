import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {readFileSync} from 'node:fs'

const read = path => readFileSync('dist/'+path,'utf8')
const origin = 'https://tryscint.dev'
const urls = [...read('sitemap.xml').matchAll(/<loc>([^<]+)<\/loc>/g)].map(match=>match[1])
assert.deepEqual(urls,['/','/how-it-works','/faster-rust-builds','/cargo-build-memory','/scint-vs-forge'].map(path=>origin+path))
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
  assert.doesNotMatch(html,/\{\{\w+\}\}/)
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

assert.equal(guide.match(/curl -fsSL/g)?.length,1)
assert.doesNotMatch(guide,/install\.sh\s*\|\s*sh|\{\{\w+\}\}/)
const data = name => readFileSync('../benchmarks/v0.1.0/'+name,'utf8').trim().split('\n')
function middle(values) {
  assert.equal(values.length,6)
  values.sort((a,b)=>a-b)
  return (values[2]+values[3])/2
}
const runs = data('commands.csv').map(line=>line.split(',')).filter(row=>row[1]==='ripgrep')
const seconds = ['stock','scint'].map(tool=>middle(Array.from({length:6},(_,turn)=>
  ['before-check','check-after-build'].reduce((sum,task)=>{
    const pair = runs.filter(row=>row[2]===task && row[3]===tool && +row[4]===turn)
    assert.equal(pair.length,1)
    return sum+Number(pair[0][6])
  },0)))/1e9)
for (const copy of [read('how-it-works.html'),guide]) {
  assert.ok(copy.includes(seconds.map(s=>s.toFixed(2)).join(' seconds to ')+' seconds'))
  assert.ok(copy.includes((seconds[0]/seconds[1]).toFixed(2)+'×'))
}
const memory = read('cargo-build-memory.html')
const dataset = JSON.parse(memory.match(/application\/ld\+json">([^]*?)<\/script>/)[1])['@graph'].find(item=>item['@type']==='Dataset')
assert.ok(dataset.distribution.contentUrl.endsWith('/v0.1.0/benchmarks/v0.1.0/memory.jsonl'))
assert.ok(memory.includes('href="'+dataset.distribution.contentUrl+'"'))
const traces = data('memory.jsonl').map(JSON.parse).filter(row=>row.group_kib!=null)
assert.equal(traces.length,162)
for (const project of new Set(traces.map(row=>row.project))) {
  const cells = ['stock','scint','no-thp'].map(tool=>{
    const samples = traces.filter(row=>row.project===project && row.tool===tool)
    return '<td>'+(middle(samples.map(row=>row.group_kib))/1024).toFixed(1)+'</td>'
  })
  assert.ok(memory.includes('>'+project+'</th>'+cells.join('')))
}

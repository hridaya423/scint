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
    assert.ok(tool.operatingSystem.includes('macOS on Apple Silicon'))
    assert.ok(tool.downloadUrl.some(u=>u.endsWith('/scint-0.1.0-aarch64-apple-darwin.tar.gz')))
    assert.ok(tool.sameAs.includes('https://github.com/hridaya423/scint'))
    assert.ok(head.includes('Scint Rust toolchain'))
    assert.ok(guide.includes('Apache 2.0') && guide.includes('hridaya423/scint'))
    for (const q of graph.find(node=>node['@type']==='FAQPage').mainEntity)
      assert.ok(html.includes('<summary>'+q.name+'</summary>') && q.acceptedAnswer.text)
  }
}
assert.equal(titles.size,urls.length)
const folder = '../benchmarks/2026-12-31/'
const forge = JSON.parse(readFileSync(folder+'forge.json','utf8'))
const source = JSON.parse(readFileSync(folder+'linux.json','utf8'))
const script = readFileSync('../scripts/install-preview.sh','utf8')
assert.ok(script.includes(`digest='${source.archive_sha256}'`))
assert.ok(script.includes('build='+source.compiler.slice(0,8)))
const comparison = read('scint-vs-forge.html')
for (const tool of ['stock','scint','forge']) {
  assert.ok(comparison.includes((middle(forge.builds.clean[tool])/1000).toFixed(3)))
  for (const job of Object.values(forge.runs))
    assert.ok(comparison.includes('<td>'+middle(job[tool],36).toFixed(2)+'</td>'))
}
assert.equal(source.revision,'93dfcfe616d129b0f137fa79da1f52ed69f875a8')
for (const file of ['index.html','how-it-works.html','faster-rust-builds.html','cargo-build-memory.html','scint-vs-forge.html','llms.txt','llms-full.txt']) {
  const page = read(file)
  assert.ok(page.includes(source.revision.slice(0,7)),file)
  assert.doesNotMatch(page,/benchmarks\/v0\.1\.0\/(?:commands|memory|forge)\.|3\.03×|2\.455 seconds/)
}

const home = read('index.html')
assert.ok(home.includes('/commit/'+source.revision))
assert.ok(home.includes('/tree/main/benchmarks/2026-12-31'))
assert.ok(home.includes('commit hash starts with <code>'+source.compiler.slice(0,8)+'</code> on Linux'))
const mac = JSON.parse(readFileSync('../benchmarks/apple-silicon/build.json','utf8'))
const macScript = readFileSync('../scripts/install-macos.sh')
assert.ok(macScript.includes(`digest='${mac.archive_sha256}'`))
assert.ok(macScript.includes('build='+mac.compiler.slice(0,8)))
assert.ok(macScript.includes(`manifest='${mac.manifest_sha256}'`))
assert.ok(home.includes('uses compiler '+mac.compiler.slice(0,8)))
assert.ok(home.includes('/commit/'+mac.revision))
assert.ok(home.includes('/tree/main/benchmarks/apple-silicon'))
assert.ok(home.includes('install-macos.sh | sh'))
const macTest = 'scint-'+mac.compiler.slice(0,8)+' cargo +scint-0.1.0 test'
assert.ok(home.includes(macTest))
assert.ok(guide.includes('CARGO_TARGET_DIR=target/'+macTest))
assert.ok(home.includes('/blob/main/benchmarks/apple-silicon/preview.md'))
assert.equal(createHash('sha256').update(macScript).digest('hex'),mac.installer_sha256)
assert.ok(guide.includes(createHash('sha256').update(macScript).digest('hex')+'  install-macos.sh'))
assert.ok(guide.includes('shasum -a 256 -c - && sh install-macos.sh'))
assert.ok(read('llms.txt').includes('/#apple-silicon'))
assert.ok(home.includes('uses compiler '+source.compiler.slice(0,8)))
assert.ok(guide.includes('commit-hash starting with '+source.compiler.slice(0,8)))
assert.ok(home.includes('Rerun the installer to update'))
assert.ok(home.includes('data-mobile-src="launch/intro.mp4"'))
assert.ok(home.includes('data-desktop-src="launch/liftoff.mp4"'))
for(const file of ['vehicle/rocket.webp','art/planet.webp','art/vapor-wide.webp']) {
  assert.ok(home.includes(file))
  assert.ok(read(file).startsWith('RIFF'))
}

assert.equal(guide.match(/curl -fsSL/g)?.length,2)
assert.doesNotMatch(guide,/install\.sh\s*\|\s*sh|\{\{\w+\}\}/)
const data = name => readFileSync(folder+name,'utf8').trim().split('\n')
function middle(values,count=6) {
  assert.equal(values.length,count)
  values.sort((a,b)=>a-b)
  return (values[count/2-1]+values[count/2])/2
}
const runs = data('commands.csv').map(line=>line.split(',')).filter(row=>row[0]==='ripgrep')
const seconds = ['stock','scint'].map(tool=>middle(Array.from({length:6},(_,turn)=>
  ['before-check','check-after-build'].reduce((sum,task)=>{
    const pair = runs.filter(row=>row[1]===task && row[2]===tool && +row[3]===turn)
    assert.equal(pair.length,1)
    return sum+Number(pair[0][5])
  },0)))/1e9)
for (const copy of [read('how-it-works.html'),guide]) {
  assert.ok(copy.includes(seconds.map(s=>s.toFixed(2)).join(' seconds to ')+' seconds'))
  assert.ok(copy.includes((seconds[0]/seconds[1]).toFixed(2)+'×'))
}
const memory = read('cargo-build-memory.html')
const dataset = JSON.parse(memory.match(/application\/ld\+json">([^]*?)<\/script>/)[1])['@graph'].find(item=>item['@type']==='Dataset')
assert.ok(dataset.distribution.contentUrl.endsWith('/main/benchmarks/2026-12-31/memory.jsonl'))
assert.ok(memory.includes('href="'+dataset.distribution.contentUrl+'"'))
const traces = data('memory.jsonl').map(JSON.parse).filter(row=>row.group_kib!=null)
assert.equal(traces.length,288)
assert.ok(dataset.description.includes(String(traces.length)))
for (const project of new Set(traces.map(row=>row.project))) {
  const cells = ['stock','scint','no-thp'].map(tool=>{
    const samples = traces.filter(row=>row.project===project && row.tool===tool)
    return '<td>'+(middle(samples.map(row=>row.group_kib),8)/1024).toFixed(1)+'</td>'
  })
  assert.ok(memory.includes('>'+project+'</th>'+cells.join('')))
}

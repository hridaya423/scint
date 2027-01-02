import {createHash} from 'node:crypto'
import {readFileSync, writeFileSync, copyFileSync} from 'node:fs'
import {linux, forge, programs, measured, raw, report, revision, mac, macReport} from './benchmarks/data.mjs'

const modified = '2026-12-31'
const origin = 'https://tryscint.dev'
const repo = 'https://github.com/hridaya423/scint'
const release = repo + '/releases/download/v0.1.0'
const title = 'Scint Rust toolchain · Faster builds with Cargo'
const summary = 'Scint is a free Rust toolchain for Apple Silicon, Linux and WSL 2. Compare build times, checks, tests and program speed with stock Rust 1.100.0.'
const publisher = {'@type':'Organization', name:'Scint', url:origin+'/', sameAs:[repo]}
const read = file => readFileSync(file,'utf8')
const write = (file, contents) => writeFileSync('dist/'+file,contents)
const text = html => html.replace(/<[^>]+>/g,'').replaceAll('&nbsp;',' ').replace(/\s+/g,' ').trim()

function document(html, path, name, description, entities) {
  const url = origin + path
  const schema = JSON.stringify({'@context':'https://schema.org','@graph':entities}).replaceAll('<','\\u003c')
  const tags = `<title>${name}</title>
<link rel="canonical" href="${url}">
<meta name="description" content="${description}">
<meta property="og:type" content="${path==='/'?'website':'article'}">
<meta property="og:site_name" content="Scint">
<meta property="og:url" content="${url}">
<meta property="og:title" content="${name}">
<meta property="og:description" content="${description}">
<meta property="og:image" content="${origin}/social.png">
<meta property="og:image:width" content="1200">
<meta property="og:image:height" content="630">
<meta property="og:image:alt" content="Scint rocket lifting off. Faster Rust builds with Cargo.">
<meta name="twitter:card" content="summary_large_image">
<script defer src="/analytics.js"></script>
<script type="application/ld+json">${schema}</script>`
  return html.replace(/<link rel="canonical"[^>]*>|<meta name="description"[^>]*>/g,'')
    .replace(/<title>[^<]*<\/title>/,()=>tags)
}

function comparison(median) {
  function table(group, labels, count) {
    const rows = Object.entries(labels).map(([key,label])=>{
      const cells = ['stock','forge','scint'].map(tool=>'<td>'+median(forge[group][key][tool],count).toFixed(2)+'</td>')
      return '<tr><th scope="row">'+label+'</th>'+cells.join('')+'</tr>'
    })
    return `<table><caption>Median of ${count} runs per tool, in milliseconds</caption>
      <thead><tr><th scope="col">Task</th><th scope="col">Rust</th><th scope="col">Forge</th><th scope="col">Scint</th></tr></thead>
      <tbody>${rows.join('')}</tbody></table>`
  }
  const saving = task => (100*(1 - median(task.scint)/median(task.forge))).toFixed(1)+'%'
  const {clean,edit,unchanged} = forge.builds
  return read('src/scint-vs-forge.html')
    .replace('{{cleanSaving}}',saving(clean))
    .replace('{{editSaving}}',saving(edit))
    .replace('{{repeatGap}}',Math.round(Math.abs(median(unchanged.forge)-median(unchanged.scint))))
    .replace('{{revision}}',forge.forge)
    .replace(/{{clean(Scint|Forge|Stock)}}/g,(_,tool)=>(median(forge.builds.clean[tool.toLowerCase()])/1000).toFixed(3))
    .replace('{{buildTable}}',table('builds',{clean:'Clean',unchanged:'No edit',comment:'Comment',edit:'Code edit'},6))
    .replace('{{runTable}}',table('runs',{literal:'Literal',pattern:'Regex',alternation:'Alternation'},36))
}

function memoryGuide(ram) {
  const tuned = new Map(ram['no-thp'].samples.map(r=>[r.label,r.scint]))
  const rows = ram.scint.samples.map(({label,stock,scint})=>
    `<tr><th scope="row">${label}</th><td>${stock.toFixed(1)}</td><td>${scint.toFixed(1)}</td><td>${tuned.get(label).toFixed(1)}</td></tr>`).join('')
  return read('src/cargo-build-memory.html')
    .replace('{{ramRows}}',rows)
    .replace('{{higher}}',ram.scint.samples.filter(r=>r.scint>r.stock).length)
    .replace('{{defaultDelta}}',ram.scint.delta)
    .replace('{{tunedDelta}}',ram['no-thp'].delta)
    .replace('{{cost}}',ram.cost)
}

export function publishSearch(median,ram,coldRatio,pages) {
  const story = read((pages?'dist/':'qa/output/')+'how-it-works.html')
  const edit = linux.commands['edit-dev'].ripgrep
  const just = linux.commands.release.just
  const faster = read('src/faster-rust-builds.html')
    .replace('{{editStock}}',Math.round(median(edit.stock)))
    .replace('{{editScint}}',Math.round(median(edit.scint)))
    .replace('{{coldRatio}}',coldRatio)
    .replace('{{justStock}}',(median(just.stock)/1000).toFixed(2))
    .replace('{{justScint}}',(median(just.scint)/1000).toFixed(2))
    .replace('{{listCost}}',programs.workloads.list.vsStock[0].toFixed(1)+'%')
  const guides = [
    ['/how-it-works','Why cargo check repeats work after cargo build','See what Rust saves when it builds a crate and when Scint can reuse it. Compare the first check after a build with a check after editing ripgrep.',story.match(/<article>[^]*?<\/article>/)[0]],
    ['/faster-rust-builds','How to speed up Rust builds with Cargo timings','Learn to measure a clean Cargo build, diagnose slow dependencies and linking, and compare toolchains without deleting your target directory.',faster],
    ['/cargo-build-memory','How to measure peak RAM for a Cargo build on Linux','Compare process group memory for nine Rust projects, read cgroup limits in CI and see how disabling huge pages affects time and peak RAM.',memoryGuide(ram)],
    ['/scint-vs-forge','Scint vs Forge on ripgrep','Compare Scint, Forge and stock Rust on clean builds, edits and search speed. Includes the hardware, build flags and raw timings.',comparison(median)]
  ].map(([path,name,description,article])=>[path,name,description,article
    .replaceAll('{{measured}}',measured).replaceAll('{{raw}}',raw).replaceAll('{{report}}',report)])
  if (!pages) {
    for (const [path,name,,article] of guides) {
      const html=story.replace(/<article>[^]*?<\/article>/,()=>article)
        .replace(/<title>.*?<\/title>/,'<title>'+name+' · Scint</title>')
        .replace(/<link rel="canonical"[^>]*>|<meta name="description"[^>]*>/g,'')
        .replaceAll('href="/#','href="liftoff.html#')
        .replace(/href="\/([a-z-]+)"/g,'href="$1.html"')
      writeFileSync('qa/output'+path+'.html',html)
    }
    return
  }
  copyFileSync('src/analytics.js','dist/analytics.js')
  copyFileSync('art/social.png','dist/social.png')
  const home = read('dist/index.html')
  const faq = home.slice(home.indexOf('id="faq"'),home.indexOf('id="get-started"'))
  const questions = [...faq.matchAll(/<summary>(.*?)<\/summary>\s*<div class="answer">([\s\S]*?)<\/div>/g)]
    .map(([,name,answer])=>({'@type':'Question',name,acceptedAnswer:{'@type':'Answer',text:text(answer)}}))
  if (questions.length<6) throw Error('Missing FAQ answers')
  const software = {
    '@type':'SoftwareApplication', name:'Scint', alternateName:'Scint Rust toolchain',
    url:origin+'/', sameAs:[repo], description:summary,
    applicationCategory:'DeveloperApplication', operatingSystem:['x86-64 Linux with glibc, including WSL 2','macOS on Apple Silicon'],
    softwareVersion:'0.1.0', releaseNotes:repo+'/releases/tag/v0.1.0',
    downloadUrl:[release+'/scint-0.1.0-x86_64-unknown-linux-gnu.tar.gz',release+'/scint-0.1.0-aarch64-apple-darwin.tar.gz'],
    license:repo+'/blob/v0.1.0/LICENSE', isAccessibleForFree:true,
    offers:{'@type':'Offer',price:'0',priceCurrency:'USD'}, publisher
  }
  write('index.html',document(home,'/',title,summary,[
    {'@type':'WebSite',url:origin+'/',name:'Scint',publisher},software,{'@type':'FAQPage',mainEntity:questions}
  ]).replace('</head>','<meta name="msvalidate.01" content="1BB6C0BE0A214E32897EE20D26ACF38D">\n</head>'))

  const urls = ['/']
  let index = `# Scint

> ${summary} Version 0.1.0 is a preview. Keep stock Rust for production.

## Start here

- [Install Scint](${origin}/#get-started): Requirements, checksum and rustup commands.
- [Source](${repo}): Apache-2.0, build instructions and upstream licenses.
- [Release](${repo}/releases/tag/v0.1.0): Installers, archives and checksums for Linux and Mac.

## Guides

`
  const installerHash = createHash('sha256').update(readFileSync('../scripts/install-preview.sh')).digest('hex')
  const benchmark = `The Scint v0.1.0 Linux download matches the build we measured at ${revision}. Across nine Linux projects, clean release builds ran ${coldRatio}× as fast as stock Rust 1.100.0.`
  const macInstallerHash = createHash('sha256').update(readFileSync('../scripts/install-macos.sh')).digest('hex')
  const full = ['# Scint Rust toolchain',benchmark,'Website: '+origin+'/\nSource: '+repo+'\nLicense and credits: '+repo+'/blob/main/NOTICE',
    ...questions.map(q=>'## '+q.name+'\n\n'+q.acceptedAnswer.text),
    '## Installation on Linux or WSL 2\n\n'+text(home.match(/<details name="platform">[^]*?<\/details>/)[0].split('<pre')[0])+'\n\nStart in an empty directory. The first command checks the installer before running it. If the checksum fails, stop and compare the file with '+repo+'/blob/main/scripts/install-preview.sh.\n\n    curl -fsSL '+release+'/install.sh -o install.sh && echo "'+installerHash+'  install.sh" | sha256sum -c - && sh install.sh\n    rustc +scint-0.1.0 -vV\n    cargo new --lib scint-demo\n    cd scint-demo\n    cargo +scint-0.1.0 check\n    cargo +scint-0.1.0 test --locked\n    cargo +scint-0.1.0 build --release --locked',
    'To update an earlier v0.1.0 installation, rerun the installer. The compiler should report a commit-hash starting with '+linux.compiler.slice(0,8)+'. If rustup cannot find Scint, run rustup toolchain list and check that scint-0.1.0 appears. Use the same shell and user account you installed it with.',
    'The first check creates Cargo.lock. The sample library has one unit test. Look for “1 passed” and then a successful release build. This example builds a library, so there is no executable to launch.',
    'The installer verifies the archive and its files. To verify the archive yourself, download it and its .sha256 file from '+repo+'/releases/tag/v0.1.0 and run the following command in that directory.',
    '    sha256sum -c scint-0.1.0-x86_64-unknown-linux-gnu.tar.gz.sha256',
    '## Installation on Apple Silicon',
    'Open a native ARM64 terminal on macOS with rustup and the Xcode Command Line Tools. Start in an empty directory. Check the Mac installer against its SHA-256 digest before running it.',
    '    curl -fsSL '+release+'/install-macos.sh -o install-macos.sh && echo "'+macInstallerHash+'  install-macos.sh" | shasum -a 256 -c - && sh install-macos.sh\n    rustc +scint-0.1.0 -vV',
    'The commit hash starts with '+mac.compiler.slice(0,8)+'. Rerun the Mac installer to update. Use a fresh target directory. Some inline assembly still fails to compile. Keep stock Rust for production.',
    '    CARGO_TARGET_DIR=target/scint-'+mac.compiler.slice(0,8)+' cargo +scint-0.1.0 test',
    'Verify the Mac archive manually with its adjacent checksum file.',
    '    shasum -a 256 -c scint-0.1.0-aarch64-apple-darwin.tar.gz.sha256',
    'Mac build times, executable sizes and program runtime on three projects: '+macReport]
  for(const [path,name,description,article] of guides) {
    const url = origin+path
    const page = story.replace(/<article>[^]*?<\/article>/,()=>article.replace('</article>',
      `<p class="topic">Updated <time datetime="${modified}">${new Date(modified).toLocaleDateString('en-GB',{dateStyle:'long',timeZone:'UTC'})}</time></p></article>`))
    const headline = text(article.match(/<h1>(.*?)<\/h1>/)[1])
    const graph = [
      {'@type':'TechArticle',headline,description,url,dateModified:modified,mainEntityOfPage:url,author:publisher,publisher,image:origin+'/social.png'},
      {'@type':'BreadcrumbList',itemListElement:['Scint',headline].map((label,i)=>({'@type':'ListItem',position:i+1,name:label,item:i?url:origin+'/'}))}
    ]
    if (path==='/cargo-build-memory') {
      const file = raw+'/memory.jsonl'
      graph.push({'@type':'Dataset',name:'Cargo build memory on nine Rust projects',url,
        description:`Peak proportional set size for 288 cold release builds and 108 separate build timings on Debian 13. Rust 1.100.0, the 30 December Scint build and the 31 December build at ${revision} with two allocator settings.`,
        creator:publisher,isAccessibleForFree:true,variableMeasured:['Peak process group PSS (KiB)','Build time (ns)'],
        distribution:{'@type':'DataDownload',contentUrl:file,encodingFormat:'JSON Lines'}})
    }
    write(path.slice(1)+'.html',document(page,path,name+' · Scint',description,graph))
    urls.push(path)
    index+='- ['+name+']('+url+'): '+description+'\n'
    full.push('# '+headline+'\n\n'+url,...[...article.matchAll(/<(h2|p|pre|tr|caption)(?: [^>]*)?>([^]*?)<\/\1>/g)]
      .map(([,tag,body])=>tag==='pre'?'    '+body.replaceAll('\n','\n    '):(tag==='h2'?'## ':'')+text(body.replace(/<\/(th|td)>\s*</g,' | <'))))
  }
  write('llms.txt',index+`
## Benchmarks

${benchmark}

- [Results](${origin}/#results): Linux and WSL 2 build times, program runtime, executable size and whole-build memory.
- [Linux and WSL 2 data](${report}): Method, timings, correctness checks and verification script.
- [Apple Silicon](${origin}/#apple-silicon): Build times, tests, executable sizes and program runtime. [Mac data](${macReport}).

## Optional

- [Guides in plain text](${origin}/llms-full.txt): Setup, limits and full benchmark guides.
`)
  write('llms-full.txt',full.join('\n\n').replaceAll('&lt;','<').replaceAll('&gt;','>')+'\n')
  write('sitemap.xml','<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n'+
    urls.map(path=>'  <url><loc>'+origin+path+'</loc><lastmod>'+(['/', '/how-it-works', '/faster-rust-builds'].includes(path) ? mac.date : modified)+'</lastmod></url>').join('\n')+'\n</urlset>\n')
  write('robots.txt','User-agent: *\nAllow: /\n\nSitemap: '+origin+'/sitemap.xml\n')
  write('rocket.html',read('dist/rocket.html').replace('</head>','<meta name="robots" content="noindex,follow"></head>'))
  write('404.html','<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Page not found · Scint</title><style>body{background:#02040a;color:white;font:18px system-ui;margin:12vw}a{color:#91baff}</style><h1>Page not found</h1><a href="/">Back to Scint</a></html>')
  const indexNowKey = '4e2230cc85350fd834fc22e8184b49da'
  write(indexNowKey+'.txt',indexNowKey)
}

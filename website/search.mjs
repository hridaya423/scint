import {readFileSync, writeFileSync, copyFileSync} from 'node:fs'

const updated = '2026-12-30'
const origin = 'https://tryscint.dev'
const repo = 'https://github.com/hridaya423/scint'
const release = repo + '/releases/download/v0.1.0'
const title = 'Scint Rust toolchain · Faster builds with Cargo'
const summary = 'Scint is a free Rust toolchain for x86-64 Linux and WSL 2. Compare clean builds, checks, tests and program speed with stock Rust 1.100.0.'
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
<script type="application/ld+json">${schema}</script>`
  return html.replace(/<link rel="canonical"[^>]*>|<meta name="description"[^>]*>/g,'')
    .replace(/<title>[^<]*<\/title>/,()=>tags)
}

function comparison(forge, median) {
  function table(group, labels, count) {
    const rows = Object.entries(labels).map(([key,label])=>{
      const cells = ['stock','forge','scint'].map(tool=>'<td>'+median(forge[group][key][tool],count).toFixed(2)+'</td>')
      return '<tr><th scope="row">'+label+'</th>'+cells.join('')+'</tr>'
    })
    return `<table><caption>Median of ${count} runs per tool, in milliseconds</caption>
      <thead><tr><th scope="col">Task</th><th scope="col">Rust</th><th scope="col">Forge</th><th scope="col">Scint</th></tr></thead>
      <tbody>${rows.join('')}</tbody></table>`
  }
  return read('src/scint-vs-forge.html')
    .replace('{{revision}}',forge.forge)
    .replace(/{{clean(Scint|Forge|Stock)}}/g,(_,tool)=>(median(forge.builds.clean[tool.toLowerCase()])/1000).toFixed(3))
    .replace('{{buildTable}}',table('builds',{clean:'Clean',unchanged:'No edit',comment:'Comment',edit:'Code edit'},6))
    .replace('{{runTable}}',table('runs',{literal:'Literal',pattern:'Regex',alternation:'Alternation'},36))
}

export function publishSearch(forge, median) {
  copyFileSync('art/social.png','dist/social.png')
  const home = read('dist/index.html')
  const faq = home.slice(home.indexOf('id="faq"'),home.indexOf('id="get-started"'))
  const questions = [...faq.matchAll(/<summary>(.*?)<\/summary>\s*<div class="answer">([\s\S]*?)<\/div>/g)]
    .map(([,name,answer])=>({'@type':'Question',name,acceptedAnswer:{'@type':'Answer',text:text(answer)}}))
  if (questions.length<6) throw Error('Missing FAQ answers')
  const software = {
    '@type':'SoftwareApplication', name:'Scint', alternateName:'Scint Rust toolchain',
    url:origin+'/', sameAs:[repo], description:summary,
    applicationCategory:'DeveloperApplication', operatingSystem:'x86-64 Linux with glibc, including WSL 2',
    softwareVersion:'0.1.0', releaseNotes:repo+'/releases/tag/v0.1.0',
    downloadUrl:release+'/scint-0.1.0-x86_64-unknown-linux-gnu.tar.gz',
    license:repo+'/blob/v0.1.0/LICENSE', isAccessibleForFree:true,
    offers:{'@type':'Offer',price:'0',priceCurrency:'USD'}, publisher
  }
  write('index.html',document(home,'/',title,summary,[
    {'@type':'WebSite',url:origin+'/',name:'Scint',publisher},software,{'@type':'FAQPage',mainEntity:questions}
  ]).replace('</head>','<meta name="msvalidate.01" content="1BB6C0BE0A214E32897EE20D26ACF38D">\n</head>'))

  const story = read('dist/how-it-works.html')
  const guides = [
    ['/how-it-works','Why cargo check repeats work after cargo build','See what Rust saves when it builds a crate and when Scint can reuse it. Compare the first check after a build with a check after editing ripgrep.',story.match(/<article>[^]*?<\/article>/)[0]],
    ['/faster-rust-builds','How to speed up Rust builds with Cargo timings','Learn to measure a clean Cargo build, diagnose slow dependencies and linking, and compare toolchains without deleting your target directory.',read('src/faster-rust-builds.html')],
    ['/scint-vs-forge','Scint vs Forge on ripgrep','Compare Scint, Forge and stock Rust on clean builds, edits and search speed. Includes the hardware, build flags and raw timings.',comparison(forge,median)]
  ]
  const urls = ['/']
  let index = `# Scint

> ${summary} Version 0.1.0 is a preview. Keep stock Rust for production.

## Start here

- [Install Scint](${origin}/#get-started): Requirements, checksum and rustup commands.
- [Source](${repo}): Apache-2.0, build instructions and upstream licenses.
- [Release](${repo}/releases/tag/v0.1.0): Installer, archive and checksum.

## Guides

`
  const full = ['# Scint Rust toolchain v0.1.0','Website: '+origin+'/\nSource: '+repo+'\nLicense and credits: '+repo+'/blob/main/NOTICE',
    ...questions.map(q=>'## '+q.name+'\n\n'+q.acceptedAnswer.text),
    '## Installation\n\n'+text(home.match(/<details name="platform">[^]*?<\/details>/)[0].split('<pre>')[0])+'\n\nStart in an empty directory. The first command checks the installer before running it. If the checksum fails, stop and compare the file with '+repo+'/blob/main/scripts/install-preview.sh.\n\n    curl -fsSL '+release+'/install.sh -o install.sh && echo "ded84f702c66383a9a1f324b9337525c6589961aee20912de5237275ebff3f8a  install.sh" | sha256sum -c - && sh install.sh\n    rustc +scint-0.1.0 -vV\n    cargo new --lib scint-demo\n    cd scint-demo\n    cargo +scint-0.1.0 check\n    cargo +scint-0.1.0 test --locked\n    cargo +scint-0.1.0 build --release --locked',
    'The compiler should report a commit-hash starting with 37763b0b. If rustup cannot find Scint, run rustup toolchain list and check that scint-0.1.0 appears. Use the same shell and user account you installed it with.',
    'The first check creates Cargo.lock. The sample library has one unit test. Look for “1 passed” and then a successful release build. This example builds a library, so there is no executable to launch.',
    'The installer verifies the archive and its files. To verify the archive yourself, download it and its .sha256 file from '+repo+'/releases/tag/v0.1.0 and run the following command in that directory.',
    '    sha256sum -c scint-0.1.0-x86_64-unknown-linux-gnu.tar.gz.sha256']
  for(const [path,name,description,article] of guides) {
    const url = origin+path
    const page = story.replace(/<article>[^]*?<\/article>/,()=>article.replace('</article>',
      `<p class="topic">Updated <time datetime="${updated}">${new Date(updated).toLocaleDateString('en-GB',{dateStyle:'long',timeZone:'UTC'})}</time></p></article>`))
    const headline = text(article.match(/<h1>(.*?)<\/h1>/)[1])
    write(path.slice(1)+'.html',document(page,path,name+' · Scint',description,[
      {'@type':'TechArticle',headline,description,url,dateModified:updated,mainEntityOfPage:url,author:publisher,publisher,image:origin+'/social.png'},
      {'@type':'BreadcrumbList',itemListElement:['Scint',headline].map((label,i)=>({'@type':'ListItem',position:i+1,name:label,item:i?url:origin+'/'}))}
    ]))
    urls.push(path)
    index+='- ['+name+']('+url+'): '+description+'\n'
    full.push('# '+headline+'\n\n'+url,...[...article.matchAll(/<(h2|p|pre|tr|caption)(?: [^>]*)?>([^]*?)<\/\1>/g)]
      .map(([,tag,body])=>tag==='pre'?'    '+body.replaceAll('\n','\n    '):(tag==='h2'?'## ':'')+text(body.replace(/<\/(th|td)>\s*</g,' | <'))))
  }
  write('llms.txt',index+`
## Benchmarks

- [Results](${origin}/#results): Build time, program runtime, executable size and whole-build memory.
- [Raw data](${repo}/tree/v0.1.0/benchmarks/v0.1.0): Method, timings, correctness checks and verification script.

## Optional

- [Guides in plain text](${origin}/llms-full.txt): Setup, limits and full benchmark guides.
`)
  write('llms-full.txt',full.join('\n\n')+'\n')
  write('sitemap.xml','<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n'+
    urls.map(path=>'  <url><loc>'+origin+path+'</loc><lastmod>'+updated+'</lastmod></url>').join('\n')+'\n</urlset>\n')
  write('robots.txt','User-agent: *\nAllow: /\n\nSitemap: '+origin+'/sitemap.xml\n')
  write('rocket.html',read('dist/rocket.html').replace('</head>','<meta name="robots" content="noindex,follow"></head>'))
  write('404.html','<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Page not found · Scint</title><style>body{background:#02040a;color:white;font:18px system-ui;margin:12vw}a{color:#91baff}</style><h1>Page not found</h1><a href="/">Back to Scint</a></html>')
  const indexNowKey = '4e2230cc85350fd834fc22e8184b49da'
  write(indexNowKey+'.txt',indexNowKey)
}

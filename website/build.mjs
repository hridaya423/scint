import { publishSearch } from "./search.mjs"
import { results } from './benchmarks/results.mjs'
import {linux, mac, measured, raw, report} from './benchmarks/data.mjs'
import { build } from 'esbuild'
import { readFileSync as read, writeFileSync, mkdirSync, copyFileSync } from 'node:fs'
import { execFileSync } from 'node:child_process'
import { dirname, resolve } from 'node:path'

const pages=process.argv.includes('--pages')
const text = file => read(file,'utf8')
const stars = []
let seed = 18336
function random() {
  seed = Math.imul(48271,seed) >>> 0
  return seed / 4294967296
}
for (let i = 0; i<395; i++) {
  const x = Math.floor(random()*1600), y = Math.floor(random()*980)
  if (y<240 && x>240 && x<1360) continue
  const r = .45+Math.pow(random(),4)*.98
  stars.push(`<circle cx="${x}" cy="${y}" r="${r.toFixed(2)}" opacity="${(.22+random()*.56).toFixed(2)}"/>`)
}
execFileSync(process.execPath,['art/planet.mjs'])
const {commands,rounds} = linux
if (![linux.revision,linux.compiler,mac.revision,mac.compiler].every(hash=>/^[0-9a-f]{40}$/.test(hash)))
  throw new Error('Missing or invalid compiler or source hash')
const ms = value => value.toLocaleString('en-US',{minimumFractionDigits:1,maximumFractionDigits:1})
function median(samples, count=rounds){
  if(rounds!==6 || samples.length!==count || !samples.every(t=>Number.isFinite(t) && t>0))
    throw Error(`Expected ${count} positive measurements`)
  const sorted=samples.toSorted((a,b)=>a-b)
  return (sorted[count/2-1]+sorted[count/2])/2
}
const duration = t => t >= 1000 ? (t/1000).toFixed(2)+' s' : ms(t)+' ms'
function task(id,project,name,description){
  const samples=commands[id][project]
  const scint=median(samples.scint), stock=median(samples.stock)
  return {id,name,description,scint,stock,n:rounds,t:[ms(scint),ms(stock)],
    rust:duration(stock),duration:duration(scint),r:(stock/scint).toPrecision(3)}
}
const check=task('check-after-build','ripgrep','Check after a build','Run cargo check on ripgrep right after compiling it.')
const repeat=task('repeat-check','ripgrep','Repeat check','Check ripgrep again with no edits.')
const release=task('release','just','Cold builds','Building “just” from scratch on Linux gave us our biggest speedup.')
const tasks=[release,task('edit-dev','ripgrep','Rebuild after an edit','Change one line of code in ripgrep and build it again.'),check,repeat]
const buttons=tasks.map(({name},i)=>
  `<button type="button" role="radio" aria-checked="${i===0}" tabindex="${i?-1:0}" data-task="${i}"><span>${name}</span><span>${['Cold build','Rebuild','Check','Recheck'][i]}</span></button>`
).join('\n    ')
const {html:tables,coldRatio,ram}=results(median)
const timings = (html,d)=>html.replace('{{scintTime}}',d.t[0]).replace('{{stockTime}}',d.t[1]).replace('{{ratio}}',d.r)
const race=timings(text('benchmarks/benchmarks.html'),release)
  .replace('{{resultStyles}}',()=>text('benchmarks/results.css'))
  .replace('{{results}}',()=>tables)
  .replace('{{buttons}}',buttons)
  .replace('{{taskName}}',release.name).replace('{{taskDescription}}',release.description)
  .replace('{{rustDuration}}',release.rust).replace('{{scintDuration}}',release.duration)
const snapshot = process.env.SCINT_STAR_COUNT
const support = text('src/support.html').trim().replace('{{starCount}}', /^\d+$/.test(snapshot) ? Number(snapshot).toLocaleString('en-US',{notation:'compact',maximumSignificantDigits:3}) : '')
const source = text('src/flight.html')
  .replace('{{peakRatio}}',Math.round(release.stock/release.scint))
  .replaceAll('{{support}}',support)
  .replace('{{starsScript}}',()=>text('src/stars.js'))
  .replace('{{benchmarks}}',()=>race)
  .replace('{{releaseHash}}',linux.compiler.slice(0,8))
  .replaceAll('{{macHash}}',mac.compiler.slice(0,8))
  .replace('{{stars}}',`<svg viewBox="0 0 1600 980" preserveAspectRatio="xMidYMid slice" class="stars" fill="#bbd6ff" aria-hidden="true">${stars.join('')}</svg>`)
const mark=source.match(/<svg id="scint-mark"[^]*?<\/svg>/)[0]
const hare=mark.match(/<path [^>]+\/>/)[0]
const icon=`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" shape-rendering="crispEdges">
  <path fill="#2258f8" d="M4 0h24v2h2v2h2v24h-2v2h-2v2H4v-2H2v-2H0V4h2V2h2Z"/>
  <style>.small{display:none}@media(max-width:24px){.small{display:block}.full{display:none}}</style>
  <g class="full" fill="white" transform="translate(2 8)">${hare}</g>
  <path class="small" fill="white" fill-rule="evenodd" transform="scale(2)" d="M3 3h4v1h3v1h2v1h2v3h-2v1h3v1h-4v1h1v1h-2v-1H9v-1H8v-1H6v1H5v1H3v1H1v-1h1v-1h1v-1h1V9h1V8h3v1h2V7H6V6H4V5h4v1h2V5H7V4H3Zm9 4v1h1V7ZM3 8h1v1H3Z"/>
</svg>`
const iconURL=pages ? '/favicon.svg' : 'data:image/svg+xml,'+encodeURIComponent(icon)
const favicon=`<link rel="icon" type="image/svg+xml" sizes="any" href="${iconURL}">`
const asset=/(src|poster)="((?:art|vehicle|launch)\/[\w.-]+\.(?:png|jpg|mp4))"/g
function embed(file){
 const mime=file.endsWith('mp4')?'video/mp4':file.endsWith('jpg')?'image/jpeg':'image/png'
 return 'data:'+mime+';base64,'+read(file,'base64')
}
function font(family,file,weight=400){
 return '@font-face{font-family:'+family+';font-weight:'+weight+';font-display:swap;src:url(data:font/woff2;base64,'+read('type/'+file+'.woff2','base64')+') format("woff2")}'
}
const css=font('Flight','Geist-Variable','100 900')+font('Pixel','GeistPixel-Square')+font('Departure','DepartureMono')+text('src/style.css')
const licenses='<!--'+text('type/Geist-OFL.txt')+'\n'+text('type/DepartureMono-OFL.txt')+'-->'
const bundleScript=async(entry,define={})=>{
  const result=await build({entryPoints:[entry],define,bundle:true,write:false,minify:true,format:'iife',target:'es2022'})
  return result.outputFiles[0].text
}
const picker=await bundleScript('benchmarks/picker.js')
const terrain=await bundleScript('src/terrain.worker.js')
const moon=await bundleScript('src/lunar.js',{TERRAIN_WORKER:JSON.stringify(terrain)})
const controls=text('src/launch.js')+'\n;'+moon+'\n;'+await bundleScript('src/dust.js')+'\n;'+await bundleScript('src/glide.js')
const orbit=await bundleScript('benchmarks/orbit.js',{TASKS:JSON.stringify(tasks)})
const home=source.replace('{{orbit}}',()=>orbit).replace('{{picker}}',()=>picker).replace('{{css}}',()=>css).replace('<head>',()=>'<head>'+favicon+licenses).replace('{{controls}}',()=>controls)

const samples=commands['check-after-build'].ripgrep
function bar(label,time,color){
  const width=100*time/Math.max(check.stock,check.scint)
  return `<div>${label}<strong>${ms(time)} ms</strong></div><i aria-hidden="true" style="width:${width}%;color:${color}"></i>`
}
const row=(label,a,b)=>'<tr><th scope="row">'+label+'</th><td>'+ms(a)+'</td><td>'+ms(b)+'</td></tr>'
const paired = tool => median(samples[tool].map((time,i)=>time+commands['before-check'].ripgrep[tool][i]))
const story=timings(text('src/article.html'),check)
  .replace('{{measured}}',measured)
  .replace('{{raw}}',raw)
  .replace('{{report}}',report)
  .replace('{{mark}}',mark)
  .replace('{{support}}',support)
  .replace('{{stockPair}}',(paired('stock')/1000).toFixed(2))
  .replace('{{scintPair}}',(paired('scint')/1000).toFixed(2))
  .replace('{{pairRatio}}',(paired('stock')/paired('scint')).toFixed(2))
  .replace('{{editStock}}',Math.round(median(commands['edit-check'].ripgrep.stock)))
  .replace('{{editScint}}',Math.round(median(commands['edit-check'].ripgrep.scint)))
  .replace('{{checks}}',bar('Rust 1.100.0',check.stock,'#a2adc3')+bar('Scint',check.scint,'#407eff'))
  .replace('{{samples}}',samples.stock.map((t,i)=>row(i+1,t,samples.scint[i])).join(''))
  .replace('</tbody>','</tbody><tfoot>'+row('Median',check.stock,check.scint)+'</tfoot>')
  .replace('{{repeatRuns}}',repeat.n).replace('{{repeatStock}}',repeat.t[1]).replace('{{repeatScint}}',repeat.t[0])
const article=home.slice(0,home.indexOf('<main>'))
 .replace('href="https://tryscint.dev/"','href="https://tryscint.dev/how-it-works"')
 .replace(/<title>[^]*?<\/title>/,'<title>How Scint works · What can a check skip?</title>')
 .replace(/<meta name="description"[^>]+>/,'<meta name="description" content="How Scint reuses the work of a Cargo build when you check a Rust project.">')+'<main>'+story+'</main></body></html>'

const inline=home.replace('<html lang="en">','<html data-inline lang="en">')
  .replace('{{renderer}}','')
  .replace(asset,(_,attr,file)=>attr+'="'+(file.endsWith('png')?resolve(file):embed(file.replace('liftoff.mp4','intro.mp4')))+'"')
  .replaceAll('href="how-it-works.html"','href="#how-it-works"')
  .replace('</main>',()=>story.replace('id="scint-mark"','id="story-mark"').replaceAll('href="liftoff.html#','href="#').replace('href="liftoff.html"','href="#top"')+'</main>')
  .replace('</style>','.story:not(:target),main:has(.story:target) #top{display:none}</style>')
mkdirSync('qa/output',{recursive:true})
writeFileSync('qa/output/inline.html',inline)
writeFileSync('qa/output/story.html',article)
if(process.argv.includes('--inline'))process.exit()
const output=pages?'dist/':'qa/output/'
if(pages){
  mkdirSync(output,{recursive:true})
  writeFileSync(output+'favicon.svg',icon)
  writeFileSync(output+'_redirects','/liftoff / 301\n/liftoff.html / 301\n')
}
writeFileSync(output+'how-it-works.html',pages?article.replaceAll('href="liftoff.html','href="/'):article)
async function standalone(entry, html, name, controller) {
  const bundle = await build({
    entryPoints:[entry],bundle:true,write:false,minify:true,
    format:'iife',target:'es2022',loader:{'.glb':'binary','.gz':'binary'},
    legalComments:'inline',plugins:[{
      name:'one-three',
      setup(b){ b.onResolve({filter:/^three$/},()=>({path:resolve('node_modules/three/build/three.webgpu.js')})) }
    }]
  })
  const code=bundle.outputFiles[0].text
  let scripts
  if(pages){
    const file=controller?'flight-engine.js':'inspect.js'
    writeFileSync(output+file,code)
    scripts=controller?`<script type="text/plain" id="flight-engine" data-src="/${file}"></script>`:`<script src="/${file}"></script>`
    html=html.replace(/href="(how-it-works|cargo-build-memory|scint-vs-forge|faster-rust-builds)\.html"/g,'href="/$1"')
  }else{
    scripts=controller?`<script type="text/plain" id="flight-engine">${code}</script>`:`<script>${code}</script>`
  }
  if(controller)scripts+=`<script>${await bundleScript(controller)}</script>`
  if(pages && controller){
    html=html.replace('src="launch/liftoff.mp4">','data-mobile-src="launch/intro.mp4" data-desktop-src="launch/liftoff.mp4">')
      .replace('<head>', '<head><link rel="preload" as="image" href="/launch/mark.jpg" fetchpriority="high">')
  }
  const page=html
    .replace(asset,(tag,attr,file)=>{
      if(!pages)return attr+'="'+embed(file)+'"'
      if (file.endsWith('.png')) file=file.replace('.png','.webp')
      mkdirSync(dirname(output+file),{recursive:true})
      copyFileSync(file,output+file)
      return attr+'="'+file+'"'
    })
    .replace('{{renderer}}',()=>`<!--${text('node_modules/three/LICENSE')}-->\n${scripts}`)
  writeFileSync(output+name,page)
  console.log(name,Buffer.byteLength(page),'bytes')
}
await standalone('src/flight-engine.js',home,pages?'index.html':'liftoff.html','src/renderer.js')
await standalone('src/inspect.js',text('src/inspect.html').replace('<head>','<head>'+favicon).replace('{{mark}}',mark),'rocket.html')

publishSearch(median,ram,coldRatio,pages)

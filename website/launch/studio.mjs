import {build} from 'esbuild'
import {readFileSync as read,writeFileSync as save,mkdirSync} from 'node:fs'
import {resolve} from 'node:path'
const {outputFiles}=await build({
 entryPoints:['launch/film.js'],bundle:true,write:false,minify:true,target:'es2022',format:'iife',
 loader:{'.glb':'binary','.gz':'binary'},
 plugins:[{name:'studio',setup(b){
  b.onResolve({filter:/^three$/},()=>({path:resolve('node_modules/three/build/three.webgpu.js')}))
 }}]
})
const art=read('src/flight.html','utf8').match(/<svg class="lettering"[^]*?<\/svg>/)[0]
mkdirSync('qa/output',{recursive:true})
save('qa/output/studio.html','<!doctype html><meta charset=utf-8><div hidden>'+art+'</div><script>'+outputFiles[0].text+'</script>')

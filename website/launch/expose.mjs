import {chromium} from 'playwright-core'
import fs from 'node:fs'
import {pathToFileURL} from 'node:url'
import {spawn,execFileSync} from 'node:child_process'
import {once} from 'node:events'
const [mode='test',size=1000,count=5]=process.argv.slice(2)
const browser=await chromium.launch({headless:true,channel:'chrome',args:['--enable-gpu','--disable-accelerated-2d-canvas','--ignore-gpu-blocklist','--disable-background-timer-throttling']})
const errors=[]
try{
 const page=await browser.newPage()
 page.on('console',m=>{if(['error','warning'].includes(m.type())){console.log(m.text().slice(0,220));if(m.type()==='error')errors.push(m.text())}})
 page.on('pageerror',e=>{console.error(e.message.slice(0,380));errors.push(e.message)})
 await page.goto(pathToFileURL('studio.html').href)
 console.log(await page.evaluate(w=>window.init(w),Number(size)))
 const grab=async(t,n=1)=>{
  const image=Buffer.from(await page.evaluate(([t,n])=>window.expose(t,n),[t,n]),'base64')
  if(errors.length)throw Error(errors[0])
  return image
 }
 if(mode==='test'){
  const times=[0,.12,.25,.34,.42,.53,.65,.79,.9,.97,1.05,1.17,1.27,1.45,1.54,1.68,1.84,2.03,2.24,2.78]
  for(const [i,t] of times.entries())fs.writeFileSync('s'+i+'.jpg',await grab(t,Number(count)))
  execFileSync('ffmpeg',['-loglevel','error','-y','-i','s%d.jpg','-vf','scale=360:-1,tile=4x5','-frames:v','1','-q:v','2','sheet.jpg'])
 }else{
  const child=spawn('ffmpeg',['-y','-loglevel','error','-f','image2pipe','-framerate','60','-c:v','mjpeg','-i','pipe:0','-pix_fmt','yuv420p','-c:v','libx264','-preset','slow','-crf','15','-g','30','-movflags','+faststart','liftoff.mp4'],{stdio:['pipe','inherit','inherit']})
  for(let i=0;i<168;i++){
   const t=i/60
   const img=await grab(t,t<.26?2:t<.94?Number(count):t<1.18?2:t<2.06?4:t<2.32?2:1)
   if(!child.stdin.write(img))await once(child.stdin,'drain')
   if(!i||i===167)fs.writeFileSync(i?'arrival.jpg':'mark.jpg',img)
   if(i%36===0)console.log(i,new Date().toISOString())
  }
  child.stdin.end()
  if((await once(child,'close'))[0]!==0)throw Error('ffmpeg failed')
 }
}finally{await browser.close()}

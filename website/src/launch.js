(()=>{
 const doc=document.documentElement
 const hero=document.querySelector('.hero')
 const film=document.querySelector('#take')
 const firstLink=hero.querySelector('nav a')
 const skip=document.querySelector('.skip')
 const motion=matchMedia('(prefers-reduced-motion: reduce)')
 const live=()=>doc.classList.contains('launching')
 const inline=doc.hasAttribute('data-inline')
 function fit(){
   if(!inline)hero.style.setProperty('--height-unit',innerHeight/65+'px')
 }
 fit()
 window.addEventListener('resize',fit)
 if(live()){
   const screen=film.parentElement
   const page=hero.parentElement
   const elapsed=screen.querySelector('.elapsed')
   const controller=new AbortController()
   const {signal}=controller
   const ease=(t,a,b)=>{
     const x=Math.min(1,Math.max(0,(t-a)/(b-a)))
     return x*x*x*(10+x*(6*x-15))
   }
   const reveal=2.32
   let frame,timeout,height,targetTop,nativeHeight,cover,targetScale
   document.body.prepend(screen,skip)
   page.inert=true
   function resize(){
     height=screen.clientHeight
     nativeHeight=screen.clientWidth*.65
     cover=Math.max(1,height/nativeHeight)
     targetScale=hero.querySelector(".lettering").getBoundingClientRect().width/(screen.clientWidth*.96)
     targetTop=hero.getBoundingClientRect().bottom-nativeHeight*targetScale
     if(targetScale>=.999)screen.style.maskImage=''
     if(cover<=2.82 && targetTop<=1)film.style.maskImage=''
   }
   const observer=new ResizeObserver(resize)
   observer.observe(hero)
   observer.observe(screen)
   resize()
   function finish(){
     const focused=document.activeElement===skip
     controller.abort()
     observer.disconnect()
     cancelAnimationFrame(frame)
     clearTimeout(timeout)
     film.pause()
     page.inert=false
     doc.classList.remove('launching','arriving')
     doc.classList.add('settled')
     if(focused)firstLink.focus({preventScroll:true})
     hero.dispatchEvent(new Event('flight-ready'))
   }
   function place(){
     const t=film.currentTime
     const portrait=Math.min(1,(cover-1)/1.65)
     const pull=ease(t,1.17+.29*portrait,reveal)
     const push=1+.035*ease(t,.08,.96)
     const opening=Math.min(cover,2.82)
     const zoom=(opening+(cover-opening)*ease(t,.13,.51))*push
     // Keep the cloud line on one curve. The nose crosses the top of the
     // master at 1.92 s, so the upper edge must stay offscreen until then.
     const anchor=.5+.32*ease(t,.56,.96)
     const release=ease(t,1.94,reveal)
     const top=(height-nativeHeight*zoom)*anchor*(1-pull)+targetTop*release
     const scale=zoom*(1-pull)+targetScale*pull+targetTop*(pull-release)/nativeHeight
     if(cover>2.82 || targetTop>1){
       const feather=(cover>2.82?12*(1-ease(t,.32,.51)):0)+8*ease(t,1.94,2.09)
       film.style.maskImage=feather>0?'linear-gradient(transparent,black '+feather+'%,black '+(100-feather)+'%,transparent)':''
     }
     film.style.transform='translate3d(0,'+top+'px,0) scale('+scale+')'
     if(targetScale<.999){
       const edge=50*(1-scale)
       const feather=6*ease(t,1.18,1.88)
       screen.style.maskImage=edge+feather>0?'linear-gradient(black 61%,transparent 78%),linear-gradient(90deg,transparent '+edge+'%,black '+(edge+feather)+'%,black '+(100-edge-feather)+'%,transparent '+(100-edge)+'%)':''
     }
     elapsed.style.strokeDashoffset=1-Math.min(1,t/reveal)
     skip.style.opacity=1-ease(t,reveal-.17,reveal)
     screen.style.opacity=1-ease(t,reveal,2.78)
     if(t>=reveal && !doc.classList.contains('arriving')){
       film.playbackRate=1
       const focused=document.activeElement===skip
       page.inert=false
       doc.classList.add('arriving')
       hero.dispatchEvent(new Event('flight-blend'))
       if(focused)firstLink.focus({preventScroll:true})
     }
     if(t>=2.4)doc.classList.add('settled')
     frame=requestAnimationFrame(place)
   }
   for(const event of ['ended','error'])film.addEventListener(event,finish,{signal})
   skip.addEventListener('click',finish,{signal})
   window.addEventListener('keydown',e=>{if(e.key==='Escape')finish()},{signal})
   const scroller=inline?page.parentElement:window
   scroller.addEventListener('scroll',()=>{if((inline?scroller.scrollTop:scrollY)>4)finish()},{passive:true,signal})
   document.addEventListener('visibilitychange',()=>{if(document.hidden)finish()},{signal})
   motion.addEventListener('change',()=>{if(motion.matches)finish()},{signal})
   place()
   const limit=3000
   const deadline=performance.now()+limit
   // Recover network startup time before the dissolve, which follows the CSS entrance at 1x.
   film.addEventListener('playing',()=>{
     if(film.currentTime>=reveal || !Number.isFinite(film.duration))return
     const available=(deadline-performance.now())/1000-(film.duration-reveal)-.05
     const rate=(reveal-film.currentTime)/Math.max(.1,available)
     film.playbackRate=Math.min(1.25,Math.max(1,rate))
   },{signal})
   timeout=setTimeout(finish,limit)
   if(film.dataset.mobileSrc){
     film.src=matchMedia('(max-width: 800px)').matches?film.dataset.mobileSrc:film.dataset.desktopSrc
   }
   film.play().catch(()=>{if(!signal.aborted)finish()})
 }
 const steps=document.querySelector('.instructions')
 const footer=document.querySelector('footer')
 const root=inline?document.querySelector('main'):document.scrollingElement
 let gap=null, limit
 const release=()=>{
   gap=null
   anchor.disconnect()
 }
 const anchor=new ResizeObserver(()=>{
   const top=Math.min(root.scrollHeight-root.clientHeight-gap,limit)
   root.scrollTo({top,behavior:'instant'})
 })
 steps.addEventListener('click',e=>{
   if(!e.target.closest('summary') || gap!==null)return
   const remaining=root.scrollHeight-root.clientHeight-root.scrollTop
   if(remaining>=footer.offsetHeight)return
   // Stop at the first summary if a short viewport cannot fit the whole answer.
   const edge=inline?root.getBoundingClientRect().top:0
   limit=root.scrollTop+Math.max(0,steps.querySelector('summary').getBoundingClientRect().top-edge-12)
   gap=Math.max(0,remaining)
   anchor.observe(steps)
 })
 for(const event of ['wheel','touchmove','pointerdown','keydown','resize']){
   addEventListener(event,release,{passive:true})
 }
 for(const pre of steps.querySelectorAll('pre')){
   if(!navigator.clipboard)break
   const code=pre.textContent
   const button=document.createElement('button')
   button.textContent='Copy'
   button.className='copy'
   let reset
   button.onclick=async()=>{
     try{
       await navigator.clipboard.writeText(code)
       button.textContent='Copied'
     }catch{
       const range=document.createRange()
       range.selectNodeContents(pre)
       const selection=getSelection()
       selection.removeAllRanges();selection.addRange(range)
       button.textContent='Selected'
     }
     clearTimeout(reset)
     reset=setTimeout(()=>button.textContent='Copy',1800)
   }
   pre.before(button)
 }
})()

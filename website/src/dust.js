const dust = document.querySelector('.dust')
const canvas = dust.querySelector('canvas')
const ctx = canvas.getContext('2d')
const motion = matchMedia('(prefers-reduced-motion: reduce)')
const glint = document.createElement('canvas')
glint.className = 'glint'
const dots = []
let seed = 331
function random() {
  seed = Math.imul(seed, 48271) >>> 0
  return seed / 4294967296
}

function sample() {
  const mask = document.createElement('canvas')
  mask.width = 1588
  mask.height = 480
  const ink = mask.getContext('2d')
  ink.translate(-50,0)
  for (const path of document.querySelectorAll('#letters path,.dust path')) {
    ink.fill(new Path2D(path.getAttribute('d')))
  }
  const pixels = ink.getImageData(0,0,1588,480).data
  for (let y=0;y<448;y+=5) {
    for (let x=0;x<1588;x+=5) {
      if (!pixels[4*(1588*y+x)+3]) continue
      const drift = Math.pow(y/448,3)
      const scatter = drift*random()**5
      dots.push([x+scatter*(random()-.5)*100,y+scatter*70,3.9-random()*.9-drift,1-random()*(.16+.68*drift)])
    }
  }
}

function paint() {
  const scale = Math.min(2,Math.max(devicePixelRatio,800/canvas.clientWidth))
  canvas.width = canvas.clientWidth*scale
  canvas.height = canvas.clientHeight*scale
  ctx.setTransform(canvas.width/1588,0,0,canvas.height/480,0,0)
  const ink = ctx.createLinearGradient(0,0,0,480)
  ink.addColorStop(0,'#fff')
  ink.addColorStop(.32,'#dce9ff')
  ink.addColorStop(.65,'#5689ff')
  ink.addColorStop(.92,'#3262ff')
  ink.addColorStop(1,'#123478')
  ctx.fillStyle = ink
  for (const [x,y,w,a] of dots) {
    ctx.globalAlpha = Math.min(1,a*1.15)
    ctx.fillRect(x,y,w+.6,w+.15)
  }
  if (glint.isConnected) paintGlint()
}

function paintGlint() {
  glint.width = canvas.width
  glint.height = canvas.height
  const light = glint.getContext('2d')
  light.drawImage(canvas,0,0)
  light.globalCompositeOperation = 'source-in'
  light.fillStyle = '#ebfaff'
  light.fillRect(0,0,glint.width,glint.height)
}

const observer = new IntersectionObserver(([entry]) => {
  if (!entry.isIntersecting) return
  observer.disconnect()
  sample()
  new ResizeObserver(paint).observe(dust)
}, {rootMargin:'360px'})
observer.observe(dust)

dust.addEventListener('pointermove', event => {
  if (motion.matches || event.pointerType === 'touch') return
  if (!glint.isConnected) {
    paintGlint()
    dust.append(glint)
  }
  const {left,top,width,height} = dust.getBoundingClientRect()
  glint.style.maskPosition = `${event.clientX-left-width*.125}px ${event.clientY-top-height*.41}px`
})

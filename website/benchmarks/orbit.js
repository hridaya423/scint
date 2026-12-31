import { hares } from './hares.js'
import { horizon } from './horizon.js'

const root = document.querySelector('#benchmarks')
const tasks = [...root.querySelectorAll('[data-task]')]
const motion = matchMedia('(prefers-reduced-motion: reduce)')
const select = root.querySelector('#result-select')
const diagram = root.querySelector('.bm-race')
const times = diagram.querySelectorAll('[data-time]')

const lanes = diagram.querySelectorAll('.lane canvas')
const replay = root.querySelector('.race-replay')
let task = TASKS[0], frame, progress = 1, paint

const small = matchMedia('(max-width:700px)')
const ratio = root.querySelector('.bm-ratio')
function placeRatio() {
  if (small.matches) root.querySelector('.race-finish').before(ratio)
  else root.querySelector('.bm-head').append(ratio)
}
small.addEventListener('change', placeRatio)
placeRatio()

function draw(flash = 0) {
  if (!paint || !lanes[0].width || !lanes[0].height) return
  paint(lanes[0], false, progress * task.scint / task.stock, 0)
  paint(lanes[1], true, progress, flash)
}

function race(animate) {
  cancelAnimationFrame(frame)
  paint ??= hares()
  if (!animate || motion.matches) {
    progress = 1
    frame = null
    delete diagram.dataset.running
    draw()
    return
  }
  const start = performance.now()
  diagram.dataset.running = 'true'
  function tick(now) {
    const elapsed = Math.max(0, now - start)
    progress = Math.min(1, elapsed / 1650)
    draw(Math.max(0,1-(elapsed-1650)/340))
    if (elapsed < 1990) frame = requestAnimationFrame(tick)
    else {
      frame = null
      delete diagram.dataset.running
    }
  }
  tick(start)
}
new ResizeObserver(() => {
  for (const canvas of lanes) {
    const dpr = Math.min(devicePixelRatio, 2)
    canvas.width = canvas.clientWidth * dpr
    canvas.height = canvas.clientHeight * dpr
  }
  draw()
}).observe(diagram)
replay.addEventListener('click', () => race(true))

function show(i) {
  task = TASKS[i]
  positionLabel()
  tasks.forEach((button, j) => {
    button.setAttribute('aria-checked', j === i)
    button.tabIndex = j === i ? 0 : -1
  })
  root.querySelector('h2').textContent = task.name
  root.querySelector('.bm-sub').textContent = task.description
  root.querySelector('[data-ratio]').textContent = task.r
  times[0].textContent = task.rust
  times[1].textContent = task.duration
  root.querySelector('[data-status]').textContent = task.description + ' Standard Cargo took ' + task.rust + '. Scint took ' + task.duration + '.'
  race(true)
}

function choose(i) {
  show(i)
  select.value = select.querySelector(`[data-command="${TASKS[i].id}"]`).value
  select.dispatchEvent(new Event('change'))
}
tasks.forEach((button, i) => {
  button.addEventListener('click', () => choose(i))
  button.addEventListener('keydown', event => {
    const n = tasks.length
    const next = {Home:0,End:n-1,ArrowLeft:(i+n-1)%n,ArrowRight:(i+1)%n,ArrowUp:(i+n-1)%n,ArrowDown:(i+1)%n}[event.key]
    if (next === undefined) return
    event.preventDefault()
    choose(next)
    tasks[next].focus()
  })
})
motion.addEventListener('change', () => race(false))
function positionLabel() {
  diagram.style.setProperty('--label', "max(0px, " + task.scint/task.stock*100 + "% - clamp(90px,11vw,138px))")
}
positionLabel()
const observer = new IntersectionObserver(([entry]) => {
  if (entry.intersectionRatio < .45) {
    if (entry.isIntersecting && !paint || !entry.isIntersecting && frame) race(false)
    return
  }
  race(true)
}, {threshold:[0,.45]})
observer.observe(diagram)
horizon(diagram.querySelector('canvas'))

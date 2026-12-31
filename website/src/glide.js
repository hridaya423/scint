const motion = matchMedia('(prefers-reduced-motion: reduce)')

function glide(event) {
  if (motion.matches || event.defaultPrevented || !event.detail || event.button ||
      event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return
  const link = event.target.closest('a[href^="#"]')
  const dest = link && document.getElementById(link.hash.slice(1))
  if (!dest || link.target || link.hasAttribute('download')) return
  const margin = parseFloat(getComputedStyle(dest).scrollMarginTop) || 0
  const start = scrollY
  const end = Math.max(0, Math.min(start + dest.getBoundingClientRect().top - margin,
    document.documentElement.scrollHeight - innerHeight))
  const distance = end - start
  if (Math.abs(distance) < 100) return
  event.preventDefault()
  const controller = new AbortController()
  const stop = () => controller.abort()
  for (const type of ['wheel','touchstart','keydown','pointerdown','resize','popstate','pagehide']) {
    window.addEventListener(type,stop,{passive:true,signal:controller.signal})
  }
  motion.addEventListener('change',stop,{signal:controller.signal})
  const duration = Math.min(940,330 + Math.sqrt(Math.abs(distance))*10)
  const begin = performance.now()
  function step(now) {
    if (controller.signal.aborted) return
    const t = Math.max(0,Math.min(1,(now-begin)/duration))
    const ease = t*t*(6 + t*(3*t-8))
    window.scrollTo({top:start+distance*ease,behavior:'instant'})
    if (t<1) return requestAnimationFrame(step)
    stop()
    if (!dest.hasAttribute('tabindex')) {
      dest.tabIndex=-1
      dest.addEventListener('blur',()=>dest.removeAttribute('tabindex'),{once:true})
    }
    dest.focus({preventScroll:true})
    if (location.hash!==link.hash) location.hash=link.hash
  }
  requestAnimationFrame(step)
}

// Keep native momentum, history navigation and keyboard scrolling.
if (!document.documentElement.hasAttribute('data-inline')) document.addEventListener('click',glide)

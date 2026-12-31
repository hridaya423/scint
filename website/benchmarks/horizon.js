export function horizon(canvas) {
  const ctx = canvas.getContext('2d')
  const craters = [[.23,.42,.105],[.66,.29,.125],[.82,.54,.05],[.42,.68,.06]]
  function draw() {
    const w = canvas.clientWidth, h = canvas.clientHeight
    if (!w || !h) return
    const dpr = Math.min(devicePixelRatio, 2)
    canvas.width = w*dpr
    canvas.height = h*dpr
    ctx.scale(dpr,dpr)
    ctx.fillStyle = '#b2ccff'
    for (let i=0; i<w/3; i++) {
      ctx.globalAlpha = .3 + .62 * Math.cos(i*42)**2
      ctx.fillRect(w*(i*.618034%1), h*(i*.43169%1), i%5?1.4:2.3, i%5?1.4:2.3)
    }
    const cols = Math.ceil(w/10), rows = 52
    const grid = Array.from({length:rows+1}, (_,j) => {
      const z = j/rows, depth = z*z
      return Array.from({length:cols+1}, (_,i) => {
        const x = .5 + (i/cols-.5)*(1+depth*1.7)
        const u = x*28 + 9*z
        let y = .74 - .18*Math.exp(-50*(x+.02)**2) - .062*Math.exp(-43*(x-.9)**2) + .52*depth + .015*Math.sin(u) + .009*Math.cos(2*u-z*18) + .004*Math.sin(5*u)
        for (const [cx,cz,r] of craters) {
          const d = Math.hypot(x-cx,(z-cz)*.53)/r
          y += .072*Math.exp(-2*d*d) - .034*Math.exp(-23*(d-1)**2)
        }
        return [x*w,y*h]
      })
    })
    ctx.lineWidth = .72
    ctx.globalAlpha = 1
    for (let j=1;j<=rows;j++) {
      ctx.beginPath()
      for (const [x,y] of grid[j-1]) ctx.lineTo(x,y)
      for (let i=cols;i>=0;i--) ctx.lineTo(...grid[j][i])
      ctx.fillStyle = '#030915'
      ctx.fill()
      ctx.beginPath()
      for (const [x,y] of grid[j]) ctx.lineTo(x,y)
      for (let i=0;i<=cols;i++) {
        ctx.moveTo(...grid[j-1][i])
        ctx.lineTo(...grid[j][i])
      }
      ctx.strokeStyle = 'rgba(84,160,255,' + (.92-.26*j/rows) + ')'
      ctx.stroke()
    }
  }
  new ResizeObserver(draw).observe(canvas)
}

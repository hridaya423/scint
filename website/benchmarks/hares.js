export function hares() {
  const BLUE = "#275bff", ICE = "#f2f6ff";
  const SW = 54, SH = 34;

  function sprite(pose, frame, pal) {
    const g = Array.from({ length: SH }, () => Array(SW).fill(null));
    const put = (x, y, c) => { if (x >= 0 && x < SW && y >= 0 && y < SH) g[y][x] = c; };
    const oval = (cx, cy, rx, ry, a, c) => {
      const s = Math.sin(a), k = Math.cos(a);
      const r = Math.ceil(Math.max(rx,ry));
      for (let y=Math.floor(cy)-r; y<=cy+r; y++) for (let x=Math.floor(cx)-r; x<=cx+r; x++) {
        const dx = x + .5 - cx, dy = y + .5 - cy;
        const u = dx * k + dy * s, v = dy * k - dx * s;
        if (u * u / (rx * rx) + v * v / (ry * ry) <= 1) put(x, y, c);
      }
    };
    const limb = (pts, r0, r1, c) => {
      const n = pts.length - 1;
      for (let i = 0; i < n; i++) for (let j = 0; j <= 24; j++) {
        const f = j / 24, r = r0 + (r1 - r0) * (i + f) / n;
        oval(pts[i][0] + (pts[i + 1][0] - pts[i][0]) * f, pts[i][1] + (pts[i + 1][1] - pts[i][1]) * f, r, r, 0, c);
      }
    };
    const [hx,hy,back,sy,head,ear,kx,ky,heelX,heelY,footX,footY,elbowX,elbowY,wristX,wristY,pawX,pawY] = pose;
    const fore = [[33,sy],[elbowX,elbowY],[wristX,wristY],[pawX,pawY]];
    const hind = [[hx,hy],[kx,ky],[heelX,heelY],[footX,footY]];
    const far = stride(frame + 2);
    const farFore = [[32,sy],[far[12],far[13]],[far[14],far[15]],[far[16],far[17]]];
    const farHind = [[hx,hy],[far[6],far[7]],[far[8],far[9]],[far[10],far[11]]];
    limb(farHind,2.6,1,pal.far);
    limb(farFore,1.8,.8,pal.far);
    limb([[38,head-1],[35,head-6],[29,Math.max(1.7,ear-3.8)]],2.1,1.1,pal.far);

    oval(hx-6,hy-2,3.4,2.7,-.28,pal.tail);
    limb([[hx,hy],[(hx+32)/2,back-.5],[32,sy]],4.6,3.75,pal.base);
    oval(hx,hy,6.6,6.1,-.3,pal.base);
    oval(32,sy,5.7,4.8,-.35,pal.base);
    limb([[33,sy],[39,head+.5]],3.85,3.3,pal.base);
    oval(41,head,5.4,4.4,.18,pal.base);
    oval(45.4,head+1.3,3.8,2.8,.24,pal.base);
    limb(hind.slice(0,2),4.85,2.8,pal.base);
    limb(hind.slice(1,3),3,1.25,pal.base);
    limb(fore.slice(0,3),2.5,1.2,pal.base);

    const lit = g.map(row => row.slice());
    for (let yy=0; yy<SH; yy++) for (let x=0; x<SW; x++) {
      if (lit[yy][x]!==pal.base) continue;
      if (lit[yy-1]?.[x]!==pal.base) g[yy][x]=pal.light;
      else if (lit[yy+1]?.[x]!==pal.base || lit[yy+2]?.[x]!==pal.base) g[yy][x]=pal.shade;
    }
    limb([[hx-3,hy-2],[hx-1,hy-4],[hx+2,hy-4],[hx+4,hy-2]],.62,.48,pal.shade);
    limb(hind.slice(-2),1.28,1.05,pal.light);
    limb(fore.slice(-2),1.13,1.02,pal.light);
    limb([[38,head-1.6],[32,(ear+head)/2],[26,ear+1]],2.42,1.14,pal.shade);
    limb([[38,head-2],[33,(ear+head)/2-1],[26,ear],[22,ear-.3]],2.35,.86,pal.light);
    limb([[36,head-3],[32,(ear+head)/2-1],[26,ear]],.78,.41,pal.inner);
    const ey=Math.round(head)-2;
    for(let y=0;y<2;y++)for(let x=0;x<2;x++)put(43+x,ey+y,"#020810");
    put(44,ey,"#fff");
    put(48,ey+3,pal.inner);
    put(46,ey+5,pal.shade);

    const c = document.createElement("canvas");
    c.width = SW; c.height = SH;
    const x2 = c.getContext("2d");
    g.forEach((row, yy) => row.forEach((col, x) => { if (col) { x2.fillStyle = col; x2.fillRect(x, yy, 1, 1); } }));
    return c;
  }

  // A bound starts in extension. During stance the paw travels seven pixels
  // back per key, cancelling the same forward distance on the track.
  // hip, spine, shoulder, head, ear tip, knee, hock, hind toes, elbow, wrist, front toes
  const keys = [
    [16,17,17,17,13, 6, 14,21, 8,22, 1,24, 36,22,43,23,49,23],
    [16,16,17,19,15, 7, 15,20, 8,19, 2,19, 35,23,43,26,48,27],
    [17,15,16,20,17, 8, 20,20,12,18, 5,15, 33,24,40,30,45,31.7],
    [18,15,16,22,19, 9, 23,20,16,20, 9,18, 30,25,34,31,38,31.7],
    [20,16,15,22,19,10, 26,20,19,24,14,25, 28,25,27,31,31,31.7],
    [21,18,15,21,18,10, 28,21,20,26,25,29, 30,25,25,29,24,31.7],
    [21,21,17,20,16, 8, 28,23,24,30,32,31.7, 31,25,28,26,25,25],
    [20,23,18,19,14, 6, 26,25,18,30,25,31.7, 31,24,36,26,38,24],
    [18,22,18,17,13, 5, 23,26,12,31,18,31.7, 32,22,38,24,41,22],
    [17,20,18,16,12, 4, 19,25, 9,29,11,31.7, 33,21,40,23,44,22],
    [16,19,17,15,11, 4, 16,24, 9,27, 4,30, 34,20,42,21,47,21],
    [16,18,17,16,12, 5, 14,22, 8,24, 1,26, 35,21,43,21,48,22]
  ];
  const count=keys.length*2, strideLength=keys.length*7;
  function stride(frame){
    const i=Math.floor(frame/2)%keys.length;
    if(frame%2===0)return keys[i];
    const at=k=>keys[(i+k+keys.length)%keys.length];
    return keys[i].map((n,j)=>(9*(n+at(1)[j])-at(-1)[j]-at(2)[j])/16);
  }
  function cycle(palette){
    return Array.from({length:count},(_,i)=>sprite(stride(i),i,palette));
  }
  const frames = {
    scint: cycle({base:"#cfdcff", light:ICE, shade:"#7f9cff", far:"#4772dc", tail:"#ffffff", inner:BLUE}),
    stock: cycle({base:"#788397", light:"#b4bfd2", shade:"#535e74", far:"#384256", tail:"#d6ddea", inner:"#37435c"})
  };

  return function paint(canvas, blue, reach, flash) {
    const c = canvas.getContext('2d')
    const w = canvas.width, h = canvas.height
    const scale = Math.min(h / 72, w / 210)
    const unit = Math.max(1, Math.round(scale))
    const ink = blue ? '#467cff' : '#929fbb'
    const end = w - Math.round(8 * scale)
    const start = 49 * scale
    const distance = end - start
    const x = start + reach * distance
    const lift = h * (blue ? .11 : .15)
    const ground = u => h * .89 - 4 * lift * u * (1-u)
    const y = ground(reach)
    const frame = Math.round(14 + reach * (count * Math.max(1,Math.round(distance / scale / strideLength - 10/count)) + 10)) % count
    c.clearRect(0,0,w,h)
    c.imageSmoothingEnabled = false
    function pixel(x,y,w,h,color,alpha=1) {
      c.globalAlpha = alpha
      c.fillStyle = color
      c.fillRect(Math.round(x),Math.round(y),Math.ceil(w),Math.ceil(h))
    }
    function path(progress, alpha, width) {
      c.beginPath()
      c.moveTo(0,ground(0)+lift*.59)
      c.quadraticCurveTo(start/2,ground(0)+2*lift*start/distance,start,ground(0))
      c.quadraticCurveTo(start + distance*progress/2,ground(0)-2*lift*progress,start+distance*progress,ground(progress))
      c.strokeStyle = ink
      c.globalAlpha = alpha
      c.lineWidth = width
      c.stroke()
    }
    c.shadowColor = ink
    c.shadowBlur = unit*4
    path(1,.65,Math.max(1,unit*.65))
    path(reach,.97,unit)
    c.shadowBlur = 0
    for(let i=0;i<11;i++) {
      const u=i/10
      pixel(start+distance*u,ground(u)+3*unit,unit,unit,ink,.64)
    }
    const check = Math.max(2, Math.round(2.5*scale))
    for(let i=0;i<Math.floor(h*.74/check);i++){
      for(let j=0;j<2;j++) pixel(end+j*check,ground(1)-check*i,check,check,(i+j)%2 ? ink : ICE)
    }
    const trail = Math.min(w*.5,x-start)
    const tail = x - (55-stride(frame)[0])*scale
    for(let j=-2;j<=2;j++){
      const span = trail * [.44,.76,1,.64,.33][j+2]
      for(let k=0;k<span;k+=unit*2){
        const fade=1-k/span
        const py=ground(Math.max(0,reach-k/distance))-(17+3*j)*scale
        if(fade<.42 && (k/unit+3*j)%5===0)continue
        pixel(tail-k,py,unit*2,unit,fade>.78+.04*Math.abs(j)? ICE:ink,fade)
        pixel(tail-k,py+unit,unit*2,unit,ink,fade*.45)
      }
    }
    for(let j=0;j<18 && trail>8*scale;j++){
      const k=trail*(j*.618%1)
      pixel(tail-k,ground(Math.max(0,reach-k/distance))-(3+j*19%29)*scale,unit*(1+j%4),unit,ink,.75)
    }
    c.globalAlpha=1
    c.shadowBlur=blue ? 7*scale : 0
    c.drawImage(frames[blue?'scint':'stock'][frame],Math.round(x-start),Math.round(y-33*scale),Math.round(SW*scale),Math.round(SH*scale))
    c.shadowBlur=0
    if(blue && reach===1) {
      for(let i=0;i<12;i++){
        const r=(i%4+1)*(6-3*flash)*scale
        const px=end+r*Math.cos(i*2.4), py=y-(16*scale)+r*Math.sin(i*2.4)
        pixel(px-unit,py,3*unit,unit,ICE,.75)
        pixel(px,py-unit,unit,3*unit,ICE,.75)
      }
      if(flash>0)pixel(end-2*unit,h*.15,4*unit+2*check,h*.77,ICE,.6*flash)
    }
  }
}

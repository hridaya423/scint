// WebGPU ray-marched launch plume. Premultiplied alpha over a transparent canvas.

const NOISE_SIZE = 128;
const SHAPE_SIZE = [512, 144, 96];
// 25 turns also closes the slower 0.84× curl in medium().
const FLOW_PERIOD = 50 * Math.PI / .49;
const FLAME_PERIOD = 100;

const noiseWGSL = /* wgsl */ `
@group(0) @binding(0) var dst: texture_storage_3d<rgba8unorm, write>;

fn hash3(p: vec3u) -> vec3f {
  var v = p * 1664525u + 1013904223u;
  v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
  v ^= v >> vec3u(16u);
  v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
  return vec3f(v >> vec3u(8u)) / 16777215.0;
}
fn wrap(c: vec3i, n: i32) -> vec3u { return vec3u((c + vec3i(n)) % vec3i(n)); }
fn worley(p: vec3f, n: i32) -> f32 {
  let x = p * f32(n);
  let i = vec3i(floor(x));
  let f = fract(x);
  var m = 1.0;
  for (var z = -1; z <= 1; z++) { for (var y = -1; y <= 1; y++) { for (var k = -1; k <= 1; k++) {
    let o = vec3i(k, y, z);
    let d = vec3f(o) + hash3(wrap(i + o, n) + vec3u(u32(n))) - f;
    m = min(m, dot(d, d));
  }}}
  return 1.0 - clamp(m, 0.0, 1.0);
}
fn value(p: vec3f, n: i32) -> f32 {
  let x = p * f32(n);
  let i = vec3i(floor(x));
  var f = fract(x);
  f = f * f * (3.0 - 2.0 * f);
  var r = array<f32, 8>();
  for (var c = 0; c < 8; c++) {
    let o = vec3i(c & 1, (c >> 1) & 1, (c >> 2) & 1);
    r[c] = hash3(wrap(i + o, n) + vec3u(7u * u32(n))).x;
  }
  return mix(mix(mix(r[0], r[1], f.x), mix(r[2], r[3], f.x), f.y),
             mix(mix(r[4], r[5], f.x), mix(r[6], r[7], f.x), f.y), f.z);
}
@compute @workgroup_size(4, 4, 4)
fn main(@builtin(global_invocation_id) id: vec3u) {
  let p = (vec3f(id) + 0.5) / ${NOISE_SIZE}.0;
  let v = value(p, 4) * 0.5 + value(p, 8) * 0.27 + value(p, 16) * 0.15 + value(p, 32) * 0.08;
  textureStore(dst, id, vec4f(v, worley(p, 4), worley(p, 8), worley(p, 16)));
}
`;

const shapeWGSL = /* wgsl */ `
struct Box { lo: vec4f, hi: vec4f }
@group(0) @binding(0) var dst: texture_storage_3d<rgba8unorm, write>;
@group(0) @binding(1) var source: texture_3d<f32>;
@group(0) @binding(2) var<uniform> box: Box;
@group(0) @binding(3) var lin: sampler;

// Place the same physical cloud in different orientations along three depth planes.
fn bank(p:vec3f, center:vec3f, span:vec3f, rot:vec2f) -> f32 {
  let a = p - center;
  if (any(abs(a) > span * 0.72)) { return 0.; }
  let xz = mat2x2f(rot,vec2f(-rot.y,rot.x)) * a.xz;
  let uv = vec3f(xz.x,a.y,xz.y) / span + vec3f(.43,.45,.5);
  return textureSampleLevel(source,lin,uv,0.).r;
}
@compute @workgroup_size(4, 4, 4)
fn main(@builtin(global_invocation_id) id: vec3u) {
  let uvw = (vec3f(id) + 0.5) / vec3f(textureDimensions(dst));
  let p = mix(box.lo.xyz, box.hi.xyz, uvw);
  let a = box.lo.w;
  let h = clamp(a / 4.17, .64, 1.);
  var rho = 0.;
  for(var i=0; i<2; i++) {
    let left = i == 0;
    let side = select(1.,-1.,left);
    let x = p.x * side;
    if (x < -.28) { continue; }
    let q = vec3f(x, p.y, p.z*side);
    let m = select(1.,-1.,left);
    rho = max(rho,bank(q,vec3f(a*.467,.361+m*.042,.19*side),vec3f(2.12*h,1.60,1.77),vec2f(.93,.36*m)));
    rho = max(rho,bank(q,vec3f(a*.19,.184+m*.037,.34),vec3f(2.26*h,1.05,1.05),vec2f(-.94,-.34*m)));
    rho = max(rho,bank(q,vec3f(a*.326,.311-m*.043,.26*side),vec3f(1.37*h,.98,1.12),vec2f(-.56,.83*m)));
    rho = max(rho,bank(q,vec3f(a*.205,.29+m*.024,.09*side),vec3f(1.44*h,1.04,1.22),vec2f(.83,-.56*m)));
    rho = max(rho,bank(q,vec3f(a*.104,.216-m*.047,.07*side),vec3f(.84*h,.67,.87),vec2f(-.93,-.36*m)));
    rho = max(rho,bank(q,vec3f(a*.402,.20-m*.03,-.29*side),vec3f(1.94*h,1.17,1.45),vec2f(-.78,-.63*m)));
    rho = max(rho,bank(q,vec3f(a*.249,.058+m*.01,-.37*side),vec3f(1.75*h,1.01,.79),vec2f(-.14,.99*m)));
    rho = max(rho,bank(q,vec3f(a*.088,.03,-.36*side),vec3f(1.18*h,.59,.9),vec2f(.35,.94*m)));
  }
  rho = max(rho,bank(p,vec3f(-.15,.003,-.43),vec3f(1.07,.76,.92),vec2f(-.94,.34)));
  rho = max(rho,bank(p,vec3f(.26,.004,-.39),vec3f(.94,.66,.86),vec2f(.36,-.93)));
  rho = max(rho,bank(p,vec3f(0.,.135,.218),vec3f(1.12,.74,1.32),vec2f(.83,.56)));
  rho = max(rho,bank(p,vec3f(-.058,.042,-.55),vec3f(.62,.49,.64),vec2f(-.68,.73)));
  rho = max(rho,bank(p,vec3f( .152,.056,-.49),vec3f(.52,.40,.54),vec2f(.54,-.84)));
  rho = max(rho, smoothstep(0.,.105,.118-p.y)*smoothstep(-.64,-.20,p.z)*.85);
  textureStore(dst,id,vec4f(rho,0.,0.,1.));
}
`;

const ports = [[3,1.02,Math.PI/3],[3,2.89,0]].flatMap(([count,r,phase])=>
  Array.from({length:count},(_,i)=>{
    const a = Math.PI*2*i/count+phase
    return 'vec2f('+(Math.sin(a)*r/9).toFixed(6)+','+(-Math.cos(a)*r/9).toFixed(6)+')'
  })).join(', ')

const sceneWGSL = steps => /* wgsl */ `
struct U {
  res: vec2f, aspect: f32, time: f32,
  throttle: f32, drift: f32, tile: f32, phase: f32,
  lo: vec4f, hi: vec4f, rotation: vec4f,
  epoch: f32, blend: f32,
}
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var noiseTex: texture_3d<f32>;
@group(0) @binding(2) var shapeTex: texture_3d<f32>;
@group(0) @binding(3) var rep: sampler;
@group(0) @binding(4) var clampS: sampler;

@group(0) @binding(5) var cloud: texture_storage_2d<rgba16float, write>;
@group(0) @binding(6) var visibility: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(7) var atmosphere: texture_2d<f32>;
@group(0) @binding(8) var foreground: texture_2d<f32>;
@group(0) @binding(9) var previousCloud: texture_2d<f32>;
@group(0) @binding(10) var previousFront: texture_2d<f32>;

const NOZZLE_Y = 0.723;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
  return vec4f(p * 2.0 - 1.0, 0.0, 1.0);
}

fn noise(p: vec3f) -> vec4f { return textureSampleLevel(noiseTex, rep, p, 0.0); }

fn field(p: vec3f) -> f32 {
  let uvw = (p - u.lo.xyz)/(u.hi.xyz - u.lo.xyz);
  return textureSampleLevel(shapeTex,clampS,uvw,0.).r;
}

// Blend the two outward-moving fields, never their velocities. Varying the
// sample velocity across the nozzle stretches the noise by the plume's age.
const flowPeriod = ${FLOW_PERIOD};
fn advect(p:vec3f, rate:f32, side:f32) -> vec4f {
  let turns=round(vec3f(.083,.052,.019)*rate*flowPeriod);
  let d=fract(turns*(u.epoch/flowPeriod));
  let a=p-d;
  let b=vec3f(p.x+d.x,a.yz);
  if(side >= 1.){return noise(a);}
  if(side <= -1.){return noise(b);}
  return mix(noise(b),noise(a),smoothstep(-1.,1.,side));
}

// Follow the mass out from the trench. The stronger curl at the leading
// edge rolls over cool air, then slows once the vehicle clears the pad.
fn medium(p: vec3f) -> vec4f {
  let side = clamp(p.x*7.,-1.,1.);
  let x = abs(p.x);
  let age = u.epoch;
  let open = u.rotation.w;
  let ang = age*.49;
  let swirl = vec3f(cos(ang),.74*sin(ang),sin(ang)*.55);
  let cell = advect(p*vec3f(.38,.63,.41),.44,side);
  let a = advect(p*.68,.88*.64,side);
  let b = advect(p*1.4,.88*1.23,side);
  let curl = (cell.yzw-.52)*.126+(a.bgr-.5)*.11;
  let warp = curl+(b.abg-.54)*.038;
  let edge = advect(p*3.7,.88*3.,side);
  let fibrous = advect(p*9.4,.88*7.,side);
  let centre = vec2f(.3+.28*open+.046*sin(ang*2.),.20+.035*cos(ang*2.));
  let r = vec2f(x,p.y)-centre;
  let turn = smoothstep(0.,.31,x)*exp(-dot(r,r)*8.)*(.41*sin(ang*.84)+.73*(1.-open));
  let q2 = mat2x2f(cos(turn),sin(turn),-sin(turn),cos(turn))*r+centre;
  var q = vec3f(sign(p.x)*q2.x,q2.y,p.z) + warp + .018*(edge.bga-.54) + .008*(fibrous.gab-.54);
  q += (.42+.46*cell.r)*swirl*vec3f(.053*side,.064,.058);
  q.y = q.y*(1.+.48*(1.-open))+.13*(1.-open);
  q.x /= .63+.37*open;
  q.y -= .043*exp(-abs(q.x)*2.4)+.01;
  let mass = field(q);
  if (mass < .004) {return vec4f(q,0.);}
  let micro = advect(p*2.5,.88*1.95,side);
  let breakup = dot(micro.gba-.52,vec3f(.34,.23,.16))+dot(b.gba-.53,vec3f(.26,.21,.12));
  let density = smoothstep(.013,.96,mass + (breakup + (fibrous.b-.54)*.14)*smoothstep(0.,.23,mass));
  return vec4f(q,density);
}

fn engineX(y: f32) -> f32 {
  let s = max(NOZZLE_Y-y,0.);
  return u.drift*s*s*.36;
}

// Direct optical depth plus two progressively wider multiple-scattering lobes.
fn transfer(tau: f32, mu: f32) -> f32 {
  let f = 1.43 - 1.28 * mu;
  let forward = .5 + .30 / (f*sqrt(f));
  return dot(exp(-tau*vec3f(1.,.32,.092)),vec3f(forward,.27,.094));
}

fn shade(q:vec3f, rho:f32, rd:vec3f) -> vec3f {
  let ly = clamp(q.y,.16,.45);
  let toE = vec3f(0.,ly,.073)-q;
  let r = max(.012,length(toE));
  let le = toE/r;
  let lk = normalize(vec3f(-.82,.74,.92));
  var tau = vec2f(.26*rho);
  for(var i=0; i<6; i++){
    let stepSize = .013 * exp2(f32(i)*.84);
    let v = vec2f(field(q+le*min(stepSize,r*.82)),field(q+lk*stepSize));
    tau += v * vec2f(min(stepSize,r*.22),stepSize)*39.;
  }
  let lit = transfer(tau.x,dot(rd,le));
  let sun = transfer(tau.y,dot(rd,lk));
  let ramp = smoothstep(.03,.67,q.y);
  let powder = .40 + .6*(1.-exp(-rho*3.));
  let hot = exp(-r*r*4.68);
  let engine = mix(vec3f(.07,.24,.83),vec3f(.83,1.13,1.64),hot);
  let under = vec3f(.15,.25,.73)*exp(-length(q.xy*vec2f(1.15,2.1)))*lit;
  let light = (engine*lit*(1.29/(.145+r*r*1.84)) + under)*u.throttle;
  let sky = vec3f(.16,.28,.54) * sun * (.044+.39*ramp);
  let ambient = vec3f(.003,.007,.022) * (.29+1.6*ramp) * (.32+.68*exp(-tau.y*.15));
  let ground = smoothstep(-.082,.33,q.y);
  return (ambient+(sky+light)*powder)*(.24+.76*ground);
}

// The two rings follow the bell positions in starship.py.
// In the volume the camera looks along +Z. glTF's camera faces the opposite way.
fn flame(p: vec3f) -> vec3f {
  let unit = u.rotation.z;
  let s = NOZZLE_Y - p.y;
  if (s < -.083*unit || s > .66) {return vec3f(0.);}
  let dist = s/unit;
  let expansion = smoothstep(.12,.47,unit);
  let turbulent = smoothstep(.09,2.85,dist*(1.+expansion*1.72));
  let uv = vec3f(p.x-engineX(p.y),-s,p.z)/unit;
  let turbulence = noise(uv*vec3f(.40,.17,.4)+vec3f(0.,u.time*1.68,0.));
  let streaks = noise(uv*vec3f(1.56,.33,1.56)+vec3f(0.,u.time*3.88,0.));
  let eddies = noise(uv*vec3f(4.21,.85,4.21)+vec3f(.1,u.time*6.24,0.));
  let offset = uv.xz + turbulent*((turbulence.gb-.55)*.243+(streaks.ba-.54)*.126+(eddies.ba-.55)*.086);
  let local = mat2x2f(u.rotation.x,-u.rotation.y,u.rotation.y,u.rotation.x)*offset;
  var radiance = vec3f(0.);
  let bells = array<vec2f,6>(${ports});
  if (dist < -.008 || dist > 7.42) {return radiance;}
  let progress = max(0.,dist);
  let fade = 1.-smoothstep(3.15,7.42,progress);
  for(var j=0;j<6;j++) {
    let r0 = select(.08,.137,j>=3);
    let band = exp(-progress*.69);
    let phase = progress/((4.73-expansion*1.53)*r0) + (streaks.g-.5)*.055 + .013*sin(${2*Math.PI*334/FLAME_PERIOD}*u.time);
    let wave = abs(fract(phase+(turbulence.y-.52)*.046+(eddies.g-.51)*.04)-.5)*2.;
    let width = r0 * (.87 + .21*(1.-wave)*band) + progress*.073;

    let coord = local-bells[j]*(1.-turbulent*.18);

    if (max(abs(coord.x),abs(coord.y)) > width*2.7) {continue;}
    let radial = max(0.,length(coord)/width + (streaks.g + eddies.b - 1.08)*turbulent*.46);
    let r2 = radial*radial;
    let shock = exp(-abs(radial-wave*.63)*7.4)*band;
    let core = exp(-r2*2.6);
    let stream = max(.14,.48+.96*streaks.r+.77*(eddies.b-.54)+.62*(turbulence.g-.52));
    let hot = mix(vec3f(.29,.49,1.34),vec3f(1.64,1.26,1.12),smoothstep(.02,1.1,progress*(1.+expansion)));
    let sheath = vec3f(.077,.062,.36)*exp(-r2*.87);
    radiance += (sheath + hot * (core*(.25 + .62*stream) + shock*.85))*fade
      * smoothstep(0.,.11,progress+.034)*(.81-.34*smoothstep(.14,2.1,progress))/width;
  }
  return radiance*u.throttle/unit*mix(1.04,.423,expansion);
}

fn aces(x: vec3f) -> vec3f {
  return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3f(0.0), vec3f(1.0));
}

// The plume changes slowly. Refresh a different subpixel lattice each frame.
@compute @workgroup_size(8,8)
fn main(@builtin(global_invocation_id) id: vec3u) {
  let stride = u32(u.tile);
  let phase = u32(u.phase);
  let pix = id.xy * stride + vec2u(phase % stride, phase / stride);
  if (any(pix >= vec2u(u.res))) { return; }
  let pos = vec2f(pix) + .5;
  let uv = pos.xy / u.res;
  let target3 = vec3f((uv.x - 0.5) * u.aspect, 1.0 - uv.y, 0.0);
  let ro = vec3f(0.0, 0.62, -3.6);
  let rd = normalize(target3 - ro);
  let jit = fract(52.9829189 * fract(dot(pos.xy, vec2f(0.06711056, 0.00583715))));

  var t = (u.lo.z - ro.z) / rd.z;
  let tEnd = (u.hi.z - ro.z) / rd.z;
  let tMid = -ro.z / rd.z;
  t += jit * 0.005;
  var T = 1.0;
  var col = vec3f(0.0);
  var midT = -1.0;
  for (var i = 0; i < 126; i++) {
    if (t > tEnd || T < 0.018) { break; }
    let p = ro + rd * t;
    if (midT < 0.0 && t >= tMid) { midT = T; }
    let sample = medium(p);
    let stepLength = select(.019,.008,sample.w>.001);
    if (sample.w > .001) {
      let a = 1. - exp(-sample.w*stepLength*61.);
      col += T * a * shade(sample.xyz,sample.w,rd);
      T *= 1.-a;
    }
    t += stepLength;
  }
  if (midT < 0.0) { midT = T; }
  let alpha = 1.0 - T * step(0.025, T);
  textureStore(cloud,pix,vec4f(col,alpha));
  textureStore(visibility,pix,vec4f(midT));
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  let pix = vec2u(pos.xy);
  let result = mix(textureLoad(previousCloud,pix,0),textureLoad(atmosphere,pix,0),u.blend);
  let col = result.rgb;
  let alpha = result.a;
  let midT = mix(textureLoad(previousFront,pix,0).r,textureLoad(foreground,pix,0).r,u.blend);
  let uv = pos.xy / u.res;
  let target3 = vec3f((uv.x - 0.5) * u.aspect, 1.0 - uv.y, 0.0);
  let ro = vec3f(0.0, 0.62, -3.6);
  let rd = normalize(target3 - ro);
  let tMid = -ro.z / rd.z;
  let jit = fract(52.9829189 * fract(dot(pos.xy, vec2f(0.06711056, 0.00583715))));

  let R = .76*u.rotation.z;
  let y = 1.0 - uv.y;
  var fire = vec3f(0.0);
  if (abs(target3.x - engineX(y)) < R * 1.62 && y < NOZZLE_Y + .09*R && y > .112 && midT > .01) {
    let dz = R * 3.6 / ${steps}.0;
    for (var i = 0; i < ${steps}; i++) {
      let z = -R * 1.8 + (f32(i) + .5 + (jit-.5)*.18) * dz;
      fire += flame(ro + rd * (tMid + z / rd.z)) * dz;
    }
  }
  fire *= mix(0.001, 1.0, midT) * smoothstep(.112,.22,y);

  let th = u.throttle;
  let s = NOZZLE_Y - y;
  let dx = target3.x - engineX(y);
  let along = smoothstep(-0.07, 0.05, s);
  let hot = exp(-abs(dx) / (R * .61)) * along;
  var glow = vec3f(0.018, 0.094, 0.41) * hot * .24;
  let ir = length(vec2f(dx*.48, y - .23));
  let boil = .65+.72*noise(vec3f(target3.x*1.7,y*3.+u.time*.84,u.time*.23)).r;
  glow += vec3f(.22,.40,.83) * exp(-ir * 9.8) * 1.26 * boil;
  glow += vec3f(.042,.20,.92) * exp(-length(vec2f(dx,s)) / R * 3.5)*.1;
  glow *= th * smoothstep(.06,.246,uv.y)*smoothstep(.12,.29,y)*(.075+.925*midT);
  let surf = col * (1. + (u.throttle-1.) * exp(-abs(dx)*3.)) / max(alpha, 1e-4);
  var outc = aces(surf * 1.02) * alpha;
  let emit = aces(fire + glow);
  outc = outc + emit * (1.0 - outc);
  outc = pow(max(outc, vec3f(0.0)), vec3f(1.0 / 2.2));
  var outa = max(alpha, max(outc.r, max(outc.g, outc.b)));

  outc = vec3f(min(outc.r, outc.b * 0.95), min(outc.g, outc.b), outc.b);

  let fade = smoothstep(0.773 + .134*(noise(target3*2.).r - .5), .999, uv.y);
  outc *= 1.0 - fade;
  outa = mix(outa, 1.0, fade);
  outc = clamp(outc + (jit - 0.5) / 255.0 * step(0.004, outa) * (1.0 - fade), vec3f(0.0), vec3f(outa));
  return vec4f(outc, outa);
}
`;

export async function createPlume(canvas, device, compressed, capture = false) {
  const context = canvas.getContext('webgpu');
  if (!context) throw new Error('WebGPU canvas context unavailable');
  const format = globalThis.navigator?.gpu?.getPreferredCanvasFormat?.() ?? 'bgra8unorm';
  context.configure({ device, format, alphaMode:'premultiplied',
    usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC });

  device.pushErrorScope('validation');
  const module = (code) => {
    const shader = device.createShaderModule({code});
    shader.getCompilationInfo().then(({messages}) => {
      for (const m of messages) if (m.type === 'error') console.error('WGSL line '+m.lineNum, m.message);
    });
    return shader;
  };
  const compute = (code) => device.createComputePipelineAsync({ layout: 'auto', compute: { module: module(code), entryPoint: 'main' } });
  const draw = (code, target) => {
    const m = module(code);
    return device.createRenderPipelineAsync({
      layout: 'auto',
      vertex: { module: m, entryPoint: 'vs' },
      fragment: { module: m, entryPoint: 'fs', targets: [{ format: target }] },
    });
  };
  const scene=sceneWGSL(capture ? 60 : 26);
  const [noisePipe, shapePipe, cloudPipe, firePipe] = await Promise.all([
    compute(noiseWGSL), compute(shapeWGSL), compute(scene), draw(scene, format),
  ]);

  const volume = (size, fmt) => device.createTexture({
    size, dimension: '3d', format: fmt,
    usage: GPUTextureUsage.STORAGE_BINDING | GPUTextureUsage.TEXTURE_BINDING,
  });
  const noiseTex = volume([NOISE_SIZE, NOISE_SIZE, NOISE_SIZE], 'rgba8unorm');
  const shapeTex = volume(SHAPE_SIZE, 'rgba8unorm');
  const stream = new Blob([compressed]).stream().pipeThrough(new DecompressionStream('gzip'));
  const voxels = await new Response(stream).arrayBuffer();
  const size = [240,224,176];
  const source = device.createTexture({size, dimension:'3d',format:'r8unorm',
    usage:GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST});
  device.queue.writeTexture({texture:source},voxels,{bytesPerRow:240,rowsPerImage:224},size);
  const uniforms = device.createBuffer({ size: 96, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
  const boxBuf = device.createBuffer({ size: 32, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
  const repeat = device.createSampler({ magFilter: 'linear', minFilter: 'linear', addressModeU: 'repeat', addressModeV: 'repeat', addressModeW: 'repeat' });
  const clamp = device.createSampler({ magFilter: 'linear', minFilter: 'linear' });

  const dispatch = (pipeline, entries, size) => {
    const enc = device.createCommandEncoder();
    const pass = enc.beginComputePass();
    pass.setPipeline(pipeline);
    pass.setBindGroup(0, device.createBindGroup({ layout: pipeline.getBindGroupLayout(0), entries }));
    pass.dispatchWorkgroups(...size.map((n) => Math.ceil(n / 4)));
    pass.end();
    device.queue.submit([enc.finish()]);
  };
  dispatch(noisePipe, [{ binding: 0, resource: noiseTex.createView() }], [NOISE_SIZE, NOISE_SIZE, NOISE_SIZE]);

  let bakedAspect = 0;
  const u = new Float32Array(24);
  const bake = (aspect) => {
    bakedAspect = aspect;
    const half = aspect / 2 + 0.25;
    u.set([-half, -0.1, -0.76, aspect], 8);
    u.set([half, 1.0, 0.56, 0], 12);
    device.queue.writeBuffer(boxBuf, 0, u, 8, 8);
    dispatch(shapePipe, [
      { binding: 0, resource: shapeTex.createView() },
      { binding: 1, resource: source.createView() },
      { binding: 2, resource: { buffer: boxBuf } },
      { binding: 3, resource: clamp },
    ], SHAPE_SIZE);
  };

  let banks=[], phase=-1, head=0, epoch=0;
  const release=()=>{ for (const bank of banks){bank.fog.destroy();bank.front.destroy()} };
  const resize = (width, height) => {
    release();
    const surface = format => device.createTexture({
      size: [width,height], format,
      usage: GPUTextureUsage.STORAGE_BINDING | GPUTextureUsage.TEXTURE_BINDING,
    });
    banks=Array.from({length:capture?1:3},()=>({fog:surface('rgba16float'),front:surface('rgba8unorm')}));
    phase=-1;
    head=0;
    const bind = (pipe, textures) => device.createBindGroup({
      layout: pipe.getBindGroupLayout(0),
      entries: [
        {binding: 0, resource: {buffer: uniforms}},
        {binding: 1, resource: noiseTex.createView()},
        {binding: 3, resource: repeat},
        ...textures,
      ],
    });
    for(const [i,bank] of banks.entries()){
      const prev=banks[(i+banks.length-1)%banks.length];
      bank.write=bind(cloudPipe,[
        {binding:2, resource:shapeTex.createView()},
        {binding:4, resource:clamp},
        {binding:5, resource:bank.fog.createView()},
        {binding:6, resource:bank.front.createView()},
      ]);
      const inputs=[
        {binding:7, resource:bank.fog.createView()},
        {binding:8, resource:bank.front.createView()},
      ];
      const history=old=>bind(firePipe,[
        ...inputs,
        {binding:9, resource:old.fog.createView()},
        {binding:10, resource:old.front.createView()},
      ]);
      bank.show=history(prev);
      bank.still=history(bank);
    }
  };

  bake(canvas.width / canvas.height || 4.17);
  resize(canvas.width, canvas.height);
  const error = await device.popErrorScope();
  if (error) throw new Error(`plume: ${error.message}`);
  await device.queue.onSubmittedWorkDone();

  let destroyed = false;
  const pass = (enc, view, pipeline, bind) => {
    const p = enc.beginRenderPass({ colorAttachments: [{ view, loadOp: 'clear', storeOp: 'store', clearValue: [0, 0, 0, 0] }] });
    p.setPipeline(pipeline);
    p.setBindGroup(0, bind);
    p.draw(3);
    p.end();
  };

  return {
    render(timeSeconds, throttle = 1, drift = 0, yaw = 0, unit = 0, spread = 1, cloudTime = timeSeconds) {
      if (destroyed || !canvas.width || !canvas.height) return;
      const aspect = canvas.width / canvas.height;
      if (Math.abs(aspect / bakedAspect - 1) > 0.03) bake(aspect);
      const {width:w, height:h} = canvas;
      if (banks[0].fog.width!==w || banks[0].fog.height!==h) resize(w,h);
      // Complete one volume at a single time before displaying it. Otherwise
      // outward motion separates the pixels of adjacent interleaved passes.
      const first=phase<0 || capture;
      const tile=first?1:w*h>190000?3:2;
      if (phase<=0 || capture) epoch=cloudTime % FLOW_PERIOD;
      const count=tile*tile;
      const index=Math.max(0,phase);
      const write=first?0:(head+1)%banks.length;
      const read=first?banks[0]:banks[head];
      const blend=first?1:(index+1)/count;
      const cloudBind=banks[write].write;
      const fireBind=first||!read.ready?read.still:read.show;
      u.set([w,h,aspect,timeSeconds % FLAME_PERIOD,Math.max(0,Math.min(1.5,throttle)),Math.max(-1,Math.min(1,drift)),tile,index]);
      u.set([Math.cos(yaw),Math.sin(yaw),unit||aspect*(9/52)/4.2,spread,epoch,blend],16);
      phase=(index+1)%count;
      if(phase===0){
        head=write;
        banks[head].ready=!first;
      }
      device.queue.writeBuffer(uniforms, 0, u);
      const enc = device.createCommandEncoder();
      const march = enc.beginComputePass();
      march.setPipeline(cloudPipe);
      march.setBindGroup(0, cloudBind);
      march.dispatchWorkgroups(Math.ceil(w/(8*tile)), Math.ceil(h/(8*tile)));
      march.end();
      pass(enc, context.getCurrentTexture().createView(), firePipe, fireBind);
      device.queue.submit([enc.finish()]);
    },
    get noise(){ return noiseTex; },
    destroy() {
      if (destroyed) return;
      destroyed = true;
      release();
      for (const r of [noiseTex, shapeTex, uniforms, boxBuf, source]) r?.destroy();
      context.unconfigure?.();
    },
  };
}

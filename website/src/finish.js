import { MeshStandardNodeMaterial } from 'three/webgpu'
import { materialColor, mx_noise_float, positionLocal, vec3 } from 'three/tsl'
// Subtle frost streaks and grain remain fixed to the tank as the viewer orbits.
export function detail(part) {
  if (!part.isMesh) return
  const m = part.material
  if (m.name === 'Chamber' || m.name === 'Exit plane') {
    m.emissiveIntensity = 0
    m.color.set(m.name === 'Chamber' ? 0x08090d : 0x9fa7b2)
  }
  if (!m.name.startsWith('Stainless')) return
  const {name,color,roughness,metalness,side,vertexColors}=m
  const finish = new MeshStandardNodeMaterial({name,color,roughness,metalness,side,vertexColors})
  const frost = mx_noise_float(positionLocal.mul(vec3(1.8,18,1.8)),.088,.98)
  const grain = mx_noise_float(positionLocal.mul(44),.048)
  finish.colorNode = materialColor.mul(frost.add(grain))
  finish.roughnessNode = grain.mul(.65).add(roughness)
  part.material=finish
}

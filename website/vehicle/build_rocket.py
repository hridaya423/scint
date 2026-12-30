"""Scint Starship miniature. The camera looks along Blender's Y axis. All dimensions are artistic."""
import math
import re
import random
from math import cos, pi, sin, radians
from pathlib import Path

import bmesh
import bpy
from mathutils import Matrix, Vector

OUT = Path(__file__).resolve().parent
SEG = 144
HEIGHT = 52.0

HARE = (
    "M6 0h7v1h3v1h3v1h2v1h3v1h1v1h1v2h-1v1h-3v1h6v1h-7v1h2v1h-3v-1h-2v-1h-2v-1h-5v1h-1v1H8v1H6v1H5v1H3"
    "v-1h1v-1h2v-1H4v1H2v1H0v-1h2v-1h1v-1h3V9h1V8h1V7h5v1h5V7h1V6h-9V5H7V4h6v1h7V4h-4V3h-3V2H8V1H6Z"
    "M22 6v1h1V6ZM5 6h2v2H5Z"
)


def srgb(hexcode):
    def lin(c):
        return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4

    return tuple(lin(int(hexcode[i : i + 2], 16) / 255) for i in (0, 2, 4)) + (1.0,)


def material(name, color, metallic, rough, emit=None, strength=0.0):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = srgb(color)
    b.inputs["Metallic"].default_value = metallic
    b.inputs["Roughness"].default_value = rough
    if emit:
        b.inputs["Emission Color"].default_value = srgb(emit)
        b.inputs["Emission Strength"].default_value = strength
    return m


bpy.ops.wm.read_factory_settings(use_empty=True)
scene = bpy.context.scene

STEEL = [material("Stainless %d" % i,c,.83,.243+.017*i) for i,c in enumerate(("d0d4d9","c1c6ce","dadee3","c9cbd0"))]
BRIGHT = material("Polished bead", "e7edf3", .92, .2)
METAL = material("Forged alloy", "9299a2", .78, .35)
CARBON = material("Carbon", "10131a", .13, .66)
TILES = [material("Ceramic %d" % i,c,.13,.67) for i,c in enumerate(("1e2026","181b20","1d1e22"))]
SOOT = material("Shadow", "050711", .12, .64)
DARK = material("Burnished", "393e45", .8, .32)
WHITE = material("Hare", "e4efff", .08, .49)
LIP = material("Exit plane", "7394c7", .78, .34, "185fff", 1.4)
THROAT = material("Chamber", "111944", .4, .55, "499dff", 4)
PARTS = []



def add(name, verts, faces, mats, smooth=True):
    """mats: one material, or one per face."""
    mats = mats if isinstance(mats, list) else [mats] * len(faces)
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(verts, [], faces)
    slots = []
    for m in mats:
        if m not in slots:
            slots.append(m)
            mesh.materials.append(m)
    for poly, m in zip(mesh.polygons, mats):
        poly.material_index = slots.index(m)
        poly.use_smooth = smooth
    bm = bmesh.new()
    bm.from_mesh(mesh)
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bm.to_mesh(mesh)
    bm.free()
    if smooth:
        mesh.set_sharp_from_angle(angle=radians(32))
    obj = bpy.data.objects.new(name, mesh)
    scene.collection.objects.link(obj)
    PARTS.append(obj)
    return obj


def lathe(name, profile, mat, seg=SEG, at=(0, 0), pick=None):
    """profile: (z, r) bottom to top. mat applies to every face unless pick(row, col) overrides."""
    verts, faces, mats = [], [], []
    for z, r in profile:
        for s in range(seg):
            a = 2 * pi * s / seg - pi / 2
            verts.append((at[0] + r * cos(a), at[1] + r * sin(a), z))
    for i in range(len(profile) - 1):
        for s in range(seg):
            t = (s + 1) % seg
            faces.append((i * seg + s, i * seg + t, (i + 1) * seg + t, (i + 1) * seg + s))
            mats.append((pick(i, s) if pick else None) or mat)
    return add(name, verts, faces, mats)


def band(name, z0, z1, r, mat, lip=0.009, seg=SEG, at=(0, 0)):
    c = min(0.012, (z1 - z0) / 3)
    return lathe(name, [(z0, r - 0.004), (z0 + c, r + lip), (z1 - c, r + lip), (z1, r - 0.004)], mat, seg, at)


def hare_cells():
    polys, poly, x, y = [], [], 0.0, 0.0
    for cmd, arg in re.findall(r"([MhvHVZ])([^MhvHVZ]*)", HARE):
        nums = [float(v) for v in re.findall(r"-?\d+", arg)]
        if cmd == "Z":
            polys.append(poly)
            poly = []
            continue
        if cmd == "M":
            x, y = nums
        elif cmd == "h":
            x += nums[0]
        elif cmd == "v":
            y += nums[0]
        elif cmd == "H":
            x = nums[0]
        elif cmd == "V":
            y = nums[0]
        poly.append((x, y))

    def inside(px, py):
        hit = False
        for p in polys:
            for (x0, y0), (x1, y1) in zip(p, p[1:] + p[:1]):
                if x0 == x1 and x0 > px and min(y0, y1) < py < max(y0, y1):
                    hit = not hit
        return hit

    return [(i, j) for j in range(15) for i in range(32) if inside(i + 0.5, j + 0.5)]


def decal(cells, z_mid, r, width):
    xs = [i for i, _ in cells]
    ys = [j for _, j in cells]
    cols, rows = max(xs) - min(xs) + 1, max(ys) - min(ys) + 1
    px = width / cols
    verts, faces = [], []
    for i, j in cells:
        u0 = (i - min(xs) - cols / 2) * px
        v0 = z_mid + (rows / 2 - (j - min(ys))) * px
        b = len(verts)
        for u, v in ((u0, v0 - px), (u0 + px, v0 - px), (u0 + px, v0), (u0, v0)):
            a = u / r - pi / 2
            verts.append((r * cos(a), r * sin(a), v))
        faces.append((b, b + 1, b + 2, b + 3))
    hare = add("hare_decal", verts, faces, WHITE)
    bm = bmesh.new()
    bm.from_mesh(hare.data)
    bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-5)
    bm.normal_update()
    for f in bm.faces:
        c = f.calc_center_median()
        if f.normal.x * c.x + f.normal.y * c.y < 0:
            f.normal_flip()
    bm.to_mesh(hare.data)
    bm.free()
    return width, rows * px


rng = random.Random(109)
def tube(name, path, radius, mat, sides=8):
    pts = list(map(Vector, path))
    vs, fs = [], []
    for i, p in enumerate(pts):
        d = (pts[min(i+1,len(pts)-1)]-pts[max(i-1,0)]).normalized()
        u = d.orthogonal().normalized() if not i else (u - d*u.dot(d)).normalized()
        v = d.cross(u)
        for j in range(sides):
            a = 2*pi*j/sides
            vs.append(p + radius*(u*cos(a)+v*sin(a)))
            k = i*sides+j
            l = i*sides+(j+1)%sides
            if i:
                fs.append((k-sides,l-sides,l,k))
    fs.extend([tuple(reversed(range(sides))),tuple(range(len(vs)-sides,len(vs)))])
    add(name,vs,fs,mat)


def panel(x, a, r, z, w, h, depth, mat, name="service cover"):
    angle = radians(a)
    vs = []
    for d, t in ((-.004,0),(depth*.8,0),(depth,min(w,h,.025)*.1)):
        for i,j in ((-1,-1),(1,-1),(1,1),(-1,1)):
            q = angle + i*(w/2-t)/r
            vs.append((x+(r+d)*sin(q),-(r+d)*cos(q),z+j*(h/2-t)))
    faces = [(i+k,(i+1)%4+k,(i+1)%4+k+4,i+k+4) for k in (0,4) for i in range(4)]
    add(name,vs,faces+[(8,9,10,11)],mat,False)


def shield(k):
    return k<32 or k>=112


def shell(bottom,top):
    n = round((top-bottom)/1.8)
    for i in range(n):
        z = bottom+(top-bottom)*i/n
        h = (top-bottom)/n
        ring = rng.choice(STEEL)
        seam = 4.5 + rng.uniform(-.008,.008)
        profile = [(z,4.484),(z+.035,4.499),(z+.17,seam),(z+h*.72,4.501),(z+h-.042,4.5),(z+h,4.484)]
        lathe('Rolled courses',profile,ring,pick=lambda j,k: CARBON if shield(k) else METAL if j==0 else None)
    for i in range(8):
        a = i*45+15
        if 80<a<280:
            panel(0,a,4.505,(top+bottom)/2,.031,top-bottom,.012,METAL)

shell(72,106)
ogive=[(106,4.5),(108,4.49),(110,4.43),(112,4.27),(114,3.99),(116,3.57),(118,2.98),
       (119,2.61),(120,2.16),(121,1.65),(122,1.01),(122.75,.46),(122.92,.26),(123,0.001)]
lathe('Nose',ogive,STEEL[0],pick=lambda j,k: CARBON if shield(k) or j>=10 else None)
def radius(z):
    if z<106:
        return 4.5
    for (za,ra),(zb,rb) in zip(ogive,ogive[1:]):
        if za<=z<=zb:
            return ra+(rb-ra)*(z-za)/(zb-za)
    return 0

decal(hare_cells(),102,4.577,6.5)

vs,fs,ms=[],[],[]
for row in range(199):
    z=72.155+row*.25
    r=radius(z)+.043
    w=.29/r
    for i in range(round(radians(80)/w*2)):
        a=(i+.36+.5*(row%2))*w-radians(80)
        j=len(vs)
        for k in range(6):
            phi=(k+.5)*pi/3
            theta=a+cos(phi)*.163/r
            h=z+.163*sin(phi)
            rr=radius(h)+.043
            vs.append((rr*sin(theta),-rr*cos(theta),h))
        fs.append(tuple(range(j,j+6)))
        ms.append(rng.choice(TILES))
add('Tile field',vs,fs,ms,False)

def wing(sign,outline,depth,off,mat,name):
    n=len(outline)
    mid=sum(x for x,z in outline)/n
    cz=sum(z for x,z in outline)/n
    vs=[]
    for y,f in [(-1,.93),(-.6,1),(.6,1),(1,.93)]:
        for x,z in outline:
            vs.append((sign*(mid+(x-mid)*f),off+depth*y*.5+.09*(x-mid),cz+(z-cz)*f))
    fs=[tuple(range(n)),tuple(reversed(range(3*n,4*n)))]
    ms=[TILES[0],mat]
    for k in [0,n,2*n]:
        for i in range(n):
            j=(i+1)%n
            fs.append((k+i,k+j,k+j+n,k+i+n))
            ms.append(METAL if k==n else DARK)
    add(name,vs,fs,ms,False)

for sign in (-1,1):
    wing(sign,[(4.1,72.1),(7.54,73.7),(7.54,80.2),(4.47,91.5),(4.16,91.5)],.72,0,STEEL[1],"Aft flap")
    wing(sign,[(3.85,109.3),(7.14,110.25),(7.14,112.21),(2.69,118.94),(2.45,118.94)],.58,-.51,STEEL[2],"Forward flap")
    tube("Flap fairing",[(sign*4.41,-.45,72.3),(sign*4.68,-.57,73.5),(sign*4.68,-.57,89.95),(sign*4.35,-.51,92.52)],.332,TILES[1],20)
    tube("Canard hinge",[(sign*x,-.68,z) for z,x in ogive[2:8]],.26,TILES[1],16)
    for z in (74,89,110.5,115):
        x=4.7 if z<95 else 4.32 if z<114 else 3.76
        tube("Joint",[(sign*x,-.62,z),(sign*x,-.62,z+.32)],.36,DARK,16)
    for i in range(1,9):
        z=73.6+1.8*i
        x=min(7.36,4.54+.265*(90.6-z))
        if x>5.05:
            tube("Flap seam",[(sign*5,-.51,z),(sign*x,-.51+.09*(x-5),z)],.024,DARK)
    tube('Leading edge',[(sign*7.43,-.09,80.17),(sign*4.57,-.45,90.85)],.092,METAL)
    tube('Leading edge',[(sign*7.04,-.62,112.1),(sign*2.69,-1,118.8)],.092,METAL)

lathe("Engine bay",[(71.91,.001),(71.91,4.47),(72.16,4.51)],SOOT)
band("Skirt edge",71.98,72.07,4.51,DARK,.035)
band("Skirt lip",71.94,72.0,4.5,METAL,.035)

for distance,scale,phase in [(1.02,.73,pi/3),(2.89,1.24,0)]:
    for i in range(3):
        a=2*pi*i/3+phase
        p=(distance*sin(a),-distance*cos(a))
        r=scale
        lathe("Bell",[(71,r),(71.08,r*.994),(71.4,r*.91),(71.78,r*.74),(72.05,r*.5)],DARK,48,p)
        lathe("Exit",[(71.16,.001),(71.12,r*.78),(71,r*.94),(71,r)],THROAT,48,p)
        for z,w,m in [(0,1,LIP),(.066,1,BRIGHT),(.24,.963,METAL),(.46,.899,METAL),(.79,.747,BRIGHT)]:
            band("Rib",71+z,71+z+.035,w*r,m,.019,48,p)
        for j in range(24):
            u=2*pi*j/24
            tube("Bell seam",[(p[0]+w*r*sin(u),p[1]-w*r*cos(u),71+z) for w,z in [(1,.09),(.92,.4),(.755,.78),(.53,1.)]],.015,METAL,4)

bpy.ops.object.select_all(action="DESELECT")
for o in PARTS:
    o.select_set(True)
bpy.context.view_layer.objects.active = PARTS[0]
bpy.ops.object.join()
rocket = bpy.context.view_layer.objects.active
rocket.name = rocket.data.name = "Starship"
rocket.data.transform(Matrix.Translation((0,0,-71)))
assert abs(rocket.dimensions.z-HEIGHT)<.02
rocket.data.calc_loop_triangles()
bpy.ops.export_scene.gltf(
    filepath=str(OUT / "rocket.glb"), export_format="GLB", use_selection=True, export_yup=True,
    export_apply=True, export_texcoords=False, export_cameras=False, export_lights=False,
    export_animations=False,
)

bpy.context.preferences.filepaths.save_version = 0
bpy.ops.wm.save_as_mainfile(filepath=str(OUT / "rocket.blend"), compress=True)
print("Film model",rocket.dimensions[:],len(rocket.data.loop_triangles))

"""Builds the 3D models of the web page.

blender -b --factory-startup -P assets/build.py
Writes assets/scene.blend (to edit) and crates/server/src/scene.glb (used by the page).
Each vertex color holds how much light reaches that point (baked ambient occlusion).
"""
import bpy, math, os
import numpy as np
from mathutils import Vector

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "crates", "server", "src", "scene.glb")
bpy.ops.wm.read_factory_settings(use_empty=True)
scene = bpy.context.scene
TAU = math.tau


def material(name, color, metal, rough):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    p = next(n for n in m.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    p.inputs["Base Color"].default_value = (*color, 1)
    p.inputs["Metallic"].default_value = metal
    p.inputs["Roughness"].default_value = rough
    return m


BRONZE = material("bronze", (0.42, 0.27, 0.15), 1, 0.34)
GOLD = material("gold", (0.80, 0.58, 0.33), 1, 0.26)
STONE = material("stone", (0.62, 0.60, 0.57), 0, 0.55)
DARK = material("dark", (0.055, 0.055, 0.062), 0, 0.38)
LIGHT = material("light", (0.80, 0.78, 0.75), 0, 0.35)
FLOOR = material("floor", (0.05, 0.05, 0.055), 0, 0.5)


def obj(name, parts, mat, sharp=40):
    """Joins (vertices, faces) parts into one object."""
    vs, fs = [], []
    for v, f in parts:
        n = len(vs)
        vs += [tuple(p) for p in v]
        fs += [tuple(i + n for i in q) for q in f]
    me = bpy.data.meshes.new(name)
    me.from_pydata(vs, [], fs)
    me.validate()
    me.materials.append(mat)
    o = bpy.data.objects.new(name, me)
    scene.collection.objects.link(o)
    bpy.context.view_layer.objects.active = o
    bpy.ops.object.select_all(action="DESELECT")
    o.select_set(True)
    bpy.ops.object.mode_set(mode="EDIT")
    bpy.ops.mesh.select_all(action="SELECT")
    bpy.ops.mesh.normals_make_consistent(inside=False)
    bpy.ops.object.mode_set(mode="OBJECT")
    bpy.ops.object.shade_smooth_by_angle(angle=math.radians(sharp))
    return o


def lathe(profile, n=96):
    """Turns (radius, height) points around the vertical axis."""
    v, f, rows = [], [], []
    for r, z in profile:
        if r < 1e-5:
            rows.append([len(v)] * n)
            v.append((0, 0, z))
        else:
            rows.append(list(range(len(v), len(v) + n)))
            v += [(r * math.cos(TAU * i / n), r * math.sin(TAU * i / n), z) for i in range(n)]
    for a, b in zip(rows, rows[1:]):
        for i in range(n):
            q = list(dict.fromkeys((a[i], a[(i + 1) % n], b[(i + 1) % n], b[i])))
            if len(q) > 2:
                f.append(q)
    return v, f


def tube(points, radius, sides=10, closed=False):
    """Sweeps a circle along points; radius is a number or one per point."""
    p = [Vector(q) for q in points]
    n = len(p)
    rad = radius if hasattr(radius, "__len__") else [radius] * n
    v, f, normal = [], [], None
    for i in range(n):
        a, b = (p[i - 1], p[(i + 1) % n]) if closed else (p[max(i - 1, 0)], p[min(i + 1, n - 1)])
        t = (b - a).normalized()
        if normal is None:
            normal = t.orthogonal().normalized()
        normal = (normal - t * normal.dot(t)).normalized()
        side = t.cross(normal)
        v += [p[i] + (normal * math.cos(TAU * k / sides) + side * math.sin(TAU * k / sides)) * rad[i] for k in range(sides)]
    for i in range(n if closed else n - 1):
        j = (i + 1) % n
        for k in range(sides):
            l = (k + 1) % sides
            f.append((i * sides + k, i * sides + l, j * sides + l, j * sides + k))
    if not closed:
        f += [tuple(range(sides)), tuple(range((n - 1) * sides, n * sides))]
    return v, f


def ring(r, thick, z=0, n=72, sides=12, plane="xy", at=(0, 0, 0), turn=0.0):
    pts = []
    for i in range(n):
        c, s = r * math.cos(TAU * i / n), r * math.sin(TAU * i / n)
        q = Vector((c, s, z)) if plane == "xy" else Vector((0, c, s + z))
        q.rotate(__import__("mathutils").Euler((0, 0, turn)))
        pts.append(q + Vector(at))
    return tube(pts, thick, sides, closed=True)


def box(size, at=(0, 0, 0), bevel=0.02, steps=3):
    """A box with rounded edges."""
    import bmesh
    bm = bmesh.new()
    bmesh.ops.create_cube(bm, size=1)
    for v in bm.verts:
        v.co = Vector(v.co[i] * size[i] for i in range(3))
    bmesh.ops.bevel(bm, geom=list(bm.edges), offset=bevel, segments=steps, profile=0.5, affect="EDGES", clamp_overlap=True)
    bm.verts.index_update()
    r = [v.co + Vector(at) for v in bm.verts], [[v.index for v in f.verts] for f in bm.faces]
    bm.free()
    return r


def ball(r, at, n=10, m=6):
    v, f = lathe([(r * math.sin(math.pi * i / m), -r * math.cos(math.pi * i / m)) for i in range(m + 1)], n)
    return [Vector(p) + Vector(at) for p in v], f


def smooth(points, n):
    """Catmull-Rom curve through the points."""
    p = [np.array(q, float) for q in points]
    p = [2 * p[0] - p[1], *p, 2 * p[-1] - p[-2]]
    out = []
    for s in np.linspace(0, len(p) - 3 - 1e-6, n):
        i, t = int(s), s - int(s)
        a, b, c, d = p[i:i + 4]
        out.append(tuple(0.5 * (2 * b + (c - a) * t + (2 * a - 5 * b + 4 * c - d) * t**2 + (3 * b - a - 3 * c + d) * t**3)))
    return out


# --- the omphalos: a beehive-shaped stone under a net, on the tripod of Delphi
BASE, TALL, WIDE = 1.2, 1.42, 0.64


def egg(u, lift=0.0):
    """Radius and height at u, from the base (0) to the top (1)."""
    t = math.sin(u * math.pi / 2)
    r = WIDE * math.sqrt(max(0, 1 - t**2.5)) * (0.92 + 0.08 * min(1, t * 4))
    return r + lift * math.cos(u * math.pi / 2) ** 0.3, BASE + TALL * t + lift * u


stone = obj("stone", [lathe([egg(i / 72) for i in range(72)] + [(0, BASE + TALL)], 96)], STONE, 80)

LINES, TWIST, END = 12, 2.0, 0.93
net = []
for way in (1, -1):
    for k in range(LINES):
        pts = []
        for i in range(73):
            u = END * i / 72
            # over and under at each crossing
            over = 0.011 * way * math.cos(u * TWIST * LINES + math.pi * k)
            r, z = egg(u, 0.016 + over)
            a = TAU * k / LINES + way * TWIST * u
            pts.append((r * math.cos(a), r * math.sin(a), z))
        net.append(tube(pts, [0.0175 * (1 - 0.35 * i / 72) for i in range(73)], 12))
r, z = egg(END, 0.02)
net += [ring(r, 0.028, z), ball(0.075, (0, 0, BASE + TALL + 0.05), 32, 20), ring(egg(0.015)[0] + 0.02, 0.03, BASE + 0.05, 96)]
net = obj("net", net, GOLD, 60)

bowl = [(0, 0.90), (0.2, 0.905), (0.45, 0.95), (0.7, 1.05), (0.86, 1.18), (0.93, 1.32), (0.99, 1.345), (1.005, 1.37), (0.99, 1.395),
        (0.92, 1.40), (0.885, 1.37), (0.83, 1.27), (0.72, 1.20), (0.5, 1.17), (0, 1.16)]
bowl = smooth(bowl, 80)
bowl[0], bowl[-1] = (0, bowl[0][1]), (0, bowl[-1][1])
parts = [lathe(bowl, 120)]
for k in range(3):
    a = TAU * k / 3 + math.pi / 6
    turn = lambda r, z: (r * math.cos(a), r * math.sin(a), z)
    leg = smooth([(0.93, 1.33), (0.985, 1.12), (0.97, 0.8), (0.99, 0.45), (1.08, 0.16), (1.17, 0.06)], 44)
    parts.append(tube([turn(*q) for q in leg], [0.058 - 0.022 * math.sin(math.pi * i / 43) + 0.03 * max(0, i / 43 - 0.8) * 5 * 0.6 for i in range(44)], 16))
    parts.append(ball(0.085, turn(1.19, 0.07), 20, 12))
    parts += [ring(0.075, 0.018, 0, 40, 10, at=turn(0.965, 0.8), plane="xy")]
    # the upright ring handles of the old tripods
    parts.append(ring(0.17, 0.026, 0.17, 56, 12, plane="yz", at=turn(0.965, 1.40), turn=a))
    parts.append(ball(0.036, turn(0.965, 1.765), 16, 10))
parts += [ring(0.955, 0.022, 0.50, 120), ring(0.52, 0.016, 0.50, 90)]
for k in range(6):
    a = TAU * k / 6 + math.pi / 6
    parts.append(tube([(0.52 * math.cos(a), 0.52 * math.sin(a), 0.5), (0.955 * math.cos(a), 0.955 * math.sin(a), 0.5)], 0.014, 8))
# studs under the rim
for k in range(48):
    a = TAU * k / 48
    parts.append(ball(0.017, (0.925 * math.cos(a), 0.925 * math.sin(a), 1.285), 8, 6))
tripod = obj("tripod", parts, BRONZE, 45)

floor = obj("floor", [lathe([(0, 0)] + [(0.06 * i, 0) for i in range(1, 56)], 72)], FLOOR)

# --- one token of an answer
block = obj("block", [box((1, 1, 1), bevel=0.14, steps=4)], LIGHT, 60)

# --- answers side by side: four tracks
tray = [box((3.0, 1.86, 0.12), (0, 0, -0.06), 0.03)]
tray += [box((3.0, 0.06, 0.16), (0, (i - 2) * 0.45, 0.04), 0.02) for i in range(5)]
tray = obj("tray", tray, DARK, 50)

# --- follow-ups: a tablet with lines of writing
slab = [box((1.9, 1.3, 0.15), bevel=0.045, steps=4)]
slab += [box((w, 0.05, 0.02), (-0.72 + w / 2, 0.38 - 0.19 * i, 0.08), 0.008, 2) for i, w in enumerate((1.4, 1.1, 1.34, 0.9, 0.5))]
slab = obj("slab", slab, LIGHT, 50)

# --- a key for each person
key = [ring(0.40, 0.075, 0, 90, 18, at=(0, 0, 0.95)), ring(0.24, 0.022, 0, 72, 16, at=(0, 0, 0.95))]
key = [([Vector((p[0], (p[2] - 0.95), p[1] + 0.95)) for p in v], f) for v, f in key]
key += [tube([(0.24 * math.cos(TAU * k / 6), 0, 0.95 + 0.24 * math.sin(TAU * k / 6)), (0.4 * math.cos(TAU * k / 6), 0, 0.95 + 0.4 * math.sin(TAU * k / 6))], 0.022, 16) for k in range(6)]
key += [ball(0.075, (0, 0, 0.95), 24, 14)]
key += [tube([(0.24 * math.cos(a), 0, 0.95 + 0.24 * math.sin(a)), (0, 0, 0.95)], 0.016, 16) for a in (TAU / 4, TAU * 7 / 12, TAU * 11 / 12)]
key += [lathe(smooth([(0, 0.52), (0.09, 0.52), (0.135, 0.47), (0.09, 0.42), (0.075, 0.36), (0.075, 0.2), (0.075, -0.6), (0.075, -0.72), (0.11, -0.76), (0.11, -0.82), (0.07, -0.86), (0.07, -1.08), (0, -1.1)], 90), 36)]
key += [ring(0.082, 0.024, z, 48, 16) for z in (0.3, 0.24, -0.2)]
key += [box((0.36, 0.09, 0.10), (0.24, 0, -0.42), 0.015), box((0.28, 0.09, 0.10), (0.20, 0, -0.56), 0.015), box((0.40, 0.09, 0.12), (0.26, 0, -0.70), 0.015),
        box((0.07, 0.09, 0.16), (0.40, 0, -0.47), 0.012), box((0.07, 0.09, 0.14), (0.43, 0, -0.66), 0.012)]
key = obj("key", key, GOLD, 45)

# --- logs without conversations: a scroll that stays rolled up, and its seal
turns, n, half = 4.2, 260, 1.05
cross = [((0.13 + 0.27 * i / n) * math.cos(TAU * turns * i / n), (0.13 + 0.27 * i / n) * math.sin(TAU * turns * i / n)) for i in range(n + 1)]
cross += [(x * (1 - 0.026 / math.hypot(x, y)), y * (1 - 0.026 / math.hypot(x, y))) for x, y in reversed(cross)]
m, v, f = len(cross), [], []
for x in np.linspace(-half, half, 9):
    v += [(x, a, b) for a, b in cross]
for j in range(8):
    f += [(j * m + i, j * m + (i + 1) % m, (j + 1) * m + (i + 1) % m, (j + 1) * m + i) for i in range(m)]
for j in (0, 8):
    f += [(j * m + i, j * m + i + 1, j * m + m - 2 - i, j * m + m - 1 - i) for i in range(n)]
paper = obj("scroll", [(v, f)], STONE, 50)
band = []
for x in (-0.09, 0.09):
    band.append(([Vector((p[2] + x, p[0], p[1])) for p in ring(0.415, 0.022, 0, 96, 16)[0]], ring(0.415, 0.022, 0, 96, 16)[1]))
disc = lathe(smooth([(0, 0.05), (0.12, 0.05), (0.15, 0.07), (0.18, 0.09), (0.215, 0.07), (0.225, 0.03), (0.21, -0.02), (0, -0.02)], 50), 60)
band.append(([Vector((p[0], -0.43 - p[2], p[1])) for p in disc[0]], disc[1]))
# the P of the logo, raised on the seal
band += [box((0.034, 0.03, 0.17), (-0.045, -0.487, 0), 0.008)]
arc = [(-0.045, -0.487, 0.078), (0.0, -0.487, 0.078), (0.042, -0.487, 0.062), (0.055, -0.487, 0.035), (0.042, -0.487, 0.008), (0.0, -0.487, -0.008), (-0.045, -0.487, -0.008)]
band.append(tube(smooth(arc, 30), 0.016, 8))
band = obj("seal", band, GOLD, 45)

# --- light that reaches each point
scene.render.engine = "CYCLES"
scene.cycles.device = "CPU"
scene.cycles.samples = 96
scene.world = bpy.data.worlds.new("w")
scene.render.threads_mode, scene.render.threads = "FIXED", 8
groups = [[stone, net, tripod, floor], [block], [tray], [slab], [key], [paper, band]]
every = [o for g in groups for o in g]
for g, reach in zip(groups, (0.9, 0.3, 0.3, 0.12, 0.5, 0.5)):
    scene.world.light_settings.distance = reach
    for o in every:
        o.hide_render = o not in g
    for o in g:
        me = o.data
        c = me.color_attributes.new("bake", "FLOAT_COLOR", "CORNER")
        me.color_attributes.active_color = c
        bpy.ops.object.select_all(action="DESELECT")
        o.select_set(True)
        bpy.context.view_layer.objects.active = o
        bpy.ops.object.bake(type="AO", target="VERTEX_COLORS")
        # one value per vertex, so the vertices stay shared
        raw = np.empty(len(me.loops) * 4, np.float32)
        me.color_attributes["bake"].data.foreach_get("color", raw)
        idx = np.empty(len(me.loops), np.int32)
        me.loops.foreach_get("vertex_index", idx)
        total = np.bincount(idx, raw[::4], len(me.vertices)) / np.maximum(1, np.bincount(idx, minlength=len(me.vertices)))
        me.color_attributes.remove(me.color_attributes["bake"])
        light = me.color_attributes.new("light", "BYTE_COLOR", "POINT")
        light.data.foreach_set("color", np.repeat(total, 4).astype(np.float32))
        me.color_attributes.active_color = light
        print(f"{o.name}: {len(me.vertices)} vertices, light {total.min():.2f} to {total.max():.2f}")

for o in every:
    o.hide_render = False
bpy.ops.export_scene.gltf(filepath=OUT, export_format="GLB", export_texcoords=False, export_vertex_color="ACTIVE", export_animations=False, export_yup=True)
for i, g in enumerate(groups):
    for o in g:
        o.location.x = 4 * i
bpy.ops.wm.save_as_mainfile(filepath=os.path.join(HERE, "scene.blend"), compress=True)
print("GLB", os.path.getsize(OUT))

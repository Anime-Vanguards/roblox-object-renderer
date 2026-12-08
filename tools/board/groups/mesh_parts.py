"""MeshParts and unions made at run time: EditableMesh shapes (flat and smooth normals, open and one-sided meshes,
thin slivers, RenderFidelity, DoubleSided) and GeometryService unions, intersections and subtractions (UsePartColor,
SmoothingAngle)."""

import math

from kit import camera, case, cf, c3, e, floor, rng, v3

TITLE = "Mesh parts and unions"
ORDER = 12

CLOSE = camera((3.2, 3.0, 4.2), (0, 1.5, 0), 50)


def pairs(**props):
	return [[k, v] for k, v in props.items()]


def tetra():
	return {"verts": [[0, 1, 0], [-1, -1, -1], [1, -1, -1], [0, -1, 1]], "tris": [[1, 3, 2], [1, 2, 4], [1, 4, 3], [2, 3, 4]]}


def quad():
	"""One square, one-sided: seen from behind it should vanish unless DoubleSided."""
	return {"verts": [[-1, -1, 0], [1, -1, 0], [1, 1, 0], [-1, 1, 0]], "tris": [[1, 2, 3], [1, 3, 4]]}


def sphere(n=8):
	verts, tris = [], []
	for i in range(n + 1):
		th = math.pi * i / n
		for j in range(2 * n):
			ph = 2 * math.pi * j / (2 * n)
			verts.append([round(math.sin(th) * math.cos(ph), 5), round(math.cos(th), 5), round(math.sin(th) * math.sin(ph), 5)])
	for i in range(n):
		for j in range(2 * n):
			a = i * 2 * n + j + 1
			b = i * 2 * n + (j + 1) % (2 * n) + 1
			c = a + 2 * n
			d = b + 2 * n
			tris.append([a, b, c])
			tris.append([b, d, c])
	return {"verts": verts, "tris": tris}


def sliver():
	return {"verts": [[-2, 0, 0], [2, 0, 0], [0, 0.02, 0.01]], "tris": [[1, 2, 3], [1, 3, 2]]}


SHAPES = {"tetra": tetra, "quad": quad, "sphere": sphere, "sliver": sliver}


def mesh(shape, size=(2, 2, 2), at=None, **props):
	m = SHAPES[shape]()
	m["props"] = pairs(Size=v3(*size), CFrame=at or cf(0, 1.5, 0, 0, 25, 0), **props)
	return m


def prim(shape="Block", size=(2, 2, 2), at=(0, 1.5, 0), color=(0.8, 0.3, 0.3)):
	return pairs(Shape=e(f"PartType.{shape}"), Size=v3(*size), CFrame=cf(*at), Color=c3(*color))


def cases():
	out = []
	for shape in SHAPES:
		out.append(case(f"mesh-{shape}", scene="procedural", world=[floor()], meshes=[mesh(shape, Color=c3(0.3, 0.6, 0.9))],
			cam=CLOSE))
		for mat in ("Neon", "Glass", "Metal", "Wood"):
			out.append(case(f"mesh-{shape}-{mat}", scene="procedural", world=[floor()], meshes=[mesh(shape,
				Material=e(f"Material.{mat}"))], cam=CLOSE))
		out.append(case(f"mesh-{shape}-transparent", scene="procedural", world=[floor()], meshes=[mesh(shape,
			Transparency=0.5, Color=c3(1, 0.5, 0))], cam=CLOSE))
		out.append(case(f"mesh-{shape}-stretched", scene="procedural", world=[floor()], meshes=[mesh(shape, (5, 0.5, 1.5))],
			cam=CLOSE))
	out.append(case("quad-back", scene="procedural", world=[floor()], meshes=[mesh("quad", at=cf(0, 1.5, 0, 0, 180, 0))],
		cam=CLOSE))
	# (DoubleSided is a MeshPart property, not a CreateMeshPartAsync option: the client refuses it there)
	out.append(case("quad-back-doublesided", scene="procedural", world=[floor()], meshes=[mesh("quad",
		at=cf(0, 1.5, 0, 0, 180, 0), DoubleSided=True)], cam=CLOSE))
	for fid in ("Automatic", "Precise", "Performance"):
		out.append(case(f"sphere-fidelity-{fid}", scene="procedural", world=[floor()], meshes=[dict(mesh("sphere"),
			options={"RenderFidelity": e(f"RenderFidelity.{fid}")})], cam=CLOSE))
	for op in ("Union", "Intersect", "Subtract"):
		for upc in (False, True):
			out.append(case(f"csg-{op.lower()}-usepartcolor-{upc}", scene="procedural", world=[floor()], csg=[{"op": op,
				"main": prim(), "others": [prim("Ball", (2.4, 2.4, 2.4), (0.8, 2, 0.5), (0.2, 0.4, 1))],
				"props": pairs(UsePartColor=upc, Color=c3(0.2, 0.8, 0.3))}], cam=CLOSE))
		for angle in (0, 30, 89):
			out.append(case(f"csg-{op.lower()}-smoothing-{angle}", scene="procedural", world=[floor()], csg=[{"op": op,
				"main": prim("Cylinder", (2, 3, 3)), "others": [prim("Block", (1.5, 1.5, 1.5), (0.5, 2.2, 0.6))],
				"props": pairs(SmoothingAngle=angle)}], cam=CLOSE))
	for seed in range(16):
		r = rng("mesh-parts", seed)
		meshes = [mesh(r.choice(["tetra", "sphere", "quad"]), [round(r.uniform(0.5, 3), 2) for _ in range(3)],
			cf(round(r.uniform(-3, 3), 2), 1.5, round(r.uniform(-2, 2), 2), *[round(r.uniform(-90, 90), 1) for _ in range(3)]),
			Color=c3(*[round(r.random(), 2) for _ in range(3)])) for _ in range(3)]
		out.append(case(f"fuzz-{seed:02d}", scene="procedural", world=[floor()], meshes=meshes))
	return out

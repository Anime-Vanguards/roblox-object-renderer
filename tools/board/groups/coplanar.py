"""Faces that share a plane and parts inside parts: coplanar faces at growing distances (depth precision), small gaps
between them, two parts in exactly the same place, plates flush with the floor, decals on coplanar faces, parts
poking through other parts, very thin parts edge-on and against the sun, and the seams of a tiled floor."""

import math

from kit import camera, case, cf, c3, e, floor, inst, lighting, part, rng, r3, v3

TITLE = "Z-fighting and coplanar faces"
ORDER = 40

RED = (0.9, 0.15, 0.1)
BLUE = (0.1, 0.3, 0.95)
FACE = "rbxasset://textures/face.png"
GRID = "rbxasset://textures/grid4.png"
VIEW = camera((5, 4, 7), (0, 1.5, 0), 50)


def blk(color, at, size, rot=None, **props):
	where = cf(*at, *rot) if rot else cf(*at)
	return part(Color=c3(*color), Size=v3(*size), CFrame=where, **props)


def scale(d):
	"""How much the panels grow at distance d so a view of at least 1 degree, the least a Roblox camera takes,
	frames them as at 6 studs."""
	k = round(d * math.tan(math.radians(0.5)) / 3, 4)
	return k if k > 1 else 1


def front(d, span=6.0, y=2.0, x=0.0):
	"""A camera d studs in front of the plane z = 0, its field of view narrowed so `span` studs fill the height."""
	fov = round(2 * math.degrees(math.atan(span / 2 / d)), 4)
	return camera((x, y, d), (0, y, 0), fov)


def overlap(z_red=0.0, z_blue=0.0, swap=False, thick_blue=1.0, k=1.0):
	"""A red and a blue panel whose front faces are at z_red and z_blue, overlapping by two studs (both scaled by k)."""
	red = blk(RED, (-k, 2 * k, z_red - 0.2 * k), (4 * k, 4 * k, 0.4 * k))
	blue = blk(BLUE, (k, 2 * k, z_blue - thick_blue * k / 2), (4 * k, 4 * k, thick_blue * k))
	return [blue, red] if swap else [red, blue]


def decal(face, image=FACE, **props):
	return inst("Decal", {"Face": e(f"NormalId.{face}"), "Texture": image, **props})


def cases():
	out = []
	# Coplanar front faces, the camera further each time with the view narrowed to keep the panels the same size
	# (past about 340 studs the panels grow instead, as the view stops at 1 degree)
	for d in (6, 25, 100, 400, 1600):
		k = scale(d)
		out.append(case(f"coplanar-d{d}", world=[floor()] + overlap(k=k), cam=front(d, 6 * k, 2 * k)))
		out.append(case(f"coplanar-d{d}-swapped", world=[floor()] + overlap(swap=True, k=k), cam=front(d, 6 * k, 2 * k)))
	# The blue panel's face a small gap behind the red one's, at a near, a middle and a far distance
	for gap in (0.0005, 0.003, 0.02):
		for d in (25, 150, 600):
			k = scale(d)
			out.append(case(f"gap-{gap}-d{d}", world=[floor()] + overlap(z_blue=-gap, k=k), cam=front(d, 6 * k, 2 * k)))
	# Two parts in exactly the same place: which one shows, by creation order, material and turn
	twin = ((0, 2, 0), (3, 3, 3))
	out.append(case("twin-red-blue", world=[floor(), blk(RED, *twin), blk(BLUE, *twin)]))
	out.append(case("twin-blue-red", world=[floor(), blk(BLUE, *twin), blk(RED, *twin)]))
	out.append(case("twin-turned", world=[floor(), blk(RED, *twin), blk(BLUE, *twin, rot=(0, 90, 0))]))
	out.append(case("twin-upside-down", world=[floor(), blk(RED, *twin), blk(BLUE, *twin, rot=(180, 0, 0))]))
	out.append(case("twin-plastic-neon", world=[floor(), blk(RED, *twin), blk(BLUE, *twin, Material=e("Material.Neon"))]))
	out.append(case("twin-neon-plastic", world=[floor(), blk(BLUE, *twin, Material=e("Material.Neon")), blk(RED, *twin)]))
	out.append(case("twin-opaque-transparent", world=[floor(), blk(RED, *twin), blk(BLUE, *twin, Transparency=0.5)]))
	out.append(case("twin-opaque-glass", world=[floor(), blk(RED, *twin), blk(BLUE, *twin, Material=e("Material.Glass"),
		Transparency=0.3)]))
	out.append(case("twin-ball-block", world=[floor(), blk(RED, *twin), blk(BLUE, *twin, Shape=e("PartType.Ball"))]))
	out.append(case("triplet", world=[floor(), blk(RED, *twin), blk(BLUE, *twin), blk((0.1, 0.8, 0.2), *twin)]))
	# A plate whose top face is the floor's top face (y = 0), one just above it, and a 0.001-stud sheet on it
	plates = {
		"flush": blk(RED, (0, -0.1, 0), (6, 0.2, 6)),
		"above-0.001": blk(RED, (0, -0.099, 0), (6, 0.2, 6)),
		"sheet-0.001": blk(RED, (0, 0.0005, 0), (6, 0.001, 6)),
	}
	views = {"top": camera((0.01, 12, 2), (0, 0, 0), 50), "low": camera((10, 0.8, 4), (0, 0, 0), 50), "far": camera((60, 30, 70),
		(0, 0, 0), 8)}
	for pname, plate in plates.items():
		for vname, cam in views.items():
			out.append(case(f"plate-{pname}-{vname}", world=[floor(), plate], cam=cam))
	# Decals on coplanar faces
	dec_red = blk(RED, (-1, 2, -0.2), (4, 4, 0.4), children=[decal("Back")])
	dec_blue = blk(BLUE, (1, 2, -0.5), (4, 4, 1), children=[decal("Back", Color3=c3(1, 1, 0))])
	out.append(case("decals-on-coplanar-faces", world=[floor(), dec_red, dec_blue], cam=front(10)))
	out.append(case("decals-on-coplanar-faces-d200", world=[floor(), dec_red, dec_blue], cam=front(200)))
	out.append(case("decal-on-flush-plate", world=[floor(), blk(RED, (0, -0.1, 0), (6, 0.2, 6), children=[decal("Top")])],
		cam=VIEW))
	out.append(case("decal-on-floor-under-flush-plate", world=[floor(children=[decal("Top")]), blk(RED, (2, -0.1, 0), (6, 0.2, 6))],
		cam=camera((0.01, 30, 2), (0, 0, 0), 50)))
	out.append(case("texture-and-decal-coplanar-parts", world=[floor(), blk(RED, (-1, 2, -0.2), (4, 4, 0.4), children=[
		inst("Texture", {"Face": e("NormalId.Back"), "Texture": GRID, "StudsPerTileU": 1, "StudsPerTileV": 1})]),
		blk(BLUE, (1, 2, -0.5), (4, 4, 1), children=[decal("Back")])], cam=front(10)))
	for mat, t in (("SmoothPlastic", 0.5), ("Glass", 0.3), ("ForceField", 0)):
		out.append(case(f"decal-under-flush-{mat}", world=[floor(), blk((0.9, 0.9, 0.9), (0, 2, -0.5), (4, 4, 1),
			children=[decal("Back")]), blk((0.3, 0.7, 1), (0, 2, 0.1), (4, 4, 0.2), Transparency=t,
			Material=e(f"Material.{mat}"))], cam=front(10)))
	# Parts inside parts
	big = blk((0.7, 0.7, 0.7), (0, 2, 0), (4, 4, 4))
	out.append(case("inside-hidden", world=[floor(), big, blk(RED, (0, 2, 0), (3, 3, 3))]))
	for poke in (0.005, 0.05, 0.3):
		out.append(case(f"poke-through-{poke}", world=[floor(), big, blk(RED, (0, 2, 0.75 + poke / 2), (2, 2, 2.5 + poke))],
			cam=camera((2, 3, 9), (0, 2, 0), 40)))
	for r in (1.95, 2.1, 2.5, 2.9):
		out.append(case(f"ball-in-block-d{r * 2}", world=[floor(), big, blk(RED, (0, 2, 0), (r * 2, r * 2, r * 2),
			Shape=e("PartType.Ball"))]))
	out.append(case("cylinder-through-block", world=[floor(), big, blk(RED, (0, 2, 0), (7, 2, 2), Shape=e("PartType.Cylinder"))]))
	out.append(case("crossed-blocks", world=[floor(), blk(RED, (0, 2, 0), (6, 1.5, 1.5)), blk(BLUE, (0, 2, 0), (6, 1.5, 1.5),
		rot=(0, 90, 0)), blk((0.1, 0.8, 0.2), (0, 2, 0), (1.5, 6, 1.5))]))
	out.append(case("crossed-blocks-30deg", world=[floor(), blk(RED, (0, 2, 0), (6, 1.5, 1.5)), blk(BLUE, (0, 2, 0), (6, 1.5, 1.5),
		rot=(0, 30, 0))]))
	out.append(case("wedge-in-block", world=[floor(), big, part("WedgePart", Color=c3(*RED), Size=v3(4.4, 4.4, 4.4),
		CFrame=cf(0, 2, 0))]))
	out.append(case("neon-half-inside-glass", world=[floor(), blk((0.6, 0.8, 1), (0, 2, 0), (4, 4, 4), Material=e("Material.Glass"),
		Transparency=0.4), blk((1, 0.5, 0.1), (1.5, 2, 0), (3, 1, 1), Material=e("Material.Neon"))]))
	out.append(case("opaque-half-inside-transparent", world=[floor(), blk((0.3, 0.7, 1), (0, 2, 0), (4, 4, 4), Transparency=0.5),
		blk(RED, (1.5, 2, 0.5), (3, 2, 2))]))
	# Very thin parts: edge-on, nearly edge-on, and as walls with the sun behind them
	for t in (0.001, 0.01, 0.05):
		for yaw in (0, 3):
			out.append(case(f"thin-{t}-yaw{yaw}", world=[floor(), blk(RED, (0, 2, 0), (6, 4, t), rot=(0, yaw, 0))],
				cam=camera((6, 2.5, 0.01), (0, 2, 0), 50)))
	for t in (0.01, 0.05, 0.2):
		for side in (1, -1):
			out.append(case(f"thin-wall-{t}-{'south' if side > 0 else 'north'}", world=[floor(), blk((0.9, 0.9, 0.9), (0, 3, 0),
				(12, 6, t))], cam=camera((4, 2.5, 13 * side), (0, 1.5, 0), 55)))
	# The seams of a floor tiled from parts whose faces touch, with no floor under it
	tiles = [blk((0.55, 0.55, 0.55) if (i + j) % 2 else (0.6, 0.6, 0.6), (i * 4 - 14, -0.5, j * 4 - 14), (4, 1, 4))
		for i in range(8) for j in range(8)]
	out.append(case("tiled-floor-seams-low", world=tiles, cam=camera((14, 1, 16), (-10, 0, -10), 50)))
	out.append(case("tiled-floor-seams-far", world=tiles, cam=camera((60, 25, 60), (0, 0, 0), 18)))
	turned = [blk((0.6, 0.6, 0.6), (i * 4 - 14, -0.5, j * 4 - 14), (4, 1, 4)) for i in range(8) for j in range(8)]
	out.append(case("tiled-floor-seams-plain", world=turned, cam=camera((14, 1, 16), (-10, 0, -10), 50)))
	# Fuzz: parts snapped to a half-stud grid, so faces often share a plane, in quarter turns, some with decals
	for seed in range(16):
		r = rng("coplanar", seed)
		world = [floor()]
		for _ in range(r.randint(2, 5)):
			size = [r.choice([0.5, 1, 1.5, 2, 3, 4]) for _ in range(3)]
			at = [r.choice([-1, -0.5, 0, 0.5, 1]), size[1] / 2 + r.choice([0, 0, 0.5, 1]), r.choice([-1, -0.5, 0, 0.5, 1])]
			props = {}
			if r.random() < 0.3:
				props["Material"] = e("Material." + r.choice(["Neon", "Glass", "Plastic", "Metal", "Wood"]))
			if r.random() < 0.25:
				props["Transparency"] = round(r.uniform(0.2, 0.8), 2)
			kids = [decal(r.choice(["Back", "Top", "Right"]))] if r.random() < 0.3 else None
			world.append(blk(r3(r, 0, 1), at, size, rot=(0, r.choice([0, 90, 180, 270]), 0), children=kids, **props))
		out.append(case(f"fuzz-{seed:02d}", world=world, cam=r.choice([VIEW, camera((0.5, 2.5, 9), (0, 1.5, 0), 40),
			camera((40, 20, 50), (0, 1, 0), 9)])))
	# What decides which of two exactly coplanar faces shows: creation order against each panel's thickness (its
	# centre's distance from the camera), its size and its side of the frame, one at a time
	def panel(color, x, thick=0.4, w=4.0):
		return blk(color, (x, 2, -thick / 2), (w, w, thick))
	near = front(10)
	arms = {
		"equal": (panel(RED, -1), panel(BLUE, 1)),
		"red-thick": (panel(RED, -1, 1.0), panel(BLUE, 1)),
		"blue-thick": (panel(RED, -1), panel(BLUE, 1, 1.0)),
		"blue-big": (panel(RED, -1), panel(BLUE, 2, w=6.0)),
		"mirrored": (panel(RED, 1), panel(BLUE, -1, 1.0)),
	}
	for arm, (red, blue) in arms.items():
		out.append(case(f"order-{arm}-red-first", world=[floor(), red, blue], cam=near))
		out.append(case(f"order-{arm}-blue-first", world=[floor(), blue, red], cam=near))
	# Neon created first in the same place as another material: does Neon show whatever the order
	for mat in ("Metal", "Brick", "Glass"):
		out.append(case(f"twin-neon-{mat.lower()}", world=[floor(), blk(BLUE, *twin, Material=e("Material.Neon")),
			blk(RED, *twin, Material=e(f"Material.{mat}"))]))
	# The 1 degree floor alone: panels half a stud apart, nothing coplanar, through views either side of it, and
	# the 120 degree ceiling
	apart = [floor()] + overlap(z_blue=-0.5)
	for fov in (0.5, 0.86, 1):
		out.append(case(f"fov-{fov}-d400", world=apart, cam=camera((0, 2, 400), (0, 2, 0), fov)))
	for fov in (120, 130):
		out.append(case(f"fov-{fov}-d6", world=apart, cam=camera((0, 2, 6), (0, 2, 0), fov)))
	return out

"""Small built scenes where many features meet: a room with a window, a street, a campfire, a storefront, a stairwell, a
pool, an arena with highlighted pickups, a corridor of ceiling lights, a neon sign, a dock in fog, a greenhouse and
ruins, each under a few lights and from a few cameras. Built in code from parts, lights, decals and textures."""

import math

from kit import camera, case, cf, c3, e, floor, inst, lighting, part, v3

TITLE = "Built scenes"
ORDER = 45

NIGHT = lighting(ClockTime=0, Brightness=0, Ambient=c3(0.02, 0.02, 0.03), OutdoorAmbient=c3(0.04, 0.04, 0.06))
DUSK = lighting(ClockTime=17.6)
MORNING = lighting(ClockTime=8.5)
FACE = "rbxasset://textures/face.png"
GRID = "rbxasset://textures/SurfacesDefault.png"
CIRCLE = "rbxasset://textures/whiteCircle.png"


def ring(a, r):
	"""A point at angle a on a circle of radius r, rounded so that the case's key is the same on every platform: libm's
	cos and sin differ in the last bit between Windows and Linux, which moved these cases' keys in public CI."""
	return round(math.cos(a) * r, 6), round(math.sin(a) * r, 6)


def box(size, at, color=(0.64, 0.64, 0.64), mat=None, rot=None, cls="Part", children=None, **props):
	if mat:
		props["Material"] = e(f"Material.{mat}")
	return part(cls, children=children, Size=v3(*size), CFrame=cf(*at, *rot) if rot else cf(*at), Color=c3(*color), **props)


def ball(d, at, color, mat=None, **props):
	return box((d, d, d), at, color, mat, Shape=e("PartType.Ball"), **props)


def cyl(length, d, at, color, mat=None, rot=None, **props):
	"""A cylinder along X, `length` long, turned by `rot`."""
	return box((length, d, d), at, color, mat, rot, Shape=e("PartType.Cylinder"), **props)


def light(cls, **props):
	return inst(cls, {"Shadows": True, **props})


def bulb(at, color=(1, 0.85, 0.6), rng=16, brightness=1.5, d=0.5):
	return ball(d, at, color, "Neon", children=[light("PointLight", Range=rng, Brightness=brightness, Color=c3(*color))])


# --- the scenes ---------------------------------------------------------------------------------------------------

def room():
	"""A 20 x 10 x 20 room with a window in its south wall, a table and chair, a lamp, a rug and a picture."""
	wall = (0.85, 0.82, 0.75)
	w = [box((20, 1, 20), (0, -0.5, 0), (0.55, 0.4, 0.3), "WoodPlanks"),
		box((20, 0.5, 20), (0, 10.25, 0), wall),
		box((0.5, 10, 20), (-10.25, 5, 0), wall), box((0.5, 10, 20), (10.25, 5, 0), wall),
		box((21, 10, 0.5), (0, 5, -10.25), wall, children=[inst("Decal", {"Face": e("NormalId.Back"), "Texture": FACE})]),
		# the south wall around a 6 x 4 window, its sill at y = 3
		box((7.5, 10, 0.5), (-6.75, 5, 10.25), wall), box((7.5, 10, 0.5), (6.75, 5, 10.25), wall),
		box((6, 3, 0.5), (0, 1.5, 10.25), wall), box((6, 3, 0.5), (0, 8.5, 10.25), wall),
		box((6, 4, 0.1), (0, 5, 10.25), (0.75, 0.9, 1), "Glass", Transparency=0.6),
		# a table, a chair, a rug with a texture, a lamp on the table
		box((6, 0.3, 3.5), (-2, 3, -3), (0.45, 0.3, 0.2), "Wood")]
	for x, z in ((-4.7, -4.5), (0.7, -4.5), (-4.7, -1.5), (0.7, -1.5)):
		w.append(box((0.3, 2.85, 0.3), (x, 1.425, z), (0.4, 0.27, 0.18), "Wood"))
	w += [box((2, 0.3, 2), (3, 1.6, -1), (0.6, 0.2, 0.2), "Fabric"), box((2, 2.5, 0.3), (3, 3, -0.15), (0.6, 0.2, 0.2), "Fabric"),
		box((8, 0.05, 6), (0, 0.025, 2), (0.3, 0.35, 0.6), "Carpet", children=[inst("Texture", {"Face": e("NormalId.Top"),
			"Texture": CIRCLE, "StudsPerTileU": 2, "StudsPerTileV": 2, "Color3": c3(0.9, 0.8, 0.3), "Transparency": 0.4})]),
		cyl(1.2, 0.2, (-3, 3.75, -3), (0.2, 0.2, 0.2), "Metal", rot=(0, 0, 90)), bulb((-3, 4.6, -3), d=0.7, rng=20)]
	return w


ROOM_IN = camera((8, 7, 8), (-3, 2, -4), 70)
ROOM_OUT = camera((3, 5.5, 22), (0, 3, 0), 40)


def street():
	w = [box((30, 1, 120), (0, -0.5, -30), (0.2, 0.2, 0.22), "Asphalt"),
		box((5, 1.3, 120), (-9, -0.35, -30), (0.6, 0.6, 0.6), "Concrete"),
		box((5, 1.3, 120), (9, -0.35, -30), (0.6, 0.6, 0.6), "Concrete")]
	for k in range(6):
		z = 10 - k * 18
		h = 14 + (k * 7) % 11
		col = [(0.55, 0.3, 0.25), (0.5, 0.5, 0.55), (0.6, 0.55, 0.4)][k % 3]
		for side in (-1, 1):
			w.append(box((8, h, 15), (side * 15.5, h / 2, z), col, "Brick"))
			for f in range(1, int(h // 4)):
				w.append(box((0.1, 1.2, 10), (side * 11.45, f * 4, z), (1, 0.85, 0.5) if (k + f) % 3 else (0.4, 0.7, 1), "Neon"))
		w.append(cyl(7, 0.35, (-8, 3.5, z + 4), (0.15, 0.15, 0.15), "Metal", rot=(0, 0, 90)))
		w.append(box((1.2, 0.3, 0.8), (-7.6, 7, z + 4), (0.15, 0.15, 0.15), "Metal", children=[light("SpotLight", Range=16,
			Brightness=3, Angle=80, Face=e("NormalId.Bottom"), Color=c3(1, 0.85, 0.6))]))
	w += [box((0.4, 0.02, 3), (0, 0.01, -30 + k * 8), (0.9, 0.9, 0.9)) for k in range(-6, 6)]
	w += [box((4.4, 2, 9), (3.5, 1.5, -6), (0.7, 0.1, 0.1), "Metal", Reflectance=0.2),
		box((4, 1.5, 4.5), (3.5, 3.25, -6.5), (0.15, 0.2, 0.25), "Glass", Transparency=0.4)]
	for x, z in ((1.4, -3), (5.6, -3), (1.4, -9), (5.6, -9)):
		w.append(cyl(0.8, 1.6, (x, 0.8, z), (0.05, 0.05, 0.05), "Rubber"))
	return w


STREET_EYE = camera((-3, 5, 22), (2, 4, -30), 60)
STREET_HIGH = camera((10, 30, 30), (0, 0, -20), 55)


def campfire():
	w = [box((80, 1, 80), (0, -0.5, 0), (0.3, 0.45, 0.2), "Grass")]
	for k in range(10):
		x, z = ring(k * math.tau / 10, 2.5)
		w.append(ball(1.1, (x, 0.25, z), (0.45, 0.45, 0.47), "Slate"))
	for a in (0, 60, 120):
		w.append(cyl(3.2, 0.5, (0, 0.35, 0), (0.35, 0.22, 0.12), "Wood", rot=(0, a, 12)))
	for a, h in ((0, 1.6), (90, 1.2), (45, 2)):
		w.append(box((0.6, h, 0.6), (0, 0.4 + h / 2, 0), (1, 0.45, 0.1), "Neon", rot=(0, a, 0), cls="WedgePart", Transparency=0.2))
	w.append(box((0.2, 0.2, 0.2), (0, 1.8, 0), Transparency=1, children=[light("PointLight", Range=26, Brightness=3,
		Color=c3(1, 0.55, 0.2))]))
	for x, z, h in ((-12, -6, 9), (9, -11, 12), (13, 7, 8), (-8, 12, 10), (-17, 3, 11), (4, 16, 9)):
		w.append(cyl(h, 1.1, (x, h / 2, z), (0.35, 0.25, 0.15), "Wood", rot=(0, 0, 90)))
		w.append(ball(h * 0.6, (x, h + 1, z), (0.2, 0.45, 0.2), "Grass"))
	w.append(cyl(4, 0.9, (3.5, 0.45, 2), (0.35, 0.22, 0.12), "Wood", rot=(0, 30, 0)))
	return w


CAMP_VIEW = camera((7, 4, 9), (0, 1, 0), 55)
CAMP_WIDE = camera((22, 12, 24), (0, 2, 0), 55)


def shop():
	front = (0.25, 0.3, 0.35)
	w = [floor(Material=e("Material.Pavement"), Color=c3(0.55, 0.55, 0.55)),
		# the front wall around a 14 x 6 window whose sill is at y = 1
		box((5, 12, 1), (-9.5, 6, -8), front, "Concrete"), box((5, 12, 1), (9.5, 6, -8), front, "Concrete"),
		box((14, 1, 1), (0, 0.5, -8), front, "Concrete"), box((14, 5, 1), (0, 9.5, -8), front, "Concrete"),
		box((24, 1, 10), (0, -0.4, -13), (0.8, 0.8, 0.8), "Marble"),
		box((24, 12, 1), (0, 6, -18), (0.9, 0.9, 0.88)),
		box((14, 6, 0.2), (0, 4, -7.6), (0.8, 0.9, 1), "Glass", Transparency=0.5, Reflectance=0.3),
		box((14, 2, 0.4), (0, 9.5, -7.3), (0.1, 0.1, 0.1), children=[inst("Decal", {"Face": e("NormalId.Back"), "Texture": FACE,
			"Color3": c3(1, 0.8, 0.2)})])]
	for k, (mat, col) in enumerate((("Metal", (0.8, 0.8, 0.85)), ("Foil", (0.9, 0.75, 0.3)), ("Glass", (0.3, 0.8, 0.5)),
			("Neon", (1, 0.3, 0.6)), ("Marble", (0.95, 0.95, 0.95)))):
		x = -5 + k * 2.5
		w.append(box((1.6, 1.5, 1.6), (x, 0.75, -11), (0.2, 0.2, 0.2), "Wood"))
		w.append(ball(1.3, (x, 2.15, -11), col, mat, Transparency=0.3 if mat == "Glass" else 0))
		w.append(box((0.6, 0.2, 0.6), (x, 6.8, -11), (0.1, 0.1, 0.1), children=[light("SpotLight", Range=10, Brightness=4,
			Angle=35, Face=e("NormalId.Bottom"))]))
	return w


SHOP_VIEW = camera((5, 4.5, 6), (0, 3, -10), 55)


def stairwell():
	w = [floor(Material=e("Material.Concrete"), Color=c3(0.6, 0.6, 0.6)),
		box((1, 16, 12), (-4.5, 8, 0), (0.85, 0.85, 0.85), "Plaster"), box((14, 16, 1), (2, 8, -6.5), (0.85, 0.85, 0.85), "Plaster")]
	for k in range(14):
		w.append(box((4, 0.25, 1), (-2, 0.6 + k * 0.6, 5.5 - k * 0.85), (0.5, 0.5, 0.52), "DiamondPlate"))
		w.append(cyl(1.6, 0.08, (0, 1.4 + k * 0.6, 5.5 - k * 0.85), (0.15, 0.15, 0.15), "Metal", rot=(0, 0, 90)))
	w.append(cyl(14.5, 0.12, (0, 6.1, 0), (0.15, 0.15, 0.15), "Metal", rot=(0, 90, 35.2)))
	w.append(box((1, 0.2, 1), (-1, 15, 0), (0.95, 0.95, 0.95), "Neon", children=[light("SpotLight", Range=24, Brightness=2,
		Angle=100, Face=e("NormalId.Bottom"))]))
	return w


STAIR_LOW = camera((5, 1.2, 9), (-2, 4, 0), 60)


def pool():
	tile = (0.85, 0.9, 0.95)
	w = [box((40, 1, 10), (0, -0.5, -15), tile, "CeramicTiles"), box((40, 1, 10), (0, -0.5, 15), tile, "CeramicTiles"),
		box((10, 1, 20), (-15, -0.5, 0), tile, "CeramicTiles"), box((10, 1, 20), (15, -0.5, 0), tile, "CeramicTiles"),
		box((20, 1, 20), (0, -4.5, 0), (0.6, 0.8, 0.9), "CeramicTiles")]
	for x, z, sx, sz in ((0, -10.25, 20, 0.5), (0, 10.25, 20, 0.5), (-10.25, 0, 0.5, 20), (10.25, 0, 0.5, 20)):
		w.append(box((sx, 4, sz), (x, -2, z), (0.6, 0.8, 0.9), "CeramicTiles"))
	w.append(box((20, 3.4, 20), (0, -2.3, 0), (0.25, 0.6, 0.85), "Glass", Transparency=0.55, Reflectance=0.1))
	for x in (-9, -8):
		w.append(cyl(5, 0.15, (x, -0.5, 9.5), (0.8, 0.8, 0.82), "Metal", rot=(0, 0, 90)))
	for k in range(4):
		w.append(box((1, 0.2, 2), (-6 + k * 4, -1.2, -10), (1, 1, 0.9), "Neon", children=[light("SurfaceLight", Range=10,
			Brightness=2, Angle=90, Face=e("NormalId.Back"), Color=c3(0.6, 0.85, 1))]))
	w.append(ball(1.2, (3, 0.3, 2), (1, 0.85, 0.1), "SmoothPlastic"))
	return w


POOL_VIEW = camera((14, 7, 16), (0, -1, 0), 55)


def figure(at, color):
	x, y, z = at
	return [box((2, 2, 1), (x, y + 3, z), color), box((1, 1, 1), (x, y + 4.5, z), (0.95, 0.8, 0.6), children=[inst("Decal",
		{"Face": e("NormalId.Back"), "Texture": FACE})]), box((1, 2, 1), (x - 1.5, y + 3, z), (0.95, 0.8, 0.6)),
		box((1, 2, 1), (x + 1.5, y + 3, z), (0.95, 0.8, 0.6)), box((1, 2, 1), (x - 0.5, y + 1, z), (0.2, 0.3, 0.6)),
		box((1, 2, 1), (x + 0.5, y + 1, z), (0.2, 0.3, 0.6))]


def arena(always_on_top=False):
	w = [box((40, 1, 40), (0, -0.5, 0), (0.35, 0.35, 0.4), "DiamondPlate"),
		box((10, 6, 1), (0, 3, -4), (0.6, 0.6, 0.62), "Concrete")]
	fig = figure((0, 0, 0), (0.8, 0.2, 0.2))
	w.append(inst("Model", {"Name": "Fig"}, children=fig + [inst("Highlight", {"FillColor": c3(1, 0.2, 0.2), "OutlineColor":
		c3(1, 1, 1), "FillTransparency": 0.6, "DepthMode": e("HighlightDepthMode." + ("AlwaysOnTop" if always_on_top
		else "Occluded"))})]))
	for k in range(8):
		x, z = ring(k * math.tau / 8, 9)
		w.append(box((1, 1, 1), (x, 1.2, z), [(1, 0.8, 0.1), (0.2, 0.9, 1)][k % 2], "Neon",
			rot=(45, k * 20, 45), children=[inst("Highlight", {"FillTransparency": 1, "OutlineColor": c3(1, 1, 0.5)})]))
	return w


ARENA_VIEW = camera((4, 6, 16), (0, 2, 0), 55)


def corridor():
	w = [box((8, 1, 80), (0, -0.5, -36), (0.8, 0.8, 0.8), "CeramicTiles"), box((8, 0.5, 80), (0, 8.25, -36), (0.9, 0.9, 0.9)),
		box((0.5, 8, 80), (-4.25, 4, -36), (0.75, 0.78, 0.72), "Plaster"), box((0.5, 8, 80), (4.25, 4, -36), (0.75, 0.78, 0.72),
		"Plaster"), box((8, 8, 0.5), (0, 4, -76.25), (0.75, 0.78, 0.72), "Plaster"),
		box((4, 3, 0.1), (0, 5, -76), (1, 1, 1), "Neon")]
	for k in range(16):
		z = 2 - k * 5
		w.append(box((1, 0.1, 3), (0, 7.95, z), (1, 1, 0.95), "Neon", children=[light("SurfaceLight", Range=8, Brightness=1.5,
			Angle=120, Face=e("NormalId.Bottom"), Shadows=False)]))
		if k % 3 == 1:
			for side in (-1, 1):
				w.append(box((0.3, 6, 3), (side * 4.05, 3, z - 2.5), (0.45, 0.3, 0.2), "Wood"))
	return w


CORRIDOR_VIEW = camera((1.5, 5, 6), (-0.5, 3, -40), 60)


def neon_sign(bloom=True):
	w = [floor(Material=e("Material.Asphalt"), Color=c3(0.15, 0.15, 0.17)),
		box((30, 14, 1), (0, 7, -4), (0.25, 0.18, 0.16), "Brick"),
		box((8, 0.04, 5), (0, 0.02, 2), (0.05, 0.05, 0.08), "Glass", Reflectance=0.6, Transparency=0.2)]
	bars = [((-6, 6, -3.3), (0.3, 4, 0.3), 0), ((-4.5, 6, -3.3), (0.3, 4, 0.3), 0), ((-5.25, 7.9, -3.3), (1.8, 0.3, 0.3), 0),
		((-2.5, 6, -3.3), (0.3, 4.3, 0.3), 25), ((-1, 6, -3.3), (0.3, 4.3, 0.3), -25), ((2, 6, -3.3), (0.3, 4, 0.3), 0),
		((3.25, 7.9, -3.3), (2.5, 0.3, 0.3), 0), ((3.25, 6, -3.3), (2.5, 0.3, 0.3), 0), ((3.25, 4.1, -3.3), (2.5, 0.3, 0.3), 0),
		((6.5, 6, -3.3), (0.3, 4, 0.3), 0)]
	for k, (at, size, tilt) in enumerate(bars):
		col = (1, 0.15, 0.5) if k < 5 else (0.2, 0.8, 1)
		w.append(box(size, at, col, "Neon", rot=(0, 0, tilt)))
	w.append(box((0.2, 0.2, 0.2), (0, 6, -2.5), Transparency=1, children=[light("PointLight", Range=14, Brightness=1.5,
		Color=c3(0.8, 0.4, 0.8), Shadows=False)]))
	if bloom:
		w.append(inst("BloomEffect", {"Intensity": 1, "Size": 24, "Threshold": 0.9}, parent="Lighting"))
	return w


SIGN_VIEW = camera((2, 2.5, 14), (0, 5, -3), 55)


def dock():
	w = [box((400, 1, 400), (0, -3, -100), (0.1, 0.25, 0.3), "Glass", Transparency=0.2, Reflectance=0.3),
		box((400, 1, 400), (0, -8, -100), (0.25, 0.22, 0.15), "Mud")]
	for k in range(30):
		w.append(box((6, 0.3, 0.9), (0, -0.15, 8 - k), (0.5, 0.36, 0.22), "WoodPlanks", rot=(0, (k * 7) % 3 - 1, 0)))
	for k in range(0, 30, 5):
		for side in (-1, 1):
			w.append(cyl(5, 0.6, (side * 3.3, -1.5, 8 - k), (0.3, 0.22, 0.15), "Wood", rot=(0, 0, 90)))
	w.append(cyl(4, 0.3, (2.8, 2, -18), (0.15, 0.15, 0.15), "Metal", rot=(0, 0, 90)))
	w.append(bulb((2.8, 4.2, -18), rng=20, brightness=2))
	w.append(box((3, 1.2, 7), (-6, -2.2, -12), (0.8, 0.8, 0.78), "Wood", rot=(0, 15, 4)))
	return w


DOCK_VIEW = camera((1, 2.5, 12), (0, 0, -30), 55)


def greenhouse():
	w = [floor(Material=e("Material.Ground"), Color=c3(0.4, 0.3, 0.2))]
	glass = {"Transparency": 0.6, "Reflectance": 0.1}
	for x in (-6, 6):
		w.append(box((0.1, 6, 16), (x, 3, 0), (0.85, 0.95, 0.9), "Glass", **glass))
	for z in (-8, 8):
		w.append(box((12, 6, 0.1), (0, 3, z), (0.85, 0.95, 0.9), "Glass", **glass))
	w.append(box((12.6, 0.1, 9), (0, 7.6, -3.6), (0.85, 0.95, 0.9), "Glass", rot=(-30, 0, 0), **glass))
	w.append(box((12.6, 0.1, 9), (0, 7.6, 3.6), (0.85, 0.95, 0.9), "Glass", rot=(30, 0, 0), **glass))
	for k in range(-3, 4):
		w.append(box((0.25, 6.2, 0.25), (-6, 3.1, k * 8 / 3), (0.9, 0.9, 0.9), "Metal"))
		w.append(box((0.25, 6.2, 0.25), (6, 3.1, k * 8 / 3), (0.9, 0.9, 0.9), "Metal"))
	for k in range(6):
		x, z = (-3 if k % 2 else 3), -5 + k * 2
		w.append(box((1.6, 1, 1.6), (x, 0.5, z), (0.6, 0.3, 0.2), "Brick"))
		w.append(ball(1.8 + (k % 3) * 0.4, (x, 1.9, z), (0.2, 0.5 + k * 0.06, 0.2), "LeafyGrass"))
	return w


GREEN_VIEW = camera((14, 6, 14), (0, 3, 0), 50)
GREEN_IN = camera((0.5, 4, 6.5), (0, 1.5, -4), 70)


def ruins():
	w = [box((120, 1, 120), (0, -0.5, 0), (0.55, 0.5, 0.4), "Sand"),
		box((24, 1, 16), (0, 0.5, 0), (0.6, 0.58, 0.55), "Cobblestone")]
	heights = [9, 4, 7, 2.5, 9, 6, 3, 8]
	for k, h in enumerate(heights):
		x = -9 + (k % 4) * 6
		z = -5 if k < 4 else 5
		w.append(cyl(h, 1.8, (x, 1 + h / 2, z), (0.75, 0.7, 0.6), "Limestone", rot=(0, 0, 90 + (k * 3) % 7 - 3)))
		w.append(box((2.4, 0.6, 2.4), (x, 1.3, z), (0.7, 0.66, 0.58), "Limestone"))
	w.append(box((14, 1.2, 2.6), (-6, 10.1, -5), (0.75, 0.7, 0.6), "Limestone"))
	w += [box((2, 1.5, 3), (6, 0.75, 10), (0.7, 0.66, 0.58), "Limestone", rot=(10, 30, 70)),
		box((1.8, 1.8, 1.8), (-12, 0.6, 9), (0.7, 0.66, 0.58), "Limestone", rot=(20, 40, 10)),
		cyl(6, 1.8, (8, 0.9, -12), (0.75, 0.7, 0.6), "Limestone", rot=(0, 40, 0))]
	w.append(inst("Atmosphere", {"Density": 0.3, "Offset": 0.25, "Haze": 1, "Color": c3(0.9, 0.8, 0.65)}, parent="Lighting"))
	return w


RUINS_VIEW = camera((20, 6, 22), (0, 3, 0), 55)


def cases():
	out = []
	r = room()
	out += [case("room-day", world=r, cam=ROOM_IN), case("room-morning", world=r, cam=ROOM_IN, light=MORNING),
		case("room-night-lamp", world=r, cam=ROOM_IN, light=NIGHT), case("room-dusk", world=r, cam=ROOM_IN, light=DUSK),
		case("room-outside-day", world=r, cam=ROOM_OUT), case("room-outside-night", world=r, cam=ROOM_OUT, light=NIGHT),
		case("room-night-no-shadows", world=r, cam=ROOM_IN, light=NIGHT + lighting(GlobalShadows=False))]
	s = street()
	out += [case("street-day", world=s, cam=STREET_EYE), case("street-dusk", world=s, cam=STREET_EYE, light=DUSK),
		case("street-night", world=s, cam=STREET_EYE, light=NIGHT), case("street-high-night", world=s, cam=STREET_HIGH, light=NIGHT),
		case("street-night-fog", world=s, cam=STREET_EYE, light=NIGHT + lighting(FogStart=10, FogEnd=90,
			FogColor=c3(0.1, 0.1, 0.14))),
		case("street-night-bloom", world=s + [inst("BloomEffect", {"Intensity": 1, "Size": 24, "Threshold": 0.8},
			parent="Lighting")], cam=STREET_EYE, light=NIGHT),
		case("street-high-day", world=s, cam=STREET_HIGH)]
	c = campfire()
	out += [case("campfire-night", world=c, cam=CAMP_VIEW, light=NIGHT), case("campfire-wide-night", world=c, cam=CAMP_WIDE,
		light=NIGHT), case("campfire-dusk", world=c, cam=CAMP_VIEW, light=DUSK), case("campfire-day", world=c, cam=CAMP_WIDE),
		case("campfire-night-atmosphere", world=c + [inst("Atmosphere", {"Density": 0.4, "Haze": 2, "Color": c3(0.3, 0.3, 0.4)},
			parent="Lighting")], cam=CAMP_WIDE, light=NIGHT)]
	sh = shop()
	out += [case("shop-day", world=sh, cam=SHOP_VIEW), case("shop-night", world=sh, cam=SHOP_VIEW, light=NIGHT),
		case("shop-dusk", world=sh, cam=SHOP_VIEW, light=DUSK),
		case("shop-straight-on", world=sh, cam=camera((0, 4, 9), (0, 4, -8), 60))]
	st = stairwell()
	out += [case("stairs-day", world=st, cam=STAIR_LOW), case("stairs-night", world=st, cam=STAIR_LOW, light=NIGHT),
		case("stairs-above-night", world=st, cam=camera((4, 13, 7), (-2, 3, 1), 60), light=NIGHT),
		case("stairs-morning", world=st, cam=STAIR_LOW, light=MORNING)]
	p = pool()
	out += [case("pool-noon", world=p, cam=POOL_VIEW, light=lighting(ClockTime=12)), case("pool-dusk", world=p, cam=POOL_VIEW,
		light=DUSK), case("pool-night", world=p, cam=POOL_VIEW, light=NIGHT),
		case("pool-grazing", world=p, cam=camera((0, 1.2, 14), (0, -1, -5), 60))]
	out += [case("arena-day", world=arena(), cam=ARENA_VIEW), case("arena-night", world=arena(), cam=ARENA_VIEW, light=NIGHT),
		case("arena-always-on-top", world=arena(True), cam=ARENA_VIEW),
		case("arena-behind-wall", world=arena(), cam=camera((0, 4, -18), (0, 3, 0), 45)),
		case("arena-behind-wall-on-top", world=arena(True), cam=camera((0, 4, -18), (0, 3, 0), 45))]
	co = corridor()
	out += [case("corridor-lights", world=co, cam=CORRIDOR_VIEW, light=NIGHT), case("corridor-day", world=co, cam=CORRIDOR_VIEW),
		case("corridor-exposure-1", world=co, cam=CORRIDOR_VIEW, light=NIGHT + lighting(ExposureCompensation=-1)),
		case("corridor-exposure+1", world=co, cam=CORRIDOR_VIEW, light=NIGHT + lighting(ExposureCompensation=1))]
	out += [case("sign-night-bloom", world=neon_sign(), cam=SIGN_VIEW, light=NIGHT),
		case("sign-night", world=neon_sign(False), cam=SIGN_VIEW, light=NIGHT),
		case("sign-dusk-bloom", world=neon_sign(), cam=SIGN_VIEW, light=DUSK),
		case("sign-day", world=neon_sign(False), cam=SIGN_VIEW)]
	d = dock()
	out += [case("dock-dusk-fog", world=d, cam=DOCK_VIEW, light=DUSK + lighting(FogStart=20, FogEnd=160,
		FogColor=c3(0.7, 0.55, 0.45))), case("dock-night", world=d, cam=DOCK_VIEW, light=NIGHT), case("dock-day", world=d,
		cam=DOCK_VIEW), case("dock-morning-atmosphere", world=d + [inst("Atmosphere", {"Density": 0.45, "Offset": 0.2,
		"Haze": 2, "Color": c3(0.8, 0.85, 0.9)}, parent="Lighting")], cam=DOCK_VIEW, light=MORNING)]
	g = greenhouse()
	out += [case("greenhouse-noon", world=g, cam=GREEN_VIEW, light=lighting(ClockTime=12)), case("greenhouse-morning", world=g,
		cam=GREEN_VIEW, light=MORNING), case("greenhouse-inside", world=g, cam=GREEN_IN), case("greenhouse-dusk", world=g,
		cam=GREEN_VIEW, light=DUSK)]
	ru = ruins()
	out += [case("ruins-day", world=ru, cam=RUINS_VIEW), case("ruins-low-sun", world=ru, cam=RUINS_VIEW,
		light=lighting(ClockTime=7.2)), case("ruins-dusk", world=ru, cam=RUINS_VIEW, light=DUSK),
		case("ruins-far", world=ru, cam=camera((70, 25, 80), (0, 3, 0), 30))]
	return out

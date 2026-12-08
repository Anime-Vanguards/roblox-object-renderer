"""Many parts, lights and layers: grids of up to 4,096 parts, parts too small or too far to cover a pixel, pillars out
to 5,000 studs, forests of shadow casters, up to 256 local lights (and many in one spot, which a client may cap),
many shadowed spotlights, stacks of up to 64 transparent layers, many decals on one face. Built by
scenes/crowd.luau from a few numbers per grid."""

from kit import camera, case, cf, c3, e, floor, inst, lighting, part, rng, r3, v3

TITLE = "Many parts, lights and layers"
ORDER = 44

NIGHT = lighting(ClockTime=0, Brightness=0, Ambient=c3(0.01, 0.01, 0.01), OutdoorAmbient=c3(0.03, 0.03, 0.04))
PALETTE = [[0.9, 0.2, 0.2], [0.2, 0.7, 0.3], [0.2, 0.4, 0.9], [0.95, 0.8, 0.2], [0.8, 0.3, 0.8], [0.9, 0.9, 0.9]]


def grid(count, step, origin, props=None, palette=None, turn=None, children=None, class_=None, palette_on=None):
	g = {"count": list(count), "step": list(step), "origin": list(origin), "props": [[k, v] for k, v in (props or {}).items()]}
	if palette:
		g["palette"] = palette
	if palette_on:
		g["paletteOn"] = palette_on
	if turn:
		g["turn"] = turn
	if children:
		g["children"] = children
	if class_:
		g["class"] = class_
	return g


def square(n, step, y, props, **kw):
	"""An n x n grid in the XZ plane centred on the origin."""
	half = (n - 1) * step / 2
	return grid((n, 1, n), (step, 0, step), (-half, y, -half), props, **kw)


def crowd(name, grids, world=None, **kw):
	return case(name, scene="crowd", world=world or [], grids=grids, **kw)


def cases():
	out = []
	for n in (10, 32, 64):
		span = n * 2
		out.append(crowd(f"grid-{n}x{n}", [square(n, 2, 0.5, {"Size": v3(1, 1, 1)}, palette=PALETTE, turn=7)],
			world=[floor(Size=v3(span + 8, 1, span + 8))], cam=camera((span * 0.55, span * 0.35, span * 0.7), (0, 0, 0), 50)))
	for n in (32, 64):
		out.append(crowd(f"tiny-grid-{n}x{n}", [square(n, 0.6, 0.1, {"Size": v3(0.2, 0.2, 0.2)}, palette=PALETTE)],
			world=[floor(Color=c3(0.2, 0.2, 0.2))], cam=camera((40, 25, 50), (0, 0, 0), 40)))
	# Pillars far away: a row out to 5,000 studs, and single pillars sized to keep the same height on screen
	row = [part(Size=v3(2, 8, 2), CFrame=cf(6 if k % 2 else -6, 4, -d), Color=c3(0.9, 0.9, 0.9))
		for k, d in enumerate((100, 300, 600, 1200, 2500, 5000))]
	out.append(crowd("pillar-row", [], world=row, cam=camera((0, 6, 20), (0, 4, -1000), 20)))
	for d in (600, 1200, 2500, 5000):
		s = d / 100
		out.append(crowd(f"far-pillar-{d}", [], world=[part(Size=v3(2 * s, 8 * s, 2 * s), CFrame=cf(0, 4 * s, -d),
			Color=c3(0.9, 0.9, 0.9)), part(Size=v3(40 * s, 1, 40 * s), CFrame=cf(0, -0.5, -d), Color=c3(0.5, 0.6, 0.5))],
			cam=camera((0, 6 * s, -d + 12 * s), (0, 4 * s, -d), 50)))
	# Forests of thin shadow casters
	for n, step in ((10, 3), (20, 1.5)):
		out.append(crowd(f"forest-{n * n}", [square(n, step, 3, {"Size": v3(0.4, 6, 0.4)})], world=[floor()],
			cam=camera((24, 14, 28), (0, 0, 0), 50)))
	# Many local lights over a floor at night
	for n in (4, 8, 12, 16):
		step = 60 / n
		out.append(crowd(f"lights-{n * n}", [square(n, step, 2, {"Size": v3(0.2, 0.2, 0.2), "Transparency": 1},
			palette=PALETTE, palette_on="children", children=[inst("PointLight", {"Range": 8, "Brightness": 2})])],
			world=[floor(Size=v3(70, 1, 70), Color=c3(0.8, 0.8, 0.8))], cam=camera((0, 40, 45), (0, 0, 0), 60), light=NIGHT))
	for n in (2, 4, 6):
		step = 24 / n
		casters = square(n * 2, step / 2, 0.75, {"Size": v3(1, 1.5, 1), "Color": c3(0.8, 0.8, 0.8)})
		spots = square(n, step, 8, {"Size": v3(0.2, 0.2, 0.2), "Transparency": 1}, palette=PALETTE, palette_on="children",
			children=[inst("SpotLight", {"Range": 14, "Brightness": 3, "Angle": 70, "Face": e("NormalId.Bottom"), "Shadows": True})])
		out.append(crowd(f"lights-shadowed-{n * n}", [casters, spots], world=[floor(Size=v3(40, 1, 40))],
			cam=camera((0, 22, 26), (0, 0, 0), 55), light=NIGHT))
	# Many lights in one spot against one light as bright as all of them
	for n, b in ((1, 1), (16, 0.0625), (64, 0.015625)):
		out.append(crowd(f"lights-same-spot-{n}", [grid((n, 1, 1), (0, 0, 0), (0, 3, 0), {"Size": v3(0.2, 0.2, 0.2),
			"Transparency": 1}, children=[inst("PointLight", {"Range": 16, "Brightness": b})])],
			world=[floor(Color=c3(0.8, 0.8, 0.8))], cam=camera((7, 6, 9), (0, 1, 0), 55), light=NIGHT))
	# Stacks of transparent layers
	front = camera((0.6, 2.4, 10), (0, 2, 0), 45)
	for n in (8, 16, 32, 64):
		out.append(crowd(f"layers-{n}-t0.9", [grid((1, 1, n), (0, 0, 0.06), (0, 2, 0), {"Size": v3(6, 6, 0.05),
			"Transparency": 0.9, "Color": c3(0.2, 0.5, 1)})], world=[floor()], cam=front))
	out.append(crowd("layers-16-t0.5-colours", [grid((1, 1, 16), (0.1, 0, 0.06), (0, 2, 0), {"Size": v3(6, 6, 0.05),
		"Transparency": 0.5}, palette=PALETTE)], world=[floor()], cam=front))
	for n in (8, 24):
		out.append(crowd(f"glass-layers-{n}", [grid((1, 1, n), (0, 0, 0.2), (0, 2, 0), {"Size": v3(6, 6, 0.05),
			"Material": e("Material.Glass"), "Transparency": 0.3, "Color": c3(0.7, 0.9, 1)})],
			world=[floor(), part(Size=v3(2, 2, 2), CFrame=cf(0, 1, -6), Color=c3(0.9, 0.3, 0.2))], cam=front))
	out.append(crowd("neon-layers-16", [grid((1, 1, 16), (0, 0, 0.2), (0, 2, 0), {"Size": v3(6, 6, 0.05),
		"Material": e("Material.Neon"), "Transparency": 0.8, "Color": c3(1, 0.4, 0.1)})], world=[floor()], cam=front))
	out.append(crowd("forcefield-layers-8", [grid((1, 1, 8), (0, 0, 0.3), (0, 2, 0), {"Size": v3(6, 6, 0.05),
		"Material": e("Material.ForceField"), "Color": c3(0.3, 0.6, 1)})], world=[floor()], cam=front))
	out.append(crowd("neon-grid-16x16-far", [square(16, 1.2, 0.3, {"Size": v3(0.3, 0.3, 0.3), "Material": e("Material.Neon")},
		palette=PALETTE)], world=[floor(Color=c3(0.1, 0.1, 0.1))], cam=camera((50, 30, 60), (0, 0, 0), 30), light=NIGHT))
	# Many decals on one face
	for n in (4, 16):
		decals = [inst("Decal", {"Face": e("NormalId.Back"), "Texture": "rbxasset://textures/face.png", "Transparency": 0.85,
			"Color3": c3(*PALETTE[k % len(PALETTE)]), "ZIndex": k + 1}) for k in range(n)]
		out.append(crowd(f"decals-{n}", [], world=[floor(), part(Size=v3(4, 4, 1), CFrame=cf(0, 2, 0), Color=c3(1, 1, 1),
			children=decals)], cam=camera((0, 2.5, 8), (0, 2, 0), 45)))
	# Mixed shapes and textured parts in quantity
	shapes = [square(20, 2, 0.5, {"Shape": e(f"PartType.{s}"), "Size": v3(1, 1, 1)}, palette=PALETTE[k:] + PALETTE[:k])
		for k, s in enumerate(("Ball", "Cylinder", "Block"))]
	shapes[1]["origin"][0] += 0.66
	shapes[2]["origin"][0] += 1.33
	out.append(crowd("mixed-shapes-1200", shapes, world=[floor(Size=v3(48, 1, 48))], cam=camera((30, 18, 34), (0, 0, 0), 50)))
	out.append(crowd("textured-grid-16x16", [square(16, 2, 0.5, {"Size": v3(1.5, 1, 1.5)}, children=[inst("Texture",
		{"Face": e("NormalId.Top"), "Texture": "rbxasset://textures/grid4.png", "StudsPerTileU": 0.5,
		"StudsPerTileV": 0.5})])], world=[floor(Size=v3(40, 1, 40))], cam=camera((22, 12, 26), (0, 0, 0), 50)))
	# Fuzz: one to three random grids, by day or night
	for seed in range(12):
		r = rng("crowds", seed)
		grids = []
		for _ in range(r.randint(1, 3)):
			n = r.choice([4, 8, 16, 24])
			props = {"Size": v3(*r3(r, 0.2, 2)), "Material": e("Material." + r.choice(["SmoothPlastic", "Plastic", "Neon", "Glass",
				"Metal", "Wood"]))}
			if r.random() < 0.3:
				props["Transparency"] = round(r.uniform(0.3, 0.9), 2)
			kids = [inst("PointLight", {"Range": round(r.uniform(2, 5), 1), "Brightness": 0.15})] if r.random() < 0.3 else None
			grids.append(square(n, round(r.uniform(0.8, 3), 2), round(r.uniform(0.2, 4), 2), props, palette=PALETTE,
				turn=r.choice([None, 5, 13]), children=kids))
		out.append(crowd(f"fuzz-{seed:02d}", grids, world=[floor()], cam=camera((30, 18, 34), (0, 0, 0), 50),
			light=NIGHT if r.random() < 0.4 else None))
	return out

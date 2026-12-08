"""Textures and materials at grazing angles and far away: which mip a client samples and how it filters along a long
floor (Texture StudsPerTile, a stretched Decal, a turned floor), 2022 and pre-2022 materials where their tiling gives
way to distance, long walls seen along their length, textured cubes shrinking with distance, and fuzz."""

from kit import camera, case, cf, c3, e, floor, inst, lighting, part, rng, v3

TITLE = "Textures at grazing angles"
ORDER = 42

GRID = "rbxasset://textures/grid4.png"
FINE = "rbxasset://textures/grid16.png"
FACE = "rbxasset://textures/face.png"
CIRCLE = "rbxasset://textures/whiteCircle.png"
OFF = [("MaterialService", "Use2022Materials", False)]
FAR_MATERIALS = ["Concrete", "Brick", "WoodPlanks", "Foil", "Grass", "Cobblestone", "DiamondPlate", "Fabric", "Slate",
	"Pavement"]


def texture(face, image=GRID, spt=2, **props):
	return inst("Texture", {"Face": e(f"NormalId.{face}"), "Texture": image, "StudsPerTileU": spt, "StudsPerTileV": spt,
		**props})


def long_floor(children=None, rot=0, **props):
	"""400 by 400, its top at y = 0, from just behind the camera away along -Z; turned about its centre, it still covers
	the view."""
	base = {"Size": v3(400, 1, 400), "CFrame": cf(0, -0.5, -150, 0, rot, 0), "Color": c3(0.8, 0.8, 0.8)}
	base.update(props)
	return part(children=children, **base)


def low(h, yaw_x=0):
	return camera((yaw_x, h, 18), (0, 0, -40), 60)


def cases():
	out = []
	for spt in (1, 4):
		for h in (0.5, 2, 8):
			out.append(case(f"texture-floor-spt{spt}-h{h}", world=[long_floor([texture("Top", spt=spt)])], cam=low(h)))
	for h in (0.5, 2):
		out.append(case(f"texture-floor-fine-h{h}", world=[long_floor([texture("Top", FINE, spt=8)])], cam=low(h)))
	out.append(case("texture-floor-spt0.25-h2", world=[long_floor([texture("Top", spt=0.25)])], cam=low(2)))
	out.append(case("texture-floor-face-h1", world=[long_floor([texture("Top", FACE, spt=3)])], cam=low(1)))
	out.append(case("texture-floor-circle-h1", world=[long_floor([texture("Top", CIRCLE, spt=1.5, Color3=c3(0.2, 0.4, 1))])],
		cam=low(1)))
	for rot in (30, 45):
		out.append(case(f"texture-floor-turned{rot}-h1", world=[long_floor([texture("Top", spt=2)], rot=rot)], cam=low(1)))
	out.append(case("texture-floor-offset-h1", world=[long_floor([texture("Top", spt=2, OffsetStudsU=0.37,
		OffsetStudsV=1.13)])], cam=low(1)))
	for t in (0.3, 0.7):
		out.append(case(f"texture-floor-transparency{t}-h1", world=[long_floor([texture("Top", spt=2, Transparency=t)],
			Color=c3(0.9, 0.3, 0.2))], cam=low(1)))
	# One Decal stretched over a 60-stud plate, from three heights
	for h in (0.6, 3, 12):
		out.append(case(f"decal-stretched-h{h}", world=[floor(), part(Size=v3(8, 0.2, 60), CFrame=cf(0, 0.1, -25),
			Color=c3(1, 1, 1), children=[inst("Decal", {"Face": e("NormalId.Top"), "Texture": FACE})])],
			cam=camera((0, h, 8), (0, 0, -20), 60)))
	# Materials where distance takes over, through a narrow view to 80, 250 and 600 studs along a huge floor
	for m in FAR_MATERIALS:
		for d in (80, 250, 600):
			out.append(case(f"far-{m}-{d}", world=[part(Size=v3(2048, 1, 2048), CFrame=cf(0, -0.5, -900),
				Material=e(f"Material.{m}"), Color=c3(0.7, 0.7, 0.7))], cam=camera((0, 6, 0), (0, 0, -d), 12)))
	for m in ("Concrete", "Brick", "Slate"):
		for d in (80, 250):
			out.append(case(f"legacy-far-{m}-{d}", services=OFF, world=[part(Size=v3(2048, 1, 2048), CFrame=cf(0, -0.5, -900),
				Material=e(f"Material.{m}"), Color=c3(0.7, 0.7, 0.7))], cam=camera((0, 6, 0), (0, 0, -d), 12)))
	# Long walls seen along their length
	for m in ("Brick", "WoodPlanks", "CeramicTiles", "DiamondPlate"):
		out.append(case(f"wall-along-{m}", world=[floor(), part(Size=v3(1, 12, 400), CFrame=cf(-3.5, 6, -190),
			Material=e(f"Material.{m}"), Color=c3(0.75, 0.7, 0.65))], cam=camera((0, 4, 10), (-3, 4, -100), 60)))
	# Textured cubes shrinking with distance (a fixed view, so the mip changes)
	for d in (12, 40, 120):
		out.append(case(f"texture-cube-d{d}", world=[part(Size=v3(4, 4, 4), CFrame=cf(0, 2, 0, 0, 30, 0), Color=c3(1, 1, 1),
			children=[texture(f, spt=0.5) for f in ("Front", "Right", "Top", "Left", "Back")])],
			cam=camera((d * 0.6, d * 0.4, d * 0.7), (0, 2, 0), 40)))
	# Fuzz: a random material or texture on a long floor, from a random height, yaw and turn
	for seed in range(16):
		r = rng("grazing", seed)
		kids = None
		props = {}
		if r.random() < 0.5:
			kids = [texture("Top", r.choice([GRID, FINE, FACE, CIRCLE]), spt=round(r.uniform(0.3, 6), 2))]
		else:
			props["Material"] = e("Material." + r.choice(FAR_MATERIALS + ["Wood", "Marble", "Granite", "Sand", "Carpet"]))
		world = [long_floor(kids, rot=round(r.uniform(-40, 40), 1), **props)]
		out.append(case(f"fuzz-{seed:02d}", world=world, cam=camera((round(r.uniform(-8, 8), 2), round(r.uniform(0.3, 6), 2), 18),
			(round(r.uniform(-10, 10), 2), 0, -40), round(r.uniform(30, 70), 1))))
	# The far floors above differ close to the camera too, so the texture's placement, not its mips, may be what moves.
	# The same spot of floor straight down from 10 studs, the plate under it changing only its size, then only its
	# centre: a material tiled from the part's corner or centre moves when they do, one tiled in world space does not
	above = camera((0.01, 10, -60), (0, 0, -60), 50)
	for m in ("Cobblestone", "Slate", "Grass"):
		for s in (16, 18, 256, 2048):
			out.append(case(f"tile-size-{s}-{m}", world=[part(Size=v3(s, 1, s), CFrame=cf(0, -0.5, -60),
				Material=e(f"Material.{m}"), Color=c3(0.7, 0.7, 0.7))], cam=above))
		for x, z in ((0, -900), (0.5, -60), (3, -63)):
			out.append(case(f"tile-centre-{x}x{z}-{m}", world=[part(Size=v3(2048, 1, 2048), CFrame=cf(x, -0.5, z),
				Material=e(f"Material.{m}"), Color=c3(0.7, 0.7, 0.7))], cam=above))
	# What moves the client's pattern between sessions: two plates of one material side by side (one offset per frame
	# or one per part). (A MaterialVariant with public maps stays put across sessions under both MaterialPatterns, but
	# its maps do not always load by the kept frame, so it is no case here.)
	for m in ("Cobblestone", "Slate", "Grass"):
		out.append(case(f"two-plates-{m}", world=[part(Size=v3(8, 1, 8), CFrame=cf(x, -0.5, -60),
			Material=e(f"Material.{m}"), Color=c3(0.7, 0.7, 0.7)) for x in (-4.3, 4.3)], cam=above))
	for s, z in ((16, -60), (2048, -60), (2048, -900)):
		out.append(case(f"legacy-tile-{s}x{z}-Brick", services=OFF, world=[part(Size=v3(s, 1, s), CFrame=cf(0, -0.5, z),
			Material=e("Material.Brick"), Color=c3(0.7, 0.7, 0.7))], cam=above))
	return out

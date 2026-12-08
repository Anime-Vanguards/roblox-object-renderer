"""Decals and Textures on all six faces: StudsPerTile, offsets, Color3 tint, transparency, ZIndex and stacking, on
parts of every shape. Images are the client's own rbxasset:// files, so neither side needs the network."""

from kit import camera, case, cf, c3, e, floor, inst, part, rng, v3

TITLE = "Decals and textures"
ORDER = 9

FACE = "rbxasset://textures/face.png"
GRID = "rbxasset://textures/SurfacesDefault.png"
CIRCLE = "rbxasset://textures/whiteCircle.png"
IMAGES = [FACE, GRID, CIRCLE, "rbxasset://textures/sparkle.png", "rbxasset://textures/triangle.png"]
FACES = ["Front", "Back", "Left", "Right", "Top", "Bottom"]
# a camera per face, looking at a 4-stud cube centred at y = 2
FACE_CAM = {"Front": camera((1.5, 3, -7), (0, 2, 0)), "Back": camera((1.5, 3, 7), (0, 2, 0)),
	"Left": camera((-7, 3, 1.5), (0, 2, 0)), "Right": camera((7, 3, 1.5), (0, 2, 0)),
	"Top": camera((1.5, 9, 2.5), (0, 2, 0)), "Bottom": camera((1.5, -5, 2.5), (0, 2, 0))}


def cube(children, color=(0.8, 0.8, 0.8), shape="Block"):
	return part(Color=c3(*color), Size=v3(4, 4, 4), CFrame=cf(0, 2, 0), Shape=e(f"PartType.{shape}"), children=children)


def decal(face, image=FACE, **props):
	return inst("Decal", {"Face": e(f"NormalId.{face}"), "Texture": image, **props})


def texture(face, image=GRID, **props):
	return inst("Texture", {"Face": e(f"NormalId.{face}"), "Texture": image, **props})


def cases():
	out = []
	for face in FACES:
		world_floor = [] if face == "Bottom" else [floor()]
		out.append(case(f"decal-{face}", world=world_floor + [cube([decal(face)])], cam=FACE_CAM[face]))
		out.append(case(f"texture-{face}", world=world_floor + [cube([texture(face, StudsPerTileU=1, StudsPerTileV=1)])],
			cam=FACE_CAM[face]))
	for t in (0, 0.25, 0.5, 0.9):
		out.append(case(f"decal-transparency-{t}", world=[floor(), cube([decal("Back", Transparency=t)])], cam=FACE_CAM["Back"]))
	for col in [(1, 0, 0), (0, 1, 0), (0.2, 0.2, 0.2), (2, 2, 2)]:
		out.append(case(f"decal-color-{'-'.join(str(x) for x in col)}", world=[floor(),
			cube([decal("Back", CIRCLE, Color3=c3(*col))])], cam=FACE_CAM["Back"]))
	for studs in (0.5, 1, 2, 3.3, 8):
		for off in (0, 0.5, 1.7):
			out.append(case(f"texture-studs{studs}-off{off}", world=[floor(), cube([texture("Back", StudsPerTileU=studs,
				StudsPerTileV=studs * 1.5, OffsetStudsU=off, OffsetStudsV=off / 2)])], cam=FACE_CAM["Back"]))
	out.append(case("zindex-stack", world=[floor(), cube([decal("Back", CIRCLE, Color3=c3(1, 0, 0), ZIndex=2),
		decal("Back", GRID, ZIndex=1), decal("Back", FACE, ZIndex=3)])], cam=FACE_CAM["Back"]))
	out.append(case("zindex-equal", world=[floor(), cube([decal("Back", CIRCLE, Color3=c3(1, 0, 0)),
		decal("Back", FACE)])], cam=FACE_CAM["Back"]))
	out.append(case("decal-on-transparent-part", world=[floor(), part(Size=v3(4, 4, 4), CFrame=cf(0, 2, 0), Transparency=0.6,
		children=[decal("Back")])], cam=FACE_CAM["Back"]))
	out.append(case("decal-on-neon", world=[floor(), part(Material=e("Material.Neon"), Color=c3(0.2, 0.5, 1), Size=v3(4, 4, 4),
		CFrame=cf(0, 2, 0), children=[decal("Back")])], cam=FACE_CAM["Back"]))
	for shape in ("Ball", "Cylinder", "Wedge"):
		out.append(case(f"decal-on-{shape}", world=[floor(), cube([decal(f) for f in FACES], shape=shape)], cam=FACE_CAM["Back"]))
		out.append(case(f"texture-on-{shape}", world=[floor(), cube([texture(f, StudsPerTileU=1, StudsPerTileV=1) for f in FACES],
			shape=shape)], cam=FACE_CAM["Back"]))
	out.append(case("decal-thin-part", world=[floor(), part(Size=v3(4, 4, 0.05), CFrame=cf(0, 2, 0), children=[decal("Back"),
		decal("Front", CIRCLE)])], cam=FACE_CAM["Back"]))
	out.append(case("decal-grazing", world=[floor(), part(Size=v3(4, 0.2, 8), CFrame=cf(0, 0.1, 0), children=[decal("Top", GRID)])],
		cam=camera((0, 0.5, 8), (0, 0.1, 0), 50)))
	for seed in range(30):
		r = rng("decals", seed)
		kids = []
		for _ in range(r.randint(1, 4)):
			props = {"Transparency": r.choice([0, 0, 0.3, 0.7]), "Color3": c3(round(r.random(), 2), round(r.random(), 2), 1)}
			if r.random() < 0.5:
				kids.append(decal(r.choice(FACES), r.choice(IMAGES), ZIndex=r.randint(1, 3), **props))
			else:
				kids.append(texture(r.choice(FACES), r.choice(IMAGES), StudsPerTileU=round(r.uniform(0.5, 4), 2),
					StudsPerTileV=round(r.uniform(0.5, 4), 2), OffsetStudsU=round(r.uniform(0, 2), 2), **props))
		face = r.choice(FACES[:4])
		out.append(case(f"fuzz-{seed:02d}", world=[floor(), part(Color=c3(round(r.random(), 2), 0.6, 0.6), Size=v3(4, 4, 4),
			CFrame=cf(0, 2, 0), Material=e("Material." + r.choice(["SmoothPlastic", "Plastic", "Wood", "Metal"])), children=kids)],
			cam=FACE_CAM[face]))
	return out

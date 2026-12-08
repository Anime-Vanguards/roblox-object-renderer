"""Legacy SurfaceTypes (Studs, Inlet, Universal, Glue, Weld, Hinge, Motor, SteppingMotor) on Plastic and other
materials, each face, at a distance and up close."""

from kit import c3, camera, case, cf, e, floor, inst, part, rng, v3

TITLE = "Surface types"
ORDER = 11

TYPES = ["Studs", "Inlet", "Universal", "Glue", "Weld", "Hinge", "Motor", "SteppingMotor", "SmoothNoOutlines"]
CLOSE = camera((3.2, 4.5, 4.2), (0, 1.5, 0), 50)


def cases():
	out = []
	for kind in TYPES:
		out.append(case(f"{kind}-top", world=[floor(), part(Material=e("Material.Plastic"), Color=c3(0.2, 0.5, 0.9),
			Size=v3(4, 2, 4), CFrame=cf(0, 1, 0, 0, 20, 0), TopSurface=e(f"SurfaceType.{kind}"))], cam=CLOSE))
		out.append(case(f"{kind}-all-faces", world=[floor(), part(Material=e("Material.Plastic"), Color=c3(0.9, 0.6, 0.2),
			Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0, 0, 20, 0), **{f"{f}Surface": e(f"SurfaceType.{kind}") for f in
			("Top", "Bottom", "Front", "Back", "Left", "Right")})], cam=CLOSE))
		out.append(case(f"{kind}-smoothplastic", world=[floor(), part(Color=c3(0.5, 0.5, 0.5), Size=v3(4, 2, 4),
			CFrame=cf(0, 1, 0), TopSurface=e(f"SurfaceType.{kind}"))], cam=CLOSE))
	out.append(case("studs-baseplate", world=[part(Material=e("Material.Plastic"), Color=c3(0.39, 0.37, 0.38), Size=v3(512, 20, 512),
		CFrame=cf(0, -10, 0), TopSurface=e("SurfaceType.Studs"))], cam=camera((0, 8, 20), (0, 0, -20), 60)))
	out.append(case("studs-close", world=[part(Material=e("Material.Plastic"), Color=c3(0.1, 0.6, 0.1), Size=v3(8, 1, 8),
		CFrame=cf(0, 0.5, 0), TopSurface=e("SurfaceType.Studs"))], cam=camera((0.5, 2.2, 1.5), (0, 1, 0), 50)))
	for mat in ("Wood", "Metal", "Neon", "Glass", "Concrete"):
		out.append(case(f"studs-on-{mat}", world=[floor(), part(Material=e(f"Material.{mat}"), Size=v3(4, 2, 4), CFrame=cf(0, 1, 0),
			TopSurface=e("SurfaceType.Studs"))], cam=CLOSE))
	for seed in range(16):
		r = rng("surfaces", seed)
		world = [floor()]
		for k in range(3):
			world.append(part(Material=e("Material.Plastic"), Color=c3(round(r.random(), 2), round(r.random(), 2), 0.5),
				Size=v3(2, round(r.uniform(0.4, 2), 2), 2), CFrame=cf(-3 + 3 * k, 1, 0, 0, round(r.uniform(0, 90), 1), 0),
				TopSurface=e(f"SurfaceType.{r.choice(TYPES)}"), FrontSurface=e(f"SurfaceType.{r.choice(TYPES)}")))
		out.append(case(f"fuzz-{seed:02d}", world=world, cam=camera((5, 6, 8), (0, 1, 0), 50)))
	return out + more()


# --- lane 2: surface types on the other shapes, seen from below, far and grazing, on odd sizes, colours and materials,
# with transparency, reflectance and a decal, under other light, far from the origin, the joint surfaces up close, and
# what a part made without setting its surfaces shows ---


def more():
	out = []
	for shape, cls, extra in (("wedge", "WedgePart", {}), ("cornerwedge", "CornerWedgePart", {}), ("ball", "Part", {"Shape": e("PartType.Ball")}),
			("cylinder", "Part", {"Shape": e("PartType.Cylinder")})):
		for kind in ("Studs", "Inlet"):
			props = {f"{f}Surface": e(f"SurfaceType.{kind}") for f in ("Top", "Bottom", "Front", "Back", "Left", "Right")}
			props.update(extra)
			out.append(case(f"{kind}-on-{shape}", world=[floor(), part(cls, Material=e("Material.Plastic"), Color=c3(0.2, 0.6, 0.3),
				Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0, 0, 30, 0), **props)], cam=CLOSE))
	out.append(case("Studs-on-truss", world=[floor(), part("TrussPart", Material=e("Material.Plastic"), Size=v3(2, 6, 2),
		CFrame=cf(0, 3, 0), TopSurface=e("SurfaceType.Studs"))], cam=camera((4, 7, 5), (0, 3, 0), 50)))
	below = camera((1, 0.4, -5), (0, 3, 0), 60)
	for kind in ("Studs", "Inlet", "Universal", "Weld"):
		out.append(case(f"{kind}-bottom-from-below", world=[floor(), part(Material=e("Material.Plastic"), Color=c3(0.9, 0.9, 0.2),
			Size=v3(4, 1, 4), CFrame=cf(0, 3.5, 0), BottomSurface=e(f"SurfaceType.{kind}"))], cam=below))
	studs = lambda **p: part(Material=e("Material.Plastic"), Color=c3(0.2, 0.4, 0.9), TopSurface=e("SurfaceType.Studs"), **p)
	for d in (20, 60, 150):
		out.append(case(f"studs-plate-at-{d}", world=[studs(Size=v3(40, 1, 40), CFrame=cf(0, -0.5, d))],
			cam=camera((0, 4, -4), (0, 0, d), 40)))
	out.append(case("studs-grazing", world=[studs(Size=v3(40, 1, 40), CFrame=cf(0, -0.5, 0))], cam=camera((0, 0.35, -18), (0, 0, 10), 50)))
	for size in (0.4, 1, 2.5, 3.3):
		out.append(case(f"studs-size-{size}", world=[floor(), studs(Size=v3(size, 1, size), CFrame=cf(0, 0.5, 0))],
			cam=camera((0.6 * size + 0.5, 1.2 + size * 0.6, -size - 0.8), (0, 1, 0), 50)))
	for label, col in (("black", (0, 0, 0)), ("white", (1, 1, 1)), ("red", (1, 0, 0))):
		out.append(case(f"studs-{label}", world=[floor(), part(Material=e("Material.Plastic"), Color=c3(*col), Size=v3(4, 2, 4),
			CFrame=cf(0, 1, 0, 0, 20, 0), TopSurface=e("SurfaceType.Studs"))], cam=CLOSE))
	out.append(case("studs-night-lamp", world=[floor(), studs(Size=v3(6, 1, 6), CFrame=cf(0, 0.5, 0)), part(Size=v3(0.3, 0.3, 0.3),
		CFrame=cf(0, 2.5, 0), Transparency=1, children=[inst("PointLight", {"Range": 8, "Brightness": 3})])],
		cam=CLOSE, light=[["ClockTime", 0]]))
	out.append(case("studs-low-sun", world=[floor(), studs(Size=v3(6, 1, 6), CFrame=cf(0, 0.5, 0))], cam=CLOSE, light=[["ClockTime", 7]]))
	out.append(case("studs-transparent-0.5", world=[floor(), studs(Size=v3(4, 2, 4), CFrame=cf(0, 1, 0), Transparency=0.5)], cam=CLOSE))
	out.append(case("studs-reflectance-0.5", world=[floor(), studs(Size=v3(4, 2, 4), CFrame=cf(0, 1, 0), Reflectance=0.5)], cam=CLOSE))
	out.append(case("studs-under-decal", world=[floor(), studs(Size=v3(4, 2, 4), CFrame=cf(0, 1, 0), children=[inst(
		"Decal", {"Texture": "rbxasset://textures/face.png", "Face": e("NormalId.Top")})])], cam=CLOSE))
	out.append(case("studs-turned-45", world=[floor(), studs(Size=v3(4, 2, 4), CFrame=cf(0, 1, 0, 0, 45, 0))], cam=CLOSE))
	out.append(case("studs-tilted-30", world=[floor(), studs(Size=v3(4, 1, 4), CFrame=cf(0, 1.5, 0, 30, 0, 0))], cam=CLOSE))
	out.append(case("studs-far-from-origin", world=[studs(Size=v3(16, 1, 16), CFrame=cf(20000, -0.5, 20000))],
		cam=camera((20000, 4, 19994), (20000, 0, 20002), 50)))
	for mat in ("Wood", "Concrete"):
		out.append(case(f"studs-on-{mat}-old-set", services=[("MaterialService", "Use2022Materials", False)], world=[floor(),
			part(Material=e(f"Material.{mat}"), Size=v3(4, 2, 4), CFrame=cf(0, 1, 0), TopSurface=e("SurfaceType.Studs"))], cam=CLOSE))
	for kind in ("Hinge", "Motor", "SteppingMotor"):
		out.append(case(f"{kind}-front-close", world=[floor(), part(Material=e("Material.Plastic"), Color=c3(0.7, 0.7, 0.7),
			Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0), FrontSurface=e(f"SurfaceType.{kind}"))], cam=camera((0.8, 2, -3.2), (0, 1.5, 0), 50)))
	# A Plastic part whose surfaces the script never sets: Instance.new's own defaults on each side
	out.append(case("plastic-default-surfaces", world=[floor(), inst("Part", {"Material": e("Material.Plastic"),
		"Color": c3(0.6, 0.6, 0.62), "Size": v3(4, 2, 4), "CFrame": cf(0, 1, 0, 0, 20, 0)})], cam=CLOSE))
	out.append(case("plastic-default-surfaces-floor", world=[inst("Part", {"Material": e("Material.Plastic"),
		"Size": v3(40, 1, 40), "CFrame": cf(0, -0.5, 0)})], cam=camera((4, 5, -6), (0, 0, 2), 50)))
	for seed in range(16, 24):
		r = rng("surfaces", seed)
		world = [floor()]
		for k in range(3):
			world.append(part(r.choice(["Part", "WedgePart"]), Material=e(f"Material.{r.choice(['Plastic', 'Plastic', 'Wood', 'Metal'])}"),
				Color=c3(round(r.random(), 2), round(r.random(), 2), 0.5), Size=v3(round(r.uniform(1, 3), 2), round(r.uniform(0.4, 2), 2), 2),
				CFrame=cf(-3 + 3 * k, 1, 0, round(r.uniform(-20, 20), 1), round(r.uniform(0, 90), 1), 0),
				**{f"{f}Surface": e(f"SurfaceType.{r.choice(TYPES)}") for f in ("Top", "Front", "Left", "Right")}))
		out.append(case(f"fuzz-{seed:02d}", world=world, cam=camera((5, 6, -8), (0, 1, 0), 50)))
	return out

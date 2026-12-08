"""Pre-2022 materials: MaterialService.Use2022Materials off, every material that has a legacy look."""

from kit import c3, camera, case, cf, e, floor, inst, part, r3, rng, v3

TITLE = "Materials (pre-2022)"
ORDER = 3

LEGACY = ["Plastic", "SmoothPlastic", "Wood", "WoodPlanks", "Slate", "Concrete", "CorrodedMetal", "DiamondPlate",
	"Foil", "Grass", "Ice", "Marble", "Granite", "Brick", "Pebble", "Sand", "Fabric", "Metal", "Cobblestone"]
OFF = [("MaterialService", "Use2022Materials", False)]
CLOSE = camera((3.2, 3.0, 4.2), (0, 1.5, 0), 50)


def cases():
	out = []
	for mat in LEGACY:
		out.append(case(f"{mat}", services=OFF, world=[floor(), part(Material=e(f"Material.{mat}"), Size=v3(3, 3, 3),
			CFrame=cf(0, 1.5, 0, 0, 20, 0))], cam=CLOSE))
		out.append(case(f"{mat}-green-floor", services=OFF, world=[floor(Material=e(f"Material.{mat}"),
			Color=c3(0.3, 0.6, 0.3))], cam=camera((0, 3, 8), (0, 0, 0), 50)))
	for seed in range(12):
		r = rng("materials-legacy", seed)
		world = [floor()]
		for k in range(3):
			world.append(part(Material=e(f"Material.{r.choice(LEGACY)}"), Color=c3(*r3(r, 0, 1)), Size=v3(2, 2, 2),
				CFrame=cf(-3 + 3 * k, 1, 0, 0, round(r.uniform(0, 90), 1), 0)))
		out.append(case(f"fuzz-{seed:02d}", services=OFF, world=world))
	return out + more()


# --- lane 2: the legacy materials under other light and views, on other shapes, coloured, reflective and transparent,
# far and tiny, at lower quality levels, and the special materials with the old set on ---


def row(mats, y=1, **props):
	return [part(Material=e(f"Material.{m}"), Size=v3(2, 2, 2), CFrame=cf(-5 + 2.5 * i, y, 0, 0, 15, 0), **props)
		for i, m in enumerate(mats)]


ROWS = [LEGACY[0:5], LEGACY[5:10], LEGACY[10:15], LEGACY[15:19]]
ROW_CAM = camera((0, 4, -9), (0, 1, 0), 55)


def more():
	out = []
	lamp = part(Size=v3(0.3, 0.3, 0.3), CFrame=cf(0, 3.5, -2.5), Transparency=1, children=[inst("PointLight",
		{"Range": 12, "Brightness": 3, "Color": c3(1, 0.85, 0.7)})])
	for i, mats in enumerate(ROWS):
		out.append(case(f"row{i}-night-lamp", services=OFF, world=[floor()] + row(mats) + [lamp], cam=ROW_CAM,
			light=[["ClockTime", 0]]))
		out.append(case(f"row{i}-low-sun", services=OFF, world=[floor()] + row(mats), cam=ROW_CAM, light=[["ClockTime", 7.2]]))
		out.append(case(f"row{i}-grazing", services=OFF, world=[floor()] + row(mats), cam=camera((0, 1.2, -14), (0, 1, 0), 40)))
		out.append(case(f"row{i}-far-floor", services=OFF, world=[floor(Size=v3(300, 1, 300), Material=e(f"Material.{mats[0]}"))]
			+ row(mats, y=1, Color=c3(0.6, 0.6, 0.6)), cam=camera((0, 6, -40), (0, 0, 40), 45)))
	for mat in ("Metal", "Plastic", "Foil", "Ice", "Marble", "DiamondPlate"):
		out.append(case(f"{mat}-reflectance-0.5", services=OFF, world=[floor(), part(Material=e(f"Material.{mat}"), Size=v3(3, 3, 3),
			CFrame=cf(0, 1.5, 0, 0, 20, 0), Reflectance=0.5)], cam=CLOSE))
	for mat in ("Ice", "Plastic", "Wood"):
		out.append(case(f"{mat}-transparent-0.5", services=OFF, world=[floor(), part(Material=e(f"Material.{mat}"), Size=v3(3, 3, 3),
			CFrame=cf(0, 1.5, 0, 0, 20, 0), Transparency=0.5), part(Size=v3(1, 4, 1), CFrame=cf(0, 2, 3), Color=c3(0.9, 0.2, 0.2))],
			cam=CLOSE))
	for shape in ("Ball", "Cylinder"):
		for mat in ("Wood", "Brick", "DiamondPlate"):
			out.append(case(f"{mat}-{shape.lower()}", services=OFF, world=[floor(), part(Shape=e(f"PartType.{shape}"),
				Material=e(f"Material.{mat}"), Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0))], cam=CLOSE))
	for mat in ("Wood", "Brick", "Concrete"):
		out.append(case(f"{mat}-wedge", services=OFF, world=[floor(), part("WedgePart", Material=e(f"Material.{mat}"), Size=v3(3, 3, 3),
			CFrame=cf(0, 1.5, 0, 0, 200, 0))], cam=CLOSE))
	for label, col in (("black", (0.05, 0.05, 0.05)), ("white", (1, 1, 1)), ("red", (1, 0, 0)), ("blue", (0, 0.2, 1))):
		out.append(case(f"colored-{label}", services=OFF, world=[floor()] + row(["Wood", "Brick", "Concrete", "Fabric", "Granite"],
			Color=c3(*col)), cam=ROW_CAM))
	for q in (1, 8, 14):
		out.append(case(f"quality-{q}", services=OFF, world=[floor()] + row(["Wood", "Brick", "Slate", "Metal", "Grass"]), cam=ROW_CAM,
			quality=q))
	out.append(case("huge-wood-block", services=OFF, world=[part(Material=e("Material.Wood"), Size=v3(120, 40, 120),
		CFrame=cf(0, -20, 0))], cam=camera((0, 6, -20), (0, 0, 10), 60)))
	out.append(case("tiny-parts", services=OFF, world=[floor()] + [part(Material=e(f"Material.{m}"), Size=v3(0.3, 0.3, 0.3),
		CFrame=cf(-0.8 + 0.4 * i, 0.15, 0)) for i, m in enumerate(["Wood", "Brick", "Slate", "Metal", "Grass"])],
		cam=camera((0, 0.8, -1.6), (0, 0.15, 0), 50)))
	for mat in ("Neon", "Glass", "ForceField"):
		out.append(case(f"{mat}-with-old-set", services=OFF, world=[floor(), part(Material=e(f"Material.{mat}"), Size=v3(3, 3, 3),
			CFrame=cf(0, 1.5, 0, 0, 20, 0), Color=c3(0.3, 0.7, 1))], cam=CLOSE))
	for seed in range(12, 24):
		r = rng("materials-legacy", seed)
		world = [floor(Material=e(f"Material.{r.choice(LEGACY)}"), Color=c3(*r3(r, 0.3, 1)))]
		for k in range(4):
			world.append(part(Shape=e(f"PartType.{r.choice(['Block', 'Block', 'Ball', 'Cylinder'])}"),
				Material=e(f"Material.{r.choice(LEGACY)}"), Color=c3(*r3(r, 0, 1)), Size=v3(*r3(r, 0.8, 3)),
				CFrame=cf(-4 + 2.7 * k, 1.5, round(r.uniform(-1, 1), 2), round(r.uniform(0, 40), 1), round(r.uniform(0, 90), 1), 0),
				Reflectance=r.choice([0, 0, 0.3])))
		out.append(case(f"fuzz-{seed:02d}", services=OFF, world=world, cam=r.choice([ROW_CAM, CLOSE, camera((6, 5, -6), (0, 1, 0), 50)]),
			light=[["ClockTime", round(r.uniform(7, 17), 2)]]))
	return out

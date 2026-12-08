"""Pre-2022 materials: MaterialService.Use2022Materials off, every material that has a legacy look."""

from kit import camera, case, cf, c3, e, floor, part, rng, r3, v3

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
	return out

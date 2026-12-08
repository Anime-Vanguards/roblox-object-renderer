"""Legacy SurfaceTypes (Studs, Inlet, Universal, Glue, Weld, Hinge, Motor, SteppingMotor) on Plastic and other
materials, each face, at a distance and up close."""

from kit import camera, case, cf, c3, e, floor, part, rng, v3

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
	return out

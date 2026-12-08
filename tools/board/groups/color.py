"""Color3 extremes and near-black/near-white steps, Transparency 0, 0.01, 0.5, 0.99 and 1 on plain and textured
materials, and Reflectance 0 to 1."""

from kit import camera, case, cf, c3, e, floor, part, rgb, rng, r3, v3

TITLE = "Colour, transparency, reflectance"
ORDER = 5

CLOSE = camera((3.2, 3.0, 4.2), (0, 1.5, 0), 50)
EXTREMES = [(0, 0, 0), (255, 255, 255), (255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0), (0, 255, 255),
	(255, 0, 255), (1, 1, 1), (2, 2, 2), (4, 4, 4), (254, 254, 254), (253, 253, 253), (128, 128, 128), (127, 127, 127),
	(17, 34, 51), (250, 128, 5), (1, 0, 0), (0, 1, 0), (0, 0, 1)]


def cases():
	out = []
	for c in EXTREMES:
		name = "rgb-" + "-".join(str(x) for x in c)
		out.append(case(name, world=[floor(), part(Color=rgb(*c), Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0, 0, 20, 0))],
			cam=CLOSE))
		out.append(case(f"{name}-neon", world=[floor(), part(Material=e("Material.Neon"), Color=rgb(*c), Size=v3(3, 3, 3),
			CFrame=cf(0, 1.5, 0, 0, 20, 0))], cam=CLOSE))
	for mat in ["SmoothPlastic", "Plastic", "Concrete", "Metal", "Wood", "Glass", "Neon", "Fabric"]:
		for t in (0.01, 0.25, 0.5, 0.75, 0.99, 1):
			out.append(case(f"{mat}-transparency-{t}", world=[floor(), part(Color=c3(0.2, 0.4, 0.9), Size=v3(4, 4, 0.5),
				CFrame=cf(0, 2, 2), Material=e(f"Material.{mat}"), Transparency=t),
				part(Color=c3(0.9, 0.3, 0.1), Size=v3(2, 2, 2), CFrame=cf(0, 1, -1))],
				cam=camera((0, 2.5, 9), (0, 1.5, 0), 50)))
	for mat in ["SmoothPlastic", "Plastic", "Metal", "Marble", "Glass", "Foil", "Ice", "DiamondPlate"]:
		for refl in (0, 0.1, 0.5, 0.9, 1):
			out.append(case(f"{mat}-reflectance-{refl}", world=[floor(Color=c3(0.3, 0.5, 0.3)),
				part(Material=e(f"Material.{mat}"), Color=c3(0.5, 0.5, 0.5), Reflectance=refl, Shape=e("PartType.Ball"),
					Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0))], cam=CLOSE))
	for seed in range(40):
		r = rng("color", seed)
		world = [floor()]
		for k in range(4):
			world.append(part(Color=c3(*r3(r, 0, 1, 3)), Transparency=r.choice([0, 0, 0.01, 0.3, 0.5, 0.8, 0.99]),
				Reflectance=r.choice([0, 0, 0.2, 0.6, 1]), Material=e("Material." + r.choice(["SmoothPlastic", "Plastic",
				"Metal", "Neon", "Glass", "Concrete"])), Size=v3(*r3(r, 0.5, 3)),
				CFrame=cf(round(r.uniform(-3, 3), 2), round(r.uniform(0.5, 2.5), 2), round(r.uniform(-3, 3), 2),
					0, round(r.uniform(0, 180), 1), 0)))
		out.append(case(f"fuzz-{seed:02d}", world=world))
	return out

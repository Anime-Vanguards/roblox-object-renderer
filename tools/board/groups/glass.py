"""Glass: refraction of what is behind it, layers of glass, glass over Neon and sky, tinted, transparent and
reflective glass; and the ForceField material."""

from kit import camera, case, cf, c3, e, floor, part, rng, r3, v3

TITLE = "Glass and ForceField"
ORDER = 8

FRONT = camera((0, 2.5, 9), (0, 2, 0), 50)


def backdrop():
	"""Stripes behind the glass, so refraction shows."""
	return [part(Color=c3(*(1, 0.2, 0.2) if k % 2 else (0.1, 0.1, 0.9)), Size=v3(0.6, 6, 0.2), CFrame=cf(-3 + k * 0.6, 3, -3))
		for k in range(11)]


def cases():
	out = []
	for mat in ("Glass", "ForceField"):
		for t in (0, 0.3, 0.6, 0.9):
			for shape in ("Block", "Ball", "Cylinder"):
				out.append(case(f"{mat}-{shape}-t{t}", world=[floor()] + backdrop() + [part(Material=e(f"Material.{mat}"),
					Shape=e(f"PartType.{shape}"), Color=c3(0.6, 0.8, 1), Transparency=t, Size=v3(3, 3, 3), CFrame=cf(0, 2, 0))],
					cam=FRONT))
		for col in [(1, 1, 1), (1, 0, 0), (0, 0, 0), (0.2, 1, 0.4)]:
			out.append(case(f"{mat}-tint-{'-'.join(str(x) for x in col)}", world=[floor()] + backdrop() + [
				part(Material=e(f"Material.{mat}"), Color=c3(*col), Size=v3(4, 4, 0.5), CFrame=cf(0, 2, 0))], cam=FRONT))
		out.append(case(f"{mat}-layers", world=[floor()] + backdrop() + [part(Material=e(f"Material.{mat}"),
			Color=c3(0.7, 0.9, 1), Transparency=0.3, Size=v3(4, 4, 0.2), CFrame=cf(0.5 * k, 2, k * 0.8)) for k in range(4)],
			cam=FRONT))
		out.append(case(f"{mat}-over-sky", world=[part(Material=e(f"Material.{mat}"), Color=c3(0.7, 0.9, 1), Size=v3(4, 4, 0.5),
			CFrame=cf(0, 6, 0))], cam=camera((0, 4, 8), (0, 7, 0), 50)))
		out.append(case(f"{mat}-over-neon", world=[floor(), part(Material=e("Material.Neon"), Color=c3(1, 0.3, 0),
			Size=v3(1, 1, 1), CFrame=cf(0, 2, -2)), part(Material=e(f"Material.{mat}"), Size=v3(4, 4, 0.5), CFrame=cf(0, 2, 0))],
			cam=FRONT))
		out.append(case(f"{mat}-reflectance", world=[floor()] + backdrop() + [part(Material=e(f"Material.{mat}"),
			Reflectance=0.6, Size=v3(4, 4, 0.5), CFrame=cf(0, 2, 0))], cam=FRONT))
		out.append(case(f"{mat}-thin-sheet", world=[floor()] + backdrop() + [part(Material=e(f"Material.{mat}"),
			Size=v3(4, 4, 0.05), CFrame=cf(0, 2, 0, 0, 35, 0))], cam=FRONT))
	for seed in range(30):
		r = rng("glass", seed)
		world = [floor()] + backdrop()
		for _ in range(3):
			world.append(part(Material=e("Material." + r.choice(["Glass", "Glass", "ForceField"])), Color=c3(*r3(r, 0, 1)),
				Transparency=r.choice([0, 0.2, 0.5, 0.8]), Shape=e("PartType." + r.choice(["Block", "Ball", "Cylinder"])),
				Size=v3(*r3(r, 0.5, 3)), CFrame=cf(*r3(r, -2, 2), *r3(r, -60, 60, 1))))
		out.append(case(f"fuzz-{seed:02d}", world=world, cam=FRONT))
	return out

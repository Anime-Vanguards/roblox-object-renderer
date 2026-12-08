"""Transparent parts in front of, behind and through each other: sorting order, intersections, nested parts, a camera
looking through many layers, and transparent parts against Neon and Glass."""

from kit import camera, case, cf, c3, e, floor, part, rng, r3, v3

TITLE = "Transparency sorting"
ORDER = 6

FRONT = camera((0, 2.5, 10), (0, 2, 0), 50)


def pane(color, z, t=0.5, mat="SmoothPlastic", x=0, size=(4, 4, 0.2), rot=0):
	return part(Color=c3(*color), Transparency=t, Material=e(f"Material.{mat}"), Size=v3(*size), CFrame=cf(x, 2, z, 0, rot, 0))


def cases():
	out = []
	cols = [(1, 0.1, 0.1), (0.1, 1, 0.1), (0.1, 0.1, 1), (1, 1, 0.1), (1, 0.1, 1)]
	for n in (2, 3, 5):
		for t in (0.2, 0.5, 0.8):
			out.append(case(f"stack-{n}-t{t}", world=[floor()] + [pane(cols[k], -k * 1.2, t, x=k * 0.6) for k in range(n)],
				cam=FRONT))
	for mat in ("SmoothPlastic", "Glass", "Neon", "ForceField"):
		out.append(case(f"crossed-{mat}", world=[floor(), pane((1, 0.2, 0.2), 0, 0.5, mat, size=(4, 4, 0.2), rot=45),
			pane((0.2, 0.2, 1), 0, 0.5, mat, size=(4, 4, 0.2), rot=-45)], cam=FRONT))
		out.append(case(f"box-in-box-{mat}", world=[floor(), part(Color=c3(0.2, 0.8, 1), Transparency=0.6,
			Material=e(f"Material.{mat}"), Size=v3(4, 4, 4), CFrame=cf(0, 2, 0)), part(Color=c3(1, 0.5, 0), Transparency=0.3,
			Size=v3(2, 2, 2), CFrame=cf(0, 2, 0, 0, 30, 0))], cam=camera((5, 4, 7), (0, 2, 0), 50)))
	out.append(case("ball-through-pane", world=[floor(), pane((0.9, 0.9, 0.9), 0, 0.5), part(Shape=e("PartType.Ball"),
		Color=c3(1, 0.2, 0.2), Transparency=0.5, Size=v3(3, 3, 3), CFrame=cf(0, 2, 0))], cam=FRONT))
	out.append(case("camera-in-transparent-part", world=[floor(), part(Color=c3(0.3, 0.6, 1), Transparency=0.5,
		Size=v3(10, 10, 10), CFrame=cf(0, 2, 10)), part(Size=v3(2, 2, 2), CFrame=cf(0, 1, 0))], cam=FRONT))
	out.append(case("big-and-small", world=[floor(), part(Color=c3(0.2, 1, 0.2), Transparency=0.5, Size=v3(30, 6, 0.2),
		CFrame=cf(0, 3, -4)), pane((1, 0.2, 0.2), 1, 0.5, size=(1, 1, 1))], cam=FRONT))
	for d in (0.001, 0.01, 0.05):
		out.append(case(f"coplanar-transparent-{d}", world=[floor(), pane((1, 0.1, 0.1), 0, 0.5),
			pane((0.1, 0.1, 1), -d, 0.5)], cam=FRONT))
		out.append(case(f"coplanar-opaque-{d}", world=[floor(), pane((1, 0.1, 0.1), 0, 0),
			pane((0.1, 0.1, 1), -d, 0, x=0.5)], cam=FRONT))
	for seed in range(40):
		r = rng("sorting", seed)
		world = [floor()]
		for k in range(r.randint(3, 7)):
			world.append(part(Color=c3(*r3(r, 0, 1)), Transparency=round(r.uniform(0.1, 0.9), 2),
				Material=e("Material." + r.choice(["SmoothPlastic", "Glass", "Neon", "Plastic"])),
				Shape=e("PartType." + r.choice(["Block", "Ball", "Cylinder"])), Size=v3(*r3(r, 0.5, 4)),
				CFrame=cf(*r3(r, -2, 2), *r3(r, -90, 90, 1))))
		out.append(case(f"fuzz-{seed:02d}", world=world, cam=camera((5, 4, 7), (0, 1.5, 0), 50)))
	return out

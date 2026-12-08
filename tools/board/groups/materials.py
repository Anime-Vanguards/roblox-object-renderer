"""Every 2022 material on a block and a ball, under the default sun, a low sun, a point light at night and seen at a
grazing angle; plus a seeded mix of material, colour, size and light."""

from kit import MATERIALS_2022, MATERIALS_SPECIAL, camera, case, cf, c3, e, floor, inst, lighting, part, rng, r3, v3

TITLE = "Materials (2022)"
ORDER = 2

CLOSE = camera((3.2, 3.0, 4.2), (0, 1.5, 0), 50)
GRAZE = camera((0, 0.25, 7), (0, 0.1, -2), 45)


def block(mat, color=(0.64, 0.64, 0.64), size=(3, 3, 3), at=None):
	return part(Material=e(f"Material.{mat}"), Color=c3(*color), Size=v3(*size), CFrame=at or cf(0, size[1] / 2, 0, 0, 20, 0))


def cases():
	out = []
	for mat in MATERIALS_2022 + MATERIALS_SPECIAL:
		out.append(case(f"{mat}", world=[floor(), block(mat)], cam=CLOSE))
		out.append(case(f"{mat}-ball-red", world=[floor(), part(Shape=e("PartType.Ball"), Material=e(f"Material.{mat}"),
			Color=c3(0.8, 0.15, 0.1), Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0))], cam=CLOSE))
		out.append(case(f"{mat}-low-sun", world=[floor(), block(mat, (0.9, 0.85, 0.7))], cam=CLOSE,
			light=lighting(ClockTime=17.6)))
		out.append(case(f"{mat}-floor-grazing", world=[floor(Material=e(f"Material.{mat}"), Color=c3(0.5, 0.55, 0.6))],
			cam=GRAZE))
	for mat in MATERIALS_2022[:20]:
		out.append(case(f"{mat}-night-pointlight", world=[floor(), block(mat, (0.7, 0.7, 0.7)), part(Size=v3(0.2, 0.2, 0.2),
			CFrame=cf(2.5, 3.5, 2.5), Transparency=1, children=[inst("PointLight", {"Range": 12, "Brightness": 3})])],
			cam=CLOSE, light=lighting(ClockTime=0, OutdoorAmbient=c3(0.1, 0.1, 0.1), Ambient=c3(0.05, 0.05, 0.05))))
	for seed in range(40):
		r = rng("materials", seed)
		world = [floor(Material=e(f"Material.{r.choice(MATERIALS_2022)}"))]
		for k in range(3):
			size = r3(r, 0.5, 3.5)
			world.append(block(r.choice(MATERIALS_2022 + MATERIALS_SPECIAL), tuple(r3(r, 0, 1)), tuple(size),
				cf(-3 + 3 * k, size[1] / 2, round(r.uniform(-1, 1), 2), 0, round(r.uniform(0, 90), 1), 0)))
		out.append(case(f"fuzz-{seed:02d}", world=world, light=lighting(ClockTime=round(r.uniform(7, 18), 2))))
	return out

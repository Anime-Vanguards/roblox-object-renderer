"""Neon at every brightness of colour, size and distance, with and without a BloomEffect, by day and at night, and
transparent Neon."""

from kit import camera, case, cf, c3, e, floor, inst, lighting, part, rng, r3, v3

TITLE = "Neon and bloom"
ORDER = 7

CLOSE = camera((3.2, 3.0, 4.2), (0, 1.5, 0), 50)
NIGHT = lighting(ClockTime=0, OutdoorAmbient=c3(0.1, 0.1, 0.12), Ambient=c3(0.05, 0.05, 0.05))


def bloom(intensity=1, size=24, threshold=2):
	return inst("BloomEffect", {"Intensity": intensity, "Size": size, "Threshold": threshold}, parent="Lighting")


def neon(color, size=(2, 2, 2), at=None, t=0, shape="Block"):
	return part(Material=e("Material.Neon"), Color=c3(*color), Size=v3(*size), CFrame=at or cf(0, size[1] / 2, 0, 0, 20, 0),
		Transparency=t, Shape=e(f"PartType.{shape}"))


def cases():
	out = []
	cols = {"white": (1, 1, 1), "red": (1, 0, 0), "cyan": (0, 1, 1), "dim": (0.2, 0.2, 0.2), "orange": (1, 0.5, 0)}
	for name, col in cols.items():
		out.append(case(f"{name}", world=[floor(), neon(col)], cam=CLOSE))
		out.append(case(f"{name}-night", world=[floor(), neon(col)], cam=CLOSE, light=NIGHT))
		out.append(case(f"{name}-bloom", world=[floor(), neon(col), bloom()], cam=CLOSE))
		out.append(case(f"{name}-bloom-night", world=[floor(), neon(col), bloom()], cam=CLOSE, light=NIGHT))
		out.append(case(f"{name}-thin-bar", world=[floor(), neon(col, (6, 0.1, 0.1), cf(0, 1, 0, 0, 30, 0)), bloom(1, 40, 0.8)],
			cam=CLOSE, light=NIGHT))
		out.append(case(f"{name}-far", world=[floor(Size=v3(400, 1, 400)), neon(col, (2, 2, 2), cf(0, 1, -150))],
			cam=camera((0, 3, 10), (0, 1, -150), 50), light=NIGHT))
	for t in (0.1, 0.5, 0.9):
		out.append(case(f"transparent-{t}", world=[floor(), neon((1, 0.3, 0), t=t), part(Size=v3(1, 4, 1), CFrame=cf(0, 2, -2))],
			cam=CLOSE))
	for intensity, size, threshold in [(0.4, 24, 2), (1, 8, 0.8), (1, 56, 0.8), (3, 24, 0.5), (1, 24, 4), (0, 24, 2)]:
		out.append(case(f"bloom-{intensity}-{size}-{threshold}", world=[floor(), neon((0.2, 0.6, 1)),
			neon((1, 0.9, 0.6), (0.6, 0.6, 0.6), cf(2, 0.3, 1), shape="Ball"), bloom(intensity, size, threshold)], cam=CLOSE,
			light=NIGHT))
	out.append(case("bright-white-part-bloom", world=[floor(Color=c3(1, 1, 1)), part(Color=c3(1, 1, 1), Size=v3(3, 3, 3),
		CFrame=cf(0, 1.5, 0)), bloom(1, 24, 0.8)], cam=CLOSE))
	for seed in range(30):
		r = rng("neon", seed)
		world = [floor()] + [neon(tuple(r3(r, 0, 1)), tuple(r3(r, 0.2, 2.5)), cf(*r3(r, -3, 3), 0, round(r.uniform(0, 90), 1), 0),
			r.choice([0, 0, 0.5]), r.choice(["Block", "Ball", "Cylinder"])) for _ in range(4)]
		if r.random() < 0.6:
			world.append(bloom(round(r.uniform(0.2, 2), 2), r.randint(4, 56), round(r.uniform(0.6, 3), 2)))
		out.append(case(f"fuzz-{seed:02d}", world=world, light=lighting(ClockTime=r.choice([0, 6.5, 12, 18.2]))))
	return out

"""Part shapes: Block, Ball, Cylinder, Wedge, CornerWedge and Truss at tiny, huge and odd sizes, rotated, and seen at
grazing angles."""

from kit import CAM, CAM_LOW, CAM_TOP, camera, case, cf, e, floor, part, rng, r3, v3, c3

TITLE = "Part shapes"
ORDER = 1

SHAPES = [
	("block", "Part", {"Shape": e("PartType.Block")}),
	("ball", "Part", {"Shape": e("PartType.Ball")}),
	("cylinder", "Part", {"Shape": e("PartType.Cylinder")}),
	("wedge-shape", "Part", {"Shape": e("PartType.Wedge")}),
	("cornerwedge-shape", "Part", {"Shape": e("PartType.CornerWedge")}),
	("wedgepart", "WedgePart", {}),
	("cornerwedgepart", "CornerWedgePart", {}),
	("truss", "TrussPart", {}),
]


def shape(cls, props, size, at, color=(0.64, 0.64, 0.64)):
	return part(cls, Size=v3(*size), CFrame=at, Color=c3(*color), **props)


def cases():
	out = []
	for name, cls, props in SHAPES:
		size = (2, 2, 2) if cls != "TrussPart" else (2, 6, 2)
		out.append(case(f"{name}", world=[floor(), shape(cls, props, size, cf(0, size[1] / 2, 0))]))
		out.append(case(f"{name}-rotated", world=[floor(), shape(cls, props, (3, 2, 1.5), cf(0, 2, 0, 30, 45, 15),
			(0.8, 0.3, 0.2))]))
		out.append(case(f"{name}-tiny", world=[floor(), shape(cls, props, (0.05, 0.05, 0.05), cf(0, 0.5, 0))],
			cam=camera((0.6, 0.8, 0.9), (0, 0.5, 0), 40)))
		out.append(case(f"{name}-huge", world=[shape(cls, props, (400, 300, 200), cf(0, 0, -260))],
			cam=camera((0, 20, 120), (0, 0, -260), 70)))
		out.append(case(f"{name}-thin", world=[floor(), shape(cls, props, (6, 0.05, 4), cf(0, 1, 0, 0, 20, 0))],
			cam=CAM_LOW))
		out.append(case(f"{name}-long", world=[floor(), shape(cls, props, (0.2, 0.2, 40), cf(0, 1, 0, 0, 35, 0))]))
		out.append(case(f"{name}-grazing", world=[floor(), shape(cls, props, (8, 0.4, 8), cf(0, 0.2, 0))],
			cam=camera((0, 0.45, 14), (0, 0.2, 0), 50)))
		out.append(case(f"{name}-top", world=[floor(), shape(cls, props, (3, 2, 3), cf(0, 1, 0, 0, 10, 0))], cam=CAM_TOP))
	# a fuzz set: a few shapes of random size, rotation and colour on the floor
	for seed in range(24):
		r = rng("shapes", seed)
		world = [floor()]
		for k in range(r.randint(2, 5)):
			name, cls, props = r.choice(SHAPES)
			size = [round(r.uniform(0.3, 4), 2) for _ in range(3)]
			at = cf(round(r.uniform(-4, 4), 2), round(r.uniform(0.5, 3), 2), round(r.uniform(-4, 4), 2),
				*[round(r.uniform(-180, 180), 1) for _ in range(3)])
			world.append(shape(cls, props, size, at, tuple(r3(r, 0.05, 1))))
		out.append(case(f"fuzz-{seed:02d}", world=world))
	return out

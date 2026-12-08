"""The camera: FieldOfView from 1 to 120, the near plane cutting through a part, straight up and straight down,
scenes far from the origin (float precision), and odd aspect ratios and picture sizes."""

from kit import camera, case, cf, c3, e, floor, part, rng, v3

TITLE = "Camera, precision and picture size"
ORDER = 27


def scene(o=(0, 0, 0)):
	x, y, z = o
	return [part(Name="Floor", Size=v3(64, 1, 64), CFrame=cf(x, y - 0.5, z)),
		part(Size=v3(2, 3, 2), CFrame=cf(x - 2, y + 1.5, z, 0, 20, 0), Color=c3(0.9, 0.3, 0.2)),
		part(Shape=e("PartType.Ball"), Size=v3(2, 2, 2), CFrame=cf(x + 1.5, y + 1, z + 1), Color=c3(0.2, 0.4, 0.9)),
		part(Size=v3(0.1, 4, 0.1), CFrame=cf(x + 0.5, y + 2, z - 1), Color=c3(0.1, 0.1, 0.1)),
		part(Size=v3(3, 0.05, 3), CFrame=cf(x, y + 0.025, z + 3), Color=c3(1, 1, 0.2))]


def view(o=(0, 0, 0), fov=50, dist=1.0):
	x, y, z = o
	return camera((x + 6 * dist, y + 4 * dist, z + 8 * dist), (x, y + 1.2, z), fov)


def cases():
	out = []
	for fov in (1, 5, 20, 50, 70, 90, 110, 120):
		dist = 50 / fov if fov < 50 else 1.0
		out.append(case(f"fov-{fov}", world=scene(), cam=view(fov=fov, dist=dist)))
	for d in (0.05, 0.1, 0.3):
		out.append(case(f"near-plane-{d}", world=scene(), cam=camera((-2, 1.5, 1 + d), (-2, 1.5, -5), 70)))
	out.append(case("inside-part", world=scene(), cam=camera((-2, 1.5, 0), (5, 1, 3), 70)))
	out.append(case("straight-down", world=scene(), cam=camera((0, 12, 0.001), (0, 0, 0), 60)))
	out.append(case("straight-up", world=scene(), cam=camera((0.5, 0.5, -1), (0.5, 10, -0.999), 70)))
	for far in (1e3, 1e4, 5e4, 1e5, 1e6):
		for axis, o in (("x", (far, 0, 0)), ("y", (0, far, 0)), ("xz", (far, 0, -far))):
			out.append(case(f"far-{axis}-{int(far)}", world=scene(o), cam=view(o)))
	for w, h in [(320, 240), (1280, 720), (240, 640), (1000, 200), (480, 480), (853, 361)]:
		out.append(case(f"size-{w}x{h}", world=scene(), cam=view(), size=(w, h)))
		out.append(case(f"size-{w}x{h}-fov90", world=scene(), cam=view(fov=90), size=(w, h)))
	for seed in range(30):
		r = rng("camera", seed)
		fov = round(r.uniform(10, 110), 1)
		o = (round(r.uniform(-2e4, 2e4), 1), round(r.uniform(-200, 200), 1), round(r.uniform(-2e4, 2e4), 1))
		out.append(case(f"fuzz-{seed:02d}", world=scene(o), cam=view(o, fov, round(r.uniform(0.4, 3), 2))))
	return out

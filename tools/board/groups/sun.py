"""The sun and the clock: a ClockTime sweep through dawn, noon, dusk and night, GeographicLatitude from pole to pole,
and the sun's light on a test scene of every shape."""

from kit import camera, case, cf, c3, e, floor, lighting, part, rng, v3

TITLE = "Sun, clock and latitude"
ORDER = 14

VIEW = camera((8, 6, 10), (0, 1.5, 0), 55)
UP = camera((8, 3, 10), (0, 8, 0), 70)


def scene():
	return [floor(Color=c3(0.55, 0.6, 0.5)), part(Size=v3(2, 4, 2), CFrame=cf(-3, 2, 0), Color=c3(0.9, 0.9, 0.9)),
		part(Shape=e("PartType.Ball"), Size=v3(3, 3, 3), CFrame=cf(1, 1.5, 0), Color=c3(0.9, 0.3, 0.2)),
		part(Size=v3(1, 0.5, 6), CFrame=cf(4, 0.25, -1, 0, 30, 0), Color=c3(0.2, 0.4, 0.9))]


def cases():
	out = []
	for t in [0, 3, 5.5, 6, 6.25, 6.5, 7, 8, 10, 12, 14, 16, 17.5, 17.8, 18, 18.2, 18.5, 19, 21, 23.9]:
		out.append(case(f"clock-{t}", world=scene(), cam=VIEW, light=lighting(ClockTime=t)))
		out.append(case(f"clock-{t}-sky", world=scene(), cam=UP, light=lighting(ClockTime=t)))
	for lat in [-90, -60, -23.5, 0, 23.5, 41.7, 66.5, 90]:
		for t in (8, 12, 17):
			out.append(case(f"latitude-{lat}-clock-{t}", world=scene(), cam=VIEW, light=lighting(ClockTime=t,
				GeographicLatitude=lat)))
	for seed in range(30):
		r = rng("sun", seed)
		out.append(case(f"fuzz-{seed:02d}", world=scene(), cam=r.choice([VIEW, UP]), light=lighting(
			ClockTime=round(r.uniform(0, 24), 3), GeographicLatitude=round(r.uniform(-90, 90), 1))))
	return out

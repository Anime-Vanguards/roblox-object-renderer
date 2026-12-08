"""Atmosphere (Density, Offset, Color, Decay, Glare, Haze) and legacy fog (FogStart, FogEnd, FogColor), with
distance markers so the falloff shows, by day, at dusk and at night."""

from kit import camera, case, cf, c3, floor, inst, lighting, part, rng, r3, v3

TITLE = "Atmosphere and fog"
ORDER = 18

VIEW = camera((0, 4, 12), (0, 3, -40), 60)


def scene():
	"""A long floor with posts every 20 studs, so distance reads as a gradient."""
	posts = [part(Size=v3(2, 6, 2), CFrame=cf((-1) ** k * 4, 3, -20 * k), Color=c3(0.9, 0.9, 0.9)) for k in range(12)]
	return [floor(Size=v3(80, 1, 600), CFrame=cf(0, -0.5, -200))] + posts


def atmo(**props):
	base = {"Density": 0.3, "Offset": 0.25, "Color": c3(0.78, 0.67, 0.42), "Decay": c3(0.36, 0.24, 0.17), "Glare": 0,
		"Haze": 0}
	base.update(props)
	return inst("Atmosphere", base, parent="Lighting")


SWEEPS = {
	"Density": [0, 0.1, 0.3, 0.6, 1],
	"Offset": [0, 0.5, 1],
	"Haze": [0, 1, 3, 10],
	"Glare": [0, 1, 5, 10],
	"Color": [c3(1, 1, 1), c3(0, 0, 0), c3(0.3, 0.5, 1)],
	"Decay": [c3(1, 1, 1), c3(0, 0, 0), c3(1, 0.2, 0.1)],
}


def cases():
	out = []
	for prop, values in SWEEPS.items():
		for v in values:
			name = v if not isinstance(v, dict) else "-".join(str(x) for x in v["$c3"])
			out.append(case(f"atmosphere-{prop}-{name}", world=scene() + [atmo(**{prop: v})], cam=VIEW))
	for t in (6.2, 12, 17.9, 0):
		out.append(case(f"atmosphere-clock-{t}", world=scene() + [atmo(Haze=2, Glare=2)], cam=VIEW, light=lighting(ClockTime=t)))
		out.append(case(f"atmosphere-toward-sun-{t}", world=scene() + [atmo(Haze=1, Glare=4)],
			cam=camera((0, 4, 0), (-30, 8, 60), 70), light=lighting(ClockTime=t)))
	for start, end in [(0, 50), (0, 150), (40, 120), (100, 101), (0, 1), (0, 1000)]:
		out.append(case(f"fog-{start}-{end}", world=scene(), cam=VIEW, light=lighting(FogStart=start, FogEnd=end,
			FogColor=c3(0.6, 0.7, 0.8))))
	out.append(case("fog-red", world=scene(), cam=VIEW, light=lighting(FogStart=0, FogEnd=120, FogColor=c3(1, 0, 0))))
	out.append(case("fog-with-atmosphere", world=scene() + [atmo()], cam=VIEW, light=lighting(FogStart=0, FogEnd=80)))
	out.append(case("fog-night", world=scene(), cam=VIEW, light=lighting(ClockTime=0, FogStart=0, FogEnd=100,
		FogColor=c3(0.1, 0.1, 0.2))))
	for seed in range(30):
		r = rng("atmosphere", seed)
		world = scene() + [atmo(Density=round(r.random(), 3), Offset=round(r.random(), 3), Haze=round(r.uniform(0, 10), 2),
			Glare=round(r.uniform(0, 10), 2), Color=c3(*r3(r, 0, 1)), Decay=c3(*r3(r, 0, 1)))]
		out.append(case(f"fuzz-{seed:02d}", world=world, cam=VIEW, light=lighting(ClockTime=round(r.uniform(5, 19), 2))))
	return out

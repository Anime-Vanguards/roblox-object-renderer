"""The sky: the default sky by time of day, a Sky with skybox faces, sun and moon sizes and textures, StarCount,
CelestialBodiesShown, Clouds, and the sky through Atmosphere. Skybox images are the client's own rbxasset:// files."""

from kit import camera, case, c3, floor, inst, lighting, rng

TITLE = "Sky"
ORDER = 19

UP = camera((0, 2, 0), (10, 12, -20), 70)
SUN = camera((0, 2, 0), (-20, 25, 25), 60)
FACES = ["SkyboxBk", "SkyboxDn", "SkyboxFt", "SkyboxLf", "SkyboxRt", "SkyboxUp"]
IMAGES = ["rbxasset://textures/SurfacesDefault.png", "rbxasset://textures/face.png", "rbxasset://sky/moon.jpg",
	"rbxasset://sky/sun.jpg"]


def sky(**props):
	return inst("Sky", props, parent="Lighting")


def cases():
	out = []
	for t in (0, 5.8, 6.3, 9, 12, 15, 17.9, 18.3, 21):
		out.append(case(f"default-{t}", world=[floor()], cam=UP, light=lighting(ClockTime=t)))
		out.append(case(f"sky-object-{t}", world=[floor(), sky()], cam=UP, light=lighting(ClockTime=t)))
	for k, img in enumerate(IMAGES):
		out.append(case(f"skybox-{k}", world=[floor(), sky(**{f: img for f in FACES})], cam=UP))
	out.append(case("skybox-mixed", world=[floor(), sky(**{f: IMAGES[i % len(IMAGES)] for i, f in enumerate(FACES)})], cam=UP))
	for size in (1, 11, 21, 60):
		out.append(case(f"sun-size-{size}", world=[floor(), sky(SunAngularSize=size)], cam=SUN))
		out.append(case(f"moon-size-{size}", world=[floor(), sky(MoonAngularSize=size)], cam=SUN, light=lighting(ClockTime=2)))
	out.append(case("sun-texture", world=[floor(), sky(SunTextureId="rbxasset://textures/face.png", SunAngularSize=30)], cam=SUN))
	out.append(case("celestial-hidden", world=[floor(), sky(CelestialBodiesShown=False)], cam=SUN))
	for stars in (0, 500, 3000, 5000):
		out.append(case(f"stars-{stars}", world=[floor(), sky(StarCount=stars)], cam=UP, light=lighting(ClockTime=0)))
	out.append(case("sky-with-atmosphere", world=[floor(), sky(), inst("Atmosphere", {"Density": 0.4, "Haze": 2},
		parent="Lighting")], cam=UP))
	out.append(case("skybox-with-atmosphere", world=[floor(), sky(**{f: IMAGES[0] for f in FACES}), inst("Atmosphere",
		{"Density": 0.4, "Haze": 2}, parent="Lighting")], cam=UP))
	out.append(case("straight-up", world=[floor()], cam=camera((0, 2, 0), (0.01, 50, 0), 70)))
	out.append(case("horizon", world=[], cam=camera((0, 2, 0), (0, 2, -50), 70)))
	for cover, density in [(0.3, 0.5), (0.6, 0.7), (0.9, 0.3), (1, 1)]:
		for t in (12, 17.8):
			out.append(case(f"clouds-{cover}-{density}-clock-{t}", world=[floor(), inst("Clouds", {"Cover": cover,
				"Density": density}, parent="Terrain")], cam=UP, light=lighting(ClockTime=t)))
	out.append(case("clouds-colored", world=[floor(), inst("Clouds", {"Cover": 0.7, "Color": c3(1, 0.6, 0.6)},
		parent="Terrain")], cam=UP))
	for seed in range(20):
		r = rng("sky", seed)
		props = {"SunAngularSize": round(r.uniform(1, 40), 1), "MoonAngularSize": round(r.uniform(1, 40), 1),
			"StarCount": r.randint(0, 5000), "CelestialBodiesShown": r.random() < 0.8}
		if r.random() < 0.4:
			props.update({f: r.choice(IMAGES) for f in FACES})
		out.append(case(f"fuzz-{seed:02d}", world=[floor(), sky(**props)], cam=r.choice([UP, SUN]),
			light=lighting(ClockTime=round(r.uniform(0, 24), 2), GeographicLatitude=round(r.uniform(-60, 60), 1))))
	return out

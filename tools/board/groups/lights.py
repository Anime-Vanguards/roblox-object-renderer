"""Local lights: PointLight, SpotLight (Angle, Face) and SurfaceLight, Range, Brightness, Color, Shadows on and off,
lights inside parts, many lights at once; at night so the light is what draws."""

from kit import camera, case, cf, c3, e, floor, inst, lighting, part, rng, r3, v3

TITLE = "Local lights"
ORDER = 16

NIGHT = lighting(ClockTime=0, OutdoorAmbient=c3(0.05, 0.05, 0.06), Ambient=c3(0.02, 0.02, 0.02), Brightness=0)
DUSK = lighting(ClockTime=18.3)
VIEW = camera((7, 6, 9), (0, 1, 0), 55)


def scene():
	return [floor(Color=c3(0.8, 0.8, 0.8)), part(Size=v3(1, 3, 1), CFrame=cf(1.5, 1.5, -1)),
		part(Shape=e("PartType.Ball"), Size=v3(1.5, 1.5, 1.5), CFrame=cf(-2, 0.75, 1), Color=c3(0.9, 0.3, 0.2)),
		part(Size=v3(8, 4, 0.5), CFrame=cf(0, 2, -4), Color=c3(0.5, 0.6, 0.9))]


def holder(light, at=(0, 3, 0), rot=(0, 0, 0), visible=False):
	return part(Size=v3(0.3, 0.3, 0.3), CFrame=cf(*at, *rot), Transparency=0 if visible else 1, children=[light])


def point(**props):
	return inst("PointLight", {"Range": 12, "Brightness": 2, **props})


def spot(**props):
	return inst("SpotLight", {"Range": 14, "Brightness": 3, "Angle": 60, "Face": e("NormalId.Bottom"), **props})


def surface(**props):
	return inst("SurfaceLight", {"Range": 12, "Brightness": 3, "Angle": 90, "Face": e("NormalId.Bottom"), **props})


def cases():
	out = []
	for rng_ in (2, 8, 16, 60):
		out.append(case(f"point-range-{rng_}", world=scene() + [holder(point(Range=rng_))], cam=VIEW, light=NIGHT))
	for b in (0.1, 1, 5, 40):
		out.append(case(f"point-brightness-{b}", world=scene() + [holder(point(Brightness=b))], cam=VIEW, light=NIGHT))
	for col in [(1, 0, 0), (0, 1, 0.5), (1, 0.8, 0.4)]:
		out.append(case(f"point-color-{'-'.join(str(x) for x in col)}", world=scene() + [holder(point(Color=c3(*col)))],
			cam=VIEW, light=NIGHT))
	for sh in (False, True):
		out.append(case(f"point-shadows-{sh}", world=scene() + [holder(point(Shadows=sh), (0, 1.5, 1))], cam=VIEW, light=NIGHT))
		out.append(case(f"spot-shadows-{sh}", world=scene() + [holder(spot(Shadows=sh), (0, 5, 2))], cam=VIEW, light=NIGHT))
		out.append(case(f"surface-shadows-{sh}", world=scene() + [holder(surface(Shadows=sh), (0, 5, 0))], cam=VIEW,
			light=NIGHT))
	for ang in (0, 10, 45, 90, 120, 180):
		out.append(case(f"spot-angle-{ang}", world=scene() + [holder(spot(Angle=ang), (0, 5, 1))], cam=VIEW, light=NIGHT))
		out.append(case(f"surface-angle-{ang}", world=scene() + [holder(surface(Angle=ang), (0, 5, 0))], cam=VIEW, light=NIGHT))
	for face in ("Front", "Back", "Left", "Right", "Top", "Bottom"):
		out.append(case(f"spot-face-{face}", world=scene() + [holder(spot(Face=e(f"NormalId.{face}")), (0, 2, 1), visible=True)],
			cam=VIEW, light=NIGHT))
		out.append(case(f"surface-face-{face}", world=scene() + [part(Size=v3(3, 0.4, 3), CFrame=cf(0, 3, 0),
			children=[surface(Face=e(f"NormalId.{face}"))])], cam=VIEW, light=NIGHT))
	out.append(case("point-inside-part", world=scene() + [part(Size=v3(2, 2, 2), CFrame=cf(0, 1, 2), children=[point()])],
		cam=VIEW, light=NIGHT))
	out.append(case("point-in-neon", world=scene() + [part(Material=e("Material.Neon"), Color=c3(1, 0.6, 0.2),
		Size=v3(0.6, 0.6, 0.6), CFrame=cf(0, 2, 1), children=[point(Color=c3(1, 0.6, 0.2))])], cam=VIEW, light=NIGHT))
	out.append(case("point-by-day", world=scene() + [holder(point(Brightness=5))], cam=VIEW))
	out.append(case("point-at-dusk", world=scene() + [holder(point(Brightness=3))], cam=VIEW, light=DUSK))
	out.append(case("disabled", world=scene() + [holder(point(Enabled=False))], cam=VIEW, light=NIGHT))
	for n in (4, 9, 16, 32):
		lights = []
		r = rng("lights-many", n)
		for k in range(n):
			lights.append(holder(point(Range=round(r.uniform(3, 9), 2), Color=c3(*r3(r, 0.2, 1)), Brightness=2),
				(round(r.uniform(-5, 5), 2), round(r.uniform(0.5, 3), 2), round(r.uniform(-3, 4), 2))))
		out.append(case(f"many-{n}", world=scene() + lights, cam=VIEW, light=NIGHT))
	for seed in range(40):
		r = rng("lights", seed)
		world = scene()
		for _ in range(r.randint(1, 4)):
			kind = r.choice([point, spot, surface])
			props = {"Range": round(r.uniform(2, 20), 2), "Brightness": round(r.uniform(0.2, 6), 2), "Color": c3(*r3(r, 0.2, 1)),
				"Shadows": r.random() < 0.5}
			if kind is not point:
				props["Angle"] = round(r.uniform(5, 180), 1)
				props["Face"] = e("NormalId." + r.choice(["Bottom", "Front", "Left", "Top"]))
			world.append(holder(kind(**props), (round(r.uniform(-4, 4), 2), round(r.uniform(0.5, 5), 2), round(r.uniform(-3, 4), 2)),
				(0, round(r.uniform(0, 90), 1), 0)))
		out.append(case(f"fuzz-{seed:02d}", world=world, cam=VIEW, light=NIGHT if r.random() < 0.7 else DUSK))
	return out

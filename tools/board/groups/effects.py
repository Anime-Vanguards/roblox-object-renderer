"""Fire, Smoke and Sparkles, and an Explosion's visual, which animate with randomness of their own: the client's
takes differ from each other, so their noise floor is wide, and r-object must stay inside it."""

from kit import KEPT_AT, camera, case, cf, c3, e, floor, inst, lighting, part, rng, v3

TITLE = "Fire, smoke and sparkles"
ORDER = 25

VIEW = camera((0, 3, 8), (0, 2.5, 0), 50)
NIGHT = lighting(ClockTime=0)


def holder(*kids):
	return part(Size=v3(1, 1, 1), CFrame=cf(0, 0.5, 0), children=list(kids))


def cases():
	out = []
	for size in (1, 5, 15):
		for heat in (0, 9, 25):
			out.append(case(f"fire-size{size}-heat{heat}", world=[floor(), holder(inst("Fire", {"Size": size, "Heat": heat}))],
				cam=VIEW))
	out.append(case("fire-colors", world=[floor(), holder(inst("Fire", {"Color": c3(0.2, 0.4, 1), "SecondaryColor": c3(0, 1, 0)}))],
		cam=VIEW))
	out.append(case("fire-night", world=[floor(), holder(inst("Fire", {}))], cam=VIEW, light=NIGHT))
	for opacity in (0.1, 0.5, 1):
		out.append(case(f"smoke-opacity-{opacity}", world=[floor(), holder(inst("Smoke", {"Opacity": opacity, "RiseVelocity": 2,
			"Size": 2}))], cam=VIEW))
	out.append(case("smoke-colored", world=[floor(), holder(inst("Smoke", {"Color": c3(1, 0.2, 0.2), "Size": 3}))], cam=VIEW))
	out.append(case("smoke-zero-rise", world=[floor(), holder(inst("Smoke", {"RiseVelocity": 0}))], cam=VIEW))
	out.append(case("sparkles", world=[floor(), holder(inst("Sparkles", {}))], cam=VIEW))
	out.append(case("sparkles-colored", world=[floor(), holder(inst("Sparkles", {"SparkleColor": c3(0, 1, 0.3)}))], cam=VIEW))
	out.append(case("sparkles-night", world=[floor(), holder(inst("Sparkles", {}))], cam=VIEW, light=NIGHT))
	out.append(case("all-three", world=[floor(), holder(inst("Fire", {}), inst("Smoke", {}), inst("Sparkles", {}))], cam=VIEW))
	out.append(case("fire-disabled", world=[floor(), holder(inst("Fire", {"Enabled": False}))], cam=VIEW))
	out.append(case("explosion-visual", world=[floor(), inst("Explosion", {"Position": v3(0, 2, 0), "BlastPressure": 0,
		"BlastRadius": 4, "DestroyJointRadiusPercent": 0})], cam=VIEW, settle=10, frames=1))
	for seed in range(8):
		r = rng("effects", seed)
		out.append(case(f"fuzz-{seed:02d}", world=[floor(), holder(inst("Fire", {"Size": round(r.uniform(1, 12), 2),
			"Heat": round(r.uniform(0, 20), 2), "Color": c3(1, round(r.random(), 2), 0)}))], cam=VIEW))
	# (fire, smoke and sparkles never stop moving: one frame each, their takes measure the motion as client noise)
	for c in out:
		if c["name"] not in ("fire-disabled", "explosion-visual"):
			c["frames"], c["settle"] = 1, KEPT_AT
	return out + more()


# --- lane 2: the effects among other things (fog, glass, a transparent part, neon, exposure, post), at distance, on
# attachments and turned parts, at sizes outside the grid above, and the ForceField shield ---


def live(name, world, cam=VIEW, **kw):
	"""One frame of something that never stops moving (its takes measure the motion as noise)."""
	return case(name, world=world, cam=cam, frames=1, settle=KEPT_AT, **kw)


def more():
	out = []
	fire = lambda **p: inst("Fire", p)
	smoke = lambda **p: inst("Smoke", p)
	sparkles = lambda **p: inst("Sparkles", p)
	for size in (0.5, 2, 30):
		out.append(live(f"fire-size-{size}", [floor(), holder(fire(Size=size, Heat=9))],
			camera((0, 3 + size / 3, -8 - size / 2), (0, 2 + size / 4, 0), 50)))
	for label, color, second in (("white", (1, 1, 1), (1, 1, 1)), ("black", (0, 0, 0), (0, 0, 0)), ("magenta", (1, 0, 1), (0, 1, 1))):
		out.append(live(f"fire-color-{label}", [floor(), holder(fire(Color=c3(*color), SecondaryColor=c3(*second)))]))
	for d in (60, 200):
		out.append(live(f"fire-far-{d}", [floor(Size=v3(500, 1, 500)), part(Size=v3(1, 1, 1), CFrame=cf(0, 0.5, d),
			children=[fire(Size=8)])], camera((0, 3, -8), (0, 2, d), 30)))
	out.append(live("fire-in-fog", [floor(), holder(fire(Size=5))], light=lighting(FogEnd=14, FogColor=c3(0.6, 0.6, 0.65))))
	out.append(live("fire-behind-glass", [floor(), holder(fire(Size=5)), part(Size=v3(6, 6, 0.3), CFrame=cf(0, 3, 2.5),
		Material=e("Material.Glass"), Transparency=0.3, Color=c3(0.7, 0.9, 1))]))
	out.append(live("fire-behind-half-transparent", [floor(), holder(fire(Size=5)), part(Size=v3(6, 6, 0.3), CFrame=cf(0, 3, 2.5),
		Transparency=0.5, Color=c3(0.2, 0.3, 0.8))]))
	out.append(live("fire-beside-neon", [floor(), holder(fire(Size=5)), part(Size=v3(1, 4, 1), CFrame=cf(2, 2, 0),
		Material=e("Material.Neon"), Color=c3(0.2, 0.6, 1))]))
	out.append(live("fire-exposure-plus-1", [floor(), holder(fire(Size=5))], light=lighting(ExposureCompensation=1)))
	out.append(live("fire-bloom-night", [floor(), holder(fire(Size=5)), inst("BloomEffect", {"Intensity": 2, "Size": 30,
		"Threshold": 0.8}, parent="Lighting")], light=lighting(ClockTime=0)))
	out.append(live("fire-on-turned-part", [floor(), part(Size=v3(1, 1, 1), CFrame=cf(0, 2, 0, 0, 0, 60), children=[fire(Size=5)])]))
	out.append(live("fire-on-attachment", [floor(), part(Size=v3(1, 1, 1), CFrame=cf(0, 0.5, 0), children=[
		inst("Attachment", {"Position": v3(1.5, 1, 0)}, [fire(Size=4)])])]))
	out.append(live("fire-on-tiny-part", [floor(), part(Size=v3(0.2, 0.2, 0.2), CFrame=cf(0, 0.1, 0), children=[fire()])]))
	out.append(live("fire-on-big-part", [floor(), part(Size=v3(8, 1, 8), CFrame=cf(0, 0.5, 0), children=[fire()])],
		camera((0, 6, -14), (0, 3, 0), 50)))
	out.append(live("five-fires-row", [floor()] + [part(Size=v3(1, 1, 1), CFrame=cf(-4 + 2 * i, 0.5, 0), children=[
		fire(Size=2 + i, Heat=5 + 3 * i)]) for i in range(5)], camera((0, 4, -12), (0, 2, 0), 50)))
	for size in (0.5, 12):
		out.append(live(f"smoke-size-{size}", [floor(), holder(smoke(Size=size, RiseVelocity=3))]))
	for rise in (-4, 25):
		out.append(live(f"smoke-rise-{rise}", [floor(), part(Size=v3(1, 1, 1), CFrame=cf(0, 3, 0), children=[smoke(RiseVelocity=rise,
			Size=2)])]))
	out.append(live("smoke-opacity-0", [floor(), holder(smoke(Opacity=0))]))
	out.append(live("smoke-night-lamp", [floor(), holder(smoke(Size=3, Opacity=0.8)), part(Size=v3(0.3, 0.3, 0.3), CFrame=cf(1.5, 3, -1),
		Transparency=1, children=[inst("PointLight", {"Range": 10, "Brightness": 4, "Color": c3(1, 0.4, 0.2)})])],
		light=lighting(ClockTime=0)))
	out.append(live("smoke-on-attachment", [floor(), part(Size=v3(1, 1, 1), CFrame=cf(0, 0.5, 0), children=[
		inst("Attachment", {"Position": v3(-1.5, 1, 0)}, [smoke(Size=2)])])]))
	out.append(live("sparkles-far-40", [floor(Size=v3(200, 1, 200)), part(Size=v3(1, 1, 1), CFrame=cf(0, 0.5, 40), children=[sparkles()])],
		camera((0, 3, -6), (0, 1, 40), 25)))
	out.append(live("sparkles-on-attachment", [floor(), part(Size=v3(1, 1, 1), CFrame=cf(0, 0.5, 0), children=[
		inst("Attachment", {"Position": v3(0, 2, 0)}, [sparkles(SparkleColor=c3(1, 0.3, 0.3))])])]))
	out.append(live("sparkles-from-above", [floor(), holder(sparkles())], camera((0.01, 10, 0), (0, 0, 0), 50)))
	# The ForceField instance: a shield around a part, and hidden
	for visible in (True, False):
		out.append(live(f"forcefield-shield-{'visible' if visible else 'hidden'}", [floor(), part(Size=v3(2, 3, 1),
			CFrame=cf(0, 1.5, 0), children=[inst("ForceField", {"Visible": visible})])]))
	out.append(live("forcefield-shield-in-model", [floor(), inst("Model", {}, [part(Size=v3(2, 2, 1), CFrame=cf(0, 3, 0)),
		inst("ForceField", {})])]))
	for seed in range(8, 16):
		r = rng("effects", seed)
		kids = []
		if r.random() < 0.7:
			kids.append(fire(Size=round(r.uniform(1, 12), 2), Heat=round(r.uniform(0, 20), 2), Color=c3(1, round(r.random(), 2), 0),
				SecondaryColor=c3(round(r.random(), 2), 0, 0)))
		if r.random() < 0.5:
			kids.append(smoke(Size=round(r.uniform(0.5, 6), 2), RiseVelocity=round(r.uniform(0, 10), 2), Opacity=round(r.random(), 2),
				Color=c3(*[round(r.random(), 2) for _ in range(3)])))
		if r.random() < 0.5 or not kids:
			kids.append(sparkles(SparkleColor=c3(*[round(r.random(), 2) for _ in range(3)])))
		out.append(live(f"fuzz-{seed:02d}", [floor(), holder(*kids)], light=lighting(ClockTime=round(r.uniform(6.5, 17.5), 2))))
	return out

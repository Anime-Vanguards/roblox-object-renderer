"""Smooth gradients, banding and dark scenes: a big wall under one local light (its falloff across hundreds of pixels,
bright, dim and under exposure), cone edges, the sky's gradient to the horizon through the day, fog across a huge
floor, near-black colours and Neon, the sun's glare across big flat floors, a big ball's terminator, beams fading
across the frame, and colour correction stretching a gradient."""

from kit import camera, case, cf, c3, cs, e, floor, inst, lighting, ns, part, ref, rng, r3, v3

TITLE = "Gradients, banding and dark scenes"
ORDER = 43

NIGHT = lighting(ClockTime=0, Brightness=0, Ambient=c3(0, 0, 0), OutdoorAmbient=c3(0.02, 0.02, 0.02))
WALL_VIEW = camera((0, 6, 25), (0, 6, -3), 70)
HORIZON = camera((0, 2, 0), (0, 6, -100), 70)
GLARE = camera((20, 4, -25), (-10, 0, 12.5), 60)
# r-object renders nothing for a scene with nothing in the Workspace: a sky-only scene keeps one invisible speck below
# the camera
SPECK = part(Size=v3(0.05, 0.05, 0.05), CFrame=cf(0, -20, 0), Transparency=1)


def big_wall(color=(0.85, 0.85, 0.85)):
	return part(Size=v3(80, 40, 1), CFrame=cf(0, 6, -3), Color=c3(*color))


def lamp(light, at=(0, 6, 0)):
	return part(Size=v3(0.2, 0.2, 0.2), CFrame=cf(*at), Transparency=1, children=[light])


def point(**props):
	return inst("PointLight", {"Range": 20, "Brightness": 1, "Shadows": False, **props})


def huge_floor(**props):
	base = {"Size": v3(2048, 1, 2048), "CFrame": cf(0, -0.5, -900), "Color": c3(0.7, 0.7, 0.7)}
	base.update(props)
	return part(**base)


def cases():
	out = []
	for rng_ in (16, 40):
		for b in (0.5, 2):
			out.append(case(f"point-wall-r{rng_}-b{b}", world=[big_wall(), lamp(point(Range=rng_, Brightness=b))], cam=WALL_VIEW,
				light=NIGHT))
	out.append(case("point-wall-orange-r30", world=[big_wall(), lamp(point(Range=30, Color=c3(1, 0.55, 0.2)))], cam=WALL_VIEW,
		light=NIGHT))
	for b in (0.03, 0.1):
		out.append(case(f"point-wall-dim-b{b}", world=[big_wall(), lamp(point(Range=40, Brightness=b))], cam=WALL_VIEW, light=NIGHT))
	for ang in (20, 60):
		out.append(case(f"spot-wall-angle{ang}", world=[big_wall(), lamp(inst("SpotLight", {"Range": 30, "Brightness": 2,
			"Angle": ang, "Face": e("NormalId.Front")}), (0, 6, 6))], cam=WALL_VIEW, light=NIGHT))
	out.append(case("surface-floor", world=[floor(Size=v3(80, 1, 80)), part(Size=v3(2, 0.2, 2), CFrame=cf(0, 6, 0),
		children=[inst("SurfaceLight", {"Range": 20, "Brightness": 2, "Angle": 90, "Face": e("NormalId.Bottom")})])],
		cam=camera((0, 10, 22), (0, 0, 0), 60), light=NIGHT))
	# The sky's gradient to the horizon through the day, with nothing else in view
	for t in (7, 9, 12, 16.5, 17.5):
		out.append(case(f"sky-horizon-clock{t}", world=[SPECK], cam=HORIZON, light=lighting(ClockTime=t)))
	for t in (9, 17):
		out.append(case(f"sky-horizon-atmosphere-clock{t}", world=[SPECK, inst("Sky", {}, parent="Lighting"), inst("Atmosphere",
			{"Density": 0.35, "Offset": 0.1, "Haze": 1.5}, parent="Lighting")], cam=HORIZON, light=lighting(ClockTime=t)))
	# Fog across a huge floor
	fog_view = camera((0, 3, 0), (0, 1, -200), 60)
	for end in (60, 250, 1000):
		out.append(case(f"fog-gradient-end{end}", world=[huge_floor()], cam=fog_view, light=lighting(FogStart=0, FogEnd=end)))
	out.append(case("fog-dark-end150", world=[huge_floor()], cam=fog_view, light=lighting(FogStart=0, FogEnd=150,
		FogColor=c3(0.05, 0.05, 0.08))))
	out.append(case("fog-band-start40-end60", world=[huge_floor()], cam=fog_view, light=lighting(FogStart=40, FogEnd=60)))
	# Dark scenes: little but ambient light, and a dim gradient under exposure
	row = [floor(Color=c3(0.4, 0.4, 0.4))] + [part(Size=v3(1.5, 3, 1.5), CFrame=cf(-4.5 + k * 2.2, 1.5, 0),
		Color=c3(*col)) for k, col in enumerate([(0.2, 0.2, 0.2), (0.6, 0.6, 0.6), (0.6, 0.2, 0.2), (0.2, 0.5, 0.2), (0.2, 0.3, 0.7)])]
	for amb in (0.005, 0.02, 0.05):
		out.append(case(f"dark-ambient-{amb}", world=row, cam=camera((0, 3, 9), (0, 1.5, 0), 50), light=lighting(ClockTime=0,
			Brightness=0, Ambient=c3(amb, amb, amb), OutdoorAmbient=c3(amb, amb, amb))))
	for ev in (-3, -1, 1, 3):
		out.append(case(f"dark-exposure{ev}", world=[big_wall(), lamp(point(Range=40, Brightness=0.2))], cam=WALL_VIEW,
			light=NIGHT + lighting(ExposureCompensation=ev)))
	blacks = [0.004, 0.008, 0.016, 0.03, 0.06, 0.12]
	near_black = [floor(Color=c3(0.5, 0.5, 0.5))] + [part(Size=v3(1.4, 1.4, 1.4), CFrame=cf(-4.5 + k * 1.8, 0.7, 0),
		Color=c3(v, v, v)) for k, v in enumerate(blacks)]
	near_neon = [floor(Color=c3(0.5, 0.5, 0.5))] + [part(Size=v3(1.4, 1.4, 1.4), CFrame=cf(-4.5 + k * 1.8, 0.7, 0),
		Color=c3(v, v * 0.6, v * 0.3), Material=e("Material.Neon")) for k, v in enumerate(blacks)]
	near_view = camera((0, 2.5, 8), (0, 0.7, 0), 55)
	out.append(case("near-black-colors-day", world=near_black, cam=near_view))
	out.append(case("near-black-colors-night", world=near_black + [lamp(point(Range=14, Brightness=0.5), (0, 4, 3))],
		cam=near_view, light=NIGHT))
	out.append(case("near-black-neon-day", world=near_neon, cam=near_view))
	out.append(case("near-black-neon-night", world=near_neon, cam=near_view, light=NIGHT))
	# The sun's glare across big flat floors
	for m in ("SmoothPlastic", "Metal", "Marble", "Glass", "Foil"):
		out.append(case(f"sun-glare-floor-{m}", world=[part(Size=v3(400, 1, 400), CFrame=cf(0, -0.5, 0),
			Material=e(f"Material.{m}"), Color=c3(0.5, 0.5, 0.55))], cam=GLARE))
	ball = [floor(), part(Shape=e("PartType.Ball"), Size=v3(16, 16, 16), CFrame=cf(0, 8, 0), Color=c3(0.9, 0.9, 0.9))]
	ball_view = camera((0, 8, 22), (0, 8, 0), 50)
	out.append(case("big-ball-day", world=ball, cam=ball_view))
	out.append(case("big-ball-dusk", world=ball, cam=ball_view, light=lighting(ClockTime=17.6)))
	out.append(case("big-ball-point-night", world=ball + [lamp(point(Range=30, Brightness=1.5), (6, 14, 9))], cam=ball_view,
		light=NIGHT))
	# Beams fading across the frame
	ends = part(Size=v3(0.2, 0.2, 0.2), CFrame=cf(0, 0, 0), Transparency=1, children=[
		inst("Attachment", {"Position": v3(-14, 6, 0)}, id_="A0"), inst("Attachment", {"Position": v3(14, 6, 0)}, id_="A1")])
	for name, props in (("transparency", {"Transparency": ns((0, 0), (1, 1)), "Color": cs((1, 1, 1))}),
			("color", {"Transparency": ns(0), "Color": cs((0, 0.05, 0.05, 0.1), (1, 1, 0.8, 0.3))})):
		out.append(case(f"beam-gradient-{name}", world=[big_wall((0.1, 0.1, 0.1)), ends, inst("Beam", {"Attachment0": ref("A0"),
			"Attachment1": ref("A1"), "Width0": 10, "Width1": 10, "LightEmission": 0, "LightInfluence": 0, "FaceCamera": True,
			"Segments": 10, **props})], cam=WALL_VIEW))
	# An alpha gradient texture (8-bit alpha ramp) over dark and coloured walls, stretched across the frame
	ramp = "rbxasset://textures/gradient.png"
	for name, col, tint in (("white-on-black", (0.02, 0.02, 0.02), (1, 1, 1)), ("orange-on-blue", (0.1, 0.15, 0.4), (1, 0.5, 0.1))):
		out.append(case(f"alpha-ramp-{name}", world=[big_wall(col), part(Size=v3(40, 24, 0.2), CFrame=cf(0, 6, -2.3), Transparency=1,
			children=[inst("Decal", {"Face": e("NormalId.Back"), "Texture": ramp, "Color3": c3(*tint)})])], cam=WALL_VIEW,
			light=lighting(Brightness=0, EnvironmentDiffuseScale=0, EnvironmentSpecularScale=0, Ambient=c3(1, 1, 1),
			OutdoorAmbient=c3(1, 1, 1))))
	# Colour correction stretching a gradient
	for c in (0.5, 1):
		out.append(case(f"cc-contrast{c}-over-gradient", world=[big_wall(), lamp(point(Range=40, Brightness=0.5)),
			inst("ColorCorrectionEffect", {"Contrast": c}, parent="Lighting")], cam=WALL_VIEW, light=NIGHT))
	out.append(case("cc-saturation-over-sky", world=[SPECK, inst("ColorCorrectionEffect", {"Saturation": 1, "Contrast": 0.3},
		parent="Lighting")], cam=HORIZON, light=lighting(ClockTime=16.5)))
	# Fuzz: a random light on the big wall, at night or dusk, under a random exposure
	for seed in range(16):
		r = rng("banding", seed)
		kind = r.choice(["PointLight", "SpotLight", "SurfaceLight"])
		props = {"Range": round(r.uniform(8, 50), 1), "Brightness": round(r.choice([0.05, 0.2, 0.5, 1, 3]), 2),
			"Color": c3(*r3(r, 0.4, 1))}
		if kind != "PointLight":
			props.update(Angle=round(r.uniform(15, 120), 1), Face=e("NormalId.Front"))
		light = NIGHT if r.random() < 0.7 else lighting(ClockTime=18.2)
		light = light + lighting(ExposureCompensation=round(r.uniform(-2, 2), 2))
		out.append(case(f"fuzz-{seed:02d}", world=[big_wall(r3(r, 0.3, 1)), lamp(inst(kind, props),
			(round(r.uniform(-6, 6), 2), round(r.uniform(2, 10), 2), round(r.uniform(0.5, 8), 2)))], cam=WALL_VIEW, light=light))
	return out

"""Named pairs of features, each against a fixed scene with one thing varied: Neon behind and inside Glass, Neon in fog
and atmosphere, particles behind, in front of and inside Glass, Highlights on transparent parts and behind Glass,
ForceField with a Highlight, bloom, colour correction and blur over Neon, transparent casters under local lights,
and one row of materials under each kind of local light."""

from kit import camera, case, cf, c3, cs, e, floor, inst, lighting, ns, nr, part, v3

TITLE = "Feature pairs"
ORDER = 48

NIGHT = lighting(ClockTime=0, Brightness=0, Ambient=c3(0.02, 0.02, 0.02), OutdoorAmbient=c3(0.04, 0.04, 0.05))
FRONT = camera((0.8, 2.2, 8), (0, 2, 0), 50)
ORANGE = (1, 0.45, 0.1)


def blk(size, at, color=(0.64, 0.64, 0.64), mat=None, rot=None, **props):
	if mat:
		props["Material"] = e(f"Material.{mat}")
	return part(Size=v3(*size), CFrame=cf(*at, *rot) if rot else cf(*at), Color=c3(*color), **props)


def neon(at=(0, 2, -1.5), size=(1.5, 1.5, 1.5)):
	return blk(size, at, ORANGE, "Neon")


def pane(t, at=(0, 2, 0), mat="Glass", color=(0.7, 0.9, 1), **props):
	return blk((5, 4, 0.2), at, color, mat, Transparency=t, **props)


def emitter(**props):
	base = {"Rate": 0, "Speed": nr(0), "SpreadAngle": {"$v2": [0, 0]}, "Rotation": nr(0), "RotSpeed": nr(0),
		"Lifetime": nr(1000), "Size": ns(1.5), "Transparency": ns(0), "Color": cs((1, 0.3, 0.3)), "LightEmission": 0,
		"LightInfluence": 0, "Texture": "rbxasset://textures/particles/SquareParticle.png", "Drag": 0,
		"Acceleration": v3(0, 0, 0), "LockedToPart": True, "Shape": e("ParticleEmitterShape.Box"),
		"ShapeStyle": e("ParticleEmitterShapeStyle.Volume")}
	base.update(props)
	return part(Size=v3(0.001, 0.001, 0.001), CFrame=cf(0, 2, -1.5), Transparency=1,
		children=[inst("ParticleEmitter", base, id_="E")])


def particle_case(name, extra, **props):
	return case(name, world=[floor()] + extra + [emitter(**props)], actions=[["E", "Emit", 1]], cam=FRONT)


def lamp(cls, at=(0, 5, 2), **props):
	return blk((0.1, 0.1, 0.1), at, Transparency=1, children=[inst(cls, {"Range": 14, "Brightness": 2, "Shadows": True,
		**props})])


def bloom(threshold=0.8, **props):
	return inst("BloomEffect", {"Intensity": 1, "Size": 24, "Threshold": threshold, **props}, parent="Lighting")


def highlight(**props):
	return inst("Highlight", {"FillColor": c3(0.2, 0.6, 1), "OutlineColor": c3(1, 1, 1), "FillTransparency": 0.5, **props})


def cases():
	out = []
	# Neon and Glass
	for t in (0, 0.3, 0.7):
		out.append(case(f"neon-behind-glass-t{t}", world=[floor(), neon(), pane(t)], cam=FRONT))
	out.append(case("neon-inside-glass-ball", world=[floor(), blk((1, 1, 1), (0, 2, 0), ORANGE, "Neon"),
		blk((3, 3, 3), (0, 2, 0), (0.7, 0.9, 1), "Glass", Transparency=0.4, Shape=e("PartType.Ball"))], cam=FRONT))
	out.append(case("neon-behind-glass-bloom", world=[floor(), neon(), pane(0.3), bloom()], cam=FRONT, light=NIGHT))
	out.append(case("neon-behind-plastic-t0.5", world=[floor(), neon(), pane(0.5, mat="SmoothPlastic")], cam=FRONT))
	# Neon in fog and atmosphere, by distance
	fog_view = camera((0, 2, 8), (0, 2, -40), 30)
	for d in (10, 40, 90):
		out.append(case(f"neon-in-fog-d{d}", world=[floor(Size=v3(64, 1, 300), CFrame=cf(0, -0.5, -120)), neon((0, 2, -d),
			(3, 3, 3)), blk((3, 3, 3), (4, 2, -d), (0.9, 0.9, 0.9))], cam=fog_view, light=lighting(FogStart=0, FogEnd=60)))
	for d in (20, 150):
		out.append(case(f"neon-in-atmosphere-d{d}", world=[floor(Size=v3(64, 1, 400), CFrame=cf(0, -0.5, -150)), neon((0, 2, -d),
			(3, 3, 3)), blk((3, 3, 3), (4, 2, -d), (0.9, 0.9, 0.9)), inst("Atmosphere", {"Density": 0.5, "Offset": 0, "Haze": 1},
			parent="Lighting")], cam=fog_view))
	# Particles and Glass
	for t in (0.3, 0.7):
		out.append(particle_case(f"particle-behind-glass-t{t}", [pane(t)]))
	out.append(particle_case("particle-in-front-of-glass", [pane(0.3, at=(0, 2, -3))]))
	out.append(particle_case("particle-emissive-behind-glass", [pane(0.3)], LightEmission=1, Color=cs(ORANGE)))
	out.append(particle_case("particle-inside-glass-box", [blk((3, 3, 3), (0, 2, -1.5), (0.7, 0.9, 1), "Glass",
		Transparency=0.4)]))
	out.append(particle_case("particle-behind-plastic-t0.5", [pane(0.5, mat="SmoothPlastic")]))
	out.append(particle_case("particle-through-neon", [blk((0.2, 4, 4), (0, 2, -1.5), ORANGE, "Neon", rot=(0, 90, 0))]))
	# Highlights and transparency
	for t in (0.3, 0.7, 1):
		out.append(case(f"highlight-on-transparent-t{t}", world=[floor(), blk((2.5, 2.5, 2.5), (0, 1.25, 0), (0.9, 0.3, 0.2),
			Transparency=t, children=[highlight()])]))
	out.append(case("highlight-behind-glass", world=[floor(), blk((2, 2, 2), (0, 2, -1.5), (0.9, 0.3, 0.2),
		children=[highlight()]), pane(0.3)], cam=FRONT))
	out.append(case("highlight-behind-transparent-plastic", world=[floor(), blk((2, 2, 2), (0, 2, -1.5), (0.9, 0.3, 0.2),
		children=[highlight()]), pane(0.5, mat="SmoothPlastic")], cam=FRONT))
	# ForceField and Highlight
	ff = (0.3, 0.6, 1)
	out.append(case("forcefield-highlight", world=[floor(), blk((2.5, 2.5, 2.5), (0, 1.25, 0), ff, "ForceField",
		children=[highlight()])]))
	out.append(case("forcefield-highlight-outline", world=[floor(), blk((2.5, 2.5, 2.5), (0, 1.25, 0), ff, "ForceField",
		children=[highlight(FillTransparency=1)])]))
	out.append(case("forcefield-in-front-of-highlight", world=[floor(), blk((2, 2, 2), (0, 2, -1.5), (0.9, 0.3, 0.2),
		children=[highlight()]), pane(0, mat="ForceField", color=ff)], cam=FRONT))
	out.append(case("forcefield-in-front-of-neon", world=[floor(), neon(), pane(0, mat="ForceField", color=ff)], cam=FRONT))
	# Post effects over Neon
	row = [floor(Color=c3(0.2, 0.2, 0.2))] + [blk((1, 1, 1), (-3 + k * 1.5, 0.5, 0), c3v, "Neon") for k, c3v in
		enumerate([(1, 1, 1), (1, 0.2, 0.2), (0.2, 1, 0.2), (0.2, 0.3, 1), (0.5, 0.5, 0.5)])]
	row_view = camera((0, 3, 8), (0, 0.5, 0), 50)
	for th in (0.5, 1, 2):
		out.append(case(f"bloom-threshold{th}-neon", world=row + [bloom(th)], cam=row_view, light=NIGHT))
	out.append(case("cc-brightness-neon", world=row + [inst("ColorCorrectionEffect", {"Brightness": 0.3}, parent="Lighting")],
		cam=row_view, light=NIGHT))
	out.append(case("cc-tint-neon", world=row + [inst("ColorCorrectionEffect", {"TintColor": c3(0.5, 0.8, 1)},
		parent="Lighting")], cam=row_view, light=NIGHT))
	out.append(case("blur-neon", world=row + [inst("BlurEffect", {"Size": 8}, parent="Lighting")], cam=row_view, light=NIGHT))
	out.append(case("bloom-neon-day", world=row + [bloom(0.8)], cam=row_view))
	# Transparent casters under local lights
	for cls, extra in (("PointLight", {}), ("SpotLight", {"Angle": 70, "Face": e("NormalId.Bottom")})):
		for mat, t in (("SmoothPlastic", 0.5), ("Glass", 0.3)):
			out.append(case(f"{cls}-{mat}-caster-t{t}", world=[floor(), blk((2, 2, 2), (0, 1.5, 0), (0.9, 0.3, 0.2), mat,
				Transparency=t), lamp(cls, (0.5, 5, 0.5), **extra)], light=NIGHT))
	out.append(case("neon-beside-point-light", world=[floor(), blk((1.5, 1.5, 1.5), (-1, 0.75, 0), ORANGE, "Neon"),
		blk((1.5, 1.5, 1.5), (1, 0.75, 0), (0.9, 0.9, 0.9)), lamp("PointLight", (0, 2, 1.5))], light=NIGHT))
	# One row of materials under each kind of local light
	mats = ["Metal", "Foil", "Glass", "Marble", "Fabric", "Brick", "Neon", "ForceField"]
	mrow = [floor(Color=c3(0.5, 0.5, 0.5))] + [blk((1, 1, 1), (-5.25 + k * 1.5, 0.5, 0), (0.8, 0.8, 0.8), m,
		Transparency=0.3 if m == "Glass" else 0) for k, m in enumerate(mats)]
	mview = camera((0, 3.5, 8), (0, 0.5, 0), 60)
	out.append(case("materials-point", world=mrow + [lamp("PointLight", (0, 3, 2), Range=12)], cam=mview, light=NIGHT))
	out.append(case("materials-spot", world=mrow + [lamp("SpotLight", (0, 5, 2), Range=14, Angle=90,
		Face=e("NormalId.Bottom"))], cam=mview, light=NIGHT))
	out.append(case("materials-surface", world=mrow + [blk((12, 0.2, 2), (0, 4, 0.5), Transparency=1,
		children=[inst("SurfaceLight", {"Range": 10, "Brightness": 2, "Angle": 90, "Face": e("NormalId.Bottom"),
		"Shadows": True})])], cam=mview, light=NIGHT))
	out.append(case("decal-on-transparent-caster", world=[floor(), blk((2.5, 2.5, 2.5), (0, 1.5, 0), (0.9, 0.9, 0.9),
		Transparency=0.6, children=[inst("Decal", {"Face": e("NormalId.Top"), "Texture": "rbxasset://textures/face.png"})])],
		light=lighting(ClockTime=12)))
	return out

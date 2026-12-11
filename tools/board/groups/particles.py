"""ParticleEmitters at a deterministic moment: Rate 0 and ParticleEmitter:Emit(n) once at build, no speed, spread or
spin, constant sequences, an emitter part too small for the spawn point to vary. What is tested is how one particle
draws: Size, Color, Transparency, LightEmission, LightInfluence, Texture, Orientation, ZOffset, Squash, Brightness."""

from kit import camera, case, cf, c3, cs, e, floor, inst, lighting, ns, nr, part, rng, r3, v3

TITLE = "Particles"
ORDER = 23

VIEW = camera((0, 2.5, 7), (0, 2, 0), 50)
TEXTURES = ["rbxasset://textures/particles/sparkles_main.dds", "rbxasset://textures/particles/SquareParticle.png",
	"rbxasset://textures/particles/smoke_main.dds", "rbxasset://textures/particles/fire_main.dds",
	"rbxasset://textures/sparkle.png", "rbxasset://textures/face.png"]


def emitter(**props):
	base = {"Rate": 0, "Speed": nr(0), "SpreadAngle": {"$v2": [0, 0]}, "Rotation": nr(0), "RotSpeed": nr(0),
		"Lifetime": nr(1000), "Size": ns(2), "Transparency": ns(0), "Color": cs((1, 1, 1)), "LightEmission": 0,
		"LightInfluence": 0, "Texture": TEXTURES[1], "Drag": 0, "Acceleration": v3(0, 0, 0), "LockedToPart": True,
		"Shape": e("ParticleEmitterShape.Box"), "ShapeStyle": e("ParticleEmitterShapeStyle.Volume")}
	base.update(props)
	return inst("ParticleEmitter", base, id_="E")


def source(em, at=(0, 2, 0)):
	return part(Size=v3(0.001, 0.001, 0.001), CFrame=cf(*at), Transparency=1, children=[em])


def one(name, n=1, at=(0, 2, 0), light=None, cam=VIEW, extra=(), **props):
	return case(name, world=[floor(), source(emitter(**props), at)] + list(extra), actions=[["E", "Emit", n]], light=light,
		cam=cam)


def cases():
	out = []
	for k, tex in enumerate(TEXTURES):
		out.append(one(f"texture-{k}", Texture=tex))
		out.append(one(f"texture-{k}-lightemission", Texture=tex, LightEmission=1, Color=cs((1, 0.5, 0.1))))
	for size in (0.1, 0.5, 2, 8):
		out.append(one(f"size-{size}", Size=ns(size)))
	for t in (0, 0.3, 0.7, 0.95):
		out.append(one(f"transparency-{t}", Transparency=ns(t)))
	for col in [(1, 0, 0), (0, 0, 0), (0.2, 0.6, 1)]:
		out.append(one(f"color-{'-'.join(str(x) for x in col)}", Color=cs(col)))
	for le in (0, 0.5, 1):
		for li in (0, 0.5, 1):
			out.append(one(f"lightemission-{le}-lightinfluence-{li}", LightEmission=le, LightInfluence=li,
				Color=cs((0.8, 0.6, 1)), light=lighting(ClockTime=19.5)))
	for b in (0.5, 1, 4, 20):
		out.append(one(f"brightness-{b}", Brightness=b, Color=cs((1, 0.6, 0.2))))
	# (no WorldUp: the 0.747 client has no such ParticleOrientation, and nor does r-object)
	for o in ("FacingCamera", "FacingCameraWorldUp", "VelocityParallel", "VelocityPerpendicular"):
		out.append(one(f"orientation-{o}", Orientation=e(f"ParticleOrientation.{o}"), Speed=nr(0.001),
			cam=camera((3, 4, 6), (0, 2, 0), 50)))
	for z in (-2, 0, 2):
		out.append(one(f"zoffset-{z}", ZOffset=z, extra=[part(Size=v3(3, 3, 0.3), CFrame=cf(0, 2, 0.5), Color=c3(0.3, 0.7, 0.3))]))
	for sq in (-1, 0.5, 2):
		out.append(one(f"squash-{sq}", Squash=ns(sq)))
	for rot in (0, 45, 90):
		out.append(one(f"rotation-{rot}", Rotation=nr(rot)))
	out.append(one("behind-glass", extra=[part(Material=e("Material.Glass"), Size=v3(4, 4, 0.3), CFrame=cf(0, 2, 2))]))
	out.append(one("in-fog", light=lighting(FogStart=0, FogEnd=10, FogColor=c3(0.6, 0.6, 0.7))))
	out.append(one("emit-zero", n=0))
	for seed in range(24):
		r = rng("particles", seed)
		out.append(one(f"fuzz-{seed:02d}", Texture=r.choice(TEXTURES), Size=ns(round(r.uniform(0.2, 4), 2)),
			Transparency=ns(round(r.random() * 0.8, 2)), Color=cs(tuple(r3(r, 0, 1))), LightEmission=round(r.random(), 2),
			LightInfluence=round(r.random(), 2), Rotation=nr(round(r.uniform(0, 360), 1)), Brightness=round(r.uniform(0.5, 5), 2),
			light=lighting(ClockTime=round(r.uniform(0, 24), 2))))
	return out

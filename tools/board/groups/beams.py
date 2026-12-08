"""Beams between two attachments (Width0/Width1, CurveSize, Segments, Texture with TextureMode, TextureLength and
TextureSpeed 0, FaceCamera, LightEmission, LightInfluence, Transparency and Color sequences, ZOffset); and Trails, which
draw nothing until their attachments move."""

from kit import camera, case, cf, c3, cs, e, floor, inst, lighting, ns, part, ref, rng, r3, v3

TITLE = "Beams and trails"
ORDER = 24

VIEW = camera((0, 4, 9), (0, 2, 0), 50)
SIDE = camera((7, 3, 2), (0, 2, 0), 50)
TEXTURES = ["rbxasset://textures/SurfacesDefault.png", "rbxasset://textures/particles/sparkles_main.dds",
	"rbxasset://textures/face.png", "rbxasset://textures/whiteCircle.png"]


def ends(a=(-3, 2, 0), b=(3, 2, 0)):
	return part(Size=v3(0.2, 0.2, 0.2), CFrame=cf(0, 0, 0), Transparency=1, children=[
		inst("Attachment", {"Position": v3(*a)}, id_="A0"), inst("Attachment", {"Position": v3(*b)}, id_="A1")])


def beam(**props):
	base = {"Attachment0": ref("A0"), "Attachment1": ref("A1"), "Width0": 1, "Width1": 1, "Color": cs((1, 1, 1)),
		"Transparency": ns(0), "LightEmission": 0, "LightInfluence": 0, "TextureSpeed": 0, "Segments": 10}
	base.update(props)
	return inst("Beam", base)


def one(name, cam=VIEW, light=None, a=(-3, 2, 0), b=(3, 2, 0), extra=(), **props):
	return case(name, world=[floor(), ends(a, b), beam(**props)] + list(extra), cam=cam, light=light)


def cases():
	out = []
	out.append(one("plain"))
	for w0, w1 in [(0.1, 0.1), (2, 0.2), (0, 3), (5, 5)]:
		out.append(one(f"width-{w0}-{w1}", Width0=w0, Width1=w1))
	for c0, c1 in [(2, 0), (0, -2), (3, 3), (-4, 1)]:
		for seg in (1, 4, 20):
			out.append(one(f"curve-{c0}-{c1}-segments-{seg}", CurveSize0=c0, CurveSize1=c1, Segments=seg))
	for k, tex in enumerate(TEXTURES):
		for mode in ("Stretch", "Wrap", "Static"):
			out.append(one(f"texture-{k}-{mode}", Texture=tex, TextureMode=e(f"TextureMode.{mode}"), TextureLength=1.5))
	for fc in (False, True):
		out.append(one(f"facecamera-{fc}", FaceCamera=fc, cam=SIDE, Width0=1.5, Width1=1.5))
	for le in (0, 1):
		for li in (0, 1):
			out.append(one(f"lightemission-{le}-lightinfluence-{li}", LightEmission=le, LightInfluence=li, Color=cs((0.3, 0.6, 1)),
				light=lighting(ClockTime=19.5)))
	out.append(one("transparency-gradient", Transparency=ns((0, 0), (0.5, 0.8), (1, 0.2))))
	out.append(one("color-gradient", Color=cs((0, 1, 0, 0), (0.5, 0, 1, 0), (1, 0, 0, 1))))
	out.append(one("vertical", a=(0, 0.5, 0), b=(0, 5, 0), Width0=1, Width1=1))
	out.append(one("toward-camera", a=(0, 2, -4), b=(0, 2, 4), Width0=1, Width1=1))
	out.append(one("behind-part", extra=[part(Size=v3(2, 3, 0.4), CFrame=cf(0, 2, 1))]))
	out.append(one("behind-glass", extra=[part(Material=e("Material.Glass"), Size=v3(3, 3, 0.4), CFrame=cf(0, 2, 1))]))
	for z in (-1, 1):
		out.append(one(f"zoffset-{z}", ZOffset=z, extra=[part(Size=v3(2, 3, 0.4), CFrame=cf(0, 2, 0.3))]))
	out.append(one("disabled", Enabled=False))
	out.append(case("trail-static", world=[floor(), ends(), inst("Trail", {"Attachment0": ref("A0"), "Attachment1": ref("A1"),
		"Lifetime": 10})], cam=VIEW))
	out.append(case("trail-static-minlength-0", world=[floor(), ends((0, 1, 0), (0, 3, 0)), inst("Trail", {"Attachment0": ref("A0"),
		"Attachment1": ref("A1"), "Lifetime": 10, "MinLength": 0, "Color": cs((1, 0, 0))})], cam=VIEW))
	for seed in range(30):
		r = rng("beams", seed)
		out.append(one(f"fuzz-{seed:02d}", a=tuple(r3(r, -4, 4)), b=tuple(r3(r, -4, 4)), Width0=round(r.uniform(0, 3), 2),
			Width1=round(r.uniform(0, 3), 2), CurveSize0=round(r.uniform(-4, 4), 2), CurveSize1=round(r.uniform(-4, 4), 2),
			Segments=r.randint(1, 40), Texture=r.choice(TEXTURES), TextureLength=round(r.uniform(0.3, 4), 2),
			TextureMode=e("TextureMode." + r.choice(["Stretch", "Wrap", "Static"])), FaceCamera=r.random() < 0.5,
			LightEmission=round(r.random(), 2), Color=cs(tuple(r3(r, 0, 1))), Transparency=ns(round(r.random() * 0.7, 2))))
	return out

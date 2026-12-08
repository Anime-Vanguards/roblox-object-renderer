"""Post effects in Lighting and on the Camera: ColorCorrection (Brightness, Contrast, Saturation, TintColor), Blur,
SunRays, DepthOfField and Bloom, alone, disabled, stacked and together."""

from kit import camera, case, cf, c3, e, floor, inst, lighting, part, rng, r3, v3

TITLE = "Post effects"
ORDER = 20

VIEW = camera((6, 4, 9), (0, 1.5, 0), 50)
SUNWARD = camera((0, 3, 0), (-20, 25, 25), 60)


def scene():
	return [floor(Color=c3(0.5, 0.6, 0.5)), part(Size=v3(2, 3, 2), CFrame=cf(-2, 1.5, 0), Color=c3(0.9, 0.2, 0.2)),
		part(Shape=e("PartType.Ball"), Size=v3(2, 2, 2), CFrame=cf(1.5, 1, 1), Color=c3(0.2, 0.4, 0.9)),
		part(Material=e("Material.Neon"), Size=v3(1, 1, 1), CFrame=cf(1, 0.5, -2), Color=c3(1, 0.8, 0.2)),
		part(Size=v3(1, 6, 1), CFrame=cf(0, 3, -12), Color=c3(0.9, 0.9, 0.9))]


def fx(cls, parent="Lighting", **props):
	return inst(cls, props, parent=parent)


def cases():
	out = []
	for b in (-0.5, -0.1, 0.1, 0.5):
		out.append(case(f"cc-brightness-{b}", world=scene() + [fx("ColorCorrectionEffect", Brightness=b)], cam=VIEW))
	for c in (-1, -0.3, 0.3, 1):
		out.append(case(f"cc-contrast-{c}", world=scene() + [fx("ColorCorrectionEffect", Contrast=c)], cam=VIEW))
	for s in (-1, -0.5, 0.5, 1):
		out.append(case(f"cc-saturation-{s}", world=scene() + [fx("ColorCorrectionEffect", Saturation=s)], cam=VIEW))
	for col in [(1, 0, 0), (0.5, 0.8, 1), (0, 0, 0), (1, 1, 0.6)]:
		out.append(case(f"cc-tint-{'-'.join(str(x) for x in col)}", world=scene() + [fx("ColorCorrectionEffect",
			TintColor=c3(*col))], cam=VIEW))
	out.append(case("cc-two-stacked", world=scene() + [fx("ColorCorrectionEffect", Saturation=-0.5),
		fx("ColorCorrectionEffect", TintColor=c3(1, 0.7, 0.7), Contrast=0.3)], cam=VIEW))
	out.append(case("cc-disabled", world=scene() + [fx("ColorCorrectionEffect", Saturation=-1, Enabled=False)], cam=VIEW))
	out.append(case("cc-on-camera", world=scene() + [fx("ColorCorrectionEffect", parent="Camera", Saturation=-1)], cam=VIEW))
	for size in (1, 4, 12, 24, 56):
		out.append(case(f"blur-{size}", world=scene() + [fx("BlurEffect", Size=size)], cam=VIEW))
	for inten, spread in [(0.1, 0.5), (0.25, 1), (1, 1), (0.5, 0)]:
		out.append(case(f"sunrays-{inten}-{spread}", world=scene() + [fx("SunRaysEffect", Intensity=inten, Spread=spread)],
			cam=SUNWARD))
	for focus, radius, near, far in [(5, 5, 0.5, 0.5), (0, 0, 1, 1), (12, 2, 0, 1), (10, 20, 0.75, 0)]:
		out.append(case(f"dof-{focus}-{radius}-{near}-{far}", world=scene() + [fx("DepthOfFieldEffect", FocusDistance=focus,
			InFocusRadius=radius, NearIntensity=near, FarIntensity=far)], cam=VIEW))
	for inten, size, th in [(1, 24, 0.8), (0.5, 56, 0.5), (2, 8, 1.5)]:
		out.append(case(f"bloom-{inten}-{size}-{th}", world=scene() + [fx("BloomEffect", Intensity=inten, Size=size,
			Threshold=th)], cam=VIEW))
	out.append(case("all-together", world=scene() + [fx("ColorCorrectionEffect", Saturation=0.3, Contrast=0.1),
		fx("BlurEffect", Size=3), fx("SunRaysEffect"), fx("DepthOfFieldEffect"), fx("BloomEffect")], cam=VIEW))
	out.append(case("all-together-sunward", world=scene() + [fx("ColorCorrectionEffect", Saturation=0.3),
		fx("SunRaysEffect"), fx("BloomEffect"), fx("DepthOfFieldEffect", FocusDistance=2)], cam=SUNWARD))
	for seed in range(40):
		r = rng("post", seed)
		world = scene()
		if r.random() < 0.7:
			world.append(fx("ColorCorrectionEffect", Brightness=round(r.uniform(-0.3, 0.3), 3), Contrast=round(r.uniform(-0.6, 0.6), 3),
				Saturation=round(r.uniform(-1, 1), 3), TintColor=c3(*r3(r, 0.6, 1))))
		if r.random() < 0.4:
			world.append(fx("BlurEffect", Size=r.randint(1, 20)))
		if r.random() < 0.4:
			world.append(fx("BloomEffect", Intensity=round(r.uniform(0.2, 2), 2), Size=r.randint(4, 56),
				Threshold=round(r.uniform(0.5, 2), 2)))
		if r.random() < 0.3:
			world.append(fx("DepthOfFieldEffect", FocusDistance=round(r.uniform(0, 30), 2), InFocusRadius=round(r.uniform(0, 20), 2),
				NearIntensity=round(r.random(), 2), FarIntensity=round(r.random(), 2)))
		if r.random() < 0.3:
			world.append(fx("SunRaysEffect", Intensity=round(r.uniform(0, 0.5), 3), Spread=round(r.random(), 3)))
		out.append(case(f"fuzz-{seed:02d}", world=world, cam=r.choice([VIEW, SUNWARD]),
			light=lighting(ClockTime=round(r.uniform(8, 17), 2))))
	return out

"""Explosion visuals at fixed ages. An Explosion goes off as it enters the world, at the build; the client takes one
frame `settle` frames later (its takes catch it a frame or so apart, and its random sprites differ, which their noise
floor measures), and r-object is drawn at that moment (`time`). One age or property at a time against one scene: the
fireball, halo, shell, debris and ring at 3-36 frames, BlastRadius, Visible, over black and over a bright panel, near
and far, in fog and under exposure."""

from kit import camera, case, cf, c3, e, floor, inst, lighting, part, v3

TITLE = "Explosions"
ORDER = 25.5

VIEW = camera((0, 4, -14), (0, 2, 0), 55)


def boom(at=(0, 2, 0), **props):
	base = {"Position": v3(*at), "BlastPressure": 0, "BlastRadius": 4, "DestroyJointRadiusPercent": 0}
	base.update(props)
	return inst("Explosion", base)


def one(name, age, world=None, cam=VIEW, extra=None, **kw):
	"""An Explosion `age` frames old at the client's frame (the build's frame plus `age`), r-object drawn then."""
	return case(name, world=[floor()] + (world if world is not None else [boom()]) + (extra or []), cam=cam, settle=age,
		frames=1, time=round((age + 1) / 60, 4), **kw)


def cases():
	out = []
	for age in (2, 4, 6, 9, 12, 18, 24, 36, 50):
		out.append(one(f"age-{age}", age))
	for radius in (1, 16):
		out.append(one(f"radius-{radius}-age-9", 9, [boom(BlastRadius=radius)]))
	out.append(one("not-visible", 9, [boom(Visible=False)]))
	out.append(one("no-craters-type", 9, [boom(ExplosionType=e("ExplosionType.NoCraters"))]))
	for age in (6, 18):
		out.append(one(f"night-age-{age}", age, light=lighting(ClockTime=0)))
		out.append(one(f"panel-age-{age}", age, extra=[part(Size=v3(16, 10, 0.5), CFrame=cf(0, 5, 4), Color=c3(0.95, 0.95, 0.95))]))
	out.append(one("two-apart-age-9", 9, [boom((-4, 2, 0)), boom((4, 2, 0))]))
	out.append(case("far-60-age-9", world=[floor(Size=v3(200, 1, 200)), boom((0, 2, 60))], cam=camera((0, 4, -14), (0, 2, 60), 30),
		settle=9, frames=1, time=round(10 / 60, 4)))
	out.append(one("close-age-9", 9, cam=camera((0, 2.5, -5), (0, 2, 0), 70)))
	out.append(one("from-above-age-9", 9, cam=camera((0.01, 18, 0), (0, 0, 0), 60)))
	out.append(one("exposure-minus-2-age-9", 9, light=lighting(ExposureCompensation=-2)))
	out.append(one("fog-age-9", 9, light=lighting(FogEnd=20, FogColor=c3(0.5, 0.5, 0.55))))
	out.append(one("in-glass-box-age-9", 9, extra=[part(Size=v3(10, 8, 0.3), CFrame=cf(0, 4, -4), Material=e("Material.Glass"),
		Transparency=0.3, Color=c3(0.7, 0.9, 1))]))
	out.append(one("on-a-part-age-9", 9, [part(Size=v3(1, 1, 1), CFrame=cf(0, 2, 0), children=[boom()])]))
	out.append(one("quality-10-age-9", 9, quality=10))
	return out

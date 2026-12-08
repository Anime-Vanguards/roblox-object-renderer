"""Ambient, OutdoorAmbient, Brightness, ExposureCompensation, EnvironmentDiffuseScale and EnvironmentSpecularScale,
ColorShift_Top and _Bottom, ShadowSoftness, GlobalShadows and LightingStyle, one at a time and mixed."""

from kit import camera, case, cf, c3, e, floor, lighting, part, rng, r3, v3

TITLE = "Ambient, exposure and environment"
ORDER = 15

VIEW = camera((7, 5, 9), (0, 1.5, 0), 50)


def scene():
	return [floor(), part(Size=v3(2, 3, 2), CFrame=cf(-2.5, 1.5, 0, 0, 20, 0), Color=c3(0.9, 0.9, 0.9)),
		part(Shape=e("PartType.Ball"), Size=v3(3, 3, 3), CFrame=cf(1.5, 1.5, 0), Color=c3(0.7, 0.2, 0.2),
			Material=e("Material.Metal")),
		part(Size=v3(2, 2, 2), CFrame=cf(1, 1, -3.5), Color=c3(0.2, 0.6, 0.3), Material=e("Material.Plastic"))]


SWEEPS = {
	"Ambient": [c3(0, 0, 0), c3(0.5, 0.5, 0.5), c3(1, 1, 1), c3(1, 0, 0)],
	"OutdoorAmbient": [c3(0, 0, 0), c3(0.25, 0.25, 0.25), c3(1, 1, 1), c3(0, 0, 1)],
	"Brightness": [0, 0.5, 1, 3, 5, 10],
	"ExposureCompensation": [-3, -1, -0.5, 0.5, 1, 3],
	"EnvironmentDiffuseScale": [0, 0.25, 0.5, 0.75],
	"EnvironmentSpecularScale": [0, 0.25, 0.5, 0.75],
	"ColorShift_Top": [c3(1, 0, 0), c3(1, 1, 1), c3(0.2, 0.4, 1)],
	"ColorShift_Bottom": [c3(1, 0, 0), c3(1, 1, 1), c3(0.2, 0.4, 1)],
	"ShadowSoftness": [0, 0.05, 0.5, 1],
	"GlobalShadows": [False],
}


def label(v):
	if isinstance(v, dict):
		return "-".join(str(x) for x in next(iter(v.values())))
	return str(v)


def cases():
	out = []
	for prop, values in SWEEPS.items():
		for v in values:
			out.append(case(f"{prop}-{label(v)}", world=scene(), cam=VIEW, light=lighting(**{prop: v})))
			if prop in ("Ambient", "Brightness", "ExposureCompensation"):
				out.append(case(f"{prop}-{label(v)}-night", world=scene(), cam=VIEW, light=lighting(ClockTime=1, **{prop: v})))
	for style in ("Soft", "Realistic"):
		for prio in (False, True):
			out.append(case(f"style-{style}-prioritize-{prio}", world=scene(), cam=VIEW, light=lighting(
				LightingStyle=e(f"LightingStyle.{style}"), PrioritizeLightingQuality=prio)))
	for seed in range(40):
		r = rng("ambient", seed)
		out.append(case(f"fuzz-{seed:02d}", world=scene(), cam=VIEW, light=lighting(Ambient=c3(*r3(r, 0, 0.6)),
			OutdoorAmbient=c3(*r3(r, 0, 1)), Brightness=round(r.uniform(0, 6), 2),
			ExposureCompensation=round(r.uniform(-2, 2), 2), EnvironmentDiffuseScale=round(r.random(), 2),
			EnvironmentSpecularScale=round(r.random(), 2), ShadowSoftness=round(r.random(), 2),
			ClockTime=round(r.uniform(6, 18), 2))))
	return out

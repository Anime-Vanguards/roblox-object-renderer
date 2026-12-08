"""Lighting.Technology (Compatibility, Voxel, ShadowMap, Future, Legacy) against LightingStyle, on a scene with sun
shadows and a local light, by day and at night."""

from kit import camera, case, cf, c3, e, floor, inst, lighting, part, v3

TITLE = "Lighting technology"
ORDER = 13

VIEW = camera((7, 5, 9), (0, 1.5, 0), 55)
# (a Technology change rebuilds the light grid: the client takes about 90 frames to settle, longer after another
# change just before)
SETTLE = 240
TECH = ["Compatibility", "Voxel", "ShadowMap", "Future", "Legacy"]


def scene():
	return [floor(), part(Size=v3(2, 3, 2), CFrame=cf(-2, 1.5, 0, 0, 20, 0)),
		part(Shape=e("PartType.Ball"), Size=v3(2, 2, 2), CFrame=cf(1.5, 1, 1), Color=c3(0.9, 0.3, 0.2), Material=e("Material.Metal")),
		part(Size=v3(0.3, 0.3, 0.3), CFrame=cf(0.5, 2.5, 2), Transparency=1, children=[inst("PointLight", {"Range": 10,
			"Brightness": 3, "Color": c3(1, 0.7, 0.4), "Shadows": True})])]


def cases():
	out = []
	for tech in TECH:
		for t in (14.5, 18, 0):
			for style in ("Realistic", "Soft"):
				out.append(case(f"{tech}-{style}-clock-{t}", world=scene(), cam=VIEW, settle=SETTLE, light=lighting(
					Technology=e(f"Technology.{tech}"), LightingStyle=e(f"LightingStyle.{style}"), ClockTime=t)))
		out.append(case(f"{tech}-no-global-shadows", world=scene(), cam=VIEW, settle=SETTLE, light=lighting(
			Technology=e(f"Technology.{tech}"), GlobalShadows=False)))
	return out

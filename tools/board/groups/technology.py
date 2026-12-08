"""Lighting.Technology (Compatibility, Voxel, ShadowMap, Future, Legacy) against LightingStyle, on a scene with sun
shadows and a local light, by day and at night."""

from kit import c3, camera, case, cf, e, floor, inst, lighting, part, v3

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
	return out + more()


# --- lane 2: each Technology against one more Lighting term at a time on the same scene ---


def more():
	out = []
	terms = {
		"diffuse-0": lighting(EnvironmentDiffuseScale=0, EnvironmentSpecularScale=0),
		"softness-1": lighting(ShadowSoftness=1),
		"fog-30": lighting(FogEnd=30, FogColor=c3(0.7, 0.72, 0.8)),
		"low-sun": lighting(ClockTime=7.5),
		"bright-5": lighting(Brightness=5, ExposureCompensation=-1),
	}
	for tech in TECH:
		for name, light in terms.items():
			out.append(case(f"{tech}-{name}", world=scene(), cam=VIEW, settle=SETTLE, light=lighting(
				Technology=e(f"Technology.{tech}")) + light))
	return out

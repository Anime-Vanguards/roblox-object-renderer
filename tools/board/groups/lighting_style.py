"""Lighting.Technology x LightingStyle x PrioritizeLightingQuality across a fixed set of five scenes: a sunny yard, lamps
at dusk, lamps at night, a room lit through its window and by a lamp, and a row of reflective materials. Every
combination on every scene, so how far a client's picture moves with each switch shows against one fixed scene."""

from kit import KEPT_AT_TEXTURED, KEPT_AT_VARIANT, c3, camera, case, cf, e, floor, inst, lighting, part, textured, v3

TITLE = "Technology x LightingStyle x PrioritizeLightingQuality"
ORDER = 14

# (a Technology change rebuilds the light grid: the client takes about 90 frames to settle, longer after another
# change just before; as groups/technology.py)
SETTLE = 240
TECH = ["Legacy", "Voxel", "Compatibility", "ShadowMap", "Future"]


def lamp(at, light="PointLight", **props):
	base = {"Range": 12, "Brightness": 2.5, "Color": c3(1, 0.75, 0.5), "Shadows": True}
	base.update(props)
	return part(Size=v3(0.3, 0.3, 0.3), CFrame=cf(*at), Transparency=1, children=[inst(light, base)])


def yard():
	return [floor(Color=c3(0.45, 0.6, 0.4)), part(Size=v3(2, 4, 2), CFrame=cf(-3, 2, 0, 0, 25, 0), Color=c3(0.8, 0.75, 0.7)),
		part(Shape=e("PartType.Ball"), Size=v3(2.5, 2.5, 2.5), CFrame=cf(1.5, 1.25, 1.5), Color=c3(0.9, 0.3, 0.2)),
		part("WedgePart", Size=v3(3, 2, 3), CFrame=cf(2, 1, -2.5, 0, -30, 0), Color=c3(0.3, 0.5, 0.9)),
		part(Size=v3(6, 0.3, 3), CFrame=cf(-1, 3.5, 3), Color=c3(0.9, 0.9, 0.9))]


def dusk():
	return yard() + [lamp((0, 3, 0)), part(Size=v3(0.4, 0.4, 0.4), CFrame=cf(4, 5, 4, -50, 45, 0), Transparency=1,
		children=[inst("SpotLight", {"Range": 16, "Brightness": 4, "Angle": 40, "Color": c3(0.5, 0.7, 1), "Shadows": True})])]


def night():
	return [floor(), part(Size=v3(2, 3, 2), CFrame=cf(-2, 1.5, 0, 0, 20, 0)), part(Size=v3(6, 4, 0.5), CFrame=cf(0, 2, -4),
		Color=c3(0.7, 0.7, 0.75), children=[inst("SurfaceLight", {"Face": e("NormalId.Back"), "Range": 10, "Brightness": 3,
		"Angle": 70, "Color": c3(0.4, 1, 0.6), "Shadows": True})]), lamp((1.5, 2.5, 1.5), Color=c3(1, 0.5, 0.3)),
		lamp((-3, 1, 3), Color=c3(0.4, 0.5, 1), Range=8)]


def room():
	w = c3(0.85, 0.82, 0.78)
	return [floor(), part(Size=v3(12, 0.5, 12), CFrame=cf(0, 6.25, 0), Color=w),
		part(Size=v3(0.5, 6, 12), CFrame=cf(-6, 3, 0), Color=w), part(Size=v3(0.5, 6, 12), CFrame=cf(6, 3, 0), Color=w),
		part(Size=v3(12, 6, 0.5), CFrame=cf(0, 3, -6), Color=w),
		# (the front wall with a window 4 wide and 2 tall)
		part(Size=v3(4, 6, 0.5), CFrame=cf(-4, 3, 6), Color=w), part(Size=v3(4, 6, 0.5), CFrame=cf(4, 3, 6), Color=w),
		part(Size=v3(4, 2.5, 0.5), CFrame=cf(0, 1.25, 6), Color=w), part(Size=v3(4, 1.5, 0.5), CFrame=cf(0, 5.25, 6), Color=w),
		part(Size=v3(2, 2, 2), CFrame=cf(-2, 1, -2), Color=c3(0.3, 0.4, 0.8)), lamp((2.5, 4.5, -3), Range=10, Brightness=1.5)]


def shiny():
	out = [floor(Color=c3(0.2, 0.2, 0.22))]
	for i, (mat, col, extra) in enumerate((("Metal", (0.8, 0.8, 0.82), {}), ("Glass", (0.6, 0.8, 1), {"Transparency": 0.4}),
			("Neon", (1, 0.4, 0.1), {}), ("Foil", (0.9, 0.85, 0.5), {}), ("SmoothPlastic", (0.9, 0.9, 0.9), {"Reflectance": 0.5}))):
		out.append(part(Shape=e("PartType.Ball"), Size=v3(1.8, 1.8, 1.8), CFrame=cf(-4 + 2 * i, 0.9, 0),
			Material=e(f"Material.{mat}"), Color=c3(*col), **extra))
	return out


SCENES = {
	"yard": (yard, 14.5, camera((8, 6, 10), (0, 1.5, 0), 50)),
	"dusk": (dusk, 18.2, camera((8, 6, 10), (0, 1.5, 0), 50)),
	"night": (night, 0, camera((7, 5, 9), (0, 1.5, 0), 55)),
	"room": (room, 15.5, camera((4.5, 4.5, 4), (-1, 2, -3), 70)),
	"shiny": (shiny, 14.5, camera((0, 3, 7), (0, 0.9, 0), 45)),
}


def kept_after_light_grid(c, grid_kept):
	"""The frame a case kept after a Technology change keeps: the light grid's settle, or a textured case's later frame
	when its scene shows network textures (kit.case), whichever is later."""
	kept = max(grid_kept, {"variant": KEPT_AT_VARIANT, "textured": KEPT_AT_TEXTURED}.get(textured(c["context"]), 0))
	c["settle"] = kept - 30 * (c["frames"] - 1)
	return c


def cases():
	out = []
	for scene, (build, clock, cam) in SCENES.items():
		for tech in TECH:
			for style in ("Realistic", "Soft"):
				for plq in (True, False):
					out.append(case(f"{scene}-{tech}-{style}-{'quality' if plq else 'speed'}", world=build(), cam=cam,
						settle=SETTLE, light=lighting(ClockTime=clock, Technology=e(f"Technology.{tech}"),
						LightingStyle=e(f"LightingStyle.{style}"), PrioritizeLightingQuality=plq)))
	return [kept_after_light_grid(c, SETTLE + 60) for c in out]

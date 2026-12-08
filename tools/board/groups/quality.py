"""Graphics quality levels 1 to 21 across a fixed set of scenes: shadows, local lights, materials, glass, bloom,
atmosphere and distant detail, each at nine levels."""

from kit import camera, case, cf, c3, e, floor, inst, lighting, part, v3

TITLE = "Quality levels"
ORDER = 28

LEVELS = [1, 3, 5, 8, 10, 13, 16, 18, 21]
VIEW = camera((7, 5, 9), (0, 1.5, 0), 55)


def scenes():
	base = [floor(), part(Size=v3(2, 3, 2), CFrame=cf(-2, 1.5, 0, 0, 20, 0)),
		part(Shape=e("PartType.Ball"), Size=v3(2, 2, 2), CFrame=cf(1.5, 1, 1), Color=c3(0.9, 0.3, 0.2))]
	return {
		"shadows": (base, VIEW, None),
		"materials": ([floor(Material=e("Material.Brick"))] + [part(Material=e(f"Material.{m}"), Size=v3(2, 2, 2),
			CFrame=cf(-4 + 2.7 * k, 1, 0)) for k, m in enumerate(["Wood", "Metal", "Concrete", "Grass"])], VIEW, None),
		"local-light": (base + [part(Size=v3(0.3, 0.3, 0.3), CFrame=cf(0, 2.5, 2), Transparency=1, children=[inst("PointLight",
			{"Range": 10, "Brightness": 3, "Shadows": True})])], VIEW, lighting(ClockTime=0)),
		"glass": (base + [part(Material=e("Material.Glass"), Size=v3(5, 4, 0.3), CFrame=cf(0, 2, 2.5))], VIEW, None),
		"neon-bloom": (base + [part(Material=e("Material.Neon"), Color=c3(0.2, 0.6, 1), Size=v3(1, 1, 1), CFrame=cf(0, 0.5, 2)),
			inst("BloomEffect", {}, parent="Lighting")], VIEW, lighting(ClockTime=19)),
		"distance": ([floor(Size=v3(80, 1, 1200), CFrame=cf(0, -0.5, -500))] + [part(Size=v3(2, 4, 2), CFrame=cf((-1) ** k * 3, 2,
			-60 * k)) for k in range(16)], camera((0, 4, 12), (0, 2, -200), 60), None),
		"atmosphere": (base + [inst("Atmosphere", {"Density": 0.4, "Haze": 2}, parent="Lighting")], camera((0, 3, 12), (0, 6, -60),
			70), None),
	}


def cases():
	out = []
	for name, (world, cam, light) in scenes().items():
		for q in LEVELS:
			out.append(case(f"{name}-q{q}", world=world, cam=cam, light=light, quality=q))
	return out

"""Sun shadows: casters and receivers of every shape, CastShadow off, transparent and Neon and Glass casters, thin,
tall, far and floating casters, shadows on slopes and on other parts, long shadows at a low sun."""

from kit import camera, case, cf, c3, e, floor, lighting, part, rng, r3, v3

TITLE = "Shadows"
ORDER = 17

VIEW = camera((6, 7, 9), (0, 0.5, 0), 55)
LOW = lighting(ClockTime=17.7)


def cases():
	out = []
	for shape in ("Block", "Ball", "Cylinder", "Wedge", "CornerWedge"):
		for h in (0, 1, 4):
			out.append(case(f"{shape}-floating-{h}", world=[floor(), part(Shape=e(f"PartType.{shape}"), Size=v3(2, 2, 2),
				CFrame=cf(0, 1 + h, 0, 0, 30, 0))], cam=VIEW))
		out.append(case(f"{shape}-low-sun", world=[floor(), part(Shape=e(f"PartType.{shape}"), Size=v3(2, 2, 2),
			CFrame=cf(0, 1, 0))], cam=VIEW, light=LOW))
	out.append(case("castshadow-off", world=[floor(), part(Size=v3(2, 4, 2), CFrame=cf(0, 2, 0), CastShadow=False)], cam=VIEW))
	for t in (0.1, 0.3, 0.5, 0.7, 0.95):
		out.append(case(f"transparent-caster-{t}", world=[floor(), part(Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0), Transparency=t,
			Color=c3(0.9, 0.2, 0.2))], cam=VIEW))
	for mat in ("Neon", "Glass", "ForceField"):
		out.append(case(f"{mat}-caster", world=[floor(), part(Material=e(f"Material.{mat}"), Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0),
			Color=c3(0.3, 0.6, 1))], cam=VIEW))
	for th in (0.05, 0.2, 0.5):
		out.append(case(f"thin-pole-{th}", world=[floor(), part(Size=v3(th, 8, th), CFrame=cf(0, 4, 0))], cam=VIEW))
		out.append(case(f"thin-roof-{th}", world=[floor(), part(Size=v3(6, th, 6), CFrame=cf(0, 4, 0))], cam=VIEW))
	for d in (20, 60, 150):
		out.append(case(f"far-caster-{d}", world=[floor(Size=v3(400, 1, 400)), part(Size=v3(4, 8, 4), CFrame=cf(0, 4, -d))],
			cam=camera((0, 6, 12 - d * 0.2), (0, 0, -d), 50)))
		out.append(case(f"far-receiver-{d}", world=[floor(Size=v3(400, 1, 400)), part(Size=v3(2, 3, 2), CFrame=cf(0, 1.5, -d))],
			cam=camera((4, 3, -d + 8), (0, 1, -d), 50)))
	out.append(case("shadow-on-wall", world=[floor(), part(Size=v3(10, 6, 0.5), CFrame=cf(0, 3, -3)),
		part(Size=v3(1.5, 1.5, 1.5), CFrame=cf(0, 2, -1))], cam=camera((3, 3, 8), (0, 2, -2), 55)))
	out.append(case("shadow-on-slope", world=[floor(), part(Shape=e("PartType.Wedge"), Size=v3(8, 3, 8), CFrame=cf(0, 1.5, 0)),
		part(Size=v3(1, 1, 1), CFrame=cf(0, 4, 0))], cam=VIEW))
	out.append(case("self-shadow-L", world=[floor(), part(Size=v3(4, 0.5, 4), CFrame=cf(0, 3, 0)), part(Size=v3(0.5, 3, 4),
		CFrame=cf(1.75, 1.5, 0))], cam=VIEW))
	out.append(case("stack", world=[floor()] + [part(Size=v3(3 - k * 0.5, 0.5, 3 - k * 0.5), CFrame=cf(0, 0.25 + k * 0.5, 0,
		0, k * 15, 0), Color=c3(0.2 * k, 0.5, 0.9 - 0.15 * k)) for k in range(5)], cam=VIEW))
	for soft in (0, 0.2, 1):
		out.append(case(f"softness-{soft}-pole", world=[floor(), part(Size=v3(0.4, 6, 0.4), CFrame=cf(0, 3, 0))], cam=VIEW,
			light=lighting(ShadowSoftness=soft)))
	for seed in range(40):
		r = rng("shadows", seed)
		world = [floor(Color=c3(*r3(r, 0.4, 0.9)))]
		for _ in range(r.randint(2, 6)):
			world.append(part(Shape=e("PartType." + r.choice(["Block", "Ball", "Cylinder", "Wedge"])), Size=v3(*r3(r, 0.2, 3)),
				CFrame=cf(round(r.uniform(-3, 3), 2), round(r.uniform(0.5, 5), 2), round(r.uniform(-3, 3), 2), *r3(r, -45, 45, 1)),
				Transparency=r.choice([0, 0, 0, 0.5]), CastShadow=r.random() < 0.9))
		out.append(case(f"fuzz-{seed:02d}", world=world, cam=VIEW, light=lighting(ClockTime=round(r.uniform(7, 17.5), 2),
			ShadowSoftness=round(r.random(), 2))))
	return out

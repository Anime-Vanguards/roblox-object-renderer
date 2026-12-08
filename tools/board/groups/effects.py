"""Fire, Smoke and Sparkles, and an Explosion's visual, which animate with randomness of their own: the client's
takes differ from each other, so their noise floor is wide, and ror must stay inside it."""

from kit import KEPT_AT, camera, case, cf, c3, floor, inst, lighting, part, rng, v3

TITLE = "Fire, smoke and sparkles"
ORDER = 25

VIEW = camera((0, 3, 8), (0, 2.5, 0), 50)
NIGHT = lighting(ClockTime=0)


def holder(*kids):
	return part(Size=v3(1, 1, 1), CFrame=cf(0, 0.5, 0), children=list(kids))


def cases():
	out = []
	for size in (1, 5, 15):
		for heat in (0, 9, 25):
			out.append(case(f"fire-size{size}-heat{heat}", world=[floor(), holder(inst("Fire", {"Size": size, "Heat": heat}))],
				cam=VIEW))
	out.append(case("fire-colors", world=[floor(), holder(inst("Fire", {"Color": c3(0.2, 0.4, 1), "SecondaryColor": c3(0, 1, 0)}))],
		cam=VIEW))
	out.append(case("fire-night", world=[floor(), holder(inst("Fire", {}))], cam=VIEW, light=NIGHT))
	for opacity in (0.1, 0.5, 1):
		out.append(case(f"smoke-opacity-{opacity}", world=[floor(), holder(inst("Smoke", {"Opacity": opacity, "RiseVelocity": 2,
			"Size": 2}))], cam=VIEW))
	out.append(case("smoke-colored", world=[floor(), holder(inst("Smoke", {"Color": c3(1, 0.2, 0.2), "Size": 3}))], cam=VIEW))
	out.append(case("smoke-zero-rise", world=[floor(), holder(inst("Smoke", {"RiseVelocity": 0}))], cam=VIEW))
	out.append(case("sparkles", world=[floor(), holder(inst("Sparkles", {}))], cam=VIEW))
	out.append(case("sparkles-colored", world=[floor(), holder(inst("Sparkles", {"SparkleColor": c3(0, 1, 0.3)}))], cam=VIEW))
	out.append(case("sparkles-night", world=[floor(), holder(inst("Sparkles", {}))], cam=VIEW, light=NIGHT))
	out.append(case("all-three", world=[floor(), holder(inst("Fire", {}), inst("Smoke", {}), inst("Sparkles", {}))], cam=VIEW))
	out.append(case("fire-disabled", world=[floor(), holder(inst("Fire", {"Enabled": False}))], cam=VIEW))
	out.append(case("explosion-visual", world=[floor(), inst("Explosion", {"Position": v3(0, 2, 0), "BlastPressure": 0,
		"BlastRadius": 4, "DestroyJointRadiusPercent": 0})], cam=VIEW, settle=10, frames=1))
	for seed in range(8):
		r = rng("effects", seed)
		out.append(case(f"fuzz-{seed:02d}", world=[floor(), holder(inst("Fire", {"Size": round(r.uniform(1, 12), 2),
			"Heat": round(r.uniform(0, 20), 2), "Color": c3(1, round(r.random(), 2), 0)}))], cam=VIEW))
	# (fire, smoke and sparkles never stop moving: one frame each, their takes measure the motion as client noise)
	for c in out:
		if c["name"] not in ("fire-disabled", "explosion-visual"):
			c["frames"], c["settle"] = 1, KEPT_AT
	return out

"""Shadow bias, contact and light leaks: a big floor and a tilted plate under a sun near the horizon (shadow acne),
plates resting on the floor and blocks floating a hair above it (contact and detached shadows), poles out to 400
studs (shadow cascades), the terminator on big round parts, local lights behind thin walls, inside closed boxes,
inside parts and a hair above the floor, spotlights grazing a wall, sunlight through thin slits and through the
seam where two walls meet."""

from kit import camera, case, cf, c3, e, floor, inst, lighting, part, v3

TITLE = "Shadow bias and light leaks"
ORDER = 47

NIGHT = lighting(ClockTime=0, Brightness=0, Ambient=c3(0, 0, 0), OutdoorAmbient=c3(0.02, 0.02, 0.02))
LOW = lighting(ClockTime=17.3)
VIEW = camera((6, 5, 8), (0, 0.5, 0), 50)


def blk(size, at, color=(0.75, 0.75, 0.75), rot=None, **props):
	return part(Size=v3(*size), CFrame=cf(*at, *rot) if rot else cf(*at), Color=c3(*color), **props)


def lamp(cls, at, **props):
	return blk((0.1, 0.1, 0.1), at, Transparency=1, children=[inst(cls, {"Range": 16, "Brightness": 2, "Shadows": True,
		**props})])


def cases():
	out = []
	big = floor(Size=v3(300, 1, 300), Color=c3(0.8, 0.8, 0.8))
	for t in (6.4, 6.7, 7, 17.3, 17.6):
		out.append(case(f"acne-floor-clock{t}", world=[big, blk((2, 3, 2), (0, 1.5, 0))], cam=camera((10, 6, 14), (0, 0, -6), 60),
			light=lighting(ClockTime=t)))
	for tilt in (10, 30, 60):
		out.append(case(f"acne-plate-tilt{tilt}", world=[floor(), blk((8, 0.4, 8), (0, 3, 0), rot=(tilt, 0, 0))], cam=VIEW,
			light=LOW))
	for th in (0.05, 0.2, 1):
		out.append(case(f"contact-plate-{th}", world=[floor(), blk((3, th, 3), (0, th / 2, 0), (0.9, 0.4, 0.2))],
			cam=camera((4, 1.5, 5), (0, 0, 0), 45), light=LOW))
	for gap in (0.01, 0.05, 0.2):
		out.append(case(f"contact-float-{gap}", world=[floor(), blk((2, 2, 2), (0, 1 + gap, 0), (0.9, 0.4, 0.2))],
			cam=camera((4, 1.5, 5), (0, 0.5, 0), 45), light=LOW))
	out.append(case("contact-ball-on-floor", world=[floor(), blk((2, 2, 2), (0, 1, 0), (0.9, 0.4, 0.2), Shape=e("PartType.Ball"))],
		cam=camera((4, 1.5, 5), (0, 0.5, 0), 45), light=LOW))
	poles = [big] + [blk((0.6, 6, 0.6), (3 if k % 2 else -3, 3, -k * 25)) for k in range(17)]
	along = camera((0, 3, 12), (0, 1, -150), 50)
	out.append(case("cascade-poles-noon", world=poles, cam=along, light=lighting(ClockTime=12)))
	out.append(case("cascade-poles-low", world=poles, cam=along, light=lighting(ClockTime=16.5)))
	out.append(case("cascade-poles-hard", world=poles, cam=along, light=lighting(ClockTime=16.5, ShadowSoftness=0)))
	out.append(case("cascade-poles-above", world=poles, cam=camera((40, 60, 40), (0, 0, -150), 50), light=lighting(ClockTime=16.5)))
	for t in (6.6, 7.5):
		out.append(case(f"terminator-ball-clock{t}", world=[floor(), blk((12, 12, 12), (0, 6, 0), (0.9, 0.9, 0.9),
			Shape=e("PartType.Ball"))], cam=camera((0, 7, 20), (0, 6, 0), 50), light=lighting(ClockTime=t)))
		out.append(case(f"terminator-cylinder-clock{t}", world=[floor(), blk((14, 8, 8), (0, 4, 0), (0.9, 0.9, 0.9),
			rot=(0, 90, 0), Shape=e("PartType.Cylinder"))], cam=camera((10, 6, 16), (0, 4, 0), 50), light=lighting(ClockTime=t)))
	# Local lights 0.5 studs behind a wall, seen from the other side: none of their light should come through
	wall_view = camera((0, 3, 9), (0, 1.5, 0), 55)
	for th in (0.05, 0.2, 1):
		out.append(case(f"leak-point-wall-{th}", world=[floor(), blk((10, 6, th), (0, 3, 0))] + [lamp("PointLight",
			(0, 1.5, -th / 2 - 0.5), Range=12)], cam=wall_view, light=NIGHT))
		out.append(case(f"leak-spot-wall-{th}", world=[floor(), blk((10, 6, th), (0, 3, 0))] + [lamp("SpotLight",
			(0, 1.5, -th / 2 - 0.5), Range=12, Angle=120, Face=e("NormalId.Back"))], cam=wall_view, light=NIGHT))
	box = [blk((4, 0.2, 4), (0, 0.1, 0)), blk((4, 0.2, 4), (0, 3.9, 0)), blk((0.2, 3.6, 4), (-1.9, 2, 0)),
		blk((0.2, 3.6, 4), (1.9, 2, 0)), blk((3.6, 3.6, 0.2), (0, 2, -1.9)), blk((3.6, 3.6, 0.2), (0, 2, 1.9))]
	out.append(case("leak-closed-box", world=[floor()] + box + [lamp("PointLight", (0, 2, 0), Range=14)], cam=VIEW, light=NIGHT))
	out.append(case("leak-light-in-solid", world=[floor(), blk((3, 3, 3), (0, 1.5, 0)), lamp("PointLight", (0, 1.5, 0), Range=10)],
		cam=VIEW, light=NIGHT))
	out.append(case("light-hair-above-floor", world=[floor(), lamp("PointLight", (0, 0.05, 0), Range=10)], cam=VIEW, light=NIGHT))
	for ang in (3, 10):
		out.append(case(f"spot-grazing-wall-{ang}deg", world=[floor(), blk((16, 6, 0.5), (0, 3, -2)),
			blk((0.1, 0.1, 0.1), (-7, 3, -1.6), rot=(0, ang - 90, 0), Transparency=1, children=[inst("SpotLight", {"Range": 20,
			"Brightness": 3, "Angle": 30, "Face": e("NormalId.Front"), "Shadows": True})]), blk((0.3, 2, 0.3), (-2, 3, -1.5))],
			cam=camera((0, 3, 9), (0, 3, -2), 60), light=NIGHT))
	for th in (0.05, 0.3):
		out.append(case(f"point-thin-pole-{th}", world=[floor(), blk((th, 4, th), (0, 2, 0)), lamp("PointLight", (1.2, 3, 0.8),
			Range=12)], cam=VIEW, light=NIGHT))
	for slit in (0.1, 0.5):
		out.append(case(f"sun-through-slit-{slit}", world=[floor(), blk((12, 8, 0.5), (-6 - slit / 2, 4, -3)),
			blk((12, 8, 0.5), (6 + slit / 2, 4, -3))], cam=camera((2, 5, 6), (0, 0, -6), 60), light=lighting(ClockTime=13,
			GeographicLatitude=0)))
	# Two walls meeting at a corner, touching with no overlap, the light behind them
	corner = [floor(), blk((8, 6, 0.4), (0, 3, -0.2)), blk((0.4, 6, 8), (-4.2, 3, 3.8))]
	inside = camera((3, 3, 6), (-4, 2.5, 0), 60)
	out.append(case("seam-corner-sun", world=corner, cam=inside, light=lighting(ClockTime=9)))
	out.append(case("seam-corner-low-sun", world=corner, cam=inside, light=lighting(ClockTime=7)))
	out.append(case("seam-corner-point", world=corner + [lamp("PointLight", (-6, 2.5, -2), Range=14)], cam=inside, light=NIGHT))
	out.append(case("seam-corner-gap-0.02", world=[floor(), blk((8, 6, 0.4), (0.02, 3, -0.2)), blk((0.4, 6, 8), (-4.2, 3, 3.8))]
		+ [lamp("PointLight", (-6, 2.5, -2), Range=14)], cam=inside, light=NIGHT))
	return out

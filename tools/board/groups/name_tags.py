"""Humanoid name and health display: the name over a rig's head at camera distances either side of the text size steps
(20 and 50 studs) and through the fade at the end of NameDisplayDistance, health under it at levels either side of their
colour stops, HealthDisplayType and HealthDisplayDistance, DisplayDistanceType, DisplayName, parts between the camera and
the head, several rigs, post effects and fog (the tag is drawn after them), and odd heads. The board's client has a
local player with no character, so its distances are the camera's. Team colours need players on teams, which a
case built from parts cannot make, so they are not here."""

from kit import camera, case, c3, cf, e, floor, inst, lighting, part, v3

TITLE = "Name and health over heads"
ORDER = 28

SCENE = "avatar"
HEAD_Y = {"R6": 4.5, "R15": 5.2}
NAME = "Hamburgefonstiv"
VIEWER = [["DisplayDistanceType", e("HumanoidDisplayDistanceType.Viewer")]]


def at(d, kind="R6", up=0.0, side=0.0):
	"""A camera d studs before the head's centre, level with it (plus `up` and `side`), looking at it."""
	y = HEAD_Y[kind]
	return camera((side, y + up, -d), (0, y + 0.8, 0), 45)


def rig(kind="R6", props=None, pos=(0, 0, 0), **spec):
	out = {"type": kind, "at": list(pos), "name": NAME, "humanoidProps": VIEWER + (props or [])}
	out.update(spec)
	return out


def health(h, mx=100, kind="DisplayWhenDamaged"):
	return [["MaxHealth", mx], ["Health", h], ["HealthDisplayType", e(f"HumanoidHealthDisplayType.{kind}")]]


def one(name, rigs, cam, world=None, **kw):
	return case(name, scene=SCENE, world=[floor(Size=v3(400, 1, 400))] + (world or []),
		rigs=rigs if isinstance(rigs, list) else [rigs], cam=cam, **kw)


def wall(z, y, size, **props):
	return part(Size=v3(*size), CFrame=cf(0, y, z), Color=c3(0.4, 0.45, 0.5), **props)


def cases():
	out = []
	# The name alone, at camera distances either side of the size steps
	for d in (6, 12, 19, 21, 35, 48, 52, 75):
		out.append(one(f"name-at-{d}", rig(), at(d)))
	# Through the fade over the last tenth of NameDisplayDistance (100, then 50)
	for d in (90.5, 92, 94, 96, 98, 99.5, 101):
		out.append(one(f"fade-100-at-{d}", rig(), at(d)))
	for d in (46, 48.5):
		out.append(one(f"fade-50-at-{d}", rig(props=[["NameDisplayDistance", 50]]), at(d)))
	# Health under the name at 12 studs: levels either side of the colour stops (10, 50, 80 %)
	for h in (90, 80, 75, 50, 30, 25, 10, 5, 1):
		out.append(one(f"health-{h}", rig(props=health(h)), at(12)))
	out.append(one("health-dead", rig(props=health(0)), at(12)))
	out.append(one("health-full-always-on", rig(props=health(100, kind="AlwaysOn")), at(12)))
	out.append(one("health-damaged-always-off", rig(props=health(40, kind="AlwaysOff")), at(12)))
	out.append(one("health-max-200", rig(props=health(150, 200)), at(12)))
	for d in (21, 52):
		out.append(one(f"health-50-at-{d}", rig(props=health(50)), at(d)))
	out.append(one("health-distance-20-at-30", rig(props=health(50) + [["HealthDisplayDistance", 20]]), at(30)))
	out.append(one("health-fade-50-at-47", rig(props=health(50) + [["HealthDisplayDistance", 50]]), at(47)))
	# Who shows: DisplayDistanceType, DisplayName, names
	out.append(one("type-none", rig(props=[["DisplayDistanceType", e("HumanoidDisplayDistanceType.None")]]), at(12)))
	out.append(one("type-subject-hidden", rig(props=[["DisplayDistanceType", e("HumanoidDisplayDistanceType.Subject")],
		["NameDisplayDistance", 20]]), at(30)))
	out.append(one("type-subject-far", rig(props=[["DisplayDistanceType", e("HumanoidDisplayDistanceType.Subject")],
		["NameDisplayDistance", 200]]), at(150)))
	out.append(one("display-name", rig(props=[["DisplayName", "Display Name"]]), at(12)))
	out.append(one("long-name", rig(name="Averyveryverylongnamethatgoesonandon"), at(12)))
	out.append(one("name-digits-symbols", rig(name="Q_9 x-7 AGgy"), at(12)))
	# Parts between the camera and the head (hide the tag), or over the name alone (do not)
	out.append(one("wall-on-line", rig(), at(16), world=[wall(-8, 4.9, (3, 2, 0.3))]))
	out.append(one("board-over-name", rig(), at(16), world=[wall(-8, 5.95, (3, 0.9, 0.3))]))
	out.append(one("wall-half-transparent", rig(), at(16), world=[wall(-8, 4.9, (3, 2, 0.3), Transparency=0.5)]))
	out.append(one("wall-no-query", rig(), at(16), world=[wall(-8, 4.9, (3, 2, 0.3), CanCollide=False, CanQuery=False)]))
	out.append(one("wall-rig-no-occlusion", rig(props=[["NameOcclusion", e("NameOcclusion.NoOcclusion")]]), at(16),
		world=[wall(-8, 4.9, (3, 2, 0.3))]))
	# Several rigs
	out.append(one("two-overlapping", [rig(pos=(0, 0, 0)), rig(pos=(0.6, 0, 10), props=health(60))], at(8)))
	out.append(one("three-depths", [rig(pos=(-3, 0, 0)), rig(pos=(0, 0, 12), props=health(20)), rig(pos=(4, 0, 32))],
		camera((0, 5, -8), (0, 4, 10), 50)))
	# After the post effects, and over fog and night
	out.append(one("color-correction-red", rig(props=health(50)), at(12), world=[inst("ColorCorrectionEffect", {
		"TintColor": c3(1, 0.3, 0.3), "Saturation": -0.5}, parent="Lighting")]))
	out.append(one("exposure-plus-2", rig(props=health(50)), at(12), light=lighting(ExposureCompensation=2)))
	out.append(one("bloom-strong", rig(props=health(50)), at(12), world=[inst("BloomEffect", {"Intensity": 3, "Size": 40,
		"Threshold": 0.5}, parent="Lighting")]))
	out.append(one("blur", rig(props=health(50)), at(12), world=[inst("BlurEffect", {"Size": 12}, parent="Lighting")]))
	out.append(one("night", rig(props=health(50)), at(12), light=lighting(ClockTime=0)))
	out.append(one("fog", rig(props=health(50)), at(30), light=lighting(FogEnd=32, FogColor=c3(0.6, 0.6, 0.7))))
	# Other heads and rigs
	out.append(one("r15", rig("R15", props=health(50)), at(12, "R15")))
	out.append(one("scaled-3", rig(scale=3, props=health(50)), camera((0, 13.5, -20), (0, 14, 0), 45)))
	out.append(one("head-ball", rig(head="Ball"), at(12)))
	out.append(one("laid-down", rig(pos=(0, 0.5, 2), tilt=-90, props=health(50)), camera((5, 5, -10), (0, 2, 0), 45)))
	out.append(one("seen-from-above", rig(props=health(50)), camera((0.01, 25, -2), (0, 4.5, 0), 45)))
	out.append(one("seen-from-side", rig(props=health(50)), camera((12, 4.5, 0), (0, 5.3, 0), 45)))
	out.append(one("quality-1", rig(props=health(50)), at(12), quality=1))
	out.append(one("wide-view-1280", rig(props=health(50)), at(12), size=(1280, 720)))
	return out

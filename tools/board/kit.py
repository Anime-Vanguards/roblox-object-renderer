"""Helpers for writing board cases (tools/board/README.md): typed Context values, instance specs and cameras.

A group module in tools/board/groups/ defines TITLE (its name on the page) and cases(), a list of case dicts made with
case() below. Values a builder turns into Roblox types are tagged dicts ({"$c3": [r, g, b]} ...), decoded by
board.value in scenes/_board.luau. Every number a case uses is written into its Context, never drawn from a random
generator on either side, so the client and r-object build the same world.
"""
import json
import random
import re


# Typed values (scenes/_board.luau DECODE)
def e(name):
	"""An Enum item, "Material.Neon"."""
	return {"$e": name}


def c3(r, g, b):
	return {"$c3": [r, g, b]}


def rgb(r, g, b):
	return {"$rgb": [r, g, b]}


def v3(x, y, z):
	return {"$v3": [x, y, z]}


def v2(x, y):
	return {"$v2": [x, y]}


def cf(x, y, z, rx=None, ry=None, rz=None):
	"""A position, and a rotation in degrees about X, then Y, then Z."""
	if rx is None and ry is None and rz is None:
		return {"$cf": [x, y, z]}
	return {"$cf": [x, y, z, rx or 0, ry or 0, rz or 0]}


def look(eye, target):
	return {"$look": [list(eye), list(target)]}


def ns(*points):
	"""A NumberSequence: one number, or (time, value[, envelope]) keypoints."""
	if len(points) == 1 and not isinstance(points[0], (list, tuple)):
		return {"$ns": points[0]}
	return {"$ns": [list(p) for p in points]}


def cs(*points):
	"""A ColorSequence: (r, g, b), or (time, r, g, b) keypoints."""
	if len(points) == 1:
		return {"$cs": list(points[0])}
	return {"$cs": [list(p) for p in points]}


def nr(lo, hi=None):
	return {"$nr": [lo, lo if hi is None else hi]}


def udim(s, o):
	return {"$udim": [s, o]}


def udim2(sx, ox, sy, oy):
	return {"$udim2": [sx, ox, sy, oy]}


def faces(*names):
	return {"$faces": list(names)}


def ref(id_):
	return {"$ref": id_}


# Instance specs (board.build)
def inst(class_, props=None, children=None, parent=None, id_=None):
	spec = {"class": class_, "props": [[k, v] for k, v in (props or {}).items()]}
	if children:
		spec["children"] = list(children)
	if parent:
		spec["parent"] = parent
	if id_:
		spec["id"] = id_
	return spec


PART_DEFAULTS = {"Material": e("Material.SmoothPlastic"), "Color": c3(0.64, 0.64, 0.64)}


def part(class_="Part", children=None, id_=None, **props):
	"""A part with the board's defaults (SmoothPlastic, mid grey) unless props say otherwise. Shape goes first."""
	merged = {}
	if "Shape" in props:
		merged["Shape"] = props.pop("Shape")
	merged.update(PART_DEFAULTS if class_ in ("Part", "WedgePart", "CornerWedgePart", "TrussPart", "MeshPart") else {})
	merged.update(props)
	return inst(class_, merged, children, id_=id_)


def kids(*specs):
	return list(specs)


def floor(**props):
	"""The board's floor: 64 x 1 x 64, its top at y = 0."""
	base = {"Name": "Floor", "Size": v3(64, 1, 64), "CFrame": cf(0, -0.5, 0)}
	base.update(props)
	return part(**base)


def lighting(**props):
	"""Lighting properties as the ordered pairs Context.lighting takes."""
	return [[k, v] for k, v in props.items()]


def camera(eye, target, fov=50):
	return {"eye": [float(x) for x in eye], "target": [float(x) for x in target], "fov": float(fov)}


# The cameras most cases share: a three-quarter view of the origin from 12 studs, and a few around it
CAM = camera((7, 6, 9), (0, 1.5, 0), 50)
CAM_FRONT = camera((0, 2, 10), (0, 2, 0), 50)
CAM_TOP = camera((0.01, 14, 0), (0, 0, 0), 50)
CAM_LOW = camera((9, 0.6, 3), (0, 1, 0), 50)
CAM_FAR = camera((40, 25, 50), (0, 1, 0), 30)


# A night sky's stars twinkle, so where they show the client never stops changing: a scene at night takes one frame
# (README.md "The client"), and its takes measure the twinkle as the client's noise. Night: ClockTime outside this
# range, about when the sun is below the horizon.
DAY = (6.3, 17.7)


def at_night(light):
	clock = dict(light or ()).get("ClockTime")
	return isinstance(clock, (int, float)) and not DAY[0] <= clock <= DAY[1]


# The frame kept is this many frames after the scene is built, unless a case says otherwise (README.md "The client")
KEPT_AT = 120
# The client fetches material packs, terrain materials and MaterialVariant maps over the network and streams their
# detail once a scene shows them up close: a 2022 or old material took 90-120 frames to stop changing in a fresh
# session, a variant's own pack about 270, and a variant frame can hold still for 200 frames before its pack lands. So
# a case that shows one keeps a later frame: about three times the longest arrival measured.
KEPT_AT_TEXTURED = 360
KEPT_AT_VARIANT = 720
FLAT = {"SmoothPlastic", "Neon", "Glass", "ForceField"}


def textured(context):
	"""What network-backed textures a case's Context shows: "variant", "textured" or None."""
	text = json.dumps(context)
	if '"MaterialVariant"' in text or re.search(r'"[A-Za-z]+Name"', text) and '"MaterialService"' in text:
		return "variant"
	materials = set(re.findall(r'"Material\.([A-Za-z]+)"', text))
	if materials - FLAT or "FillBlock" in text or "FillBall" in text or "FillRegion" in text:
		return "textured"
	return None


# A case that shows GUI runs as a player sees it (README.md "GUI cases"): the client with Roblox's core scripts, r-object with
# r-interface. Every other case runs neither, so neither side shows any of Roblox's own GUI.
GUI_CLASSES = ("ScreenGui", "BillboardGui", "SurfaceGui")
# The builders that make Humanoids, and whether such a Humanoid shows its name when the rig's spec does not say: Roblox's
# default (Viewer) in scenes/character.luau, None in scenes/avatar.luau
NAMED = {"character": True, "avatar": False}
NO_NAME = {"$e": "HumanoidDisplayDistanceType.None"}


def shows_gui(scene, context):
	"""Whether a case's world shows GUI: a GUI object in its specs, or a Humanoid whose name shows (a rig of a builder
	in NAMED, or a Humanoid in the specs, which shows its name by default). A builder that makes GUI some other way
	says so with case(gui=True); board.py render refuses a case that draws GUI without being marked."""
	text = json.dumps(context)
	if re.search(r'"class": "(%s)"' % "|".join(GUI_CLASSES), text) or '"class": "Humanoid"' in text:
		return True
	for rig in context.get("rigs") or []:
		if rig.get("humanoid", True) is False:
			continue
		named = NAMED.get(scene, True)
		for prop, value in rig.get("humanoidProps") or []:
			if prop == "DisplayDistanceType":
				named = value != NO_NAME
		if named:
			return True
	return False


def case(name, world=None, light=None, cam=CAM, services=None, actions=None, size=(640, 360), quality=21, settle=None, frames=None, scene="world", note=None,
		tolerance=None, time=None, gui=None, **context):
	"""One board case. `world` is a list of instance specs, `light` Lighting pairs (lighting()), `cam` a camera().
	`frames`: how many frames 30 apart the client takes after `settle` frames (the last is kept, and must agree with
	the one before): 3, or 1 at night or for what never stops moving; `settle` by default puts the last at KEPT_AT. A
	`tolerance` looser than the client's own noise needs {"reason": "..."} and is counted apart on the page. `time`: the
	moment r-object's side is drawn (render --time, seconds after the build; 0 when not given). The client's moment is its
	capture's, so a case with motion stops it in its builder (a task that freezes it after so many frames) and has r-object
	drawn past that moment. `gui`: whether the case shows GUI (shows_gui decides when not given)."""
	if frames is None:
		frames = 1 if at_night(light) else 3
	ctx = dict(context)
	if world is not None:
		ctx["world"] = world
	if light is not None:
		ctx["lighting"] = light
	if services:
		ctx["services"] = [list(t) for t in services]
	if actions:
		ctx["actions"] = [list(t) for t in actions]
	if settle is None:
		kept = {"variant": KEPT_AT_VARIANT, "textured": KEPT_AT_TEXTURED}.get(textured(ctx), KEPT_AT)
		settle = kept - 30 * (frames - 1)
	out = {"name": name, "scene": scene, "context": ctx, "camera": cam, "size": list(size), "quality": quality,
		"settle": settle, "frames": frames}
	if note:
		out["note"] = note
	if time is not None:
		out["time"] = float(time)
	if shows_gui(scene, ctx) if gui is None else gui:
		out["gui"] = True
	if tolerance:
		assert tolerance.get("reason"), f"{name}: a tolerance needs a reason"
		out["tolerance"] = tolerance
	return out


def rng(group, seed):
	"""The seeded generator a group's fuzz set draws from (Python's, on the authoring side only)."""
	return random.Random(f"{group}:{seed}")


def r3(r, lo, hi, nd=2):
	return [round(r.uniform(lo, hi), nd) for _ in range(3)]


MATERIALS_2022 = ["Plastic", "SmoothPlastic", "Wood", "WoodPlanks", "Slate", "Concrete", "CorrodedMetal",
	"DiamondPlate", "Foil", "Grass", "Ice", "Marble", "Granite", "Brick", "Pebble", "Sand", "Fabric", "Metal",
	"Cobblestone", "Rock", "Glacier", "Snow", "Sandstone", "Mud", "Basalt", "Ground", "CrackedLava", "Asphalt",
	"LeafyGrass", "Salt", "Limestone", "Pavement", "Cardboard", "Carpet", "CeramicTiles", "ClayRoofTiles",
	"RoofShingles", "Leather", "Plaster", "Rubber"]
MATERIALS_SPECIAL = ["Neon", "Glass", "ForceField"]

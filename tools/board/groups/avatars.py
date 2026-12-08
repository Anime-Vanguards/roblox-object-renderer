"""Avatars: R6 and R15-layout rigs dressed in Shirts, Pants and ShirtGraphics (Roblox's own content images as
templates, so where each template region lands shows), with accessories at the head, face, back, shoulders, waist and
hand, faces with their own colour and transparency, head shapes, BodyColors at the extremes, body scales, bent elbows
and knees, body parts of other materials, and under other light. One property changes against a fixed rig where it
can, so a failure points at that property."""

from kit import KEPT_AT_TEXTURED, c3, camera, case, cf, e, floor, inst, lighting, part, rgb, rng, textured, v3

TITLE = "Avatars: clothing, accessories, faces, poses"
ORDER = 27

SCENE = "avatar"
FRONT = camera((0, 4, -9), (0, 2.8, 0), 45)
BACK = camera((0, 4, 9), (0, 2.8, 0), 45)
SIDE = camera((9, 4, -2), (0, 2.8, 0), 45)
THREE = camera((5.5, 4.5, -7), (0, 2.8, 0), 45)
TORSO = {"R6": camera((0, 3.2, -4.2), (0, 3, 0), 40), "R15": camera((0, 3.6, -4.2), (0, 3.4, 0), 40)}
HEAD = {"R6": camera((0, 4.7, -3.2), (0, 4.5, 0), 40), "R15": camera((0, 5.4, -3.2), (0, 5.2, 0), 40)}
LEGS = {"R6": camera((0, 1.2, -4.5), (0, 1.1, 0), 40), "R15": camera((0, 1.4, -4.5), (0, 1.3, 0), 40)}

T = "rbxasset://textures/"
GRID16, GRID4, GRAD, EDITOR, SHEET = T + "grid16.png", T + "grid4.png", T + "gradient.png", \
	T + "AvatarEditorImages/AvatarEditor.png", T + "AvatarEditorImages/Sheet.png"
SKIN = [["HeadColor3", c3(0.96, 0.8, 0.6)], ["TorsoColor3", c3(0.05, 0.4, 0.75)], ["LeftArmColor3", c3(0.96, 0.8, 0.6)],
	["RightArmColor3", c3(0.96, 0.8, 0.6)], ["LeftLegColor3", c3(0.2, 0.25, 0.3)], ["RightLegColor3", c3(0.2, 0.25, 0.3)]]
PARTS = ("HeadColor3", "TorsoColor3", "LeftArmColor3", "RightArmColor3", "LeftLegColor3", "RightLegColor3")


def body(*rgb_):
	return [[n, c3(*rgb_)] for n in PARTS]


def rig(kind="R6", at=(0, 0, 0), **spec):
	out = {"type": kind, "at": list(at), "colors": SKIN}
	out.update(spec)
	return out


def one(name, rigs, cam=FRONT, world=None, **kw):
	return case(name, scene=SCENE, world=[floor()] + (world or []), rigs=rigs if isinstance(rigs, list) else [rigs], cam=cam, **kw)


def acc(at="hat", **spec):
	out = {"at": at}
	out.update(spec)
	return out


def cases():
	out = []
	for kind in ("R6", "R15"):
		k = kind
		# Clothing: one garment at a time, then together, tinted, seen from the back and close
		out.append(one(f"{k}-shirt-grid", rig(k, shirt={"template": GRID16}), TORSO[k]))
		out.append(one(f"{k}-shirt-grid-whole", rig(k, shirt={"template": GRID16})))
		out.append(one(f"{k}-pants-grid", rig(k, pants={"template": GRID16}), LEGS[k]))
		out.append(one(f"{k}-pants-grid-whole", rig(k, pants={"template": GRID16})))
		out.append(one(f"{k}-shirt-and-pants", rig(k, shirt={"template": GRID4}, pants={"template": GRAD})))
		out.append(one(f"{k}-shirt-and-pants-back", rig(k, shirt={"template": GRID4}, pants={"template": GRAD}), BACK))
		out.append(one(f"{k}-shirt-and-pants-side", rig(k, shirt={"template": GRID4}, pants={"template": GRAD}), SIDE))
		out.append(one(f"{k}-shirt-photo", rig(k, shirt={"template": EDITOR}), TORSO[k]))
		out.append(one(f"{k}-shirt-sheet", rig(k, shirt={"template": SHEET}), TORSO[k]))
		out.append(one(f"{k}-shirt-tint-red", rig(k, shirt={"template": GRID4, "props": [["Color3", c3(1, 0.2, 0.2)]]}), TORSO[k]))
		out.append(one(f"{k}-pants-tint-dark", rig(k, pants={"template": GRID16, "props": [["Color3", c3(0.3, 0.3, 0.3)]]}), LEGS[k]))
		out.append(one(f"{k}-graphic-grid", rig(k, graphic={"texture": GRID4}), TORSO[k]))
		out.append(one(f"{k}-graphic-tint", rig(k, graphic={"texture": GRID4, "props": [["Color3", c3(0.2, 1, 0.4)]]}), TORSO[k]))
		out.append(one(f"{k}-graphic-over-shirt", rig(k, shirt={"template": GRID16}, graphic={"texture": T + "face.png"}), TORSO[k]))
		out.append(one(f"{k}-dressed-night-lamp", rig(k, shirt={"template": GRID4}, pants={"template": GRID16}),
			world=[part(Size=v3(0.3, 0.3, 0.3), CFrame=cf(1.5, 4, -2.5), Transparency=1, children=[inst("PointLight", {
				"Range": 10, "Brightness": 3, "Color": c3(1, 0.85, 0.6)})])], light=lighting(ClockTime=0)))
		# Accessories at each place, of a few kinds
		out.append(one(f"{k}-acc-hat-mesh", rig(k, accessories=[acc("hat", size=[2, 1, 2], scale=[1.3, 0.6, 1.3])]), THREE))
		out.append(one(f"{k}-acc-hat-ball-neon", rig(k, accessories=[acc("hat", shape="Ball", size=[1.2, 1.2, 1.2],
			props=[["Material", e("Material.Neon")], ["Color", c3(1, 0.3, 0.1)]])]), THREE))
		out.append(one(f"{k}-acc-hat-glass", rig(k, accessories=[acc("hat", shape="Block", size=[2.2, 0.8, 2.2],
			props=[["Material", e("Material.Glass")], ["Transparency", 0.4], ["Color", c3(0.6, 0.8, 1)]])]), THREE))
		out.append(one(f"{k}-acc-hat-half-transparent", rig(k, accessories=[acc("hat", size=[2, 1, 2], scale=[1.3, 0.6, 1.3],
			props=[["Transparency", 0.5], ["Color", c3(0.9, 0.9, 0.1)]])]), THREE))
		out.append(one(f"{k}-acc-hat-textured", rig(k, accessories=[acc("hat", size=[2, 1, 2], scale=[1.4, 0.7, 1.4],
			texture=GRID4)]), THREE))
		out.append(one(f"{k}-acc-face-visor", rig(k, accessories=[acc("face", shape="Block", size=[1.4, 0.3, 0.2],
			props=[["Color", c3(0.05, 0.05, 0.05)], ["Reflectance", 0.4]])]), HEAD[k]))
		out.append(one(f"{k}-acc-back-plate", rig(k, accessories=[acc("back", shape="Block", size=[1.8, 2.2, 0.2],
			props=[["Color", c3(0.6, 0.1, 0.1)], ["Material", e("Material.Fabric")]])]), BACK))
		out.append(one(f"{k}-acc-shoulders", rig(k, accessories=[acc("leftShoulder", shape="Ball", size=[1.1, 1.1, 1.1],
			props=[["Material", e("Material.Metal")], ["Color", c3(0.7, 0.7, 0.75)]]), acc("rightShoulder", shape="Ball",
			size=[1.1, 1.1, 1.1], props=[["Material", e("Material.Metal")], ["Color", c3(0.7, 0.7, 0.75)]])]), THREE))
		out.append(one(f"{k}-acc-waist-belt", rig(k, accessories=[acc("waist", shape="Block", size=[2.1, 0.3, 1.1],
			props=[["Color", c3(0.35, 0.2, 0.1)], ["Material", e("Material.Leather")]])]), TORSO[k]))
		out.append(one(f"{k}-acc-hand-sword", rig(k, pose={"RightArm": [-90, 0, 0]}, accessories=[acc("rightHand",
			shape="Block", size=[0.2, 0.4, 4], offset=[0, 0, -1.6], props=[["Color", c3(0.8, 0.8, 0.85)],
			["Material", e("Material.Metal")]])]), THREE))
		out.append(one(f"{k}-acc-many", rig(k, accessories=[acc("hat", size=[2, 1, 2], scale=[1.3, 0.6, 1.3]),
			acc("face", shape="Block", size=[1.4, 0.3, 0.2]), acc("back", shape="Block", size=[1.8, 2.2, 0.2]),
			acc("waist", shape="Block", size=[2.1, 0.3, 1.1])]), THREE))
		# Faces and heads
		out.append(one(f"{k}-face-tint", rig(k, faceProps=[["Color3", c3(1, 0.2, 0.2)]]), HEAD[k]))
		out.append(one(f"{k}-face-half", rig(k, faceProps=[["Transparency", 0.5]]), HEAD[k]))
		out.append(one(f"{k}-face-other-image", rig(k, face=T + "sparkle.png"), HEAD[k]))
		out.append(one(f"{k}-face-on-dark-skin", rig(k, colors=body(0.15, 0.1, 0.07)), HEAD[k]))
		out.append(one(f"{k}-head-block", rig(k, head="block"), HEAD[k]))
		out.append(one(f"{k}-head-ball", rig(k, head="Ball"), HEAD[k]))
		out.append(one(f"{k}-head-cylinder", rig(k, head="Cylinder"), HEAD[k]))
		out.append(one(f"{k}-head-mesh-wide", rig(k, headScale=[1.6, 1.0, 1.25]), HEAD[k]))
		# BodyColors at the extremes and by RGB
		for label, col in (("black", (0, 0, 0)), ("white", (1, 1, 1)), ("red", (1, 0, 0)), ("cyan", (0, 1, 1))):
			out.append(one(f"{k}-body-{label}", rig(k, colors=body(*col))))
		out.append(one(f"{k}-body-rgb-mixed", rig(k, colors=[[n, rgb(30 * i + 20, 200 - 25 * i, 90 + 20 * i)] for i, n in
			enumerate(PARTS)])))
		# Body scales (Model:ScaleTo), where scenes/character.luau's 0.5, 2 and 4 leave off
		for s in (0.25, 0.75, 1.5, 3, 8):
			out.append(one(f"{k}-scale-{s}", rig(k, scale=s, shirt={"template": GRID4}),
				camera((0, 3 * s + 1, -8 * s - 1), (0, 2.8 * s, 0), 45)))
		# Poses held still: arms and legs, R15 elbows and knees apart from the limb
		poses = {
			"arms-up": {"LeftArm": [0, 0, -170], "RightArm": [0, 0, 170]},
			"reach-forward": {"LeftArm": [-90, 0, 0], "RightArm": [-90, 0, 0]},
			"kneel": {"LeftLeg": [-90, 0, 0], "RightLeg": [0, 0, 0]},
			"crossed": {"LeftArm": [-60, 0, 50], "RightArm": [-60, 0, -50]},
		}
		if k == "R15":
			poses.update({
				"elbows-bent": {"LeftArm": [-30, 0, 0], "RightArm": [-30, 0, 0], "LeftElbow": [-90, 0, 0], "RightElbow": [-90, 0, 0]},
				"knees-bent": {"LeftLeg": [-60, 0, 0], "RightLeg": [-60, 0, 0], "LeftKnee": [90, 0, 0], "RightKnee": [90, 0, 0]},
				"run": {"LeftArm": [40, 0, 0], "RightArm": [-50, 0, 0], "RightElbow": [-80, 0, 0], "LeftLeg": [-45, 0, 0],
					"LeftKnee": [60, 0, 0], "RightLeg": [30, 0, 0], "RightKnee": [20, 0, 0]},
			})
		for pname, angles in poses.items():
			out.append(one(f"{k}-pose-{pname}", rig(k, pose=angles, shirt={"template": GRID4}, pants={"template": GRID16}), THREE))
		# The rig as a whole: turned, tilted, laid down, of other materials
		out.append(one(f"{k}-laid-down", rig(k, at=(0, 0.5, 2), tilt=-90), camera((6, 6, -6), (0, 0.5, 0), 45)))
		out.append(one(f"{k}-yaw-135", rig(k, yaw=135, shirt={"template": GRID4}), FRONT))
		for mat, props in (("neon", [["Material", e("Material.Neon")]]), ("glass", [["Material", e("Material.Glass")],
				["Transparency", 0.3]]), ("forcefield", [["Material", e("Material.ForceField")]]), ("transparent",
				[["Transparency", 0.5]]), ("metal", [["Material", e("Material.Metal")]]), ("reflective", [["Reflectance", 0.6]])):
			out.append(one(f"{k}-parts-{mat}", rig(k, partProps=props)))
		# Light on a rig
		out.append(one(f"{k}-low-sun", rig(k, shirt={"template": GRID4}), light=lighting(ClockTime=7.2)))
		out.append(one(f"{k}-in-shadow", rig(k, shirt={"template": GRID4}), world=[part(Size=v3(40, 0.5, 40),
			CFrame=cf(0, 10, 0))]))
		out.append(one(f"{k}-spotlight-night", rig(k), world=[part(Size=v3(0.4, 0.4, 0.4), CFrame=cf(0, 9, -3, -70, 0, 0),
			Transparency=1, children=[inst("SpotLight", {"Range": 16, "Brightness": 5, "Angle": 35, "Face": e("NormalId.Front"),
				"Shadows": True})])], light=lighting(ClockTime=0)))
	# Several rigs at once, dressed alike and not
	out.append(one("line-up-dressed", [rig("R6" if i % 2 else "R15", (-6 + 3 * i, 0, 0), shirt={"template": [GRID4, GRID16,
		GRAD][i % 3]}, pants={"template": [GRID16, GRAD, GRID4][i % 3]}) for i in range(5)], camera((0, 5, -15), (0, 2.5, 0), 50)))
	out.append(one("close-pair-shadows", [rig("R6", (-1.2, 0, 0), yaw=30), rig("R15", (1.2, 0, 0.5), yaw=-30)],
		camera((4, 5, -8), (0, 2.5, 0), 45), light=lighting(ClockTime=16.5)))
	# Seeded fuzz: rig, clothing, accessories, face, pose and light mixed
	images = [GRID16, GRID4, GRAD, EDITOR]
	spots = ["hat", "face", "back", "front", "leftShoulder", "rightShoulder", "waist"]
	for seed in range(20):
		r = rng("avatars", seed)
		kind = r.choice(["R6", "R15"])
		spec = rig(kind, colors=[[n, c3(*[round(r.random(), 2) for _ in range(3)])] for n in PARTS], yaw=round(r.uniform(-50, 50), 1))
		if r.random() < 0.6:
			spec["shirt"] = {"template": r.choice(images)}
		if r.random() < 0.6:
			spec["pants"] = {"template": r.choice(images)}
		if r.random() < 0.3:
			spec["graphic"] = {"texture": r.choice(images)}
		spec["accessories"] = [acc(r.choice(spots), shape=r.choice(["Block", "Ball", "Cylinder", "mesh"]),
			size=[round(r.uniform(0.3, 1.6), 2) for _ in range(3)], props=[["Color", c3(*[round(r.random(), 2) for _ in range(3)])],
			["Material", e(f"Material.{r.choice(['Plastic', 'SmoothPlastic', 'Metal', 'Neon', 'Wood', 'Fabric'])}")]])
			for _ in range(r.randint(0, 3))]
		limbs = ["LeftArm", "RightArm", "LeftLeg", "RightLeg"] + (["LeftElbow", "RightElbow", "LeftKnee", "RightKnee"] if kind == "R15" else [])
		spec["pose"] = {l: [round(r.uniform(-80, 80), 1), 0, round(r.uniform(-30, 30), 1)] for l in limbs if r.random() < 0.4}
		out.append(one(f"fuzz-{seed:02d}", spec, r.choice([FRONT, THREE, SIDE]), light=lighting(ClockTime=round(r.uniform(8, 17), 2))))
	# (R15 rigs here are Parts, which a dressed rig's composite may not reach: a few garments tell, the rest would repeat)
	return [handles_textured(c) for c in out if not (c["name"].startswith("R15-") and c["name"][4:] in R15_SAME)]


def handles_textured(c):
	"""Accessory handles are Plastic, set in scenes/avatar.luau where kit.textured cannot see it: such a case keeps the
	frame a textured case keeps."""
	if textured(c["context"]) is None and any(r.get("accessories") for r in c["context"]["rigs"]):
		c["settle"] = KEPT_AT_TEXTURED - 30 * (c["frames"] - 1)
	return c


R15_SAME = {"shirt-grid-whole", "pants-grid-whole", "shirt-and-pants-back", "shirt-and-pants-side", "shirt-photo",
	"shirt-sheet", "pants-tint-dark", "graphic-tint", "graphic-over-shirt"}

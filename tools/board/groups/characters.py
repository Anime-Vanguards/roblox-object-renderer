"""Characters: R6 and R15-layout rigs built from parts with a Humanoid, BodyColors, a face, a ShirtGraphic, a hat,
frozen poses, Model:ScaleTo, name display on and off, and several rigs at once."""

from kit import camera, case, c3, e, floor, lighting, rgb, rng

TITLE = "Characters"
ORDER = 26

VIEW = camera((0, 4, -9), (0, 2.8, 0), 45)
CLOSE = camera((0, 4.6, -3.2), (0, 4.4, 0), 40)
NO_NAME = [["DisplayDistanceType", {"$e": "HumanoidDisplayDistanceType.None"}]]
SKIN = [["HeadColor3", c3(0.96, 0.8, 0.6)], ["TorsoColor3", c3(0.05, 0.4, 0.75)], ["LeftArmColor3", c3(0.96, 0.8, 0.6)],
	["RightArmColor3", c3(0.96, 0.8, 0.6)], ["LeftLegColor3", c3(0.2, 0.25, 0.3)], ["RightLegColor3", c3(0.2, 0.25, 0.3)]]
POSES = {
	"wave": {"RightArm": [0, 0, 150]},
	"walk": {"LeftArm": [30, 0, 0], "RightArm": [-30, 0, 0], "LeftLeg": [-30, 0, 0], "RightLeg": [30, 0, 0]},
	"t-pose": {"LeftArm": [0, 0, -90], "RightArm": [0, 0, 90]},
	"sit": {"LeftLeg": [90, 0, 0], "RightLeg": [90, 0, 0]},
}


def rig(kind="R6", at=(0, 0, 0), **spec):
	out = {"type": kind, "at": list(at), "humanoidProps": NO_NAME}
	out.update(spec)
	return out


def cases():
	out = []
	for kind in ("R6", "R15"):
		cam = VIEW
		out.append(case(f"{kind}-plain", scene="character", world=[floor()], rigs=[rig(kind)], cam=cam))
		out.append(case(f"{kind}-bodycolors", scene="character", world=[floor()], rigs=[rig(kind, colors=SKIN)], cam=cam))
		out.append(case(f"{kind}-face-close", scene="character", world=[floor()], rigs=[rig(kind, colors=SKIN)],
			cam=CLOSE if kind == "R6" else camera((0, 5.4, -3.2), (0, 5.2, 0), 40)))
		out.append(case(f"{kind}-no-face", scene="character", world=[floor()], rigs=[rig(kind, face=False)], cam=cam))
		out.append(case(f"{kind}-shirtgraphic", scene="character", world=[floor()], rigs=[rig(kind, colors=SKIN,
			graphic="rbxasset://textures/SurfacesDefault.png")], cam=cam))
		out.append(case(f"{kind}-hat", scene="character", world=[floor()], rigs=[rig(kind, colors=SKIN, hat={})], cam=cam))
		out.append(case(f"{kind}-name-shown", scene="character", world=[floor()], rigs=[rig(kind, name="Board",
			humanoidProps=[])], cam=cam))
		out.append(case(f"{kind}-no-humanoid", scene="character", world=[floor()], rigs=[rig(kind, humanoid=False,
			colors=SKIN)], cam=cam))
		for pose, angles in POSES.items():
			out.append(case(f"{kind}-pose-{pose}", scene="character", world=[floor()], rigs=[rig(kind, colors=SKIN,
				pose=angles)], cam=camera((5, 4, -7), (0, 2.8, 0), 45)))
		for s in (0.5, 2, 4):
			out.append(case(f"{kind}-scale-{s}", scene="character", world=[floor()], rigs=[rig(kind, colors=SKIN, scale=s)],
				cam=camera((0, 3 * s + 1, -8 * s), (0, 2.8 * s, 0), 45)))
		out.append(case(f"{kind}-back", scene="character", world=[floor()], rigs=[rig(kind, colors=SKIN, yaw=180)], cam=cam))
		out.append(case(f"{kind}-night", scene="character", world=[floor()], rigs=[rig(kind, colors=SKIN)], cam=cam,
			light=lighting(ClockTime=0)))
	out.append(case("crowd", scene="character", world=[floor()], rigs=[rig("R6" if k % 2 else "R15", (-6 + 3 * k, 0, k % 3),
		colors=[["TorsoColor3", rgb(40 * k, 100, 200 - 20 * k)]], yaw=20 * k) for k in range(5)],
		cam=camera((0, 6, -16), (0, 2.5, 0), 50)))
	for seed in range(24):
		r = rng("characters", seed)
		colors = [[n, c3(*[round(r.random(), 2) for _ in range(3)])] for n in ("HeadColor3", "TorsoColor3", "LeftArmColor3",
			"RightArmColor3", "LeftLegColor3", "RightLegColor3")]
		pose = {k: [round(r.uniform(-90, 90), 1), 0, round(r.uniform(-60, 60), 1)] for k in ("LeftArm", "RightArm", "LeftLeg",
			"RightLeg") if r.random() < 0.5}
		spec = rig(r.choice(["R6", "R15"]), colors=colors, pose=pose, yaw=round(r.uniform(-60, 60), 1))
		if r.random() < 0.3:
			spec["hat"] = {"color": c3(round(r.random(), 2), 0.3, 0.3)}
		out.append(case(f"fuzz-{seed:02d}", scene="character", world=[floor(Material=e("Material.Grass"),
			Color=c3(0.3, 0.6, 0.3))], rigs=[spec], cam=VIEW, light=lighting(ClockTime=round(r.uniform(7, 18), 2))))
	return out

"""Animated textures at fixed moments: a Beam's TextureSpeed scroll held after k frames (Wrap, Stretch and Static, speeds
either way, TextureLengths), Textures whose offsets a tween moves and a pause holds (each easing style, so the drawn
offset tells the eased value), a Decal's transparency and colour tweened the same way, and particle flipbooks (grid
layouts and modes) on single still particles. scenes/anim.luau holds the freezes and pauses; r-object is drawn at 1.5 s,
after them and before the client's capture."""

from kit import camera, case, cf, c3, e, floor, inst, ns, nr, cs, part, ref, v3

TITLE = "Animated textures"
ORDER = 21.5

SCENE = "anim"
LATE = 1.5
T = "rbxasset://textures/"
BEAM_CAM = camera((0, 3, -11), (0, 3, 0), 50)
TEX_CAM = camera((0, 2.5, -6.5), (0, 2.5, 0), 50)


def beam(mode="Wrap", length=3, speed=1.0, texture=T + "triangle.png", **props):
	base = {"Attachment0": ref("A0"), "Attachment1": ref("A1"), "Texture": texture, "TextureMode": e(f"TextureMode.{mode}"),
		"TextureLength": length, "TextureSpeed": speed, "Width0": 2, "Width1": 2, "Segments": 1, "FaceCamera": True,
		"LightEmission": 0, "LightInfluence": 0, "Color": cs((1, 1, 1)), "Transparency": ns(0)}
	base.update(props)
	return inst("Beam", base, id_="B")


def beam_world(**props):
	ends = part(Size=v3(0.2, 0.2, 0.2), CFrame=cf(0, 3, 0), Transparency=1, children=[
		inst("Attachment", {"Position": v3(-6, 0, 0)}, id_="A0"), inst("Attachment", {"Position": v3(6, 0, 0)}, id_="A1"),
		beam(**props)])
	return [floor(), part(Size=v3(14, 4, 0.5), CFrame=cf(0, 3, 2), Color=c3(0.15, 0.15, 0.18)), ends]


def beam_case(name, k=30, hold=0, **props):
	"""A beam scrolling until frame k, then held: TextureSpeed set to `hold` (0, or a speed too slow to move it again
	before the capture, which tells a beam that keeps its scroll at speed 0 from one that only sums its steps)."""
	return case(name, scene=SCENE, world=beam_world(**props), cam=BEAM_CAM, time=LATE,
		freeze=[{"id": "B", "prop": "TextureSpeed", "value": hold, "frames": k}])


def tex_world(texture=T + "grid4.png", face="Front", **props):
	base = {"Texture": texture, "Face": e(f"NormalId.{face}"), "StudsPerTileU": 2, "StudsPerTileV": 2}
	base.update(props)
	return [floor(), part(Size=v3(6, 4, 0.5), CFrame=cf(0, 2.5, 0), Color=c3(0.9, 0.9, 0.9), children=[
		inst("Texture", base, id_="X")])]


def tween_case(name, prop="OffsetStudsU", goal=4.0, style="Linear", dir_="Out", pause=30, time=2.0, world=None, cam=TEX_CAM):
	tween = {"id": "X", "prop": prop, "goal": goal, "time": time, "style": style, "dir": dir_}
	if pause is not None:
		tween["pause"] = pause
	return case(name, scene=SCENE, world=world or tex_world(), cam=cam, time=LATE, tweens=[tween])


def flipbook(layout, mode="Loop", rate=0.01, texture=T + "AvatarEditorImages/Sheet.png", **props):
	base = {"Texture": texture, "FlipbookLayout": e(f"ParticleFlipbookLayout.{layout}"),
		"FlipbookMode": e(f"ParticleFlipbookMode.{mode}"), "FlipbookFramerate": nr(rate), "Rate": 0, "Speed": nr(0),
		"Lifetime": nr(1000), "Size": ns(4), "Transparency": ns(0), "Color": cs((1, 1, 1)), "LightEmission": 0,
		"LightInfluence": 0, "Rotation": nr(0), "RotSpeed": nr(0), "Drag": 0, "Acceleration": v3(0, 0, 0)}
	base.update(props)
	return [floor(), part(Size=v3(0.2, 0.2, 0.2), CFrame=cf(0, 3, 0), Transparency=1, children=[
		inst("ParticleEmitter", base, id_="P")])]


def cases():
	out = []
	# Beam scroll held after 30 frames (half a second): the speeds' phases 0.125-1.65 repeats, either way
	for speed in (0.25, 0.5, 1, 1.7, -1, 3.3):
		out.append(beam_case(f"beam-wrap-speed-{speed}", speed=speed))
	for mode in ("Stretch", "Static"):
		for speed in (0.5, 1, -1.7):
			out.append(beam_case(f"beam-{mode.lower()}-speed-{speed}", mode=mode, speed=speed))
	for k in (1, 10, 45):
		out.append(beam_case(f"beam-wrap-held-at-{k}", k=k, speed=1))
	for speed in (0.5, 1, -1.7):
		out.append(beam_case(f"beam-wrap-slowed-speed-{speed}", speed=speed, hold=0.0001))
	for length in (1, 6):
		out.append(beam_case(f"beam-wrap-length-{length}", length=length, speed=1))
	out.append(beam_case("beam-grid-texture", texture=T + "grid4.png", speed=0.6))
	out.append(beam_case("beam-curved", speed=1, CurveSize0=3, CurveSize1=-3, Segments=20))
	out.append(beam_case("beam-not-facing-camera", speed=1, FaceCamera=False))
	out.append(beam_case("beam-light-emission", speed=1, LightEmission=1, Color=cs((1, 0.5, 0.2))))
	# Beam left scrolling: the client's capture and r-object's moment agree only to a frame, which the takes measure
	out.append(case("beam-live-scroll-0.5", scene=SCENE, world=beam_world(speed=0.5), cam=BEAM_CAM, settle=60, frames=1,
		time=round(61 / 60, 4)))
	out.append(case("beam-live-scroll-2", scene=SCENE, world=beam_world(speed=2), cam=BEAM_CAM, settle=60, frames=1,
		time=round(61 / 60, 4)))
	# Texture offsets tweened over 2 s and paused after 30 frames (a quarter of the way), easing style by style
	for style in ("Linear", "Sine", "Quad", "Cubic", "Quart", "Quint", "Exponential", "Circular", "Back", "Bounce", "Elastic"):
		out.append(tween_case(f"texture-offset-{style}-out", style=style))
	out.append(tween_case("texture-offset-Quad-in", style="Quad", dir_="In"))
	out.append(tween_case("texture-offset-Sine-inout", style="Sine", dir_="InOut"))
	out.append(tween_case("texture-offset-Elastic-in", style="Elastic", dir_="In"))
	out.append(tween_case("texture-offset-v", prop="OffsetStudsV", goal=3.0, style="Quad"))
	out.append(tween_case("texture-offset-paused-at-1", pause=1))
	out.append(tween_case("texture-offset-paused-at-90", pause=90))
	out.append(tween_case("texture-offset-finished", pause=None, time=0.5))
	out.append(tween_case("texture-tile-size", prop="StudsPerTileU", goal=0.5, style="Linear"))
	out.append(tween_case("texture-transparency", prop="Transparency", goal=1.0, style="Linear"))
	out.append(tween_case("texture-color", prop="Color3", goal=c3(1, 0.1, 0.1), style="Linear"))
	out.append(tween_case("decal-transparency", prop="Transparency", goal=1.0, world=[floor(), part(Size=v3(6, 4, 0.5),
		CFrame=cf(0, 2.5, 0), children=[inst("Decal", {"Texture": T + "face.png", "Face": e("NormalId.Front")}, id_="X")])]))
	out.append(tween_case("texture-on-turned-part", world=[floor(), part(Size=v3(6, 4, 0.5), CFrame=cf(0, 2.5, 0, 0, 35, 0),
		Color=c3(0.9, 0.9, 0.9), children=[inst("Texture", {"Texture": T + "grid16.png", "Face": e("NormalId.Front"),
		"StudsPerTileU": 3, "StudsPerTileV": 3}, id_="X")])]))
	# Flipbooks on one still particle (emitted at the build, Lifetime 1000, Speed 0): the first cell of each layout
	fcam = camera((0, 3, -7), (0, 3, 0), 50)
	for layout in ("Grid2x2", "Grid4x4", "Grid8x8"):
		tex = T + "grid4.png" if layout == "Grid2x2" else T + "AvatarEditorImages/Sheet.png"
		for mode in ("Loop", "OneShot", "PingPong"):
			out.append(case(f"flipbook-{layout}-{mode}", scene=SCENE, world=flipbook(layout, mode, texture=tex), cam=fcam,
				actions=[["P", "Emit", 1]], time=LATE))
	out.append(case("flipbook-grid4x4-tinted", scene=SCENE, world=flipbook("Grid4x4", Color=cs((0.3, 1, 0.5))), cam=fcam,
		actions=[["P", "Emit", 1]], time=LATE))
	out.append(case("flipbook-grid8x8-close", scene=SCENE, world=flipbook("Grid8x8", Size=ns(8)), cam=camera((0, 3, -5), (0, 3, 0), 70),
		actions=[["P", "Emit", 1]], time=LATE))
	out.append(case("flipbook-none-same-texture", scene=SCENE, world=flipbook("None"), cam=fcam, actions=[["P", "Emit", 1]], time=LATE))
	return out

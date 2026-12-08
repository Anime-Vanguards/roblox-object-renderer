"""BillboardGui and SurfaceGui: frames, text and images; AlwaysOnTop, LightInfluence, MaxDistance, sizes in scale and
offset, PixelsPerStud and SizingMode, faces, transparency. Text uses the default fonts the client ships."""

from kit import camera, case, cf, c3, e, floor, inst, part, rng, udim2, v3

TITLE = "BillboardGui and SurfaceGui"
ORDER = 22

VIEW = camera((0, 3, 8), (0, 2.5, 0), 50)
FACE_CAM = {"Front": camera((1, 3, -7), (0, 2, 0)), "Back": camera((1, 3, 7), (0, 2, 0)), "Top": camera((1, 8, 3), (0, 2, 0))}


def frame(color=(0.2, 0.5, 1), t=0, size=udim2(1, 0, 1, 0), **props):
	return inst("Frame", {"Size": size, "BackgroundColor3": c3(*color), "BackgroundTransparency": t, "BorderSizePixel": 0,
		**props})


def label(text="Board 123", size=udim2(1, 0, 1, 0), **props):
	return inst("TextLabel", {"Size": size, "Text": text, "TextScaled": True, "BackgroundTransparency": 1,
		"TextColor3": c3(1, 1, 1), **props})


def image(img="rbxasset://textures/face.png", **props):
	return inst("ImageLabel", {"Size": udim2(1, 0, 1, 0), "Image": img, "BackgroundTransparency": 1, **props})


def billboard(children, **props):
	return inst("BillboardGui", {"Size": udim2(4, 0, 2, 0), "StudsOffset": v3(0, 3, 0), **props}, children)


def holder(children=None):
	return part(Size=v3(1, 1, 1), CFrame=cf(0, 0.5, 0), children=children)


def cases():
	out = []
	out.append(case("billboard-frame", world=[floor(), holder([billboard([frame()])])], cam=VIEW))
	out.append(case("billboard-text", world=[floor(), holder([billboard([frame((0, 0, 0), 0.5), label()])])], cam=VIEW))
	out.append(case("billboard-image", world=[floor(), holder([billboard([image()])])], cam=VIEW))
	out.append(case("billboard-offset-size", world=[floor(), holder([billboard([frame((1, 0.3, 0))], Size=udim2(0, 200, 0, 50))])],
		cam=VIEW))
	for top in (False, True):
		out.append(case(f"billboard-alwaysontop-{top}", world=[floor(), holder([billboard([frame()], AlwaysOnTop=top,
			StudsOffset=v3(0, 1, 0))]), part(Size=v3(4, 4, 0.5), CFrame=cf(0, 2, 2))], cam=VIEW))
	for li in (0, 0.5, 1):
		out.append(case(f"billboard-lightinfluence-{li}", world=[floor(), holder([billboard([frame((1, 1, 1))],
			LightInfluence=li)])], cam=VIEW, light=[["ClockTime", 19]]))
	out.append(case("billboard-maxdistance", world=[floor(), holder([billboard([frame()], MaxDistance=5)])], cam=VIEW))
	out.append(case("billboard-far", world=[floor(Size=v3(200, 1, 200)), part(Size=v3(1, 1, 1), CFrame=cf(0, 0.5, -60),
		children=[billboard([frame(), label()])])], cam=VIEW))
	for face in ("Front", "Back", "Top"):
		out.append(case(f"surfacegui-{face}", world=[floor(), part(Size=v3(4, 4, 4), CFrame=cf(0, 2, 0), children=[
			inst("SurfaceGui", {"Face": e(f"NormalId.{face}")}, [frame((0.9, 0.2, 0.2), 0, udim2(0.5, 0, 0.5, 0)), label()])])],
			cam=FACE_CAM[face]))
	for ppu in (10, 50, 200):
		out.append(case(f"surfacegui-pixelsperstud-{ppu}", world=[floor(), part(Size=v3(4, 4, 0.5), CFrame=cf(0, 2, 0), children=[
			inst("SurfaceGui", {"Face": e("NormalId.Back"), "SizingMode": e("SurfaceGuiSizingMode.PixelsPerStud"),
				"PixelsPerStud": ppu}, [label("Pixels")])])], cam=FACE_CAM["Back"]))
	for li in (0, 1):
		out.append(case(f"surfacegui-lightinfluence-{li}", world=[floor(), part(Size=v3(4, 4, 0.5), CFrame=cf(0, 2, 0), children=[
			inst("SurfaceGui", {"Face": e("NormalId.Back"), "LightInfluence": li}, [frame((1, 1, 1))])])], cam=FACE_CAM["Back"],
			light=[["ClockTime", 19]]))
	out.append(case("surfacegui-alwaysontop", world=[floor(), part(Size=v3(4, 4, 0.5), CFrame=cf(0, 2, 0), children=[
		inst("SurfaceGui", {"Face": e("NormalId.Back"), "AlwaysOnTop": True}, [frame()])]), part(Size=v3(2, 2, 0.5),
		CFrame=cf(0, 2, 2))], cam=FACE_CAM["Back"]))
	out.append(case("surfacegui-transparent", world=[floor(), part(Size=v3(4, 4, 0.5), CFrame=cf(0, 2, 0), children=[
		inst("SurfaceGui", {"Face": e("NormalId.Back")}, [frame((0, 1, 0), 0.6)])])], cam=FACE_CAM["Back"]))
	for seed in range(16):
		r = rng("gui", seed)
		kids = [frame((round(r.random(), 2), round(r.random(), 2), 1), round(r.random() * 0.8, 2),
			udim2(round(r.uniform(0.2, 1), 2), 0, round(r.uniform(0.2, 1), 2), 0))]
		if r.random() < 0.6:
			kids.append(label(r.choice(["A", "Hello", "0.5", "Board"]), TextColor3=c3(1, round(r.random(), 2), 0)))
		if r.random() < 0.5:
			out.append(case(f"fuzz-{seed:02d}", world=[floor(), holder([billboard(kids, Size=udim2(round(r.uniform(1, 6), 2), 0,
				round(r.uniform(1, 4), 2), 0), StudsOffset=v3(0, round(r.uniform(1, 4), 2), 0))])], cam=VIEW))
		else:
			out.append(case(f"fuzz-{seed:02d}", world=[floor(), part(Size=v3(4, 4, 0.5), CFrame=cf(0, 2, 0), children=[
				inst("SurfaceGui", {"Face": e("NormalId.Back")}, kids)])], cam=FACE_CAM["Back"]))
	return out

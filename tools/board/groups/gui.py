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
	return out + more()


# --- lane 2: images, frames, layout objects, SurfaceGuis on other shapes and in shadow, more billboard placement ---

T = "rbxasset://textures/"
BOARD_CAM = camera((0, 2.5, -7), (0, 2.5, 0), 50)


def front_board(kids, gui=None, rot=None, **props):
	g = {"Face": e("NormalId.Front"), "SizingMode": e("SurfaceGuiSizingMode.PixelsPerStud"), "PixelsPerStud": 50}
	g.update(gui or {})
	at = cf(0, 2.5, 0) if rot is None else cf(0, 2.5, 0, *rot)
	base = {"Color": c3(0.25, 0.25, 0.28)}
	base.update(props)
	return part(Size=v3(8, 4.5, 0.4), CFrame=at, children=[inst("SurfaceGui", g, kids)], **base)


def board_case(name, kids, gui=None, cam=BOARD_CAM, extra=None, rot=None, bprops=None, **kw):
	return case(name, world=[floor(), front_board(kids, gui, rot, **(bprops or {}))] + (extra or []), cam=cam, **kw)


def img(texture=T + "grid4.png", size=udim2(0.8, 0, 0.8, 0), **props):
	base = {"Size": size, "Position": udim2(0.1, 0, 0.1, 0), "Image": texture, "BackgroundTransparency": 1}
	base.update(props)
	return inst("ImageLabel", base)


def box(color=(0.9, 0.3, 0.2), size=udim2(0.5, 0, 0.5, 0), pos=udim2(0.25, 0, 0.25, 0), kids=None, **props):
	base = {"Size": size, "Position": pos, "BackgroundColor3": c3(*color), "BorderSizePixel": 0}
	base.update(props)
	return inst("Frame", base, kids)


def more():
	out = []
	# Images: scale types, tint, transparency, rect cut, resampling, a picture minified and magnified
	for st in ("Stretch", "Fit", "Crop"):
		out.append(board_case(f"image-scaletype-{st}", [img(T + "AvatarEditorImages/AvatarEditor.png", ScaleType=e(f"ScaleType.{st}"))]))
	out.append(board_case("image-scaletype-Tile", [img(ScaleType=e("ScaleType.Tile"), TileSize=udim2(0, 60, 0, 60))]))
	out.append(board_case("image-scaletype-Slice", [img(T + "blackBkg_square.png", ScaleType=e("ScaleType.Slice"),
		SliceCenter={"$rect": [8, 8, 16, 16]}, ImageColor3=c3(0.9, 0.8, 0.2))]))
	out.append(board_case("image-color-tint", [img(ImageColor3=c3(1, 0.3, 0.3))]))
	out.append(board_case("image-transparency-half", [img(ImageTransparency=0.5)]))
	out.append(board_case("image-rect-cut", [img(T + "AvatarEditorImages/Sheet.png", ImageRectOffset={"$v2": [0, 0]},
		ImageRectSize={"$v2": [512, 512]})]))
	for mode in ("Default", "Pixelated"):
		out.append(board_case(f"image-resample-{mode}", [img(T + "sparkle.png", ResampleMode=e(f"ResamplerMode.{mode}"))]))
	out.append(board_case("image-minified-far", [img(T + "grid16.png")], cam=camera((0, 3, -45), (0, 2.5, 0), 25)))
	out.append(board_case("image-alpha-over-frame", [box((0.1, 0.5, 0.9), udim2(1, 0, 1, 0), udim2(0, 0, 0, 0)), img(T + "glow.png")]))
	# Frames: borders, rotation, corners, strokes, gradients, order, clipping, anchoring
	for mode in ("Outline", "Middle", "Inset"):
		out.append(board_case(f"frame-border-{mode}", [box(BorderSizePixel=6, BorderColor3=c3(1, 1, 0),
			BorderMode=e(f"BorderMode.{mode}"))]))
	for rot in (15, 45):
		out.append(board_case(f"frame-rotation-{rot}", [box(Rotation=rot)]))
	for radius in ([0, 8], [0.5, 0]):
		out.append(board_case(f"frame-corner-{radius[0]}-{radius[1]}", [box(kids=[inst("UICorner", {"CornerRadius": {"$udim": radius}})])]))
	for th in (2, 8):
		out.append(board_case(f"frame-uistroke-{th}", [box(kids=[inst("UIStroke", {"Thickness": th, "Color": c3(0, 0, 0),
			"ApplyStrokeMode": e("ApplyStrokeMode.Border")})])]))
	out.append(board_case("frame-gradient-color", [box((1, 1, 1), kids=[inst("UIGradient", {"Color": {"$cs": [[0, 1, 0, 0],
		[1, 0, 0, 1]]}})])]))
	out.append(board_case("frame-gradient-transparency", [box((1, 1, 1), kids=[inst("UIGradient", {"Transparency": {"$ns": [
		[0, 0], [1, 1]]}})])]))
	out.append(board_case("frame-gradient-rotated", [box((1, 1, 1), kids=[inst("UIGradient", {"Color": {"$cs": [[0, 1, 1, 0],
		[1, 0, 1, 0.5]]}, "Rotation": 45})])]))
	out.append(board_case("frame-zindex-sibling", [box((1, 0, 0), ZIndex=2), box((0, 1, 0), pos=udim2(0.4, 0, 0.4, 0), ZIndex=1)]))
	out.append(board_case("frame-zindex-global", [box((1, 0, 0), ZIndex=2, kids=[box((0, 0, 1), udim2(1, 0, 1, 0),
		udim2(0.3, 0, 0.3, 0), ZIndex=1)]), box((0, 1, 0), pos=udim2(0.4, 0, 0.4, 0), ZIndex=1)],
		gui={"ZIndexBehavior": e("ZIndexBehavior.Global")}))
	for clip in (True, False):
		out.append(board_case(f"frame-clips-{clip}", [box((0.2, 0.2, 0.9), ClipsDescendants=clip, kids=[box((1, 0.8, 0),
			udim2(1, 0, 1, 0), udim2(0.6, 0, 0.6, 0))])]))
	out.append(board_case("frame-anchor-centre", [box(AnchorPoint={"$v2": [0.5, 0.5]}, pos=udim2(0.5, 0, 0.5, 0))]))
	out.append(board_case("frame-nested-transparent", [box((0, 0, 0), udim2(0.8, 0, 0.8, 0), udim2(0.1, 0, 0.1, 0),
		BackgroundTransparency=0.5, kids=[box((1, 1, 1), BackgroundTransparency=0.5)])]))
	out.append(board_case("frame-list-layout", [box((0.1, 0.1, 0.1), udim2(1, 0, 1, 0), udim2(0, 0, 0, 0), kids=[
		inst("UIListLayout", {"FillDirection": e("FillDirection.Horizontal"), "Padding": {"$udim": [0, 10]}})] + [
		box((i / 4, 1 - i / 4, 0.5), udim2(0, 60, 0, 60), udim2(0, 0, 0, 0)) for i in range(5)])]))
	out.append(board_case("frame-aspect-and-padding", [box((0.1, 0.1, 0.1), udim2(1, 0, 1, 0), udim2(0, 0, 0, 0), kids=[
		inst("UIPadding", {"PaddingLeft": {"$udim": [0, 30]}, "PaddingTop": {"$udim": [0, 20]}}),
		box((1, 0.5, 0), udim2(1, 0, 1, 0), udim2(0, 0, 0, 0), kids=[inst("UIAspectRatioConstraint", {"AspectRatio": 1})])])]))
	out.append(board_case("frame-uiscale", [box(kids=[inst("UIScale", {"Scale": 0.5})])]))
	out.append(board_case("canvasgroup-transparency", [inst("CanvasGroup", {"Size": udim2(0.8, 0, 0.8, 0), "Position":
		udim2(0.1, 0, 0.1, 0), "GroupTransparency": 0.5, "BackgroundTransparency": 1}, [box((1, 0, 0)), box((0, 0, 1),
		pos=udim2(0.4, 0, 0.4, 0))])]))
	# SurfaceGuis on other shapes and materials, hidden, given an Adornee, and in a shadow
	frame = lambda: [box((0.9, 0.2, 0.2), udim2(1, 0, 1, 0), udim2(0, 0, 0, 0)), img()]
	for shape, face, cam in (("Ball", "Front", BOARD_CAM), ("Cylinder", "Left", camera((-7, 2.5, 0), (0, 2.5, 0), 50))):
		out.append(case(f"surfacegui-on-{shape}", world=[floor(), part(Shape=e(f"PartType.{shape}"), Size=v3(4, 4, 4),
			CFrame=cf(0, 2.5, 0), children=[inst("SurfaceGui", {"Face": e(f"NormalId.{face}")}, frame())])], cam=cam))
	out.append(case("surfacegui-on-wedge-slope", world=[floor(), part("WedgePart", Size=v3(4, 4, 4), CFrame=cf(0, 2, 0, 0, 180, 0),
		children=[inst("SurfaceGui", {"Face": e("NormalId.Top")}, frame())])], cam=camera((0, 6, -6), (0, 2, 0), 50)))
	out.append(case("surfacegui-on-cornerwedge", world=[floor(), part("CornerWedgePart", Size=v3(4, 4, 4), CFrame=cf(0, 2, 0),
		children=[inst("SurfaceGui", {"Face": e("NormalId.Right")}, frame())])], cam=camera((6, 4, -5), (0, 2, 0), 50)))
	for t in (0.5, 1):
		out.append(board_case(f"surfacegui-part-transparency-{t}", frame(), bprops={"Transparency": t}))
	for mat in ("Neon", "Glass"):
		out.append(board_case(f"surfacegui-on-{mat.lower()}", frame(), bprops={"Material": e(f"Material.{mat}")}))
	out.append(board_case("surfacegui-disabled", frame(), gui={"Enabled": False}))
	out.append(case("surfacegui-adornee", world=[floor(), part(Size=v3(8, 4.5, 0.4), CFrame=cf(0, 2.5, 0), id_="target"),
		inst("SurfaceGui", {"Face": e("NormalId.Front"), "Adornee": {"$ref": "target"}}, frame(), parent="Workspace")],
		cam=BOARD_CAM))
	for li in (0, 1):
		out.append(board_case(f"surfacegui-shadowed-li-{li}", [box((1, 1, 1), udim2(1, 0, 1, 0), udim2(0, 0, 0, 0))],
			gui={"LightInfluence": li}, extra=[part(Size=v3(4, 0.3, 6), CFrame=cf(-2, 8, -3))]))
	out.append(board_case("surfacegui-turned-from-sun", frame(), gui={"LightInfluence": 1}, rot=(0, 160, 0),
		cam=camera((0, 2.5, 7), (0, 2.5, 0), 50)))
	# Billboards: more placement and sizing
	bb = lambda **p: inst("BillboardGui", {"Size": udim2(4, 0, 2, 0), "StudsOffset": v3(0, 3, 0), **p}, [frame_bb()])
	out.append(case("billboard-size-offset-pixels", world=[floor(), holder([bb(Size=udim2(2, 40, 1, 20))])], cam=VIEW))
	out.append(case("billboard-attachment-adornee", world=[floor(), part(Size=v3(1, 1, 1), CFrame=cf(0, 0.5, 0), children=[
		inst("Attachment", {"Position": v3(2, 1, 0)}, id_="att")]), inst("BillboardGui", {"Size": udim2(3, 0, 1.5, 0),
		"Adornee": {"$ref": "att"}}, [frame_bb()], parent="Workspace")], cam=VIEW))
	out.append(case("billboard-corner-gradient", world=[floor(), holder([inst("BillboardGui", {"Size": udim2(4, 0, 2, 0),
		"StudsOffset": v3(0, 3, 0)}, [box((1, 1, 1), udim2(1, 0, 1, 0), udim2(0, 0, 0, 0), kids=[inst("UICorner",
		{"CornerRadius": {"$udim": [0.3, 0]}}), inst("UIGradient", {"Color": {"$cs": [[0, 1, 0.5, 0], [1, 0.2, 0.2, 1]]}})])])])],
		cam=VIEW))
	out.append(case("billboard-image-glow", world=[floor(), holder([inst("BillboardGui", {"Size": udim2(4, 0, 4, 0),
		"StudsOffset": v3(0, 3, 0), "LightInfluence": 0}, [img(T + "glow.png", size=udim2(1, 0, 1, 0), Position=udim2(0, 0, 0, 0))])])],
		cam=VIEW, light=[["ClockTime", 0]]))
	out.append(case("billboard-many-overlapping", world=[floor()] + [part(Size=v3(0.5, 0.5, 0.5), CFrame=cf(-3 + 1.5 * i, 0.25, i),
		children=[inst("BillboardGui", {"Size": udim2(3, 0, 1.5, 0), "StudsOffset": v3(0, 2, 0)}, [box((i / 4, 0.5, 1 - i / 4),
		udim2(1, 0, 1, 0), udim2(0, 0, 0, 0), BackgroundTransparency=0.3)])]) for i in range(5)], cam=VIEW))
	for seed in range(16, 28):
		r = rng("gui", seed)
		kids = [box(tuple(round(r.random(), 2) for _ in range(3)), udim2(round(r.uniform(0.3, 1), 2), 0, round(r.uniform(0.3, 1), 2), 0),
			udim2(round(r.uniform(0, 0.3), 2), 0, round(r.uniform(0, 0.3), 2), 0), Rotation=r.choice([0, 0, 10, 30]),
			BackgroundTransparency=round(r.random() * 0.6, 2))]
		if r.random() < 0.5:
			kids[0]["children"] = [inst("UICorner", {"CornerRadius": {"$udim": [round(r.random() * 0.5, 2), 0]}})]
		if r.random() < 0.5:
			kids.append(img(r.choice([T + "grid4.png", T + "glow.png", T + "sparkle.png", T + "whiteCircle.png"]),
				ImageColor3=c3(1, round(r.random(), 2), round(r.random(), 2))))
		out.append(board_case(f"fuzz-{seed:02d}", kids, gui={"LightInfluence": r.choice([0, 1])}, rot=(0, round(r.uniform(-35, 35), 1), 0)))
	return out


def frame_bb():
	return inst("Frame", {"Size": udim2(1, 0, 1, 0), "BackgroundColor3": c3(0.2, 0.6, 1), "BorderSizePixel": 0})

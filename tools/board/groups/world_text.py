"""Text in the world: TextLabels on SurfaceGuis and BillboardGuis. Fonts (Enum.Font and FontFace weights and styles),
TextSize steps, TextScaled, rich text tags one at a time, TextStroke and UIStroke, alignment, wrapping, truncation and
line height; SurfaceGui faces, PixelsPerStud, SizingMode, LightInfluence, Brightness, ZOffset, AlwaysOnTop and
MaxDistance; BillboardGui text at distances (offset sizes stay in pixels, scale sizes shrink), LightInfluence,
AlwaysOnTop, MaxDistance, distance limits and offsets. A fixed board and one property changed at a time, then fuzz."""

from kit import camera, case, cf, c3, e, floor, inst, lighting, part, rng, udim2, v3

TITLE = "Text in the world"
ORDER = 23

TEXT = "Hamburgefonstiv 0123"
FRONT = camera((0, 2.5, -7.5), (0, 2.5, 0), 50)
ANGLED = camera((4.5, 3.2, -6.5), (0, 2.5, 0), 50)
BB = camera((0, 3, -8), (0, 3, 0), 50)


def label(text=TEXT, size=32, **props):
	base = {"Size": udim2(1, 0, 1, 0), "BackgroundTransparency": 1, "Text": text, "TextSize": size, "TextScaled": False,
		"TextColor3": c3(1, 1, 1), "Font": e("Font.SourceSans")}
	base.update(props)
	return inst("TextLabel", base)


def back(color=(0.08, 0.1, 0.16)):
	return inst("Frame", {"Size": udim2(1, 0, 1, 0), "BackgroundColor3": c3(*color), "BorderSizePixel": 0})


def board(kids, face="Front", ppu=50, size=(8, 4.5, 0.4), at=(0, 2.5, 0), rot=None, gui=None, **props):
	"""A board with a SurfaceGui on `face`, laid out at `ppu` pixels a stud unless `gui` says otherwise."""
	g = {"Face": e(f"NormalId.{face}"), "SizingMode": e("SurfaceGuiSizingMode.PixelsPerStud"), "PixelsPerStud": ppu}
	g.update(gui or {})
	c = cf(*at) if rot is None else cf(*at, *rot)
	props = {"Color": c3(0.3, 0.3, 0.32), **props}
	return part(Size=v3(*size), CFrame=c, children=[inst("SurfaceGui", g, kids)], **props)


def surf(name, cam=FRONT, world=None, **kw):
	return case(name, world=[floor()] + (world or []), cam=cam, **kw)


def text_board(name, cam=FRONT, world=None, bg=True, ppu=50, gui=None, bprops=None, light=None, **lprops):
	kids = ([back()] if bg else []) + [label(**lprops)]
	return case(name, world=[floor(), board(kids, ppu=ppu, gui=gui, **(bprops or {}))] + (world or []), cam=cam, light=light)


def stroked(text=TEXT, size=40, **stroke):
	return inst("TextLabel", {"Size": udim2(1, 0, 1, 0), "BackgroundTransparency": 1, "Text": text, "TextSize": size,
		"TextColor3": c3(1, 1, 1), "Font": e("Font.SourceSansBold")}, [inst("UIStroke", stroke)])


def billboard(kids, size=udim2(0, 220, 0, 50), offset=(0, 3, 0), **props):
	return inst("BillboardGui", {"Size": size, "StudsOffset": v3(*offset), **props}, kids)


def holder(*guis, at=(0, 0.5, 0)):
	return part(Size=v3(1, 1, 1), CFrame=cf(*at), children=list(guis))


def bb_case(name, gui, cam=BB, world=None, floor_size=64, **kw):
	return case(name, world=[floor(Size=v3(floor_size, 1, floor_size)), holder(gui)] + (world or []), cam=cam, **kw)


FONTS = ["Legacy", "Arial", "ArialBold", "SourceSans", "SourceSansBold", "SourceSansSemibold", "SourceSansLight",
	"SourceSansItalic", "Bodoni", "Garamond", "Cartoon", "Code", "Highway", "SciFi", "Arcade", "Fantasy", "Antique",
	"Gotham", "GothamBold", "GothamBlack", "AmaticSC", "Bangers", "Creepster", "DenkOne", "Fondamento", "FredokaOne",
	"GrenzeGotisch", "IndieFlower", "JosefinSans", "Jura", "Kalam", "LuckiestGuy", "Merriweather", "Michroma", "Nunito",
	"Oswald", "PatrickHand", "PermanentMarker", "Roboto", "RobotoCondensed", "RobotoMono", "Sarpanch", "SpecialElite",
	"TitilliumWeb", "Ubuntu", "BuilderSans", "BuilderSansBold", "Arimo"]
FAMILY = "rbxasset://fonts/families/SourceSansPro.json"
RICH = {
	"bold-italic": "<b>Bold</b> and <i>italic</i> text",
	"underline-strike": "<u>under</u> and <s>struck</s> out",
	"colors": '<font color="#FF3030">red</font> <font color="rgb(40,200,90)">green</font> <font color="#3070FF">blue</font>',
	"sizes": '<font size="48">Big</font> mid <font size="14">small</font>',
	"faces": '<font face="Arcade">Arcade</font> <font face="Bangers">Bangers</font> <font face="Code">Code</font>',
	"weights": '<font weight="heavy">Heavy</font> <font weight="light">Light</font> <font weight="900">Black</font>',
	"stroke": '<stroke color="#00A2FF" joins="miter" thickness="2" transparency="0.25">Stroke</stroke> plain',
	"mark": 'a <mark color="#FFFF00" transparency="0.5">marked</mark> word',
	"line-break": "first line<br/>second line",
	"caps": "<uppercase>upper</uppercase> <smallcaps>Small Caps</smallcaps>",
	"transparency": '<font transparency="0.6">faint</font> solid',
	"escapes": "&lt;tag&gt; &amp; 5 &gt; 3 &quot;q&quot;",
	"nested": '<b><i><font color="#FFAA00">all <u>three</u></font></i></b>',
}


def cases():
	out = []
	# Fonts, at one size on one board
	for font in FONTS:
		out.append(text_board(f"font-{font}", Font=e(f"Font.{font}")))
	for weight, style in (("Thin", None), ("Light", None), ("SemiBold", None), ("Bold", None), ("Heavy", None),
			("Regular", "Italic"), ("Bold", "Italic")):
		spec = [FAMILY, weight] + ([style] if style else [])
		out.append(text_board(f"fontface-{weight}{'-' + style if style else ''}", FontFace={"$font": spec}))
	# Sizes, then TextScaled in boxes of three shapes
	for size in (6, 9, 12, 14, 18, 24, 36, 54, 80, 100):
		out.append(text_board(f"size-{size}", size=size))
	for w, h in ((1, 0.25), (1, 1), (0.4, 0.8)):
		out.append(surf(f"scaled-{w}x{h}", world=[board([back(), label(TextScaled=True, Size=udim2(w, 0, h, 0))])]))
	out.append(surf("scaled-wrapped-long", world=[board([back(), label("A longer line of text that has to wrap to fit "
		"inside its box", TextScaled=True, TextWrapped=True)])]))
	# Rich text, one tag at a time
	for name, text in RICH.items():
		out.append(text_board(f"rich-{name}", text=text, RichText=True))
	out.append(text_board("rich-off-shows-tags", text=RICH["bold-italic"], RichText=False))
	# Strokes
	for t in (0, 0.5):
		out.append(text_board(f"textstroke-{t}", TextStrokeTransparency=t, TextStrokeColor3=c3(0, 0, 0), bg=False))
	out.append(text_board("textstroke-red-on-dark", TextStrokeTransparency=0, TextStrokeColor3=c3(1, 0, 0)))
	for th in (1, 3, 6):
		out.append(surf(f"uistroke-{th}", world=[board([stroked(Thickness=th, Color=c3(0.1, 0.2, 0.9))])]))
	for join in ("Round", "Bevel", "Miter"):
		out.append(surf(f"uistroke-join-{join}", world=[board([stroked("WAVY MW", 70, Thickness=5, Color=c3(0, 0, 0),
			LineJoinMode=e(f"LineJoinMode.{join}"))])]))
	out.append(surf("uistroke-half-transparent", world=[board([back((0.9, 0.9, 0.9)), stroked(Thickness=3, Color=c3(0, 0, 0),
		Transparency=0.5)])]))
	# Alignment, wrapping, truncation, line height, transparency
	for x in ("Left", "Center", "Right"):
		for y in ("Top", "Center", "Bottom"):
			out.append(text_board(f"align-{x}-{y}", size=24, TextXAlignment=e(f"TextXAlignment.{x}"),
				TextYAlignment=e(f"TextYAlignment.{y}")))
	long = "A long sentence that runs past the edge of its box and keeps going for a while"
	out.append(text_board("wrapped", text=long, TextWrapped=True))
	out.append(text_board("not-wrapped-clipped", text=long))
	out.append(text_board("truncate-at-end", text=long, TextTruncate=e("TextTruncate.AtEnd")))
	for lh in (0.7, 1.6):
		out.append(text_board(f"line-height-{lh}", text=long, TextWrapped=True, LineHeight=lh))
	out.append(text_board("max-graphemes-7", MaxVisibleGraphemes=7))
	out.append(text_board("text-transparency-0.5", TextTransparency=0.5))
	out.append(text_board("text-black-on-white", TextColor3=c3(0, 0, 0), bg=False, bprops={"Color": c3(1, 1, 1)}))
	out.append(text_board("text-saturated-green", TextColor3=c3(0, 1, 0)))
	# SurfaceGui: faces, turns, PixelsPerStud, SizingMode
	cams = {"Left": camera((-7.5, 2.5, 0), (0, 2.5, 0), 50), "Right": camera((7.5, 2.5, 0), (0, 2.5, 0), 50),
		"Top": camera((0, 9, -1.5), (0, 2.5, 0), 50), "Bottom": camera((0, 0.6, -6), (0, 4.5, 0), 60)}
	for face, cam in cams.items():
		size = (0.4, 4.5, 8) if face in ("Left", "Right") else (8, 0.4, 4.5)
		at = (0, 2.5, 0) if face != "Bottom" else (0, 5, 0)
		out.append(surf(f"face-{face}", cam=cam, world=[board([back(), label()], face=face, size=size, at=at)]))
	out.append(surf("board-turned-30", world=[board([back(), label()], rot=(0, 30, 0))]))
	out.append(surf("board-tilted-60", world=[board([back(), label()], rot=(60, 0, 0))]))
	out.append(surf("board-grazing-80", world=[board([back(), label()], rot=(0, 80, 0))]))
	for ppu in (5, 20, 100, 400):
		out.append(text_board(f"ppu-{ppu}", ppu=ppu, TextScaled=True))
	for w, h in ((200, 112), (1600, 900)):
		out.append(text_board(f"fixed-canvas-{w}", gui={"SizingMode": e("SurfaceGuiSizingMode.FixedSize"),
			"CanvasSize": {"$v2": [w, h]}}, size=round(32 * w / 400)))
	# SurfaceGui light: LightInfluence and Brightness by day and under a red lamp at night
	lamp = part(Size=v3(0.3, 0.3, 0.3), CFrame=cf(-2, 3, -2.5), Transparency=1, children=[inst("PointLight", {"Range": 8,
		"Brightness": 3, "Color": c3(1, 0.3, 0.2)})])
	for li in (0, 0.5, 1):
		out.append(text_board(f"lightinfluence-{li}-day", gui={"LightInfluence": li}))
		out.append(text_board(f"lightinfluence-{li}-lamp-night", gui={"LightInfluence": li}, world=[lamp],
			light=lighting(ClockTime=0)))
	for b in (2, 5):
		out.append(text_board(f"brightness-{b}", gui={"LightInfluence": 0, "Brightness": b}))
	out.append(surf("in-a-shadow", world=[board([back((0.8, 0.8, 0.8)), label(TextColor3=c3(0.1, 0.1, 0.1))],
		gui={"LightInfluence": 1}), part(Size=v3(3, 0.3, 6), CFrame=cf(-1, 9, -2))]))
	out.append(surf("zoffset-two-guis", world=[part(Size=v3(8, 4.5, 0.4), CFrame=cf(0, 2.5, 0), children=[
		inst("SurfaceGui", {"Face": e("NormalId.Front"), "ZOffset": 0}, [back((0.9, 0.1, 0.1))]),
		inst("SurfaceGui", {"Face": e("NormalId.Front"), "ZOffset": 1}, [label("On top", size=80)])])]))
	out.append(surf("alwaysontop-behind-pillar", world=[board([back(), label()], gui={"AlwaysOnTop": True}),
		part(Size=v3(1.5, 6, 1.5), CFrame=cf(0, 3, -3))]))
	out.append(surf("maxdistance-hides", world=[board([back(), label()], gui={"MaxDistance": 5})]))
	out.append(surf("on-a-ball", cam=camera((0, 2.5, -6), (0, 2.5, 0), 50), world=[part(Shape=e("PartType.Ball"),
		Size=v3(4, 4, 4), CFrame=cf(0, 2.5, 0), children=[inst("SurfaceGui", {"Face": e("NormalId.Front")}, [back(), label(size=60)])])]))
	out.append(surf("on-a-cylinder", cam=camera((-6, 2.5, 0), (0, 2.5, 0), 50), world=[part(Shape=e("PartType.Cylinder"),
		Size=v3(4, 4, 4), CFrame=cf(0, 2.5, 0), children=[inst("SurfaceGui", {"Face": e("NormalId.Left")}, [back(), label(size=60)])])]))
	out.append(surf("far-minified", cam=camera((0, 3, -60), (0, 2.5, 0), 20), world=[board([back(), label()])]))
	out.append(surf("close-magnified", cam=camera((-1.5, 2.6, -1.2), (-1.5, 2.5, 0), 40), world=[board([back(), label()])]))
	# BillboardGui text: pixel-sized boxes at distances, scale-sized boxes, light, order and limits
	for d in (5, 15, 40, 100):
		out.append(bb_case(f"billboard-px-at-{d}", billboard([back(), label(size=24)]), camera((0, 3.5, -d), (0, 3.5, 0), 50),
			floor_size=260))
	for d in (5, 15, 40):
		out.append(bb_case(f"billboard-scaled-at-{d}", billboard([back(), label(TextScaled=True)], size=udim2(4, 0, 1, 0)),
			camera((0, 3.5, -d), (0, 3.5, 0), 50)))
	night_lamp = part(Size=v3(0.3, 0.3, 0.3), CFrame=cf(-1.5, 3.5, -1.5), Transparency=1, children=[inst("PointLight", {
		"Range": 8, "Brightness": 4, "Color": c3(0.3, 0.5, 1)})])
	for li in (0, 1):
		out.append(bb_case(f"billboard-lightinfluence-{li}-night", billboard([back((0.9, 0.9, 0.9)), label(TextColor3=c3(0, 0, 0))],
			LightInfluence=li), world=[night_lamp], light=lighting(ClockTime=0)))
	out.append(bb_case("billboard-brightness-3", billboard([back(), label()], Brightness=3, LightInfluence=0)))
	for top in (False, True):
		out.append(bb_case(f"billboard-alwaysontop-{top}", billboard([back(), label()], AlwaysOnTop=top, StudsOffset=v3(0, 1.5, 0)),
			world=[part(Size=v3(5, 4, 0.5), CFrame=cf(0, 2, -2))]))
	for md in (29, 31):
		out.append(bb_case(f"billboard-maxdistance-{md}-at-30", billboard([back(), label()], MaxDistance=md),
			camera((0, 3.5, -30), (0, 3.5, 0), 30)))
	out.append(bb_case("billboard-distance-limits", billboard([back(), label(TextScaled=True)], size=udim2(4, 0, 1, 0),
		DistanceLowerLimit=10, DistanceUpperLimit=20), camera((0, 3.5, -40), (0, 3.5, 0), 40)))
	out.append(bb_case("billboard-distance-step", billboard([back(), label(TextScaled=True)], size=udim2(4, 0, 1, 0),
		DistanceStep=7), camera((0, 3.5, -17), (0, 3.5, 0), 40)))
	out.append(bb_case("billboard-size-offset", billboard([back(), label()], SizeOffset={"$v2": [0.5, -0.5]})))
	out.append(bb_case("billboard-extents-offset", billboard([back(), label()], StudsOffset=v3(0, 0, 0), ExtentsOffset=v3(0, 2, 0))))
	out.append(bb_case("billboard-extents-world", billboard([back(), label()], StudsOffset=v3(0, 0, 0),
		ExtentsOffsetWorldSpace=v3(1, 2, 0)), cam=camera((5, 3, -7), (0, 2.5, 0), 50)))
	out.append(bb_case("billboard-offset-world", billboard([back(), label()], StudsOffset=v3(0, 0, 0),
		StudsOffsetWorldSpace=v3(2, 2.5, 0)), cam=camera((5, 3, -7), (0, 2.5, 0), 50)))
	out.append(bb_case("billboard-in-fog", billboard([back(), label()]), camera((0, 3.5, -25), (0, 3.5, 0), 40),
		light=lighting(FogEnd=30, FogColor=c3(0.7, 0.7, 0.75))))
	out.append(bb_case("billboard-clips-off", billboard([back(), label("A label far wider than its billboard box", size=30)],
		size=udim2(0, 120, 0, 40), ClipsDescendants=False)))
	out.append(bb_case("billboard-big-text-small-box", billboard([back(), label(size=100)], size=udim2(0, 300, 0, 110))))
	# Seeded fuzz: font, size, colours, stroke, alignment, face and layout
	for seed in range(20):
		r = rng("world-text", seed)
		props = {"Font": e(f"Font.{r.choice(FONTS)}"), "TextColor3": c3(*[round(r.random(), 2) for _ in range(3)]),
			"TextXAlignment": e(f"TextXAlignment.{r.choice(['Left', 'Center', 'Right'])}"),
			"TextYAlignment": e(f"TextYAlignment.{r.choice(['Top', 'Center', 'Bottom'])}")}
		if r.random() < 0.4:
			props["TextStrokeTransparency"] = round(r.random(), 2)
		if r.random() < 0.3:
			props["TextScaled"] = True
		if r.random() < 0.3:
			props["RichText"] = True
			text = r.choice(list(RICH.values()))
		else:
			text = r.choice([TEXT, "Board", "0.5 + 7", "QWERTY yuiop", "AAAA"])
		size = r.choice([10, 14, 20, 28, 40, 64])
		bgc = tuple(round(r.random(), 2) for _ in range(3))
		if r.random() < 0.5:
			out.append(case(f"fuzz-{seed:02d}", world=[floor(), board([back(bgc), label(text, size, **props)],
				ppu=r.choice([25, 50, 80]), rot=(0, round(r.uniform(-40, 40), 1), 0))], cam=r.choice([FRONT, ANGLED])))
		else:
			out.append(bb_case(f"fuzz-{seed:02d}", billboard([back(bgc), label(text, size, **props)],
				size=udim2(0, r.choice([120, 220, 320]), 0, r.choice([40, 60, 120]))), camera((0, 3.5, -round(r.uniform(6, 30), 1)),
				(0, 3.5, 0), 50)))
	return out

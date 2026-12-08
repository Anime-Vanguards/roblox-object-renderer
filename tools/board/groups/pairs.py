"""A seeded pairwise fuzz across the board's domains: one subject part beside a white reference block, its shape,
material, transparency, reflectance, surface layer, size and the 2022 materials switch crossed with the light, air,
post effect, highlight and camera, so that every pair of values from any two of those factors meets in at least one
case. A failing case names its row's values; the case that holds just its pair (two factors, the rest at their first
value) tells which pair breaks."""

from kit import camera, case, cf, c3, e, floor, inst, lighting, part, rng, v3

TITLE = "Pairwise fuzz across domains"
ORDER = 46

FACTORS = {
	"shape": ["Block", "Ball", "Cylinder", "Wedge", "CornerWedge"],
	"material": ["SmoothPlastic", "Plastic", "Metal", "Glass", "Neon", "ForceField", "Brick", "Marble"],
	"transparency": [0, 0.4, 0.8],
	"reflectance": [0, 0.6],
	"layer": ["none", "decal", "texture"],
	"size": [3, 0.4, 9],
	"materials2022": [True, False],
	"light": ["day", "low-sun", "dusk", "night-point", "night-spot", "night-surface"],
	"air": ["none", "fog", "atmosphere"],
	"post": ["none", "bloom", "color", "blur"],
	"highlight": [False, True],
	"view": ["near", "far", "grazing"],
}
NAMES = list(FACTORS)
NIGHT = lighting(ClockTime=0, Brightness=0, Ambient=c3(0.03, 0.03, 0.04), OutdoorAmbient=c3(0.05, 0.05, 0.07))
LIGHTS = {"day": lighting(ClockTime=14.5), "low-sun": lighting(ClockTime=7.2), "dusk": lighting(ClockTime=17.6),
	"night-point": NIGHT, "night-spot": NIGHT, "night-surface": NIGHT}
SHORT = {"SmoothPlastic": "smooth", "ForceField": "ff", "CornerWedge": "cwedge", "Cylinder": "cyl"}


def covering(seed=0, candidates=60):
	"""Rows of FACTORS' value indices covering every pair of values of any two factors (greedy, AETG-style): each row
	is the best of `candidates` random rows built factor by factor toward the pairs still uncovered."""
	r = rng("pairs", seed)
	sizes = [len(FACTORS[n]) for n in NAMES]
	todo = {(a, i, b, j) for a in range(len(NAMES)) for b in range(a + 1, len(NAMES)) for i in range(sizes[a])
		for j in range(sizes[b])}
	rows = []
	while todo:
		best, best_gain = None, -1
		for _ in range(candidates):
			order = list(range(len(NAMES)))
			r.shuffle(order)
			row = [None] * len(NAMES)
			for f in order:
				scores = []
				for v in range(sizes[f]):
					s = sum(1 for g in range(len(NAMES)) if row[g] is not None and (
						(min(f, g), v if f < g else row[g], max(f, g), row[g] if f < g else v) in todo))
					scores.append(s)
				top = max(scores)
				row[f] = r.choice([v for v, s in enumerate(scores) if s == top])
			gain = sum(1 for a in range(len(NAMES)) for b in range(a + 1, len(NAMES)) if (a, row[a], b, row[b]) in todo)
			if gain > best_gain:
				best, best_gain = row, gain
		rows.append(best)
		todo -= {(a, best[a], b, best[b]) for a in range(len(NAMES)) for b in range(a + 1, len(NAMES))}
	return rows


def subject(v):
	size = v["size"]
	props = {"Material": e("Material." + v["material"]), "Color": c3(0.85, 0.35, 0.15), "Transparency": v["transparency"],
		"Reflectance": v["reflectance"]}
	cls = "Part"
	if v["shape"] in ("Ball", "Cylinder"):
		props = {"Shape": e("PartType." + v["shape"]), **props}
	elif v["shape"] in ("Wedge", "CornerWedge"):
		cls = v["shape"] + "Part"
	kids = []
	if v["layer"] == "decal":
		kids.append(inst("Decal", {"Face": e("NormalId.Back"), "Texture": "rbxasset://textures/face.png"}))
	elif v["layer"] == "texture":
		kids += [inst("Texture", {"Face": e(f"NormalId.{f}"), "Texture": "rbxasset://textures/grid4.png",
			"StudsPerTileU": size / 3, "StudsPerTileV": size / 3}) for f in ("Back", "Top", "Right")]
	if v["highlight"]:
		kids.append(inst("Highlight", {"FillColor": c3(0.2, 0.6, 1), "FillTransparency": 0.6}))
	return part(cls, children=kids or None, Size=v3(size, size, size), CFrame=cf(0, size / 2, 0, 0, 20, 0), **props)


def world(v):
	size = v["size"]
	w = [floor(Size=v3(256, 1, 256)), subject(v), part(Size=v3(size, size, size), CFrame=cf(-size * 1.4, size / 2,
		-size * 0.6), Color=c3(0.95, 0.95, 0.95))]
	lamp = {"night-point": ("PointLight", {}), "night-spot": ("SpotLight", {"Angle": 60, "Face": e("NormalId.Bottom")}),
		"night-surface": ("SurfaceLight", {"Angle": 90, "Face": e("NormalId.Bottom")})}.get(v["light"])
	if lamp:
		w.append(part(Size=v3(size * 0.6, 0.2, size * 0.6), CFrame=cf(size * 0.6, size * 2.2, size * 0.8), Transparency=1,
			children=[inst(lamp[0], {"Range": size * 5, "Brightness": 2, "Shadows": True, **lamp[1]})]))
	if v["air"] == "atmosphere":
		w.append(inst("Atmosphere", {"Density": 0.2, "Offset": 0.1, "Haze": 1}, parent="Lighting"))
	post = {"bloom": ("BloomEffect", {"Intensity": 1, "Size": 24, "Threshold": 0.8}),
		"color": ("ColorCorrectionEffect", {"Contrast": 0.3, "Saturation": -0.4, "TintColor": c3(1, 0.9, 0.8)}),
		"blur": ("BlurEffect", {"Size": 6})}.get(v["post"])
	if post:
		w.append(inst(post[0], post[1], parent="Lighting"))
	return w


def view(v):
	s = v["size"]
	if v["view"] == "near":
		return camera((s * 1.6, s * 1.3, s * 2.2), (-s * 0.3, s * 0.45, 0), 50)
	if v["view"] == "far":
		return camera((s * 14, s * 7, s * 16), (-s * 0.3, s * 0.45, 0), 9)
	return camera((s * 3.5, s * 0.08, s * 0.6), (-s * 0.3, s * 0.3, 0), 50)


def build(name, v, note=None):
	light = list(LIGHTS[v["light"]])
	if v["air"] == "fog":
		light += lighting(FogStart=v["size"] * 2, FogEnd=v["size"] * 45, FogColor=c3(0.6, 0.65, 0.7))
	services = None if v["materials2022"] else [("MaterialService", "Use2022Materials", False)]
	return case(name, world=world(v), light=light, cam=view(v), services=services, note=note)


def label(v):
	def one(n):
		x = v[n]
		if isinstance(x, bool):
			return n if x else None
		if n in ("transparency", "reflectance", "size"):
			return f"{n[0]}{x}"
		return SHORT.get(x, str(x).lower()) if x != "none" else None
	return "-".join(p for p in (one(n) for n in NAMES) if p and p not in ("materials2022",)) + (
		"" if v["materials2022"] else "-legacy")


def cases():
	out = []
	for k, row in enumerate(covering()):
		v = {n: FACTORS[n][i] for n, i in zip(NAMES, row)}
		out.append(build(f"row{k:02d}", v, label(v)))
	# Singles: every factor at its first value, then each factor moved to each of its other values alone. A row that
	# differs while all of its singles match breaks on an interaction; a single that differs breaks on its own.
	base = {n: FACTORS[n][0] for n in NAMES}
	out.append(build("single-base", base, label(base) or "base"))
	for n in NAMES:
		for x in FACTORS[n][1:]:
			v = {**base, n: x}
			out.append(build(f"single-{n}-{str(x).lower()}", v, label(v)))
	return out

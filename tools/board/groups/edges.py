"""Edges and anti-aliasing: one bar in front of a far wall under flat light, its angle and its colours against the wall
varied one at a time (the anti-aliased edge's resolve), lines and parts thinner than a pixel, silhouettes against the
sky, fences and checkerboards fine enough to alias (moire), Neon and transparent edges, small specular highlights,
the same scene at other picture sizes and at the quality levels where anti-aliasing changes (none below 17, 2 samples
at 17, 4 from 18)."""

from kit import camera, case, cf, c3, e, floor, inst, lighting, part, rng, r3, v3

TITLE = "Edges and anti-aliasing"
ORDER = 41

# Flat light: no sun, no sky light, the same ambient on every face, so an edge's pixels differ only by coverage
FLAT = lighting(Brightness=0, EnvironmentDiffuseScale=0, EnvironmentSpecularScale=0, Ambient=c3(1, 1, 1),
	OutdoorAmbient=c3(1, 1, 1))
VIEW = camera((0, 2, 12), (0, 2, 0), 40)
PAIRS = {
	"black-on-white": ((0, 0, 0), (1, 1, 1)),
	"white-on-black": ((1, 1, 1), (0, 0, 0)),
	"grey-on-grey": ((0.45, 0.45, 0.45), (0.55, 0.55, 0.55)),
	"red-on-cyan": ((1, 0, 0), (0, 1, 1)),
	"dark-on-darker": ((0.08, 0.08, 0.08), (0.02, 0.02, 0.02)),
}


def wall(color=(1, 1, 1), z=-30):
	return part(Size=v3(120, 70, 1), CFrame=cf(0, 2, z), Color=c3(*color))


def bar(color, angle=0, width=0.3, length=12, at=(0, 2, 0), **props):
	return part(Size=v3(width, length, width), CFrame=cf(*at, 0, 0, angle), Color=c3(*color), **props)


def zoo():
	"""Bars at several angles, a ball, a thin line and a wedge, black on white."""
	return [wall(), bar((0, 0, 0), 1, at=(-4, 2, 0)), bar((0, 0, 0), 7, at=(-2, 2, 0)), bar((0, 0, 0), 30, at=(0.5, 2, 0)),
		bar((0, 0, 0), 84, at=(0, 4.5, 0)), bar((0, 0, 0), 45, width=0.03, at=(3, 2, 0)),
		part(Shape=e("PartType.Ball"), Size=v3(2, 2, 2), CFrame=cf(4.5, 0.5, 0), Color=c3(0, 0, 0)),
		part("WedgePart", Size=v3(1, 2, 2), CFrame=cf(-4.5, -0.5, 0, 0, 60, 0), Color=c3(0.2, 0.2, 0.2))]


def cases():
	out = []
	for pname, (fg, bg) in PAIRS.items():
		for angle in (1, 7, 30, 45, 84):
			out.append(case(f"bar-{pname}-{angle}deg", world=[wall(bg), bar(fg, angle)], cam=VIEW, light=FLAT))
	# Lines thinner than a pixel at two distances
	for w in (0.01, 0.03, 0.1):
		for d in (15, 60):
			out.append(case(f"line-w{w}-d{d}", world=[wall(), bar((0, 0, 0), 20, width=w, length=30)],
				cam=camera((0, 2, d), (0, 2, 0), 40), light=FLAT))
	# A grid of cubes smaller than a pixel, plain and Neon
	for s in (0.02, 0.06, 0.15):
		grid = [part(Size=v3(s, s, s), CFrame=cf(-2.25 + i * 0.5, -0.25 + j * 0.5, 0), Color=c3(0, 0, 0))
			for i in range(10) for j in range(10)]
		out.append(case(f"subpixel-cubes-{s}", world=[wall()] + grid, cam=camera((0, 2, 30), (0, 2, 0), 40), light=FLAT))
		neon = [part(Size=v3(s, s, s), CFrame=cf(-2.25 + i * 0.5, -0.25 + j * 0.5, 0), Color=c3(1, 0.6, 0.2),
			Material=e("Material.Neon")) for i in range(10) for j in range(10)]
		out.append(case(f"subpixel-neon-{s}", world=[wall((0.05, 0.05, 0.05))] + neon, cam=camera((0, 2, 30), (0, 2, 0), 40),
			light=FLAT))
	# Silhouettes against the sky, near and far, by day
	shapes = {
		"ball": part(Shape=e("PartType.Ball"), Size=v3(3, 3, 3), CFrame=cf(0, 5, 0), Color=c3(0.3, 0.3, 0.3)),
		"cylinder": part(Shape=e("PartType.Cylinder"), Size=v3(4, 2, 2), CFrame=cf(0, 5, 0, 0, 30, 70), Color=c3(0.3, 0.3, 0.3)),
		"wedge": part("WedgePart", Size=v3(3, 3, 3), CFrame=cf(0, 5, 0, 0, 35, 0), Color=c3(0.3, 0.3, 0.3)),
		"block": part(Size=v3(3, 3, 3), CFrame=cf(0, 5, 0, 20, 45, 0), Color=c3(0.9, 0.9, 0.9)),
	}
	for sname, shape in shapes.items():
		out.append(case(f"silhouette-{sname}-sky", world=[shape], cam=camera((0, 3, 9), (0, 5, 0), 40)))
		out.append(case(f"silhouette-{sname}-sky-far", world=[shape], cam=camera((0, 3, 80), (0, 5, 0), 40)))
	# Fences and checkerboards fine enough to alias
	fence = [part(Size=v3(0.1, 6, 0.1), CFrame=cf(-10.5 + k * 0.35, 2, 0), Color=c3(0, 0, 0)) for k in range(61)]
	for d in (10, 30, 80):
		out.append(case(f"fence-d{d}", world=[wall()] + fence, cam=camera((0, 2, d), (0, 2, 0), 40), light=FLAT))
	turned_fence = [part(Size=v3(0.1, 6, 0.1), CFrame=cf(-10.5 + k * 0.35, 2, 0, 0, 0, 10), Color=c3(0, 0, 0)) for k in range(61)]
	out.append(case("fence-tilted-d30", world=[wall()] + turned_fence, cam=camera((0, 2, 30), (0, 2, 0), 40), light=FLAT))
	checker = [part(Size=v3(0.5, 0.1, 0.5), CFrame=cf(-3.75 + i * 0.5, 0.05, -3.75 + j * 0.5),
		Color=c3(0, 0, 0) if (i + j) % 2 else c3(1, 1, 1)) for i in range(16) for j in range(16)]
	for d in (12, 40, 120):
		out.append(case(f"checker-d{d}", world=[floor()] + checker, cam=camera((d * 0.6, d * 0.25, d * 0.75), (0, 0, 0), 30)))
	# Neon and transparent edges
	for angle in (7, 45):
		out.append(case(f"neon-bar-{angle}deg", world=[wall((0.05, 0.05, 0.05)), bar((1, 1, 1), angle, Material=e("Material.Neon"))],
			cam=VIEW, light=FLAT))
	for fg, bg, name in (((0, 0, 0), (1, 1, 1), "black-on-white"), ((1, 1, 1), (0, 0, 0), "white-on-black")):
		out.append(case(f"transparent-bar-{name}", world=[wall(bg), bar(fg, 30, Transparency=0.5)], cam=VIEW, light=FLAT))
	# Small specular highlights, sun-lit
	for d in (8, 30):
		balls = [part(Shape=e("PartType.Ball"), Size=v3(0.4, 0.4, 0.4), CFrame=cf(-2 + k, 1, 0), Color=c3(0.8, 0.8, 0.8),
			Material=e(f"Material.{m}")) for k, m in enumerate(["Metal", "Foil", "SmoothPlastic", "Glass", "Marble"])]
		out.append(case(f"specular-small-balls-d{d}", world=[floor(Color=c3(0.15, 0.15, 0.15))] + balls,
			cam=camera((0, 2, d), (0, 1, 0), 30)))
	# A decal's alpha edge as it shrinks
	for d in (5, 30):
		out.append(case(f"decal-alpha-edge-d{d}", world=[wall((0.2, 0.5, 0.9)), part(Size=v3(3, 3, 3), CFrame=cf(0, 2, 0),
			Color=c3(1, 1, 1), children=[inst("Decal", {"Face": e("NormalId.Back"), "Texture": "rbxasset://textures/face.png"})])],
			cam=camera((0, 2, d), (0, 2, 0), 40), light=FLAT))
	# A 32-pixel texture whose alpha is one sharp quadrant, magnified: how the client filters it up close
	for d in (2, 6):
		out.append(case(f"alpha-quadrant-magnified-d{d}", world=[wall((0.1, 0.2, 0.6)), part(Size=v3(4, 4, 0.2), CFrame=cf(0, 2, 0),
			Transparency=1, children=[inst("Decal", {"Face": e("NormalId.Back"), "Texture": "rbxasset://textures/blockUpperLeft.png"})])],
			cam=camera((0, 2, d), (0, 2, 0), 40), light=FLAT))
	# The same edges at other picture sizes and at the levels where anti-aliasing changes
	for w, h in ((1280, 720), (333, 187)):
		out.append(case(f"zoo-{w}x{h}", world=zoo(), cam=VIEW, light=FLAT, size=(w, h)))
	out.append(case("zoo", world=zoo(), cam=VIEW, light=FLAT))
	for q in (16, 17, 18):
		out.append(case(f"zoo-q{q}", world=zoo(), cam=VIEW, light=FLAT, quality=q))
	# Fuzz: bars at random angles, widths and colours over a random wall, at a random distance
	for seed in range(16):
		r = rng("edges", seed)
		world = [wall(r3(r, 0, 1))]
		for _ in range(r.randint(1, 5)):
			world.append(bar(r3(r, 0, 1), round(r.uniform(0, 90), 1), width=round(r.choice([0.02, 0.05, 0.2, 0.6]), 2),
				at=(round(r.uniform(-4, 4), 2), round(r.uniform(0, 4), 2), round(r.uniform(-2, 2), 2)),
				Material=e("Material." + r.choice(["SmoothPlastic", "SmoothPlastic", "Plastic", "Neon"]))))
		out.append(case(f"fuzz-{seed:02d}", world=world, cam=camera((0, 2, round(r.uniform(8, 40), 1)), (0, 2, 0), 40),
			light=FLAT if r.random() < 0.7 else None))
	# Round silhouettes filling 60 % of the frame's height, black on a white wall: how finely a ball and a cylinder's
	# cap are tessellated, and whether that follows the part's size or its distance (the same picture size 8x farther
	# through a narrow lens)
	def silhouette(d, shape, fov=40):
		dist = d * 2.3 * 40 / fov
		body = (part(Shape=e("PartType.Ball"), Size=v3(d, d, d), CFrame=cf(0, 0, 0), Color=c3(0, 0, 0)) if shape == "ball"
			else part(Shape=e("PartType.Cylinder"), Size=v3(d, d, d), CFrame=cf(0, 0, 0, 0, 90, 0), Color=c3(0, 0, 0)))
		back = part(Size=v3(d * 40, d * 30, 1), CFrame=cf(0, 0, -d * 3), Color=c3(1, 1, 1))
		return [back, body], camera((0, 0, round(dist, 3)), (0, 0, 0), fov)
	for d in (1, 4, 16, 64):
		world, cam = silhouette(d, "ball")
		out.append(case(f"silhouette-ball-d{d}", world=world, cam=cam, light=FLAT))
	world, cam = silhouette(4, "ball", fov=5)
	out.append(case("silhouette-ball-d4-far", world=world, cam=cam, light=FLAT))
	for d in (4, 64):
		world, cam = silhouette(d, "cylinder")
		out.append(case(f"silhouette-cylinder-cap-d{d}", world=world, cam=cam, light=FLAT))
	world, cam = silhouette(4, "cylinder", fov=5)
	out.append(case("silhouette-cylinder-cap-d4-far", world=world, cam=cam, light=FLAT))
	return out

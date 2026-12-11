"""MaterialVariants: a variant by name on a part, as a material's override, StudsPerTile and MaterialPattern, with
public uploaded maps (the two map sets r-object's fixtures/variant-maps.rbxmx measured; the client fetches them over the
network and builds its own pack from each map's Original upload), and a variant with local rbxasset:// maps, which the
client does not load for a variant."""

from kit import camera, case, cf, c3, e, floor, inst, part, rng, v3

TITLE = "Material variants"
ORDER = 4

# public uploads: (ColorMap, NormalMap, RoughnessMap)
SETS = {
	"sandstone": ("rbxassetid://75311569459836", "rbxassetid://86625778869912", "rbxassetid://93308437897556"),
	"slate": ("rbxassetid://87694454713126", "rbxassetid://78438403538623", "rbxassetid://111124347732838"),
}
LOCAL = "rbxasset://textures/SurfacesDefault.png"
CLOSE = camera((3.2, 3.0, 4.2), (0, 1.5, 0), 50)


def variant(name, base, maps=None, studs=10, pattern="Regular", full=False):
	"""`maps`: a SETS name (its colour map, or all three with `full`) or a content id for the colour map alone."""
	props = {"Name": name, "BaseMaterial": e(f"Material.{base}"), "StudsPerTile": studs,
		"MaterialPattern": e(f"MaterialPattern.{pattern}")}
	if maps in SETS:
		color, normal, rough = SETS[maps]
		props["ColorMap"] = color
		if full:
			props["NormalMap"] = normal
			props["RoughnessMap"] = rough
	elif maps:
		props["ColorMap"] = maps
	return inst("MaterialVariant", props, parent="MaterialService")


def cases():
	out = []
	for base in ["Plastic", "Concrete", "Metal", "Wood", "Brick", "Fabric"]:
		for maps in SETS:
			for studs in (1, 4, 10):
				out.append(case(f"{base}-{maps}-studs{studs}", world=[variant("V", base, maps, studs), floor(),
					part(Material=e(f"Material.{base}"), MaterialVariant="V", Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0, 0, 20, 0))],
					cam=CLOSE))
		out.append(case(f"{base}-no-maps", world=[variant("V", base), floor(), part(Material=e(f"Material.{base}"),
			MaterialVariant="V", Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0, 0, 20, 0))], cam=CLOSE))
		out.append(case(f"{base}-organic", world=[variant("V", base, "sandstone", 4, "Organic"), floor(),
			part(Material=e(f"Material.{base}"), MaterialVariant="V", Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0))], cam=CLOSE))
		out.append(case(f"{base}-override", services=[("MaterialService", f"{base}Name", "V")],
			world=[variant("V", base, "slate", 2), floor(), part(Material=e(f"Material.{base}"), Size=v3(3, 3, 3),
				CFrame=cf(0, 1.5, 0, 0, 20, 0))], cam=CLOSE))
	out.append(case("wrong-base-ignored", world=[variant("V", "Metal", "slate", 2), floor(),
		part(Material=e("Material.Wood"), MaterialVariant="V", Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0))], cam=CLOSE))
	out.append(case("missing-name", world=[floor(), part(Material=e("Material.Wood"), MaterialVariant="Nope",
		Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0))], cam=CLOSE))
	for base in ["Plastic", "Slate"]:
		out.append(case(f"{base}-full-maps", world=[variant("V", base, "slate", 4, full=True), floor(),
			part(Material=e(f"Material.{base}"), MaterialVariant="V", Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0, 0, 20, 0))],
			cam=CLOSE))
		out.append(case(f"{base}-local-map", world=[variant("V", base, LOCAL, 4), floor(),
			part(Material=e(f"Material.{base}"), MaterialVariant="V", Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0, 0, 20, 0))],
			cam=CLOSE, note="a local rbxasset:// map: the client draws the variant without it"))
	for seed in range(10):
		r = rng("material-variants", seed)
		base = r.choice(["Plastic", "Slate", "Marble", "Granite", "Sand"])
		out.append(case(f"fuzz-{seed:02d}", world=[variant("V", base, r.choice(sorted(SETS)), round(r.uniform(0.5, 12), 2),
			r.choice(["Regular", "Organic"]), full=r.random() < 0.5), floor(), part(Material=e(f"Material.{base}"), MaterialVariant="V",
			Color=c3(round(r.random(), 2), round(r.random(), 2), round(r.random(), 2)),
			Size=v3(round(r.uniform(1, 5), 2), 2, round(r.uniform(1, 5), 2)), CFrame=cf(0, 1, 0, 0, round(r.uniform(0, 90), 1), 0))],
			cam=CLOSE))
	return out

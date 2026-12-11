"""What r-object does not draw yet, kept on the board so its absence shows as failures: smooth Terrain of several materials,
water and its waves."""

from kit import c3, camera, case, cf, e, inst, part, v3

TITLE = "Not emulated yet"
ORDER = 99
NOTE = "r-object does not draw these yet (README: not emulated); they fail by design until it does."

VIEW = camera((10, 8, 14), (0, 0, 0), 55)
# (r-object refuses a script that puts nothing in the Workspace: a part behind the camera, which neither side shows)
ANCHOR = part(Size=v3(1, 1, 1), CFrame=cf(30, 24, 42))


def fill(material, size=(24, 4, 24), at=(0, -2, 0)):
	return ["Terrain", "FillBlock", cf(*at), v3(*size), e(f"Material.{material}")]


def cases():
	out = []
	for mat in ("Grass", "Rock", "Sand", "Snow", "Mud", "Asphalt", "Brick", "Ice", "Salt", "LeafyGrass"):
		out.append(case(f"terrain-{mat}", world=[ANCHOR], actions=[fill(mat)], cam=VIEW, note=NOTE))
	out.append(case("terrain-ball", world=[ANCHOR], actions=[["Terrain", "FillBall", v3(0, 2, 0), 4, e("Material.Ground")]], cam=VIEW, note=NOTE))
	out.append(case("water", world=[ANCHOR], actions=[fill("Sand", (24, 2, 24), (0, -3, 0)), fill("Water", (24, 2, 24), (0, -1, 0))],
		cam=VIEW, note=NOTE))
	out.append(case("water-with-part", world=[part(Size=v3(2, 4, 2), CFrame=cf(0, 0, 0), Color=c3(0.9, 0.3, 0.2))],
		actions=[fill("Sand", (24, 2, 24), (0, -3, 0)), fill("Water", (24, 2, 24), (0, -1, 0))], cam=VIEW, note=NOTE))
	out.append(case("terrain-and-part", world=[part(Size=v3(3, 3, 3), CFrame=cf(0, 1.5, 0))], actions=[fill("Grass")], cam=VIEW,
		note=NOTE))
	return out + more()


# --- lane 2: the rest of Terrain's materials, its shapes, Terrain under other light and from other views, and more
# water, enough to show the size of the gap (Terrain's water properties are left at their defaults: board.reset does not
# put them back, so no case may set them) ---


def more():
	out = []
	for mat in ("Slate", "Concrete", "WoodPlanks", "Glacier", "Sandstone", "Basalt", "Ground", "CrackedLava", "Cobblestone",
			"Limestone", "Pavement"):
		out.append(case(f"terrain-{mat}", world=[ANCHOR], actions=[fill(mat)], cam=VIEW, note=NOTE))
	out.append(case("terrain-wedge", world=[ANCHOR], actions=[fill("Grass", (24, 1, 24), (0, -0.5, 0)),
		["Terrain", "FillWedge", cf(0, 2, 0), v3(12, 4, 12), e("Material.Rock")]], cam=VIEW, note=NOTE))
	out.append(case("terrain-cylinder", world=[ANCHOR], actions=[fill("Grass", (24, 1, 24), (0, -0.5, 0)),
		["Terrain", "FillCylinder", cf(0, 2, 0), 4, 3, e("Material.Sand")]], cam=VIEW, note=NOTE))
	out.append(case("terrain-small-ball", world=[ANCHOR], actions=[["Terrain", "FillBall", v3(0, 1, 0), 1.5, e("Material.Snow")]],
		cam=camera((4, 3, 5), (0, 1, 0), 50), note=NOTE))
	out.append(case("terrain-mixed-strips", world=[ANCHOR], actions=[fill(m, (6, 4, 24), (-9 + 6 * i, -2, 0)) for i, m in
		enumerate(["Grass", "Sand", "Rock", "Mud"])], cam=VIEW, note=NOTE))
	out.append(case("terrain-part-shadow", world=[part(Size=v3(3, 6, 3), CFrame=cf(0, 3, 0), Color=c3(0.8, 0.8, 0.8))],
		actions=[fill("Grass")], cam=VIEW, note=NOTE))
	out.append(case("terrain-night-lamp", world=[part(Size=v3(0.3, 0.3, 0.3), CFrame=cf(0, 3, 0), Transparency=1, children=[
		inst("PointLight", {"Range": 12, "Brightness": 4, "Color": c3(1, 0.8, 0.5)})])], actions=[fill("Grass")],
		cam=VIEW, light=[["ClockTime", 0]], note=NOTE))
	out.append(case("terrain-low-sun", world=[ANCHOR], actions=[fill("Rock")], cam=VIEW, light=[["ClockTime", 7]], note=NOTE))
	out.append(case("terrain-close-up", world=[ANCHOR], actions=[fill("Grass")], cam=camera((0, 1.2, -2), (0, 0, 1), 50), note=NOTE))
	out.append(case("terrain-far", world=[ANCHOR], actions=[fill("Grass", (200, 4, 200), (0, -2, 100))],
		cam=camera((0, 10, -20), (0, 0, 80), 45), note=NOTE))
	out.append(case("terrain-in-fog", world=[ANCHOR], actions=[fill("Sand")], cam=VIEW, light=[["FogEnd", 40],
		["FogColor", c3(0.7, 0.7, 0.75)]], note=NOTE))
	out.append(case("water-deep", world=[ANCHOR], actions=[fill("Sand", (24, 2, 24), (0, -9, 0)), fill("Water", (24, 8, 24), (0, -4, 0))],
		cam=VIEW, note=NOTE))
	out.append(case("water-shallow-over-rock", world=[ANCHOR], actions=[fill("Rock", (24, 2, 24), (0, -1.5, 0)),
		fill("Water", (24, 0.6, 24), (0, -0.2, 0))], cam=VIEW, note=NOTE))
	out.append(case("water-night", world=[ANCHOR], actions=[fill("Sand", (24, 2, 24), (0, -3, 0)), fill("Water", (24, 2, 24), (0, -1, 0))],
		cam=VIEW, light=[["ClockTime", 0]], note=NOTE))
	out.append(case("water-grazing", world=[ANCHOR], actions=[fill("Sand", (60, 2, 60), (0, -3, 0)), fill("Water", (60, 2, 60), (0, -1, 0))],
		cam=camera((0, 1, -20), (0, 0, 10), 50), note=NOTE))
	out.append(case("water-from-below", world=[ANCHOR], actions=[fill("Water", (24, 8, 24), (0, -4, 0))],
		cam=camera((0, -2, -3), (0, 0, 4), 70), note=NOTE))
	return out

"""What ror does not draw yet, kept on the board so its absence shows as failures: smooth Terrain of several materials,
water and its waves."""

from kit import camera, case, cf, c3, e, part, v3

TITLE = "Not emulated yet"
ORDER = 99
NOTE = "ror does not draw these yet (README: not emulated); they fail by design until it does."

VIEW = camera((10, 8, 14), (0, 0, 0), 55)
# (ror refuses a script that puts nothing in the Workspace: a part behind the camera, which neither side shows)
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
	return out

"""SpecialMesh of every MeshType with Scale, Offset and VertexColor, FileMeshes from the client's own avatar meshes,
BlockMesh and CylinderMesh, and meshes with textures."""

from kit import camera, case, cf, c3, e, floor, inst, part, rng, r3, v3

TITLE = "Special meshes"
ORDER = 10

TYPES = ["Brick", "Sphere", "Cylinder", "Wedge", "Head", "Torso"]
FILES = ["rbxasset://avatar/meshes/torso.mesh", "rbxasset://avatar/meshes/leftarm.mesh",
	"rbxasset://avatar/meshes/rightleg.mesh", "rbxasset://avatar/heads/head.mesh", "rbxasset://avatar/heads/headA.mesh"]
CLOSE = camera((3.2, 3.0, 4.2), (0, 1.5, 0), 50)


def meshed(mesh, color=(0.8, 0.5, 0.3), size=(2, 2, 2)):
	return part(Color=c3(*color), Size=v3(*size), CFrame=cf(0, 1.5, 0, 0, 25, 0), children=[mesh])


def special(kind, **props):
	return inst("SpecialMesh", {"MeshType": e(f"MeshType.{kind}"), **props})


def cases():
	out = []
	for kind in TYPES:
		out.append(case(f"{kind}", world=[floor(), meshed(special(kind))], cam=CLOSE))
		out.append(case(f"{kind}-scaled", world=[floor(), meshed(special(kind, Scale=v3(1.5, 0.5, 2)))], cam=CLOSE))
		out.append(case(f"{kind}-offset", world=[floor(), meshed(special(kind, Offset=v3(0.5, 0.8, -0.3)))], cam=CLOSE))
		out.append(case(f"{kind}-vertexcolor", world=[floor(), meshed(special(kind, VertexColor=v3(0.2, 1, 0.4)))], cam=CLOSE))
		out.append(case(f"{kind}-negative-scale", world=[floor(), meshed(special(kind, Scale=v3(-1, 1, 1)))], cam=CLOSE))
		out.append(case(f"{kind}-zero-scale", world=[floor(), meshed(special(kind, Scale=v3(1, 0, 1)))], cam=CLOSE))
	for k, mesh_id in enumerate(FILES):
		out.append(case(f"file-{k}", world=[floor(), meshed(special("FileMesh", MeshId=mesh_id))], cam=CLOSE))
		out.append(case(f"file-{k}-textured", world=[floor(), meshed(special("FileMesh", MeshId=mesh_id,
			TextureId="rbxasset://textures/SurfacesDefault.png"))], cam=CLOSE))
		out.append(case(f"file-{k}-scaled-vertexcolor", world=[floor(), meshed(special("FileMesh", MeshId=mesh_id,
			Scale=v3(1.5, 1.5, 1.5), VertexColor=v3(1, 0.3, 0.3)))], cam=CLOSE))
	out.append(case("file-missing", world=[floor(), meshed(special("FileMesh", MeshId="rbxasset://avatar/meshes/nope.mesh"))],
		cam=CLOSE))
	out.append(case("blockmesh", world=[floor(), meshed(inst("BlockMesh", {"Scale": v3(1, 0.5, 1.5)}))], cam=CLOSE))
	out.append(case("cylindermesh", world=[floor(), meshed(inst("CylinderMesh", {"Scale": v3(1, 1.5, 1)}))], cam=CLOSE))
	out.append(case("head-textured-face", world=[floor(), part(Size=v3(2, 1, 1), CFrame=cf(0, 1.5, 0, 0, 200, 0),
		Color=c3(1, 0.8, 0.6), children=[special("Head", Scale=v3(1.25, 1.25, 1.25)), inst("Decal", {"Texture":
		"rbxasset://textures/face.png", "Face": e("NormalId.Front")})])], cam=camera((0, 2, -4), (0, 1.5, 0), 40)))
	for mat in ("Neon", "Glass", "Metal", "ForceField"):
		out.append(case(f"sphere-{mat}", world=[floor(), part(Material=e(f"Material.{mat}"), Size=v3(2, 2, 2), CFrame=cf(0, 1.5, 0),
			children=[special("Sphere")])], cam=CLOSE))
	for seed in range(24):
		r = rng("meshes", seed)
		world = [floor()]
		for k in range(3):
			kind = r.choice(TYPES + ["FileMesh"])
			props = {"Scale": v3(*r3(r, 0.3, 2)), "Offset": v3(*r3(r, -0.5, 0.5)), "VertexColor": v3(*r3(r, 0, 1.5))}
			if kind == "FileMesh":
				props["MeshId"] = r.choice(FILES)
			world.append(part(Color=c3(*r3(r, 0, 1)), Size=v3(*r3(r, 0.5, 2)), CFrame=cf(-3 + 3 * k, 1.2, 0, *r3(r, -45, 45, 1)),
				children=[special(kind, **props)]))
		out.append(case(f"fuzz-{seed:02d}", world=world))
	return out

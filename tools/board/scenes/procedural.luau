-- Mesh parts and unions built at run time (tools/board/README.md): Context.meshes become MeshParts from EditableMeshes
-- (AssetService), Context.csg becomes unions, intersections and subtractions (GeometryService), then Context.world's
-- specs are added as in the generic scene. No asset leaves the machine: every vertex is in the case's Context.
local AssetService = game:GetService("AssetService")
local GeometryService = game:GetService("GeometryService")

local function editable(mesh)
	local em = AssetService:CreateEditableMesh()
	local ids = {}
	for _, p in mesh.verts do
		table.insert(ids, em:AddVertex(Vector3.new(p[1], p[2], p[3])))
	end
	for _, t in mesh.tris do
		em:AddTriangle(ids[t[1]], ids[t[2]], ids[t[3]])
	end
	return em
end

local function primitive(spec)
	local part = Instance.new("Part")
	part.Anchored = true
	for _, pair in spec do
		(part :: any)[pair[1]] = board.value(pair[2])
	end
	part.Parent = workspace
	return part
end

return function(Context)
	board.world(Context)
	for _, mesh in Context.meshes or {} do
		local em = editable(mesh)
		local options = {}
		for key, value in mesh.options or {} do
			options[key] = board.value(value)
		end
		local part = AssetService:CreateMeshPartAsync(Content.fromObject(em), options)
		part.Anchored = true
		for _, pair in mesh.props or {} do
			(part :: any)[pair[1]] = board.value(pair[2])
		end
		part.Parent = workspace
	end
	for _, op in Context.csg or {} do
		local main = primitive(op.main)
		local others = {}
		for _, spec in op.others do
			table.insert(others, primitive(spec))
		end
		local made = (GeometryService :: any)[op.op .. "Async"](GeometryService, main, others, op.options or {})
		for _, result in made do
			result.Anchored = true
			for _, pair in op.props or {} do
				(result :: any)[pair[1]] = board.value(pair[2])
			end
			result.Parent = workspace
		end
		main:Destroy()
		for _, other in others do
			other:Destroy()
		end
	end
end

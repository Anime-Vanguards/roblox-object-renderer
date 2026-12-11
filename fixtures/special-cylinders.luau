-- How a SpecialMesh of MeshType Cylinder fills a part that is not a cube, measured in a Roblox client (0.747, graphics
-- quality 21; notes/render.md "Part geometry"). Each case is a white SmoothPlastic part holding the mesh, seen from 3
-- axes: e (end-on, from +X: the mesh's cross-section), f (from -Z) and t (from +Y). p-<case>: a Part of Shape
-- Cylinder whose Size is the case's Size times its Scale, beside it in the same views; s-/b-: a Sphere and a Brick
-- SpecialMesh in the same box, which take the box as it is.
--
-- Every object stands on one line through the world's diagonal, 50 studs apart, so a view along an axis sees only its
-- own.
--
-- r-object render fixtures/special-cylinders.luau --camera ... (R_OBJECT_R_ENGINE: the engine emulator's checkout). Returns
-- { Views = { { Tag, Eye, Target, Up, Fov, Arm } }, Arms = { [name] = Lighting values }, Cases = { [Tag] = { Kind,
-- Size, Scale, CFrame } } }.
local ARMS = {
	flat = { Ambient = { 0.7, 0.7, 0.7 }, OutdoorAmbient = { 0, 0, 0 }, Brightness = 0, EnvironmentDiffuseScale = 0, EnvironmentSpecularScale = 0, ClockTime = 14.5, GeographicLatitude = 0, GlobalShadows = false, ShadowSoftness = 0.2 },
}
-- { tag, Size, Scale, MeshType }
local CASES = {
	{ "c1", Vector3.new(10, 10, 1), Vector3.new(1, 1, 1), "Cylinder" },
	{ "c2", Vector3.new(10, 1, 10), Vector3.new(1, 1, 1), "Cylinder" },
	{ "c3", Vector3.new(1, 10, 10), Vector3.new(1, 1, 1), "Cylinder" },
	{ "c4", Vector3.new(4, 2, 6), Vector3.new(1, 1, 1), "Cylinder" },
	{ "c5", Vector3.new(4, 2, 6), Vector3.new(1, 2, 0.5), "Cylinder" },
	{ "c6", Vector3.new(4, 2, 6), Vector3.new(1, 2, 1), "Cylinder" },
	{ "c7", Vector3.new(4, 4, 4), Vector3.new(1, 0.5, 1), "Cylinder" },
	{ "c8", Vector3.new(6, 3, 3), Vector3.new(2, 1, 1), "Cylinder" },
	{ "c9", Vector3.new(4, 6, 2), Vector3.new(1, 0.5, 2), "Cylinder" },
	{ "s5", Vector3.new(4, 2, 6), Vector3.new(1, 2, 0.5), "Sphere" },
	{ "b5", Vector3.new(4, 2, 6), Vector3.new(1, 2, 0.5), "Brick" },
}

return function(Context)
	local Root = Instance.new("Model")
	Root.Name = "SpecialCylinders"
	local Views, Cases = {}, {}
	local Slot = 0
	local function Next(): Vector3
		Slot += 1
		return Vector3.new(100, 400, 100) + Vector3.one * (50 * Slot)
	end
	local function View(Tag: string, Eye: Vector3, Target: Vector3, Up: Vector3, Fov: number)
		table.insert(Views, { Tag = Tag, Eye = { Eye.X, Eye.Y, Eye.Z }, Target = { Target.X, Target.Y, Target.Z }, Up = { Up.X, Up.Y, Up.Z }, Fov = Fov, Arm = "flat" })
	end
	local function Part(Name: string, At: Vector3, Size: Vector3, Shape: Enum.PartType?): Part
		local Item = Instance.new("Part")
		Item.Name = Name
		Item.Anchored = true
		Item.CastShadow = false
		Item.Material = Enum.Material.SmoothPlastic
		Item.Color = Color3.new(1, 1, 1)
		Item.TopSurface = Enum.SurfaceType.Smooth
		Item.BottomSurface = Enum.SurfaceType.Smooth
		if Shape then
			Item.Shape = Shape
		end
		Item.Size = Size
		Item.CFrame = CFrame.new(At)
		Item.Parent = Root
		return Item
	end
	-- three views along the axes, far enough for the object's largest extent to fill 0.6 of the view's height
	local function Views3(Tag: string, At: Vector3, Extent: number)
		local Distance = Extent / (0.6 * 2 * math.tan(math.rad(10)))
		View(`{Tag}-e`, At + Vector3.xAxis * Distance, At, Vector3.yAxis, 20)
		View(`{Tag}-f`, At - Vector3.zAxis * Distance, At, Vector3.yAxis, 20)
		View(`{Tag}-t`, At + Vector3.yAxis * Distance, At, -Vector3.zAxis, 20)
	end

	for _, Case in CASES do
		local Tag, Size, Scale, MeshType = Case[1], Case[2], Case[3], Case[4]
		local At = Next()
		local Item = Part(Tag, At, Size)
		local Mesh = Instance.new("SpecialMesh")
		Mesh.MeshType = Enum.MeshType[MeshType]
		Mesh.Scale = Scale
		Mesh.Parent = Item
		local Extent = math.max(Size.X * Scale.X, Size.Y * Scale.Y, Size.Z * Scale.Z)
		Views3(Tag, At, Extent)
		Cases[Tag] = { Kind = MeshType, Size = { Size.X, Size.Y, Size.Z }, Scale = { Scale.X, Scale.Y, Scale.Z }, CFrame = { Item.CFrame:GetComponents() } }
		if MeshType == "Cylinder" then
			local Scaled = Size * Scale
			local PlainAt = Next()
			local Plain = Part(`p-{Tag}`, PlainAt, Scaled, Enum.PartType.Cylinder)
			Views3(`p-{Tag}`, PlainAt, Extent)
			Cases[`p-{Tag}`] = { Kind = "Part", Size = { Scaled.X, Scaled.Y, Scaled.Z }, Scale = { 1, 1, 1 }, CFrame = { Plain.CFrame:GetComponents() } }
		end
	end

	Root.Parent = workspace
	return { Views = Views, Arms = ARMS, Cases = Cases }
end

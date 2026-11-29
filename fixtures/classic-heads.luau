-- Classic heads at their worst: views filled with SpecialMesh heads and their faces, up close, so what is off in the
-- mesh's size shows as every face drawn a pixel or more from where a client draws it. Heads of the size characters
-- have (2 x 1 x 1 with a mesh Scale of 1.25), scaled characters' (the part and the mesh smaller) and flat and tall
-- ones, each with the built-in face.
--
-- Context.Seed (1 by default) turns and spaces them. Context.Control "balls" draws Balls with the same faces in
-- their place (no head mesh, so what differs there is not its size). Returns the views and the arms: "day" (the sun
-- without shadows, Ambient and OutdoorAmbient) and "flat" (Ambient alone).
--
-- Measured in a Roblox client (0.747) at 1644 x 1116 and graphics quality 21.
return function(Context)
	local Balls = Context and Context.Control == "balls"
	local Root = Instance.new("Model")
	Root.Name = "ClassicHeads"
	local Draw = Random.new(Context and Context.Seed or 1)

	local SKIN = {
		Color3.fromRGB(253, 234, 141),
		Color3.fromRGB(234, 184, 146),
		Color3.fromRGB(204, 142, 105),
		Color3.fromRGB(163, 162, 165),
		Color3.fromRGB(255, 204, 153),
	}
	local KINDS = {
		{ Size = Vector3.new(2, 1, 1), Scale = Vector3.one * 1.25 },
		{ Size = Vector3.new(0.86, 0.43, 0.43), Scale = Vector3.one * 2.9 },
		{ Size = Vector3.new(2, 1, 1), Scale = Vector3.new(1.25, 1.5, 1.25) },
		{ Size = Vector3.new(1.2, 1.2, 1.2), Scale = Vector3.one },
	}
	local function Head(CF, Kind)
		local Part = Instance.new("Part")
		Part.Anchored = true
		Part.CanCollide = false
		Part.Material = Enum.Material.SmoothPlastic
		Part.TopSurface = Enum.SurfaceType.Smooth
		Part.BottomSurface = Enum.SurfaceType.Smooth
		Part.Color = SKIN[Draw:NextInteger(1, #SKIN)]
		if Balls then
			Part.Shape = Enum.PartType.Ball
			Part.Size = Vector3.one * 1.25
		else
			Part.Size = Kind.Size
			local Mesh = Instance.new("SpecialMesh")
			Mesh.MeshType = Enum.MeshType.Head
			Mesh.Scale = Kind.Scale
			Mesh.Parent = Part
		end
		Part.CFrame = CF
		local Face = Instance.new("Decal")
		Face.Face = Enum.NormalId.Front
		Face.Texture = "rbxasset://textures/face.png"
		Face.Parent = Part
		Part.Parent = Root
	end
	-- rows of heads facing +Z, turned a little each
	for Row = 0, 9 do
		for Column = 0, 15 do
			local Turn = CFrame.Angles(Draw:NextNumber(-0.15, 0.15), math.pi + Draw:NextNumber(-0.35, 0.35), Draw:NextNumber(-0.1, 0.1))
			Head(CFrame.new((Column - 7.5) * 1.45 + Draw:NextNumber(-0.06, 0.06), (Row - 4.5) * 1.5 + Draw:NextNumber(-0.06, 0.06), 0) * Turn, KINDS[(Row + Column) % #KINDS + 1])
		end
	end
	local Back = Instance.new("Part")
	Back.Anchored = true
	Back.Material = Enum.Material.SmoothPlastic
	Back.Color = Color3.fromRGB(70, 90, 120)
	Back.Size = Vector3.new(60, 60, 1)
	Back.CFrame = CFrame.new(0, 0, -8)
	Back.Parent = Root

	local Layout = {
		root = Root,
		views = {},
		arms = {
			{ name = "day", lighting = { Brightness = 2, Ambient = { 70, 70, 70 }, OutdoorAmbient = { 128, 128, 128 } } },
			{ name = "flat", lighting = { Ambient = { 178, 178, 178 } } },
		},
		base = {
			Brightness = 0,
			Ambient = { 0, 0, 0 },
			OutdoorAmbient = { 0, 0, 0 },
			EnvironmentDiffuseScale = 0,
			EnvironmentSpecularScale = 0,
			GlobalShadows = false,
			ClockTime = 14.5,
			GeographicLatitude = 0,
			FogEnd = 100000,
		},
	}
	local function Look(Name, Eye, Target, Fov)
		table.insert(Layout.views, { name = Name, eye = Eye, target = Target, fov = Fov })
	end
	Look("front", Vector3.new(0, 0, 8), Vector3.new(0, 0, 0), 60)
	Look("near", Vector3.new(0.4, 0.3, 4.5), Vector3.new(0.2, 0.1, 0), 50)
	Look("slant", Vector3.new(6, 2, 6), Vector3.new(0, 0, 0), 50)
	-- held out
	Look("far", Vector3.new(0, 1, 16), Vector3.new(0, 0, 0), 40)
	Look("below", Vector3.new(-2, -6, 6), Vector3.new(0, 0, 0), 50)
	Root.Parent = workspace
	return Layout
end

-- Texture detail on surfaces turned away from the camera at its worst: views filled with Decals of a fine noise
-- texture on thin Parts, each tilted 50 to 78 degrees in a direction of its own, so a pixel's footprint on the texture
-- is a long ellipse across both of the screen's axes and every pixel shows which mip level its length picks
-- (notes/materials.md "Texture footprints"). The texture is Context.Texture (a URI; the built-in face otherwise), 2 to
-- 12 texels a pixel along a footprint's short axis for a 512-texel one; a DDS file with its own mips leaves how the
-- levels are made out of it, and one of a level of grey a mip shows which one each pixel reads.
--
-- Context.Kind says what carries it: "decal" (the default), "texture" (Textures) or "special" (SpecialMeshes' TextureId,
-- on the install's quad mesh). Context.Seed (1 by default) picks the tilts and sizes; Context.Control "straight" tilts
-- every panel along a screen axis (the footprint's axes are then the screen's, so what differs there is not how they are
-- found). Returns the views and the arm "flat" (Ambient alone).
--
-- Measured in a Roblox client (0.747) at 1644 x 1116 and graphics quality 21.
return function(Context)
	local Straight = Context and Context.Control == "straight"
	local Kind = Context and Context.Kind or "decal"
	local Texture = Context and Context.Texture or "rbxasset://textures/face.png"
	local QUAD = "rbxasset://avatar/compositing/CompositQuad.mesh"
	local Root = Instance.new("Model")
	Root.Name = "ObliqueTextures"
	local Draw = Random.new(Context and Context.Seed or 1)

	-- rows of panels facing +Z, close enough that they cover each other's gaps
	for Row = -7, 7 do
		for Column = -11, 11 do
			local Towards = if Straight then Draw:NextInteger(0, 3) * math.pi / 2 else Draw:NextNumber(0, 2 * math.pi)
			local Tilt = math.rad(Draw:NextNumber(50, 78))
			local At = CFrame.new(Column * 0.85 + Draw:NextNumber(-0.1, 0.1), Row * 0.85 + Draw:NextNumber(-0.1, 0.1), 0)
			local Turn = if Straight then CFrame.identity else CFrame.Angles(0, 0, Draw:NextNumber(0, 2 * math.pi))
			local Side = Draw:NextNumber(1.4, 2.6)
			local CF = At * CFrame.fromAxisAngle(Vector3.new(math.cos(Towards), math.sin(Towards), 0), Tilt) * Turn
			local Part
			if Kind == "special" then
				Part = Instance.new("Part")
				Part.Size = Vector3.new(Side, Side, 0.05)
				Part.CFrame = CF
				local Mesh = Instance.new("SpecialMesh")
				Mesh.MeshType = Enum.MeshType.FileMesh
				Mesh.MeshId = QUAD
				Mesh.TextureId = Texture
				Mesh.Scale = Vector3.new(Side / 1024, Side / 1024, 1)
				Mesh.Offset = Vector3.new(-Side / 2, -Side / 2, 0)
				Mesh.Parent = Part
			else
				Part = Instance.new("Part")
				Part.TopSurface = Enum.SurfaceType.Smooth
				Part.BottomSurface = Enum.SurfaceType.Smooth
				Part.Color = Color3.new(0, 0, 0)
				Part.Size = Vector3.new(Side, Side, 0.05)
				Part.CFrame = CF * CFrame.Angles(0, math.pi, 0)
				local Decal = Instance.new(if Kind == "texture" then "Texture" else "Decal")
				Decal.Face = Enum.NormalId.Front
				Decal.Texture = Texture
				if Kind == "texture" then
					Decal.StudsPerTileU = Side
					Decal.StudsPerTileV = Side
				end
				Decal.Parent = Part
			end
			Part.Anchored = true
			Part.CanCollide = false
			Part.CastShadow = false
			Part.Material = Enum.Material.SmoothPlastic
			Part.Parent = Root
		end
	end
	local Back = Instance.new("Part")
	Back.Anchored = true
	Back.Material = Enum.Material.SmoothPlastic
	Back.Color = Color3.fromRGB(60, 60, 60)
	Back.Size = Vector3.new(60, 60, 1)
	Back.CFrame = CFrame.new(0, 0, -8)
	Back.Parent = Root

	local Layout = {
		root = Root,
		views = {},
		arms = {
			{ name = "flat", lighting = { Ambient = { 255, 255, 255 } } },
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
	Look("front", Vector3.new(0, 0, 16), Vector3.new(0, 0, 0), 40)
	Look("near", Vector3.new(1, 0.5, 9), Vector3.new(0.5, 0.2, 0), 40)
	Look("slant", Vector3.new(8, 4, 12), Vector3.new(0, 0, 0), 40)
	-- held out
	Look("far", Vector3.new(-2, 1, 24), Vector3.new(0, 0, 0), 30)
	Look("low", Vector3.new(-3, -8, 11), Vector3.new(0, 0, 0), 40)
	Root.Parent = workspace
	return Layout
end

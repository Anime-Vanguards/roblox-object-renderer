-- What Lighting.LightingStyle changes. Context.Phase "lights" (the default): one local light a case, each
-- over its own white SmoothPlastic floor 100 studs from the next (so no light reaches another case's
-- floor), with or without Shadows, past plates of several transparencies and sizes, a MeshPart quad, a
-- wall, a ball, a SpotLight and a SurfaceLight. Context.Phase "voxels": a dim shadowed PointLight at a
-- voxel's centre and one occluder a case filling a voxel round it; "occluders": the same light with more
-- occluders round it. Context.Phase "shapes": unshadowed Spot- and SurfaceLights of several Angles and
-- faces and PointLights off a voxel's centre, for their voxels' shape. Context.Phase "day": one floor in
-- the sun with plates, a pole, balls of several materials, a roof and shadowed PointLights, for whatever
-- else the style changes. Context.Phase "visibility": the "voxels" light with one block in a voxel round
-- it, read at four heights by floors that cast nothing, and parts filling part of a voxel; Context.Phase
-- "faces": sideways SurfaceLights of several Angles, for their voxels in front of and behind the face; Context.Phase
-- "meshes": the "visibility" light with MeshParts of the install's meshes round it, beside Parts of the same box, at
-- several CollisionFidelity values.
--
-- Measured in a Roblox client (0.747, quality level 21) in the dark (Brightness, Ambient, OutdoorAmbient
-- and the environment scales 0) and under a lit Lighting, every case seen straight down from 40 studs
-- under each style in turn. A client takes Realistic whatever the place file says, and LightingStyle is
-- written only with capability PluginOrOpenCloud, so the job that switches it runs at identity 4. Against
-- r-object's render of the same, from a place file with the style:
-- r-object render fixtures/lighting-style.luau --lighting-from <the place> --size 1600x900 --no-service --   --camera '{"mode":"lookAt","eye":[<x>,40,-0.05],"target":[<x>,0,0],"fov":40}'   --context '{"Phase":"lights","Mesh":"file:///<Studio>/content/avatar/compositing/CompositQuad.mesh"}'
-- (docs/rendering.md "Lighting style"; R_OBJECT_R_ENGINE: the engine emulator's checkout). It returns each case's
-- name, its floor's middle and its light's position.
return function(Context)
	local AssetService = game:GetService("AssetService")
	local Phase = Context and Context.Phase or "lights"
	local Root = Instance.new("Model")
	Root.Name = "LightingStyle"

	-- the install's quad mesh (1024 units square in XY from its origin, facing +Z) turned to face up, its
	-- middle on the part's position; the engine emulator loads it from a file:// path (Context.Mesh)
	local QUAD = Context and Context.Mesh or "rbxasset://avatar/compositing/CompositQuad.mesh"
	local FACE_UP = CFrame.Angles(-math.pi / 2, 0, 0)

	local function Block(Name, Position, Size, Options)
		Options = Options or {}
		local Part = Instance.new("Part")
		Part.Name = Name
		Part.Anchored = true
		Part.Material = Options.Material or Enum.Material.SmoothPlastic
		Part.Color = Options.Color or Color3.new(1, 1, 1)
		Part.Size = Size
		Part.CFrame = CFrame.new(Position)
		Part.Transparency = Options.Transparency or 0
		Part.CastShadow = Options.CastShadow ~= false
		if Options.Shape then
			Part.Shape = Options.Shape
		end
		Part.Parent = Root
		return Part
	end
	local function Quad(Name, Position, Side)
		local Part = AssetService:CreateMeshPartAsync(Content.fromUri(QUAD))
		Part.Name = Name
		Part.Anchored = true
		Part.Material = Enum.Material.SmoothPlastic
		Part.Color = Color3.new(1, 1, 1)
		Part.Size = Vector3.new(Side, Side, 0.001)
		Part.CFrame = CFrame.new(Position) * FACE_UP * CFrame.new(-Side / 2, -Side / 2, 0)
		Part.Parent = Root
		return Part
	end
	-- a light on an invisible carrier that casts nothing (`Kind` PointLight, SpotLight or SurfaceLight; a
	-- SurfaceLight's carrier is 4 x 1 x 4 with its Bottom face at `Position`)
	local function Lamp(Name, Position, Options)
		local Kind = Options.Kind or "PointLight"
		local Carrier = Instance.new("Part")
		Carrier.Name = `{Name}-lamp`
		Carrier.Anchored = true
		Carrier.Transparency = 1
		Carrier.CastShadow = false
		Carrier.Size = if Kind == "SurfaceLight" then Vector3.new(4, 1, 4) else Vector3.new(0.2, 0.2, 0.2)
		Carrier.CFrame = CFrame.new(Position + (if Kind == "SurfaceLight" then Vector3.new(0, 0.5, 0) else Vector3.zero))
		Carrier.Parent = Root
		local Light = Instance.new(Kind)
		Light.Range = Options.Range or 16
		Light.Brightness = Options.Brightness or 2
		Light.Color = Options.Color or Color3.new(1, 1, 1)
		Light.Shadows = Options.Shadows == true
		if Kind ~= "PointLight" then
			Light.Face = Enum.NormalId.Bottom
			Light.Angle = Options.Angle or 120
		end
		Light.Parent = Carrier
		return Light
	end

	-- a light on a carrier of `Size` at `Position` (`Kind`, `Face` an Enum.NormalId, `Angle`; `Opaque`: a
	-- white carrier that casts shadows, else an invisible one that casts nothing)
	local function Fixture(Name, Position, Size, Options)
		local Carrier = Block(`{Name}-lamp`, Position, Size, if Options.Opaque then nil else { Transparency = 1, CastShadow = false })
		Carrier.CastShadow = Options.Opaque == true and Options.CastShadow ~= false
		local Light = Instance.new(Options.Kind or "PointLight")
		Light.Range = Options.Range or 16
		Light.Brightness = Options.Brightness or 2
		Light.Color = Color3.new(1, 1, 1)
		Light.Shadows = Options.Shadows == true
		if Options.Kind and Options.Kind ~= "PointLight" then
			Light.Face = Options.Face or Enum.NormalId.Bottom
			Light.Angle = Options.Angle or 90
		end
		Light.Parent = Carrier
		return Light
	end

	local Layout = {}
	-- Context.Phase "occluders": Phase "voxels"' light (Brightness 0.5, Range 16, Shadows, at the centre of
	-- the voxel (0..4, 8..12, 0..4)) with more occluders round it: blocks mirrored to -X and to either side
	-- along Z, two voxels out and on the diagonal, half voxels, walls, a slab under it, a column, the light
	-- on a voxel's corner and at Range 32
	if Phase == "occluders" then
		local OCCLUDER_CASES: { any } = {
			{ Name = "o-level-negx", At = Vector3.new(-6, 10, 2) },
			{ Name = "o-level-posz", At = Vector3.new(2, 10, 10) },
			{ Name = "o-level-negz", At = Vector3.new(2, 10, -6) },
			{ Name = "o-level-diag", At = Vector3.new(10, 10, 10) },
			{ Name = "o-level2", At = Vector3.new(18, 10, 2) },
			{ Name = "o-side-negx", At = Vector3.new(-6, 6, 2) },
			{ Name = "o-side-negz", At = Vector3.new(2, 6, -6) },
			{ Name = "o-half-near", At = Vector3.new(9, 10, 2), Size = Vector3.new(2, 4, 4) },
			{ Name = "o-half-far", At = Vector3.new(11, 10, 2), Size = Vector3.new(2, 4, 4) },
			{ Name = "o-wall-thin", At = Vector3.new(8.5, 8, 0), Size = Vector3.new(1, 16, 40) },
			{ Name = "o-wall-far", At = Vector3.new(18, 8, 0), Size = Vector3.new(4, 16, 40) },
			{ Name = "o-slab", At = Vector3.new(2, 6.5, 2), Size = Vector3.new(12, 1, 12) },
			{ Name = "o-column", At = Vector3.new(10, 8, 2), Size = Vector3.new(4, 16, 4) },
			{ Name = "o-corner-none", Light = Vector3.new(4, 8, 4) },
			{ Name = "o-corner-level", Light = Vector3.new(4, 8, 4), At = Vector3.new(10, 10, 2) },
			{ Name = "o-r32-none", Range = 32 },
			{ Name = "o-r32-level", Range = 32, At = Vector3.new(10, 10, 2) },
		}
		for Index, Case in OCCLUDER_CASES do
			local Origin = Vector3.new((Index - 1) * 100, 0, 0)
			Block(`Floor-{Case.Name}`, Origin + Vector3.new(0, -0.5, 0), Vector3.new(60, 1, 60))
			if Case.At then
				Block(`Occluder-{Case.Name}`, Origin + Case.At, Case.Size or Vector3.new(4, 4, 4))
			end
			local At = Origin + (Case.Light or Vector3.new(2, 10, 2))
			Lamp(Case.Name, At, { Brightness = 0.5, Range = Case.Range, Shadows = true })
			table.insert(Layout, { name = Case.Name, x = Origin.X, y = Origin.Y, z = Origin.Z, lx = At.X, ly = At.Y, lz = At.Z, height = if Case.Range then 70 else 40 })
		end
		Root.Parent = workspace
		return Layout
	end

	-- Context.Phase "visibility": what a shadowed light's voxels lose to the parts round it, layer by layer.
	-- Phase "voxels"' light (Brightness 0.5, Range 16, Shadows, at the centre of the voxel (0..4, 8..12,
	-- 0..4) of its case) with one 4-stud block filling a voxel round it (`At`: the voxel's offset from
	-- the light's), over a floor that casts nothing, its top at -4, 0, 4 or 8 studs, so that it reads
	-- the voxels' layers 0 to 3 at their centres (6 studs over the floor); then the same cases moved by
	-- a voxel and by 64 studs, a floor that casts, parts filling part of a voxel, walls and slabs, the
	-- light off a voxel's centre, Range 32, a SpotLight, a metal floor and a blue light. The cases stand
	-- 128 studs apart in a grid along X and Z, each seen straight down from 48 studs over its floor.
	if Phase == "visibility" then
		local SINGLE: { any } = {
			{ "none" },
			{ "none-off", Off = true },
			{ "u", At = Vector3.new(0, -1, 0) },
			{ "uu", At = Vector3.new(0, -2, 0) },
			{ "uux", At = Vector3.new(1, -2, 0) },
			{ "sx", At = Vector3.new(1, -1, 0) },
			{ "snx", At = Vector3.new(-1, -1, 0) },
			{ "sz", At = Vector3.new(0, -1, 1) },
			{ "snz", At = Vector3.new(0, -1, -1) },
			{ "sx2", At = Vector3.new(2, -1, 0) },
			{ "dxz", At = Vector3.new(1, -1, 1) },
			{ "dnn", At = Vector3.new(-1, -1, -1) },
			{ "dxnz", At = Vector3.new(1, -1, -1) },
			{ "lx", At = Vector3.new(1, 0, 0) },
			{ "lnx", At = Vector3.new(-1, 0, 0) },
			{ "lz", At = Vector3.new(0, 0, 1) },
			{ "lnz", At = Vector3.new(0, 0, -1) },
			{ "ld", At = Vector3.new(1, 0, 1) },
			{ "lx2", At = Vector3.new(2, 0, 0) },
			{ "a", At = Vector3.new(0, 1, 0) },
			{ "ax", At = Vector3.new(1, 1, 0) },
		}
		local Cases: { any } = {}
		for _, Floor in { -4, 0, 4, 8 } do
			for _, Case in SINGLE do
				table.insert(Cases, { Name = `i-{Case[1]}-h{if Floor < 0 then "m" .. -Floor else Floor}`, Floor = Floor, At = Case.At, Off = Case.Off })
			end
		end
		-- the light's voxel at another place in the grid: a voxel along X, along Z, up, and 64 studs along both
		for _, Shift in { { "px", Vector3.new(4, 0, 0) }, { "pz", Vector3.new(0, 0, 4) }, { "py", Vector3.new(0, 4, 0) }, { "p64", Vector3.new(64, 0, 64) } } do
			for _, Name in { "none", "sx", "lx" } do
				table.insert(Cases, { Name = `i-{Name}-{Shift[1]}`, Floor = 0, Shift = Shift[2], At = if Name == "sx" then Vector3.new(1, -1, 0) elseif Name == "lx" then Vector3.new(1, 0, 0) else nil })
			end
		end
		-- a floor that casts
		for _, Case in { { "none" }, { "u", Vector3.new(0, -1, 0) }, { "sx", Vector3.new(1, -1, 0) } } do
			table.insert(Cases, { Name = `i-{Case[1]}-cast`, Floor = 0, At = Case[2], FloorCasts = true })
		end
		-- parts filling part of the voxel (8..12, 4..8, 0..4) beside and under the light (its offset (1, -1, 0)):
		-- centre and size in studs
		local PARTIAL: { any } = {
			{ "plate-low", Vector3.new(10, 4.2, 2), Vector3.new(4, 0.4, 4) },
			{ "plate-mid", Vector3.new(10, 6, 2), Vector3.new(4, 0.4, 4) },
			{ "plate-top", Vector3.new(10, 7.8, 2), Vector3.new(4, 0.4, 4) },
			{ "sheet-near", Vector3.new(8.2, 6, 2), Vector3.new(0.4, 4, 4) },
			{ "sheet-far", Vector3.new(11.8, 6, 2), Vector3.new(0.4, 4, 4) },
			{ "half-near", Vector3.new(9, 6, 2), Vector3.new(2, 4, 4) },
			{ "half-far", Vector3.new(11, 6, 2), Vector3.new(2, 4, 4) },
			{ "cube1", Vector3.new(10, 6, 2), Vector3.new(1, 1, 1) },
			{ "t05", Vector3.new(10, 6, 2), Vector3.new(4, 4, 4), Transparency = 0.5 },
			{ "ball", Vector3.new(10, 6, 2), Vector3.new(4, 4, 4), Shape = Enum.PartType.Ball },
			{ "wall4", Vector3.new(10, 8, 2), Vector3.new(4, 16, 40) },
			{ "wall1", Vector3.new(8.5, 8, 2), Vector3.new(1, 16, 40) },
			{ "slab", Vector3.new(2, 6.5, 2), Vector3.new(12, 1, 12) },
			{ "pair", Vector3.new(10, 8, 2), Vector3.new(4, 8, 4) },
		}
		for _, Case in PARTIAL do
			table.insert(Cases, { Name = `i-{Case[1]}`, Floor = 0, Part = Case })
		end
		-- the light off a voxel's centre (on its corner, a quarter voxel along X), at Range 32, a SpotLight
		-- facing down, over a metal floor, a blue light
		table.insert(Cases, { Name = "i-corner-none", Floor = 0, Light = Vector3.new(4, 8, 4) })
		table.insert(Cases, { Name = "i-corner-sx", Floor = 0, Light = Vector3.new(4, 8, 4), At = Vector3.new(1, -1, 0) })
		table.insert(Cases, { Name = "i-quarter-none", Floor = 0, Light = Vector3.new(3, 10, 2) })
		table.insert(Cases, { Name = "i-quarter-sx", Floor = 0, Light = Vector3.new(3, 10, 2), At = Vector3.new(1, -1, 0) })
		table.insert(Cases, { Name = "i-r32-none", Floor = 0, Range = 32 })
		table.insert(Cases, { Name = "i-r32-sx", Floor = 0, Range = 32, At = Vector3.new(1, -1, 0) })
		table.insert(Cases, { Name = "i-spot-none", Floor = 0, Kind = "SpotLight" })
		table.insert(Cases, { Name = "i-spot-sx", Floor = 0, Kind = "SpotLight", At = Vector3.new(1, -1, 0) })
		table.insert(Cases, { Name = "i-metal-off", Floor = 0, Off = true, Material = Enum.Material.Metal })
		table.insert(Cases, { Name = "i-blue-off", Floor = 0, Off = true, Color = Color3.new(0.2, 0.4, 1) })
		for Index, Case in Cases do
			local Origin = Vector3.new(((Index - 1) % 12) * 128, 0, ((Index - 1) // 12) * 128) + (Case.Shift or Vector3.zero)
			Block(`Floor-{Case.Name}`, Origin + Vector3.new(0, Case.Floor - 0.5, 0), Vector3.new(80, 1, 80), { CastShadow = Case.FloorCasts == true, Material = Case.Material })
			if Case.At then
				Block(`Occluder-{Case.Name}`, Origin + Case.At * 4 + Vector3.new(2, 10, 2), Vector3.new(4, 4, 4))
			end
			if Case.Part then
				Block(`Occluder-{Case.Name}`, Origin + Case.Part[2], Case.Part[3], { Transparency = Case.Part.Transparency, Shape = Case.Part.Shape })
			end
			local At = Origin + (Case.Light or Vector3.new(2, 10, 2))
			Lamp(Case.Name, At, { Kind = Case.Kind, Angle = 120, Brightness = 0.5, Range = Case.Range, Shadows = not Case.Off, Color = Case.Color })
			local Height = if Case.Range then 80 else 48
			table.insert(Layout, { name = Case.Name, x = At.X, y = Origin.Y + Case.Floor, z = At.Z, lx = At.X, ly = At.Y, lz = At.Z, height = Origin.Y + Case.Floor + Height, fov = 40 })
		end
		Root.Parent = workspace
		return Layout
	end

	-- Context.Phase "meshes": the "visibility" light with MeshParts of the install's meshes round it, each beside a
	-- solid Part of the same box, so their box, their triangles and their collision shapes cast different
	-- shadows: a sphere's shell 28 studs across round the light (seen from inside it: a mesh draws its front
	-- faces only) at several CollisionFidelity and RenderFidelity values and without CanCollide; a pyramid
	-- 4 x 24 x 4 (its apex up) and one 1 x 24 x 1 standing in the column of voxels along -X of the light's; the
	-- quad flat and upright in the voxel along -X of the light's. The engine emulator loads the meshes from
	-- file:// paths (Context.Mesh, Context.Sphere, Context.Pyramid, Context.Torso).
	if Phase == "meshes" then
		local SPHERE = Context and Context.Sphere or "rbxasset://models/MaterialManager/sphere.mesh"
		local PYRAMID = Context and Context.Pyramid or "rbxasset://models/AssetImporter/bonePreviewMesh.mesh"
		local TORSO = Context and Context.Torso or "rbxasset://avatar/meshes/torso.mesh"
		local function Mesh(Name, Uri, Size, At, Options)
			Options = Options or {}
			local Part = AssetService:CreateMeshPartAsync(Content.fromUri(Uri), { CollisionFidelity = Options.Collision, RenderFidelity = Options.Render })
			Part.Name = Name
			Part.Anchored = true
			Part.Material = Enum.Material.SmoothPlastic
			Part.Color = Color3.new(1, 1, 1)
			Part.Size = Size
			Part.CFrame = At
			if Options.CanCollide == false then
				Part.CanCollide = false
			end
			Part.Transparency = Options.Transparency or 0
			Part.Parent = Root
			return Part
		end
		-- (the quad draws from its mesh's origin: its middle on `Position`, facing `Facing`'s +Z)
		local function Square(Name, Position, Facing, Collision)
			local Part = AssetService:CreateMeshPartAsync(Content.fromUri(QUAD), { CollisionFidelity = Collision })
			Part.Name = Name
			Part.Anchored = true
			Part.Material = Enum.Material.SmoothPlastic
			Part.Color = Color3.new(1, 1, 1)
			Part.Size = Vector3.new(4, 4, 0.001)
			Part.CFrame = CFrame.new(Position) * Facing * CFrame.new(-2, -2, 0)
			Part.Parent = Root
			return Part
		end
		local LIGHT = Vector3.new(2, 10, 2)
		local BALL = Vector3.new(28, 28, 28)
		local INSIDE = { height = 22, fov = 80 }
		local MESH_CASES: { any } = {
			{ Name = "m-ball-none-h4", Floor = 4, View = INSIDE },
			{ Name = "m-ball-mesh-h4", Floor = 4, View = INSIDE, Sphere = {} },
			{ Name = "m-ball-mesh-box-h4", Floor = 4, View = INSIDE, Sphere = { Collision = Enum.CollisionFidelity.Box } },
			{ Name = "m-ball-mesh-hull-h4", Floor = 4, View = INSIDE, Sphere = { Collision = Enum.CollisionFidelity.Hull } },
			{ Name = "m-ball-mesh-precise-h4", Floor = 4, View = INSIDE, Sphere = { Collision = Enum.CollisionFidelity.PreciseConvexDecomposition } },
			{ Name = "m-ball-mesh-perf-h4", Floor = 4, View = INSIDE, Sphere = { Render = Enum.RenderFidelity.Performance } },
			{ Name = "m-ball-mesh-nocollide-h4", Floor = 4, View = INSIDE, Sphere = { CanCollide = false } },
			{ Name = "m-ball-block-h4", Floor = 4, View = INSIDE, Part = { LIGHT, BALL } },
			{ Name = "m-ball-part-h4", Floor = 4, View = INSIDE, Part = { LIGHT, BALL, Shape = Enum.PartType.Ball } },
			{ Name = "m-ball-none-h0", Floor = 0, View = INSIDE },
			{ Name = "m-ball-mesh-h0", Floor = 0, View = INSIDE, Sphere = {} },
		}
		for _, Floor in { 0, 4, 8 } do
			table.insert(MESH_CASES, { Name = `m-none-h{Floor}`, Floor = Floor })
			table.insert(MESH_CASES, { Name = `m-spike-h{Floor}`, Floor = Floor, Pyramid = { Size = Vector3.new(4, 24, 4) } })
			table.insert(MESH_CASES, { Name = `m-column-h{Floor}`, Floor = Floor, Part = { Vector3.new(-2, 12, 2), Vector3.new(4, 24, 4) } })
		end
		table.insert(MESH_CASES, { Name = "m-spike-box-h4", Floor = 4, Pyramid = { Size = Vector3.new(4, 24, 4), Collision = Enum.CollisionFidelity.Box } })
		table.insert(MESH_CASES, { Name = "m-needle-h4", Floor = 4, Pyramid = { Size = Vector3.new(1, 24, 1) } })
		table.insert(MESH_CASES, { Name = "m-rod-h4", Floor = 4, Part = { Vector3.new(-2, 12, 2), Vector3.new(1, 24, 1) } })
		table.insert(MESH_CASES, { Name = "m-quad-flat-h4", Floor = 4, Square = CFrame.Angles(-math.pi / 2, 0, 0) })
		table.insert(MESH_CASES, { Name = "m-quad-upright-h4", Floor = 4, Square = CFrame.Angles(0, math.pi / 2, 0) })
		table.insert(MESH_CASES, { Name = "m-block-h4", Floor = 4, Part = { Vector3.new(-2, 10, 2), Vector3.new(4, 4, 4) } })
		-- the R6 torso (a bevelled block) and the sphere 4 studs across in that voxel, the pyramid at Hull, at
		-- Transparency 0.5 and two of them in one column, the quad at Box fidelity, a sphere 48 across round the light
		local LEVEL = CFrame.new(-2, 10, 2)
		table.insert(MESH_CASES, { Name = "m-cube-h4", Floor = 4, Solid = { TORSO, {} } })
		table.insert(MESH_CASES, { Name = "m-cube-hull-h4", Floor = 4, Solid = { TORSO, { Collision = Enum.CollisionFidelity.Hull } } })
		table.insert(MESH_CASES, { Name = "m-cube-box-h4", Floor = 4, Solid = { TORSO, { Collision = Enum.CollisionFidelity.Box } } })
		table.insert(MESH_CASES, { Name = "m-orb-h4", Floor = 4, Solid = { SPHERE, {} } })
		table.insert(MESH_CASES, { Name = "m-spike-hull-h4", Floor = 4, Pyramid = { Size = Vector3.new(4, 24, 4), Collision = Enum.CollisionFidelity.Hull } })
		table.insert(MESH_CASES, { Name = "m-spike-t05-h4", Floor = 4, Pyramid = { Size = Vector3.new(4, 24, 4), Transparency = 0.5 } })
		table.insert(MESH_CASES, { Name = "m-spike2-h4", Floor = 4, Pyramid = { Size = Vector3.new(4, 24, 4), Twice = true } })
		table.insert(MESH_CASES, { Name = "m-quad-box-h4", Floor = 4, Square = CFrame.Angles(-math.pi / 2, 0, 0), Collision = Enum.CollisionFidelity.Box })
		table.insert(MESH_CASES, { Name = "m-big-mesh-h4", Floor = 4, View = INSIDE, Sphere = {}, Across = 48 })
		table.insert(MESH_CASES, { Name = "m-big-mesh-hull-h4", Floor = 4, View = INSIDE, Sphere = { Collision = Enum.CollisionFidelity.Hull }, Across = 48 })
		for Index, Case in MESH_CASES do
			local Origin = Vector3.new(((Index - 1) % 12) * 128, 0, 4096 + ((Index - 1) // 12) * 128)
			Block(`Floor-{Case.Name}`, Origin + Vector3.new(0, Case.Floor - 0.5, 0), Vector3.new(80, 1, 80), { CastShadow = false })
			if Case.Sphere then
				Mesh(`Occluder-{Case.Name}`, SPHERE, if Case.Across then Vector3.one * Case.Across else BALL, CFrame.new(Origin + LIGHT), Case.Sphere)
			end
			if Case.Pyramid then
				-- the pyramid's base 0 studs up, its apex 24, round the column (-4..0, 0..4) along X and Z
				Mesh(`Occluder-{Case.Name}`, PYRAMID, Case.Pyramid.Size, CFrame.new(Origin + Vector3.new(-2, 12, 2)), Case.Pyramid)
				if Case.Pyramid.Twice then
					Mesh(`Occluder2-{Case.Name}`, PYRAMID, Case.Pyramid.Size, CFrame.new(Origin + Vector3.new(-2, 12, 2)), Case.Pyramid)
				end
			end
			if Case.Square then
				Square(`Occluder-{Case.Name}`, Origin + Vector3.new(-2, 10, 2), Case.Square, Case.Collision)
			end
			if Case.Solid then
				Mesh(`Occluder-{Case.Name}`, Case.Solid[1], Vector3.new(4, 4, 4), CFrame.new(Origin) * LEVEL, Case.Solid[2])
			end
			if Case.Part then
				Block(`Occluder-{Case.Name}`, Origin + Case.Part[1], Case.Part[2], { Shape = Case.Part.Shape })
			end
			local At = Origin + LIGHT
			Lamp(Case.Name, At, { Brightness = 0.5, Shadows = true })
			local View = Case.View or { height = 48, fov = 40 }
			table.insert(Layout, { name = Case.Name, x = At.X, y = Origin.Y + Case.Floor, z = At.Z, lx = At.X, ly = At.Y, lz = At.Z, height = Origin.Y + Case.Floor + (if Case.View then View.height - Case.Floor else View.height), fov = View.fov })
		end
		Root.Parent = workspace
		return Layout
	end

	-- Context.Phase "faces": unshadowed SurfaceLights facing sideways from an invisible carrier 1 x 4 x 4, for
	-- their voxels in front of and behind the face: Angles 0 to 180 with the face on a voxel's boundary
	-- (x 0, its middle on a boundary along Z: the case "shapes" measured), Angle 90 with the face through
	-- voxels' centres and between, facing -X and -Z, with Shadows, on an opaque carrier, and Angle 180 on
	-- an opaque carrier. A wall that casts nothing stands 8 studs along +Z (it reads the voxels at z 2): each
	-- case is seen straight down from 48 studs and at the wall from 40 studs along -Z.
	if Phase == "faces" then
		local FACES: { any } = {}
		for _, Angle in { 0, 30, 60, 75, 90, 105, 120, 150, 180 } do
			table.insert(FACES, { Name = `f{Angle}`, Angle = Angle, At = Vector3.zero })
		end
		table.insert(FACES, { Name = "f90-centre", Angle = 90, At = Vector3.new(2, 0, 2) })
		table.insert(FACES, { Name = "f90-quarter", Angle = 90, At = Vector3.new(1, 0, 1) })
		table.insert(FACES, { Name = "f90-high", Angle = 90, At = Vector3.new(0, 2, 0) })
		table.insert(FACES, { Name = "f90-left", Angle = 90, At = Vector3.zero, Face = Enum.NormalId.Left })
		table.insert(FACES, { Name = "f90-front", Angle = 90, At = Vector3.zero, Face = Enum.NormalId.Front })
		table.insert(FACES, { Name = "f90-shadows", Angle = 90, At = Vector3.zero, Shadows = true })
		table.insert(FACES, { Name = "f90-opaque", Angle = 90, At = Vector3.zero, Shadows = true, Opaque = true })
		table.insert(FACES, { Name = "f180-opaque", Angle = 180, At = Vector3.zero, Shadows = true, Opaque = true })
		local AWAY = {
			[Enum.NormalId.Right] = Vector3.new(-0.5, 0, 0),
			[Enum.NormalId.Left] = Vector3.new(0.5, 0, 0),
			[Enum.NormalId.Front] = Vector3.new(0, 0, 0.5),
		}
		local SIZE = {
			[Enum.NormalId.Right] = Vector3.new(1, 4, 4),
			[Enum.NormalId.Left] = Vector3.new(1, 4, 4),
			[Enum.NormalId.Front] = Vector3.new(4, 4, 1),
		}
		for Index, Case in FACES do
			local Origin = Vector3.new(((Index - 1) % 12) * 128, 0, 2048 + ((Index - 1) // 12) * 128)
			local Face = Case.Face or Enum.NormalId.Right
			Block(`Floor-{Case.Name}`, Origin + Vector3.new(0, -0.5, 0), Vector3.new(80, 1, 80), { CastShadow = false })
			Block(`Wall-{Case.Name}`, Origin + Vector3.new(0, 8, 8.5), Vector3.new(60, 16, 1), { CastShadow = false })
			local At = Origin + Vector3.new(0, 4, 0) + Case.At
			Fixture(Case.Name, At + AWAY[Face], SIZE[Face], { Kind = "SurfaceLight", Face = Face, Angle = Case.Angle, Shadows = Case.Shadows, Opaque = Case.Opaque })
			table.insert(Layout, { name = Case.Name, x = At.X, y = Origin.Y, z = At.Z, lx = At.X, ly = At.Y, lz = At.Z, height = 48, fov = 40, side = { eye = { At.X, 4, At.Z - 40 }, target = { At.X, 4, At.Z } } })
		end
		Root.Parent = workspace
		return Layout
	end

	-- Context.Phase "shapes": unshadowed Spot- and SurfaceLights of several Angles and faces, a 12-stud face,
	-- PointLights off a voxel's centre and of Range 8 and 32, each over its own floor, for the shape of
	-- their voxels (LightingStyle Soft) and of their per-pixel light (Realistic). The sideways faces sit
	-- with their centre 4 studs over the floor's middle, facing +X.
	if Phase == "shapes" then
		local SIDE = Vector3.new(-0.5, 4, 0)
		local SHAPE_CASES: { any } = {
			{ Name = "s-surface-side90", Kind = "SurfaceLight", At = SIDE, Size = Vector3.new(1, 4, 4), Face = Enum.NormalId.Right, Angle = 90 },
			{ Name = "s-surface-side180", Kind = "SurfaceLight", At = SIDE, Size = Vector3.new(1, 4, 4), Face = Enum.NormalId.Right, Angle = 180 },
			{ Name = "s-surface-side30", Kind = "SurfaceLight", At = SIDE, Size = Vector3.new(1, 4, 4), Face = Enum.NormalId.Right, Angle = 30 },
			{ Name = "s-surface-big", Kind = "SurfaceLight", At = Vector3.new(0, 8.5, 0), Size = Vector3.new(12, 1, 12), Angle = 120 },
			{ Name = "s-surface-down0", Kind = "SurfaceLight", At = Vector3.new(2, 8.5, 2), Size = Vector3.new(4, 1, 4), Angle = 0 },
			{ Name = "s-spot-side60", Kind = "SpotLight", At = Vector3.new(0, 4, 0), Size = Vector3.new(0.2, 0.2, 0.2), Face = Enum.NormalId.Right, Angle = 60 },
			{ Name = "s-spot-down60", Kind = "SpotLight", At = Vector3.new(2, 10, 2), Size = Vector3.new(0.2, 0.2, 0.2), Angle = 60 },
			{ Name = "s-spot-down180", Kind = "SpotLight", At = Vector3.new(2, 10, 2), Size = Vector3.new(0.2, 0.2, 0.2), Angle = 180 },
			{ Name = "s-point-corner", At = Vector3.new(4, 8, 4), Size = Vector3.new(0.2, 0.2, 0.2) },
			{ Name = "s-point-r8", At = Vector3.new(2, 6, 2), Size = Vector3.new(0.2, 0.2, 0.2), Range = 8 },
			{ Name = "s-point-r32", At = Vector3.new(2, 10, 2), Size = Vector3.new(0.2, 0.2, 0.2), Range = 32, Brightness = 0.5 },
		}
		for Index, Case in SHAPE_CASES do
			local Origin = Vector3.new((Index - 1) * 100, 0, 0)
			Block(`Floor-{Case.Name}`, Origin + Vector3.new(0, -0.5, 0), Vector3.new(80, 1, 80))
			local At = Origin + Case.At
			Fixture(Case.Name, At, Case.Size, { Kind = Case.Kind, Face = Case.Face, Angle = Case.Angle, Range = Case.Range, Brightness = Case.Brightness })
			table.insert(Layout, { name = Case.Name, x = Origin.X, y = Origin.Y, z = Origin.Z, lx = At.X, ly = At.Y, lz = At.Z, height = if Case.Range == 32 then 70 else 44 })
		end
		Root.Parent = workspace
		return Layout
	end

	if Phase == "day" then
		-- a grey floor 120 studs across; plates 3 studs up in the sun, a pole, balls, a roof of Parts with a
		-- shadowed PointLight under it (the light grid's terms and a local light beside the sun)
		Block("Floor", Vector3.new(0, -0.5, 0), Vector3.new(120, 1, 120), { Color = Color3.fromRGB(200, 200, 200) })
		Block("plate", Vector3.new(-30, 3, -30), Vector3.new(6, 0.5, 6))
		Block("plate-t0.5", Vector3.new(-15, 3, -30), Vector3.new(6, 0.5, 6), { Transparency = 0.5 })
		Block("pole", Vector3.new(0, 6, -30), Vector3.new(1, 12, 1))
		Quad("quad", Vector3.new(15, 3, -30), 6)
		Block("ball-plastic", Vector3.new(-30, 2, 0), Vector3.new(4, 4, 4), { Shape = Enum.PartType.Ball })
		Block("ball-metal", Vector3.new(-22, 2, 0), Vector3.new(4, 4, 4), { Shape = Enum.PartType.Ball, Material = Enum.Material.Metal })
		Block("ball-glass", Vector3.new(-14, 2, 0), Vector3.new(4, 4, 4), { Shape = Enum.PartType.Ball, Material = Enum.Material.Glass, Transparency = 0.3 })
		Block("ball-neon", Vector3.new(-6, 2, 0), Vector3.new(4, 4, 4), { Shape = Enum.PartType.Ball, Material = Enum.Material.Neon, Color = Color3.fromRGB(255, 120, 40) })
		Block("roof", Vector3.new(24, 10.5, 24), Vector3.new(24, 1, 24))
		Block("under-plate", Vector3.new(28, 3, 24), Vector3.new(3, 0.4, 3))
		Lamp("under", Vector3.new(24, 6, 24), { Range = 16, Brightness = 2, Shadows = true, Color = Color3.fromRGB(255, 200, 120) })
		Lamp("open", Vector3.new(-24, 6, 30), { Range = 16, Brightness = 2, Shadows = true, Color = Color3.fromRGB(120, 180, 255) })
		Block("open-plate", Vector3.new(-20, 3, 30), Vector3.new(3, 0.4, 3))
		table.insert(Layout, { name = "day", x = 0, y = 0, z = 0 })
		Root.Parent = workspace
		return Layout
	end

	-- Context.Phase "voxels": a dim shadowed PointLight (Brightness 0.5, Range 16) at the centre of the
	-- 4-stud voxel (0..4, 8..12, 0..4) of its floor, and one occluder a case filling a voxel of the grid
	-- (`At`: the voxel's centre) or part of it, beside, under or over the light
	if Phase == "voxels" then
		local VOXEL_CASES: { any } = {
			{ Name = "v-none" },
			{ Name = "v-under", At = Vector3.new(2, 6, 2) },
			{ Name = "v-side", At = Vector3.new(10, 6, 2) },
			{ Name = "v-far", At = Vector3.new(18, 6, 2) },
			{ Name = "v-level", At = Vector3.new(10, 10, 2) },
			{ Name = "v-above", At = Vector3.new(2, 14, 2) },
			{ Name = "v-low", At = Vector3.new(10, 2, 2) },
			{ Name = "v-side-t0.5", At = Vector3.new(10, 6, 2), Transparency = 0.5 },
			{ Name = "v-side-t0.75", At = Vector3.new(10, 6, 2), Transparency = 0.75 },
			{ Name = "v-side-t0.9", At = Vector3.new(10, 6, 2), Transparency = 0.9 },
			{ Name = "v-side-off", At = Vector3.new(10, 6, 2), LightShadows = false },
			{ Name = "v-side-plate", At = Vector3.new(10, 6, 2), Size = Vector3.new(4, 0.4, 4) },
			{ Name = "v-side-cube1", At = Vector3.new(10, 6, 2), Size = Vector3.new(1, 1, 1) },
			{ Name = "v-side-ball", At = Vector3.new(10, 6, 2), Shape = Enum.PartType.Ball },
			{ Name = "v-side-quad", At = Vector3.new(10, 6, 2), Quad = true },
			{ Name = "v-side-noshadow", At = Vector3.new(10, 6, 2), CastShadow = false },
			{ Name = "v-wall", At = Vector3.new(10, 8, 0), Size = Vector3.new(4, 16, 40) },
		}
		for Index, Case in VOXEL_CASES do
			local Origin = Vector3.new((Index - 1) * 100, 0, 0)
			Block(`Floor-{Case.Name}`, Origin + Vector3.new(0, -0.5, 0), Vector3.new(60, 1, 60))
			if Case.Quad then
				Quad(`Occluder-{Case.Name}`, Origin + Case.At, 4)
			elseif Case.At then
				Block(`Occluder-{Case.Name}`, Origin + Case.At, Case.Size or Vector3.new(4, 4, 4), { Transparency = Case.Transparency, Shape = Case.Shape, CastShadow = Case.CastShadow })
			end
			local At = Origin + Vector3.new(2, 10, 2)
			Lamp(Case.Name, At, { Brightness = 0.5, Shadows = Case.LightShadows ~= false })
			table.insert(Layout, { name = Case.Name, x = Origin.X, y = Origin.Y, z = Origin.Z, lx = At.X, ly = At.Y, lz = At.Z })
		end
		Root.Parent = workspace
		return Layout
	end

	-- one case a floor, 100 studs apart along X: (name, what stands over the floor, the light)
	local OFF_AXIS = Vector3.new(5, 4, 0)
	local CASES: { any } = {
		{ Name = "open-on", Shadows = true },
		{ Name = "open-off" },
		{ Name = "plate-on", Shadows = true, Plate = { 6, 0 } },
		{ Name = "plate-off", Plate = { 6, 0 } },
		{ Name = "plate-t0.25", Shadows = true, Plate = { 6, 0.25 } },
		{ Name = "plate-t0.5", Shadows = true, Plate = { 6, 0.5 } },
		{ Name = "plate-t0.7", Shadows = true, Plate = { 6, 0.7 } },
		{ Name = "plate-t0.75", Shadows = true, Plate = { 6, 0.75 } },
		{ Name = "plate-t0.9", Shadows = true, Plate = { 6, 0.9 } },
		{ Name = "plate1-on", Shadows = true, Plate = { 1, 0 } },
		{ Name = "plate2-on", Shadows = true, Plate = { 2, 0 } },
		{ Name = "quad-on", Shadows = true, Quad = 6 },
		{ Name = "wall-on", Shadows = true, Wall = true, Light = Vector3.new(0, 4, 0) },
		{ Name = "wall-off", Wall = true, Light = Vector3.new(0, 4, 0) },
		{ Name = "spot-on", Shadows = true, Plate = { 6, 0 }, Kind = "SpotLight" },
		{ Name = "surface-on", Shadows = true, Plate = { 6, 0 }, Kind = "SurfaceLight" },
		{ Name = "graze-on", Shadows = true, Light = Vector3.new(0, 0.5, 0) },
		{ Name = "graze-off", Light = Vector3.new(0, 0.5, 0) },
		{ Name = "ball-on", Shadows = true, Ball = true, Light = Vector3.new(0, 6, 0) },
		{ Name = "ball-off", Ball = true, Light = Vector3.new(0, 6, 0) },
		{ Name = "high-on", Shadows = true, Plate = { 6, 0 }, Light = Vector3.new(0, 16, 0), Range = 32, PlateAt = Vector3.new(5, 10, 0) },
		{ Name = "color-on", Shadows = true, Plate = { 6, 0 }, Color = Color3.fromRGB(255, 120, 40) },
	}
	for Index, Case in CASES do
		local Origin = Vector3.new((Index - 1) * 100, 0, 0)
		Block(`Floor-{Case.Name}`, Origin + Vector3.new(0, -0.5, 0), Vector3.new(60, 1, 60))
		if Case.Plate then
			Block(`Plate-{Case.Name}`, Origin + (Case.PlateAt or OFF_AXIS), Vector3.new(Case.Plate[1], 0.4, Case.Plate[1]), { Transparency = Case.Plate[2] })
		end
		if Case.Quad then
			Quad(`Quad-{Case.Name}`, Origin + OFF_AXIS, Case.Quad)
		end
		if Case.Wall then
			-- a wall 1 stud thick and 12 tall, 4 studs from the light along +X
			Block(`Wall-{Case.Name}`, Origin + Vector3.new(4.5, 6, 0), Vector3.new(1, 12, 24))
		end
		if Case.Ball then
			Block(`Ball-{Case.Name}`, Origin + Vector3.new(5, 2, 0), Vector3.new(4, 4, 4), { Shape = Enum.PartType.Ball })
		end
		local At = Origin + (Case.Light or Vector3.new(0, 8, 0))
		Lamp(Case.Name, At, { Kind = Case.Kind, Shadows = Case.Shadows, Range = Case.Range, Color = Case.Color })
		table.insert(Layout, { name = Case.Name, x = Origin.X, y = Origin.Y, z = Origin.Z, lx = At.X, ly = At.Y, lz = At.Z })
	end
	Root.Parent = workspace
	return Layout
end

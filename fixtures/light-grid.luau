-- The light grid and ambient occlusion in a Roblox client, phase by phase (Context.Phase), each built alone
-- round the origin. Every phase returns its Layout: the views (straight-down or oblique cameras) and the
-- arms (Lighting properties over Layout.Base, the LightingStyle, a phase rebuilt with extra Context) to
-- capture each view under.
--
--   hall      a closed hall of plain Parts 140 wide, 110 high and 200 deep, open at its -X end towards the
--             sun (46.7 degrees up): its floor and side wall behind the roof's shadow line under each
--             light term alone, all of them, OutdoorAmbient equal to Ambient, and the mouth closed
--   shapes    white floors under roofs of SpecialMesh types, unions (Context.MakeUnion, a client's
--             GeometryService), a MeshPart quad, turned and tilted slabs, and rows of upright sheets
--             (whole, turned, short, through part of a layer), straight down from under each; OutdoorAmbient
--             alone
--   walls     an 80 x 40 x 0.5-stud wall in the open (lg-specular's), 1 and 2 thick, 20 tall and on a voxel boundary,
--             head-on from 45 studs: how much of the sky its face's grid sees down its height; OutdoorAmbient alone
--   sky       a roofed and an open floor under the sky's specular light alone (EV +2) and its diffuse light
--             alone, the roofed view captured again from 0.01 studs lower
--   crease    a floor meeting a wall with a cube, a black bar and a low step on it, from 3 to 100 studs
--             through fields of view keeping its picture; Ambient alone without shadows (the occlusion's
--             reach against the render size: the same views at several viewport sizes)
--   contacts  a ball, a cube and a plate over a floor beside a wall, under Ambient, OutdoorAmbient and the
--             sky's light alone and under a day's Lighting, each under LightingStyle Realistic and Soft
--   roof      a 48 x 48 roof 16 studs up of a block (x -100) and of the install's quad mesh (x 100) in the
--             sun alone, and under OutdoorAmbient alone (the sun where the shadow maps are not drawn, by
--             graphics quality level), and a plate under a half roof near and from 700 studs
--   region    a plate 3072 studs square seen from far below and above, blocks on it, a ball and a cube floating
--             inside and past the square round the camera where a client keeps the grid
--   sunpart   the grid's sun round voxels filled in part: plates 0.1-4 thick, slabs and blocks off the voxels
--   edge      a floor across a roof's edge under Ambient and OutdoorAmbient alone and together, and the sky's light
--   lean      floors under tilted slabs, leaning sheets, Torso SpecialMeshes and rows of upright sheets whose tops
--             stand 1 to 6 studs over the layer they rise from
--   depth     closed boxes 8 to 128 studs tall: how much OutdoorAmbient reaches their floors
--   slant     floors under rows of sheets 4 studs tall leaning off upright by -45 to 90 degrees, 0.05, 0.5 and 2 thick,
--             under the sun alone straight along -X (from far above, past the shadow maps) and OutdoorAmbient alone
--
-- Measured in a Roblox client (0.747) at 1600 x 900 and 1024 x 1024 (region on), the job writing each arm's Lighting
-- and, at identity 4, its LightingStyle (a ClockTime write, even of the value it holds, makes the client clear its
-- grid and refill it over some seconds: write only what changes). r-object renders the same views with the arm's Lighting through
-- --lighting-from (a place with Layout.Base) and --set Lighting.<Property>=<value> (notes/render.md "Light
-- grid", "Ambient occlusion").
return function(Context)
	local AssetService = game:GetService("AssetService")
	local Phase = Context and Context.Phase or "hall"
	local Root = Instance.new("Model")
	Root.Name = "LightGrid"

	local QUAD = Context and Context.Mesh or "rbxasset://avatar/compositing/CompositQuad.mesh"
	local FACE_UP = CFrame.Angles(-math.pi / 2, 0, 0)
	local WHITE = Color3.new(1, 1, 1)
	local GREY = Color3.fromRGB(163, 162, 165)

	local function Box(Name, CF, Size, Options)
		Options = Options or {}
		local Part = Instance.new("Part")
		Part.Name = Name
		Part.Anchored = true
		Part.Material = Options.Material or Enum.Material.SmoothPlastic
		Part.Color = Options.Color or WHITE
		Part.Size = Size
		Part.CFrame = if typeof(CF) == "Vector3" then CFrame.new(CF) else CF
		Part.CastShadow = Options.CastShadow ~= false
		if Options.Shape then
			Part.Shape = Options.Shape
		end
		Part.Parent = Options.Parent or Root
		return Part
	end
	-- a box from `Min` to `Max`
	local function Span(Name, Min, Max, Options)
		return Box(Name, (Min + Max) * 0.5, Max - Min, Options)
	end
	local function Quad(Name, Position, Side)
		local Part = AssetService:CreateMeshPartAsync(Content.fromUri(QUAD))
		Part.Name = Name
		Part.Anchored = true
		Part.Material = Enum.Material.SmoothPlastic
		Part.Color = WHITE
		Part.Size = Vector3.new(Side, Side, 0.001)
		Part.CFrame = CFrame.new(Position) * FACE_UP * CFrame.new(-Side / 2, -Side / 2, 0)
		Part.Parent = Root
		return Part
	end
	local function V(Vector)
		return { Vector.X, Vector.Y, Vector.Z }
	end
	-- straight down onto (x, z) from `Height`
	local function Down(Name, X, Z, Height, Fov)
		return { name = Name, eye = { X, Height, Z - 0.05 }, target = { X, 0, Z }, fov = Fov }
	end
	local function Look(Name, Eye, Target, Fov)
		return { name = Name, eye = V(Eye), target = V(Target), fov = Fov }
	end

	-- every light off; ClockTime 14.667 at the default latitude puts the sun 46.7 degrees up towards -X
	-- (and a little +Z)
	local Layout = {
		phase = Phase,
		base = {
			ClockTime = 14.667,
			GeographicLatitude = 41.733,
			Brightness = 0,
			Ambient = { 0, 0, 0 },
			OutdoorAmbient = { 0, 0, 0 },
			EnvironmentDiffuseScale = 0,
			EnvironmentSpecularScale = 0,
			ExposureCompensation = 0,
			GlobalShadows = true,
		},
		views = {},
		arms = {},
	}

	if Phase == "hall" then
		-- the hall: floor from x 0 to 200 (and 40 studs out of the mouth), side walls at z = +-70, the back
		-- wall at x 200, the roof's underside at 110; Context.Closed closes the mouth
		local Options = { Color = GREY }
		Span("Floor", Vector3.new(-40, -1, -72), Vector3.new(202, 0, 72), Options)
		Span("WallLeft", Vector3.new(0, 0, -72), Vector3.new(202, 110, -70), Options)
		Span("WallRight", Vector3.new(0, 0, 70), Vector3.new(202, 110, 72), Options)
		Span("WallBack", Vector3.new(200, 0, -70), Vector3.new(202, 110, 70), Options)
		Span("Roof", Vector3.new(0, 110, -72), Vector3.new(202, 112, 72), Options)
		if Context and Context.Closed then
			Span("Mouth", Vector3.new(-2, 0, -70), Vector3.new(0, 110, 70), Options)
		end
		for _, X in { 60, 100, 140, 180 } do
			table.insert(Layout.views, Down(`down{X}`, X, 0, 30, 70))
		end
		table.insert(Layout.views, Look("long", Vector3.new(10, 40, -50), Vector3.new(150, 0, 30), 70))
		table.insert(Layout.views, Look("wall", Vector3.new(130, 30, -40), Vector3.new(130, 30, 70), 70))
		local A, O = { 50, 50, 50 }, { 128, 128, 128 }
		Layout.arms = {
			{ name = "all", lighting = { Brightness = 3, Ambient = A, OutdoorAmbient = O } },
			{ name = "nosun", lighting = { Ambient = A, OutdoorAmbient = O } },
			{ name = "oa-is-a", lighting = { Brightness = 3, Ambient = A, OutdoorAmbient = A } },
			{ name = "closed", lighting = { Brightness = 3, Ambient = A, OutdoorAmbient = O }, context = { Closed = true } },
			{ name = "ambient", lighting = { Ambient = A } },
			{ name = "outdoor", lighting = { OutdoorAmbient = O } },
			{ name = "sun", lighting = { Brightness = 3 } },
		}
	elseif Phase == "shapes" then
		-- one case a floor, 100 studs apart along X (multiples of the grid's 4 studs), what stands over it
		-- centred 10 studs up unless said
		local Cases: { any } = {
			{ Name = "open" },
			{ Name = "block", Size = Vector3.new(24, 4, 24) },
			{ Name = "brick", Size = Vector3.new(24, 4, 24), Mesh = "Brick" },
			{ Name = "brick-half", Size = Vector3.new(24, 4, 24), Mesh = "Brick", Scale = Vector3.new(0.5, 1, 0.5) },
			{ Name = "wedge", Size = Vector3.new(24, 12, 24), Mesh = "Wedge", Height = 14 },
			{ Name = "cylinder", Size = Vector3.new(24, 4, 24), Mesh = "Cylinder" },
			{ Name = "head", Size = Vector3.new(24, 4, 24), Mesh = "Head" },
			{ Name = "torso", Size = Vector3.new(24, 4, 24), Mesh = "Torso" },
			{ Name = "union-box", Union = "box" },
			{ Name = "union-l", Union = "l" },
			{ Name = "union-ring", Union = "ring" },
			{ Name = "quad", Quad = true },
			{ Name = "slab-turn30", Size = Vector3.new(24, 1, 24), Turn = 30 },
			{ Name = "slab-tilt20", Size = Vector3.new(24, 1, 24), Tilt = 20 },
			-- upright sheets 0.5 thick in the middle of each voxel column, 24 long along Z, through the
			-- layer from 8 to 12 (Sheet: length, height, centre height, turn about Y)
			{ Name = "sheets", Sheet = { 24, 4, 10, 0 } },
			{ Name = "sheets-turn30", Sheet = { 24, 4, 10, 30 } },
			{ Name = "sheets-turn45", Sheet = { 24, 4, 10, 45 } },
			{ Name = "sheets-2long", Sheet = { 2, 4, 10, 0 } },
			{ Name = "sheets-3long", Sheet = { 3, 4, 10, 0 } },
			{ Name = "sheets-4long", Sheet = { 4, 4, 10, 0 } },
			{ Name = "sheets-half", Sheet = { 24, 2, 10, 0 } },
			{ Name = "sheets-across", Sheet = { 24, 4, 12, 0 } },
		}
		for Index, Case in Cases do
			local X = (Index - 1) * 100
			table.insert(Layout.views, Down(Case.Name, X, 0, 7.5, 90))
			-- Context.Only builds that case alone (a renderer whose grid spans less than the row)
			if Context and Context.Only and Context.Only ~= Case.Name then
				continue
			end
			Box(`Floor-{Case.Name}`, Vector3.new(X, -0.5, 0), Vector3.new(64, 1, 64))
			local At = Vector3.new(X, Case.Height or 10, 0)
			if Case.Mesh then
				local Part = Box(`Roof-{Case.Name}`, At, Case.Size)
				local Mesh = Instance.new("SpecialMesh")
				Mesh.MeshType = Enum.MeshType[Case.Mesh]
				Mesh.Scale = Case.Scale or Vector3.one
				Mesh.Parent = Part
			elseif Case.Size then
				local CF = CFrame.new(At) * CFrame.Angles(math.rad(Case.Tilt or 0), math.rad(Case.Turn or 0), 0)
				Box(`Roof-{Case.Name}`, CF, Case.Size)
			elseif Case.Quad then
				Quad(`Roof-{Case.Name}`, At, 24)
			elseif Case.Union then
				-- 24 x 4 x 24 as two halves (box), an L of three quarters, or a block with a 12-stud hole
				-- (MakeUnion(parts, subtract) unions the parts, or subtracts the rest from the first)
				local Made = Context and Context.MakeUnion
				if Made then
					local Parts
					if Case.Union == "box" then
						Parts = { Span("A", Vector3.new(-12, -2, -12), Vector3.new(0, 2, 12)), Span("B", Vector3.new(0, -2, -12), Vector3.new(12, 2, 12)) }
					elseif Case.Union == "l" then
						Parts = { Span("A", Vector3.new(-12, -2, -12), Vector3.new(12, 2, 0)), Span("B", Vector3.new(-12, -2, 0), Vector3.new(0, 2, 12)) }
					else
						Parts = { Span("A", Vector3.new(-12, -2, -12), Vector3.new(12, 2, 12)), Span("B", Vector3.new(-6, -4, -6), Vector3.new(6, 4, 6)) }
					end
					local Union = Made(Parts, Case.Union == "ring")
					for _, Part in Parts do
						Part:Destroy()
					end
					if Union then
						Union.Name = `Roof-{Case.Name}`
						Union.Anchored = true
						Union.CFrame = CFrame.new(At) * Union.CFrame
						Union.Parent = Root
					end
				end
			elseif Case.Sheet then
				local Length, Height, Middle, Turn = table.unpack(Case.Sheet)
				for I = -3, 2 do
					for K = -3, 2 do
						-- long sheets: one a column of voxels along X; short ones: one a voxel
						if Length < 24 or K == 0 then
							local Centre = Vector3.new(X + I * 4 + 2, Middle, if Length < 24 then K * 4 + 2 else 0)
							Box(`Sheet-{Case.Name}-{I}-{K}`, CFrame.new(Centre) * CFrame.Angles(0, math.rad(Turn), 0), Vector3.new(0.5, Height, Length))
						end
					end
				end
			end
		end
		Layout.arms = { { name = "outdoor", lighting = { OutdoorAmbient = { 178, 178, 178 } } } }
	elseif Phase == "walls" then
		-- lg-specular's wall in the open, 80 long, 40 tall and 0.5 thick, its face towards -Z, and the same wall 2 and 1
		-- studs thick, 20 tall, and on a voxel boundary; each seen head-on from 45 studs (OutdoorAmbient alone: how
		-- much of the sky its face's grid sees, top to bottom)
		local Walls: { any } = {
			{ Name = "w05", Thick = 0.5, Tall = 40, Z = 6.5 },
			{ Name = "w1", Thick = 1, Tall = 40, Z = 6.5 },
			{ Name = "w2", Thick = 2, Tall = 40, Z = 6.5 },
			{ Name = "w05-tall20", Thick = 0.5, Tall = 20, Z = 6.5 },
			{ Name = "w05-edge", Thick = 0.5, Tall = 40, Z = 8 },
		}
		for Index, Wall in Walls do
			local X = (Index - 1) * 200
			Box(`Wall-{Wall.Name}`, Vector3.new(X, 0, Wall.Z), Vector3.new(80, Wall.Tall, Wall.Thick))
			table.insert(Layout.views, Look(Wall.Name, Vector3.new(X, 0, -45), Vector3.new(X, 0, 0), 40))
		end
		Layout.arms = { { name = "outdoor", lighting = { OutdoorAmbient = { 178, 178, 178 } } } }
	elseif Phase == "sky" then
		Box("Floor-roof", Vector3.new(0, -0.5, 0), Vector3.new(64, 1, 64))
		Span("Roof-roof", Vector3.new(-24, 8, -24), Vector3.new(24, 12, 24))
		Box("Floor-open", Vector3.new(100, -0.5, 0), Vector3.new(64, 1, 64))
		Layout.views = { Down("roof", 0, 0, 7.5, 70), Down("open", 100, 0, 7.5, 70), Down("roof-again", 0, 0, 7.49, 70) }
		Layout.arms = {
			{ name = "specular", lighting = { EnvironmentSpecularScale = 1, ExposureCompensation = 2 } },
			{ name = "diffuse", lighting = { EnvironmentDiffuseScale = 1 } },
		}
	elseif Phase == "crease" then
		-- r-object's ao-depth crease: a white floor (top at 0) meeting a white wall (face at z = 1), a white unit
		-- cube a stud out, a black bar 0.5 off the wall and the floor, a white step 0.25 high
		local Options = { CastShadow = false }
		Span("Floor", Vector3.new(-8, -1, -8), Vector3.new(8, 0, 2), Options)
		Span("Wall", Vector3.new(-8, 0, 1), Vector3.new(8, 8, 2), Options)
		Span("Cube", Vector3.new(-1.75, 0, -1), Vector3.new(-0.75, 1, 0), Options)
		Span("Bar", Vector3.new(0.25, 0.5, 0), Vector3.new(0.75, 3.5, 0.5), { CastShadow = false, Color = Color3.new(0, 0, 0) })
		Span("Step", Vector3.new(1.25, 0, -2), Vector3.new(2.75, 0.25, -0.5), Options)
		local Target = Vector3.new(0, 0.9, -0.5)
		local Away = Vector3.new(0.3, 0.5, -1).Unit
		local Half = 8 * math.tan(math.rad(20))
		for _, Distance in { 3, 8, 20, 50, 100 } do
			table.insert(Layout.views, Look(`d{Distance}`, Target + Away * Distance, Target, 2 * math.deg(math.atan(Half / Distance))))
		end
		Layout.arms = { { name = "ambient", lighting = { Ambient = { 178, 178, 178 }, GlobalShadows = false } } }
	elseif Phase == "contacts" then
		local Options = { Color = Color3.fromRGB(200, 200, 200) }
		Box("Floor", Vector3.new(0, -0.5, 0), Vector3.new(60, 1, 60), Options)
		Box("Wall", Vector3.new(0, 4, 10.5), Vector3.new(30, 8, 1), Options)
		Box("Ball", Vector3.new(-8, 2, 0), Vector3.new(4, 4, 4), { Shape = Enum.PartType.Ball })
		Box("Cube", Vector3.new(0, 2, 0), Vector3.new(4, 4, 4))
		Box("Plate", Vector3.new(8, 3, 0), Vector3.new(6, 0.5, 6))
		Box("Pole", Vector3.new(0, 4, 6), Vector3.new(1, 8, 1))
		Layout.views = { Down("down", 0, 2, 30, 50), Look("side", Vector3.new(0, 10, -20), Vector3.new(0, 1, 3), 60) }
		local A, O = { 120, 120, 120 }, { 120, 120, 120 }
		for _, Style in { "Realistic", "Soft" } do
			table.insert(Layout.arms, { name = `ambient-{Style}`, style = Style, lighting = { Ambient = A } })
			table.insert(Layout.arms, { name = `outdoor-{Style}`, style = Style, lighting = { OutdoorAmbient = O } })
			table.insert(Layout.arms, { name = `sky-{Style}`, style = Style, lighting = { EnvironmentDiffuseScale = 1 } })
			table.insert(Layout.arms, {
				name = `day-{Style}`,
				style = Style,
				lighting = { Brightness = 2, Ambient = { 70, 70, 70 }, OutdoorAmbient = { 128, 128, 128 }, EnvironmentDiffuseScale = 1, EnvironmentSpecularScale = 1 },
			})
		end
	elseif Phase == "region" then
		-- where a client keeps the grid round Camera.Focus: a plate 3072 studs square (tiles 256 across), its top at 0, whose underside reads
		-- the closed layer below it wherever the grid is kept and the open sky past it (seen from 1,100 studs below), and
		-- 8-stud blocks every 64 studs along X and along Z on its top casting the grid's sun (seen from 1,100 above)
		local Options = { Color = Color3.fromRGB(200, 200, 200) }
		for I = -6, 5 do
			for K = -6, 5 do
				Span(`Plate{I}_{K}`, Vector3.new(256 * I, -1, 256 * K), Vector3.new(256 * I + 256, 0, 256 * K + 256), Options)
			end
		end
		for Step = -15, 15 do
			Span(`rx{Step}`, Vector3.new(64 * Step, 0, 0), Vector3.new(64 * Step + 8, 8, 8), Options)
			if Step ~= 0 then
				Span(`rz{Step}`, Vector3.new(0, 0, 64 * Step), Vector3.new(8, 8, 64 * Step + 8), Options)
			end
		end
		-- a ball and a cube 16 across floating 100 studs up inside the grid's square round the origin and past it
		for _, Spec in { { "In", -300 }, { "Out", 800 } } do
			Box(`Ball{Spec[1]}`, Vector3.new(Spec[2], 100, 300), Vector3.new(16, 16, 16), { Color = Options.Color, Shape = Enum.PartType.Ball })
			Box(`Cube{Spec[1]}`, Vector3.new(Spec[2], 100, -300), Vector3.new(16, 16, 16), Options)
		end
		Layout.views = {
			{ name = "under", eye = { 0, -1100, 0.05 }, target = { 0, 0, 0 }, fov = 86 },
			{ name = "top", eye = { 0, 1100, 0.05 }, target = { 0, 0, 0 }, fov = 86 },
		}
		Layout.arms = {
			{ name = "outdoor", lighting = { OutdoorAmbient = { 178, 178, 178 } } },
			{ name = "sun", lighting = { Brightness = 3 } },
			{ name = "sky", lighting = { EnvironmentDiffuseScale = 1 } },
			{ name = "specular", lighting = { EnvironmentSpecularScale = 1, ExposureCompensation = 2 } },
			{ name = "outdoor-nogs", lighting = { OutdoorAmbient = { 178, 178, 178 }, GlobalShadows = false } },
			{ name = "sky-nogs", lighting = { EnvironmentDiffuseScale = 1, GlobalShadows = false } },
		}
	elseif Phase == "sunpart" then
		-- the grid's sun round voxels filled in part, the sun 26 degrees up (ClockTime 16.2, latitude 38: shadows fall 1.96
		-- studs along +X and 0.57 along -Z per stud of height), on a 1-stud floor, every caster's bottom 8 studs up: row
		-- "a" plates 4 x 4 on one voxel's column 0.1 to 1.6 thick, a 4-stud block, and 0.2 plates higher in the layer;
		-- row "b" plates 0.2 thick, slabs 1 and blocks 4 thick 16 and 8 across; row "c" 4-stud blocks and a 0.2 plate off
		-- the voxels by 1 or 2 studs along X, Z or both. Seen from 900 studs up (past the shadow maps), the focus on the row
		local Options = { Color = Color3.fromRGB(200, 200, 200) }
		Span("Floor", Vector3.new(-32, -1, -32), Vector3.new(416, 0, 176), Options)
		local Rows = {
			a = { 0, { { 0, 4, 0.1 }, { 0, 4, 0.2 }, { 0, 4, 0.4 }, { 0, 4, 0.8 }, { 0, 4, 1.6 }, { 0, 4, 4 }, { 2, 4, 0.2 }, { 3.8, 4, 0.2 } } },
			b = { 64, { { 0, 16, 0.2 }, { 0, 16, 1 }, { 0, 16, 4 }, { 0, 8, 0.2 }, { 0, 8, 4 } } },
			c = { 128, { { 0, 4, 4, 0, 0 }, { 0, 4, 4, 2, 0 }, { 0, 4, 4, 0, 2 }, { 0, 4, 4, 2, 2 }, { 0, 4, 4, 1, 1 }, { 0, 4, 4, 1, 0 }, { 0, 4, 0.2, 2, 2 } } },
		}
		for Row, Spec in Rows do
			local Z = Spec[1]
			for Index, Caster in Spec[2] do
				local Lift, Side, Thick, OffX, OffZ = Caster[1], Caster[2], Caster[3], Caster[4] or 0, Caster[5] or 0
				local Min = Vector3.new(48 * (Index - 1) + OffX, 8 + Lift, Z + OffZ)
				Span(`{Row}{Index}`, Min, Min + Vector3.new(Side, Thick, Side), Options)
			end
			table.insert(Layout.views, { name = `row-{Row}`, eye = { 192, 900, Z + 8 - 0.05 }, target = { 192, 0, Z + 8 }, fov = 30 })
		end
		Layout.arms = { { name = "sun", lighting = { ClockTime = 16.2, GeographicLatitude = 38, Brightness = 2 } } }
	elseif Phase == "edge" then
		-- a white floor under a 48 x 4 x 48 roof 8 to 12 studs up, its edge at x 0, seen under the edge from outside:
		-- Ambient and OutdoorAmbient alone and together where the grid is partly open (how the client adds them), and the
		-- sky's diffuse light with Ambient
		Span("Floor", Vector3.new(-48, -1, -48), Vector3.new(96, 0, 48))
		Span("Roof", Vector3.new(0, 8, -24), Vector3.new(48, 12, 24))
		Layout.views = {
			Look("under", Vector3.new(-30, 6, -16), Vector3.new(16, 0, 4), 70),
			Down("open", -30, 0, 7.5, 70),
		}
		Layout.arms = {
			{ name = "oa", lighting = { OutdoorAmbient = { 178, 178, 178 } } },
			{ name = "a", lighting = { Ambient = { 100, 100, 100 } } },
			{ name = "a-oa", lighting = { Ambient = { 100, 100, 100 }, OutdoorAmbient = { 178, 178, 178 } } },
			{ name = "a60", lighting = { Ambient = { 60, 60, 60 } } },
			{ name = "a60-oa", lighting = { Ambient = { 60, 60, 60 }, OutdoorAmbient = { 178, 178, 178 } } },
			{ name = "sky", lighting = { EnvironmentDiffuseScale = 1 } },
			{ name = "a-sky", lighting = { Ambient = { 100, 100, 100 }, EnvironmentDiffuseScale = 1 } },
		}
	elseif Phase == "lean" then
		-- white floors 40 studs square 48 apart under what fills the grid in part, centred 10 studs up, seen straight down
		-- from under each (OutdoorAmbient alone) and the rows from 900 up (the sun alone, its shadows past the shadow maps):
		-- row 0 slabs 24 x 1 x 24 tilted about X, sheets 0.5 x 8 x 24 leaning off upright along X (seen from 5.5 up), Torso
		-- SpecialMeshes of three footprints; row 64 rows of upright sheets 0.5 thick (one in the middle of each column of voxels along Z)
		-- from 8 up to tops 9 to 14 studs up
		local Cases: { any } = {
			{ Name = "tilt10", Size = Vector3.new(24, 1, 24), Tilt = 10 },
			{ Name = "tilt20", Size = Vector3.new(24, 1, 24), Tilt = 20 },
			{ Name = "tilt30", Size = Vector3.new(24, 1, 24), Tilt = 30 },
			{ Name = "tilt45", Size = Vector3.new(24, 1, 24), Tilt = 45 },
			{ Name = "lean20", Size = Vector3.new(0.5, 8, 24), Lean = 20, Eye = 5.5 },
			{ Name = "lean40", Size = Vector3.new(0.5, 8, 24), Lean = 40, Eye = 5.5 },
			{ Name = "lean10", Size = Vector3.new(0.5, 8, 24), Lean = 10, Eye = 5.5 },
			{ Name = "torso", Size = Vector3.new(24, 4, 24), Mesh = "Torso" },
			{ Name = "torso-z12", Size = Vector3.new(24, 4, 12), Mesh = "Torso" },
			{ Name = "top9", Sheet = 9 },
			{ Name = "top10", Sheet = 10 },
			{ Name = "top11", Sheet = 11 },
			{ Name = "top12", Sheet = 12 },
			{ Name = "top13", Sheet = 13 },
			{ Name = "top14", Sheet = 14 },
			{ Name = "torso-x12", Size = Vector3.new(12, 4, 24), Mesh = "Torso" },
		}
		for Index, Case in Cases do
			local Column, Row = (Index - 1) % 9, if Index > 9 then 64 else 0
			local X = 48 * Column + 20
			table.insert(Layout.views, Down(Case.Name, X, Row, Case.Eye or 7.5, 90))
			Box(`Floor-{Case.Name}`, Vector3.new(X, -0.5, Row), Vector3.new(40, 1, 40))
			local At = Vector3.new(X, 10, Row)
			if Case.Mesh then
				local Part = Box(`Roof-{Case.Name}`, At, Case.Size)
				local Mesh = Instance.new("SpecialMesh")
				Mesh.MeshType = Enum.MeshType[Case.Mesh]
				Mesh.Parent = Part
			elseif Case.Size then
				Box(`Roof-{Case.Name}`, CFrame.new(At) * CFrame.Angles(math.rad(Case.Tilt or 0), 0, math.rad(Case.Lean or 0)), Case.Size)
			else
				for I = -3, 2 do
					Box(`Sheet-{Case.Name}-{I}`, Vector3.new(X + I * 4 + 2, (8 + Case.Sheet) / 2, Row), Vector3.new(0.5, Case.Sheet - 8, 24))
				end
			end
		end
		table.insert(Layout.views, { name = "row0", eye = { 212, 900, -0.05 }, target = { 212, 0, 0 }, fov = 30 })
		table.insert(Layout.views, { name = "row64", eye = { 212, 900, 63.95 }, target = { 212, 0, 64 }, fov = 30 })
		Layout.arms = {
			{ name = "outdoor", lighting = { OutdoorAmbient = { 178, 178, 178 } } },
			{ name = "sun", lighting = { ClockTime = 16.2, GeographicLatitude = 38, Brightness = 2 } },
		}
	elseif Phase == "slant" then
		-- white floors 40 studs square 48 apart under rows of six sheets 4 x 24 (one in the middle of each column of voxels
		-- along X) centred 10 studs up and leaning off upright about Z by -45 to 90 degrees (positive: the top towards -X and
		-- the sun; 0 is "lean"'s top12 row, 90 a closed roof of plates), 0.05 thick in row 0, 0.5 in row 64 and 2 in row 128;
		-- each floor seen straight down from under the row (OutdoorAmbient alone), each row from 900 up, 5 degrees off upright
		-- (the sun alone 50 degrees up along -X, past the shadow maps, and OutdoorAmbient alone)
		local Leans = { -45, -20, 0, 10, 20, 30, 45, 60, 75, 90 }
		for Row, Thick in { 0.05, 0.5, 2 } do
			for Column, Lean in Leans do
				local X, Z = 48 * (Column - 1) + 20, 64 * (Row - 1)
				local Name = `t{math.round(Thick * 100)}-{if Lean < 0 then "m" else ""}{math.abs(Lean)}`
				table.insert(Layout.views, Down(Name, X, Z, 7.5, 90))
				Box(`Floor-{Name}`, Vector3.new(X, -0.5, Z), Vector3.new(40, 1, 40))
				for I = -3, 2 do
					Box(`Sheet-{Name}-{I}`, CFrame.new(X + I * 4 + 2, 10, Z) * CFrame.Angles(0, 0, math.rad(Lean)), Vector3.new(Thick, 4, 24))
				end
			end
		end
		for _, Row in { 0, 64, 128 } do
			table.insert(Layout.views, { name = `row{Row}`, eye = { 236, 900, Row - 79 }, target = { 236, 0, Row }, fov = 30 })
		end
		Layout.arms = {
			{ name = "outdoor", lighting = { OutdoorAmbient = { 178, 178, 178 } } },
			{ name = "sun", lighting = { GeographicLatitude = 23.5, Brightness = 2 } },
		}
	elseif Phase == "depth" then
		-- closed boxes of Parts 2 thick, 48 x 48 inside, their floors' tops at 0 and their roofs' undersides 8 to 128
		-- studs up, 96 apart along X, each seen straight down from halfway up inside it (OutdoorAmbient and Ambient alone and
		-- together, the sky's light): how much of the sky reaches a floor far below a closed roof
		local Options = { Color = Color3.fromRGB(200, 200, 200) }
		for Index, Height in { 8, 16, 32, 64, 128 } do
			local X = 96 * (Index - 1)
			Span(`Floor{Height}`, Vector3.new(X - 26, -2, -26), Vector3.new(X + 26, 0, 26), Options)
			Span(`Roof{Height}`, Vector3.new(X - 26, Height, -26), Vector3.new(X + 26, Height + 2, 26), Options)
			Span(`WallA{Height}`, Vector3.new(X - 26, 0, -26), Vector3.new(X - 24, Height, 26), Options)
			Span(`WallB{Height}`, Vector3.new(X + 24, 0, -26), Vector3.new(X + 26, Height, 26), Options)
			Span(`WallC{Height}`, Vector3.new(X - 24, 0, -26), Vector3.new(X + 24, Height, -24), Options)
			Span(`WallD{Height}`, Vector3.new(X - 24, 0, 24), Vector3.new(X + 24, Height, 26), Options)
			table.insert(Layout.views, Down(`box{Height}`, X, 0, Height / 2, 100))
		end
		Layout.arms = {
			{ name = "oa", lighting = { OutdoorAmbient = { 178, 178, 178 } } },
			{ name = "a", lighting = { Ambient = { 60, 60, 60 } } },
			{ name = "a-oa", lighting = { Ambient = { 60, 60, 60 }, OutdoorAmbient = { 178, 178, 178 } } },
			{ name = "sky", lighting = { EnvironmentDiffuseScale = 1 } },
		}
	elseif Phase == "roof" then
		for _, Case in { { "block", -100 }, { "quad", 100 } } do
			local Name, X = Case[1], Case[2]
			Box(`Floor-{Name}`, Vector3.new(X, -0.5, 0), Vector3.new(120, 1, 120))
			if Name == "block" then
				Box(`Roof-{Name}`, Vector3.new(X, 16.5, 0), Vector3.new(48, 1, 48))
			else
				Quad(`Roof-{Name}`, Vector3.new(X, 16.5, 0), 48)
			end
			table.insert(Layout.views, Down(`{Name}-under`, X, 0, 15, 90))
			table.insert(Layout.views, Look(`{Name}-side`, Vector3.new(X + 60, 40, -60), Vector3.new(X + 10, 0, 0), 60))
		end
		-- a plate 24 x 0.5 x 24 under a roof 24 x 1 x 12 six studs over its -Z half, near and from 700 studs (past every
		-- level's shadow maps)
		Box("Plate-edge", Vector3.new(0, 0, 200), Vector3.new(24, 0.5, 24))
		Box("Roof-edge", Vector3.new(0, 6, 194), Vector3.new(24, 1, 12))
		local Edge = Vector3.new(0, 0, 200)
		local Away = Vector3.new(0.35, 1, 0.5).Unit
		table.insert(Layout.views, Look("edge-near", Edge + Away * 45, Edge, 40))
		table.insert(Layout.views, Look("edge-far", Edge + Away * 700, Edge, 2.6))
		Layout.arms = {
			{ name = "sun", lighting = { Brightness = 3 } },
			{ name = "outdoor", lighting = { OutdoorAmbient = { 128, 128, 128 } } },
		}
	end
	Root.Parent = workspace
	return Layout
end

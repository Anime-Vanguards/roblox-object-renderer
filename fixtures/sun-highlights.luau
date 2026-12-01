-- The sun's highlight at its worst: views filled with plates that each mirror the sun into the camera, a few degrees
-- off, so that the picture is the direct specular's lobe and little else.
--
--   surfaces  plates wearing SurfaceAppearances of EditableImages: every roughness, black to white, dielectrics, half
--             metals and metals, some with a normal map of one direction (undone by the plate's own turn)
--   parts     SmoothPlastic Parts, black to white and coloured, with Decals and Textures on some
--   spheres   balls seen from 15 to 150 degrees off the sun: SmoothPlastic, Plastic and Metal Parts black, grey and
--             white, black Marble, Ice and Wood, and SurfaceAppearance balls (black dielectrics and white metals) of
--             roughness 51 to 230 and without a RoughnessMap beside 127 and 128; arms "sun" (the sun alone at
--             Brightness 1), "metal" (EnvironmentSpecularScale 1) and "sky" (the sky's reflection alone)
--
-- Context.Seed (1 by default) picks the plates; Context.Control "off" turns every plate 35 to 60 degrees out of its
-- mirror direction instead: the same plates lit by the sun's diffuse light and the lobe's far tail. Returns the views
-- and the arms: "sun" (the sun alone, Brightness 0.5, where the smoother lobes' middles still show their level),
-- "metal" (with EnvironmentSpecularScale 1: metals shine as metals, and the default sky's reflection comes with them)
-- and "bright" (the sun alone at Brightness 3, the rough lobes' tails).
--
-- Measured in a Roblox client (0.747) at 1644 x 1116 and graphics quality 21.
return function(Context)
	local AssetService = game:GetService("AssetService")
	local Phase = Context and Context.Phase or "surfaces"
	local Off = Context and Context.Control == "off"
	local Draw = Random.new(Context and Context.Seed or 1)
	local Root = Instance.new("Model")
	Root.Name = "SunHighlights"

	-- the sun at ClockTime 14.5, GeographicLatitude 0, as Lighting:GetSunDirection() has it
	local Sun = Vector3.new(-0.5582764, 0.7275595, -0.3987287).Unit
	local Centre = Vector3.new(0, 600, 0)

	-- one EditableImage a colour, and one EditableMesh for every plate: a client makes only so many
	local Images = {}
	local function Flat(Red, Green, Blue)
		local Name = `{Red} {Green} {Blue}`
		if Images[Name] then
			return Images[Name]
		end
		local Image = AssetService:CreateEditableImage({ Size = Vector2.new(16, 16) })
		local Pixels = buffer.create(16 * 16 * 4)
		for Index = 0, 255 do
			buffer.writeu8(Pixels, Index * 4, Red)
			buffer.writeu8(Pixels, Index * 4 + 1, Green)
			buffer.writeu8(Pixels, Index * 4 + 2, Blue)
			buffer.writeu8(Pixels, Index * 4 + 3, 255)
		end
		Image:WritePixelsBuffer(Vector2.zero, Vector2.new(16, 16), Pixels)
		Images[Name] = Content.fromObject(Image)
		return Images[Name]
	end

	local QuadPart
	local function Quad()
		if QuadPart then
			return QuadPart:Clone()
		end
		local Mesh = AssetService:CreateEditableMesh()
		local V = { Mesh:AddVertex(Vector3.new(-0.5, -0.5, 0)), Mesh:AddVertex(Vector3.new(0.5, -0.5, 0)), Mesh:AddVertex(Vector3.new(0.5, 0.5, 0)), Mesh:AddVertex(Vector3.new(-0.5, 0.5, 0)) }
		local N = Mesh:AddNormal(Vector3.new(0, 0, 1))
		local UV = { Mesh:AddUV(Vector2.new(0, 1)), Mesh:AddUV(Vector2.new(1, 1)), Mesh:AddUV(Vector2.new(1, 0)), Mesh:AddUV(Vector2.new(0, 0)) }
		for _, T in { { 1, 2, 3 }, { 1, 3, 4 } } do
			local Face = Mesh:AddTriangle(V[T[1]], V[T[2]], V[T[3]])
			Mesh:SetFaceNormals(Face, { N, N, N })
			Mesh:SetFaceUVs(Face, { UV[T[1]], UV[T[2]], UV[T[3]] })
		end
		QuadPart = AssetService:CreateMeshPartAsync(Content.fromObject(Mesh))
		return QuadPart:Clone()
	end

	if Phase == "spheres" then
		-- balls of diameter 8, a grid for each view: Parts of three materials and SurfaceAppearance balls (one
		-- EditableMesh, 48 segments round and 24 from pole to pole, a normal per vertex), several of them without a
		-- RoughnessMap beside ones of 127 and 128
		local BallPart
		local function SurfaceBall()
			if BallPart then
				return BallPart:Clone()
			end
			local Mesh = AssetService:CreateEditableMesh()
			local SEGMENTS, RINGS = 48, 24
			local Ids = {}
			for Ring = 0, RINGS do
				local Theta = math.pi * Ring / RINGS
				for Segment = 0, SEGMENTS do
					local Phi = 2 * math.pi * Segment / SEGMENTS
					local Direction = Vector3.new(math.sin(Theta) * math.cos(Phi), math.cos(Theta), math.sin(Theta) * math.sin(Phi))
					Ids[Ring * (SEGMENTS + 1) + Segment] = { Mesh:AddVertex(Direction * 0.5), Mesh:AddNormal(Direction), Mesh:AddUV(Vector2.new(Segment / SEGMENTS, Ring / RINGS)) }
				end
			end
			local function Triangle(A, B, C)
				local Face = Mesh:AddTriangle(A[1], B[1], C[1])
				Mesh:SetFaceNormals(Face, { A[2], B[2], C[2] })
				Mesh:SetFaceUVs(Face, { A[3], B[3], C[3] })
			end
			for Ring = 0, RINGS - 1 do
				for Segment = 0, SEGMENTS - 1 do
					local A = Ids[Ring * (SEGMENTS + 1) + Segment]
					local B = Ids[Ring * (SEGMENTS + 1) + Segment + 1]
					local C = Ids[(Ring + 1) * (SEGMENTS + 1) + Segment]
					local D = Ids[(Ring + 1) * (SEGMENTS + 1) + Segment + 1]
					if Ring > 0 then
						Triangle(A, B, C)
					end
					if Ring < RINGS - 1 then
						Triangle(B, D, C)
					end
				end
			end
			BallPart = AssetService:CreateMeshPartAsync(Content.fromObject(Mesh))
			return BallPart:Clone()
		end

		-- the balls by row, top to bottom: {kind, a Part's material and colour or an appearance's colour, metalness
		-- and roughness (false: no RoughnessMap)}
		local ROWS = {
			{ { "part", "SmoothPlastic", 0 }, { "part", "SmoothPlastic", 128 }, { "part", "SmoothPlastic", 255 }, { "part", "Plastic", 0 }, { "part", "Plastic", 128 }, { "part", "Plastic", 255 } },
			{ { "part", "Metal", 0 }, { "part", "Metal", 128 }, { "part", "Metal", 255 }, { "part", "Marble", 0 }, { "part", "Ice", 0 }, { "part", "Wood", 0 } },
			{ { "sa", 0, 0, false }, { "sa", 0, 0, 127 }, { "sa", 0, 0, 128 }, { "sa", 0, 0, 51 }, { "sa", 0, 0, 153 }, { "sa", 0, 0, 230 } },
			{ { "sa", 255, 255, false }, { "sa", 255, 255, 127 }, { "sa", 255, 255, 128 }, { "sa", 255, 255, 51 }, { "sa", 255, 255, 153 }, { "sa", 128, 0, false } },
		}
		local Made = {}
		local function Ball(Look)
			local Key = table.concat({ tostring(Look[1]), tostring(Look[2]), tostring(Look[3]), tostring(Look[4]) }, " ")
			if not Made[Key] then
				local Part
				if Look[1] == "part" then
					Part = Instance.new("Part")
					Part.Shape = Enum.PartType.Ball
					Part.TopSurface = Enum.SurfaceType.Smooth
					Part.BottomSurface = Enum.SurfaceType.Smooth
					Part.Material = (Enum.Material :: any)[Look[2]]
					Part.Color = Color3.fromRGB(Look[3], Look[3], Look[3])
				else
					Part = SurfaceBall()
					Part.Material = Enum.Material.SmoothPlastic
					local Maps: any = { ColorMap = Flat(Look[2], Look[2], Look[2]), MetalnessMap = Flat(Look[3], Look[3], Look[3]) }
					if Look[4] then
						Maps.RoughnessMap = Flat(Look[4], Look[4], Look[4])
					end
					AssetService:CreateSurfaceAppearanceAsync(Maps).Parent = Part
				end
				Part.Name = Key
				Part.Anchored = true
				Part.CanCollide = false
				Part.CastShadow = false
				Part.Size = Vector3.new(8, 8, 8)
				Made[Key] = Part
			end
			return Made[Key]:Clone()
		end

		local Layout = {
			root = Root,
			views = {},
			arms = {
				{ name = "sun", lighting = {} },
				{ name = "metal", lighting = { EnvironmentSpecularScale = 1 } },
				{ name = "sky", lighting = { Brightness = 0, EnvironmentSpecularScale = 1 } },
			},
			base = { Brightness = 1, ExposureCompensation = 0, Ambient = { 0, 0, 0 }, OutdoorAmbient = { 0, 0, 0 }, EnvironmentDiffuseScale = 0, EnvironmentSpecularScale = 0, GlobalShadows = false, ClockTime = 14.5, GeographicLatitude = 0, FogColor = { 0, 0, 0 } },
		}
		-- a grid for each view, 1500 studs from the next, its camera `Angle` degrees from the sun and 90 studs off
		local Side = Sun:Cross(Vector3.yAxis).Unit
		for Order, Angle in { 15, 50, 85, 120, 150 } do
			local At = Centre + Vector3.new(0, 0, 1500 * Order)
			local Towards = (Sun * math.cos(math.rad(Angle)) + Side * math.sin(math.rad(Angle))).Unit
			local Right = (-Towards):Cross(Vector3.yAxis).Unit
			local Up = Right:Cross(-Towards)
			for Row, Looks in ROWS do
				for Column, Look in Looks do
					local Part = Ball(Look)
					Part.Name = `{Part.Name} a{Angle}`
					Part.CFrame = CFrame.new(At + Right * ((Column - 3.5) * 13) + Up * ((2.5 - Row) * 13))
					Part.Parent = Root
				end
			end
			table.insert(Layout.views, { name = `a{Angle}`, eye = At + Towards * 90, target = At, fov = 40 })
		end
		Root.Parent = workspace
		return Layout
	end

	-- the plates' looks: {roughness, colour, metalness, normal map's x} of 255
	local LOOKS = {}
	if Phase == "surfaces" then
		for _, Rough in { 10, 35, 60, 85, 115, 150, 190, 240 } do
			for _, Look in { { 0, 0 }, { 128, 0 }, { 255, 0 }, { 188, 255 }, { 255, 128 } } do
				table.insert(LOOKS, { Rough, Look[1], Look[2] })
			end
			table.insert(LOOKS, { Rough, 64, 0, if Rough % 2 == 0 then 160 else 100 })
		end
	else
		for _, Colour in { 0, 40, 90, 140, 200, 255 } do
			table.insert(LOOKS, Color3.fromRGB(Colour, Colour, Colour))
		end
		table.insert(LOOKS, Color3.fromRGB(200, 60, 40))
		table.insert(LOOKS, Color3.fromRGB(30, 90, 160))
	end
	local Made = {}
	local function Plate(Index)
		local Look = LOOKS[Index]
		if not Made[Index] then
			local Part
			if Phase == "surfaces" then
				Part = Quad()
				local Maps: any = { ColorMap = Flat(Look[2], Look[2], Look[2]), MetalnessMap = Flat(Look[3], Look[3], Look[3]), RoughnessMap = Flat(Look[1], Look[1], Look[1]) }
				if Look[4] then
					local X = Look[4] / 255 * 2 - 1
					Maps.NormalMap = Flat(Look[4], 128, math.round((math.sqrt(1 - X * X) + 1) / 2 * 255))
				end
				AssetService:CreateSurfaceAppearanceAsync(Maps).Parent = Part
			else
				Part = Instance.new("Part")
				Part.TopSurface = Enum.SurfaceType.Smooth
				Part.BottomSurface = Enum.SurfaceType.Smooth
				Part.Color = Look
				if Index % 4 == 3 then
					local Image = Instance.new(if Index % 8 == 3 then "Decal" else "Texture") :: any
					Image.TextureContent = Flat(150, 110, 90)
					Image.Face = Enum.NormalId.Back
					Image.Parent = Part
				end
			end
			Part.Anchored = true
			Part.CanCollide = false
			Part.CastShadow = false
			Part.Material = Enum.Material.SmoothPlastic
			Made[Index] = Part
		end
		return Made[Index]:Clone()
	end

	local Layout = {
		root = Root,
		views = {},
		arms = {
			{ name = "sun", lighting = {} },
			{ name = "metal", lighting = { EnvironmentSpecularScale = 1 } },
			{ name = "bright", lighting = { Brightness = 3 } },
		},
		base = { Brightness = 0.5, ExposureCompensation = 0, Ambient = { 0, 0, 0 }, OutdoorAmbient = { 0, 0, 0 }, EnvironmentDiffuseScale = 0, EnvironmentSpecularScale = 0, GlobalShadows = false, ClockTime = 14.5, GeographicLatitude = 0, FogColor = { 0, 0, 0 } },
	}

	-- a wall of plates for each view, 1500 studs from the next, the camera `Angle` degrees from the sun
	local function Wall(Name, Order, Angle, Distance, Columns, Rows, Fov)
		local At = Centre + Vector3.new(0, 0, 1500 * Order)
		local Side = Sun:Cross(Vector3.yAxis).Unit
		local Towards = (Sun * math.cos(math.rad(Angle)) + Side * math.sin(math.rad(Angle))).Unit
		local Eye = At + Towards * Distance
		local Right = (-Towards):Cross(Vector3.yAxis).Unit
		local Up = Right:Cross(-Towards)
		local Cell = 2 * Distance * math.tan(math.rad(Fov / 2)) / Rows
		for Row = 1, Rows do
			for Column = 1, Columns do
				local Place = At + Right * ((Column - (Columns + 1) / 2) * Cell) + Up * ((Row - (Rows + 1) / 2) * Cell)
				local Index = Draw:NextInteger(1, #LOOKS)
				local Look = LOOKS[Index]
				local View = (Eye - Place).Unit
				local Half = (View + Sun).Unit
				local Rough = if Phase == "surfaces" then Look[1] / 255 else 0.4
				local Width = (0.089 + 0.911 * Rough) ^ 2
				local Turn = if Off then math.rad(Draw:NextNumber(35, 60)) else math.min(math.atan(Width * Draw:NextNumber(0, 1.3)), math.rad(40))
				local Axis = CFrame.fromAxisAngle(Half, Draw:NextNumber(0, 2 * math.pi)) * Half:Cross(Vector3.new(0.3, 1, 0.2)).Unit
				local Normal = CFrame.fromAxisAngle(Axis, Turn) * Half
				if Normal:Dot(View) < 0.2 or Normal:Dot(Sun) < 0.05 then
					Normal = Half
				end
				local X = Up:Cross(Normal).Unit
				local CF = CFrame.fromMatrix(Place, X, Normal:Cross(X), Normal)
				if Phase == "surfaces" and Look[4] then
					-- the normal map leans the plate towards its X: lean it back as far
					CF *= CFrame.Angles(0, -math.asin(Look[4] / 255 * 2 - 1), 0)
				end
				local Part = Plate(Index)
				Part.Size = if Phase == "surfaces" then Vector3.new(Cell * 0.97, Cell * 0.97, 0.001) else Vector3.new(Cell * 0.97, Cell * 0.97, Cell * 0.1)
				Part.CFrame = CF
				Part.Parent = Root
			end
		end
		table.insert(Layout.views, { name = Name, eye = Eye, target = At, fov = Fov })
	end
	Wall("with", 0, 12, 24, 33, 22, 40)
	Wall("across", 1, 60, 24, 33, 22, 40)
	Wall("wide", 2, 95, 12, 33, 22, 60)
	Wall("against", 3, 130, 24, 33, 22, 40)
	Wall("far", 4, 70, 220, 33, 22, 40)
	Wall("large", 5, 45, 24, 9, 6, 40)

	Root.Parent = workspace
	return Layout
end

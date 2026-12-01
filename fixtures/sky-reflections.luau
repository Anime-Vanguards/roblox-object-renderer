-- Sky reflections and normal maps whose blue is not the unit z (notes/render.md "Sky specular", "Normal maps").
--
--   spheres   balls of one EditableMesh wearing SurfaceAppearances of EditableImages: white metals, white dielectrics
--             and grey metals at nine roughnesses, a row each, for the sky specular alone under any sky
--   normal-z  quads whose EditableImage normal map is (x, 128, blue) with blue swept from 255 to 0 for three x, in two
--             rows turned half a turn from each other, lit by the sun 45 degrees off their face along +u (the top row)
--             and -u (the bottom row)
--
-- Returns the views (name, eye, target, fov) and the arms (name, Lighting) the group was measured with. Measured in a
-- Roblox client (0.747) at 1644 x 1116 and graphics quality 21.
return function(Context)
	local AssetService = game:GetService("AssetService")
	local Group = Context and Context.Group or "spheres"
	local Root = Instance.new("Model")
	Root.Name = "SkyReflections"

	-- one EditableImage a colour, one EditableMesh a shape, cloned: a client makes only so many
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

	local Shapes = {}
	local function Shape(Name, Build)
		if not Shapes[Name] then
			local Mesh = AssetService:CreateEditableMesh()
			Build(Mesh)
			Shapes[Name] = AssetService:CreateMeshPartAsync(Content.fromObject(Mesh))
		end
		return Shapes[Name]:Clone()
	end

	-- a ball of diameter 1: 48 segments round, 24 from pole to pole, a normal per vertex
	local function Ball(Mesh)
		local SEGMENTS, RINGS = 48, 24
		local Ids = {}
		for Ring = 0, RINGS do
			local Theta = math.pi * Ring / RINGS
			for Segment = 0, SEGMENTS do
				local Phi = 2 * math.pi * Segment / SEGMENTS
				local Direction = Vector3.new(math.sin(Theta) * math.cos(Phi), math.cos(Theta), math.sin(Theta) * math.sin(Phi))
				Ids[Ring * (SEGMENTS + 1) + Segment] = {
					Mesh:AddVertex(Direction * 0.5),
					Mesh:AddNormal(Direction),
					Mesh:AddUV(Vector2.new(Segment / SEGMENTS, Ring / RINGS)),
				}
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
	end

	-- a 1 x 1 quad facing +Z, u along +X and the image's top up
	local function Quad(Mesh)
		local V = { Mesh:AddVertex(Vector3.new(-0.5, -0.5, 0)), Mesh:AddVertex(Vector3.new(0.5, -0.5, 0)), Mesh:AddVertex(Vector3.new(0.5, 0.5, 0)), Mesh:AddVertex(Vector3.new(-0.5, 0.5, 0)) }
		local N = Mesh:AddNormal(Vector3.new(0, 0, 1))
		local UV = { Mesh:AddUV(Vector2.new(0, 1)), Mesh:AddUV(Vector2.new(1, 1)), Mesh:AddUV(Vector2.new(1, 0)), Mesh:AddUV(Vector2.new(0, 0)) }
		for _, T in { { 1, 2, 3 }, { 1, 3, 4 } } do
			local Face = Mesh:AddTriangle(V[T[1]], V[T[2]], V[T[3]])
			Mesh:SetFaceNormals(Face, { N, N, N })
			Mesh:SetFaceUVs(Face, { UV[T[1]], UV[T[2]], UV[T[3]] })
		end
	end

	local function Place(Part, CF, Size)
		Part.Anchored = true
		Part.CanCollide = false
		Part.CastShadow = false
		Part.Material = Enum.Material.SmoothPlastic
		Part.Size = Size
		Part.CFrame = CF
		Part.Parent = Root
		return Part
	end

	-- the sun at ClockTime 14.5, GeographicLatitude 0, as Lighting:GetSunDirection() has it
	local Sun = Vector3.new(-0.5582764, 0.7275595, -0.3987287).Unit
	local Layout = { root = Root, views = {}, arms = {} }

	if Group == "spheres" then
		-- the sky specular alone (a Sky per arm, set by the job: its own faces or the built-in ones)
		Layout.arms = { { name = "sky", lighting = { Brightness = 0, Ambient = { 0, 0, 0 }, OutdoorAmbient = { 0, 0, 0 }, EnvironmentDiffuseScale = 0, EnvironmentSpecularScale = 1, GlobalShadows = false, ClockTime = 14.5, GeographicLatitude = 0, ExposureCompensation = 0 } } }
		local Centre = Vector3.new(0, 300, 0)
		local ROUGHNESS = { 0, 13, 26, 51, 77, 115, 153, 204, 255 }
		local ROWS = { { name = "metal", colour = 255, metalness = 255 }, { name = "dielectric", colour = 255, metalness = 0 }, { name = "grey", colour = 128, metalness = 255 } }
		for RowIndex, Row in ROWS do
			for Column, Rough in ROUGHNESS do
				local Part = Shape("ball", Ball)
				AssetService:CreateSurfaceAppearanceAsync({
					ColorMap = Flat(Row.colour, Row.colour, Row.colour),
					MetalnessMap = Flat(Row.metalness, Row.metalness, Row.metalness),
					RoughnessMap = Flat(Rough, Rough, Rough),
				}).Parent = Part
				Part.Name = `{Row.name}-{Rough}`
				local At = Centre + Vector3.new((Column - 5) * 10, (2 - RowIndex) * 10, 0)
				Place(Part, CFrame.new(At), Vector3.new(8, 8, 8))
			end
		end
		-- the whole grid from 150 studs (the horizon), and the smooth metals large from 40 studs
		table.insert(Layout.views, { name = "far", eye = Centre + Vector3.new(0, 0, 150), target = Centre, fov = 30 })
		table.insert(Layout.views, { name = "near", eye = Centre + Vector3.new(-25, 10, 40), target = Centre + Vector3.new(-25, 10, 0), fov = 30 })
	elseif Group == "normal-z" then
		-- the sun alone, rough dielectrics (the diffuse light shows the normal)
		Layout.arms = { { name = "sun", lighting = { Brightness = 1, Ambient = { 0, 0, 0 }, OutdoorAmbient = { 0, 0, 0 }, EnvironmentDiffuseScale = 0, EnvironmentSpecularScale = 0, GlobalShadows = false, ClockTime = 14.5, GeographicLatitude = 0, ExposureCompensation = 0 } } }
		-- the wall's face F and the quads' u axis U, 45 degrees either side of the sun
		local Across = Sun:Cross(Vector3.yAxis).Unit
		local Perpendicular = Across:Cross(Sun).Unit
		local Face = (Sun + Perpendicular).Unit
		local U = (Sun - Perpendicular).Unit
		local Centre = Vector3.new(400, 300, 0)
		local BLUES = { 255, 240, 220, 200, 180, 160, 140, 128, 110, 64, 0 }
		local XS = { 200, 128, 60 }
		local Cell = 5
		for XIndex, X in XS do
			for Turn = 0, 1 do
				for Column, Blue in BLUES do
					local Part = Shape("quad", Quad)
					AssetService:CreateSurfaceAppearanceAsync({
						ColorMap = Flat(200, 200, 200),
						MetalnessMap = Flat(0, 0, 0),
						RoughnessMap = Flat(255, 255, 255),
						NormalMap = Flat(X, 128, Blue),
					}).Parent = Part
					Part.Name = `x{X}-b{Blue}-{if Turn == 0 then "plus" else "minus"}`
					local Axis = if Turn == 0 then U else -U
					local Row = (XIndex - 1) * 2 + Turn
					local At = Centre + U * ((Column - 6) * Cell) - Face:Cross(U).Unit * ((Row - 2.5) * Cell)
					Place(Part, CFrame.fromMatrix(At, Axis, Face:Cross(Axis), Face), Vector3.new(4, 4, 0.05))
				end
			end
		end
		table.insert(Layout.views, { name = "wall", eye = Centre + Face * 90, target = Centre, fov = 40 })
	else
		error(`sky-reflections: no group {Group}`)
	end
	Root.Parent = workspace
	return Layout
end

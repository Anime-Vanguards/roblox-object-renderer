-- Which way a Decal's, a Texture's and a SurfaceGui's image runs on each face of a part, measured in a Roblox client
-- (0.747, graphics quality 21; docs/materials.md "Decals and Textures"). Every image is Context.Quad, a square in four
-- colours (red top left, green top right, blue bottom left, yellow bottom right), so a view shows where the image's
-- right and down go; Context.Arrow is an image with a direction of its own (the install's ArrowCursor.png).
--
-- d-<Face>: a 6-stud dark block per face (Enum.NormalId order) with a Decal on that face, seen head-on from 10 studs.
-- r-<Face>: one block turned about all three axes with Decals on its Top, Front and Bottom, each seen head-on.
-- t-<Face>: 9 x 7 plates with a Texture on Top, Bottom and Front, StudsPerTile 3 x 2 and OffsetStuds 0.5 x 0.25.
-- g-<Face>: 6-stud plates with a SurfaceGui (four frames in the image's colours) on Top, Front and Bottom.
-- b-Top, b-Bottom, w-Top: a Ball's Top and Bottom Decals and a Wedge's Top Decal, seen head-on.
-- issue: an 8 x 1 x 8 plate at (0, 400, 0) with Context.Arrow as its Top Decal, seen from (0, 410.5, -6) towards
-- (0, 400.5, 0) at field of view 70; issue-q: the same plate 60 studs along -Z with Context.Quad.
--
-- r-object render fixtures/decal-faces.luau --context '{"Quad": ..., "Arrow": ...}' --camera ... (R_OBJECT_R_ENGINE: the engine
-- emulator's checkout). Returns { Views = { { Tag, Eye, Target, Up, Fov, Arm } }, Arms = { [name] = Lighting values },
-- Cases = { [Tag] = { Kind, Face, CFrame (the part's components) } } }.
local ARMS = {
	flat = { Ambient = { 0.7, 0.7, 0.7 }, OutdoorAmbient = { 0, 0, 0 }, Brightness = 0, EnvironmentDiffuseScale = 0, EnvironmentSpecularScale = 0, ClockTime = 14.5, GeographicLatitude = 0, GlobalShadows = false, ShadowSoftness = 0.2 },
}
local FACES = { "Right", "Top", "Back", "Left", "Bottom", "Front" }
local COLOURS = { Color3.fromRGB(255, 0, 0), Color3.fromRGB(0, 255, 0), Color3.fromRGB(0, 0, 255), Color3.fromRGB(255, 255, 0) }

return function(Context)
	Context = Context or {}
	local QUAD = Context.Quad or ""
	local ARROW = Context.Arrow or "rbxasset://textures/ArrowCursor.png"
	local Root = Instance.new("Model")
	Root.Name = "DecalFaces"
	local Views, Cases = {}, {}
	local function View(Tag: string, Eye: Vector3, Target: Vector3, Up: Vector3, Fov: number)
		table.insert(Views, { Tag = Tag, Eye = { Eye.X, Eye.Y, Eye.Z }, Target = { Target.X, Target.Y, Target.Z }, Up = { Up.X, Up.Y, Up.Z }, Fov = Fov, Arm = "flat" })
	end
	local function Block(Name: string, CF: CFrame, Size: Vector3, Shape: Enum.PartType?): Part
		local Part = Instance.new("Part")
		Part.Name = Name
		Part.Anchored = true
		Part.CastShadow = false
		Part.Material = Enum.Material.SmoothPlastic
		Part.Color = Color3.fromRGB(40, 40, 40)
		Part.TopSurface = Enum.SurfaceType.Smooth
		Part.BottomSurface = Enum.SurfaceType.Smooth
		if Shape then
			Part.Shape = Shape
		end
		Part.Size = Size
		Part.CFrame = CF
		Part.Parent = Root
		return Part
	end
	local function Decal(Part: BasePart, Face: string, Image: string)
		local Item = Instance.new("Decal")
		Item.Name = Face
		Item.Face = Enum.NormalId[Face]
		Item.Texture = Image
		Item.Parent = Part
	end
	-- the face's outward normal and an up for the view, in world space
	local function Axes(Part: BasePart, Face: string): (Vector3, Vector3)
		local Normal = Part.CFrame:VectorToWorldSpace(Vector3.FromNormalId(Enum.NormalId[Face]))
		local Up = if Face == "Top" or Face == "Bottom" then Part.CFrame.LookVector else Part.CFrame.UpVector
		return Normal, Up
	end
	local function HeadOn(Tag: string, Kind: string, Part: BasePart, Face: string, Distance: number)
		local Normal, Up = Axes(Part, Face)
		local Half = math.abs(Vector3.FromNormalId(Enum.NormalId[Face]):Dot(Part.Size)) / 2
		local Center = Part.Position + Normal * Half
		View(Tag, Center + Normal * Distance, Center, Up, 50)
		Cases[Tag] = { Kind = Kind, Face = Face, CFrame = { Part.CFrame:GetComponents() } }
	end

	-- a Decal on each face of its own block
	for Index, Face in FACES do
		local Part = Block(`d-{Face}`, CFrame.new(100 + (Index - 1) * 40, 400, 100), Vector3.new(6, 6, 6))
		Decal(Part, Face, QUAD)
		HeadOn(`d-{Face}`, "decal", Part, Face, 10)
	end

	-- a turned block
	local Turned = Block("r", CFrame.new(100, 400, 200) * CFrame.fromEulerAnglesYXZ(math.rad(35), math.rad(120), math.rad(20)), Vector3.new(6, 6, 6))
	for _, Face in { "Top", "Front", "Bottom" } do
		Decal(Turned, Face, QUAD)
		HeadOn(`r-{Face}`, "decal", Turned, Face, 10)
	end

	-- Textures tiling 3 x 2 studs from an offset
	for Index, Face in { "Top", "Bottom", "Front" } do
		local Size = if Face == "Front" then Vector3.new(9, 7, 1) else Vector3.new(9, 1, 7)
		local Part = Block(`t-{Face}`, CFrame.new(100 + (Index - 1) * 40, 400, 300), Size)
		local Item = Instance.new("Texture")
		Item.Name = Face
		Item.Face = Enum.NormalId[Face]
		Item.Texture = QUAD
		Item.StudsPerTileU = 3
		Item.StudsPerTileV = 2
		Item.OffsetStudsU = 0.5
		Item.OffsetStudsV = 0.25
		Item.Parent = Part
		HeadOn(`t-{Face}`, "texture", Part, Face, 12)
	end

	-- SurfaceGuis of four frames
	for Index, Face in { "Top", "Front", "Bottom" } do
		local Size = if Face == "Front" then Vector3.new(6, 6, 1) else Vector3.new(6, 1, 6)
		local Part = Block(`g-{Face}`, CFrame.new(100 + (Index - 1) * 40, 400, 400), Size)
		local Gui = Instance.new("SurfaceGui")
		Gui.Face = Enum.NormalId[Face]
		Gui.SizingMode = Enum.SurfaceGuiSizingMode.FixedSize
		Gui.CanvasSize = Vector2.new(200, 200)
		Gui.LightInfluence = 0
		Gui.Parent = Part
		for Quarter, Colour in COLOURS do
			local Frame = Instance.new("Frame")
			Frame.BorderSizePixel = 0
			Frame.BackgroundColor3 = Colour
			Frame.Position = UDim2.fromScale(((Quarter - 1) % 2) * 0.5, (Quarter > 2 and 0.5 or 0))
			Frame.Size = UDim2.fromScale(0.5, 0.5)
			Frame.Parent = Gui
		end
		HeadOn(`g-{Face}`, "gui", Part, Face, 10)
	end

	-- a Ball's Top and Bottom Decals and a Wedge's Top Decal
	local Ball = Block("b-Top", CFrame.new(100, 400, 500), Vector3.new(6, 6, 6), Enum.PartType.Ball)
	Decal(Ball, "Top", QUAD)
	HeadOn("b-Top", "decal", Ball, "Top", 10)
	local Under = Block("b-Bottom", CFrame.new(180, 400, 500), Vector3.new(6, 6, 6), Enum.PartType.Ball)
	Decal(Under, "Bottom", QUAD)
	HeadOn("b-Bottom", "decal", Under, "Bottom", 10)
	local Wedge = Block("w-Top", CFrame.new(140, 400, 500), Vector3.new(6, 6, 6), Enum.PartType.Wedge)
	Decal(Wedge, "Top", QUAD)
	HeadOn("w-Top", "decal", Wedge, "Top", 10)

	-- the report's scene, and the same plate with the quadrants
	for _, Case in { { "issue", ARROW, 0 }, { "issue-q", QUAD, -60 } } do
		local Plate = Block(Case[1], CFrame.new(0, 400, Case[3]), Vector3.new(8, 1, 8))
		Decal(Plate, "Top", Case[2])
		View(Case[1], Vector3.new(0, 410.5, Case[3] - 6), Vector3.new(0, 400.5, Case[3]), Vector3.yAxis, 70)
		Cases[Case[1]] = { Kind = "decal", Face = "Top", CFrame = { Plate.CFrame:GetComponents() } }
	end

	Root.Parent = workspace
	return { Views = Views, Arms = ARMS, Cases = Cases }
end

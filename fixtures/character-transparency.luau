-- Transparent character parts beyond their texture alpha (notes/render.md "Texture alpha on characters"): Highlights on
-- parts of a Humanoid's model from Transparency 0 to 1 (the HumanoidRootPart itself too), ambient occlusion cast and
-- taken by a character part just past 0, a MeshPart's FileMesh vertex alpha under a SurfaceAppearance and its shadow
-- on material-pack MeshParts, an alpha-0 EditableMesh of Glass, and texture alpha in ViewportFrames, alone and on
-- characters.
--
-- Context: W0, T128 and T255 (16 x 16 images of one texel: white at alpha 0, tan (204, 153, 102) at 128 and 255),
-- VertexAlpha (a 4 x 4 stud quad facing +Z, centred, in four cells whose vertices are white at alpha 255 (top left),
-- 128 (top right), 64 (bottom left) and 0 (bottom right)), Quad (the install's quad mesh, 1024 units square in XY from
-- its origin, facing +Z) and Head (the install's classic head mesh); Phase "world" (default) or "viewport". Rows whose
-- content is missing are left out.
--
-- "world":
--   "hl" (x 0, flat light): rows of red cards 3 studs square before a green wall, at Transparency 0, 0.01, 0.015, 0.1,
--   0.5, 0.6, 0.7, 0.74, 0.75, 0.76, 0.8, 0.9, 0.95, 0.99, 0.999 and 1, under a Highlight filled blue (`hl-`), outlined
--   in magenta (`ol-`) or none (`pl-`). Kinds: pa a Part alone; cp a Part "Card" in an R15 character; cm a quad MeshPart
--   "Card" in one; ch its Head of the head mesh; ac an Accessory's Handle (quad) on one; r6 a Part in an R6 character;
--   own a Part in a character holding its own Highlight; rt the character's HumanoidRootPart itself; gl a Glass Part in
--   a character; tx / txa a quad MeshPart under W0 in a character / alone; aot a character's Part under an AlwaysOnTop
--   Highlight; half a character's Part under a fill at FillTransparency 0.5.
--   "ao" (x 300, ambient alone): black bars 0.25 studs before a white wall (casting) and white cards with a small
--   opaque black bar 0.25 studs before them (taking), alone and in a character, at Transparency 0 to 0.5.
--   "va" (x -300, flat light): the vertex-alpha quad untextured, under T255, under SurfaceAppearances (EditableImage
--   ColorMaps) in Overlay, Transparency (tan at 255 and 128) and TintMask, alone and in a character, at Transparency 0,
--   0.005, 0.01, 0.015, 0.02, 0.3 and 0.5.
--   "vs" (x -600, sun): the vertex-alpha quad facing up 3 studs over a floor in Plastic, Brick, Slate and WoodPlanks
--   and under SurfaceAppearances in Transparency and Overlay, at Transparency 0, 0.005, 0.02, 0.3, 0.5 and 0.7, an
--   opaque block and nothing for reference: each cell's shadow.
--   "gz" (x 900, sun and sky light): EditableMesh quads of Glass whose vertices are at alpha 0 and 255, one of
--   SmoothPlastic at alpha 0, and a Glass Part, against the sky, in a world of coloured walls.
-- "viewport": a ScreenGui over the whole screen holding four ViewportFrames (green, before a magenta wall in the world)
--   of cards under W0, T128 and T255 and of other cases, at Transparency 0, 0.005, 0.01, 0.015, 0.02 and 0.5. Kinds:
--   mp a quad MeshPart alone; sm a Part showing the quad as a SpecialMesh alone; cq a character's Head (the quad mesh);
--   cc a quad MeshPart "Card" in a character; ac an Accessory's Handle on one; wm a character's card in a WorldModel;
--   then untextured red cards alone and in a character, the vertex-alpha quad alone and in a character, and
--   SurfaceAppearances in Transparency under W0 alone and in a character.
--
-- Measured in a Roblox client (0.747, quality level 21, LightingStyle Realistic, Technology Future) against r-object's
-- render of the same with each view's Lighting: r-object render fixtures/character-transparency.luau --context '{"W0": ...}'
-- --size 1644x1116 --no-service --camera ... (R_OBJECT_R_ENGINE: the engine emulator's checkout; R_OBJECT_ROBLOX_CONTENT: the
-- content the client read). Returns { Views = { { Tag, Eye, Target, Fov, Arm } }, Arms = { [name] = Lighting values },
-- Cases = { { name, kind, x, y, z, w?, h? } } }: where to read each case (a point; for outlines the card's middle and
-- size).
local ARMS = {
	flat = { Ambient = { 0.7, 0.7, 0.7 }, OutdoorAmbient = { 0, 0, 0 }, Brightness = 0, EnvironmentDiffuseScale = 0, EnvironmentSpecularScale = 0, ClockTime = 14.5, GeographicLatitude = 0, GlobalShadows = false, ShadowSoftness = 0.2 },
	ao = { Ambient = { 0.7, 0.7, 0.7 }, OutdoorAmbient = { 0, 0, 0 }, Brightness = 0, EnvironmentDiffuseScale = 0, EnvironmentSpecularScale = 0, ClockTime = 14.5, GeographicLatitude = 0, GlobalShadows = true, ShadowSoftness = 0.2 },
	sun = { Ambient = { 0.3, 0.3, 0.3 }, OutdoorAmbient = { 0, 0, 0 }, Brightness = 2, EnvironmentDiffuseScale = 0, EnvironmentSpecularScale = 0, ClockTime = 16.2, GeographicLatitude = 38, GlobalShadows = true, ShadowSoftness = 0.2 },
	env = { Ambient = { 0.2, 0.2, 0.2 }, OutdoorAmbient = { 0.2, 0.2, 0.2 }, Brightness = 2, EnvironmentDiffuseScale = 1, EnvironmentSpecularScale = 1, ClockTime = 14.5, GeographicLatitude = 0, GlobalShadows = true, ShadowSoftness = 0.2 },
}
local HL_SEE = { 0, 0.01, 0.015, 0.1, 0.5, 0.6, 0.7, 0.74, 0.75, 0.76, 0.8, 0.9, 0.95, 0.99, 0.999, 1 }
local AO_SEE = { { "pa", 0 }, { "pa", 0.005 }, { "pa", 0.01 }, { "pa", 0.015 }, { "cp", 0 }, { "cp", 0.00001 }, { "cp", 0.005 }, { "cp", 0.01 }, { "cp", 0.5 } }
local VA_SEE = { 0, 0.005, 0.01, 0.015, 0.02, 0.3, 0.5 }
local VS_SEE = { 0, 0.005, 0.02, 0.3, 0.5, 0.7 }
local VP_SEE = { 0, 0.00001, 0.001, 0.005, 0.01, 0.015, 0.02, 0.5 }
-- the vertex-alpha quad's cells (alpha 255, 128, 64, 0) in its own XY
local CELLS = { { "a255", -1, 1 }, { "a128", 1, 1 }, { "a64", -1, -1 }, { "a0", 1, -1 } }

return function(Context)
	Context = Context or {}
	local AssetService = game:GetService("AssetService")
	local Root = Instance.new("Model")
	Root.Name = "CharacterTransparency"
	local Views, Cases = {}, {}
	local function View(Tag, Eye, Target, Fov, Arm)
		table.insert(Views, { Tag = Tag, Eye = { Eye.X, Eye.Y, Eye.Z }, Target = { Target.X, Target.Y, Target.Z }, Fov = Fov, Arm = Arm })
	end
	local function Entry(Name, Kind, Point, Size)
		table.insert(Cases, { name = Name, kind = Kind, x = Point.X, y = Point.Y, z = Point.Z, w = Size and Size.X, h = Size and Size.Y })
	end

	local RED = Color3.fromRGB(220, 40, 40)
	local QUAD = Context.Quad or "rbxasset://avatar/compositing/CompositQuad.mesh"
	local HEAD = Context.Head or "rbxasset://avatar/heads/head.mesh"
	local TEXTURES = { W0 = Context.W0, T128 = Context.T128, T255 = Context.T255 }

	-- EditableImages of one texel (8 x 8)
	local Images = {}
	local function Editable(Key)
		if Images[Key] then
			return Images[Key]
		end
		local Texel = if Key == "W0" then { 255, 255, 255, 0 } elseif Key == "T128" then { 204, 153, 102, 128 } else { 204, 153, 102, 255 }
		local Pixels = buffer.create(8 * 8 * 4)
		for Index = 0, 63 do
			for Channel = 0, 3 do
				buffer.writeu8(Pixels, Index * 4 + Channel, Texel[Channel + 1])
			end
		end
		local Image = AssetService:CreateEditableImage({ Size = Vector2.new(8, 8) })
		Image:WritePixelsBuffer(Vector2.zero, Image.Size, Pixels)
		Images[Key] = Image
		return Image
	end

	-- a Humanoid's model: a Humanoid of `RigType` without a name tag, its HumanoidRootPart (invisible) and a plain Head,
	-- both far out of every view
	local function Character(Position, RigType)
		local Model = Instance.new("Model")
		local Humanoid = Instance.new("Humanoid")
		Humanoid.RigType = RigType or Enum.HumanoidRigType.R15
		Humanoid.DisplayDistanceType = Enum.HumanoidDisplayDistanceType.None
		Humanoid.HealthDisplayType = Enum.HumanoidHealthDisplayType.AlwaysOff
		Humanoid.RequiresNeck = false
		Humanoid.Parent = Model
		local Hrp = Instance.new("Part")
		Hrp.Name = "HumanoidRootPart"
		Hrp.Anchored = true
		Hrp.CanCollide = false
		Hrp.Transparency = 1
		Hrp.Size = Vector3.new(2, 2, 1)
		Hrp.CFrame = CFrame.new(Position + Vector3.new(1000, 0, -10))
		Hrp.Parent = Model
		Model.PrimaryPart = Hrp
		return Model
	end
	local function Block(Size, At)
		local Part = Instance.new("Part")
		Part.Anchored = true
		Part.Size = Size
		Part.CFrame = At
		Part.TopSurface = Enum.SurfaceType.Smooth
		Part.BottomSurface = Enum.SurfaceType.Smooth
		return Part
	end
	-- a quad MeshPart `Side` studs square facing `Facing` (+Z by default) centred at `Position`, the head mesh `Side`
	-- studs across (its face towards +Z), a Part showing the quad as a SpecialMesh, or the vertex-alpha quad
	local function Mesh(Shape, Position, Side, Facing)
		local Placement = CFrame.new(Position) * (Facing or CFrame.identity)
		if Shape == "special" then
			local Part = Block(Vector3.new(Side, Side, 0.2), Placement)
			local Special = Instance.new("SpecialMesh")
			Special.MeshType = Enum.MeshType.FileMesh
			Special.MeshId = QUAD
			Special.Scale = Vector3.new(Side / 1024, Side / 1024, Side / 1024)
			Special.Offset = Vector3.new(-Side / 2, -Side / 2, 0)
			Special.Parent = Part
			return Part
		end
		local Uri = if Shape == "head" then HEAD elseif Shape == "va" then Context.VertexAlpha else QUAD
		local Part = AssetService:CreateMeshPartAsync(Content.fromUri(Uri))
		if Shape == "head" then
			Part.Size = Vector3.new(Side, Side, Side)
			Part.CFrame = Placement * CFrame.Angles(0, math.pi, 0)
		elseif Shape == "va" then
			Part.Size = Vector3.new(Side, Side, 0.001)
			Part.CFrame = Placement
		else
			-- the quad mesh lies from its origin, as the part's does
			Part.Size = Vector3.new(Side, Side, 0.001)
			Part.CFrame = Placement * CFrame.new(-Side / 2, -Side / 2, 0)
		end
		Part.Anchored = true
		return Part
	end
	-- one case: the part that shows it, placed in its kind's model under `Parent`. Kinds: see the header
	local function Make(Kind, Position, Parent, Side, Facing)
		local InCharacter = not (Kind == "pa" or Kind == "txa" or Kind == "mp" or Kind == "sm" or Kind == "va")
		local Model = if InCharacter then Character(Position, if Kind == "r6" then Enum.HumanoidRigType.R6 else Enum.HumanoidRigType.R15) else Instance.new("Model")
		Model.Parent = Parent
		if InCharacter and Kind ~= "ch" and Kind ~= "cq" then
			local Head = Mesh("head", Position + Vector3.new(1000, 0, -20), 2)
			Head.Name = "Head"
			Head.Parent = Model
		end
		local Part
		if Kind == "rt" then
			Part = Model.HumanoidRootPart
			Part.Size = Vector3.new(Side, Side, 1)
			Part.CFrame = CFrame.new(Position)
			return Part, Model
		elseif Kind == "ch" then
			Part = Mesh("head", Position, Side)
		elseif Kind == "sm" then
			Part = Mesh("special", Position, Side, Facing)
		elseif Kind == "va" or Kind == "vac" then
			Part = Mesh("va", Position, Side, Facing)
		elseif Kind == "cm" or Kind == "tx" or Kind == "txa" or Kind == "cq" or Kind == "cc" or Kind == "ac" or Kind == "wm" or Kind == "mp" then
			Part = Mesh("quad", Position, Side, Facing)
		else
			Part = Block(Vector3.new(Side, Side, 1), CFrame.new(Position) * (Facing or CFrame.identity))
		end
		if Kind == "ac" then
			local Accessory = Instance.new("Accessory")
			Accessory.Parent = Model
			Part.Name = "Handle"
			Part.Parent = Accessory
		else
			Part.Name = if Kind == "ch" or Kind == "cq" then "Head" else "Card"
			Part.Parent = Model
		end
		return Part, Model
	end
	local function Surface(Part, Mode, Key)
		local Appearance = AssetService:CreateSurfaceAppearanceAsync({ ColorMap = Content.fromObject(Editable(Key)) })
		Appearance.AlphaMode = Enum.AlphaMode[Mode]
		Appearance.Parent = Part
	end
	local function Texture(Part, Key)
		if Part:IsA("MeshPart") then
			Part.TextureID = TEXTURES[Key]
		else
			Part:FindFirstChildOfClass("SpecialMesh").TextureId = TEXTURES[Key]
		end
	end
	local function Wall(Name, Color, Size, At, Parent)
		local Part = Block(Size, At)
		Part.Name = Name
		Part.Material = Enum.Material.SmoothPlastic
		Part.Color = Color
		Part.Parent = Parent
		return Part
	end

	if Context.Phase == "viewport" then
		-- the world behind the GUI: a magenta wall before the camera at (0, 1000, 0) looking along -Z
		local World = Instance.new("Model")
		World.Name = "world"
		World.Parent = Root
		Wall("Back", Color3.new(1, 0, 1), Vector3.new(400, 400, 1), CFrame.new(0, 1000, -40), World)
		View("vp", Vector3.new(0, 1000, 0), Vector3.new(0, 1000, -40), 70, "flat")
		local Gui = Instance.new("ScreenGui")
		Gui.Name = "Viewports"
		Gui.IgnoreGuiInset = true
		Gui.ResetOnSpawn = false
		local Frames = {
			{ "W0", { { "mp", "W0" }, { "sm", "W0" }, { "cq", "W0" }, { "cc", "W0" }, { "ac", "W0" }, { "wm", "W0" } } },
			{ "T128", { { "mp", "T128" }, { "sm", "T128" }, { "cq", "T128" }, { "cc", "T128" }, { "ac", "T128" }, { "wm", "T128" } } },
			{ "T255", { { "mp", "T255" }, { "sm", "T255" }, { "cq", "T255" }, { "cc", "T255" }, { "ac", "T255" }, { "wm", "T255" } } },
			{ "misc", { { "pa", "plain" }, { "cp", "plain" }, { "va", "plain" }, { "vac", "plain" }, { "mp", "saW0" }, { "cc", "saW0" } } },
		}
		for Index, Spec in Frames do
			local Frame = Instance.new("ViewportFrame")
			Frame.Name = Spec[1]
			Frame.Position = UDim2.fromOffset(12 + (Index - 1) * 408, 300)
			Frame.Size = UDim2.fromOffset(396, 396)
			Frame.BackgroundColor3 = Color3.fromRGB(0, 150, 0)
			Frame.BackgroundTransparency = 0
			Frame.BorderSizePixel = 0
			Frame.Ambient = Color3.fromRGB(180, 180, 180)
			Frame.LightColor = Color3.new(0, 0, 0)
			Frame.Parent = Gui
			local Camera = Instance.new("Camera")
			Camera.FieldOfView = 2 * math.deg(math.atan(17 / 40))
			Camera.CFrame = CFrame.lookAt(Vector3.new(0, 0, 40), Vector3.zero)
			Camera.Parent = Frame
			Frame.CurrentCamera = Camera
			local Holder = Instance.new("WorldModel")
			Holder.Parent = Frame
			for Row, Case in Spec[2] do
				local Kind, Key = Case[1], Case[2]
				local Skip = (Key ~= "plain" and Key ~= "saW0" and not TEXTURES[Key]) or ((Kind == "va" or Kind == "vac") and not Context.VertexAlpha)
				for Column, Transparency in if Skip then {} else VP_SEE do
					local Position = Vector3.new((Column - 4.5) * 4, (3.5 - Row) * 4, 0)
					local Part = Make(Kind, Position, if Kind == "wm" then Holder else Frame, 3)
					if Key == "plain" then
						Part.Color = RED
					elseif Key == "saW0" then
						Surface(Part, "Transparency", "W0")
					else
						Texture(Part, Key)
					end
					Part.Color = RED
					Part.Transparency = Transparency
					-- where the frame shows the card's middle, as a fraction of the frame; cells of the vertex-alpha quad
					if Kind == "va" or Kind == "vac" then
						for _, Cell in CELLS do
							local At = Position + Vector3.new(Cell[2], Cell[3], 0) * 0.75
							Entry(`vp-{Spec[1]}-{Kind}-{Key}-t{Transparency}-{Cell[1]}`, "frame", Vector3.new(Index, 0.5 + At.X / 34, 0.5 - At.Y / 34))
						end
					else
						Entry(`vp-{Spec[1]}-{Kind}-{Key}-t{Transparency}`, "frame", Vector3.new(Index, 0.5 + Position.X / 34, 0.5 - Position.Y / 34))
					end
				end
			end
		end
		Root.Parent = workspace
		Gui.Parent = game:GetService("Players").LocalPlayer:WaitForChild("PlayerGui")
		return { Views = Views, Arms = ARMS, Cases = Cases, Gui = Gui }
	end

	-- "gz" first: the alpha-0 Glass before the camera has seen the other groups (its views at the end)
	View("gz0", Vector3.new(900, 30, 40), Vector3.new(900, 30, 0), 50, "env")

	-- "hl": Highlights on cards before a green wall
	local Hl = Instance.new("Model")
	Hl.Name = "hl"
	Hl.Parent = Root
	local HL_ROWS = {
		{ "hl", "pa" }, { "hl", "cp" }, { "hl", "cm" }, { "hl", "ch" }, { "hl", "ac" }, { "hl", "r6" }, { "hl", "own" }, { "hl", "rt" }, { "hl", "gl" },
		{ "hl", "tx" }, { "hl", "txa" }, { "hl", "aot" }, { "hl", "half" }, { "ol", "cp" }, { "ol", "pa" }, { "pl", "cp" }, { "pl", "pa" }, { "hl", "gla" },
	}
	local function Highlight(Parent, Mode, Kind)
		local Item = Instance.new("Highlight")
		if Mode == "ol" then
			Item.FillTransparency = 1
			Item.OutlineTransparency = 0
			Item.OutlineColor = Color3.new(1, 0, 1)
		else
			Item.FillColor = Color3.new(0, 0, 1)
			Item.FillTransparency = if Kind == "half" then 0.5 else 0
			Item.OutlineTransparency = 1
		end
		Item.DepthMode = if Kind == "aot" then Enum.HighlightDepthMode.AlwaysOnTop else Enum.HighlightDepthMode.Occluded
		Item.Parent = Parent
		return Item
	end
	local Y = 0
	for RowIndex, Spec in HL_ROWS do
		local Mode, Kind = Spec[1], Spec[2]
		Y -= 4
		local Name = `{Mode}-{Kind}`
		local Parent = Instance.new("Model")
		Parent.Name = Name
		Parent.Parent = Hl
		if Mode ~= "pl" and Kind ~= "own" then
			Highlight(Parent, Mode, Kind)
		end
		local Skip = (Kind == "tx" or Kind == "txa") and not TEXTURES.W0
		for Column, Transparency in if Skip then {} else HL_SEE do
			local Position = Vector3.new((Column - 8.5) * 4, Y, 0)
			local Part, Model = Make(if Kind == "own" or Kind == "gl" or Kind == "aot" or Kind == "half" then "cp" elseif Kind == "gla" then "pa" else Kind, Position, Parent, 3)
			Part.Color = RED
			Part.Material = if Kind == "gl" or Kind == "gla" then Enum.Material.Glass else Enum.Material.Plastic
			if Kind == "tx" or Kind == "txa" then
				Texture(Part, "W0")
			end
			if Kind == "own" then
				Highlight(Model, Mode, Kind)
			end
			Part.Transparency = Transparency
			local At = Position + Vector3.new(0, 0, if Kind == "ch" then 1.5 else 0)
			if Mode == "ol" then
				Entry(`{Name}-t{Transparency}`, "outline", At, Vector3.new(3, 3, 0))
			else
				Entry(`{Name}-t{Transparency}`, Kind, At)
			end
		end
		if RowIndex % 9 == 0 or RowIndex == #HL_ROWS then
			local First = (math.ceil(RowIndex / 9) - 1) * 9 + 1
			local Middle = -(First + RowIndex) / 2 * 4
			View(`hl{#Views + 1}`, Vector3.new(0, Middle, 100), Vector3.new(0, Middle, 0), 26, "flat")
		end
	end
	Wall("Wall", Color3.fromRGB(40, 150, 40), Vector3.new(80, -Y + 20, 1), CFrame.new(0, Y / 2, -6), Hl)

	-- "ao": a white wall at z -1 (its face at -0.5); casters before it (y 4), takers below (y -4)
	local Ao = Instance.new("Model")
	Ao.Name = "ao"
	Ao.Parent = Root
	Wall("Wall", Color3.new(1, 1, 1), Vector3.new(60, 30, 1), CFrame.new(300, 0, -1), Ao)
	for Column, Case in AO_SEE do
		local Kind, Transparency = Case[1], Case[2]
		local X = 300 + (Column - 5) * 3.5
		local Name = `{Kind}-t{Transparency}`
		-- a black bar 1.5 x 5 x 1, its back 0.25 studs before the wall
		local Bar = Make(Kind, Vector3.new(X, 4, 0.25), Ao, 1)
		Bar.Size = Vector3.new(1.5, 5, 1)
		Bar.CFrame = CFrame.new(X, 4, 0.25)
		Bar.Color = Color3.new(0, 0, 0)
		Bar.Material = Enum.Material.SmoothPlastic
		Bar.Transparency = Transparency
		for _, Off in { 0.1, 0.2, 0.35, 0.6, 1 } do
			Entry(`ao-cast-{Name}-d{Off}`, "ao", Vector3.new(X + 0.75 + Off, 4, -0.5))
		end
		Entry(`ao-cast-{Name}-far`, "ao", Vector3.new(X + 1.4, 9, -0.5))
		-- a white card 2.5 x 5 x 1 (face at z 1) with an opaque black bar 0.5 x 3 x 0.5 0.25 studs before its face
		local Card = Make(Kind, Vector3.new(X, -4, 0.5), Ao, 1)
		Card.Size = Vector3.new(2.5, 5, 1)
		Card.CFrame = CFrame.new(X, -4, 0.5)
		Card.Color = Color3.new(1, 1, 1)
		Card.Material = Enum.Material.SmoothPlastic
		Card.Transparency = Transparency
		local Stick = Block(Vector3.new(0.5, 3, 0.5), CFrame.new(X - 0.5, -4, 1.5))
		Stick.Color = Color3.new(0, 0, 0)
		Stick.Material = Enum.Material.SmoothPlastic
		Stick.Parent = Ao
		for _, Off in { 0.1, 0.2, 0.35, 0.6 } do
			Entry(`ao-take-{Name}-d{Off}`, "ao", Vector3.new(X - 0.25 + Off, -4, 1))
		end
		Entry(`ao-take-{Name}-far`, "ao", Vector3.new(X + 0.75, -6, 1))
	end
	View("ao", Vector3.new(300, 0, 35), Vector3.new(300, 0, 0), 40, "ao")

	-- "va": the vertex-alpha quad before a green wall
	if Context.VertexAlpha then
		local Va = Instance.new("Model")
		Va.Name = "va"
		Va.Parent = Root
		local VA_ROWS = {
			{ "va", "plain" }, { "va", "T255" }, { "va", "saOverlay" }, { "va", "saTransparency" }, { "va", "saTransparency128" }, { "va", "saTintMask" },
			{ "vac", "plain" }, { "vac", "saTransparency" }, { "vac", "T255" },
		}
		local Top = 0
		for RowIndex, Spec in VA_ROWS do
			local Kind, Key = Spec[1], Spec[2]
			local RowY = Top - RowIndex * 5
			for Column, Transparency in if Key == "T255" and not TEXTURES.T255 then {} else VA_SEE do
				local Position = Vector3.new(-300 + (Column - 4) * 5, RowY, 0)
				local Part = Make(Kind, Position, Va, 4)
				Part.Color = RED
				if Key == "T255" then
					Texture(Part, "T255")
				elseif Key == "saOverlay" then
					Surface(Part, "Overlay", "T255")
				elseif Key == "saTransparency" then
					Surface(Part, "Transparency", "T255")
				elseif Key == "saTransparency128" then
					Surface(Part, "Transparency", "T128")
				elseif Key == "saTintMask" then
					Surface(Part, "TintMask", "T255")
				end
				Part.Transparency = Transparency
				for _, Cell in CELLS do
					Entry(`va-{Kind}-{Key}-t{Transparency}-{Cell[1]}`, "va", Position + Vector3.new(Cell[2], Cell[3], 0))
				end
			end
		end
		Wall("Wall", Color3.fromRGB(40, 150, 40), Vector3.new(60, 60, 1), CFrame.new(-300, -25, -6), Va)
		View("va1", Vector3.new(-300, -12.5, 100), Vector3.new(-300, -12.5, 0), 22, "flat")
		View("va2", Vector3.new(-300, -37.5, 100), Vector3.new(-300, -37.5, 0), 22, "flat")

		-- "vs": the vertex-alpha quad facing up over a floor under the sun; shadows fall along -Lighting:GetSunDirection()
		-- at ClockTime 16.2 and latitude 38
		local Sun = Vector3.new(-0.862626, 0.439530, 0.250380)
		local Vs = Instance.new("Model")
		Vs.Name = "vs"
		Vs.Parent = Root
		local Floor = Block(Vector3.new(200, 1, 200), CFrame.new(-580, -0.5, 60))
		Floor.Name = "Floor"
		Floor.Material = Enum.Material.SmoothPlastic
		Floor.Color = Color3.fromRGB(200, 200, 200)
		Floor.Parent = Vs
		local VS_ROWS = { { "none" }, { "block" }, { "Plastic" }, { "Brick" }, { "Slate" }, { "WoodPlanks" }, { "Plastic", "Transparency" }, { "Plastic", "Overlay" } }
		local Up = CFrame.Angles(-math.pi / 2, 0, 0)
		for RowIndex, Spec in VS_ROWS do
			local Z = (RowIndex - 1) * 12
			for Column, Transparency in VS_SEE do
				local Position = Vector3.new(-600 + (Column - 1) * 12, 3, Z)
				local Name = `vs-{Spec[1]}{if Spec[2] then `-sa{Spec[2]}` else ""}-t{Transparency}`
				if Spec[1] == "block" then
					local Part = Block(Vector3.new(4, 0.2, 4), CFrame.new(Position))
					Part.Material = Enum.Material.SmoothPlastic
					Part.Parent = Vs
				elseif Spec[1] ~= "none" then
					local Part = Make("va", Position, Vs, 4, Up)
					Part.Material = Enum.Material[Spec[1]]
					Part.Color = Color3.fromRGB(220, 40, 40)
					if Spec[2] then
						Surface(Part, Spec[2], "T255")
					end
					Part.Transparency = Transparency
				end
				-- the quad's local (x, y, 0) lies at (x, 0, -y) once turned up
				for _, Cell in CELLS do
					local At = Position + Vector3.new(Cell[2], 0, -Cell[3])
					local Shade = At - Sun * (At.Y / Sun.Y)
					Entry(`{Name}-{Cell[1]}`, "shadow", Shade)
				end
				local Middle = Position - Sun * (Position.Y / Sun.Y)
				Entry(`{Name}-lit`, "lit", Middle - Vector3.new(0, 0, 5))
			end
			if RowIndex % 3 == 0 or RowIndex == #VS_ROWS then
				local First = (math.ceil(RowIndex / 3) - 1) * 3
				local Middle = Vector3.new(-600 + 30 - 5, 0, (First + (RowIndex - 1)) / 2 * 12 - 3)
				View(`vs{#Views + 1}`, Middle + Vector3.new(0, 60, 22), Middle, 50, "sun")
			end
		end
	end

	-- "gz": EditableMesh quads against the sky, coloured walls round about (red left, blue right, yellow below,
	-- magenta behind the camera)
	local Gz = Instance.new("Model")
	Gz.Name = "gz"
	Gz.Parent = Root
	local function EditableQuad(Alpha)
		local Editable = AssetService:CreateEditableMesh({})
		local Color = Editable:AddColor(Color3.new(1, 1, 1), Alpha)
		local Corners = {
			Editable:AddVertex(Vector3.new(-3, -3, 0)),
			Editable:AddVertex(Vector3.new(3, -3, 0)),
			Editable:AddVertex(Vector3.new(3, 3, 0)),
			Editable:AddVertex(Vector3.new(-3, 3, 0)),
		}
		for _, Face in { Editable:AddTriangle(Corners[1], Corners[2], Corners[3]), Editable:AddTriangle(Corners[1], Corners[3], Corners[4]) } do
			Editable:SetFaceColors(Face, { Color, Color, Color })
		end
		local Part = AssetService:CreateMeshPartAsync(Content.fromObject(Editable))
		Part.Anchored = true
		return Part
	end
	local GZ = { { "glass-a0", Enum.Material.Glass, 0 }, { "glass-a1", Enum.Material.Glass, 1 }, { "smooth-a0", Enum.Material.SmoothPlastic, 0 }, { "glass-part", Enum.Material.Glass } }
	for Column, Spec in GZ do
		local Position = Vector3.new(900 + (Column - 2.5) * 8, 30, 0)
		local Part = if Spec[3] then EditableQuad(Spec[3]) else Block(Vector3.new(6, 6, 0.2), CFrame.new(Position))
		Part.CFrame = CFrame.new(Position)
		Part.Material = Spec[2]
		Part.Color = Color3.fromRGB(200, 200, 200)
		Part.Parent = Gz
		Entry(`gz-{Spec[1]}`, "gz", Position)
		Entry(`gz-{Spec[1]}-up`, "gz", Position + Vector3.new(0, 2, 0))
	end
	Wall("Left", Color3.new(1, 0, 0), Vector3.new(2, 120, 200), CFrame.new(900 - 60, 30, 20), Gz)
	Wall("Right", Color3.new(0, 0, 1), Vector3.new(2, 120, 200), CFrame.new(900 + 60, 30, 20), Gz)
	Wall("Under", Color3.new(1, 1, 0), Vector3.new(120, 2, 200), CFrame.new(900, -5, 20), Gz)
	Wall("Behind", Color3.new(1, 0, 1), Vector3.new(120, 120, 2), CFrame.new(900, 30, 80), Gz)
	View("gz", Vector3.new(900, 30, 40), Vector3.new(900, 30, 0), 50, "env")

	Root.Parent = workspace
	return { Views = Views, Arms = ARMS, Cases = Cases }
end

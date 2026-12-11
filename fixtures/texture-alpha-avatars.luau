-- A part's own texture alpha on characters (notes/render.md "Texture alpha on characters"): what alpha 0 and partial
-- alpha in a MeshPart's TextureID / TextureContent (and a SpecialMesh's TextureId) show at Transparency 0 to 0.5 on parts
-- alone, on a character's Head, limb and other parts and on an Accessory's Handle, in three materials and two colours,
-- against a SurfaceAppearance's AlphaModes; their sun shadows; and Highlights on untextured parts.
--
-- Textures come in `Context` (URIs; rows whose texture is missing are left out), 16 x 16 images of one texel each:
-- W0 (white at alpha 0), K0 (black at alpha 0), T0, T16, T128 and T255 (tan (204, 153, 102) at that alpha), and E
-- (256 x 256, white at alpha 0 left of its middle, tan at alpha 255 right of it). Meshes: Quad (the install's quad
-- mesh, 1024 units square in XY from its origin, facing +Z) and Head (the install's classic head mesh). Context.Rig,
-- a character model to clone (a client's R15 rig; its Head becomes a MeshPart of the head mesh), fills the rows of
-- its Head; without it they stay empty.
--
-- "flat" (x 0): cards face +Z in rows of nine Transparencies (0, 0.00001, 0.001, 0.005, 0.01, 0.015, 0.02, 0.1, 0.5),
-- 5 studs apart, before a green wall, seen from +Z under flat light. Each row is one kind of part and one texture:
--   mp: a MeshPart of the quad mesh, alone; hd: a MeshPart "Head" of the head mesh in a Model;
--   ch: a character's Head (a Model with an R15 Humanoid, its HumanoidRootPart and the Head of the head mesh);
--   cq: the same with the quad mesh as the Head; cs: with a Part showing the quad as a SpecialMesh as the Head;
--   r6: an R6 character's Head of the head mesh; ut: an R15 character's UpperTorso (the quad mesh);
--   cc: a quad MeshPart "Card" in an R15 character; cn: the same in a Model inside the character;
--   ac: an Accessory's Handle (the quad mesh) on an R15 character; as: an Accessory's Handle in a Model without a
--   Humanoid; rg: Context.Rig's Head (scaled 3 times).
-- then rows of untextured parts under a Highlight filled blue (hl-) and without (pl-), E read across its edge, of
-- materials and colours, of TextureContent instead of TextureID, and of SurfaceAppearances whose ColorMap is an
-- EditableImage of white at alpha 0 or tan at alpha 128.
-- "sun" (x -600): the quad kinds' cards (mp, cq, ut, ac) under W0 and T255 facing up 3 studs over a floor under the
-- sun at Transparency 0, 0.00001, 0.005 and 0.5, an opaque block and nothing for reference.
--
-- Measured in a Roblox client (0.747, quality level 21, LightingStyle Realistic, Technology Future) against r-object's
-- render of the same with each view's Lighting: r-object render fixtures/texture-alpha-avatars.luau --context '{"W0":
-- ...}' --size 1644x1116 --no-service --camera ... (R_OBJECT_R_ENGINE: the engine emulator's checkout; R_OBJECT_ROBLOX_CONTENT: the
-- content the client read). Returns { Views = { { Tag, Eye, Target, Fov, Arm } }, Arms = { [name] = Lighting values },
-- Cases = { { name, kind, x, y, z } } }: where to read each case (a card's middle, points across E's edge, a shadow's
-- middle and a lit point beside it).
local ARMS = {
	flat = { Ambient = { 0.7, 0.7, 0.7 }, OutdoorAmbient = { 0, 0, 0 }, Brightness = 0, EnvironmentDiffuseScale = 0, EnvironmentSpecularScale = 0, ClockTime = 14.5, GeographicLatitude = 0, GlobalShadows = false, ShadowSoftness = 0.2 },
	sun = { Ambient = { 0.3, 0.3, 0.3 }, OutdoorAmbient = { 0, 0, 0 }, Brightness = 2, EnvironmentDiffuseScale = 0, EnvironmentSpecularScale = 0, ClockTime = 16.2, GeographicLatitude = 38, GlobalShadows = true, ShadowSoftness = 0.2 },
}
local SEE = { 0, 0.00001, 0.001, 0.005, 0.01, 0.015, 0.02, 0.1, 0.5 }

return function(Context)
	Context = Context or {}
	local AssetService = game:GetService("AssetService")
	local Root = Instance.new("Model")
	Root.Name = "TextureAlphaAvatars"
	local Views, Cases = {}, {}
	local function View(Tag, Eye, Target, Fov, Arm)
		table.insert(Views, { Tag = Tag, Eye = { Eye.X, Eye.Y, Eye.Z }, Target = { Target.X, Target.Y, Target.Z }, Fov = Fov, Arm = Arm })
	end
	local function Entry(Name, Kind, Point)
		table.insert(Cases, { name = Name, kind = Kind, x = Point.X, y = Point.Y, z = Point.Z })
	end

	local RED = Color3.fromRGB(220, 40, 40)
	local BLUE = Color3.fromRGB(40, 80, 220)
	local QUAD = Context.Quad or "rbxasset://avatar/compositing/CompositQuad.mesh"
	local HEAD = Context.Head or "rbxasset://avatar/heads/head.mesh"
	local TEXTURES = { W0 = Context.W0, K0 = Context.K0, T0 = Context.T0, T16 = Context.T16, T128 = Context.T128, T255 = Context.T255, E = Context.E }

	-- EditableImages of one texel (8 x 8)
	local Images = {}
	local function Editable(Key)
		if Images[Key] then
			return Images[Key]
		end
		local Texel = if Key == "W0" then { 255, 255, 255, 0 } else { 204, 153, 102, 128 }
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

	-- a Humanoid's model: a Humanoid of `RigType` without a name tag and its HumanoidRootPart (invisible, 10 studs
	-- behind)
	local function Character(Position, RigType)
		local Model = Instance.new("Model")
		local Humanoid = Instance.new("Humanoid")
		Humanoid.RigType = RigType or Enum.HumanoidRigType.R15
		Humanoid.DisplayDistanceType = Enum.HumanoidDisplayDistanceType.None
		Humanoid.HealthDisplayType = Enum.HumanoidHealthDisplayType.AlwaysOff
		Humanoid.Parent = Model
		local Root = Instance.new("Part")
		Root.Name = "HumanoidRootPart"
		Root.Anchored = true
		Root.CanCollide = false
		Root.Transparency = 1
		Root.Size = Vector3.new(2, 2, 1)
		Root.CFrame = CFrame.new(Position - Vector3.new(0, 0, 10))
		Root.Parent = Model
		Model.PrimaryPart = Root
		return Model
	end
	-- a MeshPart of the quad mesh (4 x 4 studs, facing `Facing`, +Z by default) or the head mesh (4 x 4 x 4, its face
	-- towards +Z) at `Position`; a Part showing the quad as a SpecialMesh for "special"
	local function Mesh(Shape, Position, Facing)
		local Placement = CFrame.new(Position) * (Facing or CFrame.identity)
		if Shape == "special" then
			local Part = Instance.new("Part")
			Part.Size = Vector3.new(4, 4, 0.2)
			Part.CFrame = Placement
			Part.Anchored = true
			local Special = Instance.new("SpecialMesh")
			Special.MeshType = Enum.MeshType.FileMesh
			Special.MeshId = QUAD
			Special.Scale = Vector3.new(4 / 1024, 4 / 1024, 4 / 1024)
			Special.Offset = Vector3.new(-2, -2, 0)
			Special.Parent = Part
			return Part
		end
		local Part = AssetService:CreateMeshPartAsync(Content.fromUri(if Shape == "head" then HEAD else QUAD))
		if Shape == "head" then
			Part.Size = Vector3.new(4, 4, 4)
			Part.CFrame = Placement * CFrame.Angles(0, math.pi, 0)
		else
			Part.Size = Vector3.new(4, 4, 0.001)
			Part.CFrame = Placement * CFrame.new(-2, -2, 0)
		end
		Part.Anchored = true
		return Part
	end

	-- the kinds of part (see the header); which are characters', their rig type, the part's shape and name
	local KINDS = {
		mp = { Shape = "quad", Name = "Card" },
		hd = { Shape = "head", Name = "Head" },
		ch = { Character = Enum.HumanoidRigType.R15, Shape = "head", Name = "Head" },
		cq = { Character = Enum.HumanoidRigType.R15, Shape = "quad", Name = "Head" },
		cs = { Character = Enum.HumanoidRigType.R15, Shape = "special", Name = "Head" },
		r6 = { Character = Enum.HumanoidRigType.R6, Shape = "head", Name = "Head" },
		ut = { Character = Enum.HumanoidRigType.R15, Shape = "quad", Name = "UpperTorso" },
		cc = { Character = Enum.HumanoidRigType.R15, Shape = "quad", Name = "Card" },
		cn = { Character = Enum.HumanoidRigType.R15, Shape = "quad", Name = "Card", Nested = true },
		ac = { Character = Enum.HumanoidRigType.R15, Shape = "quad", Accessory = true },
		as = { Shape = "quad", Accessory = true },
	}
	-- one case: the part that shows the texture, placed in its kind's model under `Parent`
	local function Make(Kind, Position, Parent, Facing)
		if Kind == "rg" then
			local Rig = Context.Rig:Clone()
			for _, Item in Rig:GetDescendants() do
				if Item:IsA("BasePart") then
					Item.Anchored = true
				elseif Item:IsA("Humanoid") then
					Item.DisplayDistanceType = Enum.HumanoidDisplayDistanceType.None
					Item.HealthDisplayType = Enum.HumanoidHealthDisplayType.AlwaysOff
				end
			end
			-- its Head as a MeshPart of the head mesh, in the old one's place and size
			local Old = Rig:FindFirstChild("Head")
			local Head = Mesh("head", Old.Position)
			Head.Size = Old.Size
			Head.CFrame = Old.CFrame
			Head.Name = "Head"
			Old:Destroy()
			Head.Parent = Rig
			Rig:ScaleTo(3)
			-- move the rig whole so that its Head is at `Position`, its face towards +Z
			Rig:PivotTo(CFrame.new(Position) * CFrame.Angles(0, math.pi, 0) * Head.CFrame:Inverse() * Rig:GetPivot())
			Rig.Parent = Parent
			return Head
		end
		local Spec = KINDS[Kind]
		local Model = if Spec.Character then Character(Position, Spec.Character) else Instance.new("Model")
		Model.Parent = Parent
		if Spec.Character and Spec.Name ~= "Head" then
			-- the character's own Head, plain, out of sight (behind the wall, under the floor)
			local Head = Mesh("head", Position + Vector3.new(0, -50, -10))
			Head.Name = "Head"
			Head.Parent = Model
		end
		local Part = Mesh(Spec.Shape, Position, Facing)
		if Spec.Accessory then
			local Accessory = Instance.new("Accessory")
			Accessory.Parent = Model
			Part.Name = "Handle"
			Part.Parent = Accessory
		elseif Spec.Nested then
			local Inner = Instance.new("Model")
			Inner.Name = "Inner"
			Inner.Parent = Model
			Part.Name = Spec.Name
			Part.Parent = Inner
		else
			Part.Name = Spec.Name
			Part.Parent = Model
		end
		return Part
	end
	-- a part's texture, a SurfaceAppearance or TextureContent as the row says
	local function Dress(Part, Spec)
		Part.Material = Enum.Material[Spec.Material]
		Part.Color = Spec.Color
		if Spec.Plain then
			return
		elseif Spec.Surface then
			local Appearance = AssetService:CreateSurfaceAppearanceAsync({ ColorMap = Content.fromObject(Editable(Spec.Key)) })
			Appearance.AlphaMode = Enum.AlphaMode[Spec.Surface]
			Appearance.Parent = Part
		elseif Part:IsA("Part") then
			Part:FindFirstChildOfClass("SpecialMesh").TextureId = TEXTURES[Spec.Key]
		elseif Spec.Content then
			Part.TextureContent = Content.fromUri(TEXTURES[Spec.Key])
		else
			Part.TextureID = TEXTURES[Spec.Key]
		end
	end

	local Rows = {}
	local function Row(Kind, Key, Options)
		Options = Options or {}
		if Options.Surface == nil and not Options.Plain and not TEXTURES[Key] then
			return
		end
		table.insert(Rows, { Kind = Kind, Key = Key, Material = Options.Material or "Plastic", Color = Options.Color or RED, Content = Options.Content, Surface = Options.Surface, See = Options.See or SEE, Name = Options.Name, Edge = Key == "E", Plain = Options.Plain, Highlight = Options.Highlight })
	end
	for _, Kind in { "mp", "hd", "ch", "cq", "ac", "as", "rg" } do
		for _, Key in { "W0", "K0", "T0", "T16", "T128", "T255" } do
			Row(Kind, Key)
		end
	end
	for _, Kind in { "cs", "r6", "ut", "cc", "cn" } do
		for _, Key in { "W0", "T16", "T128" } do
			Row(Kind, Key)
		end
	end
	-- untextured parts under a Highlight filled blue, alone and in characters, and without one
	for _, Kind in { "mp", "cc", "cq" } do
		Row(Kind, nil, { Plain = true, Highlight = true, Name = `hl-{Kind}` })
	end
	for _, Kind in { "mp", "cc" } do
		Row(Kind, nil, { Plain = true, Name = `pl-{Kind}` })
	end
	-- the half-and-half image, read across its edge
	for _, Kind in { "mp", "cq", "ut", "ac" } do
		Row(Kind, "E", { Name = `{Kind}-E`, See = { 0, 0.00001, 0.02, 0.5 } })
	end
	-- materials and colours
	for _, Kind in { "mp", "ch", "ac" } do
		for _, Material in { "Plastic", "SmoothPlastic", "Metal" } do
			for _, Color in { { "r", RED }, { "b", BLUE } } do
				for _, Key in { "W0", "T128" } do
					Row(Kind, Key, { Material = Material, Color = Color[2], Name = `{Kind}-{Key}-{Material}-{Color[1]}`, See = { 0, 0.00001, 0.02, 0.5 } })
				end
			end
		end
	end
	-- TextureContent instead of TextureID
	for _, Kind in { "mp", "ch", "ac" } do
		for _, Key in { "W0", "T16", "T128" } do
			Row(Kind, Key, { Content = true, Name = `{Kind}-{Key}-content`, See = { 0, 0.00001, 0.02, 0.5 } })
		end
	end
	-- SurfaceAppearances (EditableImage ColorMaps) in AlphaMode Overlay and Transparency
	for _, Kind in { "mp", "ch", "ac" } do
		for _, Mode in { "Overlay", "Transparency" } do
			for _, Key in { "W0", "T128" } do
				Row(Kind, Key, { Surface = Mode, Name = `{Kind}-sa{Mode}-{Key}`, See = { 0, 0.00001, 0.02, 0.5 } })
			end
		end
	end

	local Model = Instance.new("Model")
	Model.Name = "cases"
	Model.Parent = Root
	local Y = 0
	-- a view for every six rows of cards from 100 studs (three of a rig's from 200, with room for its body below)
	local Block = nil
	for Index, Spec in Rows do
		local Rig = Spec.Kind == "rg"
		local Step = if Rig then 16 else 5
		if Block and Block.Rig and not Rig then
			Y -= 15
		end
		Y -= Step
		if not Block or Block.Rig ~= Rig or Block.Count == (if Rig then 3 else 6) then
			Block = { Rig = Rig, Count = 0, Top = Y }
		end
		Block.Count += 1
		local Next = Rows[Index + 1]
		if not Next or (Next.Kind == "rg") ~= Rig or Block.Count == (if Rig then 3 else 6) then
			local Middle = (Block.Top + Y) / 2 - (if Rig then 5 else 0)
			View(`v{#Views + 1}`, Vector3.new(0, Middle, if Rig then 200 else 100), Vector3.new(0, Middle, 0), 20, "flat")
		end
		-- a Highlighted row's cases in one Model under its Highlight
		local Parent = Model
		if Spec.Highlight then
			Parent = Instance.new("Model")
			Parent.Name = Spec.Name
			Parent.Parent = Model
			local Highlight = Instance.new("Highlight")
			Highlight.FillColor = Color3.new(0, 0, 1)
			Highlight.FillTransparency = 0
			Highlight.OutlineTransparency = 1
			Highlight.DepthMode = Enum.HighlightDepthMode.Occluded
			Highlight.Parent = Parent
		end
		-- without Context.Rig its rows are left empty, so every other case stays where it is
		for Column, Transparency in if Rig and not Context.Rig then {} else Spec.See do
			local Position = Vector3.new((Column - 5) * (if Rig then 7 else 5), Y, 0)
			local Name = `{Spec.Name or `{Spec.Kind}-{Spec.Key}`}-t{Transparency}`
			local Part = Make(Spec.Kind, Position, Parent)
			Dress(Part, Spec)
			Part.Transparency = Transparency
			if Spec.Edge then
				-- across the image's edge (u 0.5), its alpha-0 half first
				for _, Offset in { -1.5, -0.6, -0.3, -0.15, -0.05, 0.05, 0.15, 0.3, 0.6, 1.5 } do
					Entry(`{Name}@{Offset}`, "edge", Position + Vector3.new(Offset, 0, 0))
				end
			else
				Entry(Name, Spec.Kind, Position + Vector3.new(0, 0, if KINDS[Spec.Kind] and KINDS[Spec.Kind].Shape == "head" then 2 else 0))
			end
		end
	end
	local Wall = Instance.new("Part")
	Wall.Name = "Wall"
	Wall.Anchored = true
	Wall.Material = Enum.Material.SmoothPlastic
	Wall.Color = Color3.fromRGB(40, 150, 40)
	Wall.Size = Vector3.new(120, -Y + 40, 1)
	Wall.CFrame = CFrame.new(0, Y / 2, -6)
	Wall.Parent = Model

	-- "sun" (x -600): the quad kinds' cards facing up 3 studs over a floor under the sun, an opaque block and nothing
	-- for reference; each shadow's middle and a lit point beside it. Shadows fall along -Lighting:GetSunDirection() at
	-- ClockTime 16.2 and latitude 38
	local Sun = Vector3.new(-0.862626, 0.439530, 0.250380)
	local Shadows = Instance.new("Model")
	Shadows.Name = "sun"
	Shadows.Parent = Root
	local Floor = Instance.new("Part")
	Floor.Name = "Floor"
	Floor.Anchored = true
	Floor.Material = Enum.Material.SmoothPlastic
	Floor.Color = Color3.fromRGB(200, 200, 200)
	Floor.Size = Vector3.new(200, 1, 200)
	Floor.CFrame = CFrame.new(-580, -0.5, 60)
	Floor.Parent = Shadows
	local SunRows = { { "none" }, { "block" } }
	for _, Kind in { "mp", "cq", "ut", "ac" } do
		for _, Key in { "W0", "T255" } do
			table.insert(SunRows, { Kind, Key })
		end
	end
	local SUN_SEE = { 0, 0.00001, 0.005, 0.5 }
	for RowIndex, Case in SunRows do
		local Z = (RowIndex - 1) * 12
		for Column, Transparency in SUN_SEE do
			local Position = Vector3.new(-600 + (Column - 1) * 12, 3, Z)
			local Name = if Case[2] then `sun-{Case[1]}-{Case[2]}-t{Transparency}` else `sun-{Case[1]}-t{Transparency}`
			if Case[1] == "block" then
				local Part = Instance.new("Part")
				Part.Anchored = true
				Part.Material = Enum.Material.SmoothPlastic
				Part.Size = Vector3.new(4, 0.2, 4)
				Part.CFrame = CFrame.new(Position)
				Part.Parent = Shadows
			elseif Case[1] ~= "none" then
				local Part = Make(Case[1], Position, Shadows, CFrame.Angles(-math.pi / 2, 0, 0))
				Dress(Part, { Material = "SmoothPlastic", Color = RED, Key = Case[2] })
				Part.Transparency = Transparency
			end
			local Shade = Position - Sun * (Position.Y / Sun.Y)
			Entry(Name, "shadow", Shade)
			Entry(Name, "lit", Shade - Vector3.new(0, 0, 5))
		end
		if RowIndex % 3 == 0 or RowIndex == #SunRows then
			local First = (math.ceil(RowIndex / 3) - 1) * 3
			local Middle = Vector3.new(-600 + 18 + 5, 0, (First + (RowIndex - 1)) / 2 * 12 - 3)
			View(`s{#Views + 1}`, Middle + Vector3.new(0, 60, 22), Middle, 40, "sun")
		end
	end
	Root.Parent = workspace
	return { Views = Views, Arms = ARMS, Cases = Cases }
end

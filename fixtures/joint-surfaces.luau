-- How a Roblox client lights the pin and the disc a Hinge or Motor surface draws, beside plain parts of their size and
-- colour (0.747, graphics quality 21; notes/render.md "Surfaces"). m: a 4-stud white SmoothPlastic block with a Motor
-- on its top; h: the same with a Hinge; cs / cp: a block with a smooth top and a Part cylinder 0.4 across and 1 long
-- (0.7, 0.7, 0) standing through its top's centre and one 0.8 across and 0.24 long (0.345 gray) lying on it, in
-- SmoothPlastic / Plastic; ms: a Motor block under a 2-stud plate that shades its joint from the "east" sun; ml: a
-- Motor block beside a PointLight. The first six arms see each of m, h, cs and cp from above (top), from 35 degrees up
-- (obl), level with the face (side) and where the sun's mirror image is (glint: the job puts the camera there from
-- Lighting:GetSunDirection, so a renderer takes the camera the client recorded); the others vary one Lighting value
-- at a time and see m from above and level, and cs from above.
--
-- Every block stands on one line through the world's diagonal, 60 studs apart, so a view sees only its own.
--
-- r-object render fixtures/joint-surfaces.luau --camera ... --set Lighting.* (R_OBJECT_R_ENGINE: the engine emulator's checkout).
-- Returns { Views = { { Tag, Eye, Target, Up, Fov, Arm, Glint } }, Arms = { [name] = Lighting values }, Cases = {
-- [name] = { Kind, Top } } }.
local function Arm(Ambient: number, Brightness: number, ClockTime: number, Extra: { [string]: any }?)
	local Values = {
		Ambient = { Ambient, Ambient, Ambient },
		OutdoorAmbient = { 0, 0, 0 },
		Brightness = Brightness,
		EnvironmentDiffuseScale = 0,
		EnvironmentSpecularScale = 0,
		ClockTime = ClockTime,
		GeographicLatitude = 0,
		GlobalShadows = false,
		ShadowSoftness = 0.2,
		ExposureCompensation = 0,
		FogStart = 0,
		FogEnd = 100000,
		FogColor = { 0.75, 0.75, 0.75 },
		ColorShift_Top = { 0, 0, 0 },
		ColorShift_Bottom = { 0, 0, 0 },
	}
	for Key, Value in Extra or {} do
		Values[Key] = Value
	end
	return Values
end
local ARMS = {
	flat = Arm(0.7, 0, 14.5),
	east = Arm(0, 2, 8),
	low = Arm(0, 2, 6.75),
	high = Arm(0, 2, 11),
	lit = Arm(0.5, 3, 14.5, { OutdoorAmbient = { 0.5, 0.5, 0.5 }, EnvironmentDiffuseScale = 1, EnvironmentSpecularScale = 1 }),
	shadowed = Arm(0, 2, 8, { GlobalShadows = true }),
	amb2 = Arm(0.2, 0, 14.5),
	amb4 = Arm(0.4, 0, 14.5),
	amb10 = Arm(1, 0, 14.5),
	outdoor = Arm(0, 0, 14.5, { OutdoorAmbient = { 0.5, 0.5, 0.5 } }),
	outdoorsky = Arm(0, 0, 14.5, { OutdoorAmbient = { 0.5, 0.5, 0.5 }, EnvironmentDiffuseScale = 1 }),
	ambsky = Arm(0.5, 0, 14.5, { EnvironmentDiffuseScale = 1 }),
	ambspec = Arm(0.5, 0, 14.5, { EnvironmentSpecularScale = 1 }),
	east1 = Arm(0, 1, 8),
	east4 = Arm(0, 4, 8),
	eastamb = Arm(0.5, 2, 8),
	eastsky = Arm(0, 2, 8, { EnvironmentDiffuseScale = 1 }),
	eastshift = Arm(0, 2, 8, { ColorShift_Top = { 1, 0.5, 0 } }),
	night = Arm(0.2, 2, 22),
	exposed = Arm(0.5, 0, 14.5, { ExposureCompensation = 1 }),
	fog = Arm(0.7, 0, 14.5, { FogStart = 0, FogEnd = 30, FogColor = { 1, 0, 0 } }),
	eastbottom = Arm(0, 2, 8, { ColorShift_Bottom = { 0, 0.5, 1 } }),
	eastboth = Arm(0, 2, 8, { ColorShift_Top = { 1, 0.5, 0 }, ColorShift_Bottom = { 0, 0.5, 1 } }),
	halfsky = Arm(0.5, 0, 14.5, { EnvironmentDiffuseScale = 0.5 }),
	easthalfsky = Arm(0, 2, 8, { EnvironmentDiffuseScale = 0.5 }),
	dawn = Arm(0, 2, 6.2),
}
local ARM_ORDER = { "flat", "east", "low", "high", "lit", "shadowed" }
local ONE_AT_A_TIME = { "amb2", "amb4", "amb10", "outdoor", "outdoorsky", "ambsky", "ambspec", "east1", "east4", "eastamb", "eastsky", "eastshift", "night", "exposed", "fog", "eastbottom", "eastboth", "halfsky", "easthalfsky", "dawn" }

return function(Context)
	local Root = Instance.new("Model")
	Root.Name = "JointSurfaces"
	local Views, Cases = {}, {}
	local Slot = 0
	local function View(Tag: string, Eye: Vector3, Target: Vector3, Up: Vector3, Fov: number, ArmName: string, Glint: boolean?)
		table.insert(Views, { Tag = Tag, Eye = { Eye.X, Eye.Y, Eye.Z }, Target = { Target.X, Target.Y, Target.Z }, Up = { Up.X, Up.Y, Up.Z }, Fov = Fov, Arm = ArmName, Glint = Glint == true })
	end
	local function Block(Name: string, Top: Enum.SurfaceType): Vector3
		Slot += 1
		local At = Vector3.new(-1000, 400, -1000) + Vector3.one * (60 * Slot)
		local Item = Instance.new("Part")
		Item.Name = Name
		Item.Anchored = true
		Item.CastShadow = true
		Item.Material = Enum.Material.SmoothPlastic
		Item.Color = Color3.new(1, 1, 1)
		Item.Size = Vector3.new(4, 4, 4)
		Item.TopSurface = Top
		Item.BottomSurface = Enum.SurfaceType.Smooth
		Item.CFrame = CFrame.new(At)
		Item.Parent = Root
		return At + Vector3.yAxis * 2
	end
	local function Cylinder(Name: string, Center: Vector3, Length: number, Across: number, Colour: Color3, Material: Enum.Material)
		local Item = Instance.new("Part")
		Item.Name = Name
		Item.Anchored = true
		Item.CastShadow = true
		Item.Shape = Enum.PartType.Cylinder
		Item.Material = Material
		Item.Color = Colour
		Item.TopSurface = Enum.SurfaceType.Smooth
		Item.BottomSurface = Enum.SurfaceType.Smooth
		Item.Size = Vector3.new(Length, Across, Across)
		-- the cylinder's axis (its X) upright
		Item.CFrame = CFrame.new(Center) * CFrame.Angles(0, 0, math.pi / 2)
		Item.Parent = Root
	end

	local Tops = {}
	Tops.m = Block("m", Enum.SurfaceType.Motor)
	Cases.m = { Kind = "Motor", Top = { Tops.m.X, Tops.m.Y, Tops.m.Z } }
	Tops.h = Block("h", Enum.SurfaceType.Hinge)
	Cases.h = { Kind = "Hinge", Top = { Tops.h.X, Tops.h.Y, Tops.h.Z } }
	for _, Control in { { "cs", Enum.Material.SmoothPlastic }, { "cp", Enum.Material.Plastic } } do
		local Top = Block(Control[1], Enum.SurfaceType.Smooth)
		Cylinder(`{Control[1]}-pin`, Top, 1, 0.4, Color3.new(0.7, 0.7, 0), Control[2])
		Cylinder(`{Control[1]}-disc`, Top, 0.24, 0.8, Color3.new(0.345, 0.345, 0.345), Control[2])
		Tops[Control[1]] = Top
		Cases[Control[1]] = { Kind = Control[2].Name, Top = { Top.X, Top.Y, Top.Z } }
	end
	-- a plate between the "east" sun (Lighting:GetSunDirection (0.794, 0.459, -0.399)) and ms's joint
	Tops.ms = Block("ms", Enum.SurfaceType.Motor)
	Cases.ms = { Kind = "Motor", Top = { Tops.ms.X, Tops.ms.Y, Tops.ms.Z } }
	local Shade = Instance.new("Part")
	Shade.Name = "ms-shade"
	Shade.Anchored = true
	Shade.Material = Enum.Material.SmoothPlastic
	Shade.Color = Color3.new(0.2, 0.2, 0.2)
	Shade.Size = Vector3.new(2, 0.2, 2)
	Shade.CFrame = CFrame.new(Tops.ms + Vector3.new(0, 0.25, 0) + Vector3.new(0.794, 0.459, -0.399) * 2.5)
	Shade.Parent = Root
	-- a PointLight 1.5 studs to the side of ml's joint and 1 above
	Tops.ml = Block("ml", Enum.SurfaceType.Motor)
	Cases.ml = { Kind = "Motor", Top = { Tops.ml.X, Tops.ml.Y, Tops.ml.Z } }
	local Holder = Instance.new("Part")
	Holder.Name = "ml-lamp"
	Holder.Anchored = true
	Holder.Transparency = 1
	Holder.CastShadow = false
	Holder.Size = Vector3.new(0.2, 0.2, 0.2)
	Holder.CFrame = CFrame.new(Tops.ml + Vector3.new(1.5, 1, 0))
	Holder.Parent = Root
	local Lamp = Instance.new("PointLight")
	Lamp.Brightness = 3
	Lamp.Range = 8
	Lamp.Shadows = false
	Lamp.Parent = Holder

	for _, ArmName in ARM_ORDER do
		for _, Name in { "m", "h", "cs", "cp" } do
			local Top = Tops[Name]
			if Name == "h" and ArmName ~= "flat" and ArmName ~= "east" then
				continue
			end
			View(`{Name}-{ArmName}-top`, Top + Vector3.yAxis * 8, Top, Vector3.zAxis, 20, ArmName)
			View(`{Name}-{ArmName}-obl`, Top + Vector3.new(0, 9, -13), Top, Vector3.yAxis, 15, ArmName)
			View(`{Name}-{ArmName}-side`, Top + Vector3.new(0, 0.15, -16), Top + Vector3.yAxis * 0.15, Vector3.yAxis, 12, ArmName)
			if ArmName ~= "flat" then
				View(`{Name}-{ArmName}-glint`, Top + Vector3.new(0, 9, -13), Top, Vector3.yAxis, 15, ArmName, true)
			end
		end
	end
	local function TopAndSide(Name: string, ArmName: string)
		local Top = Tops[Name]
		View(`{Name}-{ArmName}-top`, Top + Vector3.yAxis * 8, Top, Vector3.zAxis, 20, ArmName)
		View(`{Name}-{ArmName}-side`, Top + Vector3.new(0, 0.15, -16), Top + Vector3.yAxis * 0.15, Vector3.yAxis, 12, ArmName)
	end
	for _, ArmName in ONE_AT_A_TIME do
		TopAndSide("m", ArmName)
		View(`cs-{ArmName}-top`, Tops.cs + Vector3.yAxis * 8, Tops.cs, Vector3.zAxis, 20, ArmName)
	end
	for _, ArmName in { "east", "shadowed" } do
		TopAndSide("ms", ArmName)
	end
	for _, ArmName in { "amb2", "east" } do
		TopAndSide("ml", ArmName)
	end

	Root.Parent = workspace
	return { Views = Views, Arms = ARMS, Cases = Cases }
end

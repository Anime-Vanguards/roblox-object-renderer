-- Skybox images that are not square, and the stars over time (notes/render.md "Sky", "Sky elements"): each group on
-- its own, 20,000 studs from the next, so a camera on one sees nothing of another. Context.Group builds one group
-- alone ("faces", "ball", "stars"); without it, all of them. Lighting and the Sky are the job's.
--
-- "faces" (x 80000, y 1000): nothing but a speck of black Neon below the eye; the six images seen square on, from
--   (80000, 1000, 0) through a 90 degree field of view along +X, -X, +Y, -Y, +Z and -Z (cameras 1-6, the Lf, Rt,
--   Up, Dn, Bk and Ft images), and across two seams (camera 7 towards (1, 1, 1), camera 8 towards (-1, -1, -1)).
-- "ball" (x 100000, y 1000): a white SmoothPlastic ball 10 studs across, high above anything: the sky's light by the
--   way a surface faces (seen from two opposite corners it shows every axis).
-- "stars" (x 120000, y 1000): nothing; a view 60 degrees up through a 70 degree field of view, the stars a client
--   draws there over time.
--
-- Returns each group's camera(s) and items: name, centre, size, what they are.
return function(Context)
	local Only = Context and Context.Group
	local Root = Instance.new("Model")
	Root.Name = "SkyImages"
	local Groups = {}

	local function Block(Name, Position, Size, Color, Material, Shape)
		local Part = Instance.new("Part")
		Part.Name = Name
		Part.Anchored = true
		Part.CastShadow = false
		Part.Material = Material or Enum.Material.SmoothPlastic
		Part.Color = Color
		Part.Size = Size
		Part.TopSurface = Enum.SurfaceType.Smooth
		Part.BottomSurface = Enum.SurfaceType.Smooth
		if Shape then
			Part.Shape = Shape
		end
		Part.CFrame = CFrame.new(Position)
		Part.Parent = Root
		return Part
	end
	local function Group(Name, Center, Cameras)
		if Only and Only ~= Name then
			return nil
		end
		local Entry = { name = Name, center = { Center.X, Center.Y, Center.Z }, cameras = Cameras, items = {} }
		Groups[Name] = Entry
		return Entry
	end
	local function Item(Entry, Name, Position, Size, Extra)
		local Row = { name = Name, center = { Position.X, Position.Y, Position.Z }, size = { Size.X, Size.Y, Size.Z } }
		for Key, Value in Extra or {} do
			Row[Key] = Value
		end
		table.insert(Entry.items, Row)
	end
	local function Toward(Eye, Direction, Fov)
		local Target = Eye + Direction
		return { eye = { Eye.X, Eye.Y, Eye.Z }, target = { Target.X, Target.Y, Target.Z }, fov = Fov }
	end

	-- faces: the six images square on, and two views across their seams. Straight up and down the view's up
	-- is ambiguous: the cameras lean a hair towards -Z so that CFrame.lookAt keeps its up along -Z
	do
		local Eye = Vector3.new(80000, 1000, 0)
		local Entry = Group("faces", Eye, {
			Toward(Eye, Vector3.new(1, 0, 0), 90),
			Toward(Eye, Vector3.new(-1, 0, 0), 90),
			Toward(Eye, Vector3.new(0, 1, -0.0001), 90),
			Toward(Eye, Vector3.new(0, -1, -0.0001), 90),
			Toward(Eye, Vector3.new(0, 0, 1), 90),
			Toward(Eye, Vector3.new(0, 0, -1), 90),
			Toward(Eye, Vector3.new(1, 1, 1), 90),
			Toward(Eye, Vector3.new(-1, -1, -1), 90),
		})
		if Entry then
			Block("Speck", Eye - Vector3.new(0, 400, 0), Vector3.new(0.05, 0.05, 0.05), Color3.new(0, 0, 0), Enum.Material.Neon)
			Item(Entry, "eye", Eye, Vector3.new(0, 0, 0), { kind = "eye" })
		end
	end

	-- ball: one white ball in the open
	do
		local Center = Vector3.new(100000, 1000, 0)
		local Corner = Vector3.new(1, 1, 1).Unit * 30
		local Entry = Group("ball", Center, {
			{ eye = { Center.X + Corner.X, Center.Y + Corner.Y, Center.Z + Corner.Z }, target = { Center.X, Center.Y, Center.Z }, fov = 30 },
			{ eye = { Center.X - Corner.X, Center.Y - Corner.Y, Center.Z - Corner.Z }, target = { Center.X, Center.Y, Center.Z }, fov = 30 },
		})
		if Entry then
			Block("Ball", Center, Vector3.new(10, 10, 10), Color3.new(1, 1, 1), nil, Enum.PartType.Ball)
			Item(Entry, "ball", Center, Vector3.new(10, 10, 10), { kind = "ball" })
		end
	end

	-- stars: a view 60 degrees up
	do
		local Eye = Vector3.new(120000, 1000, 0)
		local Entry = Group("stars", Eye, { Toward(Eye, Vector3.new(0, math.sin(math.rad(60)), math.cos(math.rad(60))), 70) })
		if Entry then
			Block("Speck", Eye - Vector3.new(0, 400, 0), Vector3.new(0.05, 0.05, 0.05), Color3.new(0, 0, 0), Enum.Material.Neon)
			Item(Entry, "eye", Eye, Vector3.new(0, 0, 0), { kind = "eye" })
		end
	end

	Root.Parent = workspace
	return { groups = Groups }
end

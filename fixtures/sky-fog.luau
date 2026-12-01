-- Fog, the sky's light and the night (notes/render.md "Fog", "Atmosphere", "Sky", "Night"): each group on its own,
-- 20,000 studs from the next, so a camera on one sees nothing of another. Context.Group builds one group alone
-- ("fog", "sky", "night", "balls"); without it, all of them. Lighting, the Sky and the Atmosphere are the job's.
--
-- "fog" (x 0, y 1000): from the eye (0, 1000, 0) looking down +Z through a 70 degree field of view, 81 Neon panels
--   in a 9 x 9 grid of directions (azimuths -40 to 40 degrees in tens, elevations -28 to 28 in sevens), each facing
--   the eye and 0.05 of its distance across (2.9 degrees, at most 2,048 studs: none hides another), at 81 distances from 2 to 64,000
--   studs (a step of 1.139), shuffled over the grid so that near and far, middle and edge mix: the fog by distance,
--   and whether it goes by the distance or the view's depth (up to 0.68 of it at the corners). Context.Panel
--   colours them (black by default: the fog alone).
-- "sky" (x 20000, y 1000): nothing but a speck of black Neon below the eye; the sky, the haze and the glare seen
--   from (20000, 1000, 0).
-- "night" (x 40000): a white floor 60 studs square, a ball, five tiles turned 0 to 60 degrees from up and a wall
--   facing the camera (SmoothPlastic), seen from 40 studs off, 35 degrees down: what lights a scene by night.
-- "balls" (x 60000, y 1000): a white SmoothPlastic ball 10 studs across, high above anything: the sky's light by
--   the way a surface faces (seen from two opposite corners it shows every axis).
--
-- Returns each group's camera(s) and items: name, centre, size, what they are.
return function(Context)
	local Only = Context and Context.Group
	local Panel = Context and Context.Panel or { 0, 0, 0 }
	local Root = Instance.new("Model")
	Root.Name = "SkyFog"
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
	local White = Color3.new(1, 1, 1)
	local Black = Color3.new(0, 0, 0)

	-- fog: 81 panels in a grid of directions, each at its own distance
	do
		local Eye = Vector3.new(0, 1000, 0)
		local Entry = Group("fog", Eye, { { eye = { Eye.X, Eye.Y, Eye.Z }, target = { Eye.X, Eye.Y, Eye.Z + 100 }, fov = 70 } })
		if Entry then
			local Color = Color3.new(Panel[1], Panel[2], Panel[3])
			-- a fixed shuffle (stride 37 mod 81, coprime) of the distances over the cells
			for Cell = 0, 80 do
				local Step = (Cell * 37) % 81
				local Distance = 2 * 1.13919 ^ Step
				local Azimuth = math.rad((Cell % 9 - 4) * 10)
				local Elevation = math.rad((Cell // 9 - 4) * 7)
				local Direction = Vector3.new(math.sin(Azimuth) * math.cos(Elevation), math.sin(Elevation), math.cos(Azimuth) * math.cos(Elevation))
				local Position = Eye + Direction * Distance
				local Size = Vector3.new(math.min(0.05 * Distance, 2048), math.min(0.05 * Distance, 2048), 0.002 * Distance)
				local Part = Block(`panel{Cell}`, Position, Size, Color, Enum.Material.Neon)
				Part.CFrame = CFrame.lookAt(Position, Eye)
				Item(Entry, `panel{Cell}`, Position, Size, { kind = "panel", distance = Distance, depth = Direction.Z * Distance, direction = { Direction.X, Direction.Y, Direction.Z } })
			end
		end
	end

	-- sky: a speck below the eye (a script's scene needs a part)
	do
		local Eye = Vector3.new(20000, 1000, 0)
		local Entry = Group("sky", Eye, {
			{ eye = { Eye.X, Eye.Y, Eye.Z }, target = { Eye.X, Eye.Y + 100 * math.sin(math.rad(45)), Eye.Z - 100 * math.cos(math.rad(45)) }, fov = 100 },
			{ eye = { Eye.X, Eye.Y, Eye.Z }, target = { Eye.X, Eye.Y + 100 * math.sin(math.rad(45)), Eye.Z + 100 * math.cos(math.rad(45)) }, fov = 100 },
		})
		if Entry then
			Block("Speck", Eye - Vector3.new(0, 900, 0), Vector3.new(0.2, 0.2, 0.2), Black, Enum.Material.Neon)
		end
	end

	-- night: light-night-sky's scene (studio/calibrate/lights.rs light_night_sky)
	do
		local Origin = Vector3.new(40000, 0, 0)
		local Target = Origin + Vector3.new(0, 2, 0)
		local Eye = Target + Vector3.new(0, math.sin(math.rad(35)), -math.cos(math.rad(35))) * 40
		local Entry = Group("night", Origin, { { eye = { Eye.X, Eye.Y, Eye.Z }, target = { Target.X, Target.Y, Target.Z }, fov = 50 } })
		if Entry then
			Block("Floor", Origin - Vector3.new(0, 0.5, 0), Vector3.new(60, 1, 60), White)
			Block("Ball", Origin + Vector3.new(0, 3, 6), Vector3.new(6, 6, 6), White, nil, Enum.PartType.Ball)
			Block("Back", Origin + Vector3.new(0, 6, 26.5), Vector3.new(30, 12, 1), White)
			Item(Entry, "floor", Origin + Vector3.new(12, 0, 12), Vector3.new(60, 1, 60), { normal = { 0, 1, 0 } })
			Item(Entry, "back", Origin + Vector3.new(0, 6, 25.9), Vector3.new(30, 12, 1), { normal = { 0, 0, -1 } })
			for Index, Degrees in { -60, -30, 0, 30, 60 } do
				local Normal = Vector3.new(math.sin(math.rad(Degrees)), math.cos(math.rad(Degrees)), 0)
				local Center = Origin + Vector3.new((Index - 3) * 7, 3, -6)
				local Tile = Block(`Tile{Degrees}`, Center, Vector3.new(4, 4, 0.2), White)
				-- the tile's back face (+Z of its frame) along the normal
				Tile.CFrame = CFrame.lookAt(Center, Center - Normal)
				Item(Entry, `tile{Degrees}`, Center + Normal * 0.1, Vector3.new(4, 4, 0.2), { normal = { Normal.X, Normal.Y, Normal.Z } })
			end
		end
	end

	-- balls: one white ball in the open
	do
		local Center = Vector3.new(60000, 1000, 0)
		local Corner = Vector3.new(1, 1, 1).Unit * 30
		local Entry = Group("balls", Center, {
			{ eye = { Center.X + Corner.X, Center.Y + Corner.Y, Center.Z + Corner.Z }, target = { Center.X, Center.Y, Center.Z }, fov = 30 },
			{ eye = { Center.X - Corner.X, Center.Y - Corner.Y, Center.Z - Corner.Z }, target = { Center.X, Center.Y, Center.Z }, fov = 30 },
		})
		if Entry then
			Block("Ball", Center, Vector3.new(10, 10, 10), White, nil, Enum.PartType.Ball)
			Item(Entry, "ball", Center, Vector3.new(10, 10, 10), { kind = "ball" })
		end
	end

	Root.Parent = workspace
	return { groups = Groups }
end

-- The ambient occlusion at its worst: views whose every pixel lies near a contact, a crease or a step in depth, in
-- the shade, where the flat ambient and the sky's light are all there is (an interior, a shaded alley). White and
-- pale plain Parts only. It isolates the screen-space occlusion's profile next to what occludes, at 6 to 60 studs.
--
--   shelves   a wall of open cells 2 studs wide and 1.4 deep, each with one to three blocks, balls or rods in it
--   crates    crates stacked and turned on a floor before that wall, slats 0.15 studs apart
--   lattice   a fence of slats 0.2 wide and 0.35 apart, one layer 0.5 studs before another and 1.5 before a wall
--   stairs    steps 0.5 studs high between two walls of niches, seen along and across
--   cards     thin cards over one another at a few degrees (crossing pairs, open books, shingles), as hair spikes
--
-- Context.Seed (1 by default) picks the arrangement; Context.Control "open" builds the same number of parts as one
-- plain wall and floor without contacts, so what differs there is not the occlusion. Every phase stands alone round
-- the origin (Context.Phase). Returns the views and the arms: "shade" (Ambient and OutdoorAmbient 128,
-- EnvironmentDiffuseScale 1, no sun), and the control "sun" (the same parts under the sun alone, without shadows:
-- the occlusion has no part in it).
--
-- Measured in a Roblox client (0.747) at 1644 x 1116 and graphics quality 21.
return function(Context)
	local Phase = Context and Context.Phase or "shelves"
	local Open = Context and Context.Control == "open"
	local Root = Instance.new("Model")
	Root.Name = "OcclusionContacts"
	local Draw = Random.new(Context and Context.Seed or 1)

	local PALE = {
		Color3.fromRGB(255, 255, 255),
		Color3.fromRGB(235, 228, 214),
		Color3.fromRGB(214, 224, 235),
		Color3.fromRGB(226, 235, 218),
		Color3.fromRGB(240, 214, 206),
	}
	local function Box(CF, Size, Shape)
		local Part = Instance.new("Part")
		Part.Anchored = true
		Part.CanCollide = false
		Part.Material = Enum.Material.SmoothPlastic
		Part.TopSurface = Enum.SurfaceType.Smooth
		Part.BottomSurface = Enum.SurfaceType.Smooth
		Part.Color = PALE[Draw:NextInteger(1, #PALE)]
		if Shape then
			Part.Shape = Shape
		end
		Part.Size = Size
		Part.CFrame = if typeof(CF) == "Vector3" then CFrame.new(CF) else CF
		Part.Parent = Root
		return Part
	end

	-- a wall of shelf cells facing +Z, its back at Z, from (X0, 0) `Columns` x `Rows` cells
	local function Shelves(X0, Z, Columns, Rows)
		local Width, Height, Depth, Board = 2, 1.6, 1.4, 0.12
		Box(Vector3.new(X0 + Columns * Width / 2, Rows * Height / 2, Z - 0.25), Vector3.new(Columns * Width + 0.5, Rows * Height + 0.5, 0.5))
		for Column = 0, Columns do
			Box(Vector3.new(X0 + Column * Width, Rows * Height / 2, Z + Depth / 2), Vector3.new(Board, Rows * Height, Depth))
		end
		for Row = 0, Rows do
			Box(Vector3.new(X0 + Columns * Width / 2, Row * Height, Z + Depth / 2), Vector3.new(Columns * Width, Board, Depth))
		end
		for Column = 0, Columns - 1 do
			for Row = 0, Rows - 1 do
				for _ = 1, Draw:NextInteger(1, 3) do
					local Kind = Draw:NextInteger(1, 3)
					local X, Y, D = X0 + (Column + Draw:NextNumber(0.2, 0.8)) * Width, Row * Height + Board / 2, Draw:NextNumber(0.3, 1.1)
					if Kind == 1 then
						local S = Vector3.new(Draw:NextNumber(0.2, 0.7), Draw:NextNumber(0.3, 1.2), Draw:NextNumber(0.2, 0.6))
						Box(CFrame.new(X, Y + S.Y / 2, Z + D) * CFrame.Angles(0, Draw:NextNumber(-0.6, 0.6), 0), S)
					elseif Kind == 2 then
						local R = Draw:NextNumber(0.3, 0.8)
						Box(Vector3.new(X, Y + R / 2, Z + D), Vector3.one * R, Enum.PartType.Ball)
					else
						local L = Draw:NextNumber(0.6, 1.3)
						Box(CFrame.new(X, Y + L / 2, Z + D) * CFrame.Angles(0, 0, math.pi / 2), Vector3.new(L, 0.18, 0.18), Enum.PartType.Cylinder)
					end
				end
			end
		end
	end
	local function Plain(Count)
		-- the control: one wall and one floor, and as many parts behind them
		Box(Vector3.new(0, 30, -1), Vector3.new(160, 60, 2))
		Box(Vector3.new(0, -1, 40), Vector3.new(160, 2, 80))
		for Index = 1, Count do
			Box(Vector3.new(Index % 20, 10, -40 - Index), Vector3.one)
		end
	end

	local Layout = {
		root = Root,
		views = {},
		arms = {
			{ name = "shade", lighting = { Ambient = { 128, 128, 128 }, OutdoorAmbient = { 128, 128, 128 }, EnvironmentDiffuseScale = 1 } },
			{ name = "sun", lighting = { Brightness = 3 } },
		},
		base = {
			Brightness = 0,
			Ambient = { 0, 0, 0 },
			OutdoorAmbient = { 0, 0, 0 },
			EnvironmentDiffuseScale = 0,
			EnvironmentSpecularScale = 0,
			GlobalShadows = false,
			ClockTime = 14.5,
			GeographicLatitude = 0,
			FogEnd = 100000,
		},
	}
	local function Look(Name, Eye, Target, Fov)
		table.insert(Layout.views, { name = Name, eye = Eye, target = Target, fov = Fov })
	end

	if Phase == "shelves" then
		if Open then
			Plain(600)
		else
			Shelves(-24, 0, 24, 14)
			Box(Vector3.new(0, -0.5, 20), Vector3.new(120, 1, 44))
		end
		Look("front", Vector3.new(0, 9, 20), Vector3.new(0, 9, 0), 40)
		Look("near", Vector3.new(3, 6, 8), Vector3.new(0, 5, 0), 50)
		Look("slant", Vector3.new(18, 10, 14), Vector3.new(-2, 8, 0), 40)
		-- held out
		Look("far", Vector3.new(6, 14, 44), Vector3.new(0, 10, 0), 30)
		Look("low", Vector3.new(-12, 2, 10), Vector3.new(0, 7, 0), 60)
	elseif Phase == "crates" then
		if Open then
			Plain(500)
		else
			Box(Vector3.new(0, -0.5, 10), Vector3.new(90, 1, 60))
			Shelves(-30, -10, 30, 8)
			for Row = 0, 7 do
				for Column = 0, 13 do
					local S = Draw:NextNumber(1.2, 2.2)
					local At = CFrame.new(-22 + Column * 3.2 + Draw:NextNumber(-0.4, 0.4), S / 2, -5 + Row * 3 + Draw:NextNumber(-0.4, 0.4)) * CFrame.Angles(0, Draw:NextNumber(-0.7, 0.7), 0)
					Box(At, Vector3.one * S)
					if Draw:NextNumber() < 0.6 then
						local T = S * Draw:NextNumber(0.4, 0.8)
						Box(At * CFrame.new(Draw:NextNumber(-0.2, 0.2), (S + T) / 2, 0) * CFrame.Angles(0, Draw:NextNumber(-0.6, 0.6), 0), Vector3.one * T)
					end
					for Slat = -2, 2 do
						Box(At * CFrame.new(Slat * S / 5, 0, S / 2 + 0.06), Vector3.new(S / 5 - 0.15, S * 0.9, 0.12))
					end
				end
			end
		end
		Look("over", Vector3.new(0, 12, 26), Vector3.new(0, 1, 4), 40)
		Look("among", Vector3.new(2, 3, 14), Vector3.new(0, 1.5, 0), 55)
		Look("top", Vector3.new(0.1, 24, 6), Vector3.new(0, 0, 5), 40)
		Look("far", Vector3.new(20, 22, 48), Vector3.new(0, 1, 2), 30)
		Look("corner", Vector3.new(-20, 5, 18), Vector3.new(-6, 1, 2), 45)
	elseif Phase == "lattice" then
		if Open then
			Plain(300)
		else
			Box(Vector3.new(0, 12, -0.5), Vector3.new(90, 40, 1))
			Box(Vector3.new(0, -0.5, 12), Vector3.new(90, 1, 26))
			for Index = -70, 70 do
				Box(CFrame.new(Index * 0.55, 8, 1.5) * CFrame.Angles(0, 0, math.pi / 4), Vector3.new(0.2, 40, 0.15))
				Box(CFrame.new(Index * 0.55, 8, 2) * CFrame.Angles(0, 0, -math.pi / 4), Vector3.new(0.2, 40, 0.15))
			end
			for Index = -8, 8 do
				Box(Vector3.new(Index * 4 + Draw:NextNumber(-0.5, 0.5), 8, 2.4), Vector3.new(0.4, 18, 0.4))
			end
		end
		Look("front", Vector3.new(0, 8, 18), Vector3.new(0, 8, 0), 40)
		Look("near", Vector3.new(1, 6, 8), Vector3.new(0, 6, 0), 50)
		Look("slant", Vector3.new(14, 9, 10), Vector3.new(0, 8, 0), 40)
		Look("far", Vector3.new(-5, 10, 40), Vector3.new(0, 9, 0), 25)
		Look("up", Vector3.new(0, 2, 9), Vector3.new(2, 12, 0), 60)
	elseif Phase == "stairs" then
		if Open then
			Plain(400)
		else
			for Step = 0, 39 do
				Box(Vector3.new(0, Step * 0.5 + 0.25, -Step * 0.8), Vector3.new(16, 0.5, 0.8))
				for Post = -1, 1, 2 do
					Box(Vector3.new(Post * 6, Step * 0.5 + 1.6, -Step * 0.8), Vector3.new(0.16, 2.2, 0.16))
				end
			end
			for Side = -1, 1, 2 do
				Box(Vector3.new(Side * 9.5, 10, -14), Vector3.new(1, 44, 44))
				for Column = 0, 15 do
					for Row = 0, 9 do
						Box(Vector3.new(Side * 8.9, 1 + Row * 2.4, 4 - Column * 2.4), Vector3.new(0.5, Draw:NextNumber(0.8, 1.9), Draw:NextNumber(0.8, 1.9)))
					end
				end
			end
		end
		Look("up", Vector3.new(0, 7, 12), Vector3.new(0, 8, -10), 50)
		Look("side", Vector3.new(6, 9, 2), Vector3.new(-6, 7, -10), 50)
		Look("down", Vector3.new(0, 26, -30), Vector3.new(0, 4, -4), 50)
		Look("far", Vector3.new(2, 12, 34), Vector3.new(0, 9, -10), 28)
		Look("wall", Vector3.new(0, 10, 0), Vector3.new(9, 9, -6), 60)
	elseif Phase == "cards" then
		-- thin cards over one another at a few degrees, as a character's hair spikes overlap: pairs crossing at 2-15
		-- degrees (0.06 and 0.2 thick), open books 3-45 degrees off flat, and shingles 0.08-0.16 apart, in the open
		if Open then
			Plain(60)
		else
			local Angles = { 2, 4, 8, 15 }
			for Index, Angle in Angles do
				local X = -13.5 + (Index - 1) * 9
				for Row, Thick in { 0.06, 0.2 } do
					local At = Vector3.new(X, 13 - Row * 6, 0)
					local Turn = math.rad(Angle) / 2
					Box(CFrame.new(At) * CFrame.Angles(0, Turn, 0), Vector3.new(1.4, 4.5, Thick))
					Box(CFrame.new(At + Vector3.new(0.35, 0.8, 0)) * CFrame.Angles(0, -Turn, 0), Vector3.new(1.1, 4.5, Thick))
				end
			end
			for Index, Angle in { 3, 8, 20, 45 } do
				local At = Vector3.new(-13.5 + (Index - 1) * 9, -1, 0)
				local Fold = math.rad(Angle)
				for Side = -1, 1, 2 do
					local Along = Vector3.new(Side * math.cos(Fold), 0, math.sin(Fold))
					Box(CFrame.new(At + Along * 1.2) * CFrame.Angles(0, -Side * Fold, 0), Vector3.new(2.4, 4, 0.06))
				end
			end
			for Index, Tilt in { 3, 6, 3, 6 } do
				local X = -13.5 + (Index - 1) * 9
				local Thick = if Index <= 2 then 0.06 else 0.2
				for Card = 0, 3 do
					Box(CFrame.new(X + Card * 0.2, -10.5 + Card * 1.5, 0) * CFrame.Angles(-math.rad(Tilt), 0, 0), Vector3.new(1.6, 3, Thick))
				end
			end
		end
		Look("front", Vector3.new(0, 2, 30), Vector3.new(0, 2, 0), 50)
		Look("pairs", Vector3.new(-9, 10, 9), Vector3.new(-9, 10, 0), 60)
		Look("books", Vector3.new(0, -1, 9), Vector3.new(0, -1, 0), 70)
		Look("shingles", Vector3.new(-9, -8, 6), Vector3.new(-9, -8, 0), 60)
		Look("slant", Vector3.new(10, 6, 12), Vector3.new(0, 4, 0), 45)
	end
	Root.Parent = workspace
	return Layout
end

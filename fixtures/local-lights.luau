-- Local lights' shadows under LightingStyle Realistic, measured in a Roblox client (0.747, quality level
-- 21) in the dark (Brightness, Ambient, OutdoorAmbient and the environment scales 0). Each phase returns
-- its cases: name, the floor's middle (x, y, z), the light (lx, ly, lz) and the camera to see it from
-- (eye, target, fov; straight down from `height` without them) at `exposure`.
--
-- Context.Phase "carriers": shadowed SurfaceLights (Brightness 2, Range 16) facing down from the underside of a
-- 4 x 1 x 4 carrier 8 studs up: invisible, opaque at Angle 30, 60, 90 and 180 (the shadow's apex 7.46,
-- 3.46, 2 and 2 studs behind the face, outside the carrier), opaque with the light's Shadows off or the
-- carrier's CastShadow off, and a 4-stud cube (the apex inside it); then an invisible carrier with an
-- opaque plate between the face and the apex (Angle 60, 90, 180) and one past the apex.
-- Context.Phase "backs": boards before an 8-stud SurfaceLight face (Range 30, facing +Z, no floor), seen from
-- behind (their side turned away from the face) at -2 EV, with Shadows and without: 4 x 4 boards 0.2 thick
-- 1.5 and 3 studs out at Angle 0, 1 and 2 thick at Angle 0, 0.2 thick at Angle 30, 90 and 180.
-- Context.Phase "graze": shadowed and unshadowed PointLights (Brightness 1) 3 studs over white floors of
-- several sizes, Range 120 and 60, seen from above: how much a light's own shadow darkens the floor it
-- grazes (notes/render.md "Local lights", the grazing darkening).
-- Context.Phase "extent" and "parts": shadowed and unshadowed PointLights (Brightness 8, Range 120 but where
-- named) 3 studs over white floors, seen straight down (fov 70) from 136 studs (30 and 60 for Range 16 and 30),
-- what their own shadow darkens:
-- floors 50-180 across under Range 120 and 60, a 2-stud cube 100 or 130 studs out or 100 up beside a floor
-- 80 across, a ring of floor past a gap, the light 1.5 or 6 studs up or 30 studs off the middle, a floor in
-- tiles of 4-30 studs, halves, strips, bands, over a plate, 0.05-16 thick, casting no shadow, turned 45
-- degrees, and Range 16 and 30 (notes/render.md "Local lights", a point light's warped variance shadow map).
--
-- r-object render fixtures/local-lights.luau --lighting-from <a dark place> --context '{"Phase":"graze"}' ...
return function(Context)
	local Phase = Context and Context.Phase or "carriers"
	local Root = Instance.new("Model")
	Root.Name = "LocalLights"

	local function Block(Name, Position, Size, Options)
		Options = Options or {}
		local Part = Instance.new("Part")
		Part.Name = Name
		Part.Anchored = true
		Part.Material = Enum.Material.SmoothPlastic
		Part.Color = Color3.new(1, 1, 1)
		Part.Size = Size
		Part.CFrame = CFrame.new(Position)
		Part.Transparency = Options.Transparency or 0
		Part.CastShadow = Options.CastShadow ~= false
		Part.TopSurface = Enum.SurfaceType.Smooth
		Part.BottomSurface = Enum.SurfaceType.Smooth
		Part.Parent = Root
		return Part
	end
	-- a light on a carrier of `Size` at `Position` (`Kind`, `Face` an Enum.NormalId, `Angle`; `Opaque`: a
	-- white carrier that casts shadows, else an invisible one that casts nothing)
	local function Fixture(Name, Position, Size, Options)
		local Carrier = Block(`{Name}-lamp`, Position, Size, if Options.Opaque then { CastShadow = Options.CastShadow } else { Transparency = 1, CastShadow = false })
		local Light = Instance.new(Options.Kind or "PointLight")
		Light.Range = Options.Range or 16
		Light.Brightness = Options.Brightness or 2
		Light.Color = Color3.new(1, 1, 1)
		Light.Shadows = Options.Shadows == true
		if Options.Kind and Options.Kind ~= "PointLight" then
			Light.Face = Options.Face or Enum.NormalId.Bottom
			Light.Angle = Options.Angle or 90
		end
		Light.Parent = Carrier
		return Light
	end

	local Layout = {}
	if Phase == "carriers" then
		local CASES: { any } = {
			{ Name = "c-open-a90", Angle = 90 },
			{ Name = "c-opaque-a90", Angle = 90, Opaque = true },
			{ Name = "c-opaque-a60", Angle = 60, Opaque = true },
			{ Name = "c-opaque-a30", Angle = 30, Opaque = true },
			{ Name = "c-opaque-a180", Angle = 180, Opaque = true },
			{ Name = "c-opaque-off-a90", Angle = 90, Opaque = true, Shadows = false },
			{ Name = "c-opaque-cast-off-a90", Angle = 90, Opaque = true, CastShadow = false },
			{ Name = "c-cube-a90", Angle = 90, Opaque = true, Cube = true },
			-- a 6 x 0.2 x 6 plate `Plate` studs over the face (8 up), the carrier invisible
			{ Name = "c-plate-a60", Angle = 60, Plate = 1 },
			{ Name = "c-plate-a90", Angle = 90, Plate = 1 },
			{ Name = "c-plate-a180", Angle = 180, Plate = 1 },
			{ Name = "c-plate-past-a90", Angle = 90, Plate = 3 },
		}
		for Index, Case in CASES do
			local Origin = Vector3.new((Index - 1) * 100, 0, 0)
			Block(`Floor-{Case.Name}`, Origin + Vector3.new(0, -0.5, 0), Vector3.new(60, 1, 60))
			local Size = if Case.Cube then Vector3.new(4, 4, 4) else Vector3.new(4, 1, 4)
			Fixture(Case.Name, Origin + Vector3.new(0, 8 + Size.Y / 2, 0), Size, { Kind = "SurfaceLight", Angle = Case.Angle, Opaque = Case.Opaque, CastShadow = Case.CastShadow, Shadows = Case.Shadows ~= false })
			if Case.Plate then
				Block(`Plate-{Case.Name}`, Origin + Vector3.new(0, 8 + Case.Plate, 0), Vector3.new(6, 0.2, 6))
			end
			table.insert(Layout, { name = Case.Name, x = Origin.X, y = Origin.Y, z = Origin.Z, lx = Origin.X, ly = 8, lz = Origin.Z, eye = { Origin.X, 18, Origin.Z - 30 }, target = { Origin.X, 0, Origin.Z + 3 }, fov = 50 })
		end
	elseif Phase == "backs" then
		local CASES: { any } = {
			{ Name = "b-d1.5", Distance = 1.5, Angle = 0 },
			{ Name = "b-d3", Distance = 3, Angle = 0 },
			{ Name = "b-t1", Distance = 1.5, Angle = 0, Thick = 1 },
			{ Name = "b-t2", Distance = 1.5, Angle = 0, Thick = 2 },
			{ Name = "b-a30", Distance = 1.5, Angle = 30 },
			{ Name = "b-a90", Distance = 1.5, Angle = 90 },
			{ Name = "b-a180", Distance = 1.5, Angle = 180 },
		}
		local Index = 0
		for _, Case in CASES do
			for _, Shadows in { false, true } do
				local Name = Case.Name .. (if Shadows then "-s" else "")
				local Origin = Vector3.new(Index * 100, 20, 0)
				Index += 1
				Fixture(Name, Origin + Vector3.new(0, 0, -0.5), Vector3.new(8, 8, 1), { Kind = "SurfaceLight", Face = Enum.NormalId.Back, Angle = Case.Angle, Range = 30, Shadows = Shadows })
				-- its near side where the 0.2-stud board's is (light-surface-back: that board's centre `Distance` out)
				local Thick = Case.Thick or 0.2
				local Board = Origin + Vector3.new(0, 0, Case.Distance + (Thick - 0.2) / 2)
				Block(`Board-{Name}`, Board, Vector3.new(4, 4, Thick))
				local Back = Board + Vector3.new(0, 0, Thick / 2)
				table.insert(Layout, { name = Name, x = Back.X, y = Back.Y, z = Back.Z, lx = Origin.X, ly = Origin.Y, lz = Origin.Z, eye = { Back.X + 3, Back.Y + 2, Back.Z + 30 }, target = { Back.X, Back.Y, Back.Z }, fov = 20, exposure = -2 })
			end
		end
	elseif Phase == "graze" then
		local CASES: { any } = {
			{ Range = 120, Half = 30 },
			{ Range = 120, Half = 40 },
			{ Range = 120, Half = 50 },
			{ Range = 120, Half = 60 },
			{ Range = 120, Half = 72 },
			{ Range = 120, Half = 90 },
			{ Range = 60, Half = 30 },
			{ Range = 60, Half = 50 },
		}
		local Index = 0
		for _, Case in CASES do
			for _, Shadows in { false, true } do
				local Name = `g-r{Case.Range}-h{Case.Half}` .. (if Shadows then "-s" else "")
				local Origin = Vector3.new(Index * 300, 0, 3000)
				Index += 1
				Block(`Floor-{Name}`, Origin + Vector3.new(0, -0.5, 0), Vector3.new(Case.Half * 2, 1, Case.Half * 2))
				local At = Origin + Vector3.new(0, 3, 0)
				Fixture(Name, At, Vector3.new(1, 1, 1), { Range = Case.Range, Brightness = 1, Shadows = Shadows })
				table.insert(Layout, { name = Name, x = Origin.X, y = Origin.Y, z = Origin.Z, lx = At.X, ly = At.Y, lz = At.Z, height = math.max(Case.Half, 40) * 1.45 + 6, fov = 70, half = Case.Half })
			end
		end
	elseif Phase == "extent" then
		-- what sets how far a shadowed PointLight's grazing darkening reaches: floors of several sizes under
		-- Range 120 and 60, and floors 80 across with a 2-stud cube 100 or 130 studs out or 100 up, with a
		-- ring of floor past a 6-stud gap, a floor 180 across in 3 x 3 tiles, 4 thick or turned 45 degrees,
		-- the light 1.5 or 6 studs up, or 30 studs off the floor's middle
		local CASES: { any } = {
			{ Name = "r120-h90", Range = 120, Half = 90 },
			{ Name = "r120-h72", Range = 120, Half = 72 },
			{ Name = "r120-h60", Range = 120, Half = 60 },
			{ Name = "r120-h50", Range = 120, Half = 50 },
			{ Name = "r120-h40", Range = 120, Half = 40 },
			{ Name = "r120-h30", Range = 120, Half = 30 },
			{ Name = "r60-h50", Range = 60, Half = 50 },
			{ Name = "r60-h40", Range = 60, Half = 40 },
			{ Name = "r60-h30", Range = 60, Half = 30 },
			{ Name = "r60-h25", Range = 60, Half = 25 },
			{ Name = "h40-cube100", Range = 120, Half = 40, Cube = Vector3.new(100, 1, 0) },
			{ Name = "h40-cube100-nocast", Range = 120, Half = 40, Cube = Vector3.new(100, 1, 0), CubeCast = false },
			{ Name = "h40-cubeup", Range = 120, Half = 40, Cube = Vector3.new(0, 103, 0) },
			{ Name = "h40-cube130", Range = 120, Half = 40, Cube = Vector3.new(130, 1, 0) },
			{ Name = "h40-ring", Range = 120, Half = 40, Ring = 46 },
			{ Name = "h90-tiles", Range = 120, Half = 90, Tiles = 3 },
			{ Name = "h90-up1.5", Range = 120, Half = 90, Up = 1.5 },
			{ Name = "h90-up6", Range = 120, Half = 90, Up = 6 },
			{ Name = "h90-thick4", Range = 120, Half = 90, Thick = 4 },
			{ Name = "h90-turn45", Range = 120, Half = 90, Turn = 45 },
			{ Name = "h40-off30", Range = 120, Half = 40, Off = 30 },
		}
		local Index = 0
		for _, Case in CASES do
			for _, Shadows in { false, true } do
				local Name = `e-{Case.Name}` .. (if Shadows then "-s" else "")
				local Origin = Vector3.new(Index * 500, 0, 6000)
				Index += 1
				local Half, Thick = Case.Half, Case.Thick or 1
				local function Floor(Suffix, Centre, Size)
					local Part = Block(`Floor-{Name}{Suffix}`, Origin + Centre + Vector3.new(0, -Thick / 2, 0), Vector3.new(Size.X, Thick, Size.Y))
					if Case.Turn then
						Part.CFrame = Part.CFrame * CFrame.Angles(0, math.rad(Case.Turn), 0)
					end
				end
				if Case.Tiles then
					local Side = Half * 2 / Case.Tiles
					for I = 0, Case.Tiles - 1 do
						for J = 0, Case.Tiles - 1 do
							Floor(`-{I}{J}`, Vector3.new(-Half + Side * (I + 0.5), 0, -Half + Side * (J + 0.5)), Vector2.new(Side, Side))
						end
					end
				else
					Floor("", Vector3.zero, Vector2.new(Half * 2, Half * 2))
				end
				if Case.Ring then
					-- four strips from Ring to 90 studs out, past a gap round the floor
					local Width = 90 - Case.Ring
					for _, Sign in { -1, 1 } do
						Floor(`-x{Sign}`, Vector3.new(Sign * (Case.Ring + Width / 2), 0, 0), Vector2.new(Width, 180))
						Floor(`-z{Sign}`, Vector3.new(0, 0, Sign * (Case.Ring + Width / 2)), Vector2.new(Case.Ring * 2, Width))
					end
				end
				if Case.Cube then
					Block(`Cube-{Name}`, Origin + Case.Cube, Vector3.new(2, 2, 2), { CastShadow = Case.CubeCast })
				end
				local At = Origin + Vector3.new(-(Case.Off or 0), Case.Up or 3, 0)
				Fixture(Name, At, Vector3.new(1, 1, 1), { Range = Case.Range, Brightness = 8, Shadows = Shadows })
				table.insert(Layout, { name = Name, x = Origin.X, y = Origin.Y, z = Origin.Z, lx = At.X, ly = At.Y, lz = At.Z, eye = { Origin.X, 136, Origin.Z - 0.01 }, target = { Origin.X, 0, Origin.Z }, fov = 70, half = Half })
			end
		end
	elseif Phase == "parts" then
		-- the same darkening on floors made of several parts: tiles of 4, 8, 16 and 30 studs (corners on the
		-- light and half a tile off), a floor in two halves, a centre 80 across with a ring of strips round
		-- it, strips 10 wide along and across the view, a floor 80 across over a plate reaching 90 out, the
		-- floor 0.05, 0.2 and 16 thick, one casting no shadow, and full floors at Range 16 and 30
		local CASES: { any } = {
			{ Name = "full", Range = 120 },
			{ Name = "tile4", Range = 120, Tile = 4, Half = 88 },
			{ Name = "tile8", Range = 120, Tile = 8, Half = 88 },
			{ Name = "tile16", Range = 120, Tile = 16, Half = 88 },
			{ Name = "tile30", Range = 120, Tile = 30 },
			{ Name = "tile16-off", Range = 120, Tile = 16, Half = 88, Shift = 8 },
			{ Name = "tile8-off", Range = 120, Tile = 8, Half = 88, Shift = 4 },
			{ Name = "halves", Range = 120, Pieces = { { -90, 0, -90, 90 }, { 0, 90, -90, 90 } } },
			{ Name = "ring40", Range = 120, Pieces = { { -40, 40, -40, 40 }, { 40, 90, -90, 90 }, { -90, -40, -90, 90 }, { -40, 40, 40, 90 }, { -40, 40, -90, -40 } } },
			{ Name = "stripx", Range = 120, Pieces = { { -90, 90, -5, 5 } } },
			{ Name = "band40", Range = 120, Pieces = { { 40, 50, -90, 90 }, { -50, -40, -90, 90 } } },
			{ Name = "plate", Range = 120, Pieces = { { -40, 40, -40, 40 } }, Plate = true },
			{ Name = "thin005", Range = 120, Thick = 0.05 },
			{ Name = "thin02", Range = 120, Thick = 0.2 },
			{ Name = "thick16", Range = 120, Thick = 16 },
			{ Name = "nocast", Range = 120, NoCast = true },
			{ Name = "r30", Range = 30, Half = 40, Height = 60 },
			{ Name = "r16", Range = 16, Half = 30, Height = 30 },
			{ Name = "r16-up1", Range = 16, Half = 30, Up = 1, Height = 30 },
		}
		local Index = 0
		for _, Case in CASES do
			for _, Shadows in { false, true } do
				local Name = `f-{Case.Name}` .. (if Shadows then "-s" else "")
				local Origin = Vector3.new(Index * 500, 0, 7000)
				Index += 1
				local Half, Thick = Case.Half or 90, Case.Thick or 1
				local function Piece(Suffix, X0, X1, Z0, Z1, Y)
					local Part = Block(`Floor-{Name}{Suffix}`, Origin + Vector3.new((X0 + X1) / 2, (Y or 0) - Thick / 2, (Z0 + Z1) / 2), Vector3.new(X1 - X0, Thick, Z1 - Z0), { CastShadow = not Case.NoCast })
					return Part
				end
				if Case.Tile then
					local Shift = Case.Shift or 0
					local Count = math.floor(2 * Half / Case.Tile + 0.5)
					for I = 0, Count - 1 do
						for J = 0, Count - 1 do
							local X0, Z0 = -Half + Shift + I * Case.Tile, -Half + Shift + J * Case.Tile
							Piece(`-{I}-{J}`, X0, X0 + Case.Tile, Z0, Z0 + Case.Tile)
						end
					end
				elseif Case.Pieces then
					for I, P in Case.Pieces do
						Piece(`-{I}`, P[1], P[2], P[3], P[4])
					end
					if Case.Plate then
						Block(`Plate-{Name}`, Origin + Vector3.new(0, -2, 0), Vector3.new(180, 0.5, 180))
					end
				else
					Piece("", -Half, Half, -Half, Half)
				end
				local At = Origin + Vector3.new(0, Case.Up or 3, 0)
				Fixture(Name, At, Vector3.new(1, 1, 1), { Range = Case.Range, Brightness = 8, Shadows = Shadows })
				table.insert(Layout, { name = Name, x = Origin.X, y = Origin.Y, z = Origin.Z, lx = At.X, ly = At.Y, lz = At.Z, eye = { Origin.X, Case.Height or 136, Origin.Z - 0.01 }, target = { Origin.X, 0, Origin.Z }, fov = 70, half = Half })
			end
		end
	end
	Root.Parent = workspace
	return Layout
end

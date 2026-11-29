-- ForceField at its worst: views filled with ForceField parts whose picture is their alpha alone, over black and
-- white Neon stripes, where an error in the alpha, in the depth behind or in what glows through shows at once.
--
--   gaps      blocks 0.005 to 1 stud before the stripes, at Transparency 0, 0.5 and -0.5, seen face on, from 60
--             degrees off and from 12 to 100 studs
--   rims      thin slabs turned 0 to 86 degrees off the view, and balls, 20 studs before the stripes
--   panes     panes 0.1-0.4 studs before Neon tiles whose light lies 3 % under to 12 % over the bloom's threshold
--             once seen through them
--
-- Context.Seed (1 by default) picks the gaps, the turns and the colours; Context.Control "plain" builds the same
-- parts of SmoothPlastic at the same Transparency (at least 0), so what differs there is not ForceField. Returns the
-- views and the one arm, "dark" (no light at all: ForceField and Neon take none).
--
-- Measured in a Roblox client (0.747) at 1644 x 1116 and graphics quality 21.
return function(Context)
	local Phase = Context and Context.Phase or "gaps"
	local Plain = Context and Context.Control == "plain"
	local Root = Instance.new("Model")
	Root.Name = "ForceFieldWalls"
	local Draw = Random.new(Context and Context.Seed or 1)

	local function Box(CF, Size, Material, Colour, Transparency, Shape)
		local Part = Instance.new("Part")
		Part.Anchored = true
		Part.CanCollide = false
		Part.CastShadow = false
		Part.Material = Material
		Part.TopSurface = Enum.SurfaceType.Smooth
		Part.BottomSurface = Enum.SurfaceType.Smooth
		Part.Color = Colour
		if Shape then
			Part.Shape = Shape
		end
		Part.Transparency = Transparency or 0
		Part.Size = Size
		Part.CFrame = if typeof(CF) == "Vector3" then CFrame.new(CF) else CF
		Part.Parent = Root
		return Part
	end
	local function Field(CF, Size, Colour, Transparency, Shape)
		if Plain then
			return Box(CF, Size, Enum.Material.SmoothPlastic, Colour, math.max(Transparency, 0), Shape)
		end
		return Box(CF, Size, Enum.Material.ForceField, Colour, Transparency, Shape)
	end
	-- black and white stripes `Width` studs wide facing +Z, their front at Z
	local function Stripes(Z, Width, Count, Height)
		for Index = 1, Count do
			Box(Vector3.new((Index - (Count + 1) / 2) * Width, 0, Z - 1), Vector3.new(Width, Height, 2), Enum.Material.Neon, if Index % 2 == 1 then Color3.new(0, 0, 0) else Color3.new(1, 1, 1))
		end
	end
	local COLOURS = { Color3.new(1, 1, 1), Color3.fromRGB(140, 177, 121), Color3.fromRGB(80, 160, 255), Color3.fromRGB(255, 170, 0) }

	local Layout = { root = Root, views = {}, arms = { { name = "dark", lighting = {} } }, base = { Brightness = 0, Ambient = { 0, 0, 0 }, OutdoorAmbient = { 0, 0, 0 }, EnvironmentDiffuseScale = 0, EnvironmentSpecularScale = 0, GlobalShadows = false, FogColor = { 0, 0, 0 } } }
	local function Look(Name, Eye, Target, Fov)
		table.insert(Layout.views, { name = Name, eye = Eye, target = Target, fov = Fov })
	end

	if Phase == "gaps" then
		Stripes(0, 1.7, 22, 40)
		for Row = 0, 15 do
			for Column = 0, 11 do
				local Gap = if Draw:NextNumber() < 0.75 then Draw:NextNumber(0.005, 0.36) else Draw:NextNumber(0.36, 1)
				local Thick = Draw:NextNumber(0.02, 1.5)
				local Transparency = ({ 0, 0, 0.5, -0.5 })[Draw:NextInteger(1, 4)]
				Field(Vector3.new((Column - 5.5) * 2.9, (Row - 7.5) * 1.5, Gap + Thick / 2), Vector3.new(2.6, 1.2, Thick), COLOURS[Draw:NextInteger(1, #COLOURS)], Transparency)
			end
		end
		Look("front", Vector3.new(0, 0, 30), Vector3.new(0, 0, 0), 40)
		Look("near", Vector3.new(1.3, -0.7, 12), Vector3.new(0.4, 0.3, 0), 40)
		Look("far", Vector3.new(-6, 4, 100), Vector3.new(0, 0, 0), 12)
		Look("oblique", Vector3.new(26, 3, 15), Vector3.new(0, 0, 0), 40)
		Look("steep", Vector3.new(4, -24, 9), Vector3.new(0, 0, 0), 40)
	elseif Phase == "rims" then
		Stripes(-20, 2.3, 34, 90)
		for Row = 0, 5 do
			for Column = 0, 9 do
				local At = Vector3.new((Column - 4.5) * 3.2, (Row - 2.5) * 3.6, 0)
				local Transparency = ({ 0, 0, 0.4, -0.5 })[Draw:NextInteger(1, 4)]
				local Colour = COLOURS[Draw:NextInteger(1, #COLOURS)]
				if Row % 3 == 2 then
					Field(At, Vector3.one * Draw:NextNumber(1.4, 2.8), Colour, Transparency, Enum.PartType.Ball)
				else
					local Turn = math.rad(Draw:NextNumber(0, 86))
					local About = math.rad(Draw:NextNumber(0, 360))
					Field(CFrame.new(At) * CFrame.Angles(0, 0, About) * CFrame.Angles(Turn, 0, 0), Vector3.new(2.6, 3, 0.02), Colour, Transparency)
				end
			end
		end
		Look("front", Vector3.new(0, 0, 34), Vector3.new(0, 0, 0), 38)
		Look("near", Vector3.new(2, 1, 14), Vector3.new(1, 0, 0), 45)
		Look("side", Vector3.new(16, 6, 24), Vector3.new(0, 0, 0), 40)
		Look("far", Vector3.new(-20, 10, 90), Vector3.new(0, 0, 0), 14)
	else
		Box(Vector3.new(0, 0, -2), Vector3.new(80, 60, 1), Enum.Material.Neon, Color3.new(0, 0, 0))
		for Row = 0, 6 do
			for Column = 0, 10 do
				local At = Vector3.new((Column - 5) * 3, (Row - 3) * 3, 0)
				Box(At, Vector3.new(1.2, 1.2, 0.2), Enum.Material.Neon, Color3.fromRGB(Draw:NextInteger(152, 190), Draw:NextInteger(150, 190), Draw:NextInteger(120, 185)))
				Field(At + Vector3.new(0, 0, 0.1 + Draw:NextNumber(0.1, 0.4) + 0.05), Vector3.new(2.2, 2.2, 0.1), COLOURS[Draw:NextInteger(1, #COLOURS)], ({ 0, 0.5, 0.8 })[Draw:NextInteger(1, 3)])
			end
		end
		Look("front", Vector3.new(0, 0, 40), Vector3.new(0, 0, 0), 32)
		Look("near", Vector3.new(1, 1, 16), Vector3.new(0, 0, 0), 40)
		Look("side", Vector3.new(20, 4, 24), Vector3.new(0, 0, 0), 36)
	end
	Root.Parent = workspace
	return Layout
end

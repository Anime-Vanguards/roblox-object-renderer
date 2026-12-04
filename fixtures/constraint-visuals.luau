-- What a Roblox client draws of each constraint class (notes/render.md "Constraints"). Each case's attachments sit on
-- invisible 1-stud blocks 4 studs apart (the attachment points 3 studs apart along X), against a grey wall behind and
-- a grey floor below, and is seen through telephoto views from the front (from -Z) and from above that frame 6 studs
-- high (Camera.FieldOfView is held to 1 degree or more, so 159.86 px a stud at 1116 px). Every case is Visible and
-- Really red unless it says otherwise; the cases vary the size properties, turn an attachment, offset the second
-- block, disable the constraint or leave Attachment1 unset, and include the classes a client draws nothing of.
--
-- Measured in a Roblox client (0.747) at 1644 x 1116 and graphics quality 21, under Future lighting with GlobalShadows
-- (`base`); Studio 0.749's edit view draws the same pixels. Returns { root, views, base }.
return function(Context)
	local Root = Instance.new("Model")
	Root.Name = "ConstraintVisuals"
	local RED = BrickColor.new("Really red")
	-- { name, class, properties, second block's offset, attachment 0's turn, attachment 1's turn, "noA1" }
	local CASES = {
		{ "hinge", "HingeConstraint", { Color = RED } },
		{ "hinge-r5", "HingeConstraint", { Color = RED, Radius = 0.5 } },
		{ "ball", "BallSocketConstraint", { Color = RED } },
		{ "ball-r5", "BallSocketConstraint", { Color = RED, Radius = 0.5 } },
		{ "prism", "PrismaticConstraint", { Color = RED } },
		{ "prism-s5", "PrismaticConstraint", { Color = RED, Size = 0.5 } },
		{ "cyl", "CylindricalConstraint", { Color = RED } },
		{ "cyl-s5", "CylindricalConstraint", { Color = RED, Size = 0.5 } },
		{ "rigid", "RigidConstraint", { Color = RED } },
		{ "rod", "RodConstraint", { Color = RED } },
		{ "rod-t3", "RodConstraint", { Color = RED, Thickness = 0.3 } },
		{ "rope", "RopeConstraint", { Color = RED, Length = 5 } },
		{ "rope-t3", "RopeConstraint", { Color = RED, Length = 5, Thickness = 0.3 } },
		{ "rope-taut", "RopeConstraint", { Color = RED, Length = 3 } },
		{ "rope-short", "RopeConstraint", { Color = RED, Length = 2 } },
		{ "rope-rise", "RopeConstraint", { Color = RED, Length = 5 }, Vector3.new(0, 1.5, 0) },
		{ "spring", "SpringConstraint", { Color = RED } },
		{ "spring-big", "SpringConstraint", { Color = RED, Radius = 1, Coils = 2.5, Thickness = 0.2 } },
		{ "spring-turned", "SpringConstraint", { Color = RED, Radius = 1, Coils = 2.5, Thickness = 0.2 }, nil, CFrame.Angles(math.rad(90), 0, 0), CFrame.Angles(math.rad(90), 0, 0) },
		{ "spring-a1turned", "SpringConstraint", { Color = RED, Radius = 1, Coils = 2.5, Thickness = 0.2 }, nil, nil, CFrame.Angles(math.rad(90), 0, 0) },
		{ "spring-diag", "SpringConstraint", { Color = RED, Radius = 0.6, Coils = 3, Thickness = 0.15 }, Vector3.new(0, 1.5, 1) },
		{ "universal", "UniversalConstraint", { Color = RED, Radius = 0.5 } },
		{ "torsion", "TorsionSpringConstraint", { Color = RED, Radius = 1 } },
		{ "slidingball", "SlidingBallConstraint", {} },
		{ "plane", "PlaneConstraint", { Color = RED } },
		{ "hinge-turned", "HingeConstraint", { Color = RED, Radius = 0.3 }, nil, CFrame.Angles(0, 0, math.rad(30)), CFrame.Angles(0, 0, math.rad(-30)) },
		{ "prism-turned", "PrismaticConstraint", { Color = RED, Size = 0.4 }, nil, CFrame.Angles(math.rad(30), 0, 0), CFrame.Angles(math.rad(30), 0, 0) },
		{ "rigid-turned", "RigidConstraint", { Color = RED }, Vector3.new(0, 1, 0), CFrame.Angles(0, math.rad(90), 0) },
		{ "rigid-flip", "RigidConstraint", { Color = RED }, nil, CFrame.Angles(0, math.rad(180), 0), CFrame.Angles(0, math.rad(180), 0) },
		{ "cyl-turned", "CylindricalConstraint", { Color = RED, Size = 0.5 }, nil, CFrame.Angles(math.rad(45), 0, 0), CFrame.Angles(math.rad(45), 0, 0) },
		{ "cyl-a0turned", "CylindricalConstraint", { Color = RED, Size = 0.5 }, nil, CFrame.Angles(0, 0, math.rad(30)) },
		{ "hinge-disabled", "HingeConstraint", { Color = RED, Radius = 0.3, Enabled = false } },
		{ "rope-disabled", "RopeConstraint", { Color = RED, Length = 5, Enabled = false } },
		{ "hinge-noa1", "HingeConstraint", { Color = RED, Radius = 0.3 }, nil, nil, nil, "noA1" },
		{ "rope-noa1", "RopeConstraint", { Color = RED, Length = 5 }, nil, nil, nil, "noA1" },
		{ "ball-a1turned", "BallSocketConstraint", { Color = RED, Radius = 0.5 }, nil, nil, CFrame.Angles(0, 0, math.rad(45)) },
		{ "prism-offset", "PrismaticConstraint", { Color = RED, Size = 0.2 }, Vector3.new(0, 1, 0) },
		{ "rod-offset", "RodConstraint", { Color = RED, Thickness = 0.2 }, Vector3.new(0, 1, 1) },
		{ "spring-a0up", "SpringConstraint", { Color = RED, Radius = 0.8, Coils = 2, Thickness = 0.15 }, nil, CFrame.Angles(0, 0, math.rad(90)) },
	}
	local FOV = math.deg(2 * math.atan(3 / 400))
	local Layout = {
		root = Root,
		views = {},
		base = {
			Technology = "Future",
			GlobalShadows = true,
			ClockTime = 14,
			Brightness = 2,
			Ambient = { 70, 70, 70 },
			OutdoorAmbient = { 128, 128, 128 },
			GeographicLatitude = 0,
		},
	}
	local function Block(Name: string, Where: CFrame, Size: Vector3, Colour: Color3, Transparency: number?): Part
		local Item = Instance.new("Part")
		Item.Name = Name
		Item.Anchored = true
		Item.Size = Size
		Item.CFrame = Where
		Item.Color = Colour
		Item.Transparency = Transparency or 0
		Item.TopSurface = Enum.SurfaceType.Smooth
		Item.BottomSurface = Enum.SurfaceType.Smooth
		Item.Material = Enum.Material.SmoothPlastic
		Item.CastShadow = Transparency == nil
		Item.Parent = Root
		return Item
	end
	for Index, Case in CASES do
		local At = Vector3.new(20000 + (Index - 1) * 60, 50, 0)
		Block(Case[1] .. "-wall", CFrame.new(At + Vector3.new(0, 0, 20)), Vector3.new(30, 30, 1), Color3.fromRGB(128, 128, 128))
		Block(Case[1] .. "-floor", CFrame.new(At - Vector3.new(0, 20, 0)), Vector3.new(30, 1, 30), Color3.fromRGB(128, 128, 128))
		local A = Block(Case[1] .. "-A", CFrame.new(At - Vector3.new(2, 0, 0)), Vector3.one, Color3.fromRGB(200, 200, 200), 1)
		local B = Block(Case[1] .. "-B", CFrame.new(At + Vector3.new(2, 0, 0) + (Case[4] or Vector3.zero)), Vector3.one, Color3.fromRGB(200, 200, 200), 1)
		local A0 = Instance.new("Attachment")
		A0.Name = "A0"
		A0.CFrame = CFrame.new(0.5, 0, 0) * (Case[5] or CFrame.identity)
		A0.Parent = A
		local A1 = Instance.new("Attachment")
		A1.Name = "A1"
		A1.CFrame = CFrame.new(-0.5, 0, 0) * (Case[6] or CFrame.identity)
		A1.Parent = B
		-- (a script cannot make a SlidingBallConstraint: Instance.new refuses it; one saved in a place draws nothing)
		local Made, Constraint = pcall(Instance.new, Case[2])
		if Made then
			Constraint.Name = Case[1]
			Constraint.Attachment0 = A0
			if Case[7] ~= "noA1" then
				Constraint.Attachment1 = A1
			end
			for Key, Value in Case[3] do
				Constraint[Key] = Value
			end
			Constraint.Visible = true
			Constraint.Parent = A
		end
		table.insert(Layout.views, { name = Case[1], eye = At + Vector3.new(0, 0, -400), target = At, fov = FOV })
		table.insert(Layout.views, { name = Case[1] .. "-top", eye = At + Vector3.new(0, 400, -0.5), target = At, fov = FOV })
	end
	Root.Parent = workspace
	return Layout
end

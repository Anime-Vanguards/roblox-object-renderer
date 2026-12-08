-- Characters (tools/board/README.md): R6 and R15-layout rigs built from Parts, each with a Humanoid, BodyColors (applied
-- by the engine, not by this script), a face decal, an optional ShirtGraphic and hat, posed by turning limbs about
-- their joints, and scaled by Model:ScaleTo. Context.rigs lists them; Context.world adds anything else.
local R6 = {
	-- name, size, centre (feet at y = 0), the joint a limb turns about and the limb (Context pose key) it belongs to
	{ "Torso", { 2, 2, 1 }, { 0, 3, 0 } },
	{ "Head", { 2, 1, 1 }, { 0, 4.5, 0 } },
	{ "Left Arm", { 1, 2, 1 }, { -1.5, 3, 0 }, { -1.5, 3.5, 0 }, "LeftArm" },
	{ "Right Arm", { 1, 2, 1 }, { 1.5, 3, 0 }, { 1.5, 3.5, 0 }, "RightArm" },
	{ "Left Leg", { 1, 2, 1 }, { -0.5, 1, 0 }, { -0.5, 2, 0 }, "LeftLeg" },
	{ "Right Leg", { 1, 2, 1 }, { 0.5, 1, 0 }, { 0.5, 2, 0 }, "RightLeg" },
}
local R15 = {
	{ "LowerTorso", { 2, 0.4, 1 }, { 0, 2.8, 0 } },
	{ "UpperTorso", { 2, 1.6, 1 }, { 0, 3.8, 0 } },
	{ "Head", { 1.2, 1.2, 1.2 }, { 0, 5.2, 0 } },
	{ "LeftUpperArm", { 1, 1.2, 1 }, { -1.5, 4, 0 }, { -1.5, 4.5, 0 }, "LeftArm" },
	{ "LeftLowerArm", { 1, 1.1, 1 }, { -1.5, 2.85, 0 }, { -1.5, 4.5, 0 }, "LeftArm" },
	{ "LeftHand", { 1, 0.3, 1 }, { -1.5, 2.15, 0 }, { -1.5, 4.5, 0 }, "LeftArm" },
	{ "RightUpperArm", { 1, 1.2, 1 }, { 1.5, 4, 0 }, { 1.5, 4.5, 0 }, "RightArm" },
	{ "RightLowerArm", { 1, 1.1, 1 }, { 1.5, 2.85, 0 }, { 1.5, 4.5, 0 }, "RightArm" },
	{ "RightHand", { 1, 0.3, 1 }, { 1.5, 2.15, 0 }, { 1.5, 4.5, 0 }, "RightArm" },
	{ "LeftUpperLeg", { 1, 1.2, 1 }, { -0.5, 2, 0 }, { -0.5, 2.6, 0 }, "LeftLeg" },
	{ "LeftLowerLeg", { 1, 1.1, 1 }, { -0.5, 0.85, 0 }, { -0.5, 2.6, 0 }, "LeftLeg" },
	{ "LeftFoot", { 1, 0.3, 1 }, { -0.5, 0.15, 0 }, { -0.5, 2.6, 0 }, "LeftLeg" },
	{ "RightUpperLeg", { 1, 1.2, 1 }, { 0.5, 2, 0 }, { 0.5, 2.6, 0 }, "RightLeg" },
	{ "RightLowerLeg", { 1, 1.1, 1 }, { 0.5, 0.85, 0 }, { 0.5, 2.6, 0 }, "RightLeg" },
	{ "RightFoot", { 1, 0.3, 1 }, { 0.5, 0.15, 0 }, { 0.5, 2.6, 0 }, "RightLeg" },
}

local function rig(spec)
	local layout = spec.type == "R15" and R15 or R6
	local model = Instance.new("Model")
	model.Name = spec.name or "Rig"
	local root = CFrame.new(spec.at[1], spec.at[2], spec.at[3]) * CFrame.Angles(0, math.rad(spec.yaw or 0), 0)
	local pose = spec.pose or {}
	local parts = {}
	for _, row in layout do
		local name, size, centre, joint, limb = row[1], row[2], row[3], row[4], row[5]
		local part = Instance.new("Part")
		part.Name = name
		part.Anchored = true
		part.Size = Vector3.new(size[1], size[2], size[3])
		part.Material = Enum.Material.Plastic
		part.TopSurface = Enum.SurfaceType.Smooth
		part.BottomSurface = Enum.SurfaceType.Smooth
		local cf = CFrame.new(centre[1], centre[2], centre[3])
		local turn = limb and pose[limb]
		if turn and joint then
			local j = CFrame.new(joint[1], joint[2], joint[3])
			cf = j * CFrame.Angles(math.rad(turn[1]), math.rad(turn[2]), math.rad(turn[3])) * j:Inverse() * cf
		end
		part.CFrame = root * cf
		part.Parent = model
		parts[name] = part
	end
	local head = parts.Head
	local mesh = Instance.new("SpecialMesh")
	mesh.MeshType = Enum.MeshType.Head
	mesh.Scale = spec.type == "R15" and Vector3.new(1, 1, 1) or Vector3.new(1.25, 1.25, 1.25)
	mesh.Parent = head
	if spec.face ~= false then
		local face = Instance.new("Decal")
		face.Name = "face"
		face.Texture = spec.face or "rbxasset://textures/face.png"
		face.Face = Enum.NormalId.Front
		face.Parent = head
	end
	local hrp = Instance.new("Part")
	hrp.Name = "HumanoidRootPart"
	hrp.Anchored = true
	hrp.Transparency = 1
	hrp.Size = Vector3.new(2, 2, 1)
	hrp.CFrame = root * CFrame.new(0, spec.type == "R15" and 3.3 or 3, 0)
	hrp.Parent = model
	model.PrimaryPart = hrp
	if spec.humanoid ~= false then
		local humanoid = Instance.new("Humanoid")
		humanoid.RigType = spec.type == "R15" and Enum.HumanoidRigType.R15 or Enum.HumanoidRigType.R6
		for _, pair in spec.humanoidProps or {} do
			(humanoid :: any)[pair[1]] = board.value(pair[2])
		end
		humanoid.Parent = model
	end
	if spec.colors then
		local colors = Instance.new("BodyColors")
		for _, pair in spec.colors do
			(colors :: any)[pair[1]] = board.value(pair[2])
		end
		colors.Parent = model
	end
	if spec.graphic then
		local graphic = Instance.new("ShirtGraphic")
		graphic.Graphic = spec.graphic
		graphic.Parent = model
	end
	if spec.hat then
		local handle = Instance.new("Part")
		handle.Name = "Handle"
		handle.Anchored = true
		handle.Size = Vector3.new(2, 1, 2)
		handle.Color = board.value(spec.hat.color or { ["$c3"] = { 0.2, 0.2, 0.25 } })
		handle.CFrame = head.CFrame * CFrame.new(0, 0.8, 0)
		local hatMesh = Instance.new("SpecialMesh")
		hatMesh.MeshType = Enum.MeshType.FileMesh
		hatMesh.MeshId = spec.hat.mesh or "rbxasset://avatar/heads/headA.mesh"
		hatMesh.Scale = Vector3.new(1.3, 0.6, 1.3)
		hatMesh.Parent = handle
		local accessory = Instance.new("Accessory")
		handle.Parent = accessory
		accessory.Parent = model
	end
	model.Parent = workspace
	if spec.scale and spec.scale ~= 1 then
		model:ScaleTo(spec.scale)
	end
	return model
end

return function(Context)
	board.world(Context)
	for _, spec in Context.rigs or {} do
		rig(spec)
	end
end

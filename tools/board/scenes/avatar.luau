-- Avatars (tools/board/README.md): R6 and R15-layout rigs built from Parts, as scenes/character.luau builds them, dressed
-- and posed further: Shirt, Pants and ShirtGraphic, accessories at the usual places, a face decal with its own
-- properties, head shapes, properties on every body part, and R15 elbows and knees bent apart from the whole limb.
-- Context.rigs lists them (fields below); Context.world adds anything else. Every image is Roblox's own content.
local R6 = {
	-- name, size, centre (feet at y = 0), the joint a limb turns about and the limb (pose key) it belongs to
	{ "Torso", { 2, 2, 1 }, { 0, 3, 0 } },
	{ "Head", { 2, 1, 1 }, { 0, 4.5, 0 } },
	{ "Left Arm", { 1, 2, 1 }, { -1.5, 3, 0 }, { -1.5, 3.5, 0 }, "LeftArm" },
	{ "Right Arm", { 1, 2, 1 }, { 1.5, 3, 0 }, { 1.5, 3.5, 0 }, "RightArm" },
	{ "Left Leg", { 1, 2, 1 }, { -0.5, 1, 0 }, { -0.5, 2, 0 }, "LeftLeg" },
	{ "Right Leg", { 1, 2, 1 }, { 0.5, 1, 0 }, { 0.5, 2, 0 }, "RightLeg" },
}
-- (R15 rows add the bend: the elbow or knee its lower parts turn about first, and its pose key)
local R15 = {
	{ "LowerTorso", { 2, 0.4, 1 }, { 0, 2.8, 0 } },
	{ "UpperTorso", { 2, 1.6, 1 }, { 0, 3.8, 0 } },
	{ "Head", { 1.2, 1.2, 1.2 }, { 0, 5.2, 0 } },
	{ "LeftUpperArm", { 1, 1.2, 1 }, { -1.5, 4, 0 }, { -1.5, 4.5, 0 }, "LeftArm" },
	{ "LeftLowerArm", { 1, 1.1, 1 }, { -1.5, 2.85, 0 }, { -1.5, 4.5, 0 }, "LeftArm", { -1.5, 3.4, 0 }, "LeftElbow" },
	{ "LeftHand", { 1, 0.3, 1 }, { -1.5, 2.15, 0 }, { -1.5, 4.5, 0 }, "LeftArm", { -1.5, 3.4, 0 }, "LeftElbow" },
	{ "RightUpperArm", { 1, 1.2, 1 }, { 1.5, 4, 0 }, { 1.5, 4.5, 0 }, "RightArm" },
	{ "RightLowerArm", { 1, 1.1, 1 }, { 1.5, 2.85, 0 }, { 1.5, 4.5, 0 }, "RightArm", { 1.5, 3.4, 0 }, "RightElbow" },
	{ "RightHand", { 1, 0.3, 1 }, { 1.5, 2.15, 0 }, { 1.5, 4.5, 0 }, "RightArm", { 1.5, 3.4, 0 }, "RightElbow" },
	{ "LeftUpperLeg", { 1, 1.2, 1 }, { -0.5, 2, 0 }, { -0.5, 2.6, 0 }, "LeftLeg" },
	{ "LeftLowerLeg", { 1, 1.1, 1 }, { -0.5, 0.85, 0 }, { -0.5, 2.6, 0 }, "LeftLeg", { -0.5, 1.4, 0 }, "LeftKnee" },
	{ "LeftFoot", { 1, 0.3, 1 }, { -0.5, 0.15, 0 }, { -0.5, 2.6, 0 }, "LeftLeg", { -0.5, 1.4, 0 }, "LeftKnee" },
	{ "RightUpperLeg", { 1, 1.2, 1 }, { 0.5, 2, 0 }, { 0.5, 2.6, 0 }, "RightLeg" },
	{ "RightLowerLeg", { 1, 1.1, 1 }, { 0.5, 0.85, 0 }, { 0.5, 2.6, 0 }, "RightLeg", { 0.5, 1.4, 0 }, "RightKnee" },
	{ "RightFoot", { 1, 0.3, 1 }, { 0.5, 0.15, 0 }, { 0.5, 2.6, 0 }, "RightLeg", { 0.5, 1.4, 0 }, "RightKnee" },
}

local function turn(cf, joint, angles)
	local j = CFrame.new(joint[1], joint[2], joint[3])
	return j * CFrame.Angles(math.rad(angles[1]), math.rad(angles[2]), math.rad(angles[3])) * j:Inverse() * cf
end

local function set(inst, pairs)
	for _, pair in pairs or {} do
		(inst :: any)[pair[1]] = board.value(pair[2])
	end
end

-- Where an accessory sits, from the body parts as placed: a CFrame its Handle is put at (before its own offset)
local SPOTS = {
	hat = function(p, kind)
		local head = p.Head
		return head.CFrame * CFrame.new(0, head.Size.Y / 2 + 0.25, 0)
	end,
	face = function(p, kind)
		local head = p.Head
		return head.CFrame * CFrame.new(0, 0.1, -head.Size.Z / 2 - 0.1)
	end,
	back = function(p, kind)
		local torso = kind == "R15" and p.UpperTorso or p.Torso
		return torso.CFrame * CFrame.new(0, 0, torso.Size.Z / 2 + 0.2)
	end,
	front = function(p, kind)
		local torso = kind == "R15" and p.UpperTorso or p.Torso
		return torso.CFrame * CFrame.new(0, 0, -torso.Size.Z / 2 - 0.15)
	end,
	leftShoulder = function(p, kind)
		local arm = kind == "R15" and p.LeftUpperArm or p["Left Arm"]
		return arm.CFrame * CFrame.new(0, arm.Size.Y / 2 + 0.15, 0)
	end,
	rightShoulder = function(p, kind)
		local arm = kind == "R15" and p.RightUpperArm or p["Right Arm"]
		return arm.CFrame * CFrame.new(0, arm.Size.Y / 2 + 0.15, 0)
	end,
	waist = function(p, kind)
		local torso = kind == "R15" and p.LowerTorso or p.Torso
		return torso.CFrame * CFrame.new(0, -torso.Size.Y / 2 + 0.1, 0)
	end,
	rightHand = function(p, kind)
		local hand = kind == "R15" and p.RightHand or p["Right Arm"]
		return hand.CFrame * CFrame.new(0, -hand.Size.Y / 2 - 0.3, -0.6)
	end,
}

local function accessory(spec, parts, kind, model)
	local handle = Instance.new("Part")
	handle.Name = "Handle"
	handle.Anchored = true
	handle.CanCollide = false
	handle.Material = Enum.Material.Plastic
	handle.Color = Color3.new(0.2, 0.2, 0.25)
	handle.TopSurface = Enum.SurfaceType.Smooth
	handle.BottomSurface = Enum.SurfaceType.Smooth
	if spec.shape and spec.shape ~= "mesh" then
		handle.Shape = (Enum.PartType :: any)[spec.shape]
	end
	handle.Size = board.vec(spec.size or { 1, 1, 1 })
	set(handle, spec.props)
	if (spec.shape or "mesh") == "mesh" then
		local mesh = Instance.new("SpecialMesh")
		mesh.MeshType = Enum.MeshType.FileMesh
		mesh.MeshId = spec.mesh or "rbxasset://avatar/heads/headA.mesh"
		mesh.TextureId = spec.texture or ""
		mesh.Scale = board.vec(spec.scale or { 1, 1, 1 })
		set(mesh, spec.meshProps)
		mesh.Parent = handle
	end
	local offset = spec.offset or { 0, 0, 0 }
	local rot = spec.rot or { 0, 0, 0 }
	handle.CFrame = SPOTS[spec.at or "hat"](parts, kind) * board.at(offset, rot)
	local acc = Instance.new("Accessory")
	acc.Name = spec.name or "Accessory"
	handle.Parent = acc
	acc.Parent = model
end

local function rig(spec)
	local kind = spec.type == "R15" and "R15" or "R6"
	local layout = kind == "R15" and R15 or R6
	local model = Instance.new("Model")
	model.Name = spec.name or "Rig"
	local root = CFrame.new(spec.at[1], spec.at[2], spec.at[3])
		* CFrame.Angles(math.rad(spec.tilt or 0), math.rad(spec.yaw or 0), math.rad(spec.roll or 0))
	local pose = spec.pose or {}
	local parts = {}
	for _, row in layout do
		local name, size, centre, joint, limb, bendAt, bend = row[1], row[2], row[3], row[4], row[5], row[6], row[7]
		local part = Instance.new("Part")
		part.Name = name
		part.Anchored = true
		part.Size = Vector3.new(size[1], size[2], size[3])
		part.Material = Enum.Material.Plastic
		part.TopSurface = Enum.SurfaceType.Smooth
		part.BottomSurface = Enum.SurfaceType.Smooth
		local cf = CFrame.new(centre[1], centre[2], centre[3])
		if bend and pose[bend] then
			cf = turn(cf, bendAt, pose[bend])
		end
		if limb and pose[limb] and joint then
			cf = turn(cf, joint, pose[limb])
		end
		part.CFrame = root * cf
		set(part, spec.partProps)
		part.Parent = model
		parts[name] = part
	end
	local head = parts.Head
	local shape = spec.head or "mesh"
	if shape == "mesh" then
		local mesh = Instance.new("SpecialMesh")
		mesh.MeshType = Enum.MeshType.Head
		mesh.Scale = board.vec(spec.headScale or (kind == "R15" and { 1, 1, 1 } or { 1.25, 1.25, 1.25 }))
		mesh.Parent = head
	elseif shape ~= "block" then
		head.Shape = (Enum.PartType :: any)[shape]
		if shape == "Ball" then
			head.Size = Vector3.new(head.Size.Y, head.Size.Y, head.Size.Y)
		end
	end
	if spec.face ~= false then
		local face = Instance.new("Decal")
		face.Name = "face"
		face.Texture = spec.face or "rbxasset://textures/face.png"
		face.Face = Enum.NormalId.Front
		set(face, spec.faceProps)
		face.Parent = head
	end
	local hrp = Instance.new("Part")
	hrp.Name = "HumanoidRootPart"
	hrp.Anchored = true
	hrp.Transparency = 1
	hrp.CanCollide = false
	hrp.Size = Vector3.new(2, 2, 1)
	hrp.CFrame = root * CFrame.new(0, kind == "R15" and 3.3 or 3, 0)
	hrp.Parent = model
	model.PrimaryPart = hrp
	if spec.humanoid ~= false then
		local humanoid = Instance.new("Humanoid")
		humanoid.RigType = kind == "R15" and Enum.HumanoidRigType.R15 or Enum.HumanoidRigType.R6
		-- (no tag unless the case asks: the avatars group draws bodies, name_tags the tags)
		humanoid.DisplayDistanceType = Enum.HumanoidDisplayDistanceType.None
		set(humanoid, spec.humanoidProps)
		humanoid.Parent = model
	end
	if spec.colors then
		local colors = Instance.new("BodyColors")
		set(colors, spec.colors)
		colors.Parent = model
	end
	if spec.shirt then
		local shirt = Instance.new("Shirt")
		shirt.ShirtTemplate = spec.shirt.template
		set(shirt, spec.shirt.props)
		shirt.Parent = model
	end
	if spec.pants then
		local pants = Instance.new("Pants")
		pants.PantsTemplate = spec.pants.template
		set(pants, spec.pants.props)
		pants.Parent = model
	end
	if spec.graphic then
		local graphic = Instance.new("ShirtGraphic")
		graphic.Graphic = spec.graphic.texture
		set(graphic, spec.graphic.props)
		graphic.Parent = model
	end
	for _, acc in spec.accessories or {} do
		accessory(acc, parts, kind, model)
	end
	model.Parent = workspace
	if spec.scale and spec.scale ~= 1 then
		-- (ScaleTo keeps the pivot, the root part over the feet: put the feet back where they stood)
		local up = hrp.Position - root.Position
		model:ScaleTo(spec.scale)
		model:PivotTo(model:GetPivot() + up * (spec.scale - 1))
	end
	return model
end

return function(Context)
	board.world(Context)
	for _, spec in Context.rigs or {} do
		rig(spec)
	end
end

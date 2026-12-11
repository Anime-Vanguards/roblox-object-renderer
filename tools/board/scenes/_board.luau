-- The board's shared prelude (tools/board/README.md). Every scene builder runs board.reset(Context) first, so the Roblox
-- client and r-object start a case from the same world: Lighting set to stated values with no children, and nothing in the
-- Workspace but its Camera and Terrain. Both sides inline this file ahead of the builder, as a local `board`.
local board = {}

local Lighting = game:GetService("Lighting")
local MaterialService = game:GetService("MaterialService")

-- The Lighting every case starts from: a clear afternoon, shadows on, no fog. A case sets what it tests on top.
board.LIGHTING = {
	Ambient = Color3.new(0.25, 0.25, 0.25),
	OutdoorAmbient = Color3.new(0.5, 0.5, 0.5),
	Brightness = 2,
	ClockTime = 14.5,
	GeographicLatitude = 38,
	EnvironmentDiffuseScale = 1,
	EnvironmentSpecularScale = 1,
	GlobalShadows = true,
	ShadowSoftness = 0.2,
	ExposureCompensation = 0,
	FogStart = 0,
	FogEnd = 100000,
	FogColor = Color3.new(0.75, 0.75, 0.75),
	ColorShift_Top = Color3.new(0, 0, 0),
	ColorShift_Bottom = Color3.new(0, 0, 0),
}

-- MaterialService's per-material override names (MaterialService.<Material>Name), reset to "" every case
board.MATERIAL_OVERRIDES = { "Plastic", "SmoothPlastic", "Wood", "WoodPlanks", "Slate", "Concrete", "CorrodedMetal",
	"DiamondPlate", "Foil", "Grass", "Ice", "Marble", "Granite", "Brick", "Pebble", "Sand", "Fabric", "Metal",
	"Cobblestone", "Rock", "Glacier", "Snow", "Sandstone", "Mud", "Basalt", "Ground", "CrackedLava", "Asphalt",
	"LeafyGrass", "Salt", "Limestone", "Pavement", "Cardboard", "Carpet", "CeramicTiles", "ClayRoofTiles",
	"RoofShingles", "Leather", "Plaster", "Rubber" }

-- A base material's override (MaterialService.<Material>Name). r-object's scripts write the property; a client's scripts
-- cannot (the property is only in place files) and call SetBaseMaterialOverride. Errors when neither takes.
function board.override(material, variant)
	local ok = pcall(function()
		(MaterialService :: any)[material .. "Name"] = variant
	end)
	if not ok then
		ok = pcall(function()
			(MaterialService :: any):SetBaseMaterialOverride((Enum.Material :: any)[material], variant)
		end)
	end
	if not ok then
		error("MaterialService override for " .. material .. " could not be set")
	end
end

local function clear(parent, keep)
	for _, child in parent:GetChildren() do
		if not keep[child.ClassName] then
			child:Destroy()
		end
	end
end

function board.reset(Context)
	clear(workspace, { Camera = true, Terrain = true })
	if workspace.CurrentCamera then
		clear(workspace.CurrentCamera, {})
	end
	clear(Lighting, {})
	clear(MaterialService, {})
	pcall(function()
		MaterialService.Use2022Materials = true
	end)
	-- (a material one side does not know is left alone; a case's own override must take, board.world checks)
	for _, name in board.MATERIAL_OVERRIDES do
		pcall(board.override, name, "")
	end
	local terrain = workspace:FindFirstChildOfClass("Terrain")
	if terrain then
		clear(terrain, {})
		pcall(function()
			terrain:Clear()
		end)
	end
	for name, value in board.LIGHTING do
		Lighting[name] = value
	end
	-- (a client draws Realistic with PrioritizeLightingQuality whatever a place says; these need identity 8 there)
	pcall(function()
		Lighting.LightingStyle = Enum.LightingStyle.Realistic
	end)
	pcall(function()
		Lighting.PrioritizeLightingQuality = true
	end)
	-- (a client keeps the Technology a case set into the next case; r-object's scripts cannot set it, so board.py gives r-object
	-- a case's Technology as a set (SET_ON_R_OBJECT) and r-object draws Future without one)
	pcall(function()
		(Lighting :: any).Technology = Enum.Technology.Future
	end)
end

-- A part with the board's defaults (anchored, SmoothPlastic, mid grey), then `props`, in the Workspace.
function board.part(props, class)
	local part = Instance.new(class or "Part")
	part.Anchored = true
	part.Material = Enum.Material.SmoothPlastic
	part.Color = Color3.new(0.64, 0.64, 0.64)
	part.TopSurface = Enum.SurfaceType.Smooth
	part.BottomSurface = Enum.SurfaceType.Smooth
	for key, value in props or {} do
		part[key] = value
	end
	if not (props and props.Parent) then
		part.Parent = workspace
	end
	return part
end

-- The board's floor: a 64 x 1 x 64 grey slab whose top is y = 0.
function board.floor(props)
	local floor = board.part({ Name = "Floor", Size = Vector3.new(64, 1, 64), CFrame = CFrame.new(0, -0.5, 0) })
	for key, value in props or {} do
		floor[key] = value
	end
	return floor
end

-- Context values as Roblox types: {r, g, b} (0-1) as a Color3, {x, y, z} as a Vector3, a 12-number list as a CFrame.
function board.color(t)
	return Color3.new(t[1], t[2], t[3])
end

function board.vec(t)
	return Vector3.new(t[1], t[2], t[3])
end

function board.cframe(t)
	if #t == 3 then
		return CFrame.new(t[1], t[2], t[3])
	end
	return CFrame.new(table.unpack(t))
end

-- A rotation in degrees about X, then Y, then Z, at a position.
function board.at(pos, rot)
	local cf = CFrame.new(pos[1], pos[2], pos[3])
	if rot then
		cf = cf * CFrame.Angles(math.rad(rot[1]), math.rad(rot[2]), math.rad(rot[3]))
	end
	return cf
end

-- A Context value as a Roblox value. Numbers, booleans and strings stay as they are; a table with one "$" key is a
-- typed value (tools/board/README.md lists them), any other table is decoded field by field.
local DECODE = {}
DECODE["$e"] = function(v) -- "Material.Neon"
	local kind, item = string.match(v, "^([%w_]+)%.([%w_]+)$")
	return (Enum :: any)[kind][item]
end
DECODE["$c3"] = function(v)
	return Color3.new(v[1], v[2], v[3])
end
DECODE["$rgb"] = function(v)
	return Color3.fromRGB(v[1], v[2], v[3])
end
DECODE["$v3"] = function(v)
	return Vector3.new(v[1], v[2], v[3])
end
DECODE["$v2"] = function(v)
	return Vector2.new(v[1], v[2])
end
DECODE["$cf"] = function(v) -- x, y, z[, rx, ry, rz degrees, applied X then Y then Z]
	return board.at({ v[1], v[2], v[3] }, v[4] and { v[4], v[5], v[6] } or nil)
end
DECODE["$cfm"] = function(v) -- x, y, z, R00 .. R22
	return CFrame.new(table.unpack(v))
end
DECODE["$look"] = function(v) -- {eye}, {target}
	return CFrame.lookAt(Vector3.new(v[1][1], v[1][2], v[1][3]), Vector3.new(v[2][1], v[2][2], v[2][3]))
end
DECODE["$ns"] = function(v) -- a number, or keypoints {time, value[, envelope]}
	if type(v) == "number" then
		return NumberSequence.new(v)
	end
	local points = {}
	for _, p in v do
		table.insert(points, NumberSequenceKeypoint.new(p[1], p[2], p[3] or 0))
	end
	return NumberSequence.new(points)
end
DECODE["$cs"] = function(v) -- {r, g, b}, or keypoints {time, r, g, b}
	if type(v[1]) == "number" then
		return ColorSequence.new(Color3.new(v[1], v[2], v[3]))
	end
	local points = {}
	for _, p in v do
		table.insert(points, ColorSequenceKeypoint.new(p[1], Color3.new(p[2], p[3], p[4])))
	end
	return ColorSequence.new(points)
end
DECODE["$nr"] = function(v)
	return NumberRange.new(v[1], v[2] or v[1])
end
DECODE["$udim"] = function(v)
	return UDim.new(v[1], v[2])
end
DECODE["$udim2"] = function(v)
	return UDim2.new(v[1], v[2], v[3], v[4])
end
DECODE["$rect"] = function(v)
	return Rect.new(v[1], v[2], v[3], v[4])
end
DECODE["$font"] = function(v) -- family asset, weight, style
	return Font.new(v[1], v[2] and (Enum.FontWeight :: any)[v[2]] or Enum.FontWeight.Regular, v[3] and (Enum.FontStyle :: any)[v[3]] or Enum.FontStyle.Normal)
end
DECODE["$faces"] = function(v)
	local ids = {}
	for _, name in v do
		table.insert(ids, (Enum.NormalId :: any)[name])
	end
	return Faces.new(table.unpack(ids))
end

function board.value(v)
	if type(v) ~= "table" then
		return v
	end
	local key = next(v)
	if type(key) == "string" and string.sub(key, 1, 1) == "$" and next(v, key) == nil then
		return DECODE[key](v[key])
	end
	return v
end

-- Builds instance specs (tools/board/README.md): { class, props = { {name, value}, ... }, children, parent, id }.
-- Properties are set in the order given; a value { "$ref": id } names another spec's instance and is set once every
-- instance exists. `parent` is "Workspace" (the default), "Lighting", "Terrain" or "Camera" for a top-level spec.
function board.build(specs)
	local made, refs = {}, {}
	local function make(spec, parent)
		local inst = Instance.new(spec.class)
		if inst:IsA("BasePart") then
			(inst :: any).Anchored = true
		end
		for _, pair in spec.props or {} do
			local name, value = pair[1], pair[2]
			if type(value) == "table" and value["$ref"] ~= nil then
				table.insert(refs, { inst, name, value["$ref"] })
			else
				(inst :: any)[name] = board.value(value)
			end
		end
		if spec.id then
			made[spec.id] = inst
		end
		for _, child in spec.children or {} do
			make(child, inst)
		end
		inst.Parent = parent
		return inst
	end
	local roots = {
		Workspace = workspace,
		Lighting = Lighting,
		MaterialService = MaterialService,
		Terrain = workspace:FindFirstChildOfClass("Terrain"),
		Camera = workspace.CurrentCamera,
	}
	for _, spec in specs do
		make(spec, roots[spec.parent or "Workspace"])
	end
	for _, ref in refs do
		(ref[1] :: any)[ref[2]] = made[ref[3]]
	end
	return made
end

-- The generic scene: Lighting properties from Context.lighting ({name, value} pairs), then Context.world's specs.
function board.world(Context)
	board.reset(Context)
	for _, pair in Context.lighting or {} do
		local ok = pcall(function()
			(Lighting :: any)[pair[1]] = board.value(pair[2])
		end)
		-- (r-object's scripts cannot set Technology: on r-object's side the write is skipped, and board.py gives r-object the
		-- case's Technology as a set instead (SET_ON_R_OBJECT), as it does LightingStyle)
		local skipped = pair[1] == "LightingStyle" or pair[1] == "PrioritizeLightingQuality"
			or (pair[1] == "Technology" and Context.side == "r-object")
		if not ok and not skipped then
			error("Lighting." .. pair[1] .. " could not be set")
		end
	end
	for _, triple in Context.services or {} do
		local material = triple[1] == "MaterialService" and string.match(triple[2], "^(%w+)Name$")
		if material then
			board.override(material, board.value(triple[3]))
		else
			(game:GetService(triple[1]) :: any)[triple[2]] = board.value(triple[3])
		end
	end
	local made = board.build(Context.world or {})
	-- Context.actions: { id, method, args... } calls on built instances (ParticleEmitter:Emit(n) ...) or on the
	-- Terrain (id "Terrain": FillBlock ...), in order
	for _, call in Context.actions or {} do
		local inst = (call[1] == "Terrain" and workspace:FindFirstChildOfClass("Terrain") or made[call[1]]) :: any
		local args = {}
		for i = 3, #call do
			table.insert(args, board.value(call[i]))
		end
		inst[call[2]](inst, table.unpack(args))
	end
	return made
end

return board

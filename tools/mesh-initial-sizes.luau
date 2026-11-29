-- lune run tools/mesh-initial-sizes.luau <rig.rbxm|rig.rbxmx>
local FileSystem = require("@lune/fs")
local Process = require("@lune/process")
local Roblox = require("@lune/roblox")
local Serialization = require("@lune/serde")

assert(#Process.args == 1, "Usage: lune run tools/mesh-initial-sizes.luau <rig.rbxm|rig.rbxmx>")

local Roots = Roblox.deserializeModel(FileSystem.readFile(Process.args[1]))
local Sizes: { [string]: { number } } = {}

local function Record(Instance: Instance)
	if not Instance:IsA("MeshPart") then
		return
	end

	local Name = Instance.Name
	local InitialSize = Instance.InitialSize

	assert(Sizes[Name] == nil, `Duplicate MeshPart name: {Name}`)
	assert(InitialSize.X > 0 and InitialSize.Y > 0 and InitialSize.Z > 0, `Missing positive InitialSize: {Name}`)

	Sizes[Name] = { InitialSize.X, InitialSize.Y, InitialSize.Z }
end

for _, Root in Roots do
	Record(Root)

	for _, Descendant in Root:GetDescendants() do
		Record(Descendant)
	end
end

assert(next(Sizes) ~= nil, "No MeshParts found in the rig")
print(Serialization.encode("json", Sizes, true))

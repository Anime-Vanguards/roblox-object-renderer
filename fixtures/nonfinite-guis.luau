-- What a client draws with NaN and infinity in GUI properties (notes/render.md "NaN and infinity"):
-- every case in a 10-column grid of 120x100 cells over a grey backdrop, one capture per page. Prefix
-- `local PROBE_SET = 1` (2, 3) and run as a client script in a rendered client at 1200x960; it asks
-- for the capture through the harness's `__RobloxSimCapture` folder and returns each cell's
-- AbsolutePosition and AbsoluteSize.
local nan, inf = 0 / 0, math.huge
local Players = game:GetService("Players")
local gui = Instance.new("ScreenGui")
gui.IgnoreGuiInset = true
gui.DisplayOrder = 100
gui.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
local back = Instance.new("Frame")
back.Size = UDim2.fromScale(1, 1)
back.BackgroundColor3 = Color3.fromRGB(40, 40, 40)
back.BorderSizePixel = 0
back.Parent = gui

local function new(class, props, parent)
	local i = Instance.new(class)
	if i:IsA("GuiObject") then
		i.BorderSizePixel = 0
	end
	for k, v in props do
		i[k] = v
	end
	i.Parent = parent
	return i
end

-- a box (red, 60x40 at 20,20 in its cell) holding a blue child 20x12 at its corner and a green bar half as wide
local function subject(cell)
	local box = new("Frame", { Name = "box", Position = UDim2.fromOffset(20, 20), Size = UDim2.fromOffset(60, 40), BackgroundColor3 = Color3.new(1, 0, 0) }, cell)
	new("Frame", { Name = "blue", Size = UDim2.fromOffset(20, 12), BackgroundColor3 = Color3.new(0, 0, 1) }, box)
	new("Frame", { Name = "green", Position = UDim2.new(0, 0, 0, 28), Size = UDim2.new(0.5, 0, 0, 8), BackgroundColor3 = Color3.new(0, 1, 0) }, box)
	return box
end

local cases = {}
local function case(name, make)
	table.insert(cases, { name, make })
end

local values = { { "nan", nan }, { "inf", inf }, { "ninf", -inf } }
if PROBE_SET == 1 then
	case("baseline", function() end)
	for _, v in values do
		local n, x = v[1], v[2]
		case("pos_" .. n, function(b) b.Position = UDim2.new(x, 20, 0, 20) end)
		case("size_" .. n, function(b) b.Size = UDim2.new(x, 60, 0, 40) end)
		case("anchor_" .. n, function(b) b.AnchorPoint = Vector2.new(x, 0) end)
		case("rot_" .. n, function(b) b.Rotation = x end)
		case("uiscale_" .. n, function(b) new("UIScale", { Scale = x }, b) end)
		case("bgt_" .. n, function(b) b.BackgroundTransparency = x end)
		case("color_" .. n, function(b) b.BackgroundColor3 = Color3.new(x, x, x) end)
		case("colorR_" .. n, function(b) b.BackgroundColor3 = Color3.new(x, 0.5, 0.5) end)
		case("corner_" .. n, function(b) new("UICorner", { CornerRadius = UDim.new(x, 0) }, b) end)
		case("stroke_" .. n, function(b) new("UIStroke", { Thickness = x, Color = Color3.new(1, 1, 0) }, b) end)
		for _, side in { "Left", "Top", "Right", "Bottom" } do
			case("pad" .. side .. "_" .. n, function(b) new("UIPadding", { ["Padding" .. side] = UDim.new(x, 0) }, b) end)
		end
	end
	case("corner_base", function(b) new("UICorner", { CornerRadius = UDim.new(1, 0) }, b) end)
	case("stroke_base", function(b) new("UIStroke", { Thickness = 4, Color = Color3.new(1, 1, 0) }, b) end)
elseif PROBE_SET == 2 then
	-- text, strokes, gradients and a padded label
	local function label(b, props)
		local t = { Name = "text", Size = UDim2.fromScale(1, 1), BackgroundTransparency = 1, Text = "Abc", TextSize = 18, TextColor3 = Color3.new(1, 1, 1), Font = Enum.Font.SourceSans, ZIndex = 2 }
		for k, v in props do
			t[k] = v
		end
		return new("TextLabel", t, b)
	end
	case("text_base", function(b) label(b, {}) end)
	case("textT_nan", function(b) label(b, { TextTransparency = nan }) end)
	case("textT_inf", function(b) label(b, { TextTransparency = inf }) end)
	case("textSize_nan", function(b) label(b, { TextSize = nan }) end)
	for _, v in values do
		local n, x = v[1], v[2]
		case("textpadR_" .. n, function(b)
			local t = label(b, {})
			new("UIPadding", { PaddingRight = UDim.new(x, 0) }, t)
		end)
		case("textpadL_" .. n, function(b)
			local t = label(b, {})
			new("UIPadding", { PaddingLeft = UDim.new(x, 0) }, t)
		end)
		case("strokeT_" .. n, function(b) new("UIStroke", { Thickness = 4, Transparency = x, Color = Color3.new(1, 1, 0) }, b) end)
		case("strokeC_" .. n, function(b) new("UIStroke", { Thickness = 4, Color = Color3.new(x, x, x) }, b) end)
		case("gradRot_" .. n, function(b) new("UIGradient", { Rotation = x, Color = ColorSequence.new(Color3.new(1, 1, 1), Color3.new(0.2, 0.2, 0.2)) }, b) end)
		case("gradOff_" .. n, function(b) new("UIGradient", { Offset = Vector2.new(x, 0), Color = ColorSequence.new(Color3.new(1, 1, 1), Color3.new(0.2, 0.2, 0.2)) }, b) end)
		case("gradT_" .. n, function(b) new("UIGradient", { Transparency = NumberSequence.new(x) }, b) end)
		case("gradC_" .. n, function(b) new("UIGradient", { Color = ColorSequence.new(Color3.new(x, x, x)) }, b) end)
		case("aspect_" .. n, function(b) new("UIAspectRatioConstraint", { AspectRatio = x }, b) end)
		case("canvasT_" .. n, function(b)
			local c = new("CanvasGroup", { Position = UDim2.fromOffset(60, 0), Size = UDim2.fromOffset(20, 40), BackgroundColor3 = Color3.new(1, 0, 1) }, b)
			c.GroupTransparency = x
		end)
		case("imageT_" .. n, function(b) new("ImageLabel", { Position = UDim2.fromOffset(30, 4), Size = UDim2.fromOffset(24, 24), BackgroundTransparency = 1, Image = "rbxasset://textures/ui/GuiImagePlaceholder.png", ImageTransparency = x }, b) end)
	end
else
	-- a list of three, the middle one holding the bad value: does it keep its place?
	local function list(b, change)
		b.BackgroundColor3 = Color3.new(0.5, 0, 0)
		b:ClearAllChildren()
		new("UIListLayout", { SortOrder = Enum.SortOrder.LayoutOrder, FillDirection = Enum.FillDirection.Horizontal }, b)
		for k = 1, 3 do
			local f = new("Frame", { Name = "item" .. k, LayoutOrder = k, Size = UDim2.fromOffset(16, 30), BackgroundColor3 = Color3.new(k == 1 and 1 or 0, k == 2 and 1 or 0, k == 3 and 1 or 0) }, b)
			if k == 2 then
				change(f, b)
			end
		end
	end
	case("list_base", function(b) list(b, function() end) end)
	for _, v in values do
		local n, x = v[1], v[2]
		case("listPos_" .. n, function(b) list(b, function(f) f.Position = UDim2.new(x, 0, 0, 0) end) end)
		case("listSizeX_" .. n, function(b) list(b, function(f) f.Size = UDim2.new(x, 16, 0, 30) end) end)
		case("listSizeY_" .. n, function(b) list(b, function(f) f.Size = UDim2.new(0, 16, x, 30) end) end)
		case("listRot_" .. n, function(b) list(b, function(f) f.Rotation = x end) end)
		case("listScale_" .. n, function(b) list(b, function(f) new("UIScale", { Scale = x }, f) end) end)
		case("listAnchor_" .. n, function(b) list(b, function(f) f.AnchorPoint = Vector2.new(x, x) end) end)
		case("listGap_" .. n, function(b) list(b, function(_, box) box:FindFirstChildOfClass("UIListLayout").Padding = UDim.new(x, 0) end) end)
		case("offsetPadList_" .. n, function(b) list(b, function(_, box) new("UIPadding", { PaddingRight = UDim.new(x, 0) }, box) end) end)
	end
end

local made = {}
for index, entry in cases do
	local column, row = (index - 1) % 10, (index - 1) // 10
	local cell = new("Frame", { Name = entry[1], Position = UDim2.fromOffset(column * 120, 60 + row * 100), Size = UDim2.fromOffset(120, 100), BackgroundTransparency = 1 }, back)
	local box = subject(cell)
	local ok, problem = pcall(entry[2], box)
	table.insert(made, { name = entry[1], column = column, row = row, error = not ok and tostring(problem) or nil, cell = cell })
end
gui.Parent = Players.LocalPlayer:WaitForChild("PlayerGui")
for _ = 1, 30 do
	task.wait()
end

local root = game:FindFirstChild("__RobloxSimCapture")
if not root then
	root = Instance.new("Folder")
	root.Name = "__RobloxSimCapture"
	root.Parent = game
end
local request = Instance.new("Folder")
request.Name = "CAP\tpage" .. PROBE_SET .. "\t1\t1"
request.Parent = root
while string.sub(request.Name, 1, 4) == "CAP\t" do
	task.wait()
end
local reply = request.Name
request:Destroy()

local function f(v)
	return v ~= v and "nan" or v == inf and "inf" or v == -inf and "-inf" or math.round(v * 100) / 100
end
local rows = {}
for _, entry in made do
	local line = { entry.name, entry.column, entry.row }
	for _, d in entry.cell:GetDescendants() do
		if d:IsA("GuiObject") then
			local p, s = d.AbsolutePosition, d.AbsoluteSize
			table.insert(line, string.format("%s=%s,%s %sx%s", d.Name, tostring(f(p.X - entry.column * 120)), tostring(f(p.Y)), tostring(f(s.X)), tostring(f(s.Y))))
		end
	end
	if entry.error then
		table.insert(line, "ERROR " .. entry.error)
	end
	table.insert(rows, table.concat(line, " | "))
end
gui:Destroy()
return { reply = reply, rows = rows }

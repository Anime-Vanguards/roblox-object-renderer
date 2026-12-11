-- One board case in the rendered Roblox client (tools/board/README.md). board.py fills in the four
-- placeholders: the case's Context and spec as Luau table literals, and the prelude's and the builder's source. The
-- job builds the scene as r-object does, pins the camera, waits the case's settle frames and asks the client for
-- Spec.frames lossless frames Spec.gap frames apart (board.py keeps the last and checks it against the one before),
-- through a request folder under the folder in game the client's capture harness watches (Spec.capture).
local RunService = game:GetService("RunService")
local HttpService = game:GetService("HttpService")
local Context = __CONTEXT__
local Spec = __SPEC__

local board = (function()
__PRELUDE__
end)()
local build = (function()
__BUILDER__
end)()

local started = os.clock()
build(Context)
local camera = workspace.CurrentCamera
camera.CameraType = Enum.CameraType.Scriptable
local eye = Vector3.new(Spec.eye[1], Spec.eye[2], Spec.eye[3])
local target = Vector3.new(Spec.target[1], Spec.target[2], Spec.target[3])
camera.FieldOfView = Spec.fov
camera.CFrame = CFrame.lookAt(eye, target)
camera.Focus = CFrame.new(target)
for _ = 1, Spec.settle do
	RunService.RenderStepped:Wait()
	camera.CFrame = CFrame.lookAt(eye, target)
	camera.Focus = CFrame.new(target)
end

local root = game:FindFirstChild(Spec.capture)
if not root then
	root = Instance.new("Folder")
	root.Name = Spec.capture
	root.Parent = game
end
local request = Instance.new("Folder")
request.Name = "CAP\t" .. Spec.tag .. "\t" .. Spec.frames .. "\t" .. Spec.gap
request.Parent = root
while string.sub(request.Name, 1, 4) == "CAP\t" do
	RunService.RenderStepped:Wait()
end
local reply = request.Name
request:Destroy()
local quality = settings().Rendering.QualityLevel
local average = nil
pcall(function()
	average = game:GetService("Stats").FrameRateManager.AverageQualityLevel:GetValue()
end)
return HttpService:JSONEncode({
	reply = reply,
	seconds = os.clock() - started,
	viewport = { camera.ViewportSize.X, camera.ViewportSize.Y },
	quality = tostring(quality),
	averageQuality = average,
})

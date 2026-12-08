-- A session's first job (tools/board/README.md): a plain scene drawn until the client's frame-rate manager reports the
-- pinned quality level, so the first case is not drawn while quality is still ramping up. Returns the frames it took.
local RunService = game:GetService("RunService")
local HttpService = game:GetService("HttpService")
local want = __QUALITY__
local part = Instance.new("Part")
part.Anchored = true
part.Size = Vector3.new(4, 4, 4)
part.CFrame = CFrame.new(0, 2, 0)
part.Parent = workspace
local camera = workspace.CurrentCamera
camera.CameraType = Enum.CameraType.Scriptable
camera.CFrame = CFrame.lookAt(Vector3.new(8, 6, 10), Vector3.new(0, 2, 0))
local frames, average = 0, nil
repeat
	RunService.RenderStepped:Wait()
	frames += 1
	pcall(function()
		average = game:GetService("Stats").FrameRateManager.AverageQualityLevel:GetValue()
	end)
until (average ~= nil and math.abs(average - want) < 0.01 and frames >= 30) or frames >= 1200
part:Destroy()
return HttpService:JSONEncode({ frames = frames, averageQuality = average })

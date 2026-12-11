-- Animated textures held at a fixed moment (tools/board/README.md): the generic scene, then Context.freeze sets a
-- property on a built instance after so many frames (a Beam's TextureSpeed to 0 holds its scroll where it got to), and
-- Context.tweens plays tweens and pauses each after so many frames. The client's capture comes later and r-object is drawn
-- later still (the case's time), so both show the moment the freeze or pause kept.
local RunService = game:GetService("RunService")
local TweenService = game:GetService("TweenService")

local function frames(n)
	for _ = 1, n do
		RunService.RenderStepped:Wait()
	end
end

return function(Context)
	local made = board.world(Context)
	for _, f in Context.freeze or {} do
		local target = made[f.id] :: any
		task.spawn(function()
			frames(f.frames)
			target[f.prop] = board.value(f.value)
		end)
	end
	for _, t in Context.tweens or {} do
		local info = TweenInfo.new(t.time, (Enum.EasingStyle :: any)[t.style or "Linear"], (Enum.EasingDirection :: any)[t.dir or "Out"])
		local tween = TweenService:Create(made[t.id], info, { [t.prop] = board.value(t.goal) })
		tween:Play()
		if t.pause then
			task.spawn(function()
				frames(t.pause)
				tween:Pause()
			end)
		end
	end
end

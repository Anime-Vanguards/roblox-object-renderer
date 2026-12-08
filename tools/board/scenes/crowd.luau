-- Scenes of many parts built from a few numbers (tools/board/README.md), so a case of thousands of parts keeps a small
-- Context: Context.world first, as in the generic scene, then each of Context.grids repeats one part over an
-- nx x ny x nz grid. A grid's part takes the board's defaults (anchored, SmoothPlastic, mid grey, smooth surfaces),
-- then `props` in order; `palette` colours the k-th part (or its children, with `paletteOn = "children"`) with
-- palette[k mod n + 1]; `turn` turns the k-th part k * turn degrees about Y; `children` are instance specs made under
-- every part.
local function child(spec, parent, colour)
	local inst = Instance.new(spec.class)
	for _, pair in spec.props or {} do
		(inst :: any)[pair[1]] = board.value(pair[2])
	end
	if colour then
		(inst :: any).Color = colour
	end
	inst.Parent = parent
	return inst
end

return function(Context)
	local made = board.world(Context)
	for _, g in Context.grids or {} do
		local count, step, origin = g.count, g.step, g.origin
		local k = 0
		for ix = 0, count[1] - 1 do
			for iy = 0, count[2] - 1 do
				for iz = 0, count[3] - 1 do
					local p = Instance.new(g.class or "Part") :: any
					p.Anchored = true
					p.Material = Enum.Material.SmoothPlastic
					p.Color = Color3.new(0.64, 0.64, 0.64)
					p.TopSurface = Enum.SurfaceType.Smooth
					p.BottomSurface = Enum.SurfaceType.Smooth
					for _, pair in g.props or {} do
						p[pair[1]] = board.value(pair[2])
					end
					local colour = nil
					if g.palette then
						local c = g.palette[(k % #g.palette) + 1]
						colour = Color3.new(c[1], c[2], c[3])
						if g.paletteOn ~= "children" then
							p.Color = colour
						end
					end
					local at = CFrame.new(origin[1] + ix * step[1], origin[2] + iy * step[2], origin[3] + iz * step[3])
					if g.turn then
						at = at * CFrame.Angles(0, math.rad(g.turn * k), 0)
					end
					p.CFrame = at
					for _, spec in g.children or {} do
						child(spec, p, g.paletteOn == "children" and colour or nil)
					end
					p.Parent = workspace
					k += 1
				end
			end
		end
	end
	return made
end

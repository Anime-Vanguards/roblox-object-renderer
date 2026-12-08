-- The generic board scene: Lighting from Context.lighting, then the instances Context.world describes
-- (tools/board/README.md). Most groups are data for this builder; board.py inlines _board.luau ahead of it.
return function(Context)
	board.world(Context)
end

-- Playback timing probes (notes/render.md "Playback"): where a burst leaves from when its emitter moves
-- between Emit calls in one frame, how Rate emitters count frames from the one they are switched on in,
-- and which frame of a OneShot flipbook a short-lived particle shows. Each group 1,000 studs from the
-- next along X, each over a black Neon backdrop; particles are white SquareParticle squares, unlit, unless
-- a group says otherwise. A probe job (run in a Roblox client) moves, enables, emits and freezes them at
-- chosen frames and logs every frame's time; r-object's side plays the same events at those frame times.
--
-- "emitmove" (x 0, seen from -Z): four 0.2-stud parts (Transparency 1), each with an Attachment `At` and
--   an emitter of 1-stud squares that never move or die: `free` on an attachment, `locked-at` and
--   `locked-part` LockedToPart on attachments, `spawn` on the part itself (a 0.4-stud box). A job moves
--   each attachment (the `spawn` part) to three corners in one frame, emitting one particle after each
--   move, then moves `locked-at`'s attachment and `locked-part`'s part (turned a quarter about Z).
-- "rate" (x 1000, seen from -Z): Rate emitters of 0.3-stud squares leaving up at 30 studs a second (half
--   a stud a frame at 60 frames a second), Rates 1, 2, 3, 4, 5, 6, 7, 10, 12, 13, 15, 16, 20, 30 and 60:
--   `rate-on-<n>` switched off in the file (a job switches them on), `rate-in-<n>` switched on in a Model
--   `rate-in` a job keeps out of the world and parents in (0.7 studs to the right of its pair);
--   `rate-ref` (Rate 0) for one emitted particle whose height is its age.
-- "tween" (x 4000, seen from -Z): white Neon cubes a job moves with TweenService along +X (rows), and a row
--   of eight `bit-<n>` tiles under them a job lights with the frame's index, so a captured frame says which
--   frame it is.
-- "texels" (x 5000, seen from -Z at 60 studs): one still particle each of `Context.BlackTexture` (thin
--   white lines whose transparent texels are black) and `Context.WhiteTexture` (the same alpha, white
--   everywhere), Sizes 10, 5, 2.5, 1.25 and 0.625 (a 256-texel image at 1, 2, 4, 8 and 16 texels a
--   pixel), `black-<n>` in the top row and `white-<n>` under it.
-- "sheet" (x 2000, seen from -Z): OneShot Grid4x4 flipbooks of `Context.SheetTexture` (a sheet whose
--   frames tell themselves apart), Size 1.2, Lifetimes 0.03 to 0.15 (`sheet-<ms>`), and
--   `sheet-ref` (a square leaving up at 20 studs a second).
-- "sheet2" (x 3000, seen from -Z): the same for unblended OneShot sheets, FlipbookStartRandom, Loop and
--   PingPong at 30 frames a second, and 2 x 2 and 8 x 8 OneShot sheets (`Context.Sheet2Texture`,
--   `Context.Sheet8Texture`); `sheet2-ref` as `sheet-ref`.
-- "edges" (x 6000, seen from -Z): unblended Loop, PingPong and Random 4 x 4 sheets at 30 and 60 frames a
--   second (whole frames at whole frames of age), unblended and cross-faded OneShot sheets living 0.1 and
--   0.05 s (frozen at exactly their Lifetime), then unblended Loop and PingPong at 40 and 120 frames a
--   second and a second Random at 60; `edges-ref` as `sheet-ref`.
-- "alive" (x 8000, seen from -Z): Rate 60 emitters of 0.15-stud squares leaving up at 30 studs a second,
--   Lifetimes 0.05, 0.1, 0.0667, 0.04, 0.075 and 0.125 s (3, 6, 4, 2.4, 4.5 and 7.5 frames at 60 a second),
--   `alive-<n>`, running.
-- "random" (x 9000, seen from -Z at 40 studs): a 16 x 8 grid, 2 studs apart, of unblended Random flipbooks of
--   `Context.SheetTexture` (Size 0.6, Rate 0, never moving), `random-<n>` row by row from the top left
--   (seen from -Z, +X to the left), and `random-mover` 12 studs under the middle. A job sets each half's
--   FlipbookFramerate, layout (`Context.Sheet2Texture`, `Context.Sheet8Texture` for 2 x 2 and 8 x 8) and
--   Lifetime, has each cell of a half emit one particle so that the cells hold ages 0-63 frames when it
--   freezes them (TimeScale 0), and advances a half's particles' places in their emitters first (Emit
--   then Clear); `random-mover`'s attachment moved cell to cell lays one emitter's particles 0-63 over
--   the left half.
-- "crossfade" (x 12000, seen from -Z at 30 studs): cross-faded 2 x 2 OneShot sheets living 0.3 s whose frames 0 and
--   2 are opaque white and 1 and 3 transparent, black beneath in `Context.CrossBlackTexture` and white in
--   `Context.CrossWhiteTexture`: `black-n`, `white-n` (LightEmission 0) and `black-a`, `white-a` (1), Size 1.5, 5 studs
--   apart; a job emits one particle each and freezes them 0-3 frames old (blends 0, 1/6, 1/3 and 1/2).
-- "parentout2" (x 10000, seen from -Z at 70 studs, the legacy effects at 90): `t-ref`, `t-out`, `t-holder` and
--   `t-off`, white Trails (Lifetime 10) on 0.2-stud parts 2.5 studs apart from y 20 down, each part in a Model
--   `<name>-holder`, which a job moves along -X at 10 studs a second and parents out and back (the Trail, or the
--   Model) or switches off and on; `b-ref` and `b-out`, Beams with `Context.StripeTexture` (a band across the
--   texture's top rows) at TextureSpeed 0.25 between attachments 12 studs apart at y 8 and 6; `Fire-<case>`,
--   `Smoke-<case>` and `Sparkles-<case>` for cases ref, out and late, 9 studs apart along y -20, switched off in
--   the file (a job switches them on, parents `out` out and back, switches `late` on when `out` is back, and
--   freezes them with TimeScale 0).
-- "random2" (x 14000, seen from -Z at 40 studs): `phase-<n>`, a 16 x 16 grid 1.5 studs apart (x + 30) of unblended
--   Random 8 x 8 sheets (`Context.Sheet8Texture`, each frame's index in bright and dim patches) at framerate 1, Size
--   0.6: a job advances each quarter's 64 emitters to one particle index (Emit then Clear) and freezes them 0-63
--   frames old, four indices a capture; `start-<row>-<column>`, 9 rows of 8 such sheets at framerates 60 (rows 1-4),
--   20 (5-8) and 7.5 (9), FlipbookStartRandom but rows 4 and 8, all emitting in one frame and followed frame by
--   frame; `X1-<k>` and `X2-<k>`, cross-faded Random 2 x 2 sheets of red, green, blue and white frames
--   (`Context.RgbwTexture`, Size 0.45) at framerates 1 and 2, cell k frozen k frames old.
-- "crossfade2" (x 13000, seen from -Z at 30 studs): cross-faded 2 x 2 OneShot sheets living 0.3 s, Size 3, of
--   `Context.CrossPatchesTexture` (each frame 4 x 4 uniform patches, each patch's four frames a colour and an alpha:
--   red, green, blue, white, black, yellow and grey at alphas 0-255), `black` over the backdrop, `add`
--   (LightEmission 1) beside it and `white` before `bg`, a white square 3 studs behind; frozen 0-17 frames old.
-- "parentout3" (x 15000, seen from -Z at 90 studs): white Trails (Lifetime 10, MinLength 0) between two
--   attachments on a part `<name>-mover` (in a Model `<name>-holder`) that a job moves along -X at 10 studs a
--   second for 90 frames, the Trail on a still part beside it (`ta-ref`, `ta-out`: the mover parented out at
--   frame 30 and back at 60, `ta-one`: A0 alone) or on the mover (`ta-tout`: the Trail out and back); ForceFields
--   on rigs of an invisible Torso and Head and a Humanoid, `ff-ref` in throughout, `ff-out` out at 20 and back at
--   50, `ff-new` first parented in at 50, `ff-vis` Visible false at 20 and true at 50; Explosions (BlastPressure 0,
--   NoCraters) a job makes at the parts `<name>-at` 24 studs apart under them, `ex-ref` in at 260, `ex-out` in at
--   260, out at 266 and back at 280, `ex-late` in at 260, out at 266, back at 320, `ex-new` first in at 280.
-- "parentout" (x 7000, seen from -Z): Rate 10 emitters of 0.3-stud squares leaving up at 30 studs a second,
--   switched off in the file: `po-ref` (a job switches it on), `po-out-back` (switched on, then parented
--   out of the world and back), `po-emit-out` (Rate 0: emitted while out of the world), `po-model` (its
--   Model `po-holder` parented out and back), and `po-age` (one emitted particle whose height is its age).
return function(Context)
	local Root = Instance.new("Model")
	Root.Name = "TimingProbes"
	local SQUARE = "rbxasset://textures/particles/SquareParticle.png"
	local Groups = {}

	local function Group(Name, Center, Camera)
		local Model = Instance.new("Model")
		Model.Name = Name
		Model.Parent = Root
		Groups[Name] = { center = { Center.X, Center.Y, Center.Z }, camera = Camera }
		return Model
	end
	local function Block(Parent, Name, CF, Size, Color, Material, Transparency)
		local Part = Instance.new("Part")
		Part.Name = Name
		Part.Anchored = true
		Part.CanCollide = false
		Part.CastShadow = false
		Part.Material = Material or Enum.Material.SmoothPlastic
		Part.Color = Color or Color3.new(0, 0, 0)
		Part.Size = Size
		Part.CFrame = CF
		Part.Transparency = Transparency or 0
		Part.Parent = Parent
		return Part
	end
	local function Constant(Value)
		return NumberSequence.new({ NumberSequenceKeypoint.new(0, Value), NumberSequenceKeypoint.new(1, Value) })
	end
	local function Emitter(Parent, Name, Set)
		local E = Instance.new("ParticleEmitter")
		E.Name = Name
		E.Rate = 0
		E.Lifetime = NumberRange.new(30, 30)
		E.Speed = NumberRange.new(0, 0)
		E.SpreadAngle = Vector2.new(0, 0)
		E.Rotation = NumberRange.new(0, 0)
		E.RotSpeed = NumberRange.new(0, 0)
		E.Size = Constant(1)
		E.Transparency = Constant(0)
		E.Color = ColorSequence.new(Color3.new(1, 1, 1))
		E.LightEmission = 0
		E.LightInfluence = 0
		E.Brightness = 1
		E.Texture = SQUARE
		E.Drag = 0
		E.Acceleration = Vector3.new(0, 0, 0)
		E.EmissionDirection = Enum.NormalId.Top
		E.Shape = Enum.ParticleEmitterShape.Box
		for Key, Value in Set do
			E[Key] = Value
		end
		E.Parent = Parent
		return E
	end
	local function Anchor(Parent, Name, Position)
		local Part = Block(Parent, Name, CFrame.new(Position), Vector3.new(0.2, 0.2, 0.2), nil, nil, 1)
		local At = Instance.new("Attachment")
		At.Name = "At"
		At.Parent = Part
		return At
	end

	-- emitmove: bursts from an emitter moved between Emit calls in one frame
	do
		local Center = Vector3.new(0, 0, 0)
		local Model = Group("emitmove", Center, { eye = { 0, 0, -50 }, target = { 0, 0, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 30)), Vector3.new(200, 120, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		Emitter(Anchor(Model, "free-part", Center + Vector3.new(-9, 5, 0)), "free", {})
		Emitter(Anchor(Model, "locked-at-part", Center + Vector3.new(-9, -6, 0)), "locked-at", { LockedToPart = true })
		Emitter(Anchor(Model, "locked-part-part", Center + Vector3.new(9, -6, 0)), "locked-part", { LockedToPart = true })
		local Spawn = Block(Model, "spawn-part", CFrame.new(Center + Vector3.new(9, 5, 0)), Vector3.new(0.4, 0.4, 0.4), nil, nil, 1)
		Emitter(Spawn, "spawn", {})
	end

	-- rate: Rate emitters switched on or parented in at a frame
	do
		local Center = Vector3.new(1000, 0, 0)
		local Model = Group("rate", Center, { eye = { 1000, 6, -34 }, target = { 1000, 6, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 30)), Vector3.new(300, 200, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		local Column = { Size = Constant(0.3), Speed = NumberRange.new(30, 30), Lifetime = NumberRange.new(5, 5) }
		local Arriving = Instance.new("Model")
		Arriving.Name = "rate-in"
		Arriving.Parent = Model
		local Rates = { 1, 2, 3, 4, 5, 6, 7, 10, 12, 13, 15, 16, 20, 30, 60 }
		for Index, Rate in Rates do
			local X = (Index - 8) * 1.6
			local On = Emitter(Anchor(Model, `rate-on-{Rate}-anchor`, Center + Vector3.new(X - 0.35, 0, 0)), `rate-on-{Rate}`, Column)
			On.Rate = Rate
			On.Enabled = false
			local In = Emitter(Anchor(Arriving, `rate-in-{Rate}-anchor`, Center + Vector3.new(X + 0.35, 0, 0)), `rate-in-{Rate}`, Column)
			In.Rate = Rate
		end
		Emitter(Anchor(Model, "rate-ref-anchor", Center + Vector3.new(-14.4, 0, 0)), "rate-ref", { Size = Constant(0.3), Speed = NumberRange.new(30, 30), Lifetime = NumberRange.new(5, 5) })
	end

	-- tween: TweenService moves against the frame drawn
	do
		local Center = Vector3.new(4000, 0, 0)
		local Model = Group("tween", Center, { eye = { 4006, 0, -30 }, target = { 4006, 0, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 30)), Vector3.new(200, 120, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		for Row = 1, 4 do
			Block(Model, `cube-{Row}`, CFrame.new(Center + Vector3.new(0, 6 - Row * 2.5, 0)), Vector3.new(0.8, 0.8, 0.8), Color3.new(1, 1, 1), Enum.Material.Neon)
		end
		for Bit = 0, 7 do
			Block(Model, `bit-{Bit}`, CFrame.new(Center + Vector3.new(Bit * 1.5, -7, 0)), Vector3.new(1, 1, 1), Color3.new(1, 1, 1), Enum.Material.Neon, 1)
		end
	end

	-- sheet: which frame of a OneShot flipbook short-lived particles show
	do
		local Center = Vector3.new(2000, 0, 0)
		local Model = Group("sheet", Center, { eye = { 2000, 0, -40 }, target = { 2000, 0, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 30)), Vector3.new(200, 120, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		for Index, Life in { 0.03, 0.04, 0.05, 0.06, 0.075, 0.1, 0.15 } do
			local Name = `sheet-{math.round(Life * 1000)}`
			Emitter(Anchor(Model, `{Name}-anchor`, Center + Vector3.new((Index - 4) * 3.5, 2, 0)), Name, {
				Size = Constant(1.2),
				Lifetime = NumberRange.new(Life, Life),
				Texture = Context.SheetTexture or SQUARE,
				FlipbookLayout = Enum.ParticleFlipbookLayout.Grid4x4,
				FlipbookMode = Enum.ParticleFlipbookMode.OneShot,
			})
		end
		Emitter(Anchor(Model, "sheet-ref-anchor", Center + Vector3.new(-12, -6, 0)), "sheet-ref", { Size = Constant(0.4), Speed = NumberRange.new(20, 20), Lifetime = NumberRange.new(5, 5) })
	end

	-- sheet2: the other flipbook modes and grids, the same way
	do
		local Center = Vector3.new(3000, 0, 0)
		local Model = Group("sheet2", Center, { eye = { 3000, 0, -40 }, target = { 3000, 0, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 30)), Vector3.new(200, 120, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		local Grid4, Grid2, Grid8 = Context.SheetTexture or SQUARE, Context.Sheet2Texture or SQUARE, Context.Sheet8Texture or SQUARE
		local Cases = {
			{ "unblended-50", 0.05, Grid4, "Grid4x4", "OneShot", { FlipbookBlendFrames = false } },
			{ "unblended-100", 0.1, Grid4, "Grid4x4", "OneShot", { FlipbookBlendFrames = false } },
			{ "unblended-150", 0.15, Grid4, "Grid4x4", "OneShot", { FlipbookBlendFrames = false } },
			{ "random-100", 0.1, Grid4, "Grid4x4", "OneShot", { FlipbookStartRandom = true } },
			{ "random-150", 0.15, Grid4, "Grid4x4", "OneShot", { FlipbookStartRandom = true } },
			{ "loop-30", 5, Grid4, "Grid4x4", "Loop", { FlipbookFramerate = NumberRange.new(30, 30) } },
			{ "pingpong-30", 5, Grid4, "Grid4x4", "PingPong", { FlipbookFramerate = NumberRange.new(30, 30) } },
			{ "grid2-100", 0.1, Grid2, "Grid2x2", "OneShot", {} },
			{ "grid2-150", 0.15, Grid2, "Grid2x2", "OneShot", {} },
			{ "grid8-100", 0.1, Grid8, "Grid8x8", "OneShot", {} },
			{ "grid8-150", 0.15, Grid8, "Grid8x8", "OneShot", {} },
		}
		for Index, Case in Cases do
			local Row, Column = (Index - 1) // 6, (Index - 1) % 6
			local Set = {
				Size = Constant(1.2),
				Lifetime = NumberRange.new(Case[2], Case[2]),
				Texture = Case[3],
				FlipbookLayout = Enum.ParticleFlipbookLayout[Case[4]],
				FlipbookMode = Enum.ParticleFlipbookMode[Case[5]],
			}
			for Key, Value in Case[6] do
				Set[Key] = Value
			end
			Emitter(Anchor(Model, `{Case[1]}-anchor`, Center + Vector3.new((Column - 2.5) * 3.5, 3 - Row * 5, 0)), Case[1], Set)
		end
		Emitter(Anchor(Model, "sheet2-ref-anchor", Center + Vector3.new(-12, -9, 0)), "sheet2-ref", { Size = Constant(0.4), Speed = NumberRange.new(20, 20), Lifetime = NumberRange.new(5, 5) })
	end

	-- texels: what the colour under a texture's transparent texels does, magnified and minified
	do
		local Center = Vector3.new(5000, 0, 0)
		local Model = Group("texels", Center, { eye = { 5000, 0, -60 }, target = { 5000, 0, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 30)), Vector3.new(300, 200, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		local X = { -20, -8, 0, 5, 8.5 }
		for Index, Size in { 10, 5, 2.5, 1.25, 0.625 } do
			for Row, Kind in { "black", "white" } do
				local Texture = (Kind == "black" and Context.BlackTexture or Context.WhiteTexture) or SQUARE
				Emitter(Anchor(Model, `{Kind}-{Index}-anchor`, Center + Vector3.new(X[Index], 7 - (Row - 1) * 12, 0)), `{Kind}-{Index}`, { Size = Constant(Size), Texture = Texture })
			end
		end
	end

	-- edges: unblended sheets at whole frames, and a particle frozen at its Lifetime
	do
		local Center = Vector3.new(6000, 0, 0)
		local Model = Group("edges", Center, { eye = { 6000, 0, -40 }, target = { 6000, 0, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 30)), Vector3.new(200, 120, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		local Grid4 = Context.SheetTexture or SQUARE
		local Cases = {
			{ "loop-u-30", 5, "Loop", 30, false },
			{ "loop-u-60", 5, "Loop", 60, false },
			{ "pingpong-u-30", 5, "PingPong", 30, false },
			{ "pingpong-u-60", 5, "PingPong", 60, false },
			{ "random-u-30", 5, "Random", 30, false },
			{ "random-u-60", 5, "Random", 60, false },
			{ "life-u-100", 0.1, "OneShot", 0, false },
			{ "life-b-100", 0.1, "OneShot", 0, true },
			{ "life-u-50", 0.05, "OneShot", 0, false },
			{ "life-b-50", 0.05, "OneShot", 0, true },
			{ "loop-u-40", 5, "Loop", 40, false },
			{ "pingpong-u-40", 5, "PingPong", 40, false },
			{ "loop-u-120", 5, "Loop", 120, false },
			{ "pingpong-u-120", 5, "PingPong", 120, false },
			{ "random-u-60b", 5, "Random", 60, false },
		}
		for Index, Case in Cases do
			local Row, Column = (Index - 1) // 6, (Index - 1) % 6
			Emitter(Anchor(Model, `{Case[1]}-anchor`, Center + Vector3.new((Column - 2.5) * 3.5, 3 - Row * 5, 0)), Case[1], {
				Size = Constant(1.2),
				Lifetime = NumberRange.new(Case[2], Case[2]),
				Texture = Grid4,
				FlipbookLayout = Enum.ParticleFlipbookLayout.Grid4x4,
				FlipbookMode = Enum.ParticleFlipbookMode[Case[3]],
				FlipbookFramerate = NumberRange.new(Case[4], Case[4]),
				FlipbookBlendFrames = Case[5],
			})
		end
		Emitter(Anchor(Model, "edges-ref-anchor", Center + Vector3.new(-12, -9, 0)), "edges-ref", { Size = Constant(0.4), Speed = NumberRange.new(20, 20), Lifetime = NumberRange.new(5, 5) })
	end

	-- alive: running Rate 60 emitters whose particles reach their Lifetime on a whole frame
	do
		local Center = Vector3.new(8000, 0, 0)
		local Model = Group("alive", Center, { eye = { 8000, 1, -30 }, target = { 8000, 1, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 30)), Vector3.new(200, 120, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		for Index, Life in { 0.05, 0.1, 0.0667, 0.04, 0.075, 0.125 } do
			local E = Emitter(Anchor(Model, `alive-{Index}-anchor`, Center + Vector3.new((Index - 2) * 2, 0, 0)), `alive-{Index}`, { Size = Constant(0.15), Speed = NumberRange.new(30, 30), Lifetime = NumberRange.new(Life, Life) })
			E.Rate = 60
		end
	end

	-- random: unblended Random sheets a job freezes at whole frames of age, by framerate and particle
	do
		local Center = Vector3.new(9000, 0, 0)
		local Model = Group("random", Center, { eye = { 9000, 0, -40 }, target = { 9000, 0, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 30)), Vector3.new(200, 120, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		local Sheet = {
			Size = Constant(0.6),
			Lifetime = NumberRange.new(5, 5),
			Texture = Context.SheetTexture or SQUARE,
			FlipbookLayout = Enum.ParticleFlipbookLayout.Grid4x4,
			FlipbookMode = Enum.ParticleFlipbookMode.Random,
			FlipbookFramerate = NumberRange.new(60, 60),
			FlipbookBlendFrames = false,
		}
		for Index = 1, 128 do
			local Column, Row = (Index - 1) % 16, (Index - 1) // 16
			Emitter(Anchor(Model, `random-{Index}-anchor`, Center + Vector3.new((7.5 - Column) * 2, (3.5 - Row) * 2, 0)), `random-{Index}`, Sheet)
		end
		Emitter(Anchor(Model, "random-mover-anchor", Center + Vector3.new(0, -12, 0)), "random-mover", Sheet)
	end

	-- crossfade: a frame fading into a transparent one, black or white beneath
	do
		local Center = Vector3.new(12000, 0, 0)
		local Model = Group("crossfade", Center, { eye = { 12000, 0, -30 }, target = { 12000, 0, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 30)), Vector3.new(200, 120, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		for Index, Case in { { "black-n", "CrossBlackTexture", 0 }, { "white-n", "CrossWhiteTexture", 0 }, { "black-a", "CrossBlackTexture", 1 }, { "white-a", "CrossWhiteTexture", 1 } } do
			Emitter(Anchor(Model, `{Case[1]}-anchor`, Center + Vector3.new((1.5 - (Index - 1)) * 5, 0, 0)), Case[1], {
				Size = Constant(1.5),
				Lifetime = NumberRange.new(0.3, 0.3),
				Texture = Context[Case[2]] or SQUARE,
				LightEmission = Case[3],
				FlipbookLayout = Enum.ParticleFlipbookLayout.Grid2x2,
				FlipbookMode = Enum.ParticleFlipbookMode.OneShot,
				FlipbookBlendFrames = true,
			})
		end
	end

	-- parentout2: trails, beams and legacy effects a job parents out of the world and back
	do
		local Center = Vector3.new(10000, 0, 0)
		local Model = Group("parentout2", Center, { eye = { 10000, 0, -70 }, target = { 10000, 0, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 30)), Vector3.new(300, 200, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		local function Ends(Part: BasePart, Offset: Vector3)
			local A0 = Instance.new("Attachment")
			A0.Name = "A0"
			A0.Position = Offset
			A0.Parent = Part
			local A1 = Instance.new("Attachment")
			A1.Name = "A1"
			A1.Position = -Offset
			A1.Parent = Part
			return A0, A1
		end
		for Index, Name in { "t-ref", "t-out", "t-holder", "t-off" } do
			local Holder = Instance.new("Model")
			Holder.Name = `{Name}-holder`
			Holder.Parent = Model
			local Part = Block(Holder, `{Name}-part`, CFrame.new(Center + Vector3.new(16, 20 - (Index - 1) * 2.5, 0)), Vector3.new(0.2, 0.2, 0.2), nil, nil, 1)
			local A0, A1 = Ends(Part, Vector3.new(0, 0.5, 0))
			local T = Instance.new("Trail")
			T.Name = Name
			T.Attachment0, T.Attachment1 = A0, A1
			T.Lifetime = 10
			T.LightEmission, T.LightInfluence, T.Brightness = 0, 0, 1
			T.FaceCamera = true
			T.Enabled = false
			T.Parent = Part
		end
		for Index, Name in { "b-ref", "b-out" } do
			local Part = Block(Model, `{Name}-part`, CFrame.new(Center + Vector3.new(-2, 8 - (Index - 1) * 2, 0)), Vector3.new(0.2, 0.2, 0.2), nil, nil, 1)
			local A0, A1 = Ends(Part, Vector3.new(6, 0, 0))
			local B = Instance.new("Beam")
			B.Name = Name
			B.Attachment0, B.Attachment1 = A0, A1
			B.Texture = Context.StripeTexture or SQUARE
			B.TextureMode = Enum.TextureMode.Stretch
			B.TextureLength = 1
			B.TextureSpeed = 0.25
			B.Width0, B.Width1 = 1, 1
			B.FaceCamera = true
			B.LightEmission, B.LightInfluence, B.Brightness = 0, 0, 1
			B.Segments = 1
			B.Parent = Part
		end
		for Row, Class in { "Fire", "Smoke", "Sparkles" } do
			for Column, Case in { "ref", "out", "late" } do
				local Part = Block(Model, `{Class}-{Case}-part`, CFrame.new(Center + Vector3.new(36 - ((Row - 1) * 3 + Column - 1) * 9, -20, 0)), Vector3.new(1, 1, 1), nil, nil, 1)
				local Effect = Instance.new(Class) :: any
				Effect.Name = `{Class}-{Case}`
				if Class == "Fire" then
					Effect.Size = 2
					Effect.Heat = 9
				elseif Class == "Smoke" then
					Effect.RiseVelocity = 4
					Effect.Size = 0.5
					Effect.Opacity = 0.5
					Effect.Color = Color3.new(1, 1, 1)
				end
				Effect.Enabled = false
				Effect.Parent = Part
			end
		end
	end

	-- random2: Random sheets past particle 127, with FlipbookStartRandom, and cross-faded
	do
		local Center = Vector3.new(14000, 0, 0)
		local Model = Group("random2", Center, { eye = { 14000, 0, -40 }, target = { 14000, 0, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 30)), Vector3.new(200, 120, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		local Sheet8 = {
			Size = Constant(0.6),
			Lifetime = NumberRange.new(5, 5),
			Texture = Context.Sheet8Texture or SQUARE,
			FlipbookLayout = Enum.ParticleFlipbookLayout.Grid8x8,
			FlipbookMode = Enum.ParticleFlipbookMode.Random,
			FlipbookFramerate = NumberRange.new(1, 1),
			FlipbookBlendFrames = false,
		}
		for Index = 1, 256 do
			local Column, Row = (Index - 1) % 16, (Index - 1) // 16
			Emitter(Anchor(Model, `phase-{Index}-anchor`, Center + Vector3.new(30 + (7.5 - Column) * 1.5, (7.5 - Row) * 1.5, 0)), `phase-{Index}`, Sheet8)
		end
		for Row = 1, 9 do
			for Column = 1, 8 do
				local Framerate = if Row <= 4 then 60 elseif Row <= 8 then 20 else 7.5
				Emitter(Anchor(Model, `start-{Row}-{Column}-anchor`, Center + Vector3.new(13 - (Column - 1) * 1.5, 7 - (Row - 1) * 1.5, 0)), `start-{Row}-{Column}`, {
					Size = Constant(0.6),
					Lifetime = NumberRange.new(5, 5),
					Texture = Context.Sheet8Texture or SQUARE,
					FlipbookLayout = Enum.ParticleFlipbookLayout.Grid8x8,
					FlipbookMode = Enum.ParticleFlipbookMode.Random,
					FlipbookFramerate = NumberRange.new(Framerate, Framerate),
					FlipbookStartRandom = Row ~= 4 and Row ~= 8,
				})
			end
		end
		for Set, Name in { "X1", "X2" } do
			for Index = 0, 63 do
				local Row, Column = Index // 8, Index % 8
				Emitter(Anchor(Model, `{Name}-{Index}-anchor`, Center + Vector3.new(-1 - (Set - 1) * 10 - Column * 1.25, 7 - Row * 1.25, 0)), `{Name}-{Index}`, {
					Size = Constant(0.45),
					Lifetime = NumberRange.new(5, 5),
					Texture = Context.RgbwTexture or SQUARE,
					FlipbookLayout = Enum.ParticleFlipbookLayout.Grid2x2,
					FlipbookMode = Enum.ParticleFlipbookMode.Random,
					FlipbookFramerate = NumberRange.new(Set, Set),
					FlipbookBlendFrames = true,
				})
			end
		end
	end

	-- crossfade2: two partly transparent frames of different colours cross-faded
	do
		local Center = Vector3.new(13000, 0, 0)
		local Model = Group("crossfade2", Center, { eye = { 13000, 0, -30 }, target = { 13000, 0, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 30)), Vector3.new(200, 120, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		for _, Case in { { "black", 9, 0 }, { "white", 0, 0 }, { "add", -9, 1 } } do
			Emitter(Anchor(Model, `{Case[1]}-anchor`, Center + Vector3.new(Case[2], 2, 0)), Case[1], {
				Size = Constant(3),
				Lifetime = NumberRange.new(0.3, 0.3),
				Texture = Context.CrossPatchesTexture or SQUARE,
				LightEmission = Case[3],
				FlipbookLayout = Enum.ParticleFlipbookLayout.Grid2x2,
				FlipbookMode = Enum.ParticleFlipbookMode.OneShot,
				FlipbookBlendFrames = true,
			})
		end
		Emitter(Anchor(Model, "bg-anchor", Center + Vector3.new(0, 2, 3)), "bg", { Size = Constant(3.5), Lifetime = NumberRange.new(20, 20) })
	end

	-- parentout3: a trail whose attachments leave the world, ForceFields and Explosions parented out and back
	do
		local Center = Vector3.new(15000, 0, 0)
		local Model = Group("parentout3", Center, { eye = { 15000, 0, -90 }, target = { 15000, 0, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 40)), Vector3.new(400, 300, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		for Index, Name in { "ta-ref", "ta-out", "ta-one", "ta-tout" } do
			local Holder = Instance.new("Model")
			Holder.Name = `{Name}-holder`
			Holder.Parent = Model
			local Start = Center + Vector3.new(16, 20 - (Index - 1) * 2.5, 0)
			local Mover = Block(Holder, `{Name}-mover`, CFrame.new(Start), Vector3.new(0.2, 0.2, 0.2), nil, nil, 1)
			local A0 = Instance.new("Attachment")
			A0.Name = "A0"
			A0.Position = Vector3.new(0, 0.5, 0)
			A0.Parent = Mover
			local A1 = Instance.new("Attachment")
			A1.Name = "A1"
			A1.Position = Vector3.new(0, -0.5, 0)
			A1.Parent = Mover
			local Still = Block(Model, `{Name}-still`, CFrame.new(Start + Vector3.new(4, 0, 0)), Vector3.new(0.2, 0.2, 0.2), nil, nil, 1)
			local T = Instance.new("Trail")
			T.Name = Name
			T.Attachment0, T.Attachment1 = A0, A1
			T.Lifetime = 10
			T.MinLength = 0
			T.LightEmission, T.LightInfluence, T.Brightness = 0, 0, 1
			T.FaceCamera = true
			T.Enabled = false
			T.Parent = if Name == "ta-tout" then Mover else Still
		end
		for Index, Name in { "ff-ref", "ff-out", "ff-new", "ff-vis" } do
			local Rig = Instance.new("Model")
			Rig.Name = `{Name}-rig`
			local Position = Center + Vector3.new(24 - (Index - 1) * 16, 0, 0)
			Block(Rig, "Torso", CFrame.new(Position), Vector3.new(2, 2, 1), nil, nil, 1)
			Block(Rig, "Head", CFrame.new(Position + Vector3.new(0, 1.5, 0)), Vector3.new(2, 1, 1), nil, nil, 1)
			local Humanoid = Instance.new("Humanoid")
			Humanoid.RequiresNeck = false
			Humanoid.DisplayDistanceType = Enum.HumanoidDisplayDistanceType.None
			Humanoid.HealthDisplayType = Enum.HumanoidHealthDisplayType.AlwaysOff
			Humanoid.Parent = Rig
			Rig.Parent = Model
			local Field = Instance.new("ForceField")
			Field.Name = Name
			Field.Parent = Rig
		end
		-- where a job's Explosions go off (an Explosion in the model would go off as it loads)
		for Index, Name in { "ex-ref", "ex-out", "ex-late", "ex-new" } do
			Block(Model, `{Name}-at`, CFrame.new(Center + Vector3.new(36 - (Index - 1) * 24, -22, 0)), Vector3.new(0.2, 0.2, 0.2), nil, nil, 1)
		end
	end

	-- parentout: emitters a job parents out of the world and back
	do
		local Center = Vector3.new(7000, 0, 0)
		local Model = Group("parentout", Center, { eye = { 7000, 8, -40 }, target = { 7000, 8, 0 }, fov = 40 })
		Block(Model, "Backdrop", CFrame.new(Center + Vector3.new(0, 0, 30)), Vector3.new(200, 120, 1), Color3.new(0, 0, 0), Enum.Material.Neon)
		local Column = { Size = Constant(0.3), Speed = NumberRange.new(30, 30), Lifetime = NumberRange.new(5, 5), Rate = 10, Enabled = false }
		for Index, Name in { "po-ref", "po-out-back", "po-emit-out", "po-model" } do
			local Holder = Model
			if Name == "po-model" then
				Holder = Instance.new("Model")
				Holder.Name = "po-holder"
				Holder.Parent = Model
			end
			local E = Emitter(Anchor(Holder, `{Name}-anchor`, Center + Vector3.new((Index - 2.5) * 2, 0, 0)), Name, Column)
			if Name == "po-emit-out" then E.Rate = 0 end
		end
		Emitter(Anchor(Model, "po-age-anchor", Center + Vector3.new(-6, 0, 0)), "po-age", { Size = Constant(0.3), Speed = NumberRange.new(30, 30), Lifetime = NumberRange.new(5, 5) })
	end

	Root.Parent = workspace
	return { groups = Groups }
end

# Running Luau scripts as input

Both `r-object render` and `r-object video` accept a `.luau` script directly. `r-object` executes the script in [r-engine](https://github.com/Anime-Vanguards/r-engine) (`r-engine`) and renders whatever it places in `Workspace`. You can iterate on procedural models or scripted effects offline this way before bringing the same script into Studio.

Implementation: `crates/r-object/src/script.rs`.

## Example

```luau
-- Build.luau
return function(Context)
	local Model = Instance.new("Model")
	for Index = 0, (Context.Floors or 5) - 1 do
		local Part = Instance.new("Part")
		Part.Anchored = true
		Part.Size = Vector3.new(4 - Index * 0.6, 2, 4 - Index * 0.6)
		Part.Position = Vector3.new(0, 1 + Index * 2, 0)
		Part.Parent = Model
	end
	Model.Parent = workspace
end
```

```sh
r-object render Build.luau --views front,iso --context '{"Floors":3}'
r-object render Build.luau --time 1                   # After 1 s of tweens and task.wait()
r-object render Build.luau --mount ReplicatedStorage/Shared=src/shared
r-object video Build.luau --duration 2
```

## How script runs work

- **Harness format:** Write a `ModuleScript` returning `function(Context)` (or `{ Run = function(Context) ... end }`). `Context` receives the JSON fields passed via `--context`. The script may yield (`task.wait`, etc.).
- **Simulation scope:** Scripts run in play mode at 60 FPS with `TweenService`, `task`, `RunService` events, `:Emit()`, and `AnimationTrack`s active. Physics simulation, server scripts, and CSG (`UnionAsync`) are not emulated (see `r-engine`'s [What is not simulated](https://github.com/Anime-Vanguards/r-engine/blob/main/docs/cli.md#what-is-not-simulated)).
- **Timeline capture:** `r-object render` records up to `--time` (default `0`, which captures what the script builds synchronously) and renders that timestamp. `r-object video` records through the clip duration. The generated recording is the playback. Passing `--playback` is rejected, while CLI overrides like `--emit`, `--set`, and `--tween` layer on top ([playback.md](playback.md)). A script's clip plays the sounds its run recorded ([video.md](video.md#sound)).
- **`EditableMesh` and `EditableImage`:** `r-engine` records a `MeshPart` bound to an `EditableMesh` as a snapshot of the mesh (a `file://` FileMesh under its state dir's `editable-meshes`) and an `EditableImage` as a PNG under `editable-images`. `r-object` draws such a `MeshPart` without any shadow, as Roblox does. A part made from the mesh's `CreateDataModelContentAsync` copy casts shadows in Roblox: `r-engine` (after v0.15.0) records its snapshot under `mesh-copies` instead, and `r-object` draws it with them.
- **Mounting dependencies (`--mount`):** Pass `--mount Service/Name=<dir|file>` (repeatable) to mount Luau directories or model files for `require`, as `r-engine --mount` does. Script runs always start in a clean world without mounting unrelated default projects or Studio snapshots. `--offline` is forwarded to `r-engine`.
- **Outputs:** Standard render/video outputs go to `--out` (default `<state dir>/out/<script>`, or `<script>-video` for video), along with the raw recording (`scene.rbxm`, `playback.json`, `events.json`, and `script.json`) under `<out>/record/`. The CLI summary includes a `script` block with status, frame count, instance count, and errors (also printed as `r-object: script error: ...`). A script that errors is still drawn, with status `error`, although `r-engine record` exits `1` for it. If the script leaves `Workspace` empty, `r-object` fails with an error explaining why.

## Locating `r-engine`

`r-object` looks for a release build (`cargo build --release`) of `r-engine` in `R_OBJECT_R_ENGINE`, else in `../r-engine` beside the `r-object` checkout. A standalone `r-object` binary has no checkout, so it finds `r-engine` only through `R_OBJECT_R_ENGINE` ([building.md](building.md#what-needs-a-checkout)).

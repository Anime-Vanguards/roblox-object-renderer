# `r-object render`: inputs, cameras, and outputs

`r-object render` draws one or more PNG views of a Roblox model, place, asset ID, live Studio export, or `.luau` script.

This page is the CLI reference. For rendering rules see [rendering.md](rendering.md), for asset caching see [assets.md](assets.md), and for effect timelines see [playback.md](playback.md).

`<state dir>` refers to the active [state directory](building.md#standalone-commands-and-state) (`<checkout>/.cache` in a source checkout).

```sh
r-object render path/to/Model.rbxm                                         # <state dir>/out/Model/render.png
r-object render Model.rbxm --views front,iso,turntable:8 --size 1024x1024 --out out/model
r-object render 1234567890                                                 # Download and render an asset ID
r-object render ReplicatedStorage.Models.Character --studio "My Place"     # Read-only export from open Studio
r-object render Build.luau --views iso                                     # Execute script in r-engine and render Workspace
```

## Supported inputs

- **Local files:** `.rbxm`, `.rbxmx`, `.rbxl`, `.rbxlx` (places render `Workspace`), and `.rbx` archives of a place or a model ([archives.md](archives.md)). Use `--select <path>` to render only one instance inside a file.
- **Asset IDs:** Bare numeric IDs or `rbxassetid://` URIs.
- **Live Studio (`--studio <name>`):** A dotted instance path exported read-only via `SerializationService` along with the place's `MaterialVariant`s. Requires a local Studio MCP bridge ([parity.md](parity.md)).
- **Luau scripts (`.luau`):** Executed in `r-engine`; `r-object` renders what the script parents into `Workspace` ([scripts.md](scripts.md)).

### Generated rig previews

When rebuilding a rig as posed MeshParts, copy each part's `InitialSize` along with its `MeshId` and `Size`. `r-object` uses `Size / InitialSize` to scale the mesh around its origin. Where `InitialSize` is omitted and the model loads it as zero, `r-object` takes unit dimensions as the reference.

Use Lune 0.10.5 or later to extract the reference sizes from a Studio-exported rig with unique MeshPart names. The tool prints a JSON object keyed by part name, with each value holding the X, Y and Z dimensions.

```sh
lune run tools/mesh-initial-sizes.luau rig.rbxm > mesh-initial-sizes.json
```

## Cameras and views

| Option | Description |
|---|---|
| `--views LIST` | Comma-separated presets: `front`, `back`, `left`, `right`, `top`, `bottom`, `iso`, `default`, `turntable:N`. |
| `--yaw`, `--pitch`, `--fov` | Single custom orbit camera framing the model bounds (if no visible parts exist, e.g., an invisible-part VFX model, frames visible effects at the rendered timestamp). |
| `--camera JSON` | Explicit camera object, e.g. `{"mode":"lookAt","eye":[0,5,-10],"target":[0,2,0],"fov":40}` or `{"mode":"orbit","yaw":25,"pitch":10,"fov":35}`. A look-at or orbit camera is placed as Roblox's `CFrame.lookAt(eye, target)`, also when it looks straight up or down. Passing a JSON array renders `camera1`, `camera2`, ... from a single scene load. |
| `--focus <instance>` | Frame a specific descendant (full dotted path or trailing name like `Head`) while keeping the rest of the scene visible around it. |
| `--frame minX,minY,minZ,maxX,maxY,maxZ` | Frame an explicit world bounding box (useful with the union of `stats.framed` across a timeline to keep framing locked). |
| `--camera-from <dir>` | Reuse matching named cameras from an earlier render or `r-object cost` output (with an `r-object cost` dir, omitting `--views` renders all gameplay views). |

Direct camera options draw the field of view as given, so clamp a raw Roblox `Camera` value to the client's 1–120° range first.

Tip: Appending `#lod=N` to a mesh URI forces LOD level `N` from that mesh file's chain.

## Image options

- `--size WxH`: output dimensions in pixels (default `1536x1536`).
- `--supersample N`: render at `N`x resolution and downsample.
- `--msaa 1|4`: multisample antialiasing level.
- `--background sky|transparent|#rrggbb`: background mode.
- `--no-bloom`: disable bloom post-processing.
- `--no-billboards` (job JSON: `"noBillboards"`): leave out every `BillboardGui`, the tags, counters and name plates a game floats over its world, for a clean shot of a map. `SurfaceGui`s stay, as they are drawn on parts (signs, a moon); to leave out a single GUI or part, use `--parent "<path>="`.

## Game LODs and culling (`--lod`)

By default, `r-object` renders every part and every mesh at full detail (LOD 0). Pass `--lod` to preview what a live Roblox client actually draws:

- **`--lod roblox[:QUALITY]`:** Selects each `MeshPart`'s LOD level based on FOV-scaled camera distance (`d * tan(fov/2) / tan(35°)`: LOD 0 under 250 studs, then switch points at 500, 2,000, and 3,000) and `RenderFidelity` (`Performance` uses all chain levels; `Automatic` uses high-quality levels; `Precise` uses full detail; shadows always stay full detail). Also applies graphics-quality culling for tiny or distant parts (300 studs at quality 1–3, 700 at quality 10; quality defaults to 21). See [cost.md](cost.md#levels-of-detail).
- **`--lod levels`:** Switches mesh LOD levels without distance/size culling (for A/B comparisons against full detail).

`summary.json` records per-view LOD counts under `lod` (`levels`, per-mesh `meshes`, `culled` count, and `unchained` count for `Performance` meshes whose level-of-detail file did not load, which `r-object` renders at full detail). `r-object video`, `r-object compare`, and render jobs (`"lod": "roblox:21"`) accept `--lod` as well.

## Graphics quality levels (`--quality`)

By default every view draws what a Roblox client draws at its highest graphics quality level, 21, under the scene's `LightingStyle` and `PrioritizeLightingQuality`. With `PrioritizeLightingQuality` false, local lights are drawn per pixel only to 284 studs from the camera, and under `LightingStyle` Soft with it false there are no sun shadow maps and every face turned away from the sun takes its light as described below. `--quality <1-21>` draws what a client draws at a lower level, also under the scene's `LightingStyle` and `PrioritizeLightingQuality`. It works in `r-object render` and `r-object video`, and as `"quality": N` in a view of a render job or a service request. The levels were measured in the Roblox engine 0.747 with `fixtures/quality-levels.luau` ([rendering.md](rendering.md), "Graphics quality levels"). With `--quality`, a view draws:

- the sun's shadow maps only within the level's distance of the camera, the voxel light grid's softer sun past it (none of the maps below level 8) within the chunks the engine keeps round the view's focus;
- local lights per pixel, with their shadows, only within the level's distance of the camera (none below level 14, or 17 under `PrioritizeLightingQuality` false: every surface takes the lights' voxels, as under `LightingStyle` Soft), the voxels past it;
- the share of each `ParticleEmitter`'s `Rate` the level makes (`max(level, 2) / 21`; `Emit` bursts in full);
- per-pixel lighting, with the sun's glint, only for parts whose cluster is within the level's distance of the view's focus (none at levels 1 to 4, 9.85 studs at 5, 34 at 6, 73 at 7, 382 at 12, 775 at 16, 935 at 17, 1,200 from 19; under `PrioritizeLightingQuality` false none to 6, 2.1 studs at 7, 98 at 12, 490 at 16). A part's cluster is the parts whose middles share its 128 x 64 x 128-stud cell of the world, measured by the box round them all; the focus is what a look-at or orbit camera looks at, else the camera itself. Past it a part is lit by vertex: its sun glint taken at its corners (a large floor shows none), no metalness, no normal maps, and the sky's light the same from every side;
- faces turned away from the sun taking 0.41 times its light at their angle (times 1 - `EnvironmentDiffuseScale`, so none under a fully diffuse sky) on parts whose cluster lies farther from the focus than the level's distance: every part at levels 1 to 5, 5 studs at 6, 19.5 at 7, 66.5 at 9, 177 at 12, 391.5 at 16, 599.5 from 19 (under `PrioritizeLightingQuality` false every part to 9, 51 studs at 13, 207.5 at 16; under `LightingStyle` Soft with it false every part at every level); nearer, none. Level 21 draws it too, past 599.5 studs;
- the high-quality shading only within the level's distance of the camera (from level 7: 55 studs, 142 at 9, 310 at 12, 547 at 15, 756 at 17, everywhere from 18), fading over a quarter of that distance each way: past it metals and `Foil` reflect no sky and are drawn as any surface, nothing shows the sky's specular, and normal maps lie flat;
- no glow at levels 1-5; at 6-11 a glow made from an eighth of the picture, each of its texels taking the light two pixels across from its middle, held to 1 and blurred, which a `BloomEffect`'s `Threshold`, `Intensity` and `Size` act on as they do from level 12 (so Neon far over the threshold glows alike with a lower `Threshold` or a higher `Intensity`, and a sunlit wall just over a low `Threshold` glows by its excess); the whole glow from 12;
- ambient occlusion from level 20; no anti-aliasing below level 17, 2 samples at 17 (4 on a GPU without 2-sample targets), 4 from 18; `SunRaysEffect` and `DepthOfFieldEffect` from level 16; `BlurEffect` at every level;
- without `--lod`: each `MeshPart` at its level of detail, as `--lod` draws it, and none of the parts that the client's view distance and size cull leave out at that level (500 studs at level 1, 1,600 at 4 to 12, 10,000 at 17, 100,000 from 18), from the camera and from the view's focus (what a look-at or orbit camera looks at, else the camera). `summary.json`'s `lod` says `"client": true`. With `--lod roblox:N` the cull is the one for Studio's edit quality instead.

Level 21 with `--quality 21` differs from the default only in the levels of detail and the cull.
This build's Terrain Clouds draw one look at every level.

## Lighting, materials, and map backdrops

- `--lighting-from <place>`: borrow `Lighting` (properties, `Sky`, `Atmosphere`, post effects) from another place file. Without it, `r-object` uses Roblox default lighting.
- `--materials-from <place>`: borrow `MaterialService` (`Use2022Materials` and `MaterialVariant`s); a place without one lends the pre-2022 materials, as Roblox loads it. Without it a model draws the 2022 materials and a place its own.
- `--map <file>`: render another place's `Workspace` (or a model's top-level instances) around your input inside a root `Map` folder (`Map (setting)` if your input already has a `Map`), adopting that file's lighting and materials (a map place without a `MaterialService`: the pre-2022 materials) unless `--lighting-from` / `--materials-from` override them. Orbit framing, `stats.framed`, and authoring lints still target only your input (`Scene::framing_subject`).
- `--map-origin x,y,z[,yaw]`: offset and rotate the backdrop map so `(x, y, z)` aligns with your input's origin (e.g., placing an attack effect where a character stands). Both `render` and `video` support `--map` and `--map-origin`.

## Collision view (`--collision`)

`--collision [collide|query|touch|all]` renders physics collision shapes (`scene/collision.rs`) instead of visual geometry: convex hulls (distinct colors) or bounding boxes (`Box` fidelity in warm gray) for MeshParts/unions, primitive shapes for Parts (ignoring `SpecialMesh`), and invisible parts (`Transparency = 1`), with textures and effects omitted. By default it draws `CanCollide` parts.

> Note: Decoding saved Roblox collision geometry requires a decoder not included in this public repository; public builds reject `--collision`.

## Output files and pixel IDs

By default, `r-object render` writes one PNG per view plus `summary.json` (cameras, part count, scene bounds, `stats.framed`, particle/beam/trail counts, `guis` drawn and skipped with reasons, missing assets with reasons, and timings). Pass `--json` to print the summary to stdout.

Additional machine-readable outputs:
- **`--ids`** (job JSON: `"ids": true`): writes `<view>.ids.png` (24-bit part index + 1 encoded in RGB low-byte-first, `0` = background), `<view>.depth.png` (the same pass's depth, below), `parts.json` (path, class, material, transparency, position) and `visible.json` (visible pixel counts per part per view). Each view in `summary.json` names its files as `idsFile` and `depthFile`. Combine with `--no-png` to run fast visibility sweeps without encoding color PNGs.
- **`--alone <instance>`** (with `--ids`; job JSON: `"alone"`): computes how much of an instance is unoccluded in each view. It returns `shown` (visible pixels in the full scene) and `whole` (visible pixels when rendered alone from the same camera) in a single command.
- **`<view>.depth.png`** (with `--ids`; library API `ViewImage::depth`): each pixel is one little-endian 32-bit float, its four bytes in R, G, B and A, low byte first. It is reversed infinite Z, `near / distance along the view` (1 at the near plane), and `0` where the pass drew nothing. It is the depth of the surface the ids name, so see-through parts count and decals, particles, beams and trails do not. Like the ids, it samples each pixel's centre and ignores texture alpha. The few things the pass draws without a part of their own (the pins of hinge and motor surfaces) have a depth and id `0`. Read it with, for example, `numpy.asarray(Image.open(path).convert("RGBA")).view("<f4")[..., 0]`.
- **`"layers": true`** (library API `ViewRequest::layers`): reads back frontmost opaque part ID/depth plus GPU-counted transparent/decal overdraw fragments per pixel (`ViewImage::layers`), used by `r-object cost` ([cost-loop.md](cost-loop.md)).

## Authoring lints

Both `render` and `video` report `weightless` in `summary.json` (and stderr): active `ParticleEmitter`s with `Speed.Max > 8` studs/s, `Drag <= 0`, and `Acceleration` below `0.5` studs/s² on every axis.

```json
{ "count": 3, "flying": 21, "share": 0.143, "emitters": [{ "path": "...", "copies": 2, "speed": 40, "particles": 120 }], "line": "..." }
```

Dormant emitters and legacy effects are excluded; properties reflect playback sets/tweens at the rendered moment. Hand-authored VFX rarely leave fast particles completely weightless (~4.7% of the 57k emitters faster than 8 studs/s in one game's attack effects). `r-object video` adds more VFX lints ([video.md](video.md#what-the-summary-measures)).

## Inspecting and diffing renders

For text-based inspection and visual regression checks:
- **`r-object inspect <out>`:** Lists parts sorted by image coverage percentage (class, material, transparency). Add `--at X,Y` to identify the part at a specific pixel, with the world position of its surface there and that point's distance from the camera in studs (`position` and `distance` with `--json`), worked out from the view's recorded `camera`, `fov` and `near` and its `depth.png`. A pixel where nothing was drawn, or a render without the depth file, gives no position and says why (`noPosition`). Requires a render created with `--ids`.
- **`r-object diff <before> <after>`:** Compares matching views across two render directories, reporting changed pixel fraction, bounding region, parts that gained/lost pixels (when both used `--ids`), and writing `<view>.diff.png` (changed pixels highlighted in orange over grayscale).

Both commands accept `--json`.

## GUIs (`SurfaceGui`, `BillboardGui`, `ScreenGui`, `ViewportFrame`)

- **UI rendering via `r-interface`:** `SurfaceGui`s, `BillboardGui`s, and `ScreenGui`s are rendered by [r-interface](https://github.com/Anime-Vanguards/r-interface). `r-object` locates `r-interface` in order: `R_OBJECT_R_INTERFACE`, `R_INTERFACE_HOME` (each a checkout directory or its `cli/r-interface.mjs`), `../r-interface` beside an `r-object` checkout, and `r-interface` / `r-interface.mjs` on `PATH` (if `R_OBJECT_R_INTERFACE` is explicitly set to a path that is not a valid `r-interface` checkout, `r-object` warns and does not fall through to another install); Node is located via `R_OBJECT_NODE` or `PATH`. A `SurfaceGui` is laid out at the view's device scale per canvas pixel (its GUI scale to the nearest quarter, at least 1: 1 at `@1`, 1.5 for a 1116-pixel tall image at the default scale; `TextBounds`, line breaks, `AutomaticSize`) and its text drawn from glyphs of that many texels a canvas pixel, magnified with the view, as a Roblox client draws it; this needs an `r-interface` with `--glyph-scale` (newer than v0.14.0), and with an older one `r-object` draws `SurfaceGui` text at the image's scale and says so in `summary.json`'s `warnings`. Each `SurfaceGui`'s and `BillboardGui`'s content goes to `r-interface` marked with its kind (the `RInterfaceWorldGui` attribute on its `ScreenGui` in `r-interface`'s atlas), so a `Path2D` in either is drawn as a client draws it in the world (its strip solid at 4 samples a pixel: `Thickness` 1, 2 and 4 are 2, 3 and 5 canvas px wide) and a `BillboardGui`'s `TextScaled` text by a client's billboard rule (its layout at `TextSize` 100 scaled to 0.99 of the box's fit, fractional `TextBounds`, soft glyphs); an `r-interface` without that draws them as a `ScreenGui`'s and `r-object` says so in `warnings`. `summary.json` records every GUI under `guis.drawn` (paths drawn in at least one view) and `guis.skipped` (`{path, reason}` for disabled, out-of-range, back-facing, missing-adornee, `R_OBJECT_NO_GUIS`, missing/invalid `r-interface`, or failed GUIs). Disable entirely with `R_OBJECT_NO_GUIS=1`; `R_OBJECT_NO_GUIS=screen` leaves out only the `ScreenGui`s and Roblox's own GUI and keeps the world's GUIs, as a program that draws the screen's GUIs itself has them (r-interface's `play`).
- **Caching & service:** GUI renders are cached by content hash in memory and `<state dir>/guis` (per `r-interface` build). `r-object` communicates directly with `r-interface`'s render service once started (`R_OBJECT_R_INTERFACE_DIRECT=0` forces Node CLI calls), and video jobs prefetch animated GUI frames asynchronously ahead of GPU submission. Roblox's own GUI over a recording of play is drawn in as few `r-interface` runs as its states allow (one `r-interface sequence` for a hit and the frames around it), and a run also draws the states of the clip's next 240 frames ahead of time. `r-interface` builds differ in the frame in which they show a change, and their version does not say which, so `r-object` has each build draw one short run the first time it draws this GUI. One clip adds at most 64 MB of it to `<state dir>/guis`.
- **Scale:** Per-view `guiScale` controls device pixels per GUI pixel (defaults to `image_height / 744`, matching Studio's 1.5x at 1116 px height); on the command line `--size WIDTHxHEIGHT@SCALE` sets it (`--size 1920x1080@1` draws GUIs as a Roblox client at DPI scale 1 does).
- **Lighting and sampling in the world:** A `SurfaceGui`'s or `BillboardGui`'s `LightInfluence` mixes its colour at `Brightness` with the light a white surface facing it takes, as a Roblox client lights it: the sun through its shadow (0.41 of it from behind, times 1 - `EnvironmentDiffuseScale`, through the light grid's voxel sun under `GlobalShadows`, so a thicker holder keeps less of it), local lights with their shadows, `Ambient`, and `OutdoorAmbient` and the sky's light as far as the light grid lets them through (the sky's light the same whichever way the GUI faces). Its content is read as the client draws it, at the four sample positions of 4x MSAA, and a `SurfaceGui`'s image holds a whole number of texels per canvas pixel by how much the view magnifies it (1, 2, 3, 6, 12...), so that its frames keep sharp edges, minified or magnified.
- **`ViewportFrame`s:** Clipped and rounded by `UICorner`, turned with the frame's `Rotation`. Portal-style `SurfaceGui` ViewportFrames whose camera looks through the face render from the main camera's perspective (with mesh vertex alpha punching through the background). Standard ViewportFrames (in a `SurfaceGui`, `BillboardGui` or `ScreenGui`) render through their own camera (its `CurrentCamera`, else `CameraCFrame` / `CameraFieldOfView`) using their `Ambient`, `LightColor`, `LightDirection`, a `Sky` child (half its light, diffuse and reflected, metals metallic), the place's materials (also those `--materials-from` lends), `ImageColor3`, `ImageTransparency`, and `UIGradient` (its colours mixed in squared values, as a Roblox client mixes them), at the frame's proportions (at most 2048 pixels on the longer side; a `ScreenGui`'s at the frame's size in GUI pixels, stretched over it, as Studio draws it, a `SurfaceGui`'s or `BillboardGui`'s as many pixels tall as the frame shows); Glass blended as a Roblox client draws it in a frame (at its lowest quality: nothing behind it moves, its surface and what is behind mixed in display values), every surface showing a little light whatever its colour; a `MeshPart`'s vertex alpha is the picture's alpha, so a mesh at alpha 0 hides what lies behind it in the frame's world and lets what is under the picture show there (the frame's background, or with none what is under the frame).
- **`ScreenGui`s:** `ScreenGui`s inside a `PlayerGui` (such as from an `r-engine` recording) and, for a place, those in its `StarterGui` (a client copies them into its `PlayerGui` once its character spawns; not with `CharacterAutoLoads` off or `--select`) are composited over the final post-processed frame in `DisplayOrder` (a tie: the later child on top), their ViewportFrames' worlds included (a full-screen frame whose camera follows the main camera draws its world over the scene), at the view's own pixels up to 4K. In a recording of play `ScreenInsets` lays them out as a client does: `CoreUISafeInsets` (the default) below the 58-pixel top bar, `TopbarSafeInsets` in the top bar's free band right of Roblox's menu and chat buttons (from 164 GUI pixels; 120 while the game has chat turned off, between them while the buttons move after it turns, 0 on a gamepad, which shows no buttons), `None` and `DeviceSafeInsets` over the whole view; none is clipped to its area. `ScreenGui`s in `Workspace` do not render.
- **Roblox's own GUI:** A recording of play is a client's screen, and over the game's GUI a client draws its own: the top bar's menu button and Unibar (menu and chat buttons), the player list with the local player's `DisplayName` and `leaderstats`, the health bar while the local character's `Humanoid` is hurt, and the red flash of a hit. `r-object` draws them over every `ScreenGui`, whatever its `DisplayOrder`, after the post effects, as `r-interface` draws them for a play-mode client (an `r-interface` newer than v0.14.0; with an older one they are left out and `summary.json`'s `warnings` says so), with what the recording holds at each frame: the core GUI switches the game turned (`StarterGui:SetCoreGuiEnabled` `Chat`, `PlayerList`, `Health`, `All` and `SetCore("TopbarEnabled")`), the local player's name and stats, its character's `Health`, and the frames before, for what moves (the Unibar after chat turns, the player list sliding in, the flash, which a hit during an earlier flash starts again, holds or leaves alone, as in a client). As in a client, whose top bar loads their images as they first show, a recording's first flash shows from the frame after the hit's own, and the health bar the first time it shows from two frames after. With `r-interface` v0.15.0 the Unibar is a few pixels off while it still moves after chat turned twice; the rest is the same with every `r-interface`. A recording from `r-engine` v0.15.0 or older holds none of it, and the defaults are drawn: everything on, chat on, full health. A place or model still (Studio's edit viewport) shows none. A recording made with `r-engine record --client-profile` whose profile's `device.kind` is `touch`, `phone` or `gamepad` shows that device's pieces (its `summary.json` says so; a touch screen shows no player list, a gamepad no menu button or Unibar), any other a desktop's; a touch screen's thumbstick and jump button are not drawn, and other players are not listed.
- **Names over heads:** A `Humanoid` whose model has a `Head` shows its `DisplayName` (else the model's name) and, when its `HealthDisplayType` shows one, a health bar over the head, as a Roblox client draws them: SourceSans at 24, 18 or 12 pixels by distance, over the finished image, fading out near `NameDisplayDistance`, hidden while a part stands between the camera and the head; `DisplayDistanceType` `None` shows none. A client recording's local player (its `~Players` root: the Player and its `Character`, which the playback can change) is the viewer: distances are measured from its character's `Head`, a `Viewer` humanoid shows within that character's `NameDisplayDistance`, the health bar fades by `HealthDisplayDistance` on its own, its `NameOcclusion` decides whether parts hide names (`EnemyOcclusion`: the names of its enemies' characters: players whose `TeamColor` differs from its own, or who are `Neutral` where it is not or the reverse; a rig no player has counts as `Neutral`), and its own name is not drawn. A player's name is in its team's `TeamColor` (white while `Neutral`), with a light edge when the colour is dark. In a recording a `Humanoid`'s health bar follows its live `Health` (a recording from `r-engine` v0.15.0 or older keeps none, and its humanoids are drawn at full health). Without one the camera stands in for it (a `Viewer` humanoid shows within 100 studs).

## Not rendered

- **Terrain:** Smooth terrain, water, and grass under `Workspace.Terrain` are skipped (only `Terrain.Clouds` render).
- **Layered clothing:** `WrapLayer` and `WrapTarget` meshes render as their authored mesh rather than deformed onto the character body, so an item can hide inside the body or stand off it. `summary.json`'s `warnings` says so in one line, naming the first item and counting the rest; the rest of the character draws as usual.

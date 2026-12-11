# r-object — Offline Renderer for Roblox 3D Objects

`r-object` renders Roblox 3D assets offline without opening Roblox Studio or launching a client. It accepts `.rbxm` / `.rbxmx` models, `.rbxl` / `.rbxlx` places, [`.rbx` archives](docs/archives.md) of either, Roblox asset IDs, live exports from an open Studio window, and `.luau` scripts.

Output targets Roblox Studio at maximum graphics quality (quality level 21, `Future` lighting), calibrated against captures taken in Roblox Studio on a capture place that `r-object studio open` launches ([docs/parity.md](docs/parity.md)). A background render service keeps the GPU device, pipelines, meshes, textures, and parsed models warm in memory so many processes can render in parallel.

> [!NOTE]
> Nearly all of the code in this repository was written by Anthropic's Claude under maintainer direction. The output is measured against Roblox Studio captures and backed by automated tests, but Claude wrote almost all of the implementation.

<a href="https://anime-vanguards.github.io/r-object/">
<picture>
<source media="(prefers-color-scheme: dark)" srcset="https://anime-vanguards.github.io/r-object/summary-dark.svg">
<img src="https://anime-vanguards.github.io/r-object/summary.svg" width="640" alt="r-object's share of CI checks that match Roblox, per category">
</picture>
</a>

[![A unit's attack effect playing in a match map, rendered by r-object](docs/media/effect-in-a-map.webp)](docs/media/effect-in-a-map.mp4)

An attack effect running inside a match map, rendered frame by frame with no Studio open. The game's own Luau ran inside [r-engine](https://github.com/Anime-Vanguards/r-engine) to record the scene and timeline, and `r-object` rendered the particles, beams, trails, and lighting. [Full-size MP4](docs/media/effect-in-a-map.mp4) (1920x1080, 3 s, looping).

![Studio and r-object side by side for three units and part of a scene](docs/media/studio-and-r-object.jpg)

Roblox Studio (left) vs. `r-object` (right) with identical camera and lighting settings across three units and a scene slice. The labels report the percentage of pixels across the full 1644x1116 frame within 2/255 and 8/255 of Studio. Studio frames are stored captures from Studio 0.741, and the `r-object` frames were drawn by `r-object` as it stood on 2026-11-06 (`r-object compare`, see [docs/parity.md](docs/parity.md)).

[![A unit on a glowing ring, the camera turning once round it](docs/media/unit-turntable.webp)](docs/media/unit-turntable.mp4)

An 8-second 360-degree turntable rendered with `r-object video --orbit 360`. Specular highlights, sky reflections, and bloom from the Neon ring track the moving camera. [MP4](docs/media/unit-turntable.mp4).


## Key capabilities

- **Still renders (`r-object render`)** — Render models, places, asset IDs, live Studio instances, and `.luau` scripts from any camera angle to PNG. Supports Parts, MeshParts, 2022 and pre-2022 materials, `SurfaceAppearance`, R6/R15 characters, local lights and shadows, sky, atmosphere, fog, post-processing, and GUIs via [r-interface](https://github.com/Anime-Vanguards/r-interface).
- **Effect playback and video (`r-object video`)** — Simulate particles, beams, trails, tweens, property changes, and motion over a timeline. Export stills or MP4, WebM, GIF, APNG, and PNG frame sequences.
- **Luau script inputs** — Pass a `.luau` script that builds a model or plays an effect. `r-object` runs it in [r-engine](https://github.com/Anime-Vanguards/r-engine), the Roblox engine emulator, and renders whatever it places in `Workspace` ([docs/scripts.md](docs/scripts.md)).
- **Rendering cost analysis (`r-object cost`)** — Estimate Roblox draw calls, triangles, LODs, and software occlusion per camera. Attribute costs to individual instances in estimated phone milliseconds, test edits in memory with visual diffs, and export the accepted changes as Luau scripts that [Lune](https://github.com/lune-org/lune) runs on a place file ([docs/cost-loop.md](docs/cost-loop.md)).
- **Studio parity harness (`r-object compare`, `r-object studio`)** — Load the same scene into the capture place that `r-object studio open` launches in Studio, capture it and diff it pixel by pixel against `r-object`. Needs Roblox Studio on Windows and a local Studio MCP bridge, which is not included ([docs/parity.md](docs/parity.md)).
- **Shared render service (`r-object service`)** — A persistent local daemon per [state directory](docs/building.md#standalone-commands-and-state) so multiple `r-object` invocations share GPU resources and caches concurrently.

## Quick start

### Option 1: Install a release binary

Download the zip for your platform from [Releases](https://github.com/Anime-Vanguards/r-object/releases) and place `r-object` (or `r-object.exe`) on your `PATH`.

Or install via [Rokit](https://github.com/rojo-rbx/rokit) in `rokit.toml`, with the [latest release](https://github.com/Anime-Vanguards/r-object/releases/latest)'s version in place of `0.1.0` (Aftman and Foreman also work with the same zip):

```toml
[tools]
r-object = "Anime-Vanguards/r-object@0.1.0"
```

> Use Rokit 1.0+ on Linux and macOS. Rokit 0.2.x cannot locate the `r-object` binary there because the executable name differs from the repository name.

For the latest changes on `main`, download the nightly [canary](https://github.com/Anime-Vanguards/r-object/releases/tag/canary) prerelease (untested as a release and subject to breakage).

Verify your install and run a quick render:

```sh
r-object --version
r-object render path/to/Model.rbxm --views iso --out out/model
```

Release binaries store caches and output state in your user cache directory; source builds default to `<checkout>/.cache`. See [docs/building.md](docs/building.md#standalone-commands-and-state) for exact paths, supported platforms, and release attestation verification.

### Option 2: Build from source

Requirements:
- **Rust 1.90+**
- **A GPU** supporting Vulkan, Direct3D 12, or Metal
- **Optional:** A local Roblox Player or Studio installation (it does not need to be running). `r-object` reads built-in textures, skies, avatar meshes, and fonts from it, or from the `content` folder that `R_OBJECT_ROBLOX_CONTENT` names. Without it, `r-object` still renders, but built-in skies, studs, and default particle textures will be missing.
- **Optional:** Roblox Studio and a local Studio MCP bridge are needed only for `--studio` exports and the parity tools (`r-object compare`, `r-object studio`, `r-object cost --check`; see [docs/parity.md](docs/parity.md)). `ffmpeg`, `r-interface`, `r-engine`, and a Roblox [Open Cloud API key](docs/assets.md#open-cloud-api-key), `.ROBLOSECURITY` cookie or [account broker](docs/assets.md#account-broker) are optional: `r-object` asks for every asset without a credential first and uses one only for an asset that needs it ([docs/assets.md](docs/assets.md#which-credential-is-tried)). See [docs/building.md](docs/building.md) for details and Cargo feature flags.

```sh
cargo build --release

# Common commands
target/release/r-object render path/to/Model.rbxm                                         # <state dir>/out/Model/render.png
target/release/r-object render Model.rbxm --views front,iso,turntable:8 --size 1024x1024 --out out/model
target/release/r-object render 1234567890                                                 # Render by asset ID
target/release/r-object render ReplicatedStorage.Models.Character --studio "My Place"     # Read-only export from open Studio
target/release/r-object render Build.luau --views iso                                     # Run script in r-engine and render Workspace
target/release/r-object video Effect.rbxm --duration 2                                    # Render an effect clip
target/release/r-object cost Map.rbxm --sweep 5                                           # Estimate map draw calls & occlusion
```

## Documentation

| Page | Covers |
|---|---|
| [docs/building.md](docs/building.md) | Release installs, verification, state paths, building from source, Cargo features, and x264 |
| [docs/render.md](docs/render.md) | `r-object render`: inputs, cameras, LODs, map backdrops, collision view, outputs, lints, inspect/diff, and GUIs |
| [docs/playback.md](docs/playback.md) | Effect timelines: playback CLI flags, JSON schema, emit modes, and dynamic Lighting |
| [docs/video.md](docs/video.md) | `r-object video`: cameras, formats, encoders, contact sheets, parallel copies, and VFX lints |
| [docs/scripts.md](docs/scripts.md) | Running `.luau` scripts via `r-engine` as render/video inputs |
| [docs/cost.md](docs/cost.md) | `r-object cost`: draw call batching, triangle counts, LODs, and software occlusion culling |
| [docs/cost-loop.md](docs/cost-loop.md) | Cost optimization workflow: per-instance phone ms attribution, findings, what-if edits, visual diffs, and Lune export |
| [docs/service.md](docs/service.md) | Background render service, concurrency, HTTP API, job JSON, memory admission, and profiling |
| [docs/viewport-worker.md](docs/viewport-worker.md) | `r-object viewport-worker`: persistent 3D worker and JSON protocol for `ViewportFrame`s |
| [docs/assets.md](docs/assets.md) | Asset downloads, Open Cloud API keys, account broker, GPU texture caches, shared content store, and disk management |
| [docs/parity.md](docs/parity.md) | Measuring parity against Studio: capture place, comparisons, calibration experiments |
| [docs/rendering.md](docs/rendering.md) | Renderer internals: scene extraction, color pipeline, lighting, shadows, sky, clouds, post effects, GUIs |
| [docs/materials.md](docs/materials.md) | Built-in materials (2022 & pre-2022), SurfaceAppearance, MaterialVariants, Neon, Glass, ForceField, decals, characters |
| [docs/particles.md](docs/particles.md) | Particles, beams, trails, and legacy effects |
| [docs/layout.md](docs/layout.md) | Repository directory and crate layout |

## Status and known limitations

`r-object` is used daily in production workflows by its maintainers, with Windows (MSVC) as the primary development platform. Prebuilt releases cover Windows `x86_64`, Linux `x86_64`, and macOS `arm64`. It is not published on crates.io, and CLI flags, job JSON schemas, and the fields of a render's [`summary.json`](docs/render.md#output-files-and-pixel-ids) may evolve between commits.

Current limitations:
- **No smooth terrain or water:** `Workspace.Terrain` geometry, water, and grass are skipped. Only Terrain `Clouds` are rendered.
- **No layered clothing fitting:** `WrapLayer` and `WrapTarget` meshes render as their raw authored geometry rather than fitted to the character rig, and the render's warnings say so.
- **Parts not in this repository:** this repository is published from the maintainers' internal one (see [CONTRIBUTING.md](CONTRIBUTING.md#how-pull-requests-are-merged)), which keeps a few parts back:
  - `--collision` requires a collision-data decoder that is not included here, so builds of this repository reject collision views.
  - Terrain `Clouds` use a generic volumetric model not calibrated to Studio ([docs/rendering.md](docs/rendering.md#clouds)).
  - Calibration experiments that depend on private/unpublished assets are omitted ([docs/parity.md](docs/parity.md)).
- **Parity tooling requirements:** `r-object compare`, `r-object studio`, and [`r-object cost --check`](docs/cost.md) require Roblox Studio on Windows and a local Studio MCP bridge, which is not included here; [docs/parity.md](docs/parity.md#requirements) describes the protocol it speaks.

## Contributing, security, and license

- **Contributing:** See [CONTRIBUTING.md](CONTRIBUTING.md) for dev setup, the pull request guidelines, what we cannot accept, and how pull requests are synced from our internal repo. Coding agents should read [AGENTS.md](AGENTS.md).
- **Security:** See [SECURITY.md](SECURITY.md) for private vulnerability reporting, Roblox API key, cookie and broker handling, and local HTTP listener security.
- **Support & conduct:** [SUPPORT.md](SUPPORT.md) · [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)
- **License:** Licensed under GPL-2.0-or-later ([LICENSE](LICENSE)). Because `r-object` links third-party crates under licenses including Apache-2.0, compiled binaries are distributed under GPL-3.0-or-later; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

Not affiliated with or endorsed by Roblox Corporation. Roblox, Roblox Studio, and Luau are trademarks of Roblox Corporation.

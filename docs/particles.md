# Particles, beams, and trails

`ror` renders Roblox `ParticleEmitter`, `Beam`, `Trail`, and legacy effect instances (`Fire`, `Smoke`, `Sparkles`, `Explosion`, and `ForceField` character shields).

Implementation: `crates/ror/src/render/particles.rs`, `render/beams.rs`, `shaders/particle.wgsl`, `beam.wgsl`, and `legacy.wgsl`. Timeline simulation lives in `crates/ror/src/scene/playback.rs` and `scene/particles.rs`.

## Static renders (no playback)

Without a playback timeline, a model renders as authored:
- Enabled `ParticleEmitter`s render in steady state (a deterministically seeded snapshot of `Rate * Lifetime` particles distributed across ages).
- A particle lives at most 20 seconds whatever its `Lifetime`, as in a Roblox client: past 20 its sequences over life, its `OneShot` flipbook and its end all run on 20 seconds, though the property keeps its value.
- A `VelocityParallel` particle lays its image's right edge along its motion and its up across the motion and the camera's view axis: a flat quad seen in perspective, which narrows as the motion turns towards the view axis and is edge-on where the eye shares that plane. Moving straight along the view axis it lies across the camera's right.
- `Beam`s render at rest.
- `Trail`s draw nothing, since trails require attachment movement.
- Legacy effects (`Fire`, `Smoke`, `Sparkles`, `ForceField` shields, and `Explosion`) render as particle bursts using Roblox Studio's built-in particle textures. As in a Roblox client, each `Sparkles` star carries a small white core that does not take `SparkleColor` (black `Sparkles` show faint white stars). A `Fire` sends a flame of `Color` and a spark of `SecondaryColor` every frame; its flames cover what is behind them in part and fade at random ages, so a far `Fire` dims as its flames pile up on a few pixels. Each `Smoke` puff leaves at about `RiseVelocity` studs a second, in a direction spread about the emitter's up axis, so a fast plume widens.

## Timed renders (with playback)

With a playback timeline ([playback.md](playback.md)), `ror` simulates emissions, property switches, tweens, and movement up to the requested time:
- Particles exist at the exact positions, sizes, colors, transparencies, rotations, and flipbook frames produced by their spawn time and age. A particle shows while its age is under its `Lifetime` (an age that reaches it is gone); unblended `OneShot`, `Loop`, and `PingPong` flipbooks show the frame before at an exact whole frame. A `Random` flipbook's frames depend on each particle's place among its emitter's spawns (`Emit`'s and `Rate`'s alike, counted from the emitter's start): an emitter's first particle steps through the frames in order, later ones in other orders, each at a phase of its own (measured for the first 256 particles; random past them). With `FlipbookStartRandom` each particle starts a random whole number of frames on; with `FlipbookBlendFrames` a `Random` sheet cross-fades from one frame to the next as the others do.
- An emitter the playback parents out of the world (or whose ancestor it parents out) runs nothing there: its particles are gone and it stops emitting; parented back in, it starts as if switched on in that frame, and an `Emit` made while it was out leaves then. Trails, beams and the legacy `Fire`, `Smoke` and `Sparkles` do the same: a trail drops what it left and starts again where it is back, a beam's texture scroll starts again from 0, and a legacy effect holds only what it emitted since it came back. An `Explosion` goes off each time it is parented into the world and is gone out of it. A `ForceField` shown after the playback's start (parented in, or set `Visible`) fades in as a whole over about 1.9 s. A trail goes on from attachments whose part is out of the world.
- Trails follow the attachment path left over prior frames.
- Beams scroll their texture at `TextureSpeed` starting from the frame they were enabled.

## Behavior and extension rules

- **Deterministic seeding:** Each emitter keeps independent random streams seeded by its instance path and copy index. Rerenders are identical, while duplicate emitters remain visually distinct like in Studio.
- **Depth sorting:** A legacy effect's particles draw back to front within each of its systems; a `ParticleEmitter`'s in the order they were emitted, oldest first. Emitters, beams, trails (by their head), transparent parts, and legacy effects such as `Fire` sort relative to each other by the depth of their part/attachment positions (a `SpecialMesh`'s part moved by its `Offset`) along the camera's forward axis (not their distance from the eye: turning the camera can change which of two draws is in front, moving it sideways cannot), with `ZOffset` shifting particles along view depth. A `Fire` behind a half-transparent pane shows through it; one in front draws over it.
- **ZOffset:** A particle keeps its place and size on screen. `ZOffset` moves only the depth of each corner, towards the camera when positive and away from it when negative, and what that brings to the near plane (0.1 studs) or past it is clipped corner by corner: a square facing the camera shows whole or not at all, a flat or tilted one can show only its far part. A beam moves whole along the view axis instead, so it grows or shrinks on screen.
- **Occlusion culling:** An emitter or beam with a positive `ZOffset` whose box (where it stands, before the offset) is wholly hidden behind opaque parts is not drawn, as Roblox's occlusion culling drops it before the offset would bring it in front. An emitter is tested by the box of all its particles together, and only the part of a box in view counts. A beam out of view where it stands is not drawn either, even when a negative `ZOffset` would bring it into view.
- **Off-screen freezing:** Emitters outside the camera frustum or beyond draw range pause, as in Studio: they neither emit nor age. In video renders, the active camera track controls which emitters advance.
- **Local lighting:** Like Studio, particles, beams, and trails sample local lights from a voxel light field rather than per-pixel lighting.
- **Beam and trail geometry:** Beams tessellate into `Segments` quads between attachments bent by `CurveSize0`/`CurveSize1` (oriented via `FaceCamera`). Trails record one point per frame within their `Lifetime` and `MinLength`: with `MinLength` set, the newest point follows the attachments, keeping the time it was made, until it is `MinLength` from the point before, a spacing that grows with the distance from the camera beyond 200 studs.

These rules are verified by the `particle-*`, `beam-*`, `trail-*`, and `legacy-*` calibration experiments in `ror studio calibrate` ([parity.md](parity.md)).

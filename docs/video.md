# Video output (`r-object video`)

`r-object video` (and `POST /video` on the [render service](service.md)) renders animated timelines, effect playbacks, or camera turntables to video files and contact sheets.

Implementation: `crates/r-object/src/video.rs`, `audio.rs` (a recording's sounds), `mp4.rs` (built-in MP4 muxer), `x264.rs` (optional in-process encoder), `nvenc.rs` (optional hardware NVENC), and `render/nv12.rs` (GPU RGB-to-NV12 conversion).

## Quick examples

```sh
r-object video Effect.rbxm                                            # 2 s clip using emitter attributes
r-object video Cutscene.rbxm --emit =cutscene                         # Cutscene emit timing
r-object video Effect.rbxm --duration 1.5 --speed 0.25 --view iso     # 0.25x slow-mo (6 s output)
r-object video Model.rbxm --orbit 360 --duration 4 --view front       # Full 360° turntable
r-object video Effect.rbxm --background transparent                   # Transparent video.webm
r-object video Effect.rbxm --playback effect.json --start 0.2 --fps 60
```

## Timeline, camera, and output options

- **Playback:** Accepts the same playback flags as `r-object render` (`--emit`, `--enable`, `--disable`, `--playback`, `--set`, `--tween`, `--parent`; see [playback.md](playback.md)). If none of the first four flags are given, `r-object video` defaults to `--emit =attributes` at `t = 0`. Pass `--no-emit` to render only emitters already enabled in the file.
- **Timing:** `--start` (start timestamp), `--duration` (timeline seconds), `--fps` (frame rate), and `--speed` (playback rate: `0.25` plays at quarter speed for a 4x longer video).
- **Camera:** Pick a single camera via `--view`, `--yaw`/`--pitch`, `--fov`, or `--camera`. Orbit cameras fit once across all visible parts plus 9 sampled moments of live particles (trimming the farthest 3% outliers), beams, and trails so the camera stays locked throughout the clip. Override framing with `--frame` or `--focus`, or add `--orbit <degrees>` to spin around the subject at fixed distance.
- **Reusing cameras:** `--camera-from <dir>` copies an earlier video's framed bounding box (keeping `--view` and `--orbit` identical for before/after comparisons) or copies a matching named view from an earlier render as a fixed camera.
- **Camera tracks:** `--camera-track <file>` drives the camera from a JSON array of keyframes (`{"at": <s>, "cframe": [x,y,z, R00..R22], "fov": <deg>}`, such as `r-engine`'s `camera.json`). Each keyframe holds until the world update before the next one (the playback's `frames`, else every 1/60 s), and over that update the camera moves on to the next keyframe as a part's `motion` does (position lerped, rotation slerped, field of view lerped). On a recording's own frames that is the recorded camera; between them (a `--start`, `--fps` or `--speed` off the recording's frames) a camera the game puts at a moving part each frame, such as a cutscene's camera rig, stays inside that part as it does in Roblox. A cut (the camera jumping in one update by more than a stud or 10 degrees, and 4 times further than it moves in the updates on either side: a change of shot) is not moved through: over the update before it the camera and the world are drawn as recorded at that update, and that frame's moment in the summary is the update's. When the first key at `t = 0` is Roblox's engine-default `(0, 20, 20)` camera and the next key arrives within one frame (`<= 0.025 s`), `r-object` skips that leading key (logging a note) so frame 0 uses the script's first positioned camera (pass `--keep-default-camera` / `"keepDefaultCamera": true` to keep it; single-key tracks, explicitly authored keys, and tracks that switch later stay unchanged). Off-screen emitters freeze automatically as the camera moves, as they do in Studio.
- **Output location & size:** Writes to `--out` (default `<state dir>/out/<input>-video`; see [building.md](building.md#standalone-commands-and-state)) at `--size WxH` (default `1920x1080`, even dimensions required for MP4/WebM). `summary.json` saves the first frame's camera in `views`, so `r-object render <input> --views <view> --camera-from <out>` captures a matching still.

### Fast contact sheet (`--sheet-first`)

When running through the render service, `--sheet-first` (job JSON: `"sheetFirst": true`) renders the contact sheet frames first, returns as soon as `sheet.png` is on disk and encodes the full video in the background (on a 4 s 1440p orbit, for example, it returns in ~113 ms instead of ~359 ms).

- The initial response includes `"pending"` pointing to `<out>/clip.pending`, which remains until `video.mp4` and `summary.json` finish (or turns into `clip.failed` containing the error on failure).
- The bytes it writes are identical to a normal run's. Multiple clips targeting the same `--out` serialize automatically. Tools reading `--out` should wait for `clip.pending` to disappear.

### Parallel secondary copies (`--copy`)

For MP4 clips, pass `--copy '{"file": "small.mp4", "args": [...]}'` (repeatable; job JSON: `"copies"`) to spawn a parallel `ffmpeg` process fed the same raw NV12 frames during rendering, so the copy needs no second decode/re-encode pass afterward.

- `args` are inserted as `ffmpeg` output flags (codec, bitrate, `-vf`, `-movflags`, etc.); the file extension determines the container (`mp4`, `m4v`, `mov`, `mkv`, `webm`).
- `summary.json` reports each copy's `written` flag, any `error`, and `waitedMs`. (For example, a downscaled NVENC copy finishes ~0.3 s after a 4K clip instead of taking 2.4–5.9 s to transcode afterward.) If you only need the smaller size, encode directly with `--nvenc` instead.


## Formats

| Format (`--format`) | Details |
|---|---|
| `mp4` *(default)* | H.264 encoded from GPU-converted limited-range BT.709 NV12 (1.5 bytes/px readback instead of 4; transparent backgrounds flatten over black). Tagged BT.709 matrix/primaries, sRGB transfer, centered chroma, with `moov` atom at the start (`+faststart`). |
| `webm` | VP9 via `ffmpeg`, preserving alpha (automatically chosen when `--background transparent` is set). |
| `gif` | Animated GIF via `ffmpeg`. |
| `apng` | Lossless animated PNG written directly by `r-object` (large files; also used as fallback when `ffmpeg` is missing). |
| `png` | Individual PNG frames written to `frames/0000.png`, ... |

Every format also writes `sheet.png` (a contact sheet of 12 labeled frames by default; configure with `--sheet N`) and `summary.json`.

## Sound

A clip of a recording plays the recording's sounds. `r-object video take/scene.rbxm --playback take/playback.json` reads `events.json` beside the playback file (the sound log `r-engine record` writes, described in r-engine's [docs/cli.md](https://github.com/Anime-Vanguards/r-engine/blob/main/docs/cli.md#the-sound-log-eventsjson-sounds)), and so does `POST /video` with `playbackFile`, which the service reads on its own side. A playback given inline, or a playback file without an `events.json` beside it, makes a clip with no sound track.

- **What is mixed:** every playback (voice) in the log, applied from the recording's start, so a clip that starts in the middle of a voice (in a loop, after a seek or a speed change) plays it from where the recording had it. Each voice plays at `volume × groupVolume`, as a Roblox client plays it: a stereo sound left in the left ear and right in the right at that gain, a mono sound in both ears at that gain times √½ (3 dB below it; r-object before 2026-11-30 played mono at the full gain in each ear); at its `playbackSpeed`, with its loop and its playback and loop regions. The clip's `--speed` slows its sounds with the picture: a quarter-speed clip plays them four times slower and two octaves lower. The mix is 48 kHz stereo, AAC at 128 kbps in an MP4 and Opus at 96 kbps in a WebM.
- **Where a sound is heard from:** a voice whose Sound was in a part or an attachment (its rows' `emitter`) is heard as a Roblox client hears it: quieter the farther it is from the recording's `listener`, by its `RollOffMode`, `RollOffMinDistance`, `RollOffMaxDistance` and SoundService's `RolloffScale` (silent past its max distance), and panned to the side it is on (a sound to the right is heard in the right ear; front and back, above and below sound alike). A voice that moves is moved as it plays, each change reaching its new loudness over 21 ms as a client's mixer does, so it does not click, and its pitch rises as it and the listener close on each other and falls as they part, by SoundService's `DopplerScale` and `DistanceFactor` as a client's does (a recording from before r-engine wrote those two plays without it). A one-frame jump after the sound kept still (a teleport) changes no pitch: a client gives it a short pitch spike only on some jumps. Every other voice, and every voice of a log from an older r-engine, is flat: the same in both ears. r-engine's [docs/cli.md](https://github.com/Anime-Vanguards/r-engine/blob/main/docs/cli.md#where-a-voice-is-heard-from) gives the measured curves; a log that places voices but has no `listener` plays them flat and says so.
- **AudioPlayers:** an `AudioPlayer` wired to an `AudioDeviceOutput` (r-engine's audio graph) is in the log as voices of its own: its paths straight to the output play as a flat Sound, at its volume times their faders' gains; its paths through an `AudioEmitter` and an `AudioListener` play with each ear's share the log gives (`ears`), changes reached over 21 ms, a stereo source mixed down to mono first, as a Roblox client plays it. The effects on its paths (a filter, a reverb) are not mixed: the voice is heard without them, and `audio.warnings` names them once.
- **Assets:** fetched as any other asset (the cache, `--offline`) and decoded by the `ffmpeg` the clip uses. An Ogg Vorbis stream plays from its first frame to its last granule, the frames a Roblox client plays (its `TimeLength`); ffmpeg's own trims end a stream of a single Ogg page up to 128 frames early or 1,018 frames late. An MP3 (Roblox delivers some older uploads as the MP3 they were uploaded as) plays every frame from its first, as a client plays it, with no gapless trims: ffmpeg's own trims would play a LAME-encoded song 51 ms early and end it 67 ms short.
- **How it gets into the file:** the mix is encoded while the frames are drawn. For in-process MP4 encoders (`x264` and `nvenc`), `r-object`'s MP4 writer appends the AAC samples and writes the audio track directly into the faststart `moov` box without a remux pass; ffmpeg-encoded clips (`libx264`, WebM) and `--copy` files (unless their arguments include `-an`) stream-copy the sound track beside the unchanged video stream. In every case, the video's packets are the same as without sound.
- **When there is no sound:** a missing or undecodable asset leaves its voice out. No `ffmpeg`, an encoder or muxer error, a clip of `--times` moments (which can repeat or reorder moments) and the image formats (GIF, APNG, PNG) leave the video without a sound track. `summary.json` says why in each case.
- **Older logs:** a log from an r-engine whose log had no voices (no `soundVersion`) is mixed by path: each play starts its sound from the beginning, a resume too, and the summary says so.

`summary.json` has `audio` when the playback file's `events.json` has sound rows:

| Field | Meaning |
|---|---|
| `status` | `mixed`: the clip has a sound track with every voice heard in it. `partial`: some voices were left out. `silent`: no sound track, because none could be made or no voice is heard in the clip. |
| `voices` | The voices heard in some part of the clip. |
| `skipped` | How many of them were left out. |
| `warnings` | Why: missing asset ids, ffmpeg's decoder or muxer errors, log rows or versions this r-object does not read, a `--times` clip, a format without sound. |

## Encoders

Select the MP4 encoder with `R_OBJECT_VIDEO_ENCODER=auto|x264|libx264|h264_nvenc`:

- **`x264` (in-process, Windows `x86_64` MSVC only):** Enabled via `--features x264` (off by default). Links `ror_x264.lib` built by `vendor/x264/build.py` (x264 commit `c24e06c`, core 164 r3192, 8-bit + assembly + `vendor/x264/ror_x264.c`) from `R_OBJECT_X264_LIB_DIR`. Produces a byte-identical H.264 stream to `ffmpeg`'s `libx264`, reading frames directly from mapped GPU buffers on below-normal priority threads. Licensed GPL-2.0-or-later ([THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md)).
- **`libx264`:** Pipes NV12 frames to `ffmpeg`'s `libx264` (the default for `auto` without `--features x264`).
- **`h264_nvenc`:** Uses NVIDIA hardware encoding through `ffmpeg` (`p1`, VBR CQ 19, spatial AQ), automatically falling back to `libx264` if NVENC rejects the resolution or driver.

**Direct in-process NVENC (`--nvenc <quality>[:<kbps>]`):** Overrides `R_OBJECT_VIDEO_ENCODER` (job JSON: `"nvenc"`) to encode directly through NVIDIA's driver (`nvEncodeAPI64.dll` / `nvcuda.dll`, driver 522.25+). Uses constant quality (`1–51`, lower is better) with an optional max bitrate cap in kbps. The settings match `ffmpeg` `-preset p3 -tune hq -rc vbr -cq <q> -maxrate <kbps>k -bf 3 -rc-lookahead 8 -spatial-aq 1`, and the MP4 carries B-frame composition offsets and an edit list. Fails explicitly if no compatible NVIDIA GPU/driver is present.

**Default x264 settings:** `ultrafast` preset at CRF 19 with 6 frame threads below 4K (8 at 4K+) for deterministic output across machines. Compared to the older `veryfast` CRF 17 profile, encoding is 1.6–2x faster at equal PSNR (SSIM >= 0.98) with 2–3x larger files (`R_OBJECT_VIDEO_X264=veryfast` restores the old `ffmpeg` settings).

`ffmpeg` is located via `R_OBJECT_FFMPEG`, then `PATH`, then winget's `Gyan.FFmpeg` install path. If `ffmpeg` is absent and required by the format, `r-object` falls back to `apng` and notes it in `summary.json`.

## Frame pipelining and reuse

- **Minimal re-extraction:** Models parse once. Emit-only playbacks extract the scene once and step only particles/trails per frame; Lighting-only playbacks re-read only `Lighting`; general playbacks apply and revert frame deltas incrementally while reusing unmodified subtrees.
- **Lookahead:** Scene extraction and GUI image fetching (16 frames ahead) run asynchronously ahead of GPU submission.
- **Deduplication:** Identical consecutive frames under a fixed camera reuse the previous rendered frame (`R_OBJECT_FRAME_REUSE=off` disables). Static cameras reuse SSAO history across frames, recomputing only around moving parts (`R_OBJECT_AO_HISTORY=off` disables). A software adapter (WARP, llvmpipe) keeps no SSAO history, because there compiling the passes that compare frames took each process longer than those passes save. Its clips compute each frame's occlusion in full, and the bytes come out the same.
- **Interleaving:** Frames claim service GPU slots individually, so multiple clips and still renders interleave smoothly.

## What the summary measures

`summary.json` records frame counts, timings, framed bounds, peak/per-sheet particle counts, active part/emitter/beam/trail counts, `guis` (`drawn` and `skipped` with reasons), missing assets, warnings, the first-frame camera, and for a recording with sounds `audio` ([Sound](#sound)). Set `R_OBJECT_VIDEO_PROFILE=1` to include detailed stage timings under `outputProfile`.

Built-in VFX review lints (`crates/r-object/src/lint.rs`, summarized to stderr and listed in `lines`):

| Field | What it reports |
|---|---|
| `frameStats` | Per-frame `{time, frame, nearWhite, bright, luma}` brightness metrics (deterministic across runs). Set `R_OBJECT_PROFILE=1` to also include per-frame `{playbackMs, particleMs, particleSubsteps, prepareMs, drawMs, readbackMs}` (and `repeated: true` when reused). |
| `weightless` | Active emitters flying faster than 8 studs/s with neither `Drag` nor `Acceleration`. |
| `lint.fades` | Purely linear opacity fades (`sequence` keypoints on a line or linear `tween` keys). |
| `lint.restraint` | Sibling emitters under one parent sharing duplicate textures (`duplicateTextures`) or mixing incompatible `LightEmission` ranges (`mixedBlends`, spread > 1 or mixed signs). |
| `lint.frozen` | Emitters with `Drag >= 15` and `Lifetime.Max >= 1` s (clouds that stop dead and hang in midair). |
| `lint.refused` | Textures permanently refused by Roblox (`moderated`, `archived`, `unreviewed`). |
| `lint.rigid` | Beams rendered as static straight lines (`TextureSpeed == 0` and uncurved across all active frames). |
| `counts.effects` | Per top-level child effect: `{root, emitters, textures, beams, trails}`. |

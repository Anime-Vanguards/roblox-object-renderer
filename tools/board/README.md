# The scene board

Scenes built in code, drawn by a Roblox client and by ror, and compared pixel by pixel. The board is there to find
where ror's picture is not Roblox's, so its cases are written to break ror: odd sizes and angles, every material and
lighting setting, the edges of what ror draws, and a seeded fuzz set per group. Its scores and frames are the Scenes
category of the parity page (`tools/parity-page/`), failures first.

## The rule

A scene matches when ror differs from the client no more than the client differs from itself.

- Each scene is captured in two fresh client sessions. The second runs the scenes in reverse order, so anything one
  scene leaves behind for the next shows up as client noise instead of hiding in both takes.
- The client's noise floor at a pixel is the largest channel difference between its takes, at least 1/255.
- ror matches when its share of pixels further than the floor from the nearest take is at most the client's own
  share of pixels whose takes differ by more than 1/255, and none of those pixels is where the client repeats itself
  (more than 2 px from any pixel whose takes differ). Where the client repeats itself exactly, every pixel must be
  within 1/255.
- A scene that differs is "near the floor" when under 0.1 % of its pixels are past the floor, or none is more than
  3/255 past it.
- A case may state a looser `tolerance` only with a written `reason`; such cases are counted apart, never as exact.

## The client

A rendered Roblox client from Studio 0.747.0.7471481 (`client.json`), run offscreen from a CLI and shared with other
work (`session-queue.mjs --shared`), at most two at once. It runs with a pinned copy of the engine flags (kept by its
SHA-256 beside the references), so a Roblox flag update can't move a reference, at graphics quality 21 unless the case
says otherwise. The place is `empty.rbxl`: no baseplate, no characters (CharacterAutoLoads off) and no streaming; jobs
run at identity 8.

The client fetches assets over the network (`client.json` `assets: "network"`, the session's
`--allow-native-network`). The sim blocks the engine's own sockets by default, and a client cut off that way draws
every material but SmoothPlastic, Neon and Glass as flat colour, and no MaterialVariant map or asset-id texture, sky or
mesh: the first full run measured that, not ror. Only `rbxasset://` files from the content folder load without it. The
setting is part of every case's key, so a take from one setup never stands in for the other.

Network-backed textures land late, and not on a signal a job can wait for: `ContentProvider` lists none of them and
`PreloadAsync` returns at once, and drawing them all small at the start of a session changed nothing. In a fresh
session a 2022 or old material stops changing 90-120 frames after the scene is built, and a MaterialVariant's own
pack about 270 (a variant frame can hold still for 200 frames, untextured, before its pack lands, so the settle check
alone would not see it). So `kit.case` keeps a later frame for a case that shows them (`kit.textured`): 360 frames
after the build for a textured material or terrain, 720 for a variant. A variant's maps must be public uploads: the
client never loads a local `rbxasset://` map for one.

### GUI cases

A case whose world shows GUI (a ScreenGui, BillboardGui or SurfaceGui, or a Humanoid whose name shows: `kit.shows_gui`,
or `case(gui=True)` for a builder that makes GUI some other way) runs the way a player sees it. Its client runs
Roblox's core scripts (`--core-scripts StarterScript`, its sessions apart from the others'), so the client draws its own
GUI with the real GUI insets, and the job turns that GUI off as a game would (`SetCoreGuiEnabled(All, false)`,
`SetCore("TopbarEnabled", false)`), which leaves what a player's client leaves: Roblox's menu button and its Unibar
without chat (the inset stays 58). The sim's client draws that top bar only with its free-trial tooltip off
(`board.CORE_FLAGS`): the tooltip lacks its translations there and throws, and the top bar's error boundary then draws
no top bar at all. ror draws it with rur (machine.json's
`rur`, a rur checkout, and `rurNative`, its built engine) through a ror service of its own, and its script turns the
same GUI off. Every other case runs neither, so neither side shows any of Roblox's own GUI. The mark is in a GUI
case's key. A case not marked GUI whose GUI ror skips for want of rur fails its render and names itself: a missed
detection shows instead of dropping the GUI.

Before every scene `board.reset` (in `scenes/_board.luau`, run on both sides) empties the Workspace, Lighting and
MaterialService and puts back every Lighting property a case may set. A case that sets one the reset does not put
back is refused: the client would carry it into the next scene.

The client keeps changing for a while after a scene is built: shadows, the light grid and exposure settle over tens
of frames (a Lighting technology change takes about 90; measured with 10 frames 30 apart per scene). So a scene
waits its `settle` frames, then the client takes `frames` frames 30 apart and the last is the reference, 120 frames
after the build by default (`kit.KEPT_AT`; the technology scenes settle 240 frames before their first). When the last two differ on more
than 0.1 % of their pixels, the scene is `unsettled`: not scored (see "Not scored" below). Give it more
settle frames, or `frames=1` if what it shows never stops moving: fire, smoke and sparkles, and any scene at night,
whose stars twinkle (`kit.at_night`). Those take one frame, and their takes measure the motion as client noise.

### When the client varies

The client places some 2022 material textures anew in every session: take 2 is take 1 shifted (Cobblestone by 97,79
px, Slate by 15,36 in one pair). The noise floor then covers most of a textured floor, and ror would match there with
any pattern, turned or not. So a scene whose takes differ on more than `VARIES_SHARE` of their pixels (5 %; the textured
materials measure 5.8-96 %, everything else at most 3.9 %) is decided window by window instead (`decide_varying`):

- Where the takes agree, the exact rule holds as for any scene: no pixel of ror's past the floor.
- Where they differ, the frame is cut into `FIT_WIN` (48) px windows. Each of ror's windows is looked up in every take at
  any shift (FFT correlation of the grey; the fit is the RMS colour difference at the best place), and each take's window
  in the other takes the same way: that is the client's own fit, how well the client matches itself once shifted.
- A window fails when ror's fit is past `FIT_K` times the client's own plus `FIT_A` levels. The scene matches when at
  most `FIT_FAILING` (10 %) of its windows fail, ror's median fit over the client's own is at most `FIT_MEDIAN` (1.2),
  and no pixel outside the judged windows is past the floor. Inside a judged window the fit decides, not the pixels: two
  takes can agree there by chance.
- A scene whose takes do not fit each other at any shift (median own fit past `FIT_OWN_MAX`) still `varies`: not scored.
  Takes that show different things measure 87-111; a texture placed anew, on a
  ball or per tile, at most 54.

The page shows a decided scene's windows over the difference: brighter where ror fits worse, red past the limit.

Measured on the 300 varying scenes that have a third take, that take scored as ror would be (`score --client-take 3`):
the windows pass 289. The pixels outside them fail 115 of those, as a third take fails the exact rule on many scenes
(the `quality` group's local-light, neon-bloom and glass cases too): two takes make a narrow floor. ror's 24 varying
scenes under its rolled straight-down camera fail every one by the windows alone, the weakest (Slate) at a median of
1.35-1.53.

### Not scored

A scene the client's frames cannot decide is not scored: `unsettled`, `varies`, or `uncaptured` (fewer than two
takes). The page lists it apart, in its group below the scored scenes and with its reason, and counts it in no bar: the
board's share is of the scenes that are scored, and the Scenes page says how many are not and why (`page.mjs`).

### Tried on the client

`score --client-take 3` scores a third client take against the other two exactly as ror's frame is scored, and so
measures how often the rule fails the client itself. Kept with `score --write --client-check <that scores file>`, it is
in `board.json` as `clientCheck` (the take, how many scenes it scored, how many match and how many more are near the
floor), and the Scenes page states it beside the rule: it is the most ror could expect to match, and a scene that
fails it there is one where the rule is too strict rather than ror wrong.

## Running it

```
python tools/board/board.py capture --takes 2 --parallel 2     # the client's takes, into the reference cache
python tools/board/board.py render --ror <ror.exe> --run <name> # ror's frames, into BOARD_RUNS/<name>
python tools/board/board.py score --run <name> --frames --write --ror-sha <sha>
python tools/board/board.py check                               # board.json is for the cases as they are (CI runs it)
```

`capture` takes only what the cache lacks, so a new case costs two client frames. It captures in batches of 200 cases,
each batch's two takes side by side, so every round of two sessions leaves a batch ready to score. `--takes 3
--extra-every 4` adds a third take for one case in four, after the rest: `score --client-take 3` then scores that take
against the other two as if it were ror, which measures how often the rule fails a frame from the client itself. A
case's job has until its frames at 3 a second (at least 120 s: a busy PC slows the client to a few frames a second);
past that the sim recycles the client, which ends the session. That case gets no frame this time, a fresh session
takes the rest of its batch, and `capture` run again tries it again; a third death in one batch stops the capture,
since then the client is failing rather than one case. References live outside the repo
in `BOARD_CACHE`: `refs/<client build>/q<level>/<case key>/take-<n>.png`. A
case's key hashes everything that decides its pixels on either side (the prelude, its scene's builder, its Context,
camera, size, quality, settle frames and frames, the client job and how the client gets its assets; Luau comments and
blank lines don't count), so changing any of them makes a new case to capture. A case's Context must come out the
same on every platform, since CI checks the keys on Linux: round what libm computes (cos, sin, exp), whose last bit
differs between Windows and Linux.

`score --write` writes `board.json` (per scene its scores, and for the board the ror commit, client build, flag
snapshot and rule) and with `--frames` the page's frames in `frames/<group>/<scene>.<side>.webp`: the client's
frame, and for a scene that differs ror's frame and their difference (grey within the client's noise floor, red past
it, x4), all three cropped alike to at most 320x180 at native pixels where most of the pixels past the floor are.
They are lossy WebP for looking at; the verdicts come from the lossless frames. Commit `board.json` and `frames/`
together.

Run it on the team PC, never in CI: the references are GPU frames, and ror's CI draws on a software adapter whose
differences from a GPU's were never measured.

## Writing cases

A group is a module in `groups/` with `TITLE`, `ORDER` and `cases()`; `kit.py` has the helpers (`case`, `part`,
`floor`, `inst`, `lighting`, `camera`, typed values). Most cases use the generic scene (`scenes/world.luau`): Lighting
pairs, then instance specs, then calls. A scene with its own builder lives in `scenes/`. Scenes are synthetic or use
public catalog assets by id. A case's name is its file name on the page: letters, digits, `.`, `_` and `-`.

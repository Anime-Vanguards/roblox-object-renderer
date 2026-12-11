# The scene board

Scenes built in code, drawn by a Roblox client and by r-object, and compared pixel by pixel. The board is there to find
where r-object's picture is not Roblox's, so its cases are written to break r-object: odd sizes and angles, every material and
lighting setting, the edges of what r-object draws, and a seeded fuzz set per group. Its scores and frames are the Scenes
category of the parity page (`tools/parity-page/`), failures first.

## The rule

A scene matches when r-object differs from the client no more than the client differs from itself.

- Each scene is captured in two fresh client sessions. The second runs the scenes in reverse order, so anything one
  scene leaves behind for the next shows up as client noise instead of hiding in both takes.
- A pixel's noise floor is the largest channel difference between the client's takes within 1 px of it
  (`FLOOR_REACH`), at least 1/255. A pixel of r-object's is past the floor when it is further than that from the nearest
  take.
- The frame is judged in 64 px tiles (`TILE`; the last row and column of them against the far edge), with two tests in
  each:
  - count: at most 3 pixels past the floor (`COUNT_K`) for each pixel whose takes differ by more than 1/255, counted
    over the 3 x 3 tiles around it and scaled to one tile, plus 16 (`COUNT_C`);
  - distance: r-object's mean distance to the nearest take at most 1.5 times the client's own (`DIST_K`; each take's mean
    distance to its nearest other take, the largest of them, and the largest of the 3 x 3 tiles around it), plus
    2/255 (`DIST_A`). A frame a little off everywhere can stay within the floor at most pixels; this test catches it.
- r-object matches when every tile passes both. A scene where the client varies widely is also judged by its windows' fit
  (below). The constants are fitted on the client's own takes (Calibration, below).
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
`--allow-native-network`). The capture harness blocks the engine's own sockets by default, and a client cut off that way draws
every material but SmoothPlastic, Neon and Glass as flat colour, and no MaterialVariant map or asset-id texture, sky or
mesh: the first full run measured that, not r-object. Only `rbxasset://` files from the content folder load without it. The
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
without chat (the inset stays 58). The harness's client draws that top bar only with its free-trial tooltip off
(`board.CORE_FLAGS`): the tooltip lacks its translations there and throws, and the top bar's error boundary then draws
no top bar at all. r-object draws it with r-interface (machine.json's
`rInterface`, an r-interface checkout, and `rInterfaceBin`, its built engine) through an r-object service of its own, and its script turns the
same GUI off. Every other case runs neither, so neither side shows any of Roblox's own GUI. The mark is in a GUI
case's key. A case not marked GUI whose GUI r-object skips for want of r-interface fails its render and names itself: a missed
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
px, Slate by 15,36 in one pair). The noise floor then covers most of a textured floor, and r-object would match there with
any pattern, turned or not. So a scene whose takes differ on more than `VARIES_SHARE` of their pixels (5 %; the textured
materials measure 5.8-96 %, everything else at most 3.9 %) is decided window by window instead (`decide_varying`):

- The tiles' tests hold as for any scene, but pixels inside a judged window (below) are not counted.
- Where the takes differ, the frame is cut into `FIT_WIN` (48) px windows. Each of r-object's windows is looked up in every take at
  any shift (FFT correlation of the grey; the fit is the RMS colour difference at the best place), and each take's window
  in the other takes the same way: that is the client's own fit, how well the client matches itself once shifted.
- A window fails when r-object's fit is past `FIT_K` (3) times the client's own plus `FIT_A` (2) levels. The scene matches
  when at most `FIT_FAILING` (10 %) of its windows fail, r-object's median fit over the client's own is at most `FIT_MEDIAN`
  (1.2), and its tiles pass. Inside a judged window the fit decides, not the count of pixels: two takes can agree there
  by chance.
- A scene whose takes do not fit each other at any shift (median own fit past `FIT_OWN_MAX`) still `varies`: not scored.
  Takes that show different things measure 87-111; a texture placed anew, on a
  ball or per tile, at most 54.

The page shows a decided scene's windows over the difference: brighter where r-object fits worse, red past the limit.

At `FIT_K` 1.5 the client's own third take failed the windows of 18 varying scenes (grazing views of Cobblestone,
Slate and Sand, the legacy Brick and WoodPlanks, explosions at age 9); the calibration set it to 3.

### Not scored

A scene the client's frames cannot decide is not scored: `unsettled`, `varies`, or `uncaptured` (fewer than two
takes). The page lists it apart, in its group below the scored scenes and with its reason, and counts it in no bar: the
board's share is of the scenes that are scored, and the Scenes page says how many are not and why (`page.mjs`).

### Tried on the client

`score --client-take 3` scores a third client take against the other two exactly as r-object's frame is scored, and so
measures how often the rule fails the client itself. Kept with `score --write --client-check <that scores file>`, it is
in `board.json` as `clientCheck` (the take, how many scenes it scored, how many match and how many more are near the
floor, over all of them and as `heldOut` over the half held out of the calibration), and the Scenes page's "How it's
measured" states it beside the rule as the rule's check: it is the most r-object could expect to match, and a scene that fails it there is one
where the rule is too strict rather than r-object wrong.

### Calibration

The rule's constants come from the client's own takes, not from r-object. One case in four has a third take, from a later
session, and that take scored against takes 1 and 2 exactly as r-object's frame is must pass: it is the client. The scenes
are split in two by their key (`calibration_half`: the key's SHA-1, even or odd). On the even half the constants were
swept (floor reach 1-2 px, floor at least 1-2/255, tiles of 32 and 64 px, a count of 1-3 per noisy pixel in the tile or
the 3 x 3 around it plus 8-32, a distance of 1.25-3 times the client's own plus 1-6/255 in the tile or the 3 x 3 around
it, the windows' fit at 1.5-3 times plus 2-4/255). Of the settings that passed the third take on at least 97.5 % of
that half, the one that passes the fewest of r-object's frames was kept. On the odd half, which the constants were not
fitted on, the third take then matches 505 of 525 scenes (96.2 %); over both halves 1,005 of 1,037 (96.9 %). (The 97.5 % was chosen
with the odd half's figures for 95.5-97.5 % in view: 93.9-96.2 %.) That held-out figure is the rule's check:
`score --client-take 3` and the page give it again on every run.

The two-take rule this replaced (r-object's share of pixels past a per-pixel floor at most the client's own share, and none
of them more than 2 px from a pixel whose takes differ) passed the client's third take on 516 of 1,037 scenes (50 %).
Two takes make a narrow floor: it covers only the pixels where those two happened to differ, and the client's noise
falls somewhere else in each session. Of the 353 scenes the client repeats closely (not varying) that its third take
failed, 132 were 1/255 past the floor and no more, at a median of 2 pixels (rounding that lands on other pixels each
session); 159 were further past it over small areas (0.16 % of the frame and 12/255 at the median scene): grain on
curved, lit plastic and soft lighting that differ between sessions (the ambient, sun, lights, colour, neon, quality and
glass groups), the lighting-style rooms 1-3/255 darker over 3-4 % of the frame, and a few avatars whose clothing
differs by up to 200/255 between takes (likely a texture late in one session); 28 were the night sky's stars, placed
anew in each session; 18 isolated specks; 14 random particles. A tile's count scales with how much the client's own
takes differ around it, which is what these have in common.

What it costs: the client's take 3 with a defect added, on the 668 scenes it repeats closely, scored against takes 1
and 2. Both rules fail all but a few of them made 2/255 brighter, 3 % darker, shifted 1 px or blurred. The calibrated rule passes 51 % of them made 1/255 brighter (the two-take rule 13 %), and where the busiest
6, 12 or 24 px patch is filled with the colour around it, 32 %, 16 % and 2.4 % (the two-take rule 2.1 %, 1.0 % and
0.1 %): a small detail lost where the client's own takes differ, or one of little contrast, can pass.

## Running it

```
python tools/board/board.py capture --takes 2 --parallel 2     # the client's takes, into the reference cache
python tools/board/board.py render --r-object <r-object.exe> --run <name> # r-object's frames, into BOARD_RUNS/<name>
python tools/board/board.py score --run <name> --frames --write --r-object-sha <sha>
python tools/board/board.py check                               # board.json is for the cases as they are (CI runs it)
```

`capture` takes only what the cache lacks, so a new case costs two client frames. It captures in batches of 200 cases,
each batch's two takes side by side, so every round of two sessions leaves a batch ready to score. `--takes 3
--extra-every 4` adds a third take for one case in four, after the rest: `score --client-take 3` then scores that take
against the other two as if it were r-object, which measures how often the rule fails a frame from the client itself. A
case's job has until its frames at 3 a second (at least 120 s: a busy PC slows the client to a few frames a second);
past that the harness recycles the client, which ends the session. That case gets no frame this time, a fresh session
takes the rest of its batch, and `capture` run again tries it again; a third death in one batch stops the capture,
since then the client is failing rather than one case. References live outside the repo
in `BOARD_CACHE`: `refs/<client build>/q<level>/<case key>/take-<n>.png`. A
case's key hashes everything that decides its pixels on either side (the prelude, its scene's builder, its Context,
camera, size, quality, settle frames and frames, the client job and how the client gets its assets; Luau comments and
blank lines don't count), so changing any of them makes a new case to capture. A case's Context must come out the
same on every platform, since CI checks the keys on Linux: round what libm computes (cos, sin, exp), whose last bit
differs between Windows and Linux.

`score --write` writes `board.json` (per scene its scores, and for the board the r-object commit, client build, flag
snapshot and rule) and with `--frames` the page's frames in `frames/<group>/<scene>.<side>.webp`: the client's
frame, and for a scene that differs r-object's frame and their difference (x4 in grey, red where it is past the client's
noise floor in a tile that fails), all three cropped alike to at most 320x180 at native pixels where most of the red is.
They are lossy WebP for looking at; the verdicts come from the lossless frames. Commit `board.json` and `frames/`
together.

Run it on the team PC, never in CI: the references are GPU frames, and r-object's CI draws on a software adapter whose
differences from a GPU's were never measured.

## Writing cases

A group is a module in `groups/` with `TITLE`, `ORDER` and `cases()`; `kit.py` has the helpers (`case`, `part`,
`floor`, `inst`, `lighting`, `camera`, typed values). Most cases use the generic scene (`scenes/world.luau`): Lighting
pairs, then instance specs, then calls. A scene with its own builder lives in `scenes/`. Scenes are synthetic or use
public catalog assets by id. A case's name is its file name on the page: letters, digits, `.`, `_` and `-`.

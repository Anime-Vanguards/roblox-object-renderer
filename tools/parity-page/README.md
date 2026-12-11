# Parity page

A static site, published to GitHub Pages from main: the share of this repository's parity cases that match Roblox in
its public CI, one level per page. The engine's page lists its categories, a category's page its groups, a group's
page its cases, and a case with results has a page of them: a square per result, green where it matches Roblox and red
where it differs, then Roblox's line beside the engine's for each that differs. Each of the three repositories (r-engine,
r-object, r-interface) publishes its own site; the tabs at the top of every page link to the other two.

## Files

- `collect.mjs`: this repository's part. It reads what CI's parity tests wrote and writes `parity.json` (and, in r-engine,
  the probes' results; in r-interface, the Play scenarios' steps, `tools/play/README.md`). The comment at its top says which
  tests, and what a case and a match are. r-engine and r-interface test theirs in `collect.test.mjs`.
- `render.mjs`, `build.mjs`, `page.css`, `page.js`, `test.mjs`: the site itself. They are the same in all three
  repositories, so change them in all three together.

The workflow (`.github/workflows/ci.yml`) runs the tests with a records folder set, then `collect.mjs` and
`build.mjs`, and keeps the site as the `parity-page` artifact. On a push to main the `pages` job publishes it. That
job checks out nothing and has only `pages: write` and `id-token: write`. A failed publish does not fail the run, and
the repository variable `PARITY_PAGE=off` turns publishing off.

A push to main that changes this folder also starts `.github/workflows/parity-page.yml`, which rebuilds the site
from the `parity.json` and `results.json.gz` it already publishes and puts it live in a minute or two, without waiting
for the tests.

## Run it locally

```sh
node tools/parity-page/collect.mjs --records <dir> --out parity.json [--results results.json] --repo <owner>/<repo> --commit <sha>
node tools/parity-page/build.mjs --data parity.json --out site/<repo> [--results results.json] [--frames <dir>]
node --test tools/parity-page/
```

(r-object's `collect.mjs` takes `--logs <dir>` instead of `--records`, and only r-engine's and r-interface's write results.) Serve
`site/` over HTTP to follow the links between levels: a folder's link opens its `index.html` there. Every page reads
without scripts; `page.js` only shows a tapped result square's line on a touch screen, which shows no titles.

## parity.json (schema 1)

```json
{
	"schema": 1,
	"engine": "r-engine",
	"repo": "<owner>/<repo>",
	"commit": "<sha>",
	"version": "0.19.0",
	"measured": "2026-12-03T12:00:00Z",
	"categories": [{
		"id": "physics",
		"name": "Physics",
		"match": "One sentence: what counts as a match.",
		"roblox": "Roblox Studio 0.747, default solver",
		"how": ["How it is measured, a paragraph each."],
		"groups": [{
			"name": "drop",
			"total": 38,
			"match": 2,
			"failing": [{ "name": "cube", "path": "tools/physics/scenarios/drop/cube.luau", "line": 12, "note": "error" }],
			"passing": [{ "name": "ball", "path": "tools/physics/scenarios/drop/ball.luau" }]
		}]
	}]
}
```

A category's `match` is the sentence its page opens with, and `roblox`, when given, follows it. `how`, when given, is
the detail behind that sentence (the rule, what it is measured against, its checks): the page links it as "How it's
measured", a page of its own.

A category's bar is the sum of its groups. `failing` may list fewer cases than `total - match`, and `passing` (which
older data does not have) fewer than `match`; the page says how many it leaves out. A failing case may give `match`
and `total` instead of a `note`: how many of its results (or frames: `unit`) match Roblox, of how many. The page then
draws it as a small bar with its share. `path` and `line` link a case's results page to its source at `commit`.
A group may also list `unscored`: cases it does not score, each `{ "name": "...", "reason": "..." }` (a scene whose
Roblox frames cannot decide it, say). They are in no bar, nor in `total`; the pages count them apart, and the group's
page lists them below the scored cases with their reasons. A group that scores nothing has `total` 0 and reads "N not
scored" in place of a bar.
`build.mjs` refuses data that does not validate (`validate()` in `render.mjs`).

## Results (results.json)

```json
{
	"schema": 1,
	"engine": "r-engine",
	"commit": "<the same sha as parity.json's>",
	"categories": { "scripts": { "Client": { "animation_clips": {
		"lines": ["Roblox's first line", "..."],
		"differ": [[17, "r-engine's line in place of line 17"], [40, null, [{ "site": "r-object", "href": "rendering/fog/#bloom", "label": "r-object › Rendering › fog › bloom" }]]]
	} } } }
}
```

A case's `lines` are Roblox's, in order, and `differ` lists the ones the engine did not print, by index, each with
the engine's line printed in its place (`null` where it printed none), and may name what causes the difference: failing
cases on one of the three sites, each linking to a folder of that `site` (a group's page, with `#<case>` for the
case's row there). They must add up to the case's counts in `parity.json`, and a matching case has no `differ`
entries; `build.mjs` refuses results that do not (`validateResults()`), and publishes them gzipped as
`results.json.gz`. parity.json stays counts only.

A case's results may also carry `frames`: pictures of what it compares (the Roblox client's frame, the engine's,
their difference), each `{ "src": "<group>/<case>.client.webp", "width": 320, "height": 180, "caption": "Roblox client" }`
with `src` a path inside a frames folder. The case's page shows them after its lines at their own pixel size.
`build.mjs --frames <dir>` names that folder and copies into the site's `frames/` exactly the files the results show;
it refuses results whose frames it cannot find there.

## Bar colors and the README picture

A bar's color is its standing (`standing()` in `render.mjs`): green when every case matches, amber from 90%, orange
from 50% and red below. The figures beside each bar say the same in text. A result square is green or red; the rows
below the grid list the red ones. A case that matches or not as a whole, with no counts or note, shows a red square
where it differs and a full green bar where it matches. What matches in full is listed, in green, below the rest: a
group's page lists the cases that differ, worst share first, then the matching ones (and one row for those `passing`
does not name); a category's groups and the engine's categories keep their order, with the ones that match in full
moved last. Dark mode takes a softer green (`--good` in `page.css`), which also stands further from the red for
colorblind readers.

`build.mjs` also writes `summary.svg` and `summary-dark.svg`: this engine's bars as a picture for its README, in
GitHub's light and dark themes. The README embeds them in a `<picture>` whose dark `<source>` has
`media="(prefers-color-scheme: dark)"`, and links the picture to the page.

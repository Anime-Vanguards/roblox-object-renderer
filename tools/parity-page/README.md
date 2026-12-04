# Parity page

A static page, published to GitHub Pages from main, with one bar per category: the share of this repository's
parity cases that match Roblox in its public CI. Each of the three repositories (ree, ror, rur) publishes its own
page, shows its own categories first and reads the other two pages' `parity.json`, so every page shows all three.

## Files

- `collect.mjs`: this repository's part. It reads what CI's parity tests wrote and writes `parity.json`. The comment
  at its top says which tests, and what a case and a match are.
- `render.mjs`, `build.mjs`, `page.css`, `page.js`, `test.mjs`: the page itself. They are the same in all three
  repositories, so change them in all three together.

The workflow (`.github/workflows/ci.yml`) runs the tests with a records folder set, then `collect.mjs` and
`build.mjs`, and keeps the page as the `parity-page` artifact. On a push to main the `pages` job publishes it. That
job checks out nothing and has only `pages: write` and `id-token: write`. A failed publish does not fail the run, and
the repository variable `PARITY_PAGE=off` turns publishing off.

A push to main that changes this folder also starts `.github/workflows/parity-page.yml`, which rebuilds the page
from the `parity.json` it already publishes and puts it live in a minute or two, without waiting for the tests.

## Run it locally

```sh
node tools/parity-page/collect.mjs --records <dir> --out parity.json --repo <owner>/<repo> --commit <sha>
node tools/parity-page/build.mjs --data parity.json --out site/<repo> [--site https://<owner>.github.io]
node --test tools/parity-page/test.mjs
```

(ror's `collect.mjs` takes `--logs <dir>` instead of `--records`.) Serve `site/` over HTTP to see the scripts work:
browsers do not load module scripts from `file://`. The numbers are in the HTML either way.

## parity.json (schema 1)

```json
{
	"schema": 1,
	"engine": "ree",
	"repo": "<owner>/<repo>",
	"commit": "<sha>",
	"version": "0.19.0",
	"measured": "2026-12-03T12:00:00Z",
	"categories": [{
		"id": "physics",
		"name": "Physics",
		"match": "One sentence: what counts as a match.",
		"roblox": "Roblox Studio 0.747, default solver",
		"groups": [{
			"name": "drop",
			"total": 38,
			"match": 2,
			"failing": [{ "name": "drop/cube", "path": "tools/physics/scenarios/drop/cube.luau", "line": 12, "note": "diverged" }]
		}]
	}]
}
```

A category's bar is the sum of its groups. `failing` may list fewer cases than `total - match`; the page says how
many it leaves out. `path` and `line` link a case to its source at `commit`. `build.mjs` rejects data that does not
validate (`validate()` in `render.mjs`).

A failing case may give `match` and `total` instead of a `note`: how many of its results match Roblox, of how many.
The page then draws it as a small bar with its share.

## Bar colors and the README picture

A bar's color is its standing (`standing()` in `render.mjs`): green when every case matches, amber from 90%, orange
from 50% and red below. The figures beside each bar say the same in text.

`build.mjs` also writes `summary.svg` and `summary-dark.svg`: this engine's bars as a picture for its README, in
GitHub's light and dark themes. The README embeds them in a `<picture>` whose dark `<source>` has
`media="(prefers-color-scheme: dark)"`, and links the picture to the page.

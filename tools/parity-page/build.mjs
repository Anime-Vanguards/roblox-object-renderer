#!/usr/bin/env node
// Builds one engine's parity site from its parity.json and, when its cases have them, their results (README.md here):
//
//   node tools/parity-page/build.mjs --data <parity.json> --out <dir> [--results <results.json or results.json.gz>]
//     [--frames <dir>]
//
// <dir> receives a page per level (index.html, <category>/, <category>/<group>/ and <category>/<group>/<case>/ for
// each case with results), parity.json, results.json.gz (when there are results, so a later build can redraw the
// pages from what is published), the page's CSS and script, and summary.svg and summary-dark.svg (this engine's bars
// for the README, in GitHub's light and dark themes), ready for GitHub Pages. When the results show frames, --frames
// names the folder they are in, and the site gets exactly those, in its frames/ folder. It refuses data or results
// that do not validate, and results whose frames are not all in that folder.
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gunzipSync, gzipSync } from 'node:zlib';
import { renderSite, renderSummarySvg, resultFrames, totals, validate, validateResults } from './render.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const USAGE = 'usage: build.mjs --data <parity.json> --out <dir> [--results <results.json[.gz]>] [--frames <dir>]';

function args(argv) {
	const out = {};
	for (let i = 0; i < argv.length; i += 2) {
		const key = argv[i].replace(/^--/, '');
		if (!['data', 'out', 'results', 'frames'].includes(key) || argv[i + 1] === undefined) throw new Error(`${USAGE} (bad argument ${argv[i]})`);
		out[key] = argv[i + 1];
	}
	if (!out.data || !out.out) throw new Error(USAGE);
	return out;
}

// A JSON file, gzipped or not
function readJson(file) {
	const bytes = readFileSync(file);
	return JSON.parse((bytes[0] === 0x1f && bytes[1] === 0x8b ? gunzipSync(bytes) : bytes).toString('utf8'));
}

export async function build({ data: dataPath, out, results: resultsPath, frames: framesDir }) {
	const data = readJson(dataPath);
	const problems = validate(data);
	if (problems.length) throw new Error(`build: ${dataPath} is not valid parity data:\n  ${problems.join('\n  ')}`);
	const results = resultsPath ? readJson(resultsPath) : null;
	const wrong = results ? validateResults(data, results) : [];
	if (wrong.length) throw new Error(`build: ${resultsPath} does not go with ${dataPath}:\n  ${wrong.join('\n  ')}`);
	const frames = resultFrames(results);
	if (frames.length && !framesDir) throw new Error(`build: the results show ${frames.length} frames: name their folder with --frames`);
	const missing = frames.filter((src) => !existsSync(join(framesDir, src)));
	if (missing.length) throw new Error(`build: ${missing.length} frames are not in ${framesDir}: ${missing.slice(0, 5).join(', ')}`);

	mkdirSync(out, { recursive: true });
	let resultPages = 0, resultBytes = 0;
	for (const { dir, html } of renderSite(data, results)) {
		mkdirSync(join(out, dir), { recursive: true });
		writeFileSync(join(out, dir, 'index.html'), html);
		if (dir.split('/').length > 3) { resultPages++; resultBytes += Buffer.byteLength(html); }
	}
	writeFileSync(join(out, 'parity.json'), `${JSON.stringify(data, null, '\t')}\n`);
	if (results) writeFileSync(join(out, 'results.json.gz'), gzipSync(JSON.stringify(results), { level: 9 }));
	writeFileSync(join(out, 'summary.svg'), renderSummarySvg(data, 'light'));
	writeFileSync(join(out, 'summary-dark.svg'), renderSummarySvg(data, 'dark'));
	for (const src of frames) {
		mkdirSync(dirname(join(out, 'frames', src)), { recursive: true });
		copyFileSync(join(framesDir, src), join(out, 'frames', src));
	}
	for (const file of ['page.css', 'page.js']) copyFileSync(join(here, file), join(out, file));
	writeFileSync(join(out, '.nojekyll'), '');
	for (const cat of data.categories) {
		const t = totals(cat);
		console.log(`${data.engine} ${cat.id}: ${t.match} / ${t.total}`);
	}
	if (results) console.log(`${data.engine}: ${resultPages} results pages, ${(resultBytes / 1e6).toFixed(1)} MB${frames.length ? `, ${frames.length} frames` : ''}`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	build(args(process.argv.slice(2))).catch((error) => { console.error(error.message); process.exit(1); });
}

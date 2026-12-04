#!/usr/bin/env node
// Builds the parity page for one engine from its parity.json (README.md here):
//
//   node tools/parity-page/build.mjs --data <parity.json> --out <dir> [--site <url>]
//
// <dir> receives index.html, parity.json, history.json, the page's CSS and scripts, and summary.svg and
// summary-dark.svg (this engine's bars for the README, in GitHub's light and dark themes), ready for GitHub Pages.
// --site is where the three engines' pages are published (https://<owner>.github.io). From there the build reads
// this engine's history.json, to add this measurement as a release point when the version is new, and the other
// two engines' published data, so their sections are in the built page too (page.js refreshes them when they are
// newer). Without --site, or when a fetch fails, the page is built from this engine's data alone.
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ENGINES, SCHEMA, renderPage, renderSummarySvg, totals, validate } from './render.mjs';

const HISTORY_LIMIT = 100;
const here = dirname(fileURLToPath(import.meta.url));

function args(argv) {
	const out = {};
	for (let i = 0; i < argv.length; i += 2) {
		const key = argv[i].replace(/^--/, '');
		if (!['data', 'out', 'site'].includes(key) || argv[i + 1] === undefined) throw new Error(`usage: build.mjs --data <parity.json> --out <dir> [--site <url>] (bad argument ${argv[i]})`);
		out[key] = argv[i + 1];
	}
	if (!out.data || !out.out) throw new Error('usage: build.mjs --data <parity.json> --out <dir> [--site <url>]');
	return out;
}

async function fetchJson(url) {
	try {
		const response = await fetch(url, { signal: AbortSignal.timeout(15000) });
		if (!response.ok) { console.log(`build: ${url}: HTTP ${response.status}`); return null; }
		return await response.json();
	} catch (error) {
		console.log(`build: ${url}: ${error.message}`);
		return null;
	}
}

// One point per version: the first measurement made while main carried it, normally the release commit's.
export function addToHistory(history, data) {
	const entries = Array.isArray(history?.entries) && history.schema === SCHEMA && history.engine === data.engine ? [...history.entries] : [];
	if (data.version && !entries.some((e) => e.version === data.version)) {
		const categories = {};
		for (const cat of data.categories) categories[cat.id] = totals(cat);
		entries.push({ version: data.version, commit: data.commit, measured: data.measured, categories });
	}
	return { schema: SCHEMA, engine: data.engine, entries: entries.slice(-HISTORY_LIMIT) };
}

export async function build({ data: dataPath, out, site }) {
	const data = JSON.parse(readFileSync(dataPath, 'utf8'));
	const problems = validate(data);
	if (problems.length) throw new Error(`build: ${dataPath} is not valid parity data:\n  ${problems.join('\n  ')}`);
	const own = ENGINES.find((e) => e.key === data.engine);
	const base = site ? site.replace(/\/+$/, '') : null;

	const sections = {};
	const published = base ? await fetchJson(`${base}/${own.repo}/history.json`) : null;
	const history = addToHistory(published, data);
	sections[own.key] = { data, history };
	for (const e of ENGINES) {
		if (e.key === own.key || !base) continue;
		const sibling = await fetchJson(`${base}/${e.repo}/parity.json`);
		const ok = sibling && validate(sibling).length === 0 && sibling.engine === e.key;
		if (sibling && !ok) console.log(`build: ignoring ${e.key}'s published data: ${validate(sibling).join('; ') || 'another engine'}`);
		sections[e.key] = ok ? { data: sibling, history: await fetchJson(`${base}/${e.repo}/history.json`) } : {};
	}

	mkdirSync(out, { recursive: true });
	writeFileSync(join(out, 'index.html'), renderPage(own, sections));
	writeFileSync(join(out, 'parity.json'), `${JSON.stringify(data, null, '\t')}\n`);
	writeFileSync(join(out, 'history.json'), `${JSON.stringify(history, null, '\t')}\n`);
	writeFileSync(join(out, 'summary.svg'), renderSummarySvg(data, 'light'));
	writeFileSync(join(out, 'summary-dark.svg'), renderSummarySvg(data, 'dark'));
	for (const file of ['page.css', 'page.js', 'render.mjs']) copyFileSync(join(here, file), join(out, file));
	writeFileSync(join(out, '.nojekyll'), '');
	for (const cat of data.categories) {
		const t = totals(cat);
		console.log(`${own.key} ${cat.id}: ${t.match} / ${t.total}`);
	}
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	build(args(process.argv.slice(2))).catch((error) => { console.error(error.message); process.exit(1); });
}

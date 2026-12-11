#!/usr/bin/env node
// r-object's parity data for the parity page (README.md here), from the libtest logs CI's library test jobs wrote with
// R_OBJECT_TEST_LOG_DIR set (tools/ci/test-shard.mjs: one `ok <test>` / `failed <test>` / `ignored <test>` line per test).
//
//   node tools/parity-page/collect.mjs --logs <dir> --out <parity.json> [--board <board.json> --results <results.json>]
//     [--repo <owner/name>] [--commit <sha>]
//
// Two categories. Scenes: the scene board's (tools/board/README.md), scenes built alike in a Roblox client and in r-object
// and compared pixel by pixel, from --board, with each scene's results and frames written to --results. Measured
// rules: the render tests that hold r-object's pixels to a Roblox client's frames of the same scene, the modules below, each
// of which names the client it was measured in at its top. --repo and --commit default to CI's GITHUB_REPOSITORY and
// GITHUB_SHA.
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { boardCategory } from '../board/page.mjs';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const SRC = 'crates/r-object/src/render';

export const MODULES = [
	['tone_tests', 'Tone curve, fog and bloom'],
	['quality_tests', 'Graphics quality levels'],
	['texture_alpha_tests', 'Texture alpha'],
	['sun_shadow_tests', 'Sun shadows'],
	['surface_rule_tests', 'Surfaces'],
	['post_tests', 'Blur and sun rays'],
	['sky_image_tests', 'Stars and sky images'],
	['direct_light_tests', 'Direct light'],
	['glass_tests', 'Glass'],
];

// `ok`, `failed` or `ignored` per test name, from every log in `dir`
export function readLogs(dir) {
	const results = new Map();
	for (const file of readdirSync(dir).filter((name) => name.endsWith('.log'))) {
		for (const line of readFileSync(join(dir, file), 'utf8').split(/\r?\n/)) {
			const match = /^(ok|failed|ignored) (\S+)$/.exec(line.trim());
			if (match) results.set(match[2], match[1]);
		}
	}
	return results;
}

export function collect(results, { repo, commit, measured = new Date().toISOString(), board = null }) {
	const version = /^version\s*=\s*"([^"]+)"/m.exec(readFileSync(join(ROOT, 'Cargo.toml'), 'utf8'))?.[1] ?? null;
	const clients = new Set();
	const groups = [];
	for (const [module, name] of MODULES) {
		const path = `${SRC}/${module}.rs`;
		const source = readFileSync(join(ROOT, path), 'utf8');
		const header = source.split('\n').filter((line) => line.startsWith('//!')).join(' ');
		const client = /Roblox (\d+\.\d+) client/.exec(header)?.[1] ?? (/a Roblox client/.test(header) ? null : undefined);
		if (client === undefined) throw new Error(`collect: ${path} does not say at its top that it is measured against a Roblox client`);
		if (client) clients.add(client);
		const prefix = `render::${module}::`;
		const tests = [...results].filter(([test, result]) => test.startsWith(prefix) && result !== 'ignored');
		if (tests.length === 0) throw new Error(`collect: no results for ${prefix}*: did every library test job write its log?`);
		const named = ([test]) => {
			const fn = test.slice(prefix.length);
			const line = source.split('\n').findIndex((text) => new RegExp(`\\bfn ${fn}\\(`).test(text));
			return { name: fn.replaceAll('_', ' '), path, ...(line >= 0 ? { line: line + 1 } : {}) };
		};
		// (the matching tests by name too, for the page's fold of matching cases)
		const failing = tests.filter(([, result]) => result !== 'ok').map(named);
		const passing = tests.filter(([, result]) => result === 'ok').map(named);
		groups.push({ name, total: tests.length, match: passing.length, failing, passing });
	}
	const scenes = board ? boardCategory(board) : null;
	const data = {
		schema: 1,
		engine: 'r-object',
		repo,
		commit,
		version,
		measured,
		categories: [...(scenes ? [scenes.category] : []), {
			id: 'rendering',
			name: 'Measured rules',
			match: 'Rules measured on Roblox that r-object follows.',
			how: [
				'A test matches when its pixels are within tolerance of a Roblox client\'s.',
				'These tests must pass for a change to land, so they cannot show a failure on main.',
				`Measured on the Roblox ${[...clients].sort().join(' and ')} client.`,
			],
			groups,
		}],
	};
	return { data, results: scenes ? { schema: 1, engine: 'r-object', commit, categories: { scenes: scenes.results } } : null };
}

const USAGE = 'usage: collect.mjs --logs <dir> --out <parity.json> [--board <board.json> --results <results.json>] [--repo <owner/name>] [--commit <sha>]';

function main(argv) {
	const opts = { repo: process.env.GITHUB_REPOSITORY, commit: process.env.GITHUB_SHA };
	for (let i = 0; i < argv.length; i += 2) opts[argv[i].replace(/^--/, '')] = argv[i + 1];
	if (!opts.logs || !opts.out || !opts.repo || !opts.commit || !opts.board !== !opts.results) throw new Error(USAGE);
	const board = opts.board ? JSON.parse(readFileSync(opts.board, 'utf8')) : null;
	const { data, results } = collect(readLogs(opts.logs), { repo: opts.repo, commit: opts.commit, board });
	writeFileSync(opts.out, `${JSON.stringify(data, null, '\t')}\n`);
	if (results) writeFileSync(opts.results, `${JSON.stringify(results)}\n`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	try { main(process.argv.slice(2)); } catch (error) { console.error(error.message); process.exit(1); }
}

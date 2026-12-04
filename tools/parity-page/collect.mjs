#!/usr/bin/env node
// ror's parity data for the parity page (README.md here), from the libtest logs CI's library test jobs wrote with
// ROR_TEST_LOG_DIR set (tools/ci/test-shard.mjs: one `ok <test>` / `failed <test>` / `ignored <test>` line per test).
//
//   node tools/parity-page/collect.mjs --logs <dir> --out <parity.json> [--repo <owner/name>] [--commit <sha>]
//
// The category is the render tests that hold ror's pixels to a Roblox client's frames of the same scene: the modules
// below, each of which names the client it was measured in at its top. --repo and --commit default to CI's
// GITHUB_REPOSITORY and GITHUB_SHA.
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const SRC = 'crates/ror/src/render';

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

export function collect(results, { repo, commit, measured = new Date().toISOString() }) {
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
	return {
		schema: 1,
		engine: 'ror',
		repo,
		commit,
		version,
		measured,
		categories: [{
			id: 'rendering',
			name: 'Rendering',
			match: 'A test matches when its pixels are within tolerance of a Roblox client\'s.',
			roblox: `Roblox ${[...clients].sort().join(' and ')} client`,
			groups,
		}],
	};
}

function main(argv) {
	const opts = { repo: process.env.GITHUB_REPOSITORY, commit: process.env.GITHUB_SHA };
	for (let i = 0; i < argv.length; i += 2) opts[argv[i].replace(/^--/, '')] = argv[i + 1];
	if (!opts.logs || !opts.out || !opts.repo || !opts.commit) throw new Error('usage: collect.mjs --logs <dir> --out <parity.json> [--repo <owner/name>] [--commit <sha>]');
	writeFileSync(opts.out, `${JSON.stringify(collect(readLogs(opts.logs), opts), null, '\t')}\n`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	try { main(process.argv.slice(2)); } catch (error) { console.error(error.message); process.exit(1); }
}

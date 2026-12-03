// node --test tools/parity-page/test.mjs
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { addToHistory, build } from './build.mjs';
import { ENGINES, percent, renderEngine, renderPage, validate } from './render.mjs';

const sample = () => ({
	schema: 1,
	engine: 'ree',
	repo: 'owner/roblox-engine-emulator',
	commit: '0123456789abcdef0123456789abcdef01234567',
	version: '1.2.3',
	measured: '2026-12-03T10:00:00Z',
	categories: [{
		id: 'script-api',
		name: 'Script API <b>',
		match: 'Exact output.',
		roblox: 'Roblox Studio 0.747',
		groups: [
			{ name: 'Signals', total: 10, match: 10, failing: [] },
			{ name: 'Tweens', total: 5, match: 3, failing: [{ name: 'tween "x"', path: 'tools/parity/probes/tween x.luau' }] },
		],
	}],
});

test('percent rounds down and never shows 100% for a miss', () => {
	assert.equal(percent(999, 1000), '99.9%');
	assert.equal(percent(9999, 10000), '99.9%');
	assert.equal(percent(10, 10), '100%');
	assert.equal(percent(1, 3), '33.3%');
	assert.equal(percent(0, 0), '0%');
	assert.equal(percent(0, 7), '0%');
});

test('validate accepts the sample and rejects bad counts', () => {
	assert.deepEqual(validate(sample()), []);
	const bad = sample();
	bad.categories[0].groups[1].match = 6;
	assert.match(validate(bad).join('\n'), /bad counts/);
	const listed = sample();
	listed.categories[0].groups[1].failing.push({ name: 'a' }, { name: 'b' });
	assert.match(validate(listed).join('\n'), /more failing cases listed/);
	assert.match(validate({ ...sample(), schema: 2 }).join('\n'), /schema/);
});

test('a section shows totals, escapes data and links failing cases to their source', () => {
	const html = renderEngine(ENGINES[0], sample(), null);
	assert.match(html, /86\.6%/);
	assert.match(html, /<span>13 \/ 15<\/span>/);
	assert.match(html, /Script API &lt;b&gt;/);
	assert.match(html, /tween &quot;x&quot;/);
	assert.match(html, /blob\/0123456789abcdef0123456789abcdef01234567\/tools\/parity\/probes\/tween%20x\.luau/);
	assert.match(html, /1 more not listed/);
	assert.doesNotMatch(html, /<b>Script/);
});

test('the page puts its own engine first and leaves room for siblings without data', () => {
	const html = renderPage(ENGINES[1], { ree: { data: sample() } });
	const order = [...html.matchAll(/<section id="(\w+)"/g)].map((m) => m[1]);
	assert.deepEqual(order, ['ror', 'ree', 'rur']);
	assert.match(html, /Not published yet/);
});

test('history keeps the first measurement of each version', () => {
	const first = addToHistory(null, sample());
	assert.equal(first.entries.length, 1);
	const later = sample();
	later.commit = 'f'.repeat(40);
	assert.equal(addToHistory(first, later).entries[0].commit, sample().commit);
	later.version = '1.2.4';
	const next = addToHistory(first, later);
	assert.deepEqual(next.entries.map((e) => e.version), ['1.2.3', '1.2.4']);
	assert.deepEqual(next.entries[1].categories['script-api'], { match: 13, total: 15 });
	assert.equal(addToHistory({ schema: 1, engine: 'ror', entries: first.entries }, later).entries.length, 1);
});

test('build writes the page and refuses invalid data', async () => {
	const dir = mkdtempSync(join(tmpdir(), 'parity-page-'));
	try {
		writeFileSync(join(dir, 'in.json'), JSON.stringify(sample()));
		await build({ data: join(dir, 'in.json'), out: join(dir, 'site') });
		const html = readFileSync(join(dir, 'site', 'index.html'), 'utf8');
		assert.match(html, /<section id="ree" data-engine="ree" data-commit="0123/);
		assert.equal(JSON.parse(readFileSync(join(dir, 'site', 'history.json'), 'utf8')).entries.length, 1);
		writeFileSync(join(dir, 'bad.json'), JSON.stringify({ ...sample(), categories: 'x' }));
		await assert.rejects(build({ data: join(dir, 'bad.json'), out: join(dir, 'site2') }), /not valid parity data/);
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
});

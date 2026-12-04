// node --test tools/parity-page/test.mjs
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { build } from './build.mjs';
import { ENGINES, STANDING_COLORS, percent, renderEngine, renderPage, renderSummarySvg, standing, validate } from './render.mjs';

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

test('a bar is green only when every case matches, then amber, orange and red by share', () => {
	assert.equal(standing(10, 10), 'good');
	assert.equal(standing(9999, 10000), 'warning');
	assert.equal(standing(9, 10), 'warning');
	assert.equal(standing(899, 1000), 'serious');
	assert.equal(standing(1, 2), 'serious');
	assert.equal(standing(49, 100), 'critical');
	assert.equal(standing(0, 0), 'critical');
	const html = renderEngine(ENGINES[0], sample(), null);
	// Signals 10 / 10; the category 13 / 15 and Tweens 3 / 5
	assert.match(html, /<span class="name">Signals<\/span><span class="bar good"/);
	assert.match(html, /<span class="name">Script API &lt;b&gt;<\/span><span class="bar serious"/);
	assert.match(html, /<span class="name">Tweens<\/span><span class="bar serious"/);
	assert.doesNotMatch(html, /class="bar"/);
});

test('the README picture shows each category with its figures and standing, in both themes', () => {
	const data = sample();
	data.categories.push({ id: 'whole', name: 'Whole', match: 'x', roblox: 'y', groups: [{ name: 'All', total: 4, match: 4, failing: [] }] });
	const light = renderSummarySvg(data, 'light');
	assert.match(light, /^<svg xmlns="http:\/\/www\.w3\.org\/2000\/svg" width="640" height="\d+"/);
	assert.match(light, /Script API &lt;b&gt;/);
	assert.doesNotMatch(light, /<b>/);
	assert.match(light, /86\.6%<\/tspan>  13 \/ 15/);
	assert.match(light, new RegExp(`fill="${STANDING_COLORS.serious}"`));
	assert.match(light, new RegExp(`fill="${STANDING_COLORS.good}"`));
	assert.match(light, /v1\.2\.3, 2026-12-03/);
	assert.match(light, /<title id="title">Parity with Roblox: Script API &lt;b&gt; 86\.6% \(13 \/ 15\), Whole 100% \(4 \/ 4\)<\/title>/);
	const dark = renderSummarySvg(data, 'dark');
	assert.match(dark, /fill:#e6edf3/);
	assert.doesNotMatch(dark, /fill:#1f2328/);
	assert.match(renderSummarySvg({ ...sample(), categories: [] }), /Nothing scored yet\./);
	assert.throws(() => renderSummarySvg(sample(), 'sepia'), /no theme sepia/);
});

test('the page puts its own engine first and leaves room for siblings without data', () => {
	const html = renderPage(ENGINES[1], { ree: { data: sample() } });
	const order = [...html.matchAll(/<section id="(\w+)"/g)].map((m) => m[1]);
	assert.deepEqual(order, ['ror', 'ree', 'rur']);
	assert.match(html, /Not published yet/);
});

test('a failing case with counts is a small bar and its share, and one without shows its note', () => {
	const data = sample();
	data.categories[0].groups[1].failing = [
		{ name: 'clips', path: 'p/clips.luau', match: 219, total: 236 },
		{ name: 'lifetime', path: 'p/lifetime.luau', note: 'diverged' },
		{ name: 'chain', path: 'p/chain.luau', match: 7, total: 142, unit: 'frames' },
	];
	const html = renderEngine(ENGINES[0], data, null);
	assert.match(html, /<li title="219 of 236 results match"><span class="case"><a [^>]+>clips<\/a><\/span><span class="bar warning" aria-hidden="true"><span style="width:92\.80%"><\/span><\/span><span class="share">92\.7%<\/span><\/li>/);
	assert.match(html, /<li class="noted"><span class="case"><a [^>]+>lifetime<\/a><\/span><span class="note">diverged<\/span><\/li>/);
	assert.doesNotMatch(html, /results differ/);
	assert.match(html, /<li title="7 of 142 frames match"><span class="case"><a [^>]+>chain<\/a><\/span><span class="bar critical"/);
	for (const bad of [{ match: 5, total: 5 }, { match: 1 }, { match: -1, total: 3 }]) {
		const broken = sample();
		broken.categories[0].groups[1].failing = [{ name: 'x', ...bad }];
		assert.match(validate(broken).join('\n'), /case x has bad counts/);
	}
	const unit = sample();
	unit.categories[0].groups[1].failing = [{ name: 'x', match: 1, total: 3, unit: '<b>' }];
	assert.match(validate(unit).join('\n'), /case x has a bad unit/);
});

test('the page has no release history', () => {
	const html = renderPage(ENGINES[0], { ree: { data: sample() } });
	assert.doesNotMatch(html, /At each release|class="trend"/);
});

test('build writes the page and refuses invalid data', async () => {
	const dir = mkdtempSync(join(tmpdir(), 'parity-page-'));
	try {
		writeFileSync(join(dir, 'in.json'), JSON.stringify(sample()));
		await build({ data: join(dir, 'in.json'), out: join(dir, 'site') });
		const html = readFileSync(join(dir, 'site', 'index.html'), 'utf8');
		assert.match(html, /<section id="ree" data-engine="ree" data-commit="0123/);
		assert.equal(JSON.parse(readFileSync(join(dir, 'site', 'parity.json'), 'utf8')).commit, sample().commit);
		assert.match(readFileSync(join(dir, 'site', 'summary.svg'), 'utf8'), /fill:#1f2328/);
		assert.match(readFileSync(join(dir, 'site', 'summary-dark.svg'), 'utf8'), /fill:#e6edf3/);
		writeFileSync(join(dir, 'bad.json'), JSON.stringify({ ...sample(), categories: 'x' }));
		await assert.rejects(build({ data: join(dir, 'bad.json'), out: join(dir, 'site2') }), /not valid parity data/);
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
});

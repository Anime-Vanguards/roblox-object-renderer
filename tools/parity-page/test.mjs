// node --test tools/parity-page/test.mjs
import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { gunzipSync, gzipSync } from 'node:zlib';
import { build } from './build.mjs';
import { STANDING_COLORS, marked, percent, renderSite, renderSummarySvg, slug, slugs, standing, validate, validateResults } from './render.mjs';

const SHA = '0123456789abcdef0123456789abcdef01234567';

const sample = () => ({
	schema: 1,
	engine: 'r-engine',
	repo: 'owner/r-engine',
	commit: SHA,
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

// A group whose cases have results: two that differ (one of them without counts) and two that match
const rich = () => {
	const data = sample();
	data.categories[0].groups.push({
		name: 'Client and server',
		total: 4,
		match: 2,
		failing: [{ name: 'clips_2', path: 'p/clips_2.luau', match: 2, total: 4 }, { name: 'broken', path: 'p/broken.luau', note: 'error' }],
		passing: [{ name: 'lists', path: 'p/lists.luau' }, { name: 'zz', path: 'p/zz.luau' }],
	});
	return data;
};

const results = () => ({
	schema: 1,
	engine: 'r-engine',
	commit: SHA,
	categories: {
		'script-api': {
			'Client and server': {
				clips_2: { lines: ['a 1', 'Length 1.2333333', 'c', 'd <x>'], differ: [[1, 'Length 1.2333334'], [3, null]] },
				lists: { lines: ['x', 'y'], differ: [] },
			},
		},
	},
});

const pageAt = (pages, dir) => {
	const page = pages.find((p) => p.dir === dir);
	assert.ok(page, `no page ${dir} among ${pages.map((p) => p.dir).join(', ')}`);
	return page.html;
};

test('percent rounds down and never shows 100% for a miss', () => {
	assert.equal(percent(999, 1000), '99.9%');
	assert.equal(percent(9999, 10000), '99.9%');
	assert.equal(percent(10, 10), '100%');
	assert.equal(percent(1, 3), '33.3%');
	assert.equal(percent(0, 0), '0%');
	assert.equal(percent(0, 7), '0%');
});

test('validate accepts the samples and rejects bad counts and case lists', () => {
	assert.deepEqual(validate(sample()), []);
	assert.deepEqual(validate(rich()), []);
	const bad = sample();
	bad.categories[0].groups[1].match = 6;
	assert.match(validate(bad).join('\n'), /bad counts/);
	const listed = sample();
	listed.categories[0].groups[1].failing.push({ name: 'a' }, { name: 'b' });
	assert.match(validate(listed).join('\n'), /more failing cases listed/);
	assert.match(validate({ ...sample(), schema: 2 }).join('\n'), /schema/);
	const passing = rich();
	passing.categories[0].groups[2].passing.push({ name: 'three' });
	assert.match(validate(passing).join('\n'), /more matching cases listed than counted/);
	const unnamed = rich();
	unnamed.categories[0].groups[2].passing = [{ path: 'x' }];
	assert.match(validate(unnamed).join('\n'), /a matching case has no name/);
	const notList = rich();
	notList.categories[0].groups[2].passing = 'lists';
	assert.match(validate(notList).join('\n'), /passing is not a list/);
});

test('the engine\'s page lists its categories as linked rows, under the tabs and its breadcrumb', () => {
	const html = pageAt(renderSite(sample()), '');
	assert.match(html, /<nav class="tabs" aria-label="Engines"><a href=".\/" aria-current="page">r-engine<\/a><a href="..\/r-object\/">r-object<\/a><a href="..\/r-interface\/">r-interface<\/a><\/nav>/);
	assert.match(html, /<h1 class="site">Parity with Roblox<\/h1>/);
	assert.match(html, /<nav class="crumbs" aria-label="Breadcrumb"><ol><li aria-current="page">r-engine<\/li><\/ol><\/nav>/);
	assert.match(html, /<a class="row" href="script-api\/"><span class="name">Script API &lt;b&gt;<\/span><span class="bar serious" aria-hidden="true"><span style="width:86\.67%"><\/span><\/span><span class="share">86\.6%<\/span><span class="count">13 \/ 15<\/span><\/a>/);
	assert.doesNotMatch(html, /<b>Script/);
	assert.match(html, /<link rel="stylesheet" href=".\/page.css">/);
	assert.match(html, /<footer><a href="https:\/\/github.com\/owner\/r-engine">r-engine<\/a> v1\.2\.3 · <a href="[^"]+\/commit\/0123[^"]+">0123456<\/a> · 2026-12-03<\/footer>/);
	// (one engine per site: no sections of the other two, no release history)
	assert.doesNotMatch(html, /<section|At each release|class="trend"/);
	assert.match(pageAt(renderSite({ ...sample(), categories: [] }), ''), /Nothing scored yet\./);
});

test('a category\'s page: breadcrumb, its own row, its match rule and its groups', () => {
	const html = pageAt(renderSite(sample()), 'script-api/');
	assert.match(html, /<ol><li><a href="..\/">r-engine<\/a><\/li><li aria-current="page">Script API &lt;b&gt;<\/li><\/ol>/);
	assert.match(html, /<div class="own" style="--count:7ch"><div class="row"><h1 class="name">Script API &lt;b&gt;<\/h1><span class="bar serious"/);
	assert.match(html, /<p class="rule">Exact output\. Roblox Studio 0\.747\.<\/p>/);
	// (a group that matches in full goes below the others, in green)
	assert.match(html, /<ul class="rows" style="--count:7ch"><li><a class="row" href="tweens\/"><span class="name">Tweens<\/span><span class="bar serious".*?<\/li><li><a class="row" href="signals\/"><span class="name">Signals<\/span><span class="bar good"/);
	assert.match(html, /<link rel="stylesheet" href="..\/page.css">/);
	assert.match(html, /<a href="..\/..\/r-interface\/">r-interface<\/a>/);
});

test('a category may say how it is measured, on a page of its own, and leave out its Roblox line', () => {
	const data = sample();
	const { roblox, ...cat } = data.categories[0];
	// (a group named How keeps its folder; the page of how it is measured takes the next free one)
	data.categories[0] = { ...cat, match: 'Scenes <b> drawn alike.', how: ['A pixel\'s floor <i>.', 'Second.'], groups: [...cat.groups, { name: 'How', total: 1, match: 1, failing: [] }] };
	assert.deepEqual(validate(data), []);
	const pages = renderSite(data);
	assert.match(pageAt(pages, 'script-api/'), /<p class="rule">Scenes &lt;b&gt; drawn alike\. <a href="how-2\/">How it's measured<\/a><\/p>/);
	assert.ok(pages.some((p) => p.dir === 'script-api/how/'));
	const how = pageAt(pages, 'script-api/how-2/');
	assert.match(how, /<li><a href="..\/">Script API &lt;b&gt;<\/a><\/li><li aria-current="page">How it&#39;s measured<\/li>/);
	assert.match(how, /<h1 class="name">How it&#39;s measured<\/h1><\/div>/);
	assert.match(how, /<p>A pixel&#39;s floor &lt;i&gt;\.<\/p><p>Second\.<\/p>/);
	for (const bad of [[], [''], 'text', [1]]) {
		assert.match(validate({ ...data, categories: [{ ...data.categories[0], how: bad }] }).join('\n'), /bad how/);
	}
	assert.match(validate({ ...data, categories: [{ ...data.categories[0], roblox: '' }] }).join('\n'), /bad roblox/);
});

// A category with a coverage matrix: three graded cells (one covered, one thin, one with no scenes) and a parked one
const covered = () => {
	const data = sample();
	data.categories[0].groups.push({ name: 'Coverage', total: 1, match: 1, failing: [] });
	data.categories[0].coverage = {
		summary: { scenes: 4, cells: 4, graded: 3, zero: 1, thin: 1, covered: 1, parked: 1, withExact: 1, parkedFor: ['Terrain'] },
		scenePath: 'tools/physics/scenarios/%s.luau',
		scenes: ['drop/ball', 'drop/cube', 'fuzz/seed 1', 'ropes/swing'],
		cells: [
			{ group: 'Constraints', cell: 'RopeConstraint', level: 'covered', legacy: false, scenes: [0, 1, 3], targeted: 3, exact: 1, matched: 2 },
			{ group: 'Constraints', cell: 'Plane', level: '0', legacy: false, scenes: [], targeted: 0, exact: 0, matched: 0 },
			{ group: 'Shapes', cell: 'Ball <x>', level: 'thin', legacy: false, scenes: [0, 2], targeted: 1, exact: 0, matched: 0 },
			{ group: 'Shapes', cell: 'Terrain', level: 'parked', legacy: false, scenes: [], targeted: 0, exact: 0, matched: 0 },
		],
	};
	return data;
};

test('a category with a coverage matrix links its page: groups, cells with their level word and exact / scenes, each cell\'s scenes', () => {
	const data = covered();
	assert.deepEqual(validate(data), []);
	const pages = renderSite(data);
	// (its folder stays unique beside a group of the same name)
	const cat = pageAt(pages, 'script-api/');
	assert.match(cat, /<ul class="rows coverage" style="--count:7ch"><li><a class="row" href="coverage-2\/"><span class="name">Coverage<\/span><span class="bar critical"[^>]*><span style="width:33\.33%"><\/span><\/span><span class="share">33\.3%<\/span><span class="count">1 \/ 3<\/span>/);
	const html = pageAt(pages, 'script-api/coverage-2/');
	assert.match(html, /<li><a href="..\/">Script API &lt;b&gt;<\/a><\/li><li aria-current="page">Coverage<\/li>/);
	assert.match(html, /<p class="rule">Exact 1 · parked 1 \(Terrain\)<\/p>/);
	assert.match(html, /<section><div class="row"><h2 class="name">Constraints<\/h2><span class="bar serious"[^>]*>.*?<span class="count">1 \/ 2<\/span><\/div>/);
	assert.match(html, /<a class="row" href="ropeconstraint\/"><span class="name">RopeConstraint<\/span><span class="level covered">covered<\/span><span class="count">1 \/ 3<\/span><\/a>/);
	assert.match(html, /<div class="row"><span class="name">Plane<\/span><span class="level none">none<\/span><span class="count">0 \/ 0<\/span><\/div>/);
	assert.match(html, /<span class="name">Ball &lt;x&gt;<\/span><span class="level thin">thin<\/span>/);
	assert.match(html, /<span class="name">Terrain<\/span><span class="level parked">parked<\/span>/);
	// (a cell's page: its level, then its scenes, each linking to its file at this commit)
	const cell = pageAt(pages, 'script-api/coverage-2/ball-x/');
	assert.match(cell, /<h1 class="name">Ball &lt;x&gt;<\/h1>/);
	assert.match(cell, /<p class="rule"><span class="level thin">thin<\/span><\/p><ul class="names"><li><a href="https:\/\/github\.com\/owner\/r-engine\/blob\/0123456789abcdef0123456789abcdef01234567\/tools\/physics\/scenarios\/drop\/ball\.luau">drop\/<wbr>ball<\/a><\/li><li><a href="[^"]*fuzz\/seed%201\.luau">/);
	// (no page for a cell without scenes)
	assert.ok(!pages.some((p) => p.dir === 'script-api/coverage-2/plane/'));
});

test('a cell another board scores says elsewhere in place of its counts, and its page names that board', () => {
	const data = covered();
	data.categories[0].coverage.cells[1].elsewhere = { boards: ['streaming 256'], scenes: ['edge/stream <far>'] };
	assert.deepEqual(validate(data), []);
	const pages = renderSite(data);
	const html = pageAt(pages, 'script-api/coverage-2/');
	// (the counts column is wide enough for the word)
	assert.match(html, /<div class="matrix" style="--count:9ch">/);
	assert.match(html, /<a class="row" href="plane\/"><span class="name">Plane<\/span><span class="level none">none<\/span><span class="count">elsewhere<\/span><\/a>/);
	const cell = pageAt(pages, 'script-api/coverage-2/plane/');
	assert.match(cell, /<p class="rule"><span class="level none">none<\/span><\/p><p class="rule">Scored on the streaming 256 board, not on this page yet<\/p><ul class="names"><li><a href="[^"]*\/tools\/physics\/scenarios\/edge\/stream%20%3Cfar%3E\.luau">edge\/<wbr>stream &lt;far&gt;<\/a><\/li><\/ul>/);
	// (the other cells render as before)
	assert.match(html, /<a class="row" href="ropeconstraint\/"><span class="name">RopeConstraint<\/span><span class="level covered">covered<\/span><span class="count">1 \/ 3<\/span><\/a>/);
});

test('a category without a coverage matrix renders the pinned pages', async () => {
	const { createHash } = await import('node:crypto');
	// (the pages this file's samples give without coverage, pinned since matching cases became green rows below the
	// others: r-object and r-interface, which never set coverage, keep them)
	const pages = [renderSite(sample()), renderSite(rich(), results())];
	assert.equal(createHash('sha256').update(JSON.stringify(pages)).digest('hex'), 'fc14a14f338e1591b4f4d52897dc2313c75dd74e4d523712c56db4a00f75415d');
});

test('validate rejects a coverage matrix whose cells or summary do not add up', () => {
	const cases = [
		[(c) => { c.cells[0].scenes.push(9); }, /cell RopeConstraint lists a scene it does not have/],
		[(c) => { c.cells[0].level = 'some'; }, /unknown level some/],
		[(c) => { c.cells[0].exact = 4; }, /bad counts 4 \/ 3/],
		[(c) => { c.summary.covered = 2; }, /the summary does not count its cells/],
		[(c) => { c.cells = []; }, /not a matrix/],
		[(c) => { c.cells[1].elsewhere = { boards: [], scenes: ['a'] }; }, /cell Plane names no board or scene elsewhere/],
	];
	for (const [edit, problem] of cases) {
		const data = covered();
		edit(data.categories[0].coverage);
		assert.match(validate(data).join('\n'), problem);
	}
});

test('a bar is green only when every case matches, then amber, orange and red by share', () => {
	assert.equal(standing(10, 10), 'good');
	assert.equal(standing(9999, 10000), 'warning');
	assert.equal(standing(9, 10), 'warning');
	assert.equal(standing(899, 1000), 'serious');
	assert.equal(standing(1, 2), 'serious');
	assert.equal(standing(49, 100), 'critical');
	assert.equal(standing(0, 0), 'critical');
	for (const { html } of renderSite(rich(), results())) assert.doesNotMatch(html, /class="bar"/);
});

test('a group\'s page lists the cases that differ, worst first, then the matching ones with full green bars', () => {
	const pages = renderSite(rich(), results());
	const html = pageAt(pages, 'script-api/client-and-server/');
	assert.match(html, /<ol><li><a href="..\/..\/">r-engine<\/a><\/li><li><a href="..\/">Script API &lt;b&gt;<\/a><\/li><li aria-current="page">Client and server<\/li><\/ol>/);
	assert.match(html, /<h1 class="name">Client and server<\/h1>/);
	// (the error has no share, so it reads as the worst; a case with results links to them)
	const cases = /<ul class="cases" style="--count:5ch">(.*?)<\/ul>/.exec(html)[1];
	// (each row's anchor is its case's folder name, so a link from elsewhere lands on it)
	assert.equal(cases, '<li id="broken"><div class="row"><span class="name">broken</span><span class="note">error</span></div></li>'
		+ '<li id="clips_2"><a class="row" href="clips_2/"><span class="name">clips_<wbr>2</span><span class="bar serious" aria-hidden="true"><span style="width:50.00%"></span></span><span class="share">50.0%</span><span class="count">2 / 4</span></a></li>');
	// (then the matching ones, below, with the same N / M width: one with results has its counts and a link, one
	// without has a full bar and no N / M)
	const matching = /<ul class="cases matching" style="--count:5ch">(.*?)<\/ul>/.exec(html)[1];
	assert.equal(matching, '<li id="lists"><a class="row" href="lists/"><span class="name">lists</span><span class="bar good" aria-hidden="true"><span style="width:100.00%"></span></span><span class="share">100%</span><span class="count">2 / 2</span></a></li>'
		+ '<li id="zz"><div class="row"><span class="name">zz</span><span class="bar good" aria-hidden="true"><span style="width:100.00%"></span></span><span class="share">100%</span><span class="count"></span></div></li>');
	assert.ok(html.indexOf('class="cases"') < html.indexOf('class="cases matching"'));
	assert.doesNotMatch(html, /<details|class="fold"/);
	// (nothing differs: only the matching list; no names given: one green row that counts them)
	const all = rich();
	all.categories[0].groups[2] = { name: 'All', total: 2, match: 2, failing: [], passing: [{ name: 'a' }, { name: 'b' }] };
	const allPage = pageAt(renderSite(all), 'script-api/all/');
	assert.match(allPage, /<ul class="cases matching"><li id="a"><div class="row"><span class="name">a<\/span><span class="bar good"/);
	assert.doesNotMatch(allPage, /<ul class="cases"/);
	const signals = pageAt(pages, 'script-api/signals/');
	assert.match(signals, /<ul class="cases matching" style="--count:7ch"><li><div class="row"><span class="name">10 match, not listed by name<\/span><span class="bar good" aria-hidden="true"><span style="width:100\.00%"><\/span><\/span><span class="share">100%<\/span><span class="count">10 \/ 10<\/span><\/div><\/li><\/ul>/);
	// (cases the data leaves out are counted, a case without results is a row without a link, and one without counts
	// or a note is a red square; matching cases left unnamed beside named ones are "more")
	const tweens = pageAt(pages, 'script-api/tweens/');
	assert.match(tweens, /<li id="tween-x"><div class="row"><span class="name">tween &quot;x&quot;<\/span><span class="differs" role="img" aria-label="differs"><\/span><\/div><\/li><\/ul><p class="more">1 more not listed<\/p><ul class="cases matching" style="--count:5ch"><li><div class="row"><span class="name">3 match, not listed by name<\/span><span class="bar good"/);
	const some = rich();
	some.categories[0].groups[2].total = 5;
	some.categories[0].groups[2].match = 3;
	assert.match(pageAt(renderSite(some, results()), 'script-api/client-and-server/'), /<li id="zz">.*?<\/li><li><div class="row"><span class="name">1 more matches, not listed by name<\/span><span class="bar good"[^>]*><span style="width:100\.00%"><\/span><\/span><span class="share">100%<\/span><span class="count">1 \/ 1<\/span>/);
});

test('a failing case with counts is a small bar and its share, and one without shows its note', () => {
	const data = sample();
	data.categories[0].groups[1].failing = [
		{ name: 'clips', path: 'p/clips.luau', match: 219, total: 236 },
		{ name: 'lifetime', path: 'p/lifetime.luau', note: 'diverged' },
		{ name: 'chain', path: 'p/chain.luau', match: 7, total: 142, unit: 'frames' },
		{ name: 'none', match: 0, total: 9 },
	];
	data.categories[0].groups[1].match = 2;
	const html = pageAt(renderSite(data), 'script-api/tweens/');
	// (a bar with nothing matching has no fill; any other shows at least a sliver, in page.css)
	assert.match(html, /<span class="name">none<\/span><span class="bar critical" aria-hidden="true"><\/span>/);
	assert.match(html, /<div class="row"><span class="name">clips<\/span><span class="bar warning" aria-hidden="true"><span style="width:92\.80%"><\/span><\/span><span class="share">92\.7%<\/span><span class="count">219 \/ 236<\/span><\/div>/);
	assert.match(html, /<div class="row"><span class="name">lifetime<\/span><span class="note">diverged<\/span><\/div>/);
	assert.match(html, /<span class="name">chain<\/span><span class="bar critical"/);
	assert.ok(html.indexOf('>lifetime<') < html.indexOf('>chain<') && html.indexOf('>chain<') < html.indexOf('>clips<'), 'worst share first');
	assert.doesNotMatch(html, /results differ|of 236/);
	for (const bad of [{ match: 5, total: 5 }, { match: 1 }, { match: -1, total: 3 }]) {
		const broken = sample();
		broken.categories[0].groups[1].failing = [{ name: 'x', ...bad }];
		assert.match(validate(broken).join('\n'), /case x has bad counts/);
	}
	const unit = sample();
	unit.categories[0].groups[1].failing = [{ name: 'x', match: 1, total: 3, unit: '<b>' }];
	assert.match(validate(unit).join('\n'), /case x has a bad unit/);
});

test('cases a group does not score are listed apart with their reasons and counted in no bar', () => {
	const data = rich();
	data.categories[0].groups[2].unscored = [{ name: 'moving <x>', reason: 'the client was still changing' }, { name: 'late', reason: 'no take' }];
	data.categories[0].groups.push({ name: 'Only apart', total: 0, match: 0, failing: [], unscored: [{ name: 'a', reason: 'r' }] });
	assert.deepEqual(validate(data), []);
	const pages = renderSite(data, results());
	// (the bars count what is scored, 15 of 19 as without them; the lists' pages count the rest apart)
	const home = pageAt(pages, '');
	assert.match(home, /<span class="count">15 \/ 19<\/span>/);
	assert.match(home, /<\/ul><p class="more">Script API &lt;b&gt;: 3 more not scored<\/p>/);
	const cat = pageAt(pages, 'script-api/');
	assert.match(cat, /<p class="more">3 more not scored<\/p>/);
	// (a group that scores nothing has a note in place of a bar, there and on its own page)
	assert.match(cat, /<a class="row" href="only-apart\/"><span class="name">Only apart<\/span><span class="note">1 not scored<\/span><\/a>/);
	assert.match(pageAt(pages, 'script-api/only-apart/'), /<div class="row"><h1 class="name">Only apart<\/h1><span class="note">1 not scored<\/span><\/div>/);
	const html = pageAt(pages, 'script-api/client-and-server/');
	assert.match(html, /<p class="more">2 not scored<\/p><ul class="cases unscored"><li id="moving-x"><div class="row"><span class="name">moving &lt;x&gt;<\/span><span class="note">the client was still changing<\/span><\/div><\/li><li id="late">/);
	assert.ok(html.indexOf('class="cases matching"') < html.indexOf('class="cases unscored"'));
	assert.doesNotMatch(pageAt(renderSite(rich(), results()), ''), /not scored/);
	for (const [bad, problem] of [['x', /unscored is not a list of cases/], [[], /unscored is not a list of cases/], [[{ reason: 'r' }], /a case not scored has no name/], [[{ name: 'x' }], /case x is not scored and gives no reason/], [[{ name: 'x', reason: 'r', path: 3 }], /case x has a bad path/]]) {
		const broken = sample();
		broken.categories[0].groups[1].unscored = bad;
		assert.match(validate(broken).join('\n'), problem);
	}
});

test('a case\'s page: a square per result, then Roblox\'s line beside r-engine\'s for each that differs, and its source', () => {
	const pages = renderSite(rich(), results());
	assert.deepEqual(pages.map((p) => p.dir).filter((dir) => dir.split('/').length > 3), ['script-api/client-and-server/clips_2/', 'script-api/client-and-server/lists/']);
	const html = pageAt(pages, 'script-api/client-and-server/clips_2/');
	assert.match(html, /<ol><li><a href="..\/..\/..\/">r-engine<\/a><\/li><li><a href="..\/..\/">Script API &lt;b&gt;<\/a><\/li><li><a href="..\/">Client and server<\/a><\/li><li aria-current="page">clips_<wbr>2<\/li><\/ol>/);
	assert.match(html, /<h1 class="name">clips_<wbr>2<\/h1><span class="bar serious" aria-hidden="true"><span style="width:50\.00%"><\/span><\/span><span class="share">50\.0%<\/span><span class="count">2 \/ 4<\/span>/);
	assert.match(html, /<div class="results" aria-hidden="true"><i title="a 1"><\/i><a href="#r2" title="Length 1\.2333333" tabindex="-1"><\/a><i title="c"><\/i><a href="#r4" title="d &lt;x&gt;" tabindex="-1"><\/a><\/div>/);
	assert.match(html, /<table class="pairs"><thead><tr><th>Roblox<\/th><th>r-engine<\/th><\/tr><\/thead><tbody>/);
	assert.match(html, /<tr id="r2"><td data-side="Roblox">Length <mark>1\.2333333<\/mark><\/td><td data-side="r-engine">Length <mark>1\.2333334<\/mark><\/td><\/tr>/);
	assert.match(html, /<tr id="r4"><td data-side="Roblox">d &lt;x&gt;<\/td><td data-side="r-engine"><\/td><\/tr><\/tbody><\/table>/);
	assert.match(html, /<p class="source"><a href="https:\/\/github.com\/owner\/r-engine\/blob\/0123456789abcdef0123456789abcdef01234567\/p\/clips_2\.luau">p\/clips_2\.luau<\/a><\/p>/);
	assert.match(html, /<link rel="stylesheet" href="..\/..\/..\/page.css">/);
	assert.match(html, /<script type="module" src="..\/..\/..\/page.js"><\/script>/);
	assert.match(html, /<a href="..\/..\/..\/..\/r-object\/">r-object<\/a>/);
	// (a case where every result matches: green squares and no rows)
	const lists = pageAt(pages, 'script-api/client-and-server/lists/');
	assert.match(lists, /<div class="results" aria-hidden="true"><i title="x"><\/i><i title="y"><\/i><\/div><p class="source">/);
	assert.match(lists, /<span class="bar good"/);
	assert.doesNotMatch(lists, /<table/);
});

test('a result that differs links to its causes, on this site or a sibling\'s', () => {
	const r = results();
	const clips = r.categories['script-api']['Client and server'].clips_2;
	clips.differ[0].push([{ site: 'r-engine', href: 'script-api/tweens/#tween-x', label: 'r-engine › Script API › Tweens › tween "x"' }]);
	clips.differ[1].push([{ site: 'r-object', href: 'rendering/', label: 'r-object › Rendering' }, { site: 'r-interface', href: 'navigation/d-pad-presses/', label: 'r-interface › D-pad <b>' }]);
	assert.deepEqual(validateResults(rich(), r), []);
	const html = pageAt(renderSite(rich(), r), 'script-api/client-and-server/clips_2/');
	assert.match(html, /<tr id="r2"><td data-side="Roblox">Length <mark>1\.2333333<\/mark><\/td><td data-side="r-engine">Length <mark>1\.2333334<\/mark><\/td><\/tr><tr class="cause"><td colspan="2">Cause: <a href="..\/..\/..\/script-api\/tweens\/#tween-x">r-engine › Script API › Tweens › tween &quot;x&quot;<\/a><\/td><\/tr>/);
	assert.match(html, /<tr class="cause"><td colspan="2">Causes: <a href="..\/..\/..\/..\/r-object\/rendering\/">r-object › Rendering<\/a>, <a href="..\/..\/..\/..\/r-interface\/navigation\/d-pad-presses\/">r-interface › D-pad &lt;b&gt;<\/a><\/td><\/tr><\/tbody>/);
	// (the anchor a cause names is the case's row on its group's page)
	assert.match(pageAt(renderSite(rich(), r), 'script-api/tweens/'), /<li id="tween-x">/);
	for (const bad of [[], [{ site: 'xyz', href: 'a/', label: 'x' }], [{ site: 'r-engine', href: 'https://example.com/', label: 'x' }], [{ site: 'r-engine', href: '../a/', label: 'x' }], [{ site: 'r-engine', href: 'a/', label: '' }], 'a/']) {
		const broken = results();
		broken.categories['script-api']['Client and server'].clips_2.differ[0].push(bad);
		assert.match(validateResults(rich(), broken).join('\n'), /clips_2: bad causes/, JSON.stringify(bad));
	}
	const four = results();
	four.categories['script-api']['Client and server'].clips_2.differ[0].push([], 'x');
	assert.match(validateResults(rich(), four).join('\n'), /bad differing results/);
});

test('the words where two lines differ are marked, whole numbers and each place apart', () => {
	assert.deepEqual(marked('Size 1.25 2', 'Size 1.5 2'), ['Size <mark>1.25</mark> 2', 'Size <mark>1.5</mark> 2']);
	assert.deepEqual(marked('A@later, B@later', 'A@1, B@1'), ['A@<mark>later</mark>, B@<mark>later</mark>', 'A@<mark>1</mark>, B@<mark>1</mark>']);
	assert.deepEqual(marked('a b c', 'a c'), ['a <mark>b </mark>c', 'a c']);
	assert.deepEqual(marked('state x y end', 'state p q end'), ['state <mark>x y</mark> end', 'state <mark>p q</mark> end']);
	assert.deepEqual(marked('C=-0.5', 'C=-0.8'), ['C=<mark>-0.5</mark>', 'C=<mark>-0.8</mark>']);
	assert.deepEqual(marked('one', 'two'), ['one', 'two']);
	assert.deepEqual(marked('x <y>', null), ['x &lt;y&gt;', '']);
	assert.deepEqual(marked('same <b>', 'same <b>'), ['same &lt;b&gt;', 'same &lt;b&gt;']);
});

test('results must go with the data: its commit, its cases and their counts', () => {
	assert.deepEqual(validateResults(rich(), results()), []);
	const check = (change, error) => {
		const r = results();
		change(r);
		assert.match(validateResults(rich(), r).join('\n'), error);
	};
	const cases = (r) => r.categories['script-api']['Client and server'];
	check((r) => { r.commit = 'f'.repeat(40); }, /measured at f+, the data at 0123/);
	check((r) => { r.engine = 'r-interface'; }, /engine is r-interface/);
	check((r) => { cases(r).clips_2.differ.pop(); }, /3 \/ 4 results, but the case counts 2 \/ 4/);
	check((r) => { cases(r).clips_2.differ = [[3, null], [1, 'x']]; }, /bad differing results/);
	check((r) => { cases(r).clips_2.differ = [[1, 'x'], [4, null]]; }, /bad differing results/);
	check((r) => { cases(r).clips_2.lines = [1, 2, 3, 4]; }, /lines is not a list of lines/);
	check((r) => { cases(r).nope = { lines: [], differ: [] }; }, /nope: no such case/);
	check((r) => { cases(r).broken = { lines: ['a'], differ: [[0, null]] }; }, /broken: the case has results but no counts/);
	check((r) => { cases(r).lists.differ = [[0, 'z']]; }, /a matching case has differing results/);
	check((r) => { r.categories.physics = {}; }, /no category physics/);
	check((r) => { r.categories['script-api'].Nope = {}; }, /no group Nope/);
});

// The sample's results with frames on two cases: three on the one that differs, one on the matching one
const framed = () => {
	const r = results();
	const cases = r.categories['script-api']['Client and server'];
	cases.clips_2.frames = [
		{ src: 'client-and-server/clips_2.client.webp', width: 320, height: 180, caption: 'Roblox client' },
		{ src: 'client-and-server/clips_2.r-engine.webp', width: 320, height: 180, caption: 'r-engine <b>' },
		{ src: 'client-and-server/clips_2.diff.webp', width: 320, height: 180, caption: 'Difference' },
	];
	cases.lists.frames = [{ src: 'client-and-server/lists.webp', width: 640, height: 360, caption: 'Roblox client' }];
	return r;
};

test('a case\'s frames follow its lines, each at its own pixel size and named above it', () => {
	const pages = renderSite(rich(), framed());
	const html = pageAt(pages, 'script-api/client-and-server/clips_2/');
	assert.match(html, /<\/table><div class="frames"><figure><figcaption aria-hidden="true">Roblox client<\/figcaption><img src="..\/..\/..\/frames\/client-and-server\/clips_2\.client\.webp" width="320" height="180" alt="Roblox client" loading="lazy" decoding="async"><\/figure>/);
	assert.match(html, /<figcaption aria-hidden="true">r-engine &lt;b&gt;<\/figcaption><img [^>]*alt="r-engine &lt;b&gt;"/);
	assert.match(html, /<\/figure><\/div><p class="source">/);
	assert.match(pageAt(pages, 'script-api/client-and-server/lists/'), /<\/div><div class="frames"><figure><figcaption aria-hidden="true">Roblox client<\/figcaption><img src="..\/..\/..\/frames\/client-and-server\/lists\.webp" width="640" height="360"/);
	// (results without frames draw none)
	assert.doesNotMatch(pageAt(renderSite(rich(), results()), 'script-api/client-and-server/clips_2/'), /class="frames"/);
});

test('a frame names a file inside the frames folder, its pixel size and a caption', () => {
	assert.deepEqual(validateResults(rich(), framed()), []);
	const check = (change, error) => {
		const r = framed();
		change(r.categories['script-api']['Client and server'].clips_2.frames);
		assert.match(validateResults(rich(), r).join('\n'), error);
	};
	for (const src of ['../x.webp', 'a/../x.webp', '/x.webp', 'a//x.webp', '.x.webp', 'C:/x.webp', 'x.svg', 'a b.webp', 'https://x/y.png']) {
		check((frames) => { frames[0].src = src; }, /a frame has a bad src/);
	}
	check((frames) => { frames[1].width = 0; }, /clips_2\.r-engine\.webp has a bad size/);
	check((frames) => { frames[1].height = 1.5; }, /has a bad size/);
	check((frames) => { delete frames[2].caption; }, /clips_2\.diff\.webp has no caption/);
	check((frames) => { frames.length = 0; }, /frames is not a list of frames/);
});

test('build copies the frames the results show, and refuses results whose frames it cannot find', async () => {
	const dir = mkdtempSync(join(tmpdir(), 'parity-page-'));
	try {
		writeFileSync(join(dir, 'in.json'), JSON.stringify(rich()));
		writeFileSync(join(dir, 'results.json'), JSON.stringify(framed()));
		const frames = join(dir, 'frames');
		mkdirSync(join(frames, 'client-and-server'), { recursive: true });
		for (const name of ['clips_2.client', 'clips_2.r-engine', 'clips_2.diff', 'lists', 'unused']) writeFileSync(join(frames, 'client-and-server', `${name}.webp`), name);
		await assert.rejects(build({ data: join(dir, 'in.json'), out: join(dir, 'none'), results: join(dir, 'results.json') }), /show 4 frames: name their folder with --frames/);
		await build({ data: join(dir, 'in.json'), out: join(dir, 'site'), results: join(dir, 'results.json'), frames });
		assert.equal(readFileSync(join(dir, 'site', 'frames', 'client-and-server', 'clips_2.r-engine.webp'), 'utf8'), 'clips_2.r-engine');
		assert.ok(!existsSync(join(dir, 'site', 'frames', 'client-and-server', 'unused.webp')));
		rmSync(join(frames, 'client-and-server', 'lists.webp'));
		await assert.rejects(build({ data: join(dir, 'in.json'), out: join(dir, 'site2'), results: join(dir, 'results.json'), frames }), /1 frames are not in .*client-and-server\/lists\.webp/);
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
});

test('folders are slugs, unique among siblings', () => {
	assert.equal(slug('Client and server'), 'client-and-server');
	assert.equal(slug('client/pile-0001'), 'client-pile-0001');
	assert.equal(slug('animation_clips'), 'animation_clips');
	assert.equal(slug('<>'), 'x');
	assert.deepEqual(slugs(['a b', 'a-b', 'A B', 'c']), ['a-b', 'a-b-2', 'a-b-3', 'c']);
	const data = sample();
	data.categories[0].groups = [{ name: 'a b', total: 1, match: 1, failing: [] }, { name: 'a-b', total: 1, match: 1, failing: [] }];
	assert.deepEqual(renderSite(data).map((p) => p.dir), ['', 'script-api/', 'script-api/a-b/', 'script-api/a-b-2/']);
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

test('build writes a page per level and the results, and refuses invalid data or results', async () => {
	const dir = mkdtempSync(join(tmpdir(), 'parity-page-'));
	try {
		writeFileSync(join(dir, 'in.json'), JSON.stringify(rich()));
		writeFileSync(join(dir, 'results.json'), JSON.stringify(results()));
		await build({ data: join(dir, 'in.json'), out: join(dir, 'site'), results: join(dir, 'results.json') });
		const site = (...parts) => join(dir, 'site', ...parts);
		for (const page of ['', 'script-api', 'script-api/signals', 'script-api/client-and-server', 'script-api/client-and-server/clips_2']) assert.ok(existsSync(site(page, 'index.html')), page);
		assert.equal(JSON.parse(readFileSync(site('parity.json'), 'utf8')).commit, SHA);
		assert.deepEqual(JSON.parse(gunzipSync(readFileSync(site('results.json.gz')))), results());
		assert.match(readFileSync(site('summary.svg'), 'utf8'), /fill:#1f2328/);
		assert.match(readFileSync(site('summary-dark.svg'), 'utf8'), /fill:#e6edf3/);
		assert.ok(existsSync(site('page.css')) && existsSync(site('page.js')) && existsSync(site('.nojekyll')));
		// (a later build redraws the same pages from what this one published)
		await build({ data: site('parity.json'), out: join(dir, 'again'), results: site('results.json.gz') });
		const clips = 'script-api/client-and-server/clips_2/index.html';
		assert.equal(readFileSync(join(dir, 'again', clips), 'utf8'), readFileSync(site(clips), 'utf8'));
		// (without results: no results pages, and no case row links to one)
		await build({ data: join(dir, 'in.json'), out: join(dir, 'bare') });
		assert.ok(!existsSync(join(dir, 'bare', 'script-api', 'client-and-server', 'clips_2')) && !existsSync(join(dir, 'bare', 'results.json.gz')));
		assert.doesNotMatch(readFileSync(join(dir, 'bare', 'script-api', 'client-and-server', 'index.html'), 'utf8'), /href="clips_2\/"/);
		writeFileSync(join(dir, 'bad.json'), JSON.stringify({ ...sample(), categories: 'x' }));
		await assert.rejects(build({ data: join(dir, 'bad.json'), out: join(dir, 'site2') }), /not valid parity data/);
		writeFileSync(join(dir, 'stale.json.gz'), gzipSync(JSON.stringify({ ...results(), commit: 'f'.repeat(40) })));
		await assert.rejects(build({ data: join(dir, 'in.json'), out: join(dir, 'site3'), results: join(dir, 'stale.json.gz') }), /does not go with/);
		assert.ok(!existsSync(join(dir, 'site3')));
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
});

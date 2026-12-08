// Tests of the scene board's page data (page.mjs) and its place in ror's parity data: node --test tools/board/test.mjs
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { collect, MODULES } from '../parity-page/collect.mjs';
import { validate, validateResults } from '../parity-page/render.mjs';
import { boardCategory, caseResults, percent } from './page.mjs';

const frame = (group, name, side) => ({ src: `${group}/${name}.${side}.webp`, caption: side, width: 640, height: 360 });

function scene(group, name, scores) {
	return {
		group, name, key: `${group}-${name}`, takes: 2, size: [640, 360], quality: 21,
		clientShare: 0, clientMax: 0, pastShare: 0, pastPixels: 0, quietPast: 0, maxDiff: 1, maxPast: 0,
		status: 'matches', frames: [frame(group, name, 'client')], ...scores,
	};
}

function board(cases) {
	return {
		schema: 1, ror: '0123456789abcdef0123456789abcdef01234567', measured: '2026-12-08T12:00:00Z',
		client: { build: '0.747.0.7471481', studio: 'Roblox Studio 0.747.0.7471481', flagFile: 'ab' }, rule: 'The rule.',
		groups: [{ id: 'shapes', title: 'Part shapes' }, { id: 'mesh-parts', title: 'Mesh parts' }],
		cases,
	};
}

test('a share reads as a percentage with two significant digits', () => {
	assert.equal(percent(0), '0 %');
	assert.equal(percent(0.001636), '0.16 %');
	assert.equal(percent(0.31806), '32 %');
	assert.equal(percent(0.000004), '0.0004 %');
	assert.equal(percent(1), '100 %');
});

test('a matching scene has three results and no differing ones', () => {
	const r = caseResults(scene('shapes', 'block', { clientShare: 0.0012 }));
	assert.equal(r.lines.length, 3);
	assert.deepEqual(r.differ, []);
	assert.match(r.lines[0], /640x360/);
	assert.match(r.lines[1], /0\.12 %/);
	assert.equal(r.frames.length, 1);
});

test('a scene that differs shows ror\'s figure in place of each check it fails', () => {
	const share = caseResults(scene('shapes', 'a', { status: 'differs', pastShare: 0.05, clientShare: 0.01, maxPast: 37 }));
	assert.deepEqual(share.differ.map((d) => d[0]), [1]);
	assert.match(share.differ[0][1], /5 %, up to 37\/255/);
	const quiet = caseResults(scene('shapes', 'b', { status: 'differs', pastShare: 0.001, clientShare: 0.01, quietPast: 12 }));
	assert.deepEqual(quiet.differ, [[2, 'Pixels past the floor where the client repeats itself: 12']]);
	const both = caseResults(scene('shapes', 'c', { status: 'differs', pastShare: 0.5, quietPast: 400 }));
	assert.deepEqual(both.differ.map((d) => d[0]), [1, 2]);
});

test('a scene where the client varies is judged by its windows, not by its share of pixels', () => {
	const varying = { clientShare: 0.5, pastShare: 0.6 };
	const fits = caseResults(scene('materials', 'a', { ...varying, fit: { windows: 112, failing: 5, median: 0.9, worst: 1.4, own: 4 } }));
	assert.deepEqual(fits.differ, []);
	assert.match(fits.lines[1], /of 112 windows/);
	const turned = caseResults(scene('materials', 'b', { ...varying, status: 'differs', fit: { windows: 112, failing: 2, median: 1.3, worst: 2, own: 4 } }));
	assert.deepEqual(turned.differ, [[1, 'Where the client varies: 2 of 112 windows past their limit, median 1.3x the client\'s own fit']]);
	const local = caseResults(scene('materials', 'c', { ...varying, status: 'differs', fit: { windows: 112, failing: 12, median: 1, worst: 3, own: 4 } }));
	assert.deepEqual(local.differ.map((d) => d[0]), [1]);
	assert.throws(() => caseResults(scene('materials', 'd', { ...varying, fit: { windows: 112, failing: 12, median: 1, worst: 3, own: 4 } })), /checks say otherwise/);
});

test('a scene ror drew no frame for fails all three checks, with the reason', () => {
	const r = caseResults(scene('shapes', 'a', { status: 'differs', reason: 'ror drew nothing (render failed)', pastShare: undefined }));
	assert.deepEqual(r.differ, [[0, 'ror drew nothing (render failed)'], [1, null], [2, null]]);
});

test('a verdict its checks do not bear out is refused', () => {
	assert.throws(() => caseResults(scene('shapes', 'a', { status: 'differs' })), /checks say otherwise/);
	assert.throws(() => caseResults(scene('shapes', 'a', { pastShare: 0.2 })), /checks say otherwise/);
});

test('the Scenes category counts each group and lists its scenes, and says how many sit near the floor', () => {
	const { category, results } = boardCategory(board([
		scene('shapes', 'block'),
		scene('shapes', 'wedge', { status: 'differs', pastShare: 0.0004, near: true }),
		scene('mesh-parts', 'tetra', { status: 'differs', pastShare: 0.3, quietPast: 9000, near: false }),
	]));
	assert.equal(category.id, 'scenes');
	assert.deepEqual(category.groups.map((g) => [g.name, g.match, g.total]), [['Part shapes', 1, 2], ['Mesh parts', 0, 1]]);
	assert.deepEqual(category.groups[0].failing, [{ name: 'wedge', path: 'tools/board/groups/shapes.py', match: 2, total: 3 }]);
	assert.deepEqual(category.groups[1].failing[0].path, 'tools/board/groups/mesh_parts.py');
	assert.match(category.match, /^The rule\. Measured on ror 0123456\. 1 of the 2 scenes that differ are near the floor/);
	assert.deepEqual(Object.keys(results), ['Part shapes', 'Mesh parts']);
});

test('the rule tried on the client itself is stated beside it, as the most ror could expect', () => {
	const tried = board([scene('shapes', 'block')]);
	tried.clientCheck = { take: 3, scored: 668, matches: 315, near: 237 };
	assert.match(boardCategory(tried).category.match, /^The rule\. Tried on the client itself: its take 3, scored against its other takes as ror is, matches 315 of the 668 scenes that have one \(47 %\), and 237 more of them sit near the floor\. Measured on ror/);
});

test('a scene the client\'s frames cannot decide is listed apart with its reason, and the share is of the rest', () => {
	const { category, results } = boardCategory(board([
		scene('shapes', 'block'),
		scene('shapes', 'wedge', { status: 'differs', pastShare: 0.2 }),
		scene('shapes', 'ball', { status: 'uncaptured' }),
		scene('shapes', 'spin', { status: 'unsettled' }),
		scene('mesh-parts', 'slate', { status: 'varies', reason: 'the client\'s takes do not fit each other at any shift' }),
	]));
	assert.deepEqual(category.groups.map((g) => [g.name, g.match, g.total]), [['Part shapes', 1, 2], ['Mesh parts', 0, 0]]);
	assert.deepEqual(category.groups[0].unscored, [
		{ name: 'ball', path: 'tools/board/groups/shapes.py', reason: 'no client frames of it yet' },
		{ name: 'spin', path: 'tools/board/groups/shapes.py', reason: 'the client was still changing when its frames were taken' },
	]);
	assert.deepEqual(category.groups[1].unscored.map((u) => u.reason), ['the client\'s takes do not fit each other at any shift']);
	assert.match(category.match, /0 of the 1 scenes that differ are near the floor.*\. 3 scenes are not scored and are listed apart: 1 where the client's own takes differ too widely for pixels to decide them, 1 where the client was still changing when its frames were taken, 1 with no client frames yet\.$/);
	assert.deepEqual(Object.keys(results['Part shapes']), ['block', 'wedge']);
	assert.deepEqual(results['Mesh parts'], {});
	assert.doesNotMatch(boardCategory(board([scene('shapes', 'block')])).category.match, /not scored/);
	assert.throws(() => boardCategory(board([scene('shapes', 'block', { status: 'odd' })])), /status odd/);
});

test('ror\'s parity data puts the scenes first, and its results pass the page\'s own checks', () => {
	const logs = new Map(MODULES.map(([module]) => [`render::${module}::some_test`, 'ok']));
	const { data, results } = collect(logs, {
		repo: 'o/ror', commit: '0123456789abcdef0123456789abcdef01234567', measured: '2026-12-08T12:00:00Z',
		board: board([scene('shapes', 'block'), scene('shapes', 'wedge', {
			status: 'differs', pastShare: 0.2, frames: [frame('shapes', 'wedge', 'client'), frame('shapes', 'wedge', 'ror')],
		})]),
	});
	assert.deepEqual(data.categories.map((c) => c.id), ['scenes', 'rendering']);
	assert.deepEqual(validate(data), []);
	assert.deepEqual(validateResults(data, results), []);
	assert.equal(results.categories.scenes['Part shapes'].wedge.frames.length, 2);
});

test('without a board, ror\'s parity data is the measured rules alone, with no results', () => {
	const logs = new Map(MODULES.map(([module]) => [`render::${module}::some_test`, 'ok']));
	const { data, results } = collect(logs, { repo: 'o/ror', commit: '0123456789abcdef0123456789abcdef01234567' });
	assert.deepEqual(data.categories.map((c) => c.id), ['rendering']);
	assert.equal(results, null);
});

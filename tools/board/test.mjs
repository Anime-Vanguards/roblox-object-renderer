// Tests of the scene board's page data (page.mjs) and its place in r-object's parity data: node --test tools/board/test.mjs
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { collect, MODULES } from '../parity-page/collect.mjs';
import { validate, validateResults } from '../parity-page/render.mjs';
import { boardCategory, caseResults, percent } from './page.mjs';

const frame = (group, name, side) => ({ src: `${group}/${name}.${side}.webp`, caption: side, width: 640, height: 360 });

function scene(group, name, scores) {
	return {
		group, name, key: `${group}-${name}`, takes: 2, size: [640, 360], quality: 21,
		clientShare: 0, clientMax: 0, pastShare: 0, pastPixels: 0, maxDiff: 1, maxPast: 0, tiles: { size: 64, count: 66, crowded: 0, far: 0 },
		status: 'matches', frames: [frame(group, name, 'client')], ...scores,
	};
}

// tiles that fail the count test, the distance test or both
const crowded = { size: 64, count: 66, crowded: 3, far: 0, mostPast: [212, 37.5] };
const far = { size: 64, count: 66, crowded: 0, far: 2, furthest: [6.4, 3.1] };
const both = { size: 64, count: 66, crowded: 1, far: 5, mostPast: [40, 16], furthest: [9.25, 2] };

function board(cases) {
	return {
		schema: 1, r_object: '0123456789abcdef0123456789abcdef01234567', measured: '2026-12-08T12:00:00Z',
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
	assert.match(r.lines[1], /in every 64 px tile: at most 3 for each pixel whose takes differ around it, plus 16/);
	assert.match(r.lines[2], /at most 1\.5x the client's own, plus 2\/255/);
	assert.equal(r.frames.length, 1);
});

test('a scene that differs shows r-object\'s figure in place of each check it fails', () => {
	const count = caseResults(scene('shapes', 'a', { status: 'differs', tiles: crowded }));
	assert.deepEqual(count.differ, [[1, '3 of 66 tiles hold more: up to 212 pixels past the floor where the client allows 37']]);
	const distance = caseResults(scene('shapes', 'b', { status: 'differs', tiles: far }));
	assert.deepEqual(distance.differ, [[2, '2 of 66 tiles are further: up to 6.4/255 where the client allows 3.1/255']]);
	assert.deepEqual(caseResults(scene('shapes', 'c', { status: 'differs', tiles: both })).differ.map((d) => d[0]), [1, 2]);
});

test('a scene where the client varies is also judged by its windows\' fit, a fourth check', () => {
	const varying = { clientShare: 0.5, pastShare: 0.6 };
	const fits = caseResults(scene('materials', 'a', { ...varying, fit: { windows: 112, failing: 5, median: 0.9, worst: 1.4, own: 4 } }));
	assert.deepEqual(fits.differ, []);
	assert.equal(fits.lines.length, 4);
	assert.match(fits.lines[3], /of 112 windows past 3x their fit \+ 2\/255/);
	const turned = caseResults(scene('materials', 'b', { ...varying, status: 'differs', fit: { windows: 112, failing: 2, median: 1.3, worst: 2, own: 4 } }));
	assert.deepEqual(turned.differ, [[3, 'Where the client varies: 2 of 112 windows past their limit, median 1.3x the client\'s own fit']]);
	const local = caseResults(scene('materials', 'c', { ...varying, status: 'differs', fit: { windows: 112, failing: 12, median: 1, worst: 3, own: 4 } }));
	assert.deepEqual(local.differ.map((d) => d[0]), [3]);
	const tiles = caseResults(scene('materials', 'e', { ...varying, status: 'differs', tiles: far, fit: { windows: 112, failing: 0, median: 1, worst: 1, own: 4 } }));
	assert.deepEqual(tiles.differ.map((d) => d[0]), [2]);
	assert.throws(() => caseResults(scene('materials', 'd', { ...varying, fit: { windows: 112, failing: 12, median: 1, worst: 3, own: 4 } })), /checks say otherwise/);
});

test('a scene r-object drew no frame for fails all three checks, with the reason', () => {
	const r = caseResults(scene('shapes', 'a', { status: 'differs', reason: 'r-object drew nothing (render failed)', pastShare: undefined }));
	assert.deepEqual(r.differ, [[0, 'r-object drew nothing (render failed)'], [1, null], [2, null]]);
});

test('a verdict its checks do not bear out is refused', () => {
	assert.throws(() => caseResults(scene('shapes', 'a', { status: 'differs', pastShare: 0.2 })), /checks say otherwise/);
	assert.throws(() => caseResults(scene('shapes', 'a', { tiles: crowded })), /checks say otherwise/);
});

test('the Scenes category counts each group and lists its scenes, and says how many sit near the floor', () => {
	const { category, results } = boardCategory(board([
		scene('shapes', 'block'),
		scene('shapes', 'wedge', { status: 'differs', pastShare: 0.0004, tiles: crowded, near: true }),
		scene('mesh-parts', 'tetra', { status: 'differs', pastShare: 0.3, tiles: both, near: false }),
	]));
	assert.equal(category.id, 'scenes');
	assert.deepEqual(category.groups.map((g) => [g.name, g.match, g.total]), [['Part shapes', 1, 2], ['Mesh parts', 0, 1]]);
	assert.deepEqual(category.groups[0].failing, [{ name: 'wedge', path: 'tools/board/groups/shapes.py', match: 2, total: 3 }]);
	assert.deepEqual(category.groups[1].failing[0].path, 'tools/board/groups/mesh_parts.py');
	assert.equal(category.match, 'Scenes r-object draws the same as Roblox.');
	assert.equal(category.roblox, undefined);
	assert.equal(category.how[0], 'The rule.');
	assert.match(category.how[1], /^Measured on r-object 0123456 against Roblox Studio 0\.747\.0\.7471481, at graphics quality 21\.$/);
	assert.match(category.how.at(-1), /^1 of the 2 scenes that differ are near the floor/);
	assert.deepEqual(Object.keys(results), ['Part shapes', 'Mesh parts']);
});

test('the rule\'s check on the client itself is stated beside it, on the scenes held out of its calibration', () => {
	const tried = board([scene('shapes', 'block')]);
	tried.clientCheck = { take: 3, scored: 1037, matches: 1005, near: 9, heldOut: { scored: 512, matches: 493, near: 5 } };
	assert.equal(boardCategory(tried).category.how[2], "The rule's check, on the client itself: its take 3, scored against its other takes as r-object is, matches 493 of the 512 scenes held out of the calibration (96.3 %), and 1005 of all 1037 scenes that have one (96.9 %); 9 more of them sit near the floor.");
	delete tried.clientCheck.heldOut;
	assert.match(boardCategory(tried).category.how[2], /matches 1005 of all 1037 scenes that have one \(96\.9 %\);/);
});

test('a scene the client\'s frames cannot decide is listed apart with its reason, and the share is of the rest', () => {
	const { category, results } = boardCategory(board([
		scene('shapes', 'block'),
		scene('shapes', 'wedge', { status: 'differs', pastShare: 0.2, tiles: far }),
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
	assert.match(category.how.at(-2), /^0 of the 1 scenes that differ are near the floor/);
	assert.match(category.how.at(-1), /^3 scenes are not scored and are listed apart: 1 where the client's own takes differ too widely for pixels to decide them, 1 where the client was still changing when its frames were taken, 1 with no client frames yet\.$/);
	assert.deepEqual(Object.keys(results['Part shapes']), ['block', 'wedge']);
	assert.deepEqual(results['Mesh parts'], {});
	assert.doesNotMatch(boardCategory(board([scene('shapes', 'block')])).category.match, /not scored/);
	assert.throws(() => boardCategory(board([scene('shapes', 'block', { status: 'odd' })])), /status odd/);
});

test('r-object\'s parity data puts the scenes first, and its results pass the page\'s own checks', () => {
	const logs = new Map(MODULES.map(([module]) => [`render::${module}::some_test`, 'ok']));
	const { data, results } = collect(logs, {
		repo: 'o/r-object', commit: '0123456789abcdef0123456789abcdef01234567', measured: '2026-12-08T12:00:00Z',
		board: board([scene('shapes', 'block'), scene('shapes', 'wedge', {
			status: 'differs', pastShare: 0.2, tiles: crowded, frames: [frame('shapes', 'wedge', 'client'), frame('shapes', 'wedge', 'r-object')],
		})]),
	});
	assert.deepEqual(data.categories.map((c) => c.id), ['scenes', 'rendering']);
	assert.deepEqual(validate(data), []);
	assert.deepEqual(validateResults(data, results), []);
	assert.equal(results.categories.scenes['Part shapes'].wedge.frames.length, 2);
});

test('without a board, r-object\'s parity data is the measured rules alone, with no results', () => {
	const logs = new Map(MODULES.map(([module]) => [`render::${module}::some_test`, 'ok']));
	const { data, results } = collect(logs, { repo: 'o/r-object', commit: '0123456789abcdef0123456789abcdef01234567' });
	assert.deepEqual(data.categories.map((c) => c.id), ['rendering']);
	assert.equal(results, null);
});

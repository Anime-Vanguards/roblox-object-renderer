// The scene board's part of the parity page (tools/board/README.md): board.json as the Scenes category of parity.json
// and its cases' results, for tools/parity-page/collect.mjs. Each scene has three results, the checks of the board's
// rule: ror draws a frame of the client's size, its share of pixels past the client's noise floor is at most the
// client's own share, and none of them is where the client repeats itself. Its frames are the page's pictures of it.

const SHARE_DIGITS = 2;
// board.py's window rule for scenes where the client varies (FIT_K, FIT_A, FIT_FAILING, FIT_MEDIAN there)
const FIT_K = 1.5;
const FIT_A = 2;
const FIT_FAILING = 0.1;
const FIT_MEDIAN = 1.2;

// A share as a percentage with two significant digits: 0.001636 is "0.16 %"
export function percent(share) {
	return share === 0 ? '0 %' : `${Number((share * 100).toPrecision(SHARE_DIGITS))} %`;
}

// The case's results: the client's three lines, and ror's in place of the ones it fails
export function caseResults(c) {
	const [w, h] = c.size ?? [c.frames?.[0]?.width, c.frames?.[0]?.height];
	const lines = [
		`Draws a ${w}x${h} frame`,
		`Pixels past the client's noise floor: at most ${percent(c.clientShare ?? 0)}, the client's own share`,
		'Pixels past the floor where the client repeats itself: none',
	];
	const differ = [];
	const fit = c.fit;
	if (fit) {
		// (a scene where the client varies, decided window by window: README.md "When the client varies")
		lines[1] = `Where the client varies, ror fits its takes at some shift as well as they fit each other: at most ${percent(FIT_FAILING)} of ${fit.windows} windows past ${FIT_K}x their fit + ${FIT_A}/255, median at most ${FIT_MEDIAN}x`;
	}
	if (c.reason) {
		differ.push([0, c.reason], [1, null], [2, null]);
	} else {
		if (fit) {
			if (fit.failing > FIT_FAILING * fit.windows || fit.median > FIT_MEDIAN) differ.push([1, `Where the client varies: ${fit.failing} of ${fit.windows} windows past their limit, median ${fit.median}x the client's own fit`]);
		} else if (c.pastShare > c.clientShare) differ.push([1, `Pixels past the client's noise floor: ${percent(c.pastShare)}, up to ${c.maxPast}/255 past it`]);
		if (c.quietPast > 0) differ.push([2, `Pixels past the floor where the client repeats itself: ${c.quietPast}`]);
	}
	if ((c.status === 'matches') !== (differ.length === 0)) {
		throw new Error(`board: ${c.group}/${c.name} is scored ${c.status}, but its checks say otherwise: run the board again`);
	}
	return { lines, differ, ...(c.frames?.length ? { frames: c.frames } : {}) };
}

// Why a scene is not scored, by its status: the reason on its row (where board.json gives none of its own), and how the
// category's line counts such scenes (README.md "Not scored")
const UNSCORED = {
	varies: ['the client\'s own takes differ too widely for pixels to decide it', 'where the client\'s own takes differ too widely for pixels to decide them'],
	unsettled: ['the client was still changing when its frames were taken', 'where the client was still changing when its frames were taken'],
	uncaptured: ['no client frames of it yet', 'with no client frames yet'],
};
const SCORED = new Set(['matches', 'differs']);

// The Scenes category and its results, from board.json. A scene the client's frames cannot decide is listed apart with
// its reason, in no bar: the share is of the scenes that are scored.
export function boardCategory(board) {
	const odd = board.cases.filter((c) => !SCORED.has(c.status) && !UNSCORED[c.status]);
	if (odd.length) throw new Error(`board: ${odd[0].group}/${odd[0].name} has status ${odd[0].status}: run the board again`);
	const groups = [];
	const results = {};
	for (const { id, title } of board.groups) {
		const path = `tools/board/groups/${id.replaceAll('-', '_')}.py`;
		const cases = board.cases.filter((c) => c.group === id);
		if (!cases.length) continue;
		const failing = [];
		const passing = [];
		const unscored = [];
		results[title] = {};
		for (const c of cases) {
			if (!SCORED.has(c.status)) {
				unscored.push({ name: c.name, path, reason: c.reason ?? UNSCORED[c.status][0] });
				continue;
			}
			const r = caseResults(c);
			results[title][c.name] = r;
			if (r.differ.length) failing.push({ name: c.name, path, match: r.lines.length - r.differ.length, total: r.lines.length });
			else passing.push({ name: c.name, path });
		}
		groups.push({ name: title, total: failing.length + passing.length, match: passing.length, failing, passing, ...(unscored.length ? { unscored } : {}) });
	}
	const differs = board.cases.filter((c) => c.status === 'differs');
	const near = differs.filter((c) => c.near).length;
	const quality = new Set(board.cases.map((c) => c.quality ?? 21));
	const apart = Object.keys(UNSCORED).map((status) => [status, board.cases.filter((c) => c.status === status).length]).filter(([, n]) => n);
	const notScored = apart.length
		? ` ${apart.reduce((n, [, k]) => n + k, 0)} scenes are not scored and are listed apart: ${apart.map(([status, n]) => `${n} ${UNSCORED[status][1]}`).join(', ')}.`
		: '';
	// (the rule tried on the client itself: how often a fresh client session passes it, the most ror could expect)
	const cc = board.clientCheck;
	const tried = cc
		? ` Tried on the client itself: its take ${cc.take}, scored against its other takes as ror is, matches ${cc.matches} of the ${cc.scored} scenes that have one (${percent(cc.matches / cc.scored)}), and ${cc.near} more of them sit near the floor.`
		: '';
	return {
		category: {
			id: 'scenes',
			name: 'Scenes',
			match: `${board.rule}${tried} Measured on ror ${board.ror.slice(0, 7)}. ${near} of the ${differs.length} scenes that differ are near the floor: under 0.1 % of their pixels past it, or none more than 3/255 past it.${notScored}`,
			roblox: `${board.client.studio}, graphics quality ${quality.size > 1 ? '21 but in the quality scenes' : [...quality][0]}`,
			groups,
		},
		results,
	};
}

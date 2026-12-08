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

// The Scenes category and its results, from board.json
export function boardCategory(board) {
	const uncaptured = board.cases.filter((c) => c.status === 'uncaptured');
	if (uncaptured.length) {
		throw new Error(`board: ${uncaptured.length} scenes have no client frames (${uncaptured.slice(0, 3).map((c) => `${c.group}/${c.name}`).join(', ')}): capture them before publishing`);
	}
	const unsettled = board.cases.filter((c) => c.status === 'unsettled');
	if (unsettled.length) {
		throw new Error(`board: in ${unsettled.length} scenes the client was still changing when captured (${unsettled.slice(0, 3).map((c) => `${c.group}/${c.name}`).join(', ')}): give them more settle frames, or frames=1 if they never stop moving`);
	}
	const varies = board.cases.filter((c) => c.status === 'varies');
	if (varies.length) {
		throw new Error(`board: in ${varies.length} scenes the client's own takes differ too widely for pixels to decide them (${varies.slice(0, 3).map((c) => `${c.group}/${c.name}`).join(', ')}): they need a comparison that allows for what the client places anew each session`);
	}
	const groups = [];
	const results = {};
	for (const { id, title } of board.groups) {
		const path = `tools/board/groups/${id.replaceAll('-', '_')}.py`;
		const cases = board.cases.filter((c) => c.group === id);
		if (!cases.length) continue;
		const failing = [];
		const passing = [];
		results[title] = {};
		for (const c of cases) {
			const r = caseResults(c);
			results[title][c.name] = r;
			if (r.differ.length) failing.push({ name: c.name, path, match: r.lines.length - r.differ.length, total: r.lines.length });
			else passing.push({ name: c.name, path });
		}
		groups.push({ name: title, total: cases.length, match: passing.length, failing, passing });
	}
	const differs = board.cases.filter((c) => c.status !== 'matches');
	const near = differs.filter((c) => c.near).length;
	const quality = new Set(board.cases.map((c) => c.quality ?? 21));
	return {
		category: {
			id: 'scenes',
			name: 'Scenes',
			match: `${board.rule} Measured on ror ${board.ror.slice(0, 7)}. ${near} of the ${differs.length} scenes that differ are near the floor: under 0.1 % of their pixels past it, or none more than 3/255 past it.`,
			roblox: `${board.client.studio}, graphics quality ${quality.size > 1 ? '21 but in the quality scenes' : [...quality][0]}`,
			groups,
		},
		results,
	};
}

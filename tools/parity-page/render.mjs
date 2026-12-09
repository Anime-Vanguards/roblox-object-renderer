// Renders one engine's parity site from its parity.json and, when its cases have them, their results (schema 1,
// README.md here). build.mjs writes the pages; each level is a page of its own: the engine's categories, a category's
// groups, a group's cases and a case's results. Every page reads without scripts. Every string that comes from data
// goes through esc().

export const SCHEMA = 1;

// The three engines, in the order of the tabs at the top of each page.
export const ENGINES = [
	{ key: 'ree', repo: 'roblox-engine-emulator', title: 'Engine emulator' },
	{ key: 'ror', repo: 'roblox-object-renderer', title: 'Object renderer' },
	{ key: 'rur', repo: 'roblox-ui-renderer', title: 'UI renderer' },
];

export function esc(value) {
	return String(value ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
}

const isCount = (n) => Number.isInteger(n) && n >= 0;
const isMap = (value) => !!value && typeof value === 'object' && !Array.isArray(value);
const own = (map, key) => (isMap(map) && Object.hasOwn(map, key) ? map[key] : undefined);

// Checks a parity.json and returns the problems found (an empty list when it is valid). build.mjs refuses to publish
// data with problems.
export function validate(data) {
	const problems = [];
	if (!data || typeof data !== 'object') return ['not an object'];
	if (data.schema !== SCHEMA) problems.push(`schema is ${data.schema}, expected ${SCHEMA}`);
	if (!ENGINES.some((e) => e.key === data.engine)) problems.push(`unknown engine ${data.engine}`);
	for (const field of ['repo', 'commit', 'measured']) if (typeof data[field] !== 'string' || !data[field]) problems.push(`missing ${field}`);
	if (!Array.isArray(data.categories)) return [...problems, 'categories is not a list'];
	const ids = new Set();
	for (const cat of data.categories) {
		const where = `category ${cat?.id}`;
		if (!cat || typeof cat.id !== 'string' || !/^[a-z0-9-]+$/.test(cat.id)) { problems.push(`bad category id ${cat?.id}`); continue; }
		if (ids.has(cat.id)) problems.push(`${where} appears twice`);
		ids.add(cat.id);
		for (const field of ['name', 'match']) if (typeof cat[field] !== 'string' || !cat[field]) problems.push(`${where}: missing ${field}`);
		if (cat.roblox !== undefined && (typeof cat.roblox !== 'string' || !cat.roblox)) problems.push(`${where}: bad roblox`);
		if (cat.how !== undefined && (!Array.isArray(cat.how) || !cat.how.length || cat.how.some((p) => typeof p !== 'string' || !p))) problems.push(`${where}: bad how`);
		if (!Array.isArray(cat.groups) || cat.groups.length === 0) { problems.push(`${where}: no groups`); continue; }
		for (const g of cat.groups) {
			if (!g || typeof g.name !== 'string') { problems.push(`${where}: a group has no name`); continue; }
			const at = `${where}, group ${g.name}`;
			if (!isCount(g.total) || !isCount(g.match) || g.match > g.total) problems.push(`${at}: bad counts ${g.match} / ${g.total}`);
			if (!Array.isArray(g.failing)) problems.push(`${at}: failing is not a list`);
			else if (g.failing.length > g.total - g.match) problems.push(`${at}: more failing cases listed than counted`);
			else for (const f of g.failing) {
				if (!f || typeof f.name !== 'string') { problems.push(`${at}: a failing case has no name`); continue; }
				// (a case made of several results or frames may give their counts, and then it is drawn as a small bar)
				if ((f.total !== undefined || f.match !== undefined) && !(isCount(f.total) && isCount(f.match) && f.match < f.total)) problems.push(`${at}: case ${f.name} has bad counts ${f.match} / ${f.total}`);
				if (f.unit !== undefined && (typeof f.unit !== 'string' || !/^[a-z ]+$/.test(f.unit))) problems.push(`${at}: case ${f.name} has a bad unit`);
				if (f.path !== undefined && typeof f.path !== 'string') problems.push(`${at}: case ${f.name} has a bad path`);
			}
			problems.push(...unscoredProblems(g.unscored, at));
			// (the matching cases' names, when the tests give them; older data has none)
			if (g.passing === undefined) continue;
			if (!Array.isArray(g.passing)) problems.push(`${at}: passing is not a list`);
			else if (g.passing.length > g.match) problems.push(`${at}: more matching cases listed than counted`);
			else for (const p of g.passing) {
				if (!p || typeof p.name !== 'string') problems.push(`${at}: a matching case has no name`);
				else if (p.path !== undefined && typeof p.path !== 'string') problems.push(`${at}: case ${p.name} has a bad path`);
			}
		}
		if (cat.coverage !== undefined) problems.push(...coverageProblems(cat.coverage, where));
	}
	return problems;
}

// A category may carry a coverage matrix (ree's physics: tools/physics/coverage-matrix.mjs): the scenes it counts, and
// cells in groups, each with a level, its scenes (indices into the scenes) and how many of them are exact. A cell may
// also name boards this page does not show that score scenes for it (`elsewhere`: { boards, scenes }, names).
const LEVELS = { 0: 'none', thin: 'thin', covered: 'covered', parked: 'parked' };

function coverageProblems(cov, where) {
	const at = `${where}, coverage`;
	if (!isMap(cov) || !Array.isArray(cov.scenes) || !Array.isArray(cov.cells) || cov.cells.length === 0 || !isMap(cov.summary)) return [`${at}: not a matrix`];
	const problems = [];
	if (!cov.scenes.every((s) => typeof s === 'string' && s)) problems.push(`${at}: a scene has no name`);
	for (const c of cov.cells) {
		if (!isMap(c) || typeof c.group !== 'string' || !c.group || typeof c.cell !== 'string' || !c.cell) { problems.push(`${at}: a cell has no group or name`); continue; }
		if (!Object.hasOwn(LEVELS, c.level)) problems.push(`${at}: cell ${c.cell} has the unknown level ${c.level}`);
		if (!Array.isArray(c.scenes) || !c.scenes.every((i) => isCount(i) && i < cov.scenes.length)) problems.push(`${at}: cell ${c.cell} lists a scene it does not have`);
		else if (!isCount(c.exact) || c.exact > c.scenes.length) problems.push(`${at}: cell ${c.cell} has bad counts ${c.exact} / ${c.scenes.length}`);
		const names = (x) => Array.isArray(x) && x.length > 0 && x.every((s) => typeof s === 'string' && s);
		if (c.elsewhere !== undefined && !(isMap(c.elsewhere) && names(c.elsewhere.boards) && names(c.elsewhere.scenes))) problems.push(`${at}: cell ${c.cell} names no board or scene elsewhere`);
	}
	const graded = cov.cells.filter((c) => c.level !== 'parked');
	const covered = graded.filter((c) => c.level === 'covered').length;
	if (cov.summary.graded !== graded.length || cov.summary.covered !== covered) problems.push(`${at}: the summary does not count its cells`);
	return problems;
}

// A result that differs may name its causes: failing cases on one of the three sites, each { site, href, label }, href
// a folder of that site (a category, a group or a case page) with an optional #case anchor on a group's page.
const CAUSE_HREF = /^[a-z0-9-]+\/(?:[a-z0-9_-]+\/){0,2}(?:#[a-z0-9_-]+)?$/;
const isCause = (c) => isMap(c) && ENGINES.some((e) => e.key === c.site) && typeof c.href === 'string' && CAUSE_HREF.test(c.href) && typeof c.label === 'string' && c.label !== '';

// Checks a results file against the parity.json it goes with and returns the problems found. Each case's results are
// its lines in order (`lines`) and the ones that differ from Roblox's (`differ`: [index, the engine's line or null],
// and a third item, the causes, when they are known), and they must add up to the case's counts in the data.
export function validateResults(data, results) {
	const problems = [];
	if (!isMap(results)) return ['results: not an object'];
	if (results.schema !== SCHEMA) problems.push(`results: schema is ${results.schema}, expected ${SCHEMA}`);
	if (results.engine !== data.engine) problems.push(`results: engine is ${results.engine}, the data's ${data.engine}`);
	if (results.commit !== data.commit) problems.push(`results: measured at ${results.commit}, the data at ${data.commit}`);
	if (!isMap(results.categories)) return [...problems, 'results: categories is not an object'];
	for (const [id, groups] of Object.entries(results.categories)) {
		const cat = data.categories.find((c) => c.id === id);
		if (!cat || !isMap(groups)) { problems.push(`results: no category ${id}`); continue; }
		for (const [name, cases] of Object.entries(groups)) {
			const g = cat.groups.find((x) => x.name === name);
			if (!g || !isMap(cases)) { problems.push(`results: no group ${name} in ${id}`); continue; }
			for (const [caseName, r] of Object.entries(cases)) {
				const where = `results for ${id} / ${name} / ${caseName}`;
				const failing = g.failing.filter((f) => f.name === caseName);
				const found = failing.length + (g.passing ?? []).filter((p) => p.name === caseName).length;
				if (found !== 1) { problems.push(`${where}: ${found ? 'two cases have that name' : 'no such case'}`); continue; }
				if (!isMap(r) || !Array.isArray(r.lines) || !r.lines.every((line) => typeof line === 'string')) { problems.push(`${where}: lines is not a list of lines`); continue; }
				problems.push(...frameProblems(r.frames, where));
				let last = -1;
				const ok = Array.isArray(r.differ) && r.differ.every((d) => {
					const fine = Array.isArray(d) && (d.length === 2 || d.length === 3) && Number.isInteger(d[0]) && d[0] > last && d[0] < r.lines.length && (d[1] === null || typeof d[1] === 'string');
					if (fine) last = d[0];
					return fine;
				});
				if (!ok) { problems.push(`${where}: bad differing results`); continue; }
				if (!r.differ.every((d) => d.length === 2 || (Array.isArray(d[2]) && d[2].length > 0 && d[2].every(isCause)))) { problems.push(`${where}: bad causes`); continue; }
				const match = r.lines.length - r.differ.length;
				if (failing.length && !Number.isInteger(failing[0].total)) problems.push(`${where}: the case has results but no counts`);
				else if (failing.length && (failing[0].total !== r.lines.length || failing[0].match !== match)) problems.push(`${where}: ${match} / ${r.lines.length} results, but the case counts ${failing[0].match} / ${failing[0].total}`);
				if (!failing.length && r.differ.length) problems.push(`${where}: a matching case has differing results`);
			}
		}
	}
	return problems;
}

// A case's results may carry frames: pictures of what it compares (the Roblox client's frame, the engine's, their
// difference), each a file under the site's frames/ folder that build.mjs --frames copies in, with its pixel size and
// a caption. A frame's path is plain folders and a file name, so it cannot leave that folder.
const FRAME_SRC = /^(?:[A-Za-z0-9][A-Za-z0-9_.-]*\/)*[A-Za-z0-9][A-Za-z0-9_.-]*\.(?:webp|png|jpg)$/;

export function frameProblems(frames, where) {
	if (frames === undefined) return [];
	if (!Array.isArray(frames) || frames.length === 0) return [`${where}: frames is not a list of frames`];
	const problems = [];
	for (const f of frames) {
		if (!isMap(f) || typeof f.src !== 'string' || !FRAME_SRC.test(f.src)) { problems.push(`${where}: a frame has a bad src ${f?.src}`); continue; }
		if (!Number.isInteger(f.width) || !Number.isInteger(f.height) || f.width < 1 || f.height < 1) problems.push(`${where}: frame ${f.src} has a bad size`);
		if (typeof f.caption !== 'string' || !f.caption) problems.push(`${where}: frame ${f.src} has no caption`);
	}
	return problems;
}

// Every frame the results show, by src
export function resultFrames(results) {
	const out = new Set();
	for (const groups of Object.values(results?.categories ?? {})) {
		for (const cases of Object.values(groups ?? {})) {
			for (const r of Object.values(cases ?? {})) for (const f of r?.frames ?? []) out.add(f.src);
		}
	}
	return [...out];
}

// A group may list cases it does not score, each with the reason (a scene whose Roblox frames could not decide it, say):
// they are counted apart, in no bar, and listed on the group's page below the scored ones.
function unscoredProblems(unscored, at) {
	if (unscored === undefined) return [];
	if (!Array.isArray(unscored) || unscored.length === 0) return [`${at}: unscored is not a list of cases`];
	const problems = [];
	for (const u of unscored) {
		if (!u || typeof u.name !== 'string' || !u.name) problems.push(`${at}: a case not scored has no name`);
		else if (typeof u.reason !== 'string' || !u.reason) problems.push(`${at}: case ${u.name} is not scored and gives no reason`);
		else if (u.path !== undefined && typeof u.path !== 'string') problems.push(`${at}: case ${u.name} has a bad path`);
	}
	return problems;
}

export function totals(cat) {
	let match = 0, total = 0;
	for (const g of cat.groups) { match += g.match; total += g.total; }
	return { match, total };
}

// How many cases a category or a group lists as not scored
export function unscored(item) {
	return item.groups ? item.groups.reduce((n, g) => n + unscored(g), 0) : (item.unscored?.length ?? 0);
}

// A row of something that scores nothing, only cases it does not score, says so in place of a 0% bar
const scoredRow = (item, n) => (item.total === 0 && n > 0 ? { ...item, total: undefined, note: `${count(n)} not scored` } : item);

// The line below a list that counts what the list's bars leave out
const notScored = (n, what = '') => (n > 0 ? `<p class="more">${what}${count(n)} more not scored</p>` : '');

// One decimal, rounded down, so a category that misses even one case never reads 100%.
export function percent(match, total) {
	if (total === 0 || match === 0) return '0%';
	if (match === total) return '100%';
	const tenths = Math.floor((match * 1000) / total);
	return `${Math.floor(tenths / 10)}.${tenths % 10}%`;
}

const count = (n) => n.toLocaleString('en-US');
const day = (iso) => String(iso).slice(0, 10);
const shortSha = (sha) => String(sha).slice(0, 7);

// How close a bar is to Roblox, which picks its color on the page and in the README picture: every case matches
// (good), 90% or more (warning), 50% or more (serious), less (critical). The figures beside each bar say the same in
// text. The four steps are the same in light and dark, and page.css repeats them.
export function standing(match, total) {
	if (total > 0 && match === total) return 'good';
	const share = total === 0 ? 0 : match / total;
	return share >= 0.9 ? 'warning' : share >= 0.5 ? 'serious' : 'critical';
}

export const STANDING_COLORS = { good: '#0aac23', warning: '#fbc531', serious: '#f07a2a', critical: '#c42b2b' };

// A name's folder in the site's URLs: lower case, runs of anything but letters, digits and _ as one -.
export function slug(name) {
	return String(name).toLowerCase().replace(/[^a-z0-9_]+/g, '-').replace(/^-+|-+$/g, '') || 'x';
}

// Folders for sibling names, in order, unique among themselves (a second "a b" and "a-b" gets "a-b-2"). A group's
// cases take theirs in its order, the failing ones first, and each is its row's anchor on the group's page.
export function slugs(names) {
	const used = new Set();
	return names.map((name) => {
		const base = slug(name);
		let s = base;
		for (let k = 2; used.has(s); k++) s = `${base}-${k}`;
		used.add(s);
		return s;
	});
}

// A name may break after _ and /, so a long one wraps at its parts, never a letter per line.
const name = (text) => esc(text).replace(/([_/])/g, '$1<wbr>');

// (a bar with any match shows at least a sliver, so a share under 1% never reads as a speck)
function meter(match, total) {
	const width = total === 0 ? 0 : (match / total) * 100;
	const fill = match > 0 ? `<span style="width:${width.toFixed(2)}%"></span>` : '';
	return `<span class="bar ${standing(match, total)}" aria-hidden="true">${fill}</span>`;
}

const tally = (match, total) => `${count(match)} / ${count(total)}`;

// The one row of every level: a name, a bar in its standing's color, the share and N / M. A row with a page below it
// is a link to that page. A failing case without counts has its one-word note in place of the bar, or a red square; a
// matching case without counts (`whole`) has a full green bar and 100%, with no N / M.
function row({ label, match, total, href, note, whole, plain, tag = 'span' }) {
	const head = `<${tag} class="name">${label}</${tag}>`;
	const figures = plain ? ''
		: Number.isInteger(total)
		? `${meter(match, total)}<span class="share">${percent(match, total)}</span><span class="count">${tally(match, total)}</span>`
		: whole ? `${meter(1, 1)}<span class="share">100%</span><span class="count"></span>`
		: note ? `<span class="note">${esc(note)}</span>` : '<span class="differs" role="img" aria-label="differs"></span>';
	return href ? `<a class="row" href="${esc(href)}">${head}${figures}</a>` : `<div class="row">${head}${figures}</div>`;
}

// The width of a list's N / M column: its longest N / M, so the bars line up down the list.
function countWidth(items) {
	const longest = Math.max(0, ...items.filter((i) => Number.isInteger(i.total)).map((i) => tally(i.match, i.total).length));
	return longest ? ` style="--count:${longest}ch"` : '';
}

const anchor = (item) => (item.anchor ? ` id="${esc(item.anchor)}"` : '');

function list(items, cls, width = countWidth(items)) {
	return `<ul class="${cls}"${width}>${items.map((i) => `<li${anchor(i)}>${row(i)}</li>`).join('')}</ul>`;
}

// A list's rows with the ones that match in full moved below the rest, each part in its own order, so what still
// differs leads and what matches is still there, in green.
const met = (i) => i.total > 0 && i.match === i.total;
const metLast = (items) => [...items.filter((i) => !met(i)), ...items.filter(met)];

function source(data, item) {
	if (!item.path) return '';
	const line = Number.isInteger(item.line) ? `#L${item.line}` : '';
	const href = `https://github.com/${data.repo}/blob/${data.commit}/${item.path.split('/').map(encodeURIComponent).join('/')}${line}`;
	return `<p class="source"><a href="${esc(href)}">${esc(item.path)}</a></p>`;
}

// Roblox's line and the engine's, each with the words where they differ marked: the words (a number is one word) and
// the runs between them that a longest common subsequence of the two lines leaves out. Two lines with no word in
// common, or too long to compare, are left unmarked.
export function marked(roblox, engine) {
	if (engine === null) return [esc(roblox), ''];
	const split = (line) => line.match(/[\p{L}\p{N}_.-]+|[^\p{L}\p{N}_.-]+/gu) ?? [];
	const a = split(roblox), b = split(engine);
	const n = a.length, m = b.length;
	if ((n + 1) * (m + 1) > 4e6) return [esc(roblox), esc(engine)];
	// (table[i * (m + 1) + j]: the longest common subsequence of a[i..] and b[j..])
	const table = new Int32Array((n + 1) * (m + 1));
	for (let i = n - 1; i >= 0; i--) {
		for (let j = m - 1; j >= 0; j--) {
			table[i * (m + 1) + j] = a[i] === b[j] ? table[(i + 1) * (m + 1) + j + 1] + 1 : Math.max(table[(i + 1) * (m + 1) + j], table[i * (m + 1) + j + 1]);
		}
	}
	const keepA = new Array(n).fill(false), keepB = new Array(m).fill(false);
	for (let i = 0, j = 0; i < n && j < m;) {
		if (a[i] === b[j]) { keepA[i++] = true; keepB[j++] = true; } else if (table[(i + 1) * (m + 1) + j] >= table[i * (m + 1) + j + 1]) i++; else j++;
	}
	const word = (token) => /[\p{L}\p{N}]/u.test(token);
	if (!a.some((t, i) => keepA[i] && word(t))) return [esc(roblox), esc(engine)];
	const render = (tokens, keep) => {
		let out = '', open = false;
		for (const [i, token] of tokens.entries()) {
			// (a space between two marked words is marked with them)
			const kept = keep[i] && !(/^\s+$/.test(token) && i > 0 && i < tokens.length - 1 && !keep[i - 1] && !keep[i + 1]);
			if (!kept && !open) { out += '<mark>'; open = true; }
			if (kept && open) { out += '</mark>'; open = false; }
			out += esc(token);
		}
		return open ? `${out}</mark>` : out;
	};
	return [render(a, keepA), render(b, keepB)];
}

// A cause's link from a page `depth` levels below its site: within this site, or across to a sibling's.
function causeHref(data, cause, depth) {
	const root = '../'.repeat(depth);
	return cause.site === data.engine ? `${root}${cause.href}` : `${root}../${ENGINES.find((e) => e.key === cause.site).repo}/${cause.href}`;
}

// A case's results: a square per result in order, green where it matches and red where it differs (each square's
// title is the line, and a red one links to its row), then Roblox's line beside the engine's for each that differs,
// and under it the failing cases elsewhere that cause it, when they are known.
function resultsBody(data, item, r, depth) {
	const differ = new Map(r.differ);
	const squares = r.lines.map((line, i) => differ.has(i)
		? `<a href="#r${i + 1}" title="${esc(line)}" tabindex="-1"></a>`
		: `<i title="${esc(line)}"></i>`).join('');
	const grid = `<div class="results" aria-hidden="true">${squares}</div>`;
	const rows = r.differ.map(([i, line, causes]) => {
		const [left, right] = marked(r.lines[i], line);
		const links = (causes ?? []).map((c) => `<a href="${esc(causeHref(data, c, depth))}">${esc(c.label)}</a>`).join(', ');
		const cause = links ? `<tr class="cause"><td colspan="2">${causes.length > 1 ? 'Causes' : 'Cause'}: ${links}</td></tr>` : '';
		return `<tr id="r${i + 1}"><td data-side="Roblox">${left}</td><td data-side="${esc(data.engine)}">${right}</td></tr>${cause}`;
	}).join('');
	const pairs = rows ? `<table class="pairs"><thead><tr><th>Roblox</th><th>${esc(data.engine)}</th></tr></thead><tbody>${rows}</tbody></table>` : '';
	// (its frames at their own pixel size, narrower only where the page is, each named above it)
	const frames = r.frames ? `<div class="frames">${r.frames.map((f) => `<figure><figcaption aria-hidden="true">${esc(f.caption)}</figcaption><img src="${esc(`${'../'.repeat(depth)}frames/${f.src}`)}" width="${f.width}" height="${f.height}" alt="${esc(f.caption)}" loading="lazy" decoding="async"></figure>`).join('')}</div>` : '';
	return `${grid}${pairs}${frames}${source(data, item)}`;
}

// A group's cases: the ones that differ first, worst share first, then the matching ones in their own order, each a
// row with a full green bar, and last one green row for the matching cases the tests do not name. Both lists share
// one N / M width, so their bars line up. Below them, the cases the group does not score, each with its reason.
function casesBody(g, kids, apart = []) {
	const share = (k) => (Number.isInteger(k.total) ? k.match / k.total : 0);
	const failing = kids.filter((k) => !k.passing).sort((a, b) => share(a) - share(b));
	const passing = kids.filter((k) => k.passing).map((k) => (Number.isInteger(k.total) ? k : { ...k, whole: true }));
	const unlisted = g.total - g.match - failing.length;
	const unnamed = g.match - passing.length;
	if (unnamed > 0) passing.push({ label: `${passing.length ? `${count(unnamed)} more` : count(unnamed)} ${unnamed === 1 ? 'matches' : 'match'}, not listed by name`, match: unnamed, total: unnamed });
	const width = countWidth([...failing, ...passing]);
	const more = unlisted > 0 ? `<p class="more">${count(unlisted)} more not listed</p>` : '';
	const differ = failing.length ? list(failing, 'cases', width) : '';
	const matching = passing.length ? list(passing, 'cases matching', width) : '';
	const unscoredList = apart.length ? `<p class="more">${count(apart.length)} not scored</p>${list(apart, 'cases unscored', '')}` : '';
	return `${differ}${more}${matching}${unscoredList}`;
}

// A coverage matrix's row on its category's page: its graded cells (all but the parked ones) and how many are covered.
function coverageCrumb(cat, dir) {
	const graded = cat.coverage.cells.filter((c) => c.level !== 'parked');
	return { label: 'Coverage', match: graded.filter((c) => c.level === 'covered').length, total: graded.length, href: `${dir}/`, dir };
}

const levelWord = (c) => `<span class="level ${LEVELS[c.level]}">${LEVELS[c.level]}</span>`;

// The coverage page: exact and parked counts, then each group's row (its graded cells, how many covered) and its cells,
// each with its level word and exact / scenes, linking to the cell's page. A cell's page lists its scenes, each linking
// to its file (the matrix's scenePath with the scene's name in place of %s). A cell with no scenes here that another
// board scores says "elsewhere" in place of its counts, and its page names that board and lists those scenes.
function coveragePages(data, cat, catCrumb, cov, page) {
	const m = cat.coverage;
	const graded = m.cells.filter((c) => c.level !== 'parked');
	const parked = m.cells.length - graded.length;
	const why = Array.isArray(m.summary.parkedFor) && m.summary.parkedFor.length ? ` (${m.summary.parkedFor.map(esc).join(', ')})` : '';
	const rule = `<p class="rule">Exact ${count(graded.filter((c) => c.exact > 0).length)}${parked ? ` · parked ${count(parked)}${why}` : ''}</p>`;
	const cellSlugs = slugs(m.cells.map((c) => c.cell));
	const cells = m.cells.map((c, k) => ({ c, dir: cellSlugs[k], match: c.exact, total: c.scenes.length }));
	const groups = [...new Set(m.cells.map((c) => c.group))].map((group) => {
		const own = cells.filter((x) => x.c.group === group);
		const counted = own.filter((x) => x.c.level !== 'parked');
		return { group, own, match: counted.filter((x) => x.c.level === 'covered').length, total: counted.length };
	});
	// (the counts column fits "elsewhere" when a cell says it)
	const fit = countWidth([cov, ...cells, ...groups]);
	const width = cells.some((x) => !x.total && x.c.elsewhere) && Number(/(\d+)ch/.exec(fit)?.[1] ?? 0) < 9 ? ' style="--count:9ch"' : fit;
	const cellRow = ({ c, dir, match, total }) => {
		const counts = total || !c.elsewhere ? tally(match, total) : 'elsewhere';
		const inner = `<span class="name">${name(c.cell)}</span>${levelWord(c)}<span class="count">${counts}</span>`;
		return total || c.elsewhere ? `<a class="row" href="${esc(dir)}/">${inner}</a>` : `<div class="row">${inner}</div>`;
	};
	const sections = groups.map((g) => `<section>${row({ label: esc(g.group), match: g.match, total: g.total, tag: 'h2' })}<ul class="cells">${g.own.map((x) => `<li>${cellRow(x)}</li>`).join('')}</ul></section>`).join('');
	const head = '<div class="row cells-head"><span class="name">Cell</span><span>Level</span><span class="count">Exact / scenes</span></div>';
	const dir = `${cat.id}/${cov.dir}/`;
	page(dir, [catCrumb, cov], `${rule}<div class="matrix"${width}>${head}${sections}</div>`, width);
	const file = (scene) => (typeof m.scenePath === 'string' ? m.scenePath.replace('%s', scene) : null);
	const sceneList = (scenes) => `<ul class="names">${scenes.map((scene) => {
		const path = file(scene);
		const href = path ? `https://github.com/${data.repo}/blob/${data.commit}/${path.split('/').map(encodeURIComponent).join('/')}` : null;
		return `<li>${href ? `<a href="${esc(href)}">${name(scene)}</a>` : name(scene)}</li>`;
	}).join('')}</ul>`;
	for (const x of cells.filter((x) => x.total || x.c.elsewhere)) {
		const here = x.total ? sceneList(x.c.scenes.map((i) => m.scenes[i])) : '';
		const away = x.c.elsewhere ? `<p class="rule">Scored on the ${x.c.elsewhere.boards.map(esc).join(', ')} board${x.c.elsewhere.boards.length > 1 ? 's' : ''}, not on this page yet</p>${sceneList(x.c.elsewhere.scenes)}` : '';
		page(`${dir}${x.dir}/`, [catCrumb, cov, { label: x.c.cell, match: x.match, total: x.total }], `<p class="rule">${levelWord(x.c)}</p>${here}${away}`);
	}
}

// Every page of the site: [{ dir, html }], dir '' for the engine's page, then '<category>/', '<category>/<group>/' and
// '<category>/<group>/<case>/' for each case that has results, and for a category with a coverage matrix
// '<category>/coverage/' and '<category>/coverage/<cell>/' for each cell with scenes.
export function renderSite(data, results = null) {
	const engine = ENGINES.find((e) => e.key === data.engine);
	const pages = [];
	const page = (dir, crumbs, body, width) => pages.push({ dir, html: shell(data, engine, crumbs, body, width) });

	const catKids = data.categories.map((cat) => scoredRow({ cat, label: esc(cat.name), href: `${cat.id}/`, ...totals(cat) }, unscored(cat)));
	const apart = data.categories.map((cat) => notScored(unscored(cat), `${esc(cat.name)}: `)).join('');
	page('', [], catKids.length ? `${list(metLast(catKids), 'rows')}${apart}` : '<p>Nothing scored yet.</p>');

	for (const { cat } of catKids) {
		const groupSlugs = slugs(cat.groups.map((g) => g.name));
		const groupKids = cat.groups.map((g, i) => scoredRow({ g, label: esc(g.name), href: `${groupSlugs[i]}/`, match: g.match, total: g.total }, unscored(g)));
		const catCrumb = scoredRow({ label: cat.name, ...totals(cat) }, unscored(cat));
		// (a coverage matrix is its own page beside the groups', its folder unique among theirs)
		const cov = cat.coverage ? coverageCrumb(cat, slugs([...cat.groups.map((g) => g.name), 'Coverage']).at(-1)) : null;
		// (the category's own row and its groups' share one N / M width, so all their bars line up)
		const width = countWidth([catCrumb, ...groupKids, ...(cov ? [cov] : [])]);
		// (how it is measured, when the category says: a page of its own beside the groups', its folder unique among
		// theirs and the coverage matrix's)
		const howDir = cat.how ? slugs([...cat.groups.map((g) => g.name), 'Coverage', 'How']).at(-1) : null;
		const rule = `${esc(cat.match)}${cat.roblox ? ` ${esc(cat.roblox)}.` : ''}${howDir ? ` <a href="${howDir}/">How it's measured</a>` : ''}`;
		page(`${cat.id}/`, [catCrumb], `<p class="rule">${rule}</p>${list(metLast(groupKids), 'rows', width)}${notScored(unscored(cat))}${cov ? list([cov], 'rows coverage', width) : ''}`, width);
		if (cov) coveragePages(data, cat, catCrumb, cov, page);
		if (howDir) page(`${cat.id}/${howDir}/`, [catCrumb, { label: "How it's measured", plain: true }], cat.how.map((p) => `<p>${esc(p)}</p>`).join(''));

		for (const [i, { g }] of groupKids.entries()) {
			const groupDir = `${cat.id}/${groupSlugs[i]}/`;
			const groupCrumb = scoredRow({ label: g.name, match: g.match, total: g.total }, unscored(g));
			const cases = [...g.failing.map((f) => ({ ...f, passing: false })), ...(g.passing ?? []).map((p) => ({ ...p, passing: true }))];
			// (the cases not scored take their folder names after the scored ones, so those keep theirs)
			const caseSlugs = slugs([...cases, ...(g.unscored ?? [])].map((c) => c.name));
			const kids = cases.map((c, k) => {
				const r = own(own(own(results?.categories, cat.id), g.name), c.name);
				const counts = r ? { match: r.lines.length - r.differ.length, total: r.lines.length } : { match: c.match, total: c.total };
				return { ...c, ...counts, r, label: name(c.name), href: r ? `${caseSlugs[k]}/` : undefined, anchor: caseSlugs[k] };
			});
			const apartKids = (g.unscored ?? []).map((u, k) => ({ label: name(u.name), note: u.reason, anchor: caseSlugs[cases.length + k] }));
			page(groupDir, [catCrumb, groupCrumb], casesBody(g, kids, apartKids));

			for (const kid of kids.filter((k) => k.r)) {
				page(`${groupDir}${kid.href}`, [catCrumb, groupCrumb, { label: kid.name, match: kid.match, total: kid.total }], resultsBody(data, kid, kid.r, 3));
			}
		}
	}
	return pages;
}

// A page: the tabs to the three engines' sites, the breadcrumb (each crumb a link but the last), the current item's
// own row, then its body. crumbs are the levels below the engine, each { label, match, total }.
function shell(data, engine, crumbs, body, width) {
	const depth = crumbs.length;
	const up = (n) => '../'.repeat(n) || './';
	const tabs = ENGINES.map((e) => e.key === engine.key
		? `<a href="${up(depth)}" aria-current="page">${esc(e.key)}</a>`
		: `<a href="${'../'.repeat(depth)}../${esc(e.repo)}/">${esc(e.key)}</a>`).join('');
	const trail = [{ label: engine.key }, ...crumbs];
	const crumbItems = trail.map((c, k) => (k === depth
		? `<li aria-current="page">${name(c.label)}</li>`
		: `<li><a href="${up(depth - k)}">${name(c.label)}</a></li>`)).join('');
	const current = crumbs.at(-1);
	const ownRow = current ? row({ label: name(current.label), match: current.match, total: current.total, note: current.note, plain: current.plain, tag: 'h1' }) : '';
	const site = depth ? `<a class="site" href="${up(depth)}">Parity with Roblox</a>` : '<h1 class="site">Parity with Roblox</h1>';
	const title = [...trail].reverse().map((c) => c.label).join(' · ');
	const repoHref = `https://github.com/${data.repo}`;
	const version = data.version ? ` v${esc(data.version)}` : '';
	return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(title)}: parity with Roblox</title>
<meta name="description" content="Share of ${esc(engine.key)}'s CI checks that match Roblox.">
<link rel="stylesheet" href="${up(depth)}page.css">
<script type="module" src="${up(depth)}page.js"></script>
</head>
<body>
<header>${site}<nav class="tabs" aria-label="Engines">${tabs}</nav></header>
<main>
<nav class="crumbs" aria-label="Breadcrumb"><ol>${crumbItems}</ol></nav>
${current ? `<div class="own"${width ?? countWidth([current])}>${ownRow}</div>\n` : ''}${body}
</main>
<footer><a href="${esc(repoHref)}">${esc(engine.repo)}</a>${version} · <a href="${esc(`${repoHref}/commit/${data.commit}`)}">${esc(shortSha(data.commit))}</a> · ${esc(day(data.measured))}</footer>
</body>
</html>
`;
}

// The picture a README embeds (build.mjs writes summary.svg and summary-dark.svg): this engine's categories as the
// page's bars, each with its name and figures above it. The bars wear their standing's color, as on the page; the
// text takes GitHub's own light and dark inks, as the picture sits on a GitHub page.
const SUMMARY_THEMES = {
	light: { ink: '#1f2328', muted: '#59636e', track: '#e4e7eb' },
	dark: { ink: '#e6edf3', muted: '#9198a1', track: '#30363d' },
};

export function renderSummarySvg(data, theme = 'light') {
	const c = SUMMARY_THEMES[theme];
	if (!c) throw new Error(`renderSummarySvg: no theme ${theme}`);
	const width = 640, top = 40, row = 52, barTop = 26, barHeight = 10;
	const cats = data.categories.map((cat) => ({ name: cat.name, ...totals(cat) }));
	const rows = Math.max(cats.length, 1);
	const height = top + (rows - 1) * row + barTop + barHeight + 2;
	const when = `${data.version ? `v${data.version}, ` : ''}${day(data.measured)}`;
	const label = cats.length
		? cats.map((t) => `${t.name} ${percent(t.match, t.total)} (${count(t.match)} / ${count(t.total)})`).join(', ')
		: 'nothing scored yet';
	const body = cats.length ? cats.map((t, i) => {
		const y = top + i * row;
		const w = t.total === 0 ? 0 : (t.match / t.total) * width;
		const fill = w > 0 ? `<rect x="0" y="${y + barTop}" width="${w.toFixed(2)}" height="${barHeight}" rx="4" fill="${STANDING_COLORS[standing(t.match, t.total)]}"/>` : '';
		return `<text x="0" y="${y + 16}">${esc(t.name)}</text>`
			+ `<text x="${width}" y="${y + 16}" text-anchor="end" class="f"><tspan class="b">${percent(t.match, t.total)}</tspan>  ${count(t.match)} / ${count(t.total)}</text>`
			+ `<rect x="0" y="${y + barTop}" width="${width}" height="${barHeight}" rx="4" fill="${c.track}"/>${fill}`;
	}).join('\n') : `<text x="0" y="${top + 16}" class="m">Nothing scored yet.</text>`;
	return `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" role="img" aria-labelledby="title">
<title id="title">Parity with Roblox: ${esc(label)}</title>
<style>text{font-family:system-ui,-apple-system,"Segoe UI",Roboto,"Helvetica Neue",Arial,sans-serif;font-size:14px;fill:${c.ink}}.t{font-size:16px;font-weight:700}.m{fill:${c.muted}}.b{font-weight:700}.f{font-variant-numeric:tabular-nums;white-space:pre}</style>
<text x="0" y="18" class="t">Parity with Roblox</text>
<text x="${width}" y="18" text-anchor="end" class="m">${esc(when)}</text>
${body}
</svg>
`;
}

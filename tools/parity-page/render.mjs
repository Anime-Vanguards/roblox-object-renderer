// Renders a parity page from parity.json files (schema 1, README.md here). The same module runs in Node, where
// build.mjs writes the static page CI publishes, and in the browser, where page.js redraws a sibling engine's
// section when its published data is newer than the copy the page was built with. Every string that comes from
// data goes through esc().

export const SCHEMA = 1;

// The three engines, in the order their sections follow the page's own engine.
export const ENGINES = [
	{ key: 'ree', repo: 'roblox-engine-emulator', title: 'Engine emulator' },
	{ key: 'ror', repo: 'roblox-object-renderer', title: 'Object renderer' },
	{ key: 'rur', repo: 'roblox-ui-renderer', title: 'UI renderer' },
];

export function esc(value) {
	return String(value ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
}

// Checks a parity.json and returns the problems found (an empty list when it is valid). build.mjs refuses to
// publish data with problems; the browser ignores sibling data with problems.
export function validate(data) {
	const problems = [];
	const isCount = (n) => Number.isInteger(n) && n >= 0;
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
		for (const field of ['name', 'match', 'roblox']) if (typeof cat[field] !== 'string' || !cat[field]) problems.push(`${where}: missing ${field}`);
		if (!Array.isArray(cat.groups) || cat.groups.length === 0) { problems.push(`${where}: no groups`); continue; }
		for (const g of cat.groups) {
			if (!g || typeof g.name !== 'string') { problems.push(`${where}: a group has no name`); continue; }
			if (!isCount(g.total) || !isCount(g.match) || g.match > g.total) problems.push(`${where}, group ${g.name}: bad counts ${g.match} / ${g.total}`);
			if (!Array.isArray(g.failing)) problems.push(`${where}, group ${g.name}: failing is not a list`);
			else if (g.failing.length > g.total - g.match) problems.push(`${where}, group ${g.name}: more failing cases listed than counted`);
			else for (const f of g.failing) if (!f || typeof f.name !== 'string') problems.push(`${where}, group ${g.name}: a failing case has no name`);
		}
	}
	return problems;
}

export function totals(cat) {
	let match = 0, total = 0;
	for (const g of cat.groups) { match += g.match; total += g.total; }
	return { match, total };
}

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

function meter(match, total) {
	const width = total === 0 ? 0 : (match / total) * 100;
	return `<span class="bar ${standing(match, total)}" aria-hidden="true"><span style="width:${width.toFixed(2)}%"></span></span>`;
}

function figure(match, total) {
	return `<span class="figure"><b>${percent(match, total)}</b> <span>${count(match)} / ${count(total)}</span></span>`;
}

function caseLink(data, failing) {
	if (!failing.path) return esc(failing.name);
	const line = Number.isInteger(failing.line) ? `#L${failing.line}` : '';
	const href = `https://github.com/${data.repo}/blob/${data.commit}/${failing.path.split('/').map(encodeURIComponent).join('/')}${line}`;
	return `<a href="${esc(href)}">${esc(failing.name)}</a>`;
}

function groupRow(data, g) {
	const head = `<span class="name">${esc(g.name)}</span>${meter(g.match, g.total)}${figure(g.match, g.total)}`;
	const missing = g.total - g.match;
	if (missing === 0) return `<li><div class="row">${head}</div></li>`;
	const items = g.failing.map((f) => `<li>${caseLink(data, f)}${f.note ? ` <span class="note">${esc(f.note)}</span>` : ''}</li>`).join('');
	const unlisted = missing - g.failing.length;
	const more = unlisted > 0 ? `<li>${count(unlisted)} more not listed</li>` : '';
	return `<li><details><summary class="row">${head}</summary><ul class="cases">${items}${more}</ul></details></li>`;
}

// A small line of the category's percentage at each release in history.json, the current measurement last.
// Hover and keyboard focus on a point give its release, date and figures (page.js); the same figures are in the
// table beside it for readers without a pointer.
function trend(cat, entries) {
	const points = [];
	for (const e of entries) {
		const t = e.categories?.[cat.id];
		if (t && t.total > 0) points.push({ label: e.version ? `v${e.version}` : 'main', date: day(e.measured), match: t.match, total: t.total });
	}
	if (points.length < 2) return '';
	// (a fixed 0 to 100% scale, so where the line sits is where the category stands)
	const w = 480, h = 150, left = 48, right = 64, top = 10, bottom = 30;
	const values = points.map((p) => p.match / p.total);
	const x = (i) => left + (i * (w - left - right)) / (points.length - 1);
	const y = (v) => top + (1 - v) * (h - top - bottom);
	const path = values.map((v, i) => `${i ? 'L' : 'M'}${x(i).toFixed(1)} ${y(v).toFixed(1)}`).join(' ');
	const grid = [0, 0.5, 1].map((v) => `<line class="grid" x1="${left}" x2="${w - right}" y1="${y(v)}" y2="${y(v)}"></line><text class="axis" x="${left - 8}" y="${y(v) + 5}" text-anchor="end">${v * 100}%</text>`).join('');
	const last = points.length - 1;
	const ends = `<text class="axis" x="${x(0)}" y="${h - 6}" text-anchor="start">${esc(points[0].label)}</text>`
		+ `<text class="axis" x="${x(last)}" y="${h - 6}" text-anchor="end">${esc(points[last].label)}</text>`
		+ `<text class="now" x="${x(last) + 10}" y="${y(values[last]) + 5}">${percent(points[last].match, points[last].total)}</text>`;
	const dots = points.map((p, i) => {
		const text = `${p.label}, ${p.date}: ${percent(p.match, p.total)}, ${count(p.match)} / ${count(p.total)}`;
		return `<g class="pt" tabindex="0" data-tip="${esc(text)}"><circle class="hit" cx="${x(i).toFixed(1)}" cy="${y(values[i]).toFixed(1)}" r="12"></circle><circle class="dot" cx="${x(i).toFixed(1)}" cy="${y(values[i]).toFixed(1)}" r="4"></circle><title>${esc(text)}</title></g>`;
	}).join('');
	const rows = points.map((p) => `<tr><td>${esc(p.label)}</td><td>${esc(p.date)}</td><td>${percent(p.match, p.total)}</td><td>${count(p.match)} / ${count(p.total)}</td></tr>`).join('');
	return `<div class="trend"><h4>At each release</h4><svg viewBox="0 0 ${w} ${h}" width="${w}" height="${h}" role="img" aria-label="${esc(cat.name)} at each release">${grid}<path d="${path}"></path>${ends}${dots}</svg>`
		+ `<table><thead><tr><th>Release</th><th>Measured</th><th>Match</th><th>Cases</th></tr></thead><tbody>${rows}</tbody></table></div>`;
}

function categoryItem(data, cat, history) {
	const { match, total } = totals(cat);
	const groups = cat.groups.map((g) => groupRow(data, g)).join('');
	const entries = [...(history?.entries ?? [])];
	const last = entries[entries.length - 1];
	if (!last || last.commit !== data.commit) entries.push({ version: null, commit: data.commit, measured: data.measured, categories: { [cat.id]: { match, total } } });
	return `<li class="category" id="${esc(data.engine)}-${esc(cat.id)}"><details><summary class="row"><span class="name">${esc(cat.name)}</span>${meter(match, total)}${figure(match, total)}</summary>`
		+ `<div class="panel"><p>${esc(cat.match)} ${esc(cat.roblox)}.</p>`
		+ `${trend(cat, entries)}<ul class="groups">${groups}</ul></div></details></li>`;
}

// One engine's section. data may be null when its page has not been published yet.
export function renderEngine(engine, data, history) {
	const pageHref = `../${engine.repo}/`;
	const head = `<h2>${esc(engine.key)}: ${esc(engine.title)}</h2>`;
	if (!data) return `${head}<p>Not published yet: <a href="${esc(pageHref)}">${esc(engine.repo)}</a></p>`;
	const version = data.version ? `v${esc(data.version)} ` : '';
	const repoHref = `https://github.com/${data.repo}`;
	const meta = `<p><a href="${esc(repoHref)}">${esc(engine.repo)}</a> ${version}<a href="${esc(`${repoHref}/commit/${data.commit}`)}">${esc(shortSha(data.commit))}</a>, <span class="nowrap">${esc(day(data.measured))}</span></p>`;
	if (data.categories.length === 0) return `${head}${meta}<p>Nothing scored yet.</p>`;
	return `${head}${meta}<ul class="meters">${data.categories.map((c) => categoryItem(data, c, history)).join('')}</ul>`;
}

// The whole page for one engine: its own section first, then its siblings'.
export function renderPage(own, sections) {
	const nav = ENGINES.map((e) => e.key === own.key
		? `<a href="./" aria-current="page">${esc(e.key)}</a>`
		: `<a href="../${esc(e.repo)}/">${esc(e.key)}</a>`).join('');
	const order = [own, ...ENGINES.filter((e) => e.key !== own.key)];
	const body = order.map((e) => {
		const s = sections[e.key] ?? {};
		const commit = s.data ? ` data-commit="${esc(s.data.commit)}"` : '';
		return `<section id="${esc(e.key)}" data-engine="${esc(e.key)}"${commit}>${renderEngine(e, s.data ?? null, s.history ?? null)}</section>`;
	}).join('');
	return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(own.key)}: parity with Roblox</title>
<meta name="description" content="Share of ree's, ror's and rur's CI checks that match Roblox.">
<link rel="stylesheet" href="page.css">
<script type="module" src="page.js"></script>
</head>
<body>
<header>
<nav>${nav}</nav>
<h1>Parity with Roblox</h1>
<p>Share of each repository's CI checks that match Roblox.</p>
</header>
<main>
${body}
</main>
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

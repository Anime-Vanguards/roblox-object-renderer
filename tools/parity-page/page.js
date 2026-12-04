// What the page adds when scripts run: sibling engines' sections are redrawn from their own published data when it
// is newer than the copy this page was built with. Without scripts the page still shows every number, as built.
import { ENGINES, renderEngine, validate } from './render.mjs';

async function load(url) {
	try {
		const response = await fetch(url, { cache: 'no-cache' });
		return response.ok ? await response.json() : null;
	} catch {
		return null;
	}
}

async function refresh(section) {
	const engine = ENGINES.find((e) => e.key === section.dataset.engine);
	const data = await load(`../${engine.repo}/parity.json`);
	if (!data || validate(data).length > 0 || data.engine !== engine.key) return;
	if (section.dataset.commit === data.commit) return;
	const open = new Set([...section.querySelectorAll('details[open]')].map((d) => d.closest('[id]')?.id));
	section.innerHTML = renderEngine(engine, data);
	section.dataset.commit = data.commit;
	for (const id of open) if (id) section.querySelector(`[id="${CSS.escape(id)}"] > details`)?.setAttribute('open', '');
}

const own = document.querySelector('main > section');
for (const section of document.querySelectorAll('main > section')) if (section !== own) refresh(section);


// What the page adds when scripts run: sibling engines' sections are redrawn from their own published data when it
// is newer than the copy this page was built with, and points on a trend line show their figures on hover and
// focus. Without scripts the page still shows every number, as built.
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
	const history = await load(`../${engine.repo}/history.json`);
	const open = new Set([...section.querySelectorAll('details[open]')].map((d) => d.closest('[id]')?.id));
	section.innerHTML = renderEngine(engine, data, history);
	section.dataset.commit = data.commit;
	for (const id of open) if (id) section.querySelector(`[id="${CSS.escape(id)}"] > details`)?.setAttribute('open', '');
}

const own = document.querySelector('main > section');
for (const section of document.querySelectorAll('main > section')) if (section !== own) refresh(section);

const tip = document.createElement('div');
tip.className = 'tip';
tip.hidden = true;
document.body.append(tip);
function show(point) {
	point.querySelector('title')?.remove(); // the built page's tooltip for readers without scripts
	tip.textContent = point.dataset.tip;
	tip.hidden = false;
	const box = point.getBoundingClientRect();
	const left = Math.min(Math.max(8, box.left + box.width / 2 - tip.offsetWidth / 2), window.innerWidth - tip.offsetWidth - 8);
	tip.style.left = `${left}px`;
	tip.style.top = `${Math.max(8, box.top - tip.offsetHeight - 8)}px`;
}
const hide = () => { tip.hidden = true; };
for (const type of ['pointerover', 'focusin']) document.addEventListener(type, (event) => {
	const point = event.target.closest?.('.pt');
	if (point) show(point);
});
for (const type of ['pointerout', 'focusout']) document.addEventListener(type, (event) => {
	if (event.target.closest?.('.pt')) hide();
});
window.addEventListener('scroll', hide, { passive: true });

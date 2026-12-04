// What scripts add: a touch screen shows no titles, so tapping a result square shows its line under the grid. Without
// scripts every square still has its line as its title, and each line that differs has its row below the grid.
const grid = document.querySelector('.results');
if (grid) {
	const readout = document.createElement('output');
	readout.className = 'readout';
	grid.after(readout);
	grid.addEventListener('click', (event) => {
		const square = event.target.closest('.results > *');
		// (a red square is a link to its row, which shows both lines)
		if (!square || square.tagName === 'A') return;
		grid.querySelector('.picked')?.classList.remove('picked');
		square.classList.add('picked');
		readout.textContent = square.title;
	});
}

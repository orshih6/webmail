// Runs before first paint (blocking, in <head>): applies the saved theme so a dark choice on a
// light OS (or the reverse) never flashes the wrong colours while the app loads.
try {
	var t = localStorage.getItem('theme');
	if (t === 'light' || t === 'dark') document.documentElement.dataset.theme = t;
} catch (e) {}

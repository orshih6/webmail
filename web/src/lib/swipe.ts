// Touch gestures for the message list on phones: swipe a row sideways to act on it, pull
// the list down to refresh. Touch only: a mouse or trackpad never triggers them.

export interface SwipeSide {
	/** Shown behind the row while it slides, e.g. "Archive". */
	label: string;
	/** "danger" for delete. */
	tone?: 'accent' | 'danger' | 'neutral';
	run: () => void;
}
export interface SwipeOptions {
	/** Finger moves left (the action is revealed on the right). */
	left?: SwipeSide;
	/** Finger moves right. */
	right?: SwipeSide;
}

/** Svelte action on a list row. */
export function swipe(node: HTMLElement, opts: SwipeOptions) {
	let x0 = 0;
	let y0 = 0;
	let dx = 0;
	let mode: 'idle' | 'h' | 'v' = 'idle';
	let width = 1;
	let suppressClick = false;

	const set = (px: number, animate: boolean) => {
		node.style.setProperty('--swipe', `${px}px`);
		node.classList.toggle('swipe-anim', animate);
	};
	const side = () => (dx < 0 ? opts.left : opts.right);
	const reveal = () => {
		const s = side();
		node.classList.add('swiping');
		node.dataset.swipeLabel = s?.label ?? '';
		node.dataset.swipeSide = dx < 0 ? 'left' : 'right';
		node.dataset.swipeTone = s?.tone ?? 'accent';
		node.classList.toggle('swipe-armed', Math.abs(dx) > width * 0.35);
	};
	const reset = () => {
		set(0, true);
		setTimeout(() => {
			node.classList.remove('swiping', 'swipe-armed', 'swipe-anim');
			node.style.removeProperty('--swipe');
		}, 180);
	};

	function start(e: TouchEvent) {
		if (e.touches.length !== 1) return;
		x0 = e.touches[0].clientX;
		y0 = e.touches[0].clientY;
		dx = 0;
		mode = 'idle';
		width = node.offsetWidth || 1;
	}
	function move(e: TouchEvent) {
		if (mode === 'v' || e.touches.length !== 1) return;
		const ddx = e.touches[0].clientX - x0;
		const ddy = e.touches[0].clientY - y0;
		if (mode === 'idle') {
			if (Math.abs(ddy) > 10 && Math.abs(ddy) > Math.abs(ddx)) {
				mode = 'v';
				return;
			}
			if (Math.abs(ddx) < 12 || Math.abs(ddx) < Math.abs(ddy) * 1.5) return;
			if (!(ddx < 0 ? opts.left : opts.right)) {
				mode = 'v';
				return;
			}
			mode = 'h';
		}
		e.preventDefault(); // the page must not scroll sideways or back-navigate
		dx = ddx;
		if (!side()) dx = 0;
		set(dx, false);
		reveal();
	}
	function end() {
		if (mode !== 'h') {
			mode = 'idle';
			return;
		}
		mode = 'idle';
		suppressClick = true;
		setTimeout(() => (suppressClick = false), 400);
		const s = side();
		if (s && Math.abs(dx) > width * 0.35) {
			set(dx < 0 ? -width : width, true);
			setTimeout(() => {
				s.run();
				reset();
			}, 170);
		} else reset();
	}
	function click(e: MouseEvent) {
		if (suppressClick) {
			e.preventDefault();
			e.stopPropagation();
		}
	}

	node.addEventListener('touchstart', start, { passive: true });
	node.addEventListener('touchmove', move, { passive: false });
	node.addEventListener('touchend', end);
	node.addEventListener('touchcancel', reset);
	node.addEventListener('click', click, true);
	return {
		update(o: SwipeOptions) {
			opts = o;
		},
		destroy() {
			node.removeEventListener('touchstart', start);
			node.removeEventListener('touchmove', move);
			node.removeEventListener('touchend', end);
			node.removeEventListener('touchcancel', reset);
			node.removeEventListener('click', click, true);
		}
	};
}

/** Svelte action on the scrolling list: pull down from the top to refresh. */
export function pullToRefresh(node: HTMLElement, opts: { run: () => void; busy?: boolean }) {
	const TRIGGER = 70;
	let y0 = 0;
	let x0 = 0;
	let pull = 0;
	let active = false;

	const show = (px: number) => {
		node.style.setProperty('--pull', `${px}px`);
		node.classList.toggle('pulling', px > 0);
		node.classList.toggle('pull-armed', px >= TRIGGER);
	};
	function start(e: TouchEvent) {
		active = e.touches.length === 1 && node.scrollTop <= 0 && !opts.busy;
		y0 = e.touches[0].clientY;
		x0 = e.touches[0].clientX;
		pull = 0;
	}
	function move(e: TouchEvent) {
		if (!active) return;
		const dy = e.touches[0].clientY - y0;
		const dx = e.touches[0].clientX - x0;
		if (dy <= 0 || node.scrollTop > 0 || Math.abs(dx) > dy) {
			if (pull) show(0);
			if (dy < 0 || Math.abs(dx) > 12) active = false;
			pull = 0;
			return;
		}
		e.preventDefault(); // our own pull, not the page's bounce
		pull = Math.min(110, dy * 0.5);
		show(pull);
	}
	function end() {
		if (!active) return;
		active = false;
		if (pull >= TRIGGER) opts.run();
		node.classList.add('pull-release');
		show(0);
		setTimeout(() => node.classList.remove('pull-release'), 200);
	}
	node.addEventListener('touchstart', start, { passive: true });
	node.addEventListener('touchmove', move, { passive: false });
	node.addEventListener('touchend', end);
	node.addEventListener('touchcancel', end);
	return {
		update(o: { run: () => void; busy?: boolean }) {
			opts = o;
		},
		destroy() {
			node.removeEventListener('touchstart', start);
			node.removeEventListener('touchmove', move);
			node.removeEventListener('touchend', end);
			node.removeEventListener('touchcancel', end);
		}
	};
}

// Choices for "send later" and "snooze", in the user's own time zone, like Gmail's menus.

export type LaterOption = { label: string; detail: string; at: Date };

const at = (base: Date, days: number, hour: number) => {
	const d = new Date(base);
	d.setDate(d.getDate() + days);
	d.setHours(hour, 0, 0, 0);
	return d;
};

const short = (d: Date) =>
	d.toLocaleString(undefined, { weekday: 'short', hour: 'numeric', minute: '2-digit' });

/** The usual choices from `now`; only times at least a few minutes away are offered. */
export function laterOptions(kind: 'send' | 'snooze', now = new Date()): LaterOption[] {
	const day = now.getDay(); // 0 Sunday … 6 Saturday
	const toMonday = (8 - day) % 7 || 7;
	const out: [string, Date][] = [];
	if (kind === 'snooze') {
		const later = new Date(now);
		later.setHours(now.getHours() + 3, 0, 0, 0);
		if (later.getDate() === now.getDate()) out.push(['Later today', later]);
		out.push(['Tomorrow', at(now, 1, 8)]);
		if (day >= 1 && day <= 4) out.push(['This weekend', at(now, 6 - day, 8)]);
		out.push(['Next week', at(now, toMonday, 8)]);
	} else {
		out.push(['Tomorrow morning', at(now, 1, 8)]);
		out.push(['Tomorrow afternoon', at(now, 1, 13)]);
		out.push(['Monday morning', at(now, toMonday, 8)]);
	}
	return out
		.filter(([, d]) => d.getTime() > now.getTime() + 5 * 60_000)
		.map(([label, d]) => ({ label, detail: short(d), at: d }));
}

/** "Tue 8:00 AM", or with the date when it's more than a week away. */
export function when(iso: string): string {
	const d = new Date(iso);
	const far = Math.abs(d.getTime() - Date.now()) > 6 * 86_400_000;
	return d.toLocaleString(
		undefined,
		far
			? { day: 'numeric', month: 'short', hour: 'numeric', minute: '2-digit' }
			: { weekday: 'short', hour: 'numeric', minute: '2-digit' }
	);
}

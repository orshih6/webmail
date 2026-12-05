import type { Address } from '$lib/api/types/Address';

export const display = (a: Address | null | undefined) => (a ? a.name || a.email : '');

export const full = (a: Address) => (a.name ? `${quoteName(a.name)} <${a.email}>` : a.email);

export const fullList = (list: Address[]) => list.map(full).join(', ');

function quoteName(n: string) {
	return /[,;<>@"()]/.test(n) ? `"${n.replace(/["\\]/g, '\\$&')}"` : n;
}

/** Today: 14:05 · this year: 3 Oct · older: 3 Oct 2024 */
export function shortDate(iso: string | null): string {
	if (!iso) return '';
	const d = new Date(iso);
	const now = new Date();
	if (d.toDateString() === now.toDateString())
		return d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
	if (d.getFullYear() === now.getFullYear())
		return d.toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
	return d.toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' });
}

export const longDate = (iso: string | null) =>
	iso ? new Date(iso).toLocaleString(undefined, { dateStyle: 'full', timeStyle: 'short' }) : '';

export function size(bytes: number): string {
	if (bytes < 1024) return `${bytes} B`;
	if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
	if (bytes < 1024 ** 3) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
	const gb = bytes / 1024 ** 3;
	return `${gb >= 10 || Number.isInteger(gb) ? Math.round(gb) : gb.toFixed(1)} GB`;
}

export function folderUrl(path: string, extra: Record<string, string | number> = {}) {
	const p = new URLSearchParams({ f: path });
	for (const [k, v] of Object.entries(extra)) p.set(k, String(v));
	return `/mail?${p}`;
}

export type TextPart = { text: string; href?: string };

const LINK = /\b(?:https?:\/\/|www\.)[^\s<>"]+|\b[\w.+-]+@[\w-]+(?:\.[\w-]+)+\b/gi;

/** Splits plain-text mail into text and links (http(s), www., e-mail addresses), so URLs
 *  are clickable without ever putting message text into the page as HTML. */
export function linkify(text: string): TextPart[] {
	const out: TextPart[] = [];
	let last = 0;
	for (const m of text.matchAll(LINK)) {
		let url = m[0];
		// Sentence punctuation and a closing bracket the URL didn't open are not part of it.
		while (/[.,;:!?'")\]>]$/.test(url)) {
			const ch = url.at(-1);
			if (ch === ')' && url.split('(').length >= url.split(')').length) break; // balanced: keep
			url = url.slice(0, -1);
		}
		const start = m.index ?? 0;
		if (start > last) out.push({ text: text.slice(last, start) });
		const href =
			url.includes('@') && !/^(https?:|www\.)/i.test(url)
				? `mailto:${url}`
				: /^www\./i.test(url)
					? `https://${url}`
					: url;
		out.push({ text: url, href });
		last = start + url.length;
	}
	if (last < text.length) out.push({ text: text.slice(last) });
	return out;
}

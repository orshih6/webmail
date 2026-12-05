// The five labels ($label1…$label5, Thunderbird's keywords): names from prefs, fixed colours.
import { app } from '$lib/state.svelte';

export const LABEL_COLORS = ['#e03131', '#e8590c', '#2f9e44', '#1c7ed6', '#9c36b5'];

export type Label = { n: number; name: string; color: string };

export const allLabels = (): Label[] =>
	[1, 2, 3, 4, 5].map((n) => ({
		n,
		name: app.prefs.labels?.[n - 1] ?? `Label ${n}`,
		color: LABEL_COLORS[n - 1]
	}));

/** The labels set in a flags bit mask. */
export const labelsOf = (mask: number): Label[] =>
	allLabels().filter((l) => mask & (1 << (l.n - 1)));

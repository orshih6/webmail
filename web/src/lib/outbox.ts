// Undo send: a sent message waits a few seconds in this tab before it goes to the server,
// so "Undo" can take it back. The compose state is kept here meanwhile, attachments and
// all, and handed back to the composer if the user undoes (or the send fails).
import { api } from '$lib/api/client';
import type { ComposeRequest } from '$lib/api/types/ComposeRequest';
import { app, clearComposeBackup, fail, toast } from '$lib/state.svelte';

export type Snapshot = Record<string, unknown>;

let returned: Snapshot | null = null;

/** The composer state an Undo (or failed send) gave back, once. */
export function takeReturned(): Snapshot | null {
	const s = returned;
	returned = null;
	return s;
}

/** Sends `req` after `seconds`, unless undone; `reopen` shows the composer again. */
export function queueSend(
	req: ComposeRequest,
	snap: Snapshot,
	seconds: number,
	reopen: () => void
) {
	let cancelled = false;
	const timer = setTimeout(async () => {
		if (cancelled) return;
		try {
			await api('POST', '/send', req);
			// Only now is the local copy no longer needed.
			clearComposeBackup();
			toast('Message sent');
			app.changed++;
		} catch (e) {
			returned = snap;
			fail(e);
			toast('The message was not sent', 'error', { label: 'Open it', run: reopen });
		}
	}, seconds * 1000);
	toast(
		'Sending…',
		'info',
		{
			label: 'Undo',
			run: () => {
				cancelled = true;
				clearTimeout(timer);
				returned = snap;
				reopen();
			}
		},
		seconds * 1000
	);
}

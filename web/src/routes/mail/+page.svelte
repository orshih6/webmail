<script lang="ts">
import { SvelteSet } from 'svelte/reactivity';
import { goto } from '$app/navigation';
import { page } from '$app/state';
import { api, qs } from '$lib/api/client';
import type { Filters } from '$lib/api/types/Filters';
import type { FlagName } from '$lib/api/types/FlagName';
import type { MessageDetail } from '$lib/api/types/MessageDetail';
import type { MessagePage } from '$lib/api/types/MessagePage';
import type { MessageSummary } from '$lib/api/types/MessageSummary';
import type { MoveResult } from '$lib/api/types/MoveResult';
import type { Prefs } from '$lib/api/types/Prefs';
import type { SearchResults } from '$lib/api/types/SearchResults';
import type { Snoozed } from '$lib/api/types/Snoozed';
import type { SortKey } from '$lib/api/types/SortKey';
import Conversation from '$lib/components/Conversation.svelte';
import Icon from '$lib/components/Icon.svelte';
import Menu, { type MenuItem } from '$lib/components/Menu.svelte';
import MessageView, { prefetchMessage } from '$lib/components/MessageView.svelte';
import RecipientInput from '$lib/components/RecipientInput.svelte';
import Skeleton from '$lib/components/Skeleton.svelte';
import { display, shortDate } from '$lib/format';
import { allLabels, labelsOf } from '$lib/labels';
import { laterOptions, when } from '$lib/later';
import { SHORTCUTS } from '$lib/shortcuts';
import { app, brand, fail, pageTitle, specialPath, toast, undoToast } from '$lib/state.svelte';
import { pullToRefresh, type SwipeOptions, swipe } from '$lib/swipe';

// ---- URL is the source of truth: f=folder, m=open uid, q=search, p=page ----------------
const params = $derived(page.url.searchParams);
const folder = $derived(params.get('f') || 'INBOX');
const openUid = $derived(Number(params.get('m')) || null);
const query = $derived(params.get('q') ?? '');
const filter = $derived(params.get('filter') ?? '');
/** scope=all: the search runs across every folder (only meaningful with a query). */
const allMode = $derived(params.get('scope') === 'all' && !!query);
const pageNo = $derived(Math.max(1, Number(params.get('p')) || 1));

function nav(changes: Record<string, string | number | null>, replace = false) {
	const p = new URLSearchParams(page.url.searchParams);
	for (const [k, v] of Object.entries(changes)) {
		if (v === null || v === '') p.delete(k);
		else p.set(k, String(v));
	}
	goto(`/mail?${p}`, { replaceState: replace, keepFocus: true, noScroll: true });
}

// ---- Data -------------------------------------------------------------------------------
const cache = new Map<string, MessagePage>();
let list = $state<MessagePage | null>(null);
let loading = $state(false);
let searchInput = $state('');
const selected = new SvelteSet<number>();

const current = $derived(app.folders.find((f) => f.path === folder));
const showRecipient = $derived(current?.special === 'sent' || current?.special === 'drafts');
const inDrafts = $derived(current?.special === 'drafts');
const inJunk = $derived(current?.special === 'junk');
const inArchive = $derived(current?.special === 'archive');

// ---- Sort order (saved in prefs, like Roundcube's list options) ---------------------------
/** In Sent and Drafts the sender is always you, so "From" sorts by recipient there. */
const sortKey = $derived.by<SortKey>(() => {
	const k = app.prefs.sort;
	if (showRecipient && k === 'from') return 'to';
	if (!showRecipient && k === 'to') return 'from';
	return k;
});
const sortOrder = $derived(app.prefs.sort_desc ? 'desc' : 'asc');
const sorted = $derived(app.prefs.sort !== 'arrival' || !app.prefs.sort_desc);

async function setSort(patch: Partial<Prefs>) {
	const before = { ...app.prefs };
	Object.assign(app.prefs, patch);
	try {
		app.prefs = await api<Prefs>('POST', '/prefs', app.prefs);
	} catch (e) {
		app.prefs = before;
		fail(e);
	}
}

function orderLabels(k: SortKey): [string, string] {
	if (k === 'arrival' || k === 'date') return ['Newest first', 'Oldest first'];
	if (k === 'size') return ['Largest first', 'Smallest first'];
	return ['Z to A', 'A to Z'];
}

const sortItems = $derived.by<MenuItem[]>(() => {
	const keys: [SortKey, string][] = [
		['arrival', 'Received'],
		['date', 'Sent date'],
		[showRecipient ? 'to' : 'from', showRecipient ? 'To' : 'From'],
		['subject', 'Subject'],
		['size', 'Size']
	];
	const [desc, asc] = orderLabels(sortKey);
	const text = (k: SortKey) => k === 'subject' || k === 'from' || k === 'to';
	return [
		{ heading: 'Sort by' },
		...keys.map(([k, label]) => ({
			label,
			checked: sortKey === k,
			// A new key starts in its natural direction: newest / largest first, A to Z.
			run: () => setSort({ sort: k, sort_desc: !text(k) })
		})),
		'separator' as const,
		{ heading: 'Order' },
		{ label: desc, checked: app.prefs.sort_desc, run: () => setSort({ sort_desc: true }) },
		{ label: asc, checked: !app.prefs.sort_desc, run: () => setSort({ sort_desc: false }) }
	];
});

/** First load of a view shows skeletons (`loading`); a refresh of rows already on screen
 *  shows only the thin progress line (`refreshing`). */
let refreshing = $state(false);
/** Messages this tab just moved or deleted (folder + uid). A list request that was already
 *  on its way may still answer with them; they are dropped from it. A UID is never reused
 *  in its folder, so remembering them is always safe. */
const gone = new Set<string>();
async function load(key: string, showSpinner: boolean) {
	if (showSpinner) loading = true;
	else refreshing = true;
	const f = folder;
	try {
		const res = await api<MessagePage>(
			'GET',
			`/messages?${qs({ folder, q: query, filter, page: pageNo, page_size: app.prefs.page_size, sort: sortKey, order: sortOrder })}`
		);
		const kept = res.messages.filter((m) => !gone.has(`${f}\n${m.uid}`));
		res.total -= res.messages.length - kept.length;
		res.messages = kept;
		cache.set(key, res);
		// A plain copy of the current key: this may resolve after the page is gone.
		if (key === shownKey) list = res;
	} catch (e) {
		fail(e);
	} finally {
		loading = false;
		refreshing = false;
	}
}
let shownKey = '';
let shownHitsKey = '';
const listKey = () =>
	`${folder}\n${query}\n${filter}\n${pageNo}\n${app.prefs.page_size}\n${sortKey}\n${sortOrder}`;

// ---- Search across all folders ------------------------------------------------------------
let hits = $state<SearchResults | null>(null);
const hitsCache = new Map<string, SearchResults>();
const hitsKey = () => `${query}\n${filter}`;

async function loadAll(key: string) {
	loading = true;
	try {
		const res = await api<SearchResults>('GET', `/search?${qs({ q: query, filter })}`);
		hitsCache.set(key, res);
		if (key === shownHitsKey) hits = res;
	} catch (e) {
		fail(e);
	} finally {
		loading = false;
	}
}

const folderName = (path: string) => app.folders.find((f) => f.path === path)?.name ?? path;

function setScope(all: boolean) {
	nav({ scope: all ? 'all' : null, m: null, p: null });
}

// Dragging a row onto a folder in the sidebar moves it (and the selection, if it is part of it).
function dragStart(e: DragEvent, m: MessageSummary) {
	const uids = selected.has(m.uid) ? [...selected] : [m.uid];
	app.drag = { folder, uids };
	if (e.dataTransfer) {
		e.dataTransfer.effectAllowed = 'move';
		e.dataTransfer.setData('text/plain', uids.length === 1 ? m.subject : `${uids.length} messages`);
	}
}

const messageUrl = (path: string, extra: Record<string, string | number> = {}) =>
	`/api/message/${path}?${qs({ folder, uid: openUid, ...extra })}`;

// Show the cached page instantly, then revalidate. Live updates bump app.changed.
$effect(() => {
	void app.changed;
	if (allMode) {
		const key = hitsKey();
		shownHitsKey = key;
		hits = hitsCache.get(key) ?? null;
		loadAll(key);
		return;
	}
	const key = listKey();
	const hit = cache.get(key);
	// Never show one view's rows under another's header: a different folder, search, filter
	// or page with nothing cached starts from the skeleton, not the old list.
	list = hit ?? (list && list.folder === folder && key === shownKey ? list : null);
	shownKey = key;
	load(key, !hit);
});

// Folder or search change: forget the selection, sync the search box.
$effect(() => {
	void folder;
	searchInput = query;
	selected.clear();
});

// ---- Conversations ---------------------------------------------------------------------
const conversations = $derived(app.prefs.conversations);
const expanded = new SvelteSet<string>();

async function toggleConversations() {
	app.prefs.conversations = !app.prefs.conversations;
	try {
		app.prefs = await api<Prefs>('POST', '/prefs', app.prefs);
	} catch (e) {
		app.prefs.conversations = !app.prefs.conversations;
		fail(e);
	}
}

type Row = { msg: MessageSummary; count: number; child: boolean; unread: boolean };
const rows = $derived.by<Row[]>(() => {
	const msgs = list?.messages ?? [];
	if (!conversations)
		return msgs.map((msg) => ({ msg, count: 1, child: false, unread: !msg.flags.seen }));
	const groups = new Map<string, MessageSummary[]>();
	for (const m of msgs) {
		const g = groups.get(m.thread_key);
		if (g) g.push(m);
		else groups.set(m.thread_key, [m]);
	}
	const out: Row[] = [];
	for (const [key, g] of groups) {
		out.push({ msg: g[0], count: g.length, child: false, unread: g.some((m) => !m.flags.seen) });
		if (g.length > 1 && expanded.has(key))
			for (const m of g.slice(1))
				out.push({ msg: m, count: 1, child: true, unread: !m.flags.seen });
	}
	return out;
});

// ---- Actions (optimistic, rolled back on failure) --------------------------------------
const targets = () => (selected.size ? [...selected] : openUid ? [openUid] : []);

function patch(uids: number[], fn: (m: MessageSummary) => void) {
	for (const m of list?.messages ?? []) if (uids.includes(m.uid)) fn(m);
}

async function setFlag(flag: FlagName, value: boolean, uids = targets()) {
	if (!uids.length) return;
	const before = new Map(
		(list?.messages ?? []).filter((m) => uids.includes(m.uid)).map((m) => [m.uid, { ...m.flags }])
	);
	patch(uids, (m) => (m.flags[flag] = value));
	try {
		await api('POST', '/messages/flag', { folder, uids, flag, value });
		if (flag === 'seen') app.changed++;
	} catch (e) {
		patch(uids, (m) => (m.flags = before.get(m.uid) ?? m.flags));
		fail(e);
	}
}

async function remove(
	kind: 'delete' | 'junk' | 'notjunk' | 'archive' | 'move' | 'snooze' | 'unsnooze',
	to?: string,
	only?: number[]
) {
	const uids = only ?? targets();
	if (!uids.length) return;
	// From Trash (or with no Trash) a delete is permanent: the one action Undo can't reverse.
	const permanent = kind === 'delete' && (current?.special === 'trash' || !specialPath('trash'));
	const n = uids.length === 1 ? 'this message' : `these ${uids.length} messages`;
	if (permanent && !confirm(`Permanently delete ${n}? This cannot be undone.`)) return;
	const snapshot = list?.messages ?? [];
	const from = folder;
	if (!allMode) for (const u of uids) gone.add(`${from}\n${u}`);
	const nextOpen = allMode ? null : (neighbour(1, uids) ?? neighbour(-1, uids));
	if (list && !allMode) {
		list.messages = list.messages.filter((m) => !uids.includes(m.uid));
		list.total -= uids.length;
	}
	selected.clear();
	if (openUid && uids.includes(openUid)) nav({ m: nextOpen }, true);
	// Keep keyboard users in place: focus moves to the next message, not to <body>.
	refocus(nextOpen);
	try {
		const result =
			kind === 'move'
				? await api<MoveResult>('POST', '/messages/move', { folder, uids, to })
				: kind === 'snooze'
					? await api<MoveResult>('POST', '/messages/snooze', { folder, uids, until: to })
					: await api<MoveResult>('POST', `/messages/${kind}`, { folder, uids });
		cache.clear();
		hitsCache.clear();
		app.changed++;
		const count = uids.length === 1 ? 'Message' : `${uids.length} messages`;
		const where = app.folders.find((f) => f.path === result?.to)?.name ?? result?.to;
		const text = !result?.to
			? `${count} deleted`
			: kind === 'junk'
				? `${count} marked as junk`
				: kind === 'notjunk'
					? `${count} marked as not junk and moved to Inbox`
					: kind === 'archive'
						? `${count} archived`
						: kind === 'snooze'
							? `${count} snoozed until ${when(to ?? '')}`
							: kind === 'unsnooze'
								? `${count} back in ${where}`
								: `${count} moved to ${where}`;
		// A snooze is undone by unsnoozing, so it doesn't come back later as well.
		undoToast(text, folder, result, kind === 'snooze' ? undoSnooze : undoMove);
	} catch (e) {
		for (const u of uids) gone.delete(`${from}\n${u}`);
		if (list && !allMode) {
			list.messages = snapshot;
			list.total += uids.length;
		}
		fail(e);
	}
}

async function undoSnooze(from: string, uids: number[]) {
	try {
		await api<MoveResult>('POST', '/messages/unsnooze', { folder: from, uids });
		cache.clear();
		app.changed++;
		toast('Undone');
	} catch (e) {
		fail(e);
	}
}

// ---- Snooze -------------------------------------------------------------------------------
const inSnoozed = $derived(/(^|[./])Snoozed$/i.test(folder));
/** Snoozed folder: when each message comes back (uid → RFC 3339). */
let snoozedUntil = $state<Record<number, string>>({});
$effect(() => {
	void app.changed;
	if (!inSnoozed || !brand.scheduling) return;
	const f = folder;
	api<Snoozed[]>('GET', '/snoozed')
		.then((rows) => {
			snoozedUntil = Object.fromEntries(
				rows.filter((r) => r.folder === f).map((r) => [r.uid, r.until])
			);
		})
		.catch(() => {});
});
let snoozePick = $state<string | null>(null);
const snoozeItems = $derived<MenuItem[]>([
	{ heading: 'Snooze until' },
	...laterOptions('snooze').map((o) => ({
		label: `${o.label} · ${o.detail}`,
		run: () => remove('snooze', o.at.toISOString())
	})),
	'separator',
	{ label: 'Pick date & time…', run: () => (snoozePick = '') }
]);

function pickedSnooze(e: SubmitEvent) {
	e.preventDefault();
	const at = snoozePick ? new Date(snoozePick) : null;
	if (!at || Number.isNaN(at.getTime()) || at.getTime() < Date.now() + 60_000) {
		toast('Pick a time in the future', 'error');
		return;
	}
	snoozePick = null;
	remove('snooze', at.toISOString());
}

async function undoMove(from: string, uids: number[], back: string) {
	try {
		await api<MoveResult>('POST', '/messages/move', { folder: from, uids, to: back });
		cache.clear();
		app.changed++;
		toast('Undone');
	} catch (e) {
		fail(e);
	}
}

/** The nearest visible message after (dir=1) or before (dir=-1) the open one, skipping `skip`. */
function neighbour(dir: 1 | -1, skip: number[] = []): number | null {
	const ids = rows.map((r) => r.msg.uid);
	let i = openUid ? ids.indexOf(openUid) : -1;
	for (i += dir; i >= 0 && i < ids.length; i += dir) if (!skip.includes(ids[i])) return ids[i];
	return null;
}

function open(m: MessageSummary) {
	if (inDrafts) {
		goto(`/mail/compose?${qs({ mode: 'draft', f: folder, m: m.uid })}`);
		return;
	}
	nav({ m: m.uid });
}

/** The open message's mailing list posting address, for "Reply to list". */
let listPost = $state<string | null>(null);
$effect(() => {
	void openUid;
	listPost = null;
});

/** Called when the message is shown, and again once it is marked read. */
function onloaded(d: MessageDetail) {
	if (d.uid === openUid) listPost = d.list_post;
	if (!d.flags.seen) return;
	const row = list?.messages.find((m) => m.uid === d.uid);
	if (row && !row.flags.seen) {
		row.flags.seen = true;
		const f = app.folders.find((x) => x.path === folder);
		if (f && f.unread > 0) f.unread--;
	}
}

// ---- Phone gestures: swipe a row, pull the list to refresh ----------------------------------
/** A collapsed conversation acts as a whole, as it reads as one row. */
function rowUids(r: { msg: MessageSummary; count: number }) {
	if (r.count > 1 && !expanded.has(r.msg.thread_key))
		return (list?.messages ?? [])
			.filter((x) => x.thread_key === r.msg.thread_key)
			.map((x) => x.uid);
	return [r.msg.uid];
}
function swipeFor(r: { msg: MessageSummary; count: number; unread: boolean }): SwipeOptions {
	const uids = rowUids(r);
	return {
		left:
			inArchive || current?.special === 'trash'
				? { label: 'Delete', tone: 'danger', run: () => remove('delete', undefined, uids) }
				: { label: 'Archive', run: () => remove('archive', undefined, uids) },
		right: r.unread
			? { label: 'Read', tone: 'neutral', run: () => setFlag('seen', true, uids) }
			: { label: 'Unread', tone: 'neutral', run: () => setFlag('seen', false, uids) }
	};
}

// ---- Labels -------------------------------------------------------------------------------
async function setLabel(n: number, on: boolean, uids = targets()) {
	if (!uids.length) return;
	const bit = 1 << (n - 1);
	const before = new Map(
		(list?.messages ?? []).filter((m) => uids.includes(m.uid)).map((m) => [m.uid, m.flags.labels])
	);
	patch(uids, (m) => (m.flags.labels = on ? m.flags.labels | bit : m.flags.labels & ~bit));
	try {
		await api('POST', '/messages/label', { folder, uids, label: n, value: on });
		cache.clear();
	} catch (e) {
		patch(uids, (m) => (m.flags.labels = before.get(m.uid) ?? m.flags.labels));
		fail(e);
	}
}

const labelItems = $derived.by<MenuItem[]>(() => {
	const uids = targets();
	const rows = (list?.messages ?? []).filter((m) => uids.includes(m.uid));
	return [
		{ heading: 'Label' },
		...allLabels().map((l) => {
			const on = rows.length > 0 && rows.every((m) => m.flags.labels & (1 << (l.n - 1)));
			return { label: l.name, checked: on, run: () => setLabel(l.n, !on, uids) };
		}),
		'separator' as const,
		{ label: 'Rename labels…', run: () => goto('/mail/settings?tab=general#labels') }
	];
});

// ---- Redirect ------------------------------------------------------------------------------
let redirecting = $state<string | null>(null);
async function redirect(e: SubmitEvent) {
	e.preventDefault();
	if (!openUid || !redirecting?.trim()) return;
	try {
		await api('POST', '/messages/redirect', { folder, uid: openUid, to: redirecting });
		toast(`Redirected to ${redirecting.replace(/,\s*$/, '')}`);
		redirecting = null;
	} catch (err) {
		fail(err);
	}
}

/** A filter for mail like the open message: its sender to start with. */
function filterLike() {
	const from = openRow?.from;
	if (!from) return;
	goto(
		`/mail/settings?${qs({ tab: 'filters', new: 'from', email: from.email, name: display(from) })}`
	);
}

const forwardItems: MenuItem[] = [
	{ label: 'Forward (f)', run: () => respond('forward') },
	{ label: 'Forward as attachment', run: () => respond('attach') },
	{ label: 'Redirect…', run: () => (redirecting = '') }
];

// ---- Block and mute (server-side filters, so they work with webmail closed) ------------------
let muted = $state<Set<string>>(new Set());
let blocked = $state<Set<string>>(new Set());
function readLists(f: Filters) {
	const values = (name: string) =>
		new Set(
			f.filters
				.find((x) => x.name === name)
				?.rules.map((r) => r.value.replace(/^<|>$/g, '').toLowerCase()) ?? []
		);
	muted = values('Muted conversations');
	blocked = values('Blocked senders');
}
$effect(() => {
	if (!brand.filters || !app.email) return;
	api<Filters>('GET', '/filters')
		.then(readLists)
		.catch(() => {});
});
const isMuted = $derived.by(() => {
	const row = list?.messages.find((m) => m.uid === openUid);
	return !!row && muted.has(row.thread_key.toLowerCase());
});

async function block() {
	const from = openRow?.from;
	if (!from) return;
	const who = display(from);
	if (!confirm(`Block ${who}? Their new mail will go straight to Junk.`)) return;
	try {
		readLists(await api<Filters>('POST', '/filters/block', { value: from.email, add: true }));
		if (!inJunk) remove('junk');
		toast(`${who} is blocked. Unblock in Settings → Filters.`, 'info', {
			label: 'Undo',
			run: async () => {
				try {
					readLists(
						await api<Filters>('POST', '/filters/block', { value: from.email, add: false })
					);
					toast('Unblocked');
				} catch (e) {
					fail(e);
				}
			}
		});
	} catch (e) {
		fail(e);
	}
}

async function unblock() {
	const from = openRow?.from;
	if (!from) return;
	try {
		readLists(await api<Filters>('POST', '/filters/block', { value: from.email, add: false }));
		toast(`${display(from)} is no longer blocked`);
	} catch (e) {
		fail(e);
	}
}

/** Mute: later replies skip the Inbox (a filter files them in Archive); what is here now
 *  is archived too. Unmute removes the filter rule. */
async function toggleMute() {
	if (!openRow || !brand.filters) return;
	const root = openRow.thread_key;
	const on = !isMuted;
	try {
		readLists(await api<Filters>('POST', '/filters/mute', { value: root, add: on }));
		if (on) {
			const here = (list?.messages ?? []).filter((m) => m.thread_key === root).map((m) => m.uid);
			if (current?.special === 'inbox' && here.length) {
				selected.clear();
				for (const u of here) selected.add(u);
				await remove('archive');
			}
			toast('Conversation muted: new replies skip the Inbox (they go to Archive).');
		} else {
			toast('Conversation unmuted');
		}
	} catch (e) {
		fail(e);
	}
}

// ---- Keyboard shortcut help ------------------------------------------------------------------
let help = $state(false);

// ---- Search options -----------------------------------------------------------------------
let advanced = $state(false);
let adv = $state({
	from: '',
	to: '',
	subject: '',
	words: '',
	after: '',
	before: '',
	attachment: false,
	larger: '',
	label: ''
});
function quoted(v: string) {
	return /\s/.test(v) ? `"${v.replace(/"/g, '')}"` : v;
}
function advancedSearch(e: SubmitEvent) {
	e.preventDefault();
	const a = adv;
	const parts = [
		a.from && `from:${quoted(a.from.trim())}`,
		a.to && `to:${quoted(a.to.trim())}`,
		a.subject && `subject:${quoted(a.subject.trim())}`,
		a.words.trim(),
		a.after && `after:${a.after}`,
		a.before && `before:${a.before}`,
		a.attachment && 'has:attachment',
		a.larger && `larger:${a.larger.trim()}M`,
		a.label && `label:${quoted(a.label)}`
	].filter(Boolean);
	advanced = false;
	nav({ q: parts.join(' ') || null, p: null, m: null });
}

const exportUrl = $derived(`/api/messages/export?${qs({ folder, uids: [...selected].join(',') })}`);

function respond(mode: 'reply' | 'all' | 'list' | 'forward' | 'attach') {
	if (openUid) goto(`/mail/compose?${qs({ mode, f: folder, m: openUid })}`);
}

function search(e: SubmitEvent) {
	e.preventDefault();
	nav({ q: searchInput.trim() || null, p: null, m: null });
}

function toggleSelect(uid: number, e: Event) {
	e.stopPropagation();
	if (selected.has(uid)) selected.delete(uid);
	else selected.add(uid);
}

const allSelected = $derived(rows.length > 0 && rows.every((r) => selected.has(r.msg.uid)));
function selectAll() {
	if (allSelected) selected.clear();
	else for (const r of rows) selected.add(r.msg.uid);
}

const moveTargets = $derived(app.folders.filter((f) => f.selectable && f.path !== folder));
function moveTo(e: Event) {
	const el = e.currentTarget as HTMLSelectElement;
	if (el.value) remove('move', el.value);
	el.value = '';
}

const openRow = $derived(list?.messages.find((m) => m.uid === openUid));

// ---- Phones: the toolbars keep the main actions, the rest goes into a menu -------------------
let narrow = $state(false);
$effect(() => {
	const mq = window.matchMedia('(max-width: 760px)');
	narrow = mq.matches;
	const on = () => (narrow = mq.matches);
	mq.addEventListener('change', on);
	return () => mq.removeEventListener('change', on);
});
const moveItems = $derived<MenuItem[]>([
	{ heading: 'Move to' },
	...moveTargets.map((f) => ({ label: f.name, run: () => remove('move', f.path) }))
]);
/** What a phone's toolbar has no room for, shared by the reader and the selection bar. */
const organiseItems = $derived<MenuItem[]>([
	...(inJunk
		? [{ label: 'Not junk (!)', run: () => remove('notjunk') }]
		: specialPath('junk')
			? [{ label: 'Junk (!)', run: () => remove('junk') }]
			: []),
	...(brand.scheduling
		? inSnoozed
			? [{ label: 'Unsnooze (b)', run: () => remove('unsnooze') } as MenuItem]
			: ['separator' as const, ...snoozeItems]
		: []),
	'separator',
	...labelItems,
	'separator',
	...moveItems
]);
const readerPhoneItems = $derived<MenuItem[]>(
	narrow && openRow
		? [
				{ label: 'Reply all (a)', run: () => respond('all') },
				...(listPost ? [{ label: 'Reply to list (l)', run: () => respond('list') }] : []),
				{ label: 'Forward (f)', run: () => respond('forward') },
				{ label: 'Forward as attachment', run: () => respond('attach') },
				{
					label: openRow.flags.flagged ? 'Unstar (s)' : 'Star (s)',
					run: () => setFlag('flagged', !openRow.flags.flagged, [openRow.uid])
				},
				{
					label: 'Mark unread (u)',
					run: () => {
						setFlag('seen', false, [openRow.uid]);
						nav({ m: null });
					}
				},
				...organiseItems,
				'separator'
			]
		: []
);
const bulkPhoneItems = $derived<MenuItem[]>([
	{ label: 'Mark read', run: () => setFlag('seen', true) },
	{ label: 'Mark unread', run: () => setFlag('seen', false) },
	{ label: 'Star', run: () => setFlag('flagged', true) },
	...organiseItems,
	'separator',
	{ label: 'Download selected', run: () => (location.href = exportUrl) }
]);
const lastPage = $derived(list ? Math.max(1, Math.ceil(list.total / list.page_size)) : 1);

// With a message open, quietly load the next one so j / "next" is instant.
$effect(() => {
	if (!openUid || allMode || inDrafts) return;
	const next = neighbour(1);
	if (next == null) return;
	const f = folder;
	const t = setTimeout(() => prefetchMessage(f, next), 250);
	return () => clearTimeout(t);
});

// ---- Keyboard: the list is one Tab stop; arrows move within it ----------------------------
let focusedUid = $state<number | null>(null);
const tabStop = $derived(
	rows.some((r) => r.msg.uid === focusedUid) ? focusedUid : (openUid ?? rows[0]?.msg.uid ?? null)
);

function focusRow(uid: number | null | undefined) {
	if (uid == null) return;
	document.querySelector<HTMLElement>(`.rows li[data-uid="${uid}"] .row`)?.focus();
}

/** After a row disappears, put focus on its successor if focus was lost with it. */
function refocus(next: number | null) {
	queueMicrotask(() => {
		if (document.activeElement && document.activeElement !== document.body) return;
		focusRow(next ?? rows[0]?.msg.uid);
	});
}

function rowKeys(e: KeyboardEvent) {
	const ids = rows.map((r) => r.msg.uid);
	const i = ids.indexOf(focusedUid ?? -1);
	const to = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: ids.length - 1 }[e.key];
	if (to === undefined) return;
	e.preventDefault();
	e.stopPropagation(); // arrows here move focus; they don't open messages like j/k
	focusRow(ids[Math.max(0, Math.min(ids.length - 1, to))]);
}

function rowLabel(r: Row) {
	const m = r.msg;
	const who = showRecipient
		? `To ${m.to.map(display).join(', ') || 'nobody'}`
		: `From ${display(m.from) || 'unknown'}`;
	return [
		r.unread ? 'Unread' : null,
		who,
		m.subject || 'No subject',
		shortDate(m.date),
		m.has_attachments ? 'has attachments' : null,
		m.flags.flagged ? 'starred' : null,
		m.flags.answered ? 'replied' : null,
		r.count > 1 ? `${r.count} in conversation` : null
	]
		.filter(Boolean)
		.join(', ');
}

// Screen readers hear which folder they are in and how much is in it — once per folder or
// search, not on every background refresh.
let announcedFor = '';
$effect(() => {
	if (!list || allMode) return;
	const key = `${folder}\n${query}\n${filter}`;
	if (key === announcedFor) return;
	announcedFor = key;
	const unread = current?.unread ? `, ${current.unread} unread` : '';
	app.announcement = query
		? `${list.total} results for ${query}`
		: `${current?.name ?? folder}, ${list.total} messages${unread}`;
});

// ---- Keyboard ---------------------------------------------------------------------------
let searchEl = $state<HTMLInputElement>();
function onkey(e: KeyboardEvent) {
	const t = e.target as HTMLElement;
	if (e.metaKey || e.ctrlKey || e.altKey || t.closest('input, textarea, select, [contenteditable]'))
		return;
	const go = (uid: number | null) => uid && nav({ m: uid }, true);
	const actions: Record<string, () => void> = {
		j: () => go(neighbour(1) ?? (openUid ? null : (rows[0]?.msg.uid ?? null))),
		ArrowDown: () => go(neighbour(1) ?? (openUid ? null : (rows[0]?.msg.uid ?? null))),
		k: () => go(neighbour(-1)),
		ArrowUp: () => go(neighbour(-1)),
		r: () => respond('reply'),
		a: () => respond('all'),
		f: () => respond('forward'),
		c: () => goto('/mail/compose'),
		s: () => openRow && setFlag('flagged', !openRow.flags.flagged),
		u: () => {
			setFlag('seen', false);
			nav({ m: null });
		},
		'#': () => remove('delete'),
		x: () => {
			const uid = focusedUid ?? openUid;
			if (uid) selected.has(uid) ? selected.delete(uid) : selected.add(uid);
		},
		Delete: () => remove('delete'),
		'!': () => remove(inJunk ? 'notjunk' : 'junk'),
		e: () => !inArchive && remove('archive'),
		m: () => toggleMute(),
		l: () => listPost && respond('list'),
		'?': () => (help = true),
		b: () => {
			if (!brand.scheduling) return;
			if (inSnoozed) remove('unsnooze');
			else document.querySelector<HTMLButtonElement>('.snooze .trigger')?.click();
		},
		'/': () => searchEl?.focus(),
		Escape: () => (help ? (help = false) : selected.size ? selected.clear() : nav({ m: null }))
	};
	const act = actions[e.key];
	if (act) {
		e.preventDefault();
		act();
	}
}
</script>

<svelte:window onkeydown={onkey} />

{#if help}
	<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
	<div class="help-scrim" onclick={() => (help = false)}>
		<div class="help" role="dialog" tabindex="-1" aria-modal="true" aria-label="Keyboard shortcuts" onclick={(e) => e.stopPropagation()}>
			<div class="help-head">
				<h2>Keyboard shortcuts</h2>
				<!-- svelte-ignore a11y_autofocus -->
				<button class="icon-btn" aria-label="Close" autofocus onclick={() => (help = false)}><Icon name="x" /></button>
			</div>
			<dl>
				{#each SHORTCUTS as [k, what] (k)}
					<dt><kbd>{k}</kbd></dt>
					<dd>{what}</dd>
				{/each}
			</dl>
		</div>
	</div>
{/if}
<svelte:head><title>{pageTitle(`${current?.name ?? 'Mail'}${current?.unread ? ` (${current.unread})` : ''}`)}</title></svelte:head>

<div class="mail" class:reading={openUid !== null}>
	<section class="list" aria-label="Messages" id="messages" tabindex="-1">
		{#if selected.size}
			<div class="bar">
				<input type="checkbox" checked={allSelected} onchange={selectAll} aria-label="Select all" />
				<span class="sel">{selected.size} selected</span>
				<button class="icon-btn wide" title="Mark read" onclick={() => setFlag('seen', true)}><Icon name="mailOpen" /></button>
				<button class="icon-btn wide" title="Mark unread" onclick={() => setFlag('seen', false)}><Icon name="mail" /></button>
				<button class="icon-btn wide" title="Star" onclick={() => setFlag('flagged', true)}><Icon name="star" /></button>
				<select class="move wide" onchange={moveTo} aria-label="Move to folder">
					<option value="">Move to…</option>
					{#each moveTargets as f (f.path)}<option value={f.path}>{f.name}</option>{/each}
				</select>
				{#if !inArchive}
					<button class="icon-btn" title="Archive (e)" onclick={() => remove('archive')}><Icon name="archive" /></button>
				{/if}
				{#if brand.scheduling}
					{#if inSnoozed}
						<button class="icon-btn wide" title="Unsnooze (b)" onclick={() => remove('unsnooze')}><Icon name="inbox" /></button>
					{:else}
						<span class="snooze wide"><Menu label="Snooze (b)" items={snoozeItems}>{#snippet trigger()}<Icon name="clock" />{/snippet}</Menu></span>
					{/if}
				{/if}
				{#if inJunk}
					<button class="icon-btn wide" title="Not junk (!)" onclick={() => remove('notjunk')}><Icon name="notJunk" /></button>
				{:else if specialPath('junk')}
					<button class="icon-btn wide" title="Junk (!)" onclick={() => remove('junk')}><Icon name="junk" /></button>
				{/if}
				<button class="icon-btn danger" title="Delete (#)" onclick={() => remove('delete')}><Icon name="trash" /></button>
				<span class="grow"></span>
				<span class="label-menu wide"><Menu label="Label" items={labelItems}>{#snippet trigger()}<Icon name="tag" />{/snippet}</Menu></span>
				<a class="icon-btn wide" href={exportUrl} download title="Download selected" aria-label="Download selected"><Icon name="download" /></a>
				{#if narrow}
					<Menu label="More actions" items={bulkPhoneItems}>{#snippet trigger()}<Icon name="more" />{/snippet}</Menu>
				{/if}
				<button class="icon-btn" title="Clear selection" onclick={() => selected.clear()}><Icon name="x" /></button>
			</div>
		{:else}
			<div class="bar">
				{#if (loading || refreshing) && (allMode ? !!hits : rows.length > 0)}<span class="progress-line"></span>{/if}
				<button class="icon-btn menu" aria-label="Folders" onclick={() => (app.drawer = true)}><Icon name="menu" /></button>
				<form class="search" role="search" onsubmit={search}>
					<Icon name="search" size={16} />
					<input
						bind:this={searchEl}
						bind:value={searchInput}
						type="search"
						placeholder="Search {current?.name ?? 'mail'}"
						aria-label="Search"
					/>
					<button
						type="button"
						class="adv-btn"
						class:on={advanced}
						title="Search options"
						aria-label="Search options"
						aria-expanded={advanced}
						onclick={() => (advanced = !advanced)}><Icon name="sliders" size={16} /></button
					>
				</form>
				<span class="sort" class:on={sorted}>
					<Menu label="Sort messages" items={sortItems}>
						{#snippet trigger()}<Icon name="sort" />{/snippet}
					</Menu>
				</span>
				<button
					class="icon-btn"
					class:on={conversations}
					title={conversations ? 'Conversations on' : 'Conversations off'}
					aria-pressed={conversations}
					onclick={toggleConversations}><Icon name="replyAll" /></button
				>
				<button class="icon-btn" title="Refresh" onclick={() => app.changed++}>
					<Icon name="refresh" />
				</button>
			</div>
		{/if}

		{#if advanced}
			<form class="advanced" onsubmit={advancedSearch} aria-label="Search options">
				<label><span>From</span><input bind:value={adv.from} placeholder="name or address" /></label>
				<label><span>To</span><input bind:value={adv.to} /></label>
				<label><span>Subject</span><input bind:value={adv.subject} /></label>
				<label><span>Has the words</span><input bind:value={adv.words} /></label>
				<div class="two">
					<label><span>After</span><input type="date" bind:value={adv.after} /></label>
					<label><span>Before</span><input type="date" bind:value={adv.before} /></label>
				</div>
				<div class="two">
					<label><span>Larger than (MB)</span><input type="number" min="0" step="0.5" bind:value={adv.larger} /></label>
					<label
						><span>Label</span>
						<select bind:value={adv.label}>
							<option value="">Any</option>
							{#each allLabels() as l (l.n)}<option value={l.name}>{l.name}</option>{/each}
						</select></label
					>
				</div>
				<label class="adv-check"><input type="checkbox" bind:checked={adv.attachment} /> Has attachment</label>
				<p class="tip">Tip: these work in the search box too — from:, to:, subject:, has:attachment, is:unread, after:2026-01-31, larger:5M, label:Work</p>
				<div class="adv-actions">
					<button class="btn primary" type="submit">Search</button>
					<button class="btn" type="button" onclick={() => (advanced = false)}>Cancel</button>
				</div>
			</form>
		{/if}

		<div class="filters" role="group" aria-label="Show">
			{#each [['', 'All'], ['unread', 'Unread'], ['flagged', 'Starred']] as [v, label] (v)}
				<button class:on={filter === v} aria-pressed={filter === v} onclick={() => nav({ filter: v || null, p: null, m: null })}
					>{label}</button
				>
			{/each}
		</div>

		{#if query}
			<div class="searching">
				<span>
					Results for “{query}”
					{#if allMode && hits}in all folders ({hits.hits.length}{hits.truncated ? '+' : ''}){/if}
				</span>
				<label class="scope">
					<input type="checkbox" checked={allMode} onchange={(e) => setScope(e.currentTarget.checked)} />
					All folders
				</label>
				<button class="link" onclick={() => nav({ q: null, p: null, scope: null, m: null })}>Clear</button>
			</div>
		{/if}

		{#if allMode}
			<ul class="rows hits" aria-busy={loading}>
				{#each hits?.hits ?? [] as h (`${h.folder}/${h.message.uid}`)}
					{@const m = h.message}
					<li class:unread={!m.flags.seen} class:active={h.folder === folder && m.uid === openUid}>
						<button class="row" onclick={() => nav({ f: h.folder, m: m.uid })}>
							<span class="who">{display(m.from) || '—'}</span>
							<span class="subject">{m.subject || '(no subject)'}</span>
							<span class="date">{shortDate(m.date)}</span>
						</button>
						<span class="icons">
							<span class="in-folder">{folderName(h.folder)}</span>
							{#if m.has_attachments}<Icon name="clip" size={14} />{/if}
							{#if m.flags.flagged}<span class="star on"><Icon name="star" size={15} filled /></span>{/if}
						</span>
					</li>
				{:else}
					{#if loading}
						<li class="sk-wrap"><Skeleton kind="rows" count={6} /></li>
					{:else}
						<li class="empty">Nothing matches your search in any folder.</li>
					{/if}
				{/each}
				{#if hits?.truncated}
					<li class="empty">Showing the newest {hits.hits.length}. Refine the search to see older ones.</li>
				{/if}
			</ul>
		{:else}

		<ul
			class="rows"
			aria-busy={loading}
			aria-label="{current?.name ?? 'Messages'}"
			use:pullToRefresh={{ run: () => app.changed++, busy: loading || refreshing }}
		>
			{#each rows as r (r.msg.uid)}
				{@const m = r.msg}
				<li
					use:swipe={swipeFor(r)}
					data-uid={m.uid}
					draggable="true"
					ondragstart={(e) => dragStart(e, m)}
					ondragend={() => (app.drag = null)}
					class:unread={r.unread}
					class:active={m.uid === openUid}
					class:checked={selected.has(m.uid)}
					class:child={r.child}
				>
					<button
						class="row"
						onclick={() => open(m)}
						onfocus={() => (focusedUid = m.uid)}
						onkeydown={rowKeys}
						tabindex={m.uid === tabStop ? 0 : -1}
						aria-current={m.uid === openUid ? 'true' : undefined}
						aria-label={rowLabel(r)}
					>
						<span class="who">
							{#if showRecipient}To: {m.to.map(display).join(', ') || '—'}{:else}{display(m.from) || '—'}{/if}
						</span>
						<span class="subject"
							>{#if m.priority <= 2}<span class="prio" title="High priority">!</span>{/if}{#each labelsOf(m.flags.labels) as l (l.n)}<span
									class="dot"
									style:background={l.color}
									title={l.name}
								></span>{/each}{m.subject || '(no subject)'}</span
						>
						<span class="date">{shortDate(m.date)}</span>
					</button>
					<input
						class="check"
						type="checkbox"
						checked={selected.has(m.uid)}
						onclick={(e) => toggleSelect(m.uid, e)}
						aria-label="Select message"
						tabindex="-1"
					/>
					<span class="icons">
						{#if r.count > 1}
							<button
								class="count"
								tabindex="-1"
								title={expanded.has(m.thread_key) ? 'Collapse' : 'Show conversation'}
								onclick={() =>
									expanded.has(m.thread_key) ? expanded.delete(m.thread_key) : expanded.add(m.thread_key)}
								>{r.count}</button
							>
						{/if}
						{#if inSnoozed && snoozedUntil[m.uid]}<span class="until" title="Comes back then"><Icon name="clock" size={12} /> {when(snoozedUntil[m.uid])}</span>{/if}
						{#if m.has_attachments}<Icon name="clip" size={14} />{/if}
						{#if m.flags.answered}<Icon name="reply" size={14} />{/if}
						<button
							class="star"
							class:on={m.flags.flagged}
							tabindex="-1"
							aria-label={m.flags.flagged ? 'Unstar' : 'Star'}
							onclick={() => setFlag('flagged', !m.flags.flagged, [m.uid])}
						>
							<Icon name="star" size={15} filled={m.flags.flagged} />
						</button>
					</span>
				</li>
			{:else}
				{#if loading}
					<li class="sk-wrap"><Skeleton kind="rows" count={9} /></li>
				{:else}
					<li class="empty">{query
							? 'Nothing matches your search.'
							: filter === 'unread'
								? 'No unread messages.'
								: filter === 'flagged'
									? 'No starred messages.'
									: 'No messages here.'}</li>
				{/if}
			{/each}
		</ul>
		{/if}

		{#if !allMode && list && list.total > list.page_size}
			<div class="pager">
				<span>{(pageNo - 1) * list.page_size + 1}–{Math.min(pageNo * list.page_size, list.total)} of {list.total}</span>
				<button class="icon-btn" aria-label="Newer" disabled={pageNo <= 1} onclick={() => nav({ p: pageNo - 1, m: null })}>
					<Icon name="back" />
				</button>
				<button class="icon-btn" aria-label="Older" disabled={pageNo >= lastPage} onclick={() => nav({ p: pageNo + 1, m: null })}>
					<Icon name="chevron" />
				</button>
			</div>
		{/if}
	</section>

	<section class="reader" aria-label="Message">
		{#if openUid}
			<div class="bar">
				<button class="icon-btn back" aria-label="Back to list" onclick={() => nav({ m: null })}><Icon name="back" /></button>
				<button class="btn reply" onclick={() => respond('reply')} aria-label="Reply"
					><Icon name="reply" size={16} /> <span>Reply</span></button
				>
				<button class="icon-btn wide" title="Reply all (a)" onclick={() => respond('all')}><Icon name="replyAll" /></button>
				<span class="fwd wide"><Menu label="Forward" items={forwardItems} align="left">{#snippet trigger()}<Icon name="forward" />{/snippet}</Menu></span>
				<span class="grow"></span>
				{#if openRow}
					<button
						class="icon-btn star wide"
						class:on={openRow.flags.flagged}
						title="Star (s)"
						onclick={() => setFlag('flagged', !openRow.flags.flagged, [openRow.uid])}
						><Icon name="star" filled={openRow.flags.flagged} /></button
					>
				{/if}
				<button
					class="icon-btn wide"
					title="Mark unread (u)"
					onclick={() => {
						setFlag('seen', false, [openUid]);
						nav({ m: null });
					}}><Icon name="mail" /></button
				>
				<select class="move wide" onchange={moveTo} aria-label="Move to folder">
					<option value="">Move…</option>
					{#each moveTargets as f (f.path)}<option value={f.path}>{f.name}</option>{/each}
				</select>
				{#if !inArchive}
					<button class="icon-btn" title="Archive (e)" onclick={() => remove('archive')}><Icon name="archive" /></button>
				{/if}
				{#if brand.scheduling}
					{#if inSnoozed}
						<button class="icon-btn wide" title="Unsnooze (b)" onclick={() => remove('unsnooze')}><Icon name="inbox" /></button>
					{:else}
						<span class="snooze wide"><Menu label="Snooze (b)" items={snoozeItems}>{#snippet trigger()}<Icon name="clock" />{/snippet}</Menu></span>
					{/if}
				{/if}
				{#if inJunk}
					<button class="btn notjunk wide" title="Not junk (!)" onclick={() => remove('notjunk')}
						><Icon name="notJunk" size={16} /> <span>Not junk</span></button
					>
				{:else if specialPath('junk')}
					<button class="icon-btn wide" title="Junk (!)" onclick={() => remove('junk')}><Icon name="junk" /></button>
				{/if}
				<span class="label-menu wide"><Menu label="Label" items={labelItems}>{#snippet trigger()}<Icon name="tag" />{/snippet}</Menu></span>
				<button class="icon-btn danger" title="Delete (#)" onclick={() => remove('delete')}><Icon name="trash" /></button>
				<Menu
					label="More actions"
					items={[
						...(!narrow && listPost ? [{ label: `Reply to list (l)`, run: () => respond('list') }, 'separator' as const] : []),
						...readerPhoneItems,
						{ label: 'Print', run: () => window.open(messageUrl('print'), '_blank', 'noopener') },
						{ label: 'View source', run: () => window.open(messageUrl('raw'), '_blank', 'noopener') },
						{ label: 'Download (.eml)', run: () => (location.href = messageUrl('raw', { download: 1 })) },
						{ label: 'Print conversation', run: () => window.open(`/api/thread/print?${qs({ folder, uid: openUid })}`, '_blank', 'noopener') },
						'separator',
						{ label: 'Redirect…', run: () => (redirecting = '') },
						...(brand.filters
							? [
									{ label: isMuted ? 'Unmute conversation (m)' : 'Mute conversation (m)', run: toggleMute },
									openRow?.from && blocked.has(openRow.from.email.toLowerCase())
										? { label: `Unblock ${display(openRow.from)}`, run: unblock }
										: { label: `Block ${openRow?.from ? display(openRow.from) : 'sender'}…`, run: block, danger: true },
									{ label: 'Filter messages like this…', run: filterLike }
								]
							: [])
					]}
				>
					{#snippet trigger()}<Icon name="more" />{/snippet}
				</Menu>
			</div>
			{#if snoozePick !== null}
				<form class="pick" onsubmit={pickedSnooze}>
					<label
						><span>Snooze until</span>
						<!-- svelte-ignore a11y_autofocus -->
						<input type="datetime-local" bind:value={snoozePick} required autofocus /></label
					>
					<button class="btn primary" type="submit">Snooze</button>
					<button class="btn" type="button" onclick={() => (snoozePick = null)}>Cancel</button>
				</form>
			{/if}
			{#if redirecting !== null}
				<form class="pick redirect" onsubmit={redirect}>
					<span class="lbl">Redirect to</span>
					<div class="rcpt"><RecipientInput bind:value={redirecting} label="Redirect to" /></div>
					<button class="btn primary" type="submit">Redirect</button>
					<button class="btn" type="button" onclick={() => (redirecting = null)}>Cancel</button>
					<p class="tip">Sent on unchanged, as if it came to them directly; replies go to the original sender.</p>
				</form>
			{/if}
			{#if openRow && openRow.flags.labels}
				<div class="label-chips">
					{#each labelsOf(openRow.flags.labels) as l (l.n)}
						<a class="chip" style:--c={l.color} href="/mail?{qs({ f: folder, q: `label:${quoted(l.name)}`, scope: 'all' })}"
							><span class="dot" style:background={l.color}></span>{l.name}</a
						>
					{/each}
				</div>
			{/if}
			{#if isMuted}
				<div class="snoozed-note">
					<Icon name="bell" size={15} /> This conversation is muted: new replies skip your Inbox.
					<button class="link" onclick={toggleMute}>Unmute</button>
				</div>
			{/if}
			{#if inSnoozed && snoozedUntil[openUid]}
				<div class="snoozed-note">
					<Icon name="clock" size={15} /> Snoozed until {when(snoozedUntil[openUid])}. It comes back to your Inbox then.
				</div>
			{/if}
			{#key `${folder}/${openUid}`}
				<Conversation {folder} uid={openUid} />
				<MessageView {folder} uid={openUid} {onloaded} />
			{/key}
		{:else}
			<div class="nothing">
				<Icon name="mail" size={40} />
				<p>Select a message to read it</p>
				<p class="keys">j / k to move · r reply · c compose · / search</p>
			</div>
		{/if}
	</section>
</div>

<style>
	.mail {
		flex: 1;
		display: flex;
		min-width: 0;
	}
	.list {
		width: 420px;
		flex: none;
		display: flex;
		flex-direction: column;
		border-right: 1px solid var(--border);
		min-height: 0;
	}
	.reader {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
	}
	.bar {
		display: flex;
		align-items: center;
		gap: 4px;
		height: 52px;
		flex: none;
		padding: 0 10px;
		border-bottom: 1px solid var(--border);
	}
	.bar {
		position: relative;
	}
	.rows li.sk-wrap,
	.rows li.sk-wrap:hover {
		border: 0;
		background: none;
	}
	.grow {
		flex: 1;
	}
	.sel {
		margin: 0 8px 0 4px;
		font-weight: 600;
		white-space: nowrap;
	}
	.search {
		flex: 1;
		min-width: 0;
		display: flex;
		align-items: center;
		gap: 8px;
		height: 34px;
		padding: 0 10px;
		border-radius: var(--radius);
		background: var(--bg-soft);
		color: var(--text-faint);
	}
	.search:focus-within {
		box-shadow: 0 0 0 2px var(--accent);
	}
	.search input {
		flex: 1;
		min-width: 0;
		border: 0;
		outline: none;
		background: none;
		color: var(--text);
	}
	.move {
		height: 32px;
		max-width: 110px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg);
		padding: 0 6px;
	}
	.icon-btn.on,
	.sort.on :global(.trigger) {
		color: var(--accent);
	}
	.help-scrim {
		position: fixed;
		inset: 0;
		z-index: 100;
		display: grid;
		place-items: center;
		padding: 16px;
		background: rgb(0 0 0 / 0.4);
	}
	.help {
		width: min(520px, 100%);
		max-height: calc(100vh - 32px);
		overflow-y: auto;
		padding: 18px 22px;
		border-radius: 12px;
		background: var(--bg);
		box-shadow: var(--shadow);
	}
	.help-head {
		display: flex;
		align-items: center;
		justify-content: space-between;
		margin-bottom: 10px;
	}
	.help h2 {
		margin: 0;
		font-size: 16px;
	}
	.help dl {
		display: grid;
		grid-template-columns: max-content 1fr;
		gap: 8px 16px;
		margin: 0;
	}
	.help dt,
	.help dd {
		margin: 0;
	}
	.help kbd {
		padding: 1px 7px;
		border: 1px solid var(--border);
		border-bottom-width: 2px;
		border-radius: 6px;
		background: var(--bg-soft);
		font: 12.5px var(--mono);
	}
	.dot {
		display: inline-block;
		width: 8px;
		height: 8px;
		margin-right: 5px;
		border-radius: 50%;
		vertical-align: 1px;
	}
	.prio {
		margin-right: 5px;
		color: var(--danger);
		font-weight: 800;
	}
	.label-chips {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
		padding: 10px 24px 0;
	}
	.chip {
		display: inline-flex;
		align-items: center;
		height: 24px;
		padding: 0 10px;
		border: 1px solid var(--border);
		border-radius: 12px;
		font-size: 12px;
		font-weight: 600;
		color: var(--text-soft);
		text-decoration: none;
	}
	.chip:hover {
		border-color: var(--c);
	}
	.adv-btn {
		display: grid;
		place-items: center;
		width: 26px;
		height: 26px;
		border: 0;
		border-radius: 6px;
		background: none;
		color: var(--text-faint);
	}
	.adv-btn:hover,
	.adv-btn.on {
		color: var(--accent);
		background: var(--bg-hover);
	}
	.advanced {
		display: flex;
		flex-direction: column;
		gap: 8px;
		padding: 12px 16px;
		border-bottom: 1px solid var(--border);
		background: var(--bg-soft);
		font-size: 13px;
	}
	.advanced label {
		display: flex;
		align-items: center;
		gap: 8px;
		color: var(--text-soft);
	}
	.advanced label > span {
		flex: none;
		width: 96px;
	}
	.advanced input:not([type='checkbox']),
	.advanced select {
		flex: 1;
		min-width: 0;
		height: 30px;
		padding: 0 8px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg);
		color: var(--text);
	}
	.advanced .two {
		display: flex;
		gap: 10px;
	}
	.advanced .two label {
		flex: 1;
		min-width: 0;
	}
	.advanced .two label > span {
		width: auto;
	}
	.advanced .adv-check {
		gap: 6px;
	}
	.tip {
		margin: 0;
		font-size: 12px;
		color: var(--text-faint);
	}
	.adv-actions {
		display: flex;
		gap: 8px;
	}
	.redirect .lbl {
		align-self: center;
		font-size: 13px;
		color: var(--text-soft);
	}
	.redirect .rcpt {
		flex: 1;
		min-width: 180px;
		padding: 0 8px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg);
	}
	.redirect .rcpt :global(input) {
		height: 34px;
	}
	.redirect .tip {
		width: 100%;
	}
	.until {
		display: inline-flex;
		align-items: center;
		gap: 3px;
		font-size: 11px;
		font-weight: 600;
		color: var(--accent);
	}
	.snoozed-note {
		display: flex;
		align-items: center;
		gap: 6px;
		padding: 8px 24px;
		font-size: 13px;
		color: var(--text-soft);
		background: var(--accent-soft);
	}
	.pick {
		display: flex;
		align-items: flex-end;
		flex-wrap: wrap;
		gap: 8px;
		padding: 10px 16px;
		border-bottom: 1px solid var(--border);
		background: var(--bg-soft);
	}
	.pick label {
		display: flex;
		flex-direction: column;
		gap: 4px;
		font-size: 13px;
		color: var(--text-soft);
	}
	.pick input {
		height: 34px;
		padding: 0 8px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg);
		color: var(--text);
	}
	.notjunk {
		height: 32px;
		padding: 0 10px;
		gap: 6px;
		white-space: nowrap;
	}
	.icon-btn.danger:hover {
		color: var(--danger);
	}
	.menu,
	.back {
		display: none;
	}
	.filters {
		display: flex;
		gap: 4px;
		padding: 6px 10px;
		border-bottom: 1px solid var(--border);
	}
	.filters button {
		height: 26px;
		padding: 0 10px;
		border: 1px solid transparent;
		border-radius: 13px;
		background: none;
		color: var(--text-soft);
		font-size: 12.5px;
		font-weight: 500;
	}
	.filters button:hover {
		background: var(--bg-hover);
	}
	.filters button.on {
		border-color: var(--accent);
		background: var(--accent-soft);
		color: var(--accent);
	}
	.searching {
		display: flex;
		align-items: center;
		gap: 10px;
		flex-wrap: wrap;
	}
	.searching span {
		flex: 1;
	}
	.scope {
		display: flex;
		align-items: center;
		gap: 4px;
		cursor: pointer;
		white-space: nowrap;
	}
	.hits .row {
		padding-left: 16px;
	}
	.in-folder {
		padding: 1px 7px;
		border-radius: 9px;
		background: var(--bg-active);
		color: var(--text-soft);
		font-size: 11px;
		font-weight: 600;
		max-width: 120px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.searching {
		padding: 8px 16px;
		font-size: 13px;
		color: var(--text-soft);
		background: var(--bg-soft);
		border-bottom: 1px solid var(--border);
	}
	.link {
		border: 0;
		background: none;
		color: var(--accent);
		font-weight: 600;
		padding: 0 4px;
	}
	.rows {
		list-style: none;
		margin: 0;
		padding: 0;
		overflow-y: auto;
		flex: 1;
	}
	.rows li {
		position: relative;
		border-bottom: 1px solid var(--border);
	}
	/* Swipe (lib/swipe.ts): the row slides over a coloured band naming the action. */
	.rows li:global(.swiping) {
		overflow: hidden;
		background: var(--accent) !important;
	}
	.rows li:global(.swiping[data-swipe-tone='danger']) {
		background: var(--danger) !important;
	}
	.rows li:global(.swiping[data-swipe-tone='neutral']) {
		background: var(--text-soft) !important;
	}
	.rows li:global(.swiping)::after {
		content: attr(data-swipe-label);
		position: absolute;
		top: 0;
		bottom: 0;
		display: flex;
		align-items: center;
		padding: 0 22px;
		color: var(--bg);
		font-weight: 600;
		opacity: 0.75;
		transition: opacity 0.1s;
	}
	.rows li:global(.swipe-armed)::after {
		opacity: 1;
	}
	.rows li:global(.swiping[data-swipe-side='left'])::after {
		right: 0;
	}
	.rows li:global(.swiping[data-swipe-side='right'])::after {
		left: 0;
	}
	.rows li:global(.swiping) > * {
		transform: translateX(var(--swipe, 0));
		z-index: 1;
	}
	.rows li:global(.swiping) > .row {
		position: relative;
		background: var(--bg);
	}
	.rows li:global(.swipe-anim) > * {
		transition: transform 0.17s ease-out;
	}
	/* Pull to refresh: the list moves down under a hint. */
	.rows {
		position: relative;
		overscroll-behavior-y: contain;
	}
	.rows:global(.pulling) > li:first-child,
	.rows:global(.pull-release) > li:first-child {
		margin-top: var(--pull, 0);
	}
	.rows:global(.pull-release) > li:first-child {
		transition: margin-top 0.2s;
	}
	.rows:global(.pulling)::before {
		content: '↓  Pull to refresh';
		position: absolute;
		top: 0;
		left: 0;
		right: 0;
		height: var(--pull, 0);
		display: flex;
		align-items: center;
		justify-content: center;
		overflow: hidden;
		font-size: 12.5px;
		color: var(--text-faint);
	}
	.rows:global(.pull-armed)::before {
		content: '↻  Release to refresh';
		color: var(--accent);
	}
	.rows li:hover {
		background: var(--bg-hover);
	}
	.rows li.active {
		background: var(--bg-active);
	}
	.rows li.checked {
		background: var(--accent-soft);
	}
	.row {
		display: grid;
		grid-template-columns: 1fr auto;
		grid-template-areas: 'who date' 'subject subject';
		gap: 2px 8px;
		width: 100%;
		padding: 10px 16px 10px 40px;
		border: 0;
		background: none;
		text-align: left;
		color: var(--text-soft);
	}
	.child .row {
		padding-left: 56px;
	}
	.who,
	.subject {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.who {
		grid-area: who;
		color: var(--text);
		padding-right: 70px;
	}
	.subject {
		grid-area: subject;
		padding-right: 56px;
	}
	.date {
		grid-area: date;
		font-size: 12px;
		color: var(--text-faint);
	}
	.unread .who,
	.unread .subject {
		font-weight: 650;
		color: var(--text);
	}
	.unread::before {
		content: '';
		position: absolute;
		left: 0;
		top: 0;
		bottom: 0;
		width: 3px;
		background: var(--accent);
	}
	.check {
		position: absolute;
		left: 14px;
		top: 13px;
		margin: 0;
	}
	.icons {
		position: absolute;
		right: 12px;
		bottom: 8px;
		display: flex;
		align-items: center;
		gap: 6px;
		color: var(--text-faint);
	}
	.count {
		min-width: 20px;
		height: 18px;
		padding: 0 5px;
		border: 1px solid var(--border);
		border-radius: 9px;
		background: var(--bg);
		font-size: 11px;
		font-weight: 700;
		color: var(--text-soft);
	}
	.star {
		display: grid;
		place-items: center;
		border: 0;
		background: none;
		padding: 2px;
		color: var(--text-faint);
	}
	.star.on {
		color: var(--star);
	}
	.empty {
		padding: 48px 16px;
		text-align: center;
		color: var(--text-faint);
		border: 0 !important;
		background: none !important;
	}
	.pager {
		display: flex;
		align-items: center;
		justify-content: flex-end;
		gap: 4px;
		padding: 6px 10px;
		border-top: 1px solid var(--border);
		font-size: 12.5px;
		color: var(--text-soft);
	}
	.pager span {
		margin-right: 6px;
	}
	.nothing {
		flex: 1;
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		color: var(--text-faint);
	}
	.nothing p {
		margin: 8px 0 0;
	}
	.keys {
		font-size: 12px;
	}
	@media (max-width: 1100px) {
		.list {
			width: 340px;
		}
	}
	@media (max-width: 760px) {
		.list {
			width: 100%;
			border-right: 0;
		}
		.reader {
			display: none;
		}
		.reading .list {
			display: none;
		}
		.reading .reader {
			display: flex;
		}
		.menu,
		.back {
			display: inline-grid;
		}
		.reader .bar {
			gap: 0;
			padding: 0 4px;
			overflow-x: auto;
			scrollbar-width: none;
		}
		.reply {
			padding: 0 8px;
		}
		.reply span,
		.notjunk span {
			display: none;
		}
		/* The rest is in the More menu (readerPhoneItems / bulkPhoneItems). */
		.bar .wide {
			display: none;
		}
		.bar {
			padding: 0 6px;
			gap: 2px;
		}
		.search input {
			min-width: 0;
			width: 100%;
		}
	}
</style>

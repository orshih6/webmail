<script lang="ts" module>
import { api as moduleApi, qs as moduleQs } from '$lib/api/client';
import type { MessageDetail as Detail } from '$lib/api/types/MessageDetail';

/** Recently opened (or prefetched) messages for this tab: shown instantly, then
 *  re-checked with the server. Content can't change under a UID; flags can, which the
 *  re-check brings in. Cleared on sign-out. */
const cache = new Map<string, Detail>();
const CACHE_MAX = 50;
const keyOf = (folder: string, uid: number, images: boolean) =>
	`${folder}\n${uid}\n${images ? 1 : 0}`;

function remember(k: string, d: Detail) {
	cache.delete(k);
	cache.set(k, d);
	if (cache.size > CACHE_MAX) cache.delete(cache.keys().next().value as string);
}

export function forgetMessages() {
	cache.clear();
}

const inflight = new Set<string>();
/** Warms the cache for a message the user is likely to open next. Never marks it read. */
export function prefetchMessage(folder: string, uid: number) {
	const k = keyOf(folder, uid, false);
	if (cache.has(k) || inflight.has(k)) return;
	inflight.add(k);
	moduleApi<Detail>('GET', `/message?${moduleQs({ folder, uid })}`)
		.then((d) => remember(k, d))
		.catch(() => {}) // a prefetch never bothers the user
		.finally(() => inflight.delete(k));
}
</script>

<script lang="ts">
import { ApiError, api, get, qs } from '$lib/api/client';
import type { MessageDetail } from '$lib/api/types/MessageDetail';
import { display, fullList, linkify, longDate, size } from '$lib/format';
import { app, fail, toast } from '$lib/state.svelte';
import type { Prefs } from '$lib/api/types/Prefs';
import type { Invite } from '$lib/api/types/Invite';
import type { InviteReply } from '$lib/api/types/InviteReply';
import type { UnsubscribeResult } from '$lib/api/types/UnsubscribeResult';
import Icon from './Icon.svelte';
import Skeleton from './Skeleton.svelte';

let {
	folder,
	uid,
	onloaded
}: { folder: string; uid: number; onloaded?: (d: MessageDetail) => void } = $props();

let detail = $state<MessageDetail | null>(null);
let loading = $state(true);
let images = $state(false);

$effect(() => {
	const key = { folder, uid, images };
	const k = keyOf(key.folder, key.uid, key.images);
	let cancelled = false;

	// Mark read only once it is on screen, after the delay the user chose (Settings →
	// "Mark messages as read"; -1 = never) — and not at all if the reader has gone by then
	// (e.g. "mark unread" pressed, or the next message opened).
	let readTimer: ReturnType<typeof setTimeout> | undefined;
	const markRead = () => {
		if (cancelled || !detail || detail.flags.seen) return;
		detail.flags.seen = true;
		const c = cache.get(k);
		if (c) c.flags.seen = true;
		api('POST', '/messages/flag', {
			folder: key.folder,
			uids: [key.uid],
			flag: 'seen',
			value: true
		}).catch(() => {});
		onloaded?.(detail);
	};
	const show = (d: MessageDetail) => {
		if (cancelled) return;
		detail = d;
		onloaded?.(d);
		const delay = app.prefs.mark_read_seconds;
		if (d.flags.seen || delay < 0 || readTimer) return;
		if (delay === 0) markRead();
		else readTimer = setTimeout(markRead, delay * 1000);
	};

	const hit = cache.get(k);
	if (hit) show(hit);
	loading = !hit;
	const abort = new AbortController();
	get<MessageDetail>(
		`/message?${qs({ folder: key.folder, uid: key.uid, images: key.images ? 1 : undefined })}`,
		abort.signal
	)
		.then((d) => {
			if (hit) d.flags.seen = d.flags.seen || hit.flags.seen; // our own mark may be in flight
			remember(k, d);
			// Re-render only if something actually changed (flags, typically).
			if (!hit || JSON.stringify(hit) !== JSON.stringify(d)) show(d);
		})
		.catch((e) => {
			// Gone on the server (deleted elsewhere): drop the cached copy, don't keep showing it.
			const gone = e instanceof ApiError && e.status === 404;
			if (gone) cache.delete(k);
			if (cancelled) return;
			if (gone) detail = null;
			if (!hit || gone) fail(e);
		})
		.finally(() => !cancelled && (loading = false));
	return () => {
		cancelled = true;
		clearTimeout(readTimer);
		abort.abort();
	};
});

let added = $state(false);
async function addSender() {
	if (!detail?.from) return;
	try {
		await api('POST', '/contacts', {
			id: null,
			name: detail.from.name ?? '',
			email: detail.from.email
		});
		added = true;
		toast(`${display(detail.from)} added to contacts`);
	} catch (e) {
		fail(e);
	}
}

/** "Always show images from this sender": a saved contact, and (if images were never shown
 *  automatically) the "from contacts" preference, which the server applies on every open. */
async function trustSender() {
	const from = detail?.from;
	if (!from) return;
	try {
		await api('POST', '/contacts', { id: null, name: from.name ?? '', email: from.email });
		added = true;
		if (app.prefs.remote_images === 'never') {
			app.prefs = await api<Prefs>('POST', '/prefs', { ...app.prefs, remote_images: 'contacts' });
		}
		images = true;
		toast(`Images from ${display(from)} will always load. Change this in Settings.`);
	} catch (e) {
		fail(e);
	}
}

// ---- Read receipts ------------------------------------------------------------------------
/** Ask only in mail others sent (not your own Sent/Drafts copies), and only once. */
const askReceipt = $derived.by(() => {
	if (!detail?.receipt_to || detail.flags.mdn_sent) return false;
	const special = app.folders.find((f) => f.path === folder)?.special;
	return special !== 'sent' && special !== 'drafts';
});
let receiptBusy = $state(false);

/** Settings → "When a message asks for a read receipt", for this sender. */
const receiptPolicy = $derived.by((): 'send' | 'ignore' | 'ask' => {
	const contact = !!detail?.sender_is_contact;
	switch (app.prefs.receipts) {
		case 'always':
			return 'send';
		case 'ignore':
			return 'ignore';
		case 'contacts_else_ask':
			return contact ? 'send' : 'ask';
		case 'contacts_else_ignore':
			return contact ? 'send' : 'ignore';
		default:
			return 'ask';
	}
});
// Send by itself when the user chose that — only now that the message is on screen, and
// once (the server refuses a second one: $MDNSent).
let autoReceipt = '';
$effect(() => {
	if (!askReceipt || receiptPolicy !== 'send' || receiptBusy) return;
	const k = `${folder}/${uid}`;
	if (autoReceipt === k) return;
	autoReceipt = k;
	answerReceipt(true);
});

// ---- Contact cards attached (.vcf) -----------------------------------------------------------
let cardsAdded = $state('');
async function importCards() {
	if (!detail) return;
	try {
		let n = 0;
		for (const index of new Set(detail.cards.map((c) => c.index))) {
			const r = await api<{ imported: number }>('POST', '/contacts/import-attachment', { folder, uid, index });
			n += r.imported;
		}
		cardsAdded = `${folder}/${uid}`;
		toast(n === 1 ? `${detail.cards[0].name || detail.cards[0].email} added to contacts` : `${n} contacts added`);
	} catch (e) {
		fail(e);
	}
}

async function answerReceipt(send: boolean) {
	if (!detail) return;
	receiptBusy = true;
	try {
		await api('POST', '/messages/receipt', { folder, uid, send });
		detail.flags.mdn_sent = true;
		if (send) toast(`Read receipt sent to ${detail.receipt_to}`);
	} catch (e) {
		fail(e);
	} finally {
		receiptBusy = false;
	}
}

// ---- Calendar invitations -----------------------------------------------------------------
/** A wall-clock time in an IANA zone → the instant (two passes settle DST edges). */
function zoned(naive: string, tz: string): Date | null {
	const m = naive.match(/^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})$/);
	if (!m) return null;
	const want = Date.UTC(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +m[6]);
	let fmt: Intl.DateTimeFormat;
	try {
		fmt = new Intl.DateTimeFormat('en-US', {
			timeZone: tz,
			hourCycle: 'h23',
			year: 'numeric',
			month: '2-digit',
			day: '2-digit',
			hour: '2-digit',
			minute: '2-digit',
			second: '2-digit'
		});
	} catch {
		return null; // not an IANA name (Outlook's "… Standard Time")
	}
	const offset = (t: number) => {
		const p = Object.fromEntries(fmt.formatToParts(new Date(t)).map((x) => [x.type, x.value]));
		return Date.UTC(+p.year, +p.month - 1, +p.day, +p.hour, +p.minute, +p.second) - t;
	};
	let t = want - offset(want);
	t = want - offset(t);
	return new Date(t);
}

function eventTime(i: Invite): string {
	if (!i.start) return '';
	if (i.all_day) {
		const d = (s: string) => new Date(`${s}T00:00`);
		const first = d(i.start);
		// DTEND of an all-day event is the day after the last one.
		const last = i.end ? new Date(d(i.end).getTime() - 86_400_000) : first;
		const fmt = (x: Date) => x.toLocaleDateString(undefined, { weekday: 'short', day: 'numeric', month: 'short', year: 'numeric' });
		return last > first ? `${fmt(first)} – ${fmt(last)} (all day)` : `${fmt(first)} (all day)`;
	}
	const toDate = (s: string) =>
		s.endsWith('Z') ? new Date(s) : i.tz ? zoned(s, i.tz) : new Date(s);
	const start = toDate(i.start);
	if (!start) return `${i.start.replace('T', ' ')} (${i.tz})`;
	const end = i.end ? toDate(i.end) : null;
	const day = start.toLocaleDateString(undefined, { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' });
	const t = (d: Date) => d.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
	const sameDay = end && end.toDateString() === start.toDateString();
	return end ? (sameDay ? `${day}, ${t(start)} – ${t(end)}` : `${day}, ${t(start)} – ${end.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })}`) : `${day}, ${t(start)}`;
}

const canAnswer = $derived(
	!!detail?.invite &&
		detail.invite.method === 'REQUEST' &&
		!detail.invite.cancelled &&
		detail.invite.organizer?.email.toLowerCase() !== app.email.toLowerCase()
);
let answering = $state<InviteReply | null>(null);

async function answer(reply: InviteReply) {
	if (!detail) return;
	answering = reply;
	try {
		await api('POST', '/messages/invite', { folder, uid, reply });
		detail.flags.invite_reply = reply;
		const words = { accepted: 'Accepted', tentative: 'Answered “maybe”', declined: 'Declined' };
		toast(`${words[reply]} — ${display(detail.invite?.organizer ?? null) || 'the organizer'} was told`);
	} catch (e) {
		fail(e);
	} finally {
		answering = null;
	}
}

const replyWords: Record<string, string> = {
	ACCEPTED: 'accepted',
	TENTATIVE: 'answered maybe to',
	DECLINED: 'declined'
};

// ---- Plain text with long quotes folded --------------------------------------------------
type Segment = { quote: boolean; text: string };
/** Runs of 4+ quoted lines (">") fold behind "Show quoted text", as in Roundcube. */
const segments = $derived.by<Segment[]>(() => {
	const lines = (detail?.text ?? '').split('\n');
	const out: Segment[] = [];
	let i = 0;
	while (i < lines.length) {
		let j = i;
		while (j < lines.length && /^\s*>/.test(lines[j])) j++;
		if (j - i >= 4) {
			out.push({ quote: true, text: lines.slice(i, j).join('\n') });
			i = j;
			continue;
		}
		const k = Math.max(j, i + 1);
		const prev = out.at(-1);
		const chunk = lines.slice(i, k).join('\n');
		if (prev && !prev.quote) prev.text += `\n${chunk}`;
		else out.push({ quote: false, text: chunk });
		i = k;
	}
	return out;
});

// ---- Unsubscribe ---------------------------------------------------------------------------
let unsubscribing = $state(false);

async function unsubscribe() {
	if (!detail?.unsubscribe) return;
	const who = display(detail.from) || 'this list';
	if (!confirm(`Unsubscribe from ${who}?`)) return;
	unsubscribing = true;
	try {
		const r = await api<UnsubscribeResult>('POST', '/messages/unsubscribe', { folder, uid });
		if (r.outcome === 'done') {
			detail.flags.unsubscribed = true;
			toast(`Unsubscribed from ${who}`);
		} else if (r.url) {
			// No way to do it for you: the list's own page finishes it.
			window.open(r.url, '_blank', 'noopener,noreferrer');
			toast('Finish unsubscribing on the page that opened');
		}
	} catch (e) {
		fail(e);
	} finally {
		unsubscribing = false;
	}
}

const zipUrl = $derived(`/api/message/attachments.zip?${qs({ folder, uid })}`);
const icsUrl = $derived(`/api/message/invite.ics?${qs({ folder, uid })}`);

const attachmentUrl = (index: number, inline = false) =>
	`/api/attachment?${qs({ folder, uid, index, inline: inline ? 1 : undefined })}`;
const previewable = (t: string) =>
	['image/png', 'image/jpeg', 'image/gif', 'image/webp'].includes(t);
const imageAttachments = $derived(
	detail?.attachments.filter((a) => previewable(a.content_type)) ?? []
);
</script>

{#if detail && detail.uid === uid}
	<article aria-busy={loading}>
		<header>
			<h2>
				{#if detail.priority <= 2}<span class="prio high" title="High priority">!</span>{/if}{detail.subject || '(no subject)'}
				{#if detail.priority >= 4}<span class="prio low">Low priority</span>{/if}
			</h2>
			<div class="meta">
				{#if detail.sender_photo}
					<img class="avatar" src="/api/contacts/{detail.sender_photo}/photo" alt="" />
				{:else}
					<div class="avatar" aria-hidden="true">
						{(display(detail.from) || '?').trim().charAt(0).toUpperCase()}
					</div>
				{/if}
				<div class="who">
					<div>
						<strong>{display(detail.from)}</strong>
						{#if detail.from?.name}<span class="addr">&lt;{detail.from.email}&gt;</span>{/if}
						{#if detail.unsubscribe && !detail.flags.unsubscribed}
							<button class="unsub" disabled={unsubscribing} onclick={unsubscribe}>Unsubscribe</button>
						{:else if detail.flags.unsubscribed}
							<span class="unsub done">Unsubscribed</span>
						{/if}
						{#if detail.from && !added}
							<button class="add-contact" title="Add to contacts" aria-label="Add sender to contacts" onclick={addSender}
								><Icon name="userPlus" size={14} /></button
							>
						{/if}
					</div>
					{#if detail.to.length}<div class="line">To: {fullList(detail.to)}</div>{/if}
					{#if detail.cc.length}<div class="line">Cc: {fullList(detail.cc)}</div>{/if}
					{#if detail.bcc.length}<div class="line">Bcc: {fullList(detail.bcc)}</div>{/if}
				</div>
				<time datetime={detail.date ?? undefined}>{longDate(detail.date)}</time>
			</div>
		</header>

		{#if detail.remote_images_blocked}
			<div class="notice">
				<Icon name="image" size={16} />
				<span class="why">Remote images are hidden to protect your privacy.</span>
				<span class="choices">
					<button class="link" onclick={() => (images = true)}>Show images</button>
					{#if detail.from && app.prefs.remote_images !== 'always'}
						<span class="sep" aria-hidden="true">·</span>
						<button class="link" onclick={trustSender}>Always from this sender</button>
					{/if}
				</span>
			</div>
		{/if}

		{#if detail.cards.length && cardsAdded !== `${folder}/${uid}`}
			<div class="notice">
				<Icon name="userPlus" size={16} />
				<span
					>{detail.cards.length === 1
						? `Contact card: ${detail.cards[0].name ? `${detail.cards[0].name} <${detail.cards[0].email}>` : detail.cards[0].email}`
						: `${detail.cards.length} contact cards attached`}</span
				>
				<button class="btn small" onclick={importCards}>{detail.cards.length === 1 ? 'Add to contacts' : 'Add all to contacts'}</button>
			</div>
		{/if}
		{#if askReceipt && receiptPolicy === 'ask'}
			<div class="notice receipt" role="region" aria-label="Read receipt request">
				<Icon name="mailOpen" size={16} />
				<span class="why">{display(detail.from) || 'The sender'} asked to be told when you open this message.</span>
				<span class="choices">
					<button class="link" disabled={receiptBusy} onclick={() => answerReceipt(true)}>Send receipt</button>
					<span class="sep" aria-hidden="true">·</span>
					<button class="link" disabled={receiptBusy} onclick={() => answerReceipt(false)}>Don’t send</button>
				</span>
			</div>
		{/if}

		{#if detail.invite}
			{@const inv = detail.invite}
			<section class="invite" class:cancelled={inv.cancelled} aria-label="Calendar invitation">
				<div class="cal-icon" aria-hidden="true"><Icon name="calendar" size={20} /></div>
				<div class="inv-main">
					{#if inv.cancelled}<div class="inv-state">This event was cancelled</div>{/if}
					<strong class="inv-title">{inv.summary}</strong>
					{#if inv.start}<div>{eventTime(inv)}</div>{/if}
					{#if inv.location}<div class="sub">{inv.location}</div>{/if}
					{#if inv.organizer}<div class="sub">Organizer: {display(inv.organizer)}</div>{/if}
					{#if inv.method === 'REPLY'}
						{#each inv.attendees as a (a.email)}
							<div class="sub">{display(a)} {replyWords[a.status] ?? `replied (${a.status.toLowerCase()})`} this invitation</div>
						{/each}
					{:else if inv.attendees.length}
						<div class="sub">{inv.attendees.length} {inv.attendees.length === 1 ? 'guest' : 'guests'}</div>
					{/if}
					{#if inv.description}<details class="inv-desc"><summary>Details</summary><p>{inv.description}</p></details>{/if}
					<div class="inv-actions">
						{#if canAnswer}
							<span class="sub">Going?</span>
							{#each [['accepted', 'Yes'], ['tentative', 'Maybe'], ['declined', 'No']] as [r, label] (r)}
								<button
									class="btn small"
									class:chosen={detail.flags.invite_reply === r}
									aria-pressed={detail.flags.invite_reply === r}
									disabled={answering !== null}
									onclick={() => answer(r as InviteReply)}>{label}</button
								>
							{/each}
						{/if}
						<a class="btn small" href={icsUrl} download="invite.ics"><Icon name="download" size={14} /> Add to calendar</a>
					</div>
				</div>
			</section>
		{/if}

		{#if detail.attachments.length}
			<ul class="attachments" aria-label="Attachments">
				{#each detail.attachments as a (a.index)}
					<li>
						<a href={attachmentUrl(a.index)} download={a.filename}>
							<Icon name="clip" size={15} />
							<span class="fname">{a.filename}</span>
							<span class="fsize">{size(a.size)}</span>
							<Icon name="download" size={15} />
						</a>
						{#if a.content_type === 'application/pdf'}
							<a class="open" href={attachmentUrl(a.index, true)} target="_blank" rel="noopener" title="Open {a.filename}">Open</a>
						{/if}
					</li>
				{/each}
				{#if detail.attachments.length > 1}
					<li>
						<a class="all" href={zipUrl} download>
							<Icon name="download" size={15} />
							<span class="fname">Download all ({detail.attachments.length})</span>
						</a>
					</li>
				{/if}
			</ul>
		{/if}

		{#if imageAttachments.length}
			<div class="previews" aria-label="Image attachments">
				{#each imageAttachments as a (a.index)}
					<a href={attachmentUrl(a.index, true)} target="_blank" rel="noopener" title={a.filename}>
						<img src={attachmentUrl(a.index, true)} alt={a.filename} loading="lazy" />
					</a>
				{/each}
			</div>
		{/if}

		{#if detail.html}
			<!-- No allow-scripts and no allow-same-origin: the message cannot run code or reach
			     this app, even if something slipped past the server-side sanitizer. -->
			<!-- A new frame per document: when a cached rendering is replaced by a fresh one
			     (e.g. remote images now allowed), swapping srcdoc on a live frame could leave
			     it blank on Linux Chrome. Flag-only updates keep the same html: no reload. -->
			{#key detail.html}
				<iframe
					title="Message body"
					sandbox="allow-popups allow-popups-to-escape-sandbox"
					srcdoc={detail.html}
					referrerpolicy="no-referrer"
				></iframe>
			{/key}
		{:else}
			{#snippet linked(t: string)}{#each linkify(t) as p, i (i)}{#if p.href}<a
						href={p.href}
						target="_blank"
						rel="noopener noreferrer">{p.text}</a
					>{:else}{p.text}{/if}{/each}{/snippet}
			<div class="text">{#each segments as seg, i (i)}{#if seg.quote}<details class="quote"
						><summary><span class="s">••• Show quoted text</span><span class="h">Hide quoted text</span></summary
						><div class="q">{@render linked(seg.text)}</div></details
					>{:else}<div>{@render linked(seg.text)}</div>{/if}{/each}</div>
		{/if}
	</article>
{:else}
	<div class="placeholder" aria-busy={loading}>
		{#if loading}
			<span class="sr-only" role="status">Loading message…</span>
			<Skeleton kind="message" />
		{/if}
	</div>
{/if}

<style>
	article {
		display: flex;
		flex-direction: column;
		min-height: 0;
		flex: 1;
	}
	header {
		padding: 18px 24px 12px;
	}
	h2 {
		margin: 0 0 14px;
		font-size: 20px;
		font-weight: 650;
		line-height: 1.3;
		overflow-wrap: anywhere;
	}
	.meta {
		display: flex;
		gap: 12px;
		align-items: flex-start;
	}
	img.avatar {
		object-fit: cover;
	}
	.avatar {
		flex: none;
		width: 38px;
		height: 38px;
		display: grid;
		place-items: center;
		border-radius: 50%;
		background: var(--accent-soft);
		color: var(--accent);
		font-weight: 700;
	}
	.who {
		flex: 1;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.addr,
	.line {
		color: var(--text-soft);
		font-size: 13px;
	}
	.add-contact {
		vertical-align: middle;
		margin-left: 4px;
		padding: 2px;
		border: 0;
		background: none;
		color: var(--text-faint);
		border-radius: 4px;
	}
	.add-contact:hover {
		color: var(--accent);
		background: var(--bg-hover);
	}
	time {
		flex: none;
		color: var(--text-faint);
		font-size: 12.5px;
	}
	.notice {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
		margin: 0 24px 10px;
		padding: 8px 12px;
		border-radius: var(--radius);
		background: var(--bg-soft);
		color: var(--text-soft);
		font-size: 13px;
	}
	/* The text keeps a readable width; when there isn't room the links wrap to the next line
	   instead of squeezing the text into a column of single words (phones). */
	.notice .why {
		flex: 1 1 220px;
	}
	.choices {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	.sep {
		color: var(--text-faint);
	}
	.link {
		white-space: nowrap;
		border: 0;
		background: none;
		padding: 0;
		color: var(--accent);
		font-weight: 600;
	}
	.unsub {
		margin-left: 6px;
		padding: 0 8px;
		height: 22px;
		border: 1px solid var(--border);
		border-radius: 11px;
		background: var(--bg);
		color: var(--text-soft);
		font-size: 12px;
		vertical-align: 1px;
	}
	button.unsub:hover {
		color: var(--text);
		border-color: var(--text-faint);
	}
	.unsub.done {
		border-style: dashed;
		display: inline-flex;
		align-items: center;
	}
	.prio.high {
		display: inline-grid;
		place-items: center;
		width: 22px;
		height: 22px;
		margin-right: 8px;
		border-radius: 50%;
		background: var(--danger);
		color: #fff;
		font-size: 14px;
		vertical-align: 3px;
	}
	.prio.low {
		margin-left: 8px;
		font-size: 12px;
		font-weight: 500;
		color: var(--text-faint);
		vertical-align: 3px;
	}
	.attachments .open {
		margin-left: -4px;
		padding: 0 10px;
		font-weight: 600;
		color: var(--accent);
	}
	.notice.receipt {
		background: var(--accent-soft);
		color: var(--text);
	}
	.invite {
		display: flex;
		gap: 12px;
		margin: 0 24px 12px;
		padding: 12px 14px;
		border: 1px solid var(--border);
		border-left: 4px solid var(--accent);
		border-radius: var(--radius);
		background: var(--bg-soft);
	}
	.invite.cancelled {
		border-left-color: var(--danger);
	}
	.invite.cancelled .inv-title {
		text-decoration: line-through;
	}
	.cal-icon {
		color: var(--accent);
		padding-top: 2px;
	}
	.inv-main {
		display: flex;
		flex-direction: column;
		gap: 3px;
		min-width: 0;
		flex: 1;
	}
	.inv-title {
		font-size: 15px;
	}
	.inv-state {
		color: var(--danger);
		font-weight: 600;
		font-size: 13px;
	}
	.invite .sub {
		color: var(--text-soft);
		font-size: 13px;
	}
	.inv-desc {
		font-size: 13px;
		color: var(--text-soft);
	}
	.inv-desc summary {
		cursor: pointer;
		color: var(--accent);
	}
	.inv-desc p {
		margin: 4px 0 0;
		white-space: pre-wrap;
	}
	.inv-actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 6px;
		margin-top: 6px;
	}
	.btn.small {
		height: 28px;
		padding: 0 12px;
		font-size: 13px;
		text-decoration: none;
	}
	.btn.small.chosen {
		border-color: var(--accent);
		background: var(--accent);
		color: var(--accent-text);
	}
	.quote > summary {
		display: inline-block;
		margin: 4px 0;
		padding: 0 9px;
		border: 1px solid var(--border);
		border-radius: 10px;
		background: var(--bg-soft);
		color: var(--text-soft);
		font-size: 12px;
		line-height: 20px;
		cursor: pointer;
		list-style: none;
		white-space: nowrap;
	}
	.quote > summary::-webkit-details-marker {
		display: none;
	}
	.quote[open] > summary .s,
	.quote:not([open]) > summary .h {
		display: none;
	}
	.quote .q {
		color: var(--text-soft);
	}
	.attachments {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		list-style: none;
		margin: 0;
		padding: 0 24px 12px;
	}
	.attachments a {
		display: flex;
		align-items: center;
		gap: 8px;
		max-width: 280px;
		padding: 7px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		color: var(--text);
		text-decoration: none;
		font-size: 13px;
	}
	.attachments a:hover {
		background: var(--bg-hover);
	}
	.fname {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.fsize {
		color: var(--text-faint);
		flex: none;
	}
	.previews {
		display: flex;
		gap: 8px;
		flex-wrap: wrap;
		padding: 0 24px 12px;
	}
	.previews a {
		display: block;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		overflow: hidden;
		background: var(--bg-soft);
	}
	.previews img {
		display: block;
		height: 110px;
		max-width: 220px;
		object-fit: cover;
	}
	iframe {
		flex: 1;
		min-height: 300px;
		width: calc(100% - 32px);
		margin: 0 16px 16px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: #fff;
	}
	.text {
		flex: 1;
		margin: 0;
		padding: 4px 24px 24px;
		overflow: auto;
		white-space: pre-wrap;
		overflow-wrap: anywhere;
		font: inherit;
	}
	.placeholder {
		flex: 1;
		min-height: 0;
	}
	/* Phone: the date goes under the sender instead of squeezing it into a narrow column,
	   and the message uses the full width. */
	@media (max-width: 760px) {
		header {
			padding: 14px 14px 10px;
		}
		h2 {
			font-size: 18px;
		}
		.meta {
			flex-wrap: wrap;
			column-gap: 10px;
			row-gap: 2px;
		}
		.who {
			flex-basis: calc(100% - 50px);
		}
		time {
			flex-basis: 100%;
			padding-left: 48px;
		}
		.addr {
			overflow-wrap: anywhere;
		}
		.notice,
		.attachments,
		.previews {
			margin-left: 14px;
			margin-right: 14px;
			padding-left: 0;
			padding-right: 0;
		}
		.notice {
			padding: 8px 12px;
		}
		iframe {
			width: 100%;
			margin: 0;
			border-width: 1px 0 0;
			border-radius: 0;
		}
		.text {
			padding: 4px 14px 20px;
		}
	}
</style>

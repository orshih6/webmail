<script lang="ts">
import { beforeNavigate, goto } from '$app/navigation';
import { page } from '$app/state';
import { api, qs } from '$lib/api/client';
import type { Address } from '$lib/api/types/Address';
import type { Attachment } from '$lib/api/types/Attachment';
import type { ComposeRequest } from '$lib/api/types/ComposeRequest';
import type { DraftSaved } from '$lib/api/types/DraftSaved';
import type { Identity } from '$lib/api/types/Identity';
import type { MessageDetail } from '$lib/api/types/MessageDetail';
import type { MessageRef } from '$lib/api/types/MessageRef';
import type { Response } from '$lib/api/types/Response';
import type { Scheduled } from '$lib/api/types/Scheduled';
import type { Template } from '$lib/api/types/Template';
import type { Upload } from '$lib/api/types/Upload';
import Icon from '$lib/components/Icon.svelte';
import Menu, { type MenuItem } from '$lib/components/Menu.svelte';
import RecipientInput from '$lib/components/RecipientInput.svelte';
import RichEditor, { textToHtml } from '$lib/components/RichEditor.svelte';
import Skeleton from '$lib/components/Skeleton.svelte';
import Spinner from '$lib/components/Spinner.svelte';
import { display, folderUrl, fullList, longDate, size } from '$lib/format';
import { laterOptions, when } from '$lib/later';
import { queueSend, type Snapshot, takeReturned } from '$lib/outbox';
import {
	app,
	brand,
	type ComposeBackup,
	clearComposeBackup,
	fail,
	loadComposeBackup,
	pageTitle,
	saveComposeBackup,
	toast
} from '$lib/state.svelte';

type Mode = 'new' | 'reply' | 'all' | 'list' | 'forward' | 'attach' | 'draft';
// State, not constants: restoring a backed-up message can turn a new compose into a reply.
let mode = $state((page.url.searchParams.get('mode') ?? 'new') as Mode);
const srcFolder = page.url.searchParams.get('f');
const srcUid = Number(page.url.searchParams.get('m')) || null;
let source = $state<MessageRef | null>(
	srcFolder && srcUid ? { folder: srcFolder, uid: srcUid } : null
);

let to = $state(page.url.searchParams.get('to') ?? '');
let cc = $state('');
let bcc = $state('');
let showCc = $state(false);
/** Ask the recipient for a read receipt. */
let receipt = $state(false);
/** 1 high, 3 normal, 5 low. */
let priority = $state(3);
/** Where the sent copy goes: null = Sent, "" = keep none, else a folder (Roundcube's
 *  "Save sent message in"). Replies start in the original's folder if Settings says so. */
let saveTo = $state<string | null>(null);
const SENT = '__sent__'; // a select value meaning "the Sent folder"
const saveTargets = $derived(app.folders.filter((f) => f.selectable && f.special !== 'drafts'));
/** Forward as attachment: messages attached whole. */
let attach = $state<{ ref: MessageRef; name: string }[]>([]);
let responses = $state<Response[]>([]);
/** "Pick date & time" for send later: the datetime-local value while it is open. */
let picking = $state<string | null>(null);
let subject = $state('');
let text = $state('');
let uploads = $state<Upload[]>([]);
/** Attachments carried over from the source message (forward / draft). */
let kept = $state<Attachment[]>([]);
let inReplyTo = $state<string | null>(null);
let references = $state<string[]>([]);
let draft = $state<MessageRef | null>(null);

let ready = $state(false);
let identities = $state<Identity[]>([]);
let identityId = $state<string>('');
/** The signature block currently in the body, so switching identity can swap it. */
let sigInBody = '';
let sending = $state(false);
let saving = $state(false);
let uploading = $state(0);
let dirty = $state(false);
let savedAt = $state<Date | null>(null);
let bodyEl = $state<HTMLTextAreaElement>();
/** Rich-text mode: `html` is the editor's content, `text` is unused until switching back. */
let rich = $state(false);
let html = $state('');
let editor = $state<ReturnType<typeof RichEditor>>();
let toEl = $state<HTMLInputElement>();

const prefix = (p: string, s: string) =>
	s.toLowerCase().startsWith(p.toLowerCase()) ? s : `${p} ${s}`;
const notMe = (a: Address) => a.email.toLowerCase() !== app.email.toLowerCase();
const quote = (t: string) =>
	t
		.trimEnd()
		.split('\n')
		.map((l) => `> ${l}`)
		.join('\n');

/** Signature as it sits in the body: after a blank line, with the "-- " delimiter. */
function sigBlock(i: Identity | undefined) {
	const sig = i?.signature.trim();
	if (!sig) return '';
	return `\n\n${/^--\s*\n/.test(sig) ? sig : `-- \n${sig}`}`;
}

/** The plain signature block as the rich editor holds it. */
const asHtml = (b: string) => (b ? textToHtml(b.replace(/^\n\n/, '')).replace(/<br>$/, '') : '');

/** In rich text: the formatted signature when the identity has one, else the plain one. */
function richSig(i: Identity | undefined) {
	const h = i?.signature_html.trim();
	return h ? `<div class="wm-sig">-- <br>${h}</div>` : asHtml(sigBlock(i));
}

/** The signature now in the rich body (as markup), so it can be swapped. */
let sigHtmlInBody = '';

/** After the body became rich text: show the formatted signature instead of the plain one. */
function upgradeSignature() {
	const i = identities.find((x) => String(x.id ?? '') === identityId);
	const plain = asHtml(sigInBody);
	const formatted = richSig(i);
	if (plain && html.includes(plain) && formatted !== plain) html = html.replace(plain, formatted);
	sigHtmlInBody = html.includes(formatted) ? formatted : plain;
}

function setIdentity(id: string) {
	identityId = id;
	const ident = identities.find((i) => String(i.id) === id);
	const next = sigBlock(ident);
	if (rich) {
		const was = sigHtmlInBody || asHtml(sigInBody);
		const now = richSig(ident);
		html =
			was && html.includes(was) ? html.replace(was, now) : (now ? `<br><br>${now}` : '') + html;
		sigHtmlInBody = now;
	} else {
		text = sigInBody && text.includes(sigInBody) ? text.replace(sigInBody, next) : next + text;
	}
	sigInBody = next;
}

/** The body of the sanitized document the API returns for display. */
function bodyOf(doc: string) {
	return new DOMParser().parseFromString(doc, 'text/html').body.innerHTML;
}

async function uploadFile(file: File): Promise<Upload> {
	const fd = new FormData();
	fd.append('file', file, file.name);
	return api<Upload>('POST', '/uploads', fd);
}

async function uploadInline(file: File) {
	try {
		const u = await uploadFile(file);
		dirty = true;
		return { id: u.id, url: `/api/uploads/${encodeURIComponent(u.id)}` };
	} catch (e) {
		fail(e);
		return null;
	}
}

/** A reopened draft shows its images as data: URIs; turn them back into uploads so they are
 *  sent as proper inline parts. Decoded by hand: the CSP does not allow fetch(data:). */
async function rehostDataImages() {
	const doc = document.implementation.createHTMLDocument('');
	doc.body.innerHTML = html;
	const imgs = [...doc.querySelectorAll<HTMLImageElement>('img[src^="data:image/"]')];
	if (!imgs.length) return;
	for (const img of imgs) {
		const m = /^data:(image\/(?:png|jpeg|gif|webp));base64,(.*)$/.exec(
			img.getAttribute('src') ?? ''
		);
		if (!m) continue;
		const bytes = Uint8Array.from(atob(m[2]), (c) => c.charCodeAt(0));
		const up = await uploadInline(new File([bytes], 'image', { type: m[1] }));
		if (up) {
			img.setAttribute('src', up.url);
			img.setAttribute('data-upload', up.id);
		}
	}
	html = doc.body.innerHTML;
}

function toggleRich() {
	if (rich) {
		if (
			html.includes('<img') &&
			!confirm('Switch to plain text? Formatting and inline images will be removed.')
		)
			return;
		text = editor?.text() ?? '';
		rich = false;
	} else {
		html = textToHtml(text);
		rich = true;
		upgradeSignature();
	}
	dirty = true;
}

async function prefill(d: MessageDetail) {
	const body = d.text ?? '';
	const ids = [...d.references, ...(d.message_id ? [d.message_id] : [])];
	if (mode === 'reply' || mode === 'all' || mode === 'list') {
		const replyTo = d.reply_to.length ? d.reply_to : d.from ? [d.from] : [];
		// Reply to list: the list's posting address (List-Post), not the person.
		to = mode === 'list' && d.list_post ? d.list_post : fullList(replyTo);
		if (mode === 'all') {
			const seen = new Set(replyTo.map((a) => a.email.toLowerCase()));
			const others = [...d.to, ...d.cc].filter((a) => notMe(a) && !seen.has(a.email.toLowerCase()));
			cc = fullList(others);
			showCc = others.length > 0;
		}
		subject = prefix('Re:', d.subject);
		if (app.prefs.reply_in_folder && source) saveTo = source.folder;
		inReplyTo = d.message_id;
		references = ids;
		text = `\n\nOn ${longDate(d.date)}, ${display(d.from)} wrote:\n${quote(body)}\n`;
	} else if (mode === 'attach') {
		subject = prefix('Fwd:', d.subject);
		attach = source ? [{ ref: source, name: `${d.subject || 'message'}.eml` }] : [];
	} else if (mode === 'forward') {
		subject = prefix('Fwd:', d.subject);
		kept = d.attachments;
		text = [
			'',
			'',
			'---------- Forwarded message ----------',
			`From: ${d.from ? fullList([d.from]) : ''}`,
			`Date: ${longDate(d.date)}`,
			`Subject: ${d.subject}`,
			`To: ${fullList(d.to)}`,
			...(d.cc.length ? [`Cc: ${fullList(d.cc)}`] : []),
			'',
			body
		].join('\n');
	} else if (mode === 'draft') {
		to = fullList(d.to);
		cc = fullList(d.cc);
		bcc = fullList(d.bcc);
		showCc = !!(cc || bcc);
		subject = d.subject;
		text = body.trimEnd(); // the stored copy gains a final newline on every save
		if (d.html) {
			rich = true;
			html = bodyOf(d.html);
		}
		kept = d.attachments;
		inReplyTo = d.in_reply_to;
		references = d.references;
		draft = source;
	}
}

// Load identities and the source message, then place the signature above any quote.
$effect(() => {
	(async () => {
		const ids = api<Identity[]>('GET', '/identities').catch(() => [] as Identity[]);
		// Back from Undo (or a failed send): exactly what was written, attachments too.
		const back = page.url.searchParams.get('returned') ? takeReturned() : null;
		if (back) {
			identities = await ids;
			applySnapshot(back);
			ready = true;
			return;
		}
		if (source && mode !== 'new') {
			try {
				await prefill(
					await api<MessageDetail>(
						'GET',
						`/message?${qs({ folder: source.folder, uid: source.uid })}`
					)
				);
			} catch (e) {
				fail(e);
			}
		}
		identities = await ids;
		const def = identities[0];
		if (def) {
			identityId = String(def.id ?? '');
			// A draft already contains whatever signature it was written with.
			if (mode !== 'draft') setIdentity(identityId);
		}
		if (mode !== 'draft' && app.prefs.compose_html) {
			html = textToHtml(text);
			rich = true;
			upgradeSignature();
		}
		if (rich) rehostDataImages().catch(fail);
		// A message that never reached the server last time? Offer it back.
		const b = mode === 'new' && !to ? loadComposeBackup() : null;
		if (b && Date.now() - b.savedAt < 30 * 24 * 3600 * 1000) offer = b;
		ready = true;
		queueMicrotask(() => {
			if (mode === 'forward' || mode === 'attach' || !to) return toEl?.focus();
			if (rich) return editor?.focus();
			bodyEl?.focus();
			bodyEl?.setSelectionRange(0, 0);
		});
	})();
});

// ---- Local backup ------------------------------------------------------------------------
let offer = $state<ComposeBackup | null>(null);

// Keep a copy in this browser while there are changes the server doesn't have yet.
$effect(() => {
	if (!ready || !dirty || offer) return;
	const b: ComposeBackup = {
		savedAt: Date.now(),
		mode,
		source,
		draft,
		to,
		cc,
		bcc,
		subject,
		text,
		html,
		rich,
		inReplyTo,
		references: [...references],
		identityId,
		hadAttachments: uploads.length + kept.length > 0
	};
	const t = setTimeout(() => saveComposeBackup(b), 800);
	return () => clearTimeout(t);
});

function restore() {
	const b = offer;
	if (!b) return;
	mode = b.mode as Mode;
	source = b.source;
	draft = b.draft;
	to = b.to;
	cc = b.cc;
	bcc = b.bcc;
	showCc = !!(b.cc || b.bcc);
	subject = b.subject;
	inReplyTo = b.inReplyTo;
	references = b.references;
	if (b.identityId) identityId = b.identityId;
	sigInBody = ''; // the restored body already has whatever signature it had
	rich = b.rich;
	if (b.rich) html = b.html;
	else text = b.text;
	offer = null;
	dirty = true;
	if (b.hadAttachments) toast('Attachments were not kept — please add them again');
}

function dismissOffer() {
	clearComposeBackup();
	offer = null;
}

/** Editor HTML → what is sent: uploaded images become cid: references to inline parts. */
function richBody() {
	const doc = document.implementation.createHTMLDocument('');
	doc.body.innerHTML = html;
	const inline: string[] = [];
	for (const img of doc.querySelectorAll('img[data-upload]')) {
		const id = img.getAttribute('data-upload') ?? '';
		img.setAttribute('src', `cid:${id}`);
		img.removeAttribute('data-upload');
		inline.push(id);
	}
	return { html: doc.body.innerHTML, inline };
}

function request(): ComposeRequest {
	// Once saved, the draft holds every attachment; before that, a forward keeps the original's.
	const keepSource = draft ?? (mode === 'forward' ? source : null);
	const body = rich ? richBody() : null;
	return {
		to,
		cc,
		bcc,
		subject,
		text: rich ? (editor?.text() ?? '') : text,
		html: body?.html ?? null,
		inline_uploads: body?.inline ?? [],
		uploads: uploads.map((u) => u.id),
		keep:
			keepSource && kept.length ? { source: keepSource, indices: kept.map((a) => a.index) } : null,
		in_reply_to: inReplyTo,
		references,
		reply_of: (mode === 'reply' || mode === 'all' || mode === 'list') && source ? source : null,
		forward_of: (mode === 'forward' || mode === 'attach') && source ? source : null,
		draft,
		identity: identityId ? Number(identityId) : null,
		receipt,
		send_at: null,
		priority: priority === 3 ? null : priority,
		attach_messages: attach.map((a) => a.ref),
		save_to: saveTo
	};
}

// ---- Undo send ----------------------------------------------------------------------------
const SNAP_KEYS = [
	'mode',
	'source',
	'to',
	'cc',
	'bcc',
	'showCc',
	'subject',
	'text',
	'html',
	'rich',
	'uploads',
	'kept',
	'inReplyTo',
	'references',
	'draft',
	'identityId',
	'receipt',
	'priority',
	'attach',
	'saveTo'
] as const;

function snapshot(): Snapshot {
	return $state.snapshot({
		mode,
		source,
		to,
		cc,
		bcc,
		showCc,
		subject,
		text,
		html,
		rich,
		uploads,
		kept,
		inReplyTo,
		references,
		draft,
		identityId,
		receipt,
		priority,
		attach,
		saveTo
	}) as Snapshot;
}

function applySnapshot(s: Snapshot) {
	const v = s as Record<(typeof SNAP_KEYS)[number], never>;
	mode = v.mode;
	source = v.source;
	to = v.to;
	cc = v.cc;
	bcc = v.bcc;
	showCc = v.showCc;
	subject = v.subject;
	text = v.text;
	html = v.html;
	rich = v.rich;
	uploads = v.uploads;
	kept = v.kept;
	inReplyTo = v.inReplyTo;
	references = v.references;
	draft = v.draft;
	identityId = v.identityId;
	receipt = v.receipt;
	priority = v.priority;
	attach = v.attach;
	saveTo = v.saveTo ?? null;
	dirty = true;
}

// ---- Saved replies ------------------------------------------------------------------------
$effect(() => {
	api<Response[]>('GET', '/responses')
		.then((r) => (responses = r))
		.catch(() => {});
});

function insertResponse(r: Response) {
	dirty = true;
	if (rich) {
		editor?.insertText(r.text);
		return;
	}
	const el = bodyEl;
	if (!el) return;
	// The textarea keeps its selection while a menu has focus.
	el.focus();
	el.setRangeText(r.text, el.selectionStart, el.selectionEnd, 'end');
	text = el.value;
}

// ---- Templates: whole messages to start from ------------------------------------------------
let templates = $state<Template[]>([]);
$effect(() => {
	api<Template[]>('GET', '/templates')
		.then((t) => (templates = t))
		.catch(() => {});
});

/** Fills what is still empty (To, Cc, subject) and puts the body where the cursor is. */
function useTemplate(t: Template) {
	if (!to.trim()) to = t.to;
	if (!cc.trim() && t.cc) {
		cc = t.cc;
		showCc = true;
	}
	if (!subject.trim()) subject = t.subject;
	insertResponse({ id: t.id, name: t.name, text: t.text });
}

async function saveTemplate() {
	const name = prompt('Template name', subject || 'New template');
	if (!name?.trim()) return;
	try {
		templates = await api<Template[]>('POST', '/templates', {
			id: null,
			name,
			to,
			cc,
			subject,
			text: rich ? (editor?.text() ?? '') : text,
			html: rich ? html : null
		});
		toast(`Saved as template “${name}”`);
	} catch (e) {
		fail(e);
	}
}

const responseItems = $derived<MenuItem[]>([
	...(responses.length
		? [
				{ heading: 'Insert a saved reply' } as MenuItem,
				...responses.map((r) => ({ label: r.name, run: () => insertResponse(r) }))
			]
		: []),
	...(templates.length
		? [
				{ heading: 'Use a template' } as MenuItem,
				...templates.map((t) => ({ label: t.name, run: () => useTemplate(t) }))
			]
		: []),
	...(!responses.length && !templates.length
		? [{ heading: 'No saved replies or templates yet' } as MenuItem]
		: []),
	'separator',
	{ label: 'Save this message as a template…', run: saveTemplate },
	{
		label: 'Manage saved replies and templates…',
		run: () => window.open('/mail/settings?tab=responses', '_blank', 'noopener')
	}
]);

// ---- Send later ---------------------------------------------------------------------------
const scheduleItems = $derived<MenuItem[]>([
	{ heading: 'Schedule send' },
	...laterOptions('send').map((o) => ({
		label: `${o.label} · ${o.detail}`,
		run: () => sendLater(o.at)
	})),
	'separator',
	{ label: 'Pick date & time…', run: () => (picking = '') }
]);

async function sendLater(at: Date) {
	if (sending) return;
	if (!to.trim() && !cc.trim() && !bcc.trim()) {
		toast('Add at least one recipient', 'error');
		toEl?.focus();
		return;
	}
	sending = true;
	try {
		const s = await api<Scheduled>('POST', '/send', { ...request(), send_at: at.toISOString() });
		dirty = false;
		clearComposeBackup();
		toast(`Scheduled for ${when(s.send_at)}`, 'info', {
			label: 'Undo',
			run: async () => {
				try {
					const back = await api<{ draft: { folder: string; uid: number } | null }>(
						'POST',
						`/scheduled/${s.id}/cancel`
					);
					app.changed++;
					if (back.draft)
						goto(`/mail/compose?${qs({ mode: 'draft', f: back.draft.folder, m: back.draft.uid })}`);
				} catch (e) {
					fail(e);
				}
			}
		});
		app.changed++;
		close();
	} catch (e) {
		fail(e);
	} finally {
		sending = false;
	}
}

function pickedLater(e: SubmitEvent) {
	e.preventDefault();
	if (!picking) return;
	const at = new Date(picking);
	if (Number.isNaN(at.getTime()) || at.getTime() < Date.now() + 60_000) {
		toast('Pick a time in the future', 'error');
		return;
	}
	picking = null;
	sendLater(at);
}

// ---- Forgot the attachment? ---------------------------------------------------------------
/** Words that promise an attachment (English and Mongolian), as Roundcube's
 *  attachment_reminder looks for. Quoted lines and the signature don't count. */
const ATTACH_WORDS =
	/\b(attach(ed|ing|ment|ments)?|enclosed|see the file|find the file|cv|resume)\b|хавср|хавсарг|файл(ыг)? явуул/i;
let remind = $state(false);

function promisesAttachment() {
	const body = rich ? (editor?.text() ?? '') : text;
	const own = body
		.split('\n')
		.filter((l) => !/^\s*>/.test(l))
		.join('\n')
		.split(/\n-- ?\n/)[0];
	return ATTACH_WORDS.test(`${subject}\n${own}`);
}

async function send(anyway = false) {
	if (sending) return;
	const hasFiles = uploads.length + kept.length + attach.length > 0;
	if (!anyway && !hasFiles && promisesAttachment()) {
		remind = true;
		return;
	}
	remind = false;
	if (!to.trim() && !cc.trim() && !bcc.trim()) {
		toast('Add at least one recipient', 'error');
		toEl?.focus();
		return;
	}
	if (!subject.trim() && !confirm('Send without a subject?')) return;
	const delay = app.prefs.undo_send_seconds;
	if (delay > 0) {
		// Leave now; the outbox sends it in `delay` seconds unless the user undoes.
		const req = request();
		const snap = snapshot();
		if (rich) req.text = editor?.text() ?? req.text;
		dirty = false;
		queueSend(req, snap, delay, () => goto('/mail/compose?returned=1'));
		close();
		return;
	}
	sending = true;
	try {
		await api('POST', '/send', request());
		dirty = false;
		clearComposeBackup();
		toast('Message sent');
		app.changed++;
		close();
	} catch (e) {
		fail(e);
	} finally {
		sending = false;
	}
}

/** True once the server has the draft. */
async function saveDraft(quiet = false): Promise<boolean> {
	if (saving || sending) return false;
	saving = true;
	try {
		const res = await api<DraftSaved>('POST', '/drafts', request());
		// The new draft now holds every attachment, kept ones first, then uploads (the
		// server's order), and the server has dropped the uploads. Point at the draft.
		if (res.draft) {
			kept = [...kept, ...uploads].map((a, index) => ({
				index,
				filename: a.filename,
				content_type: a.content_type,
				size: a.size
			}));
			uploads = [];
		}
		draft = res.draft;
		dirty = false;
		clearComposeBackup();
		savedAt = new Date();
		if (!quiet) toast('Draft saved');
		return true;
	} catch (e) {
		if (!quiet) fail(e);
		return false;
	} finally {
		saving = false;
	}
}

// Autosave every 30s while there are unsaved changes.
$effect(() => {
	const t = setInterval(() => dirty && ready && saveDraft(true), 30_000);
	return () => clearInterval(t);
});

let leaving = false;
beforeNavigate(({ cancel, to: dest }) => {
	if (!dirty || leaving || sending) return;
	cancel();
	leaving = true;
	saveDraft(true).then((ok) => {
		toast(
			ok
				? 'Saved to Drafts'
				: "Couldn't save the draft — it's kept in this browser and will be offered next time you compose",
			ok ? 'info' : 'error'
		);
		if (dest) goto(dest.url);
	});
});

function close() {
	leaving = true;
	goto(
		source && mode !== 'draft'
			? folderUrl(source.folder, { m: source.uid })
			: folderUrl(srcFolder ?? 'INBOX')
	);
}

async function discard() {
	if (dirty && !confirm('Discard this message?')) return;
	dirty = false;
	clearComposeBackup();
	for (const u of uploads) api('DELETE', `/uploads/${encodeURIComponent(u.id)}`).catch(() => {});
	if (draft) {
		try {
			await api('POST', '/messages/delete', { folder: draft.folder, uids: [draft.uid] });
			app.changed++;
		} catch {}
	}
	close();
}

async function addFiles(files: FileList | null) {
	for (const file of files ?? []) {
		if (file.size > 25 * 1024 * 1024) {
			toast(`${file.name} is larger than 25 MB`, 'error');
			continue;
		}
		uploading++;
		try {
			uploads.push(await uploadFile(file));
			dirty = true;
		} catch (e) {
			fail(e);
		} finally {
			uploading--;
		}
	}
}

function removeUpload(u: Upload) {
	uploads = uploads.filter((x) => x.id !== u.id);
	dirty = true;
	api('DELETE', `/uploads/${encodeURIComponent(u.id)}`).catch(() => {});
}

let dragging = $state(false);
function ondrop(e: DragEvent) {
	e.preventDefault();
	dragging = false;
	addFiles(e.dataTransfer?.files ?? null);
}

function onkey(e: KeyboardEvent) {
	if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
		e.preventDefault();
		send();
	} else if ((e.metaKey || e.ctrlKey) && e.key === 's') {
		e.preventDefault();
		saveDraft();
	}
}

const title = $derived(
	{
		new: 'New message',
		reply: 'Reply',
		all: 'Reply all',
		list: 'Reply to list',
		forward: 'Forward',
		attach: 'Forward as attachment',
		draft: 'Draft'
	}[mode]
);
</script>

<svelte:window onkeydown={onkey} />
<svelte:head><title>{pageTitle(subject || title)}</title></svelte:head>

<section
	class="compose"
	class:dragging
	ondragover={(e) => {
		e.preventDefault();
		dragging = true;
	}}
	ondragleave={() => (dragging = false)}
	{ondrop}
	aria-label={title}
>
	<div class="bar">
		<button class="icon-btn" aria-label="Close" onclick={close}><Icon name="back" /></button>
		<h1>{title}</h1>
		<span class="status">
			{#if saving}Saving…{:else if savedAt}Saved {savedAt.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })}{/if}
		</span>
		<button class="icon-btn" title="Discard" aria-label="Discard" onclick={discard}><Icon name="trash" /></button>
	</div>

	{#if offer}
		<div class="restore" role="status">
			<span>
				You have an unsent message{offer.subject ? ` “${offer.subject}”` : ''} from
				{new Date(offer.savedAt).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })}.
			</span>
			<button class="btn primary" onclick={restore}>Restore it</button>
			<button class="btn" onclick={dismissOffer}>Discard</button>
		</div>
	{/if}
	{#if !ready}
		<div class="loading" aria-busy="true">
			<span class="sr-only" role="status">Loading…</span>
			<Skeleton kind="form" count={2} />
			<div class="sk-body"><Skeleton kind="message" /></div>
		</div>
	{:else}
		<div class="fields" oninput={() => (dirty = true)}>
			{#if identities.length > 1}
				<label class="row">
					<span>From</span>
					<select class="from" value={identityId} onchange={(e) => setIdentity(e.currentTarget.value)}>
						{#each identities as i (i.id)}
							<option value={String(i.id ?? '')}>{i.name ? `${i.name} <${i.email}>` : i.email}</option>
						{/each}
					</select>
				</label>
			{/if}
			<label class="row">
				<span>To</span>
				<RecipientInput bind:value={to} bind:input={toEl} label="To" />
				{#if !showCc}<button class="link" type="button" onclick={() => (showCc = true)}>Cc / Bcc</button>{/if}
			</label>
			{#if showCc}
				<label class="row"><span>Cc</span><RecipientInput bind:value={cc} label="Cc" /></label>
				<label class="row"><span>Bcc</span><RecipientInput bind:value={bcc} label="Bcc" /></label>
			{/if}
			<label class="row"
				><span>Subject</span><input bind:value={subject} spellcheck={app.prefs.spellcheck} lang={app.prefs.compose_lang || undefined} /></label
			>
			{#if rich}
				<RichEditor
					bind:this={editor}
					bind:html
					onimage={uploadInline}
					oninput={() => (dirty = true)}
					spellcheck={app.prefs.spellcheck}
					lang={app.prefs.compose_lang}
				/>
			{:else}
				<textarea
					bind:this={bodyEl}
					bind:value={text}
					aria-label="Message"
					placeholder="Write your message…"
					spellcheck={app.prefs.spellcheck}
					lang={app.prefs.compose_lang || undefined}
				></textarea>
			{/if}
		</div>

		{#if kept.length || uploads.length || uploading || attach.length}
			<ul class="files">
				{#each attach as a (a.ref.uid)}
					<li>
						<Icon name="mail" size={14} /><span class="fname">{a.name}</span>
						<button aria-label="Remove {a.name}" onclick={() => (attach = attach.filter((x) => x !== a))}><Icon name="x" size={14} /></button>
					</li>
				{/each}
				{#each kept as a (a.index)}
					<li>
						<Icon name="clip" size={14} /><span class="fname">{a.filename}</span><span class="fsize">{size(a.size)}</span>
						<button
							aria-label="Remove {a.filename}"
							onclick={() => {
								kept = kept.filter((k) => k.index !== a.index);
								dirty = true;
							}}><Icon name="x" size={14} /></button
						>
					</li>
				{/each}
				{#each uploads as u (u.id)}
					<li>
						<Icon name="clip" size={14} /><span class="fname">{u.filename}</span><span class="fsize">{size(u.size)}</span>
						<button aria-label="Remove {u.filename}" onclick={() => removeUpload(u)}><Icon name="x" size={14} /></button>
					</li>
				{/each}
				{#if uploading}<li class="pending">Uploading {uploading}…</li>{/if}
			</ul>
		{/if}

		{#if picking !== null}
			<form class="pick" onsubmit={pickedLater}>
				<label>
					<span>Send on</span>
					<!-- svelte-ignore a11y_autofocus -->
					<input type="datetime-local" bind:value={picking} required autofocus />
				</label>
				<button class="btn primary" type="submit">Schedule</button>
				<button class="btn" type="button" onclick={() => (picking = null)}>Cancel</button>
			</form>
		{/if}

		{#if remind}
			<div class="remind" role="alert">
				<Icon name="clip" size={16} />
				<span>It mentions an attachment, but nothing is attached.</span>
				<label class="btn small-btn">
					Attach a file
					<input
						type="file"
						multiple
						class="sr-only"
						onchange={(e) => {
							remind = false;
							addFiles(e.currentTarget.files);
						}}
					/>
				</label>
				<button class="btn small-btn" onclick={() => send(true)}>Send anyway</button>
			</div>
		{/if}

		<div class="actions">
			<span class="send-group">
				<button class="btn primary send" onclick={() => send()} disabled={sending || uploading > 0}>
					{#if sending}<Spinner />{:else}<Icon name="send" size={16} />{/if}
					{sending ? 'Sending…' : 'Send'}
				</button>
				{#if brand.scheduling}
					<span class="later">
						<Menu label="Schedule send" items={scheduleItems} align="left" up>
							{#snippet trigger()}<Icon name="clock" size={16} />{/snippet}
						</Menu>
					</span>
				{/if}
			</span>
			<label class="btn attach">
				<Icon name="clip" size={16} /> Attach
				<input type="file" multiple class="sr-only" onchange={(e) => addFiles(e.currentTarget.files)} />
			</label>
			<button class="btn" onclick={() => saveDraft()} disabled={saving}>Save draft</button>
			<button class="btn format" onclick={toggleRich} aria-pressed={rich} title="Switch between plain and rich text">
				{rich ? 'Plain text' : 'Rich text'}
			</button>
			<span class="replies">
				<Menu label="Saved replies" items={responseItems} align="left" up>
					{#snippet trigger()}<Icon name="quote" size={16} />{/snippet}
				</Menu>
			</span>
			<select class="prio" bind:value={priority} aria-label="Priority" title="Priority">
				<option value={3}>Normal priority</option>
				<option value={1}>High priority</option>
				<option value={5}>Low priority</option>
			</select>
			<select
				class="prio save-to"
				aria-label="Save a copy in"
				title="Where the sent copy is kept"
				value={saveTo === null ? SENT : saveTo}
				onchange={(e) => {
					const v = e.currentTarget.value;
					saveTo = v === SENT ? null : v;
				}}
			>
				<option value={SENT}>Copy in Sent</option>
				{#each saveTargets.filter((f) => f.special !== 'sent') as f (f.path)}<option value={f.path}>Copy in {f.name}</option>{/each}
				<option value="">Don’t keep a copy</option>
			</select>
			<label class="opt" title="Ask the recipient to confirm they opened it">
				<input type="checkbox" bind:checked={receipt} /> Read receipt
			</label>
			<span class="hint">⌘/Ctrl + Enter to send</span>
		</div>
	{/if}
</section>

<style>
	.compose {
		flex: 1;
		display: flex;
		flex-direction: column;
		min-width: 0;
		max-width: 900px;
	}
	.compose.dragging {
		outline: 2px dashed var(--accent);
		outline-offset: -8px;
	}
	.bar {
		display: flex;
		align-items: center;
		gap: 8px;
		height: 52px;
		padding: 0 10px;
		border-bottom: 1px solid var(--border);
		flex: none;
	}
	h1 {
		margin: 0;
		font-size: 16px;
		flex: 1;
	}
	.status {
		font-size: 12px;
		color: var(--text-faint);
	}
	.restore {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px 10px;
		padding: 10px 18px;
		border-bottom: 1px solid var(--border);
		background: var(--accent-soft);
	}
	.restore span {
		flex: 1;
		min-width: 200px;
	}
	.loading {
		flex: 1;
	}
	/* The body placeholder without the reader's title row. */
	.sk-body :global(.title),
	.sk-body :global(.meta) {
		display: none;
	}
	.fields {
		display: flex;
		flex-direction: column;
		flex: 1;
		min-height: 0;
	}
	.row {
		display: flex;
		align-items: center;
		gap: 10px;
		min-height: 44px;
		padding: 0 18px;
		border-bottom: 1px solid var(--border);
	}
	.row span {
		width: 56px;
		flex: none;
		color: var(--text-faint);
		font-size: 13px;
	}
	.row input {
		flex: 1;
		min-width: 0;
		height: 42px;
		border: 0;
		outline: none;
		background: none;
	}
	.from {
		flex: 1;
		min-width: 0;
		height: 42px;
		border: 0;
		background: none;
		outline: none;
	}
	.link {
		border: 0;
		background: none;
		color: var(--accent);
		font-size: 13px;
		font-weight: 600;
	}
	textarea {
		flex: 1;
		min-height: 240px;
		padding: 16px 18px;
		border: 0;
		outline: none;
		resize: none;
		background: none;
		font: inherit;
		line-height: 1.55;
	}
	.files {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		list-style: none;
		margin: 0;
		padding: 10px 18px;
		border-top: 1px solid var(--border);
	}
	.files li {
		display: flex;
		align-items: center;
		gap: 6px;
		max-width: 260px;
		padding: 5px 6px 5px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		font-size: 13px;
	}
	.files li.pending {
		color: var(--text-faint);
		padding-right: 10px;
	}
	.files button {
		display: grid;
		place-items: center;
		border: 0;
		background: none;
		color: var(--text-faint);
		padding: 2px;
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
	.actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
		padding: 12px 18px;
		border-top: 1px solid var(--border);
		flex: none;
	}
	.attach {
		cursor: pointer;
	}
	.send-group {
		display: inline-flex;
	}
	.send-group .later :global(.trigger) {
		height: 36px;
		width: 32px;
		border-radius: 0 var(--radius) var(--radius) 0;
		background: var(--accent);
		color: var(--accent-text);
		border-left: 1px solid rgb(255 255 255 / 0.35);
	}
	.send-group:has(.later) .send {
		border-top-right-radius: 0;
		border-bottom-right-radius: 0;
	}
	.remind {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px 10px;
		padding: 10px 18px;
		border-top: 1px solid var(--border);
		background: var(--accent-soft);
		font-size: 13.5px;
	}
	.remind span {
		flex: 1 1 220px;
	}
	.small-btn {
		height: 30px;
		padding: 0 12px;
		font-size: 13px;
		cursor: pointer;
	}
	.prio {
		height: 32px;
		padding: 0 6px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg);
		color: var(--text-soft);
		font-size: 13px;
	}
	.opt {
		display: flex;
		align-items: center;
		gap: 6px;
		font-size: 13px;
		color: var(--text-soft);
		cursor: pointer;
		white-space: nowrap;
	}
	.pick {
		display: flex;
		align-items: flex-end;
		flex-wrap: wrap;
		gap: 8px;
		padding: 10px 18px;
		border-top: 1px solid var(--border);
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
	.hint {
		margin-left: auto;
		white-space: nowrap;
		font-size: 12px;
		color: var(--text-faint);
	}
	/* Not enough room next to every option: the shortcut is in the ? list anyway. */
	@media (max-width: 1280px) {
		.hint {
			display: none;
		}
		.actions {
			flex-wrap: wrap;
		}
	}
</style>

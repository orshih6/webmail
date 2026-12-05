<script lang="ts">
import { goto } from '$app/navigation';
import { page } from '$app/state';
import { api, qs } from '$lib/api/client';
import type { Contact } from '$lib/api/types/Contact';
import type { ContactGroup } from '$lib/api/types/ContactGroup';
import type { Filter } from '$lib/api/types/Filter';
import type { FilterAction } from '$lib/api/types/FilterAction';
import type { FilterRule } from '$lib/api/types/FilterRule';
import type { Filters } from '$lib/api/types/Filters';
import type { Identity } from '$lib/api/types/Identity';
import type { IdentityInput } from '$lib/api/types/IdentityInput';
import type { Prefs } from '$lib/api/types/Prefs';
import type { Response } from '$lib/api/types/Response';
import type { ResponseInput } from '$lib/api/types/ResponseInput';
import type { Storage } from '$lib/api/types/Storage';
import type { Template } from '$lib/api/types/Template';
import type { Vacation } from '$lib/api/types/Vacation';
import ContactForm from '$lib/components/ContactForm.svelte';
import Icon from '$lib/components/Icon.svelte';
import Menu, { type MenuItem } from '$lib/components/Menu.svelte';
import RichEditor from '$lib/components/RichEditor.svelte';
import Skeleton from '$lib/components/Skeleton.svelte';
import { full, size } from '$lib/format';
import { allLabels } from '$lib/labels';
import { askPermission, permission, test as testAlert } from '$lib/notify';
import { appleMobile, install, pwa } from '$lib/pwa.svelte';
import { SHORTCUTS } from '$lib/shortcuts';
import { app, applyTheme, brand, fail, pageTitle, toast } from '$lib/state.svelte';

type Tab =
	| 'general'
	| 'filters'
	| 'vacation'
	| 'identities'
	| 'responses'
	| 'contacts'
	| 'folders'
	| 'storage'
	| 'password'
	| 'about';
const tab = $derived((page.url.searchParams.get('tab') ?? 'general') as Tab);
// Filters and the automatic reply need ManageSieve on the server (brand.filters).
const tabs = $derived<[Tab, string][]>([
	['general', 'General'],
	...(brand.filters
		? ([
				['filters', 'Filters'],
				['vacation', 'Out of office']
			] as [Tab, string][])
		: []),
	['identities', 'Identities'],
	['folders', 'Folders'],
	['storage', 'Storage'],
	['responses', 'Saved replies'],
	['contacts', 'Contacts'],
	...(brand.password_change ? ([['password', 'Password']] as [Tab, string][]) : []),
	['about', 'About']
]);

// ---- General ----------------------------------------------------------------------------
/** "" = whatever the browser uses; others set the message's `lang` for its spell checker. */
const SPELL_LANGS: [string, string][] = [
	['', 'Browser default'],
	['en-US', 'English (US)'],
	['en-GB', 'English (UK)'],
	['mn', 'Монгол'],
	['ru', 'Русский'],
	['de', 'Deutsch'],
	['fr', 'Français'],
	['es', 'Español'],
	['zh', '中文'],
	['ja', '日本語'],
	['ko', '한국어']
];

async function installApp() {
	if (await install()) toast(`${brand.app_name} is installed`);
}

async function savePrefs(patch: Partial<Prefs>) {
	const before = { ...app.prefs };
	Object.assign(app.prefs, patch);
	if (patch.theme) applyTheme(patch.theme);
	try {
		app.prefs = await api<Prefs>('POST', '/prefs', app.prefs);
		app.changed++;
	} catch (e) {
		app.prefs = before;
		applyTheme(before.theme);
		fail(e);
	}
}

// ---- New-mail alerts --------------------------------------------------------------------
let alertPermission = $state(permission());

async function setDesktopAlerts(on: boolean) {
	if (on) {
		alertPermission = await askPermission();
		if (alertPermission !== 'granted') {
			toast(
				alertPermission === 'unsupported'
					? 'This browser cannot show notifications'
					: 'Notifications are blocked for this site. Allow them in your browser’s site settings.',
				'error'
			);
			return;
		}
	}
	savePrefs({ notify_desktop: on });
}

// ---- Filters and the automatic reply (ManageSieve) ---------------------------------------
let filters = $state<Filters | null>(null);
let filtersFailed = $state(false);
let saving = $state(false);

async function loadFilters() {
	filtersFailed = false;
	try {
		filters = await api<Filters>('GET', '/filters');
		vacation = { ...filters.vacation };
	} catch (e) {
		filtersFailed = true;
		fail(e);
	}
}

/** Saves the whole set (the server writes one script); keeps the editor open on failure. */
async function saveFilters(next: Filters, done: string): Promise<boolean> {
	saving = true;
	try {
		filters = await api<Filters>('POST', '/filters', next);
		vacation = { ...filters.vacation };
		toast(done);
		return true;
	} catch (e) {
		fail(e);
		return false;
	} finally {
		saving = false;
	}
}

const fieldLabels: [FilterRule['field'], string][] = [
	['subject', 'Subject'],
	['from', 'From'],
	['to', 'To'],
	['cc', 'Cc'],
	['recipient', 'To or Cc'],
	['body', 'Message text'],
	['size', 'Size']
];
const textOps: [FilterRule['op'], string][] = [
	['contains', 'contains'],
	['not_contains', 'doesn’t contain'],
	['is', 'is'],
	['not_is', 'isn’t']
];
const sizeOps: [FilterRule['op'], string][] = [
	['over', 'is larger than'],
	['under', 'is smaller than']
];
const actionLabels: [FilterAction['type'], string][] = [
	['move', 'Move to folder'],
	['copy', 'Copy to folder'],
	['forward', 'Forward to'],
	['forward_copy', 'Send a copy to'],
	['mark_read', 'Mark as read'],
	['star', 'Star it'],
	['discard', 'Delete it'],
	['stop', 'Stop, skip the filters below']
];
const folderName = (path: string) => app.folders.find((f) => f.path === path)?.name ?? path;
const targetFolders = $derived(app.folders.filter((f) => f.selectable));

function describeRule(r: FilterRule) {
	const field = fieldLabels.find(([k]) => k === r.field)?.[1] ?? r.field;
	const op = [...textOps, ...sizeOps].find(([k]) => k === r.op)?.[1] ?? r.op;
	return r.field === 'size' ? `${field} ${op} ${r.value}` : `${field} ${op} “${r.value}”`;
}

function describeAction(a: FilterAction) {
	switch (a.type) {
		case 'move':
			return `move to ${folderName(a.folder)}`;
		case 'copy':
			return `copy to ${folderName(a.folder)}`;
		case 'forward':
			return `forward to ${a.to}`;
		case 'forward_copy':
			return `send a copy to ${a.to}`;
		case 'mark_read':
			return 'mark as read';
		case 'star':
			return 'star it';
		case 'discard':
			return 'delete it';
		case 'stop':
			return 'skip the filters below';
	}
}

function describe(f: Filter) {
	const when =
		f.match === 'always'
			? 'Every message'
			: `If ${f.rules.map(describeRule).join(f.match === 'any' ? ' or ' : ' and ')}`;
	const what = f.actions.map(describeAction).join(', ');
	return `${when}: ${what}`;
}

// The filter being edited: its index, or null for a new one.
let draft = $state<Filter | null>(null);
let draftIndex = $state<number | null>(null);

const blankRule = (): FilterRule => ({ field: 'subject', op: 'contains', value: '' });

function newFilter() {
	draftIndex = null;
	draft = {
		name: '',
		enabled: true,
		match: 'all',
		rules: [blankRule()],
		actions: [
			{
				type: 'move',
				folder:
					targetFolders.find((f) => f.special === 'archive')?.path ??
					targetFolders[0]?.path ??
					'INBOX'
			}
		],
		raw: null
	};
}

function editFilter(i: number) {
	if (!filters) return;
	draftIndex = i;
	draft = structuredClone($state.snapshot(filters.filters[i]));
}

function setField(r: FilterRule, field: FilterRule['field']) {
	const wasSize = r.field === 'size';
	r.field = field;
	if (field === 'size' && !wasSize) {
		r.op = 'over';
		r.value = '';
	} else if (field !== 'size' && wasSize) {
		r.op = 'contains';
		r.value = '';
	}
}

function setAction(i: number, type: FilterAction['type']) {
	if (!draft) return;
	const first = targetFolders[0]?.path ?? 'INBOX';
	const a: FilterAction =
		type === 'move' || type === 'copy'
			? { type, folder: first }
			: type === 'forward' || type === 'forward_copy'
				? { type, to: '' }
				: { type };
	draft.actions[i] = a;
}

function setMatch(m: Filter['match']) {
	if (!draft) return;
	draft.match = m;
	if (m === 'always') draft.rules = [];
	else if (!draft.rules.length) draft.rules = [blankRule()];
}

async function saveDraft(e: SubmitEvent) {
	e.preventDefault();
	if (!filters || !draft) return;
	const list = [...$state.snapshot(filters.filters)];
	const f = $state.snapshot(draft);
	if (draftIndex === null) list.push(f);
	else list[draftIndex] = f;
	if (await saveFilters({ ...$state.snapshot(filters), filters: list }, 'Filter saved'))
		draft = null;
}

async function changeFilters(fn: (list: Filter[]) => void, done: string) {
	if (!filters) return;
	const list = [...$state.snapshot(filters.filters)];
	fn(list);
	await saveFilters({ ...$state.snapshot(filters), filters: list }, done);
}

function deleteFilter(i: number) {
	if (!filters || !confirm(`Delete the filter “${filters.filters[i].name}”?`)) return;
	changeFilters((l) => l.splice(i, 1), 'Filter deleted');
}

function moveFilter(i: number, by: -1 | 1) {
	changeFilters((l) => {
		const [f] = l.splice(i, 1);
		l.splice(i + by, 0, f);
	}, 'Order saved');
}

function toggleFilter(i: number, on: boolean) {
	changeFilters(
		(l) => (l[i] = { ...l[i], enabled: on }),
		on ? 'Filter turned on' : 'Filter turned off'
	);
}

// ---- Out of office ----------------------------------------------------------------------
let vacation = $state<Vacation>({
	enabled: false,
	subject: '',
	body: '',
	start: null,
	end: null,
	zone: null,
	days: null,
	addresses: []
});

/** The browser's UTC offset as Sieve wants it: "+0800". */
function zone() {
	const m = -new Date().getTimezoneOffset();
	const a = Math.abs(m);
	return `${m >= 0 ? '+' : '-'}${String(Math.floor(a / 60)).padStart(2, '0')}${String(a % 60).padStart(2, '0')}`;
}

const today = () => new Date().toLocaleDateString('sv'); // YYYY-MM-DD, local
const day = (d: string) =>
	new Date(`${d}T00:00`).toLocaleDateString(undefined, {
		day: 'numeric',
		month: 'long',
		year: 'numeric'
	});

const vacationStatus = $derived.by(() => {
	const v = filters?.vacation;
	if (!v?.enabled) return 'Off';
	if (v.end && v.end < today()) return `Ended on ${day(v.end)}`;
	if (v.start && v.start > today())
		return `Scheduled: replies from ${day(v.start)}${v.end ? ` to ${day(v.end)}` : ''}`;
	return v.end ? `On until ${day(v.end)}` : 'On: replying to new mail';
});

async function saveVacation(e: SubmitEvent) {
	e.preventDefault();
	if (!filters) return;
	const v = $state.snapshot(vacation);
	const dated = !!(v.start || v.end);
	const next = {
		...v,
		subject: v.subject.trim(),
		start: v.start || null,
		end: v.end || null,
		days: v.days ? Number(v.days) : null,
		zone: dated ? zone() : null
	};
	await saveFilters(
		{ ...$state.snapshot(filters), vacation: next },
		next.enabled ? 'Automatic reply is on' : 'Automatic reply saved (off)'
	);
}

// ---- Saved replies ------------------------------------------------------------------------
let responses = $state<Response[] | null>(null);
let editingResponse = $state<ResponseInput | null>(null);

async function loadResponses() {
	try {
		responses = await api<Response[]>('GET', '/responses');
	} catch (e) {
		fail(e);
	}
}

async function saveResponse(e: SubmitEvent) {
	e.preventDefault();
	if (!editingResponse) return;
	try {
		responses = await api<Response[]>('POST', '/responses', editingResponse);
		editingResponse = null;
		toast('Saved reply saved');
	} catch (err) {
		fail(err);
	}
}

async function deleteResponse(r: Response) {
	if (!confirm(`Delete the saved reply “${r.name}”?`)) return;
	try {
		responses = await api<Response[]>('DELETE', `/responses/${r.id}`);
	} catch (e) {
		fail(e);
	}
}

// ---- Identities -------------------------------------------------------------------------
let identities = $state<Identity[]>([]);
let editing = $state<IdentityInput | null>(null);

let identitiesLoaded = $state(false);
async function loadIdentities() {
	try {
		identities = await api<Identity[]>('GET', '/identities');
		identitiesLoaded = true;
	} catch (e) {
		fail(e);
	}
}

function edit(i?: Identity) {
	editing = i
		? {
				id: i.id,
				name: i.name,
				reply_to: i.reply_to,
				signature: i.signature,
				signature_html: i.signature_html,
				is_default: i.is_default
			}
		: { id: null, name: '', reply_to: '', signature: '', signature_html: '', is_default: false };
	formatted = !!i?.signature_html;
}

/** Edit the formatted (rich-text) signature instead of the plain one. */
let formatted = $state(false);

/** A picture pasted into a signature is kept inside it (a data: URL), up to 200 KB. */
async function signatureImage(file: File) {
	if (file.size > 200 * 1024) {
		toast('Pictures in a signature can be up to 200 KB', 'error');
		return null;
	}
	const url = await new Promise<string>((ok, err) => {
		const r = new FileReader();
		r.onload = () => ok(String(r.result));
		r.onerror = err;
		r.readAsDataURL(file);
	});
	return { id: 'sig', url };
}

async function saveIdentity(e: SubmitEvent) {
	e.preventDefault();
	if (!editing) return;
	if (!formatted) editing.signature_html = '';
	try {
		identities = await api<Identity[]>('POST', '/identities', editing);
		editing = null;
		toast('Identity saved');
	} catch (err) {
		fail(err);
	}
}

async function deleteIdentity(i: Identity) {
	if (i.id === null || !confirm(`Delete the identity “${i.name || i.email}”?`)) return;
	try {
		identities = await api<Identity[]>('DELETE', `/identities/${i.id}`);
	} catch (e) {
		fail(e);
	}
}

// ---- Contacts ---------------------------------------------------------------------------
let contacts = $state<Contact[]>([]);
let filter = $state('');
let newName = $state('');
let newEmail = $state('');
let editingContact = $state<number | null>(null);
/** Import contacts' groups too (vCard CATEGORIES, Gmail labels, Outlook categories). */
let importGroups = $state(true);
/** Busts the browser's copy of a photo after it changes. */
let photoBust = $state(0);
const KIND_LABEL: Record<string, string> = {
	mobile: 'Mobile',
	work: 'Work',
	home: 'Home',
	other: 'Other',
	'': 'Phone'
};
const birthdayText = (b: string) =>
	new Date(`${b}T12:00:00`).toLocaleDateString(undefined, {
		day: 'numeric',
		month: 'long',
		year: 'numeric'
	});

const shortcuts = SHORTCUTS;

// ---- Contact groups -----------------------------------------------------------------------
let groups = $state<ContactGroup[]>([]);
/** Shown group, or null for everyone. */
let groupId = $state<number | null>(null);
const group = $derived(groups.find((g) => g.id === groupId) ?? null);
/** Inline name field: a new group (optionally created for `andAdd`), or renaming `group`. */
let groupEdit = $state<{ mode: 'new'; andAdd: number | null } | { mode: 'rename' } | null>(null);
let groupName = $state('');

async function loadGroups() {
	try {
		groups = await api<ContactGroup[]>('GET', '/groups');
	} catch (e) {
		fail(e);
	}
}

function startGroup(andAdd: number | null = null) {
	groupEdit = { mode: 'new', andAdd };
	groupName = '';
}

async function commitGroup(e: SubmitEvent) {
	e.preventDefault();
	if (!groupEdit) return;
	const name = groupName.trim();
	if (!name) {
		groupEdit = null;
		return;
	}
	try {
		if (groupEdit.mode === 'rename' && group) {
			await api<ContactGroup>('POST', '/groups', { id: group.id, name });
		} else if (groupEdit.mode === 'new') {
			const g = await api<ContactGroup>('POST', '/groups', { id: null, name });
			if (groupEdit.andAdd !== null)
				await api<ContactGroup>('POST', `/groups/${g.id}/members`, {
					contacts: [groupEdit.andAdd],
					add: true
				});
			toast(groupEdit.andAdd !== null ? `Added to new group “${name}”` : `Group “${name}” created`);
			if (groupEdit.andAdd === null) groupId = g.id;
		}
		groupEdit = null;
		await loadGroups();
	} catch (err) {
		fail(err);
	}
}

async function deleteGroup() {
	if (!group || !confirm(`Delete the group “${group.name}”? The contacts in it stay.`)) return;
	try {
		await api('DELETE', `/groups/${group.id}`);
		groupId = null;
		await loadGroups();
	} catch (e) {
		fail(e);
	}
}

async function toggleMember(g: ContactGroup, c: Contact) {
	const add = !g.members.includes(c.id);
	try {
		const updated = await api<ContactGroup>('POST', `/groups/${g.id}/members`, {
			contacts: [c.id],
			add
		});
		groups = groups.map((x) => (x.id === g.id ? updated : x));
		toast(add ? `Added to ${g.name}` : `Removed from ${g.name}`);
	} catch (e) {
		fail(e);
	}
}

function groupItems(c: Contact): MenuItem[] {
	return [
		{ heading: 'Groups' },
		...groups.map((g) => ({
			label: g.name,
			checked: g.members.includes(c.id),
			run: () => toggleMember(g, c)
		})),
		...(groups.length ? (['separator'] as const) : []),
		{ label: 'New group…', run: () => startGroup(c.id) }
	];
}

function writeTo(list: Contact[]) {
	const to = list.map((c) => full({ name: c.name || null, email: c.email })).join(', ');
	goto(`/mail/compose?${qs({ to })}`);
}

const shown = $derived(
	contacts.filter(
		(c) =>
			(!group || group.members.includes(c.id)) &&
			`${c.name} ${c.email}`.toLowerCase().includes(filter.trim().toLowerCase())
	)
);

let contactsLoaded = $state(false);
async function loadContacts() {
	try {
		contacts = await api<Contact[]>('GET', '/contacts');
		contactsLoaded = true;
	} catch (e) {
		fail(e);
	}
}

async function addContact(e: SubmitEvent) {
	e.preventDefault();
	try {
		await api<Contact>('POST', '/contacts', {
			id: null,
			name: newName,
			email: newEmail,
			phone: '',
			organization: '',
			title: '',
			notes: ''
		});
		newName = newEmail = '';
		await loadContacts();
	} catch (err) {
		fail(err);
	}
}

async function contactSaved() {
	editingContact = null;
	photoBust++;
	await loadContacts();
}

async function deleteContact(c: Contact) {
	if (!confirm(`Delete ${c.name || c.email} from your contacts?`)) return;
	contacts = contacts.filter((x) => x.id !== c.id);
	try {
		await api('DELETE', `/contacts/${c.id}`);
	} catch (e) {
		fail(e);
		loadContacts();
	}
}

// ---- Folders: which ones the folder list shows ---------------------------------------------
async function setShown(path: string, on: boolean) {
	try {
		await api('POST', '/folders/subscribe', { folder: path, subscribed: on });
		const f = app.folders.find((x) => x.path === path);
		if (f) f.subscribed = on;
	} catch (e) {
		fail(e);
	}
}

// ---- Password ---------------------------------------------------------------------------
let pw = $state({ current: '', next: '', again: '' });
let pwBusy = $state(false);
async function changePassword(e: SubmitEvent) {
	e.preventDefault();
	if (pw.next !== pw.again) {
		toast('The new passwords don’t match', 'error');
		return;
	}
	pwBusy = true;
	try {
		await api('POST', '/password', { current: pw.current, new: pw.next });
		pw = { current: '', next: '', again: '' };
		toast('Password changed. Other devices were signed out; sign in there with the new one.');
	} catch (err) {
		fail(err);
	} finally {
		pwBusy = false;
	}
}

// ---- Contacts: vCard import -------------------------------------------------------------------
let vcardInput = $state<HTMLInputElement>();
async function importVcards(files: FileList | null) {
	if (!files?.length) return;
	const form = new FormData();
	for (const f of files) form.append('file', f);
	if (importGroups) form.append('groups', '1');
	try {
		const r = await api<{ imported: number; skipped: number }>('POST', '/contacts/import', form);
		toast(
			`${r.imported} contact${r.imported === 1 ? '' : 's'} imported${r.skipped ? `, ${r.skipped} skipped` : ''}`
		);
		await loadContacts();
	} catch (e) {
		fail(e);
	} finally {
		if (vcardInput) vcardInput.value = '';
	}
}

// ---- Tabs: on a phone the strip scrolls; keep the open one in view ------------------------
let tabsEl = $state<HTMLElement>();
$effect(() => {
	void tab;
	tabsEl
		?.querySelector<HTMLElement>('[aria-current=page]')
		?.scrollIntoView({ block: 'nearest', inline: 'center' });
});

// ---- Templates (made from compose: "Save this message as a template") ----------------------
let templates = $state<Template[]>([]);
async function loadTemplates() {
	try {
		templates = await api<Template[]>('GET', '/templates');
	} catch (e) {
		fail(e);
	}
}
async function deleteTemplate(t: Template) {
	if (!confirm(`Delete the template “${t.name}”?`)) return;
	try {
		templates = await api<Template[]>('DELETE', `/templates/${t.id}`);
	} catch (e) {
		fail(e);
	}
}

// ---- Storage: what takes the space ----------------------------------------------------------
let storage = $state<Storage | null>(null);
let storageBusy = $state(false);
async function loadStorage() {
	storageBusy = true;
	try {
		storage = await api<Storage>('GET', '/storage');
	} catch (e) {
		fail(e);
	} finally {
		storageBusy = false;
	}
}
async function deleteBig(folder: string, uid: number) {
	try {
		await api('POST', '/messages/delete', { folder, uids: [uid] });
		toast('Moved to Trash. Empty Trash to free the space.');
		app.changed++;
		await loadStorage();
	} catch (e) {
		fail(e);
	}
}
const folderLabel = (path: string) => app.folders.find((f) => f.path === path)?.name ?? path;

// ---- Labels -------------------------------------------------------------------------------
function renameLabel(i: number, name: string) {
	const labels = [...app.prefs.labels];
	labels[i] = name;
	savePrefs({ labels });
}

// A "filter messages like this" link from the reader opens a new filter, filled in.
let prefilled = false;
$effect(() => {
	const p = page.url.searchParams;
	if (tab !== 'filters' || !filters || prefilled || p.get('new') !== 'from') return;
	prefilled = true;
	newFilter();
	if (draft) {
		draft.name = `From ${p.get('name') || p.get('email')}`;
		draft.rules = [{ field: 'from', op: 'contains', value: p.get('email') ?? '' }];
	}
});

$effect(() => {
	if (tab === 'identities') loadIdentities();
	if (tab === 'responses') {
		loadResponses();
		loadTemplates();
	}
	if (tab === 'storage') loadStorage();
	if (tab === 'contacts') {
		loadContacts();
		loadGroups();
	}
	if ((tab === 'filters' || tab === 'vacation') && brand.filters && !filters) loadFilters();
});
</script>

<svelte:head><title>{pageTitle('Settings')}</title></svelte:head>

<section class="settings">
	<div class="bar">
		<button class="icon-btn menu" aria-label="Folders" onclick={() => (app.drawer = true)}><Icon name="menu" /></button>
		<h1>Settings</h1>
	</div>
	<nav class="tabs" aria-label="Settings sections" bind:this={tabsEl}>
		{#each tabs as [id, label] (id)}
			<a href="/mail/settings?{qs({ tab: id })}" class:active={tab === id} aria-current={tab === id ? 'page' : undefined}>{label}</a>
		{/each}
	</nav>

	<div class="body">
		{#if tab === 'general'}
			<div class="group">
				<h2>Appearance</h2>
				<div class="choice" role="radiogroup" aria-label="Theme">
					{#each [['system', 'Match system'], ['light', 'Light'], ['dark', 'Dark']] as [v, label] (v)}
						<label>
							<input type="radio" name="theme" checked={app.prefs.theme === v} onchange={() => savePrefs({ theme: v as Prefs['theme'] })} />
							{label}
						</label>
					{/each}
				</div>
			</div>
			<div class="group">
				<h2>Message list</h2>
				<label class="line">
					<span>Messages per page</span>
					<select class="field small" value={String(app.prefs.page_size)} onchange={(e) => savePrefs({ page_size: Number(e.currentTarget.value) })}>
						{#each [25, 50, 100, 200] as n (n)}<option value={String(n)}>{n}</option>{/each}
					</select>
				</label>
				<label class="line">
					<input type="checkbox" checked={app.prefs.conversations} onchange={(e) => savePrefs({ conversations: e.currentTarget.checked })} />
					<span>Group messages into conversations</span>
				</label>
				<label class="line">
					<span>Mark messages as read</span>
					<select class="field small" value={String(app.prefs.mark_read_seconds)} onchange={(e) => savePrefs({ mark_read_seconds: Number(e.currentTarget.value) })}>
						{#each [[0, 'As soon as I open them'], [5, 'After 5 seconds'], [10, 'After 10 seconds'], [20, 'After 20 seconds'], [30, 'After 30 seconds'], [-1, 'Never (I mark them)']] as [v, label] (v)}<option value={String(v)}>{label}</option>{/each}
					</select>
				</label>
				<label class="line">
					<span>When a message asks for a read receipt</span>
					<select class="field small" value={app.prefs.receipts} onchange={(e) => savePrefs({ receipts: e.currentTarget.value as Prefs['receipts'] })}>
						{#each [['ask', 'Ask me'], ['contacts_else_ask', 'Send to my contacts, ask for others'], ['contacts_else_ignore', 'Send to my contacts, ignore others'], ['always', 'Always send'], ['ignore', 'Never send']] as [v, label] (v)}<option value={v}>{label}</option>{/each}
					</select>
				</label>
			</div>
			<div class="group">
				<h2>Writing</h2>
				<label class="line">
					<input type="checkbox" checked={app.prefs.compose_html} onchange={(e) => savePrefs({ compose_html: e.currentTarget.checked })} />
					<span>Write new messages in rich text (bold, lists, links, images)</span>
				</label>
				<label class="line">
					<input type="checkbox" checked={app.prefs.spellcheck} onchange={(e) => savePrefs({ spellcheck: e.currentTarget.checked })} />
					<span>Underline spelling mistakes while I write</span>
				</label>
				<label class="line">
					<span>Spelling language</span>
					<select class="field small" value={app.prefs.compose_lang} disabled={!app.prefs.spellcheck} onchange={(e) => savePrefs({ compose_lang: e.currentTarget.value })}>
						{#each SPELL_LANGS as [v, label] (v)}<option value={v}>{label}</option>{/each}
					</select>
				</label>
				<p class="hint">Your browser checks the spelling, on your device: nothing is sent anywhere. Some browsers need that language’s dictionary turned on in their own settings.</p>
			</div>
			<div class="group">
				<h2>App</h2>
				{#if pwa.installed}
					<p class="hint">You’re using {brand.app_name} as an installed app.</p>
				{:else if pwa.prompt}
					<p class="hint">Install {brand.app_name} to open it from your home screen or dock, in its own window, with the unread count on its icon.</p>
					<button class="btn" onclick={installApp}><Icon name="download" size={16} /> Install app</button>
				{:else if appleMobile()}
					<p class="hint">
						To put {brand.app_name} on your home screen, in Safari tap <strong>Share</strong> (on iOS 26 it is in the
						<strong>•••</strong> menu next to the address bar; before that, the square with an arrow), then
						<strong>Add to Home Screen</strong> and keep <strong>Open as Web App</strong> on. It opens full screen, like an app.
					</p>
				{:else}
					<p class="hint">Your browser can install {brand.app_name} as an app from its menu (look for “Install” or “Add to Home screen”).</p>
				{/if}
			</div>
			<div class="group">
				<h2>New mail</h2>
				<p class="hint">While {brand.app_name} is open in a tab, new mail in Inbox can alert you.</p>
				<label class="line">
					<input type="checkbox" checked={app.prefs.notify_desktop && alertPermission === 'granted'} onchange={(e) => setDesktopAlerts(e.currentTarget.checked)} />
					<span>Show a desktop notification when the tab isn’t in front</span>
				</label>
				{#if app.prefs.notify_desktop && alertPermission === 'denied'}
					<p class="warn">Notifications are blocked for this site. Allow them in your browser’s site settings to see them.</p>
				{/if}
				<label class="line">
					<input type="checkbox" checked={app.prefs.notify_sound} onchange={(e) => savePrefs({ notify_sound: e.currentTarget.checked })} />
					<span>Play a sound</span>
				</label>
				<button
					class="btn"
					disabled={!app.prefs.notify_sound && !(app.prefs.notify_desktop && alertPermission === 'granted')}
					onclick={() => testAlert(app.prefs.notify_desktop, app.prefs.notify_sound)}><Icon name="bell" size={16} /> Test</button
				>
			</div>
			<div class="group">
				<h2>Sending</h2>
				<label class="line">
					<input type="checkbox" checked={app.prefs.reply_in_folder} onchange={(e) => savePrefs({ reply_in_folder: e.currentTarget.checked })} />
					<span>Keep my replies in the folder of the message I answer (instead of Sent)</span>
				</label>
				<label class="line">
					<span>Undo send</span>
					<select class="field small" value={String(app.prefs.undo_send_seconds)} onchange={(e) => savePrefs({ undo_send_seconds: Number(e.currentTarget.value) })}>
						{#each [[0, 'Off'], [5, '5 seconds'], [10, '10 seconds'], [20, '20 seconds'], [30, '30 seconds']] as [v, label] (v)}<option value={String(v)}>{label}</option>{/each}
					</select>
				</label>
				<p class="hint">After you press Send, the message waits this long so you can undo it. Keep the tab open until it has gone.</p>
			</div>
			<div class="group" id="labels">
				<h2>Labels</h2>
				<p class="hint">Colour messages with up to five labels (Thunderbird sees the same ones). Rename them here.</p>
				<div class="label-names">
					{#each allLabels() as l, i (l.n)}
						<label class="lname"
							><span class="ldot" style:background={l.color}></span>
							<input class="field" value={l.name} maxlength="30" aria-label="Label {l.n} name" onchange={(e) => renameLabel(i, e.currentTarget.value)} /></label
						>
					{/each}
				</div>
			</div>
			<div class="group">
				<h2>Security</h2>
				<label class="line">
					<span>Sign out after</span>
					<select class="field small" value={String(app.prefs.auto_logout_minutes)} onchange={(e) => savePrefs({ auto_logout_minutes: Number(e.currentTarget.value) })}>
						{#each [[0, 'never (12 idle hours)'], [5, '5 minutes'], [15, '15 minutes'], [30, '30 minutes'], [60, '1 hour'], [240, '4 hours']] as [v, label] (v)}<option value={String(v)}>{label}</option>{/each}
					</select>
					<span class="hint inline-hint">without activity</span>
				</label>
			</div>
			<div class="group">
				<h2>Privacy</h2>
				<p class="hint">Remote images can tell the sender when and where you opened a message.</p>
				<div class="choice column" role="radiogroup" aria-label="Load remote images">
					{#each [['never', 'Always ask before showing remote images'], ['contacts', 'Show them for people in my contacts'], ['always', 'Always show remote images']] as [v, label] (v)}
						<label>
							<input type="radio" name="images" checked={app.prefs.remote_images === v} onchange={() => savePrefs({ remote_images: v as Prefs['remote_images'] })} />
							{label}
						</label>
					{/each}
				</div>
			</div>
		{:else if tab === 'filters'}
			<p class="hint">
				Filters run on the mail server as mail arrives, so they work even when {brand.app_name} is closed. They run
				from top to bottom.
			</p>
			{#if !filters}
				{#if filtersFailed}
					<button class="btn" onclick={loadFilters}>Try again</button>
				{:else}
					<div aria-busy="true"><Skeleton kind="lines" count={3} /></div>
				{/if}
			{:else}
				<ul class="cards filters">
					{#each filters.filters as f, i (i)}
						<li class:off={!f.enabled}>
							{#if f.raw === null}
								<input
									type="checkbox"
									class="switch"
									role="switch"
									checked={f.enabled}
									disabled={saving}
									aria-label="{f.name}: {f.enabled ? 'on' : 'off'}"
									onchange={(e) => toggleFilter(i, e.currentTarget.checked)}
								/>
							{/if}
							<div class="card-main">
								<strong>{f.name}</strong>
								{#if !f.enabled}<span class="badge muted">Off</span>{/if}
								{#if f.raw === null}
									<div class="sub">{describe(f)}</div>
								{:else}
									<div class="sub">Made in another program. It keeps working; change it there.</div>
									<details>
										<summary>Show the rule</summary>
										<pre class="raw">{f.raw}</pre>
									</details>
								{/if}
							</div>
							<div class="order">
								<button class="icon-btn small" aria-label="Move {f.name} up" disabled={i === 0 || saving} onclick={() => moveFilter(i, -1)}><Icon name="up" size={16} /></button>
								<button class="icon-btn small" aria-label="Move {f.name} down" disabled={i === filters.filters.length - 1 || saving} onclick={() => moveFilter(i, 1)}><Icon name="down" size={16} /></button>
							</div>
							{#if f.raw === null}<button class="btn" onclick={() => editFilter(i)}>Edit</button>{/if}
							<button class="icon-btn" aria-label="Delete filter {f.name}" disabled={saving} onclick={() => deleteFilter(i)}><Icon name="trash" /></button>
						</li>
					{:else}
						<li class="empty">No filters yet. A filter can sort mail into folders, forward it, star it or delete it as it arrives.</li>
					{/each}
				</ul>
				{#if draft}
					<form class="editor" onsubmit={saveDraft}>
						<h2>{draftIndex === null ? 'New filter' : 'Edit filter'}</h2>
						<label><span>Name</span><input class="field" bind:value={draft.name} required maxlength="100" placeholder="Newsletters" /></label>
						<label>
							<span>Apply to</span>
							<select class="field" value={draft.match} onchange={(e) => setMatch(e.currentTarget.value as Filter['match'])}>
								<option value="all">Messages that match all of these conditions</option>
								<option value="any">Messages that match any of these conditions</option>
								<option value="always">Every incoming message</option>
							</select>
						</label>
						{#if draft.match !== 'always'}
							<fieldset>
								<legend>Conditions</legend>
								{#each draft.rules as r, ri (ri)}
									<div class="rule">
										<select class="field" value={r.field} aria-label="Field" onchange={(e) => setField(r, e.currentTarget.value as FilterRule['field'])}>
											{#each fieldLabels as [k, label] (k)}<option value={k}>{label}</option>{/each}
										</select>
										<select class="field" bind:value={r.op} aria-label="Comparison">
											{#each r.field === 'size' ? sizeOps : textOps as [k, label] (k)}<option value={k}>{label}</option>{/each}
										</select>
										<input
											class="field grow"
											bind:value={r.value}
											required
											aria-label="Value"
											placeholder={r.field === 'size' ? 'e.g. 5M' : r.field === 'from' ? 'name or address' : 'text'}
										/>
										<button
											type="button"
											class="icon-btn"
											aria-label="Remove condition"
											disabled={draft.rules.length === 1}
											onclick={() => draft?.rules.splice(ri, 1)}><Icon name="x" /></button
										>
									</div>
								{/each}
								<button type="button" class="btn link" onclick={() => draft?.rules.push(blankRule())}>+ Add a condition</button>
							</fieldset>
						{/if}
						<fieldset>
							<legend>Then</legend>
							{#each draft.actions as a, ai (ai)}
								<div class="rule">
									<select class="field" value={a.type} aria-label="Action" onchange={(e) => setAction(ai, e.currentTarget.value as FilterAction['type'])}>
										{#each actionLabels as [k, label] (k)}<option value={k}>{label}</option>{/each}
									</select>
									{#if a.type === 'move' || a.type === 'copy'}
										<select class="field grow" bind:value={a.folder} aria-label="Folder">
											{#each targetFolders as f (f.path)}<option value={f.path}>{f.name}</option>{/each}
										</select>
									{:else if a.type === 'forward' || a.type === 'forward_copy'}
										<input class="field grow" type="email" bind:value={a.to} required aria-label="Address" placeholder="someone@example.com" />
									{:else}
										<span class="grow"></span>
									{/if}
									<button
										type="button"
										class="icon-btn"
										aria-label="Remove action"
										disabled={draft.actions.length === 1}
										onclick={() => draft?.actions.splice(ai, 1)}><Icon name="x" /></button
									>
								</div>
							{/each}
							<button type="button" class="btn link" onclick={() => draft?.actions.push({ type: 'mark_read' })}>+ Add an action</button>
						</fieldset>
						<div class="row-actions">
							<button class="btn primary" type="submit" disabled={saving}>Save filter</button>
							<button class="btn" type="button" onclick={() => (draft = null)}>Cancel</button>
						</div>
					</form>
				{:else}
					<button class="btn" onclick={newFilter}><Icon name="filter" size={16} /> New filter</button>
				{/if}
			{/if}
		{:else if tab === 'vacation'}
			<p class="hint">
				An automatic reply to people who write to you while you’re away. The mail server sends it, so it works even when
				{brand.app_name} is closed, and each sender gets it once every few days, not for every message.
			</p>
			{#if !filters}
				{#if filtersFailed}
					<button class="btn" onclick={loadFilters}>Try again</button>
				{:else}
					<div aria-busy="true"><Skeleton kind="lines" count={3} /></div>
				{/if}
			{:else}
				<p class="status" class:on={filters.vacation.enabled}><strong>Status:</strong> {vacationStatus}</p>
				<form class="editor" onsubmit={saveVacation}>
					<label class="line"><input type="checkbox" bind:checked={vacation.enabled} /> <span>Send an automatic reply</span></label>
					<label><span>Subject</span><input class="field" bind:value={vacation.subject} maxlength="200" placeholder="Out of office" /></label>
					<label><span>Message</span><textarea class="field" rows="6" bind:value={vacation.body} required={vacation.enabled} placeholder="I’m away until Monday and will reply when I’m back."></textarea></label>
					<div class="dates">
						<label><span>First day (optional)</span><input class="field" type="date" bind:value={vacation.start} /></label>
						<label><span>Last day (optional)</span><input class="field" type="date" bind:value={vacation.end} min={vacation.start ?? undefined} /></label>
					</div>
					<label>
						<span>Reply to the same person at most once every</span>
						<span class="inline">
							<input class="field small-num" type="number" min="1" max="365" bind:value={vacation.days} placeholder="7" aria-label="Days between replies" /> days
						</span>
					</label>
					<div class="row-actions">
						<button class="btn primary" type="submit" disabled={saving}>Save</button>
					</div>
				</form>
			{/if}
		{:else if tab === 'responses'}
			<p class="hint">Text you write often. Insert one while writing with the saved-replies button next to Send.</p>
			{#if !responses}<div aria-busy="true"><Skeleton kind="lines" count={2} /></div>{/if}
			<ul class="cards">
				{#each responses ?? [] as r (r.id)}
					<li>
						<div class="card-main">
							<strong>{r.name}</strong>
							<pre class="sig">{r.text}</pre>
						</div>
						<button class="btn" onclick={() => (editingResponse = { id: r.id, name: r.name, text: r.text })}>Edit</button>
						<button class="icon-btn" aria-label="Delete saved reply {r.name}" onclick={() => deleteResponse(r)}><Icon name="trash" /></button>
					</li>
				{:else}
					{#if responses}<li class="empty">No saved replies yet.</li>{/if}
				{/each}
			</ul>
			{#if editingResponse}
				<form class="editor" onsubmit={saveResponse}>
					<h2>{editingResponse.id === null ? 'New saved reply' : 'Edit saved reply'}</h2>
					<label><span>Name</span><input class="field" bind:value={editingResponse.name} required maxlength="100" placeholder="Thanks, received" /></label>
					<label><span>Text</span><textarea class="field" rows="6" bind:value={editingResponse.text} required></textarea></label>
					<div class="row-actions">
						<button class="btn primary" type="submit">Save</button>
						<button class="btn" type="button" onclick={() => (editingResponse = null)}>Cancel</button>
					</div>
				</form>
			{:else}
				<button class="btn" onclick={() => (editingResponse = { id: null, name: '', text: '' })}>+ New saved reply</button>
			{/if}
			<div class="group templates">
				<h2>Templates</h2>
				<p class="hint">Whole messages to start from: recipients, subject and text. Make one while writing, with “Save this message as a template” in the saved-replies menu.</p>
				<ul class="cards">
					{#each templates as t (t.id)}
						<li>
							<div class="card-main">
								<strong>{t.name}</strong>
								<div class="sub">{[t.to && `To ${t.to}`, t.subject && `“${t.subject}”`].filter(Boolean).join(' · ') || 'No recipients or subject'}</div>
							</div>
							<button class="icon-btn" aria-label="Delete template {t.name}" onclick={() => deleteTemplate(t)}><Icon name="trash" /></button>
						</li>
					{:else}
						<li class="empty">No templates yet.</li>
					{/each}
				</ul>
			</div>
		{:else if tab === 'folders'}
			<p class="hint">Choose which folders the folder list shows. Hidden folders keep their mail and stay searchable.</p>
			<ul class="cards folders">
				{#each app.folders as f (f.path)}
					<li style:padding-left="{(f.delimiter ? f.path.split(f.delimiter).length - 1 : 0) * 18}px">
						<div class="card-main"><strong>{f.name}</strong> <span class="sub">{f.total} messages</span></div>
						{#if f.special}
							<span class="sub">Always shown</span>
						{:else}
							<label class="line"><input type="checkbox" checked={f.subscribed} onchange={(e) => setShown(f.path, e.currentTarget.checked)} /> <span>Show</span></label>
						{/if}
					</li>
				{/each}
			</ul>
		{:else if tab === 'storage'}
			{#if !storage}
				<div aria-busy="true"><Skeleton kind="lines" count={4} /></div>
			{:else}
				{#if storage.quota}
					{@const q = storage.quota}
					<div class="group">
						<h2>Used</h2>
						<p class="big-used">{size(q.used)}{q.limit ? ` of ${size(q.limit)}` : ''}</p>
						{#if q.limit}<div class="meter"><span style:width="{Math.min(100, (q.used / q.limit) * 100)}%"></span></div>{/if}
					</div>
				{/if}
				<div class="group">
					<h2>Folders</h2>
					<ul class="sizes">
						{#each storage.folders as f (f.path)}
							<li>
								<a href="/mail?{qs({ f: f.path })}">{f.name}</a>
								<span class="sub">{f.messages} messages</span>
								<span class="track"><span style:width="{storage.folders[0]?.bytes ? (f.bytes / storage.folders[0].bytes) * 100 : 0}%"></span></span>
								<strong>{size(f.bytes)}</strong>
							</li>
						{/each}
					</ul>
				</div>
				<div class="group">
					<h2>Largest messages</h2>
					{#if !storage.largest.length}
						<p class="hint">Nothing over 256 KB.</p>
					{:else}
						<ul class="cards big">
							{#each storage.largest as h (`${h.folder}/${h.message.uid}`)}
								<li>
									<div class="card-main">
										<a href="/mail?{qs({ f: h.folder, m: h.message.uid })}"><strong>{h.message.subject || '(no subject)'}</strong></a>
										<div class="sub">{h.message.from?.name || h.message.from?.email || ''} · {folderLabel(h.folder)}</div>
									</div>
									<strong class="msize">{size(h.message.size)}</strong>
									<button class="icon-btn" aria-label="Delete {h.message.subject}" disabled={storageBusy} onclick={() => deleteBig(h.folder, h.message.uid)}><Icon name="trash" /></button>
								</li>
							{/each}
						</ul>
					{/if}
				</div>
			{/if}
		{:else if tab === 'password'}
			<p class="hint">Changes the password of <strong>{app.email}</strong> on the mail server, for every app you read mail with.</p>
			<form class="editor" onsubmit={changePassword}>
				<label><span>Current password</span><input class="field" type="password" autocomplete="current-password" bind:value={pw.current} required /></label>
				<label><span>New password (at least 10 characters)</span><input class="field" type="password" autocomplete="new-password" minlength="10" bind:value={pw.next} required /></label>
				<label><span>New password again</span><input class="field" type="password" autocomplete="new-password" minlength="10" bind:value={pw.again} required /></label>
				<div class="row-actions"><button class="btn primary" type="submit" disabled={pwBusy}><Icon name="lock" size={16} /> Change password</button></div>
			</form>
		{:else if tab === 'identities'}
			<p class="hint">
				Identities change the name people see, where replies go, and your signature. Mail is always
				sent from <strong>{app.email}</strong>.
			</p>
			{#if !identitiesLoaded}<div aria-busy="true"><Skeleton kind="lines" count={2} /></div>{/if}
			<ul class="cards">
				{#each identities as i (i.id ?? 'builtin')}
					<li>
						<div class="card-main">
							<strong>{i.name || 'No name'}</strong>
							{#if i.is_default}<span class="badge">Default</span>{/if}
							<div class="sub">{i.email}{i.reply_to ? ` · replies to ${i.reply_to}` : ''}</div>
							{#if i.signature}<pre class="sig">{i.signature}</pre>{/if}
						</div>
						<button class="btn" onclick={() => edit(i)}>Edit</button>
						{#if i.id !== null && identities.length > 1}
							<button class="icon-btn" aria-label="Delete identity" onclick={() => deleteIdentity(i)}><Icon name="trash" /></button>
						{/if}
					</li>
				{/each}
			</ul>
			{#if editing}
				<form class="editor" onsubmit={saveIdentity}>
					<h2>{editing.id === null ? 'New identity' : 'Edit identity'}</h2>
					<label><span>Your name</span><input class="field" bind:value={editing.name} placeholder="Alice Smith" /></label>
					<label><span>Reply-To (optional)</span><input class="field" type="email" bind:value={editing.reply_to} placeholder="replies@example.com" /></label>
					<label class="line"
						><input type="checkbox" bind:checked={formatted} />
						<span>Formatted signature (bold, colours, links, a logo) for rich-text messages</span></label
					>
					{#if formatted}
						<div class="sig-editor" aria-label="Formatted signature">
							<RichEditor bind:html={editing.signature_html} onimage={signatureImage} />
						</div>
					{/if}
					<label
						><span>{formatted ? 'Plain-text signature (for plain messages)' : 'Signature'}</span><textarea
							class="field"
							rows="4"
							bind:value={editing.signature}
						></textarea></label
					>
					<label class="line"><input type="checkbox" bind:checked={editing.is_default} /> <span>Use by default</span></label>
					<div class="row-actions">
						<button class="btn primary" type="submit">Save</button>
						<button class="btn" type="button" onclick={() => (editing = null)}>Cancel</button>
					</div>
				</form>
			{:else}
				<button class="btn" onclick={() => edit()}>+ Add identity</button>
			{/if}
		{:else if tab === 'about'}
			<div class="about">
				<img src="/icons/logo.svg" alt="" width="56" height="56" />
				<div>
					<h2 class="name">{brand.app_name}</h2>
					<p class="hint">Version {brand.version || '—'}</p>
				</div>
			</div>
			<p>
				Free software under the
				<a href="https://www.gnu.org/licenses/agpl-3.0.html" rel="noopener" target="_blank"
					>GNU Affero General Public License v3.0</a
				>. You can get the source code of the version running here:
				<a href={brand.source_url} rel="noopener" target="_blank">{brand.source_url}</a>
			</p>
			<div class="group">
				<h2>Keyboard shortcuts</h2>
				<dl class="keys">
					{#each shortcuts as [k, what] (k)}
						<dt><kbd>{k}</kbd></dt>
						<dd>{what}</dd>
					{/each}
				</dl>
			</div>
		{:else}
			<div class="chips" role="group" aria-label="Groups">
				<button class="chip" class:on={groupId === null} aria-pressed={groupId === null} onclick={() => (groupId = null)}>All contacts</button>
				{#each groups as g (g.id)}
					<button class="chip" class:on={groupId === g.id} aria-pressed={groupId === g.id} onclick={() => (groupId = g.id)}
						>{g.name} <span class="n">{g.members.length}</span></button
					>
				{/each}
				{#if groupEdit?.mode === 'new'}
					<form class="chip-form" onsubmit={commitGroup}>
						<!-- svelte-ignore a11y_autofocus -->
						<input class="field" bind:value={groupName} placeholder="Group name" aria-label="Group name" autofocus maxlength="100" onkeydown={(e) => e.key === 'Escape' && (groupEdit = null)} />
						<button class="btn primary" type="submit">Create</button>
						<button class="btn" type="button" onclick={() => (groupEdit = null)}>Cancel</button>
					</form>
				{:else}
					<button class="chip add-chip" onclick={() => startGroup()}>+ New group</button>
				{/if}
			</div>
			{#if group}
				<div class="group-head">
					{#if groupEdit?.mode === 'rename'}
						<form class="chip-form" onsubmit={commitGroup}>
							<!-- svelte-ignore a11y_autofocus -->
							<input class="field" bind:value={groupName} aria-label="Group name" autofocus maxlength="100" onkeydown={(e) => e.key === 'Escape' && (groupEdit = null)} />
							<button class="btn primary" type="submit">Rename</button>
							<button class="btn" type="button" onclick={() => (groupEdit = null)}>Cancel</button>
						</form>
					{:else}
						<h2>{group.name} <span class="sub">· {group.members.length} {group.members.length === 1 ? 'person' : 'people'}</span></h2>
						<button class="btn" disabled={!shown.length} onclick={() => writeTo(shown)}><Icon name="pen" size={16} /> Write to group</button>
						<button class="btn" onclick={() => { groupEdit = { mode: 'rename' }; groupName = group?.name ?? ''; }}>Rename</button>
						<button class="icon-btn" aria-label="Delete group {group.name}" onclick={deleteGroup}><Icon name="trash" /></button>
					{/if}
				</div>
			{/if}
			<div class="io">
				<button class="btn" onclick={() => vcardInput?.click()}><Icon name="upload" size={16} /> Import vCard or CSV</button>
				<a class="btn" href="/api/contacts/export{group ? `?group=${group.id}` : ''}" download><Icon name="download" size={16} /> Export {group ? group.name : 'all'}</a>
				<input bind:this={vcardInput} type="file" accept=".vcf,.csv,text/vcard,text/csv" multiple class="sr-only" tabindex="-1" aria-hidden="true" onchange={(e) => importVcards(e.currentTarget.files)} />
				<label class="line import-groups"><input type="checkbox" bind:checked={importGroups} /> <span>Import their groups too</span></label>
			</div>
			<form class="add" onsubmit={addContact}>
				<input class="field" placeholder="Name" bind:value={newName} aria-label="Name" />
				<input class="field" type="email" placeholder="email@example.com" required bind:value={newEmail} aria-label="Email" />
				<button class="btn primary" type="submit">Add</button>
			</form>
			{#if contacts.length > 8}
				<input class="field filter" type="search" placeholder="Filter contacts" bind:value={filter} aria-label="Filter contacts" />
			{/if}
			{#if !contactsLoaded}<div aria-busy="true"><Skeleton kind="lines" count={4} /></div>{/if}
			<ul class="contacts">
				{#each shown as c (c.id)}
					<li>
						{#if editingContact === c.id}
							<ContactForm contact={c} onsaved={contactSaved} oncancel={() => (editingContact = null)} />
						{:else}
							{#if c.has_photo}
								<img class="avatar" src="/api/contacts/{c.id}/photo?v={photoBust}" alt="" />
							{:else}
								<div class="avatar" aria-hidden="true">{(c.name || c.email).charAt(0).toUpperCase()}</div>
							{/if}
							<div class="card-main">
								<strong>{c.name || c.email}{#if c.nickname}<span class="sub"> · {c.nickname}</span>{/if}</strong>
								{#if c.name}<div class="sub">{c.email}{#if c.emails.length}{' '}<span title={c.emails.join(', ')}>+{c.emails.length} more</span>{/if}</div>{/if}
								{#if c.title || c.organization || c.department}
									<div class="sub details">{[c.title, [c.organization, c.department].filter(Boolean).join(', ')].filter(Boolean).join(' · ')}</div>
								{/if}
								{#if c.phones.length}
									<div class="sub details">
										{#each c.phones as p, i (i)}{#if i}{' · '}{/if}{KIND_LABEL[p.kind] ?? 'Phone'}
											<a href="tel:{p.number.replace(/[^+\d]/g, '')}">{p.number}</a>{/each}
									</div>
								{/if}
								{#if c.birthday || c.website}
									<div class="sub details">
										{#if c.birthday}Birthday {birthdayText(c.birthday)}{/if}{#if c.birthday && c.website}{' · '}{/if}{#if c.website}<a
												href={c.website}
												target="_blank"
												rel="noopener noreferrer">{c.website.replace(/^https?:\/\//, '')}</a
											>{/if}
									</div>
								{/if}
								{#if c.address}<div class="sub notes">{c.address}</div>{/if}
								{#if c.notes}<div class="sub notes">{c.notes}</div>{/if}
							</div>
							<button class="icon-btn" title="Write to {c.email}" aria-label="Write" onclick={() => goto(`/mail/compose?${qs({ to: c.name ? `${c.name} <${c.email}>` : c.email })}`)}><Icon name="pen" /></button>
							<Menu label="Groups for {c.name || c.email}" items={groupItems(c)}>
								{#snippet trigger()}<Icon name="users" />{/snippet}
							</Menu>
							<button
								class="icon-btn"
								aria-label="Edit contact"
								onclick={() => (editingContact = c.id)}><Icon name="draft" /></button
							>
							<button class="icon-btn" aria-label="Delete contact" onclick={() => deleteContact(c)}><Icon name="trash" /></button>
						{/if}
					</li>
				{:else}
					{#if contactsLoaded}<li class="empty">{group
								? 'No one in this group yet. Use the people button next to a contact to add them.'
								: 'No contacts yet. People you write to are suggested automatically while you type.'}</li>{/if}
				{/each}
			</ul>
		{/if}
	</div>
</section>

<style>
	.settings {
		flex: 1;
		display: flex;
		flex-direction: column;
		min-width: 0;
	}
	.bar {
		display: flex;
		align-items: center;
		gap: 8px;
		height: 52px;
		padding: 0 18px;
		border-bottom: 1px solid var(--border);
		flex: none;
	}
	h1 {
		margin: 0;
		font-size: 16px;
	}
	.menu {
		display: none;
	}
	.tabs {
		display: flex;
		gap: 4px;
		padding: 8px 14px 0;
		border-bottom: 1px solid var(--border);
		overflow-x: auto;
		scrollbar-width: none;
		flex: none;
	}
	@media (max-width: 760px) {
		/* A fade at the edges says there are more tabs to scroll to. */
		.tabs {
			padding: 4px 6px 0;
			mask-image: linear-gradient(to right, transparent, #000 14px, #000 calc(100% - 22px), transparent);
		}
		.tabs a {
			padding: 10px 10px;
		}
	}
	.tabs a {
		padding: 8px 12px;
		white-space: nowrap;
		border-bottom: 2px solid transparent;
		color: var(--text-soft);
		text-decoration: none;
		font-weight: 500;
	}
	.tabs a.active {
		color: var(--text);
		border-color: var(--accent);
	}
	.body {
		flex: 1;
		overflow-y: auto;
		padding: 20px 24px 40px;
		max-width: 720px;
	}
	.group {
		margin-bottom: 28px;
	}
	h2 {
		margin: 0 0 10px;
		font-size: 14px;
		font-weight: 650;
	}
	.hint {
		margin: 0 0 12px;
		color: var(--text-soft);
	}
	.choice {
		display: flex;
		gap: 16px;
		flex-wrap: wrap;
	}
	.choice.column {
		flex-direction: column;
		gap: 8px;
	}
	.choice label,
	.line {
		display: flex;
		align-items: center;
		gap: 8px;
		cursor: pointer;
	}
	.line {
		margin-bottom: 10px;
	}
	.line > span:first-child {
		min-width: 140px;
	}
	.field.small {
		width: auto;
		height: 32px;
	}
	.about {
		display: flex;
		align-items: center;
		gap: 14px;
		margin-bottom: 16px;
	}
	.about .name {
		margin: 0;
		font-size: 20px;
	}
	.about .hint {
		margin: 2px 0 0;
	}
	.keys {
		display: grid;
		grid-template-columns: max-content 1fr;
		gap: 8px 16px;
		margin: 0;
	}
	.keys dt,
	.keys dd {
		margin: 0;
	}
	kbd {
		padding: 1px 7px;
		border: 1px solid var(--border);
		border-bottom-width: 2px;
		border-radius: 6px;
		background: var(--bg-soft);
		font: 12.5px var(--mono);
	}
	.cards,
	.contacts {
		list-style: none;
		margin: 0 0 16px;
		padding: 0;
	}
	.cards li,
	.contacts li {
		display: flex;
		align-items: center;
		gap: 10px;
		padding: 12px 0;
		border-bottom: 1px solid var(--border);
	}
	.cards li {
		align-items: flex-start;
	}
	.card-main {
		flex: 1;
		min-width: 0;
	}
	.sub {
		color: var(--text-soft);
		font-size: 13px;
		overflow: hidden;
		text-overflow: ellipsis;
	}
	.badge {
		margin-left: 6px;
		padding: 1px 7px;
		border-radius: 10px;
		background: var(--accent-soft);
		color: var(--accent);
		font-size: 11.5px;
		font-weight: 600;
	}
	.sig {
		margin: 8px 0 0;
		font: inherit;
		font-size: 13px;
		color: var(--text-soft);
		white-space: pre-wrap;
	}
	.editor {
		display: flex;
		flex-direction: column;
		gap: 12px;
		padding: 16px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg-soft);
	}
	.editor label:not(.line) {
		display: flex;
		flex-direction: column;
		gap: 4px;
		font-size: 13px;
		color: var(--text-soft);
	}
	textarea.field {
		height: auto;
		padding: 8px 10px;
		font: inherit;
		resize: vertical;
	}
	.row-actions {
		display: flex;
		gap: 8px;
	}
	.add {
		display: flex;
		gap: 8px;
		margin-bottom: 16px;
	}
	.filter {
		margin-bottom: 8px;
	}
	.import-groups {
		margin: 0;
		font-size: 13px;
	}
	img.avatar {
		object-fit: cover;
	}
	.avatar {
		flex: none;
		width: 34px;
		height: 34px;
		display: grid;
		place-items: center;
		border-radius: 50%;
		background: var(--accent-soft);
		color: var(--accent);
		font-weight: 700;
	}
	.empty {
		color: var(--text-faint);
		border: 0 !important;
	}
	.details a {
		color: inherit;
	}
	.notes {
		display: -webkit-box;
		-webkit-line-clamp: 2;
		line-clamp: 2;
		-webkit-box-orient: vertical;
		overflow: hidden;
		white-space: pre-line;
	}
	.sig-editor {
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg);
		min-height: 140px;
		display: flex;
	}
	.big-used {
		margin: 0 0 8px;
		font-size: 20px;
		font-weight: 700;
	}
	.meter {
		height: 8px;
		border-radius: 4px;
		background: var(--border);
		overflow: hidden;
		max-width: 420px;
	}
	.meter span {
		display: block;
		height: 100%;
		background: var(--accent);
	}
	.sizes {
		list-style: none;
		margin: 0;
		padding: 0;
	}
	.sizes li {
		display: grid;
		grid-template-columns: minmax(90px, 1fr) auto minmax(60px, 2fr) 80px;
		align-items: center;
		gap: 10px;
		padding: 7px 0;
		border-bottom: 1px solid var(--border);
	}
	.sizes a {
		color: var(--text);
		text-decoration: none;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.sizes .track {
		display: block;
		height: 6px;
		border-radius: 3px;
		background: var(--bg-active);
		overflow: hidden;
	}
	.sizes .track span {
		display: block;
		height: 100%;
		background: var(--accent);
	}
	.sizes strong,
	.msize {
		text-align: right;
		font-variant-numeric: tabular-nums;
	}
	@media (max-width: 520px) {
		.sizes li {
			grid-template-columns: 1fr auto;
			gap: 2px 10px;
		}
		.sizes a {
			grid-area: 1 / 1;
		}
		.sizes strong {
			grid-area: 1 / 2;
		}
		.sizes .sub {
			grid-area: 2 / 1;
		}
		.sizes .track {
			grid-area: 3 / 1 / 4 / 3;
			margin-top: 4px;
		}
	}
	.big .card-main a {
		color: var(--text);
		text-decoration: none;
	}
	.templates {
		margin-top: 28px;
	}
	.label-names {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(190px, 1fr));
		gap: 8px;
	}
	.lname {
		display: flex;
		align-items: center;
		gap: 8px;
	}
	.lname .field {
		height: 32px;
	}
	.ldot {
		flex: none;
		width: 12px;
		height: 12px;
		border-radius: 50%;
	}
	.inline-hint {
		margin: 0;
	}
	.folders li {
		align-items: center;
	}
	.folders .line {
		margin: 0;
	}
	.io {
		display: flex;
		gap: 8px;
		flex-wrap: wrap;
		margin-bottom: 12px;
	}
	a.btn {
		text-decoration: none;
	}
	.warn {
		margin: -4px 0 10px 26px;
		color: var(--danger);
		font-size: 13px;
	}
	.btn :global(svg) {
		margin-right: 2px;
	}
	.filters li {
		align-items: center;
	}
	.filters li.off .card-main {
		opacity: 0.65;
	}
	.badge.muted {
		background: var(--bg-active);
		color: var(--text-soft);
	}
	.switch {
		flex: none;
		width: 34px;
		height: 20px;
		margin: 0;
		appearance: none;
		border-radius: 10px;
		background: var(--border);
		position: relative;
		cursor: pointer;
		transition: background 0.15s;
	}
	.switch::after {
		content: '';
		position: absolute;
		top: 2px;
		left: 2px;
		width: 16px;
		height: 16px;
		border-radius: 50%;
		background: #fff;
		box-shadow: 0 1px 2px rgb(0 0 0 / 0.3);
		transition: transform 0.15s;
	}
	.switch:checked {
		background: var(--accent);
	}
	.switch:checked::after {
		transform: translateX(14px);
	}
	.switch:focus-visible {
		outline: 2px solid var(--accent);
		outline-offset: 2px;
	}
	.order {
		display: flex;
		flex-direction: column;
	}
	.icon-btn.small {
		width: 26px;
		height: 22px;
	}
	details {
		margin-top: 6px;
		font-size: 13px;
	}
	summary {
		cursor: pointer;
		color: var(--accent);
	}
	.raw {
		margin: 6px 0 0;
		padding: 8px;
		border-radius: 6px;
		background: var(--bg-soft);
		font: 12px var(--mono);
		white-space: pre-wrap;
		word-break: break-word;
	}
	fieldset {
		display: flex;
		flex-direction: column;
		gap: 8px;
		margin: 0;
		padding: 0;
		border: 0;
	}
	legend {
		margin-bottom: 6px;
		font-size: 13px;
		color: var(--text-soft);
	}
	.rule {
		display: flex;
		gap: 6px;
		align-items: center;
	}
	.rule .field {
		width: auto;
		height: 34px;
	}
	.rule .grow {
		flex: 1;
		min-width: 0;
	}
	.btn.link {
		align-self: flex-start;
		border: 0;
		background: none;
		padding: 0;
		color: var(--accent);
		font-weight: 600;
	}
	.status {
		margin: 0 0 14px;
		padding: 10px 12px;
		border-radius: var(--radius);
		background: var(--bg-soft);
	}
	.status.on {
		background: var(--accent-soft);
	}
	.dates {
		display: flex;
		gap: 12px;
		flex-wrap: wrap;
	}
	.dates label {
		flex: 1;
		min-width: 160px;
	}
	.inline {
		display: flex;
		align-items: center;
		gap: 8px;
		color: var(--text);
	}
	.small-num {
		width: 90px;
	}
	.chips {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
		margin-bottom: 14px;
	}
	.chip {
		height: 30px;
		padding: 0 12px;
		border: 1px solid var(--border);
		border-radius: 15px;
		background: var(--bg);
		color: var(--text-soft);
		font-weight: 500;
	}
	.chip:hover {
		background: var(--bg-hover);
	}
	.chip.on {
		border-color: var(--accent);
		background: var(--accent-soft);
		color: var(--accent);
	}
	.chip .n {
		margin-left: 4px;
		font-size: 12px;
		opacity: 0.75;
	}
	.add-chip {
		border-style: dashed;
	}
	.chip-form {
		display: flex;
		gap: 6px;
	}
	.chip-form .field {
		height: 30px;
		width: 180px;
	}
	.group-head {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
		margin-bottom: 12px;
	}
	.group-head h2 {
		flex: 1;
		margin: 0;
	}
	@media (max-width: 760px) {
		.menu {
			display: inline-grid;
		}
		.bar {
			padding: 0 10px;
		}
		.body {
			padding: 16px;
		}
		.add {
			flex-wrap: wrap;
		}
		.rule {
			flex-wrap: wrap;
		}
		.rule .field {
			flex: 1 1 40%;
		}
		.filters li {
			flex-wrap: wrap;
		}
	}
</style>

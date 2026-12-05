<script lang="ts">
// Every field the address book keeps, as Roundcube's contact form has them: more
// addresses and phone numbers, organization, address, website, birthday, notes, photo.
import { untrack } from 'svelte';
import { api } from '$lib/api/client';
import type { Contact } from '$lib/api/types/Contact';
import type { Phone } from '$lib/api/types/Phone';
import { fail, toast } from '$lib/state.svelte';
import Icon from './Icon.svelte';

let {
	contact,
	onsaved,
	oncancel
}: { contact: Contact; onsaved: (c: Contact) => void; oncancel: () => void } = $props();

// A form copy: edits stay here until Save.
const start = untrack(() => $state.snapshot(contact)) as Contact;
let name = $state(start.name);
let email = $state(start.email);
let emails = $state<string[]>([...start.emails]);
let phones = $state<Phone[]>(
	start.phones.length ? start.phones.map((p) => ({ ...p })) : [{ kind: 'mobile', number: '' }]
);
let nickname = $state(start.nickname);
let organization = $state(start.organization);
let department = $state(start.department);
let title = $state(start.title);
let address = $state(start.address);
let website = $state(start.website);
let birthday = $state(start.birthday ?? '');
let notes = $state(start.notes);
let hasPhoto = $state(start.has_photo);
let photoVersion = $state(0);
let busy = $state(false);

const KINDS: [string, string][] = [
	['mobile', 'Mobile'],
	['work', 'Work'],
	['home', 'Home'],
	['other', 'Other'],
	['', 'Phone']
];

async function save(e: SubmitEvent) {
	e.preventDefault();
	busy = true;
	try {
		const saved = await api<Contact>('POST', '/contacts', {
			id: start.id,
			name,
			email,
			emails: emails.filter((x) => x.trim()),
			phones: phones.filter((p) => p.number.trim()),
			nickname,
			organization,
			department,
			title,
			address,
			website,
			birthday: birthday || null,
			notes
		});
		onsaved({ ...saved, has_photo: hasPhoto });
	} catch (err) {
		fail(err);
	} finally {
		busy = false;
	}
}

async function setPhoto(files: FileList | null) {
	const f = files?.[0];
	if (!f) return;
	if (f.size > 256 * 1024) {
		toast('The photo can be up to 256 KB', 'error');
		return;
	}
	try {
		await api('PUT', `/contacts/${start.id}/photo`, f);
		hasPhoto = true;
		photoVersion++;
	} catch (err) {
		fail(err);
	}
}

async function removePhoto() {
	try {
		await api('DELETE', `/contacts/${start.id}/photo`);
		hasPhoto = false;
	} catch (err) {
		fail(err);
	}
}
</script>

<form class="contact-form" onsubmit={save}>
	<div class="photo wide">
		{#if hasPhoto}
			<img src="/api/contacts/{start.id}/photo?v={photoVersion}" alt="" />
		{:else}
			<span class="avatar-big" aria-hidden="true">{(name || email).charAt(0).toUpperCase()}</span>
		{/if}
		<label class="btn small">
			{hasPhoto ? 'Change photo' : 'Add a photo'}
			<input type="file" accept="image/png,image/jpeg,image/gif,image/webp" class="sr-only" onchange={(e) => setPhoto(e.currentTarget.files)} />
		</label>
		{#if hasPhoto}<button type="button" class="btn small" onclick={removePhoto}>Remove</button>{/if}
	</div>
	<label><span>Name</span><input class="field" bind:value={name} maxlength="200" autocomplete="off" /></label>
	<label><span>Nickname</span><input class="field" bind:value={nickname} maxlength="100" autocomplete="off" /></label>

	<fieldset class="wide">
		<legend>Email</legend>
		<input class="field" type="email" required bind:value={email} aria-label="Main email" />
		{#each emails as _, i (i)}
			<div class="row">
				<input class="field" type="email" bind:value={emails[i]} aria-label="Other email {i + 1}" />
				<button type="button" class="icon-btn" aria-label="Remove this email" onclick={() => emails.splice(i, 1)}><Icon name="x" /></button>
			</div>
		{/each}
		{#if emails.length < 10}<button type="button" class="link" onclick={() => emails.push('')}>+ Add an email</button>{/if}
	</fieldset>

	<fieldset class="wide">
		<legend>Phone</legend>
		{#each phones as p, i (i)}
			<div class="row">
				<select class="field kind" bind:value={p.kind} aria-label="Phone {i + 1} kind">
					{#each KINDS as [v, label] (v)}<option value={v}>{label}</option>{/each}
				</select>
				<input class="field" type="tel" bind:value={p.number} maxlength="64" aria-label="Phone {i + 1}" />
				<button type="button" class="icon-btn" aria-label="Remove this phone" onclick={() => phones.splice(i, 1)}><Icon name="x" /></button>
			</div>
		{/each}
		{#if phones.length < 10}<button type="button" class="link" onclick={() => phones.push({ kind: 'mobile', number: '' })}>+ Add a phone</button>{/if}
	</fieldset>

	<label><span>Organization</span><input class="field" bind:value={organization} maxlength="200" /></label>
	<label><span>Department</span><input class="field" bind:value={department} maxlength="200" /></label>
	<label><span>Job title</span><input class="field" bind:value={title} maxlength="200" /></label>
	<label><span>Birthday</span><input class="field" type="date" bind:value={birthday} /></label>
	<label class="wide"><span>Address</span><textarea class="field" rows="3" bind:value={address} maxlength="1000"></textarea></label>
	<label class="wide"><span>Website</span><input class="field" type="url" bind:value={website} maxlength="500" placeholder="https://" /></label>
	<label class="wide"><span>Notes</span><textarea class="field" rows="3" bind:value={notes} maxlength="5000"></textarea></label>
	<div class="wide actions-row">
		<button class="btn primary" type="submit" disabled={busy}>Save</button>
		<button class="btn" type="button" onclick={oncancel}>Cancel</button>
	</div>
</form>

<style>
	.contact-form {
		flex: 1;
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: 10px 12px;
		padding: 12px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg-soft);
	}
	label,
	fieldset {
		display: flex;
		flex-direction: column;
		gap: 4px;
		font-size: 12.5px;
		color: var(--text-soft);
	}
	fieldset {
		margin: 0;
		padding: 0;
		border: 0;
		gap: 6px;
	}
	legend {
		padding: 0;
		margin-bottom: 4px;
	}
	.wide {
		grid-column: 1 / -1;
	}
	.row {
		display: flex;
		gap: 6px;
		align-items: center;
	}
	.row .field {
		flex: 1;
		min-width: 0;
	}
	.row .kind {
		flex: 0 0 110px;
	}
	textarea {
		height: auto;
		padding: 8px 10px;
		resize: vertical;
	}
	.photo {
		display: flex;
		align-items: center;
		gap: 10px;
		flex-direction: row;
	}
	.photo img,
	.avatar-big {
		width: 56px;
		height: 56px;
		border-radius: 50%;
		object-fit: cover;
	}
	.avatar-big {
		display: grid;
		place-items: center;
		background: var(--accent-soft);
		color: var(--accent);
		font-size: 22px;
		font-weight: 700;
	}
	.small {
		height: 30px;
		padding: 0 12px;
		font-size: 13px;
		cursor: pointer;
	}
	.link {
		align-self: flex-start;
		border: 0;
		background: none;
		padding: 2px 0;
		color: var(--accent);
		font-size: 13px;
	}
	.actions-row {
		display: flex;
		gap: 8px;
	}
	@media (max-width: 520px) {
		.contact-form {
			grid-template-columns: 1fr;
		}
	}
</style>

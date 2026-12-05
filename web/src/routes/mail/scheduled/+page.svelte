<script lang="ts">
import { goto } from '$app/navigation';
import { api, qs } from '$lib/api/client';
import type { DraftSaved } from '$lib/api/types/DraftSaved';
import type { Scheduled } from '$lib/api/types/Scheduled';
import Icon from '$lib/components/Icon.svelte';
import Skeleton from '$lib/components/Skeleton.svelte';
import { fullList } from '$lib/format';
import { when } from '$lib/later';
import { app, fail, pageTitle, toast } from '$lib/state.svelte';

let items = $state<Scheduled[] | null>(null);
let busy = $state<number | null>(null);

async function load() {
	try {
		items = await api<Scheduled[]>('GET', '/scheduled');
	} catch (e) {
		fail(e);
	}
}

$effect(() => {
	void app.changed;
	load();
});

/** Back to Drafts, opened there to change or send. */
async function edit(s: Scheduled) {
	busy = s.id;
	try {
		const r = await api<DraftSaved>('POST', `/scheduled/${s.id}/cancel`);
		app.changed++;
		toast('Moved back to Drafts');
		if (r.draft) goto(`/mail/compose?${qs({ mode: 'draft', f: r.draft.folder, m: r.draft.uid })}`);
	} catch (e) {
		fail(e);
	} finally {
		busy = null;
	}
}

async function sendNow(s: Scheduled) {
	busy = s.id;
	try {
		await api('POST', `/scheduled/${s.id}/send`);
		toast('Sending now');
		// The server sends it within a moment; refresh once it has.
		setTimeout(() => app.changed++, 3000);
	} catch (e) {
		fail(e);
	} finally {
		busy = null;
	}
}
</script>

<svelte:head><title>{pageTitle('Scheduled')}</title></svelte:head>

<section class="page">
	<div class="bar">
		<button class="icon-btn menu" aria-label="Folders" onclick={() => (app.drawer = true)}><Icon name="menu" /></button>
		<h1>Scheduled</h1>
	</div>
	<div class="body">
		<p class="hint">These go out at the time shown, even if you close {app.email ? 'webmail' : 'this page'}.</p>
		{#if !items}
			<div aria-busy="true"><Skeleton kind="lines" count={3} /></div>
		{:else if !items.length}
			<p class="empty">Nothing is scheduled.</p>
		{:else}
			<ul>
				{#each items as s (s.id)}
					<li class:failed={s.error}>
						<div class="main">
							<strong>{s.subject || '(no subject)'}</strong>
							<div class="sub">To {fullList(s.to) || '—'}</div>
							{#if s.error}
								<div class="error"><Icon name="junk" size={14} /> Not sent: {s.error}</div>
							{:else}
								<div class="time"><Icon name="clock" size={14} /> {when(s.send_at)}</div>
							{/if}
						</div>
						<button class="btn" disabled={busy === s.id} onclick={() => sendNow(s)}>{s.error ? 'Try again' : 'Send now'}</button>
						<button class="btn" disabled={busy === s.id} onclick={() => edit(s)}>Edit</button>
					</li>
				{/each}
			</ul>
		{/if}
	</div>
</section>

<style>
	.page {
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
	.body {
		flex: 1;
		overflow-y: auto;
		padding: 16px 24px 40px;
		max-width: 760px;
	}
	.hint,
	.empty {
		color: var(--text-soft);
		margin: 0 0 14px;
	}
	ul {
		list-style: none;
		margin: 0;
		padding: 0;
	}
	li {
		display: flex;
		align-items: center;
		gap: 8px;
		padding: 12px 0;
		border-bottom: 1px solid var(--border);
	}
	.main {
		flex: 1;
		min-width: 0;
	}
	.sub {
		color: var(--text-soft);
		font-size: 13px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.time,
	.error {
		display: flex;
		align-items: center;
		gap: 5px;
		margin-top: 3px;
		font-size: 13px;
		color: var(--accent);
		font-weight: 600;
	}
	.error {
		color: var(--danger);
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
		li {
			flex-wrap: wrap;
		}
	}
</style>

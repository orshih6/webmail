<script lang="ts">
import { api, qs } from '$lib/api/client';
import type { Address } from '$lib/api/types/Address';
import type { Suggestion } from '$lib/api/types/Suggestion';
import { display, full } from '$lib/format';

let {
	value = $bindable(''),
	input = $bindable<HTMLInputElement>(),
	label
}: { value: string; input?: HTMLInputElement; label: string } = $props();

let hits = $state<Suggestion[]>([]);
let active = $state(0);
let timer: ReturnType<typeof setTimeout> | undefined;
let seq = 0;
const listId = `rcpt-${Math.random().toString(36).slice(2)}`;

/** The entry being typed: everything after the last comma. */
const token = () => value.slice(value.lastIndexOf(',') + 1).trim();

function oninput() {
	clearTimeout(timer);
	const q = token();
	if (q.length < 2) {
		hits = [];
		return;
	}
	const mine = ++seq;
	timer = setTimeout(async () => {
		try {
			const res = await api<Suggestion[]>('GET', `/recipients?${qs({ q })}`);
			if (mine !== seq) return; // a newer keystroke won
			hits = res.filter((s) => s.kind === 'group' || !present(s.email));
			active = 0;
		} catch {
			hits = [];
		}
	}, 120);
}

/** Whether `email` is among the comma-separated entries in `text` (bare or as <email>). */
function listed(text: string, email: string) {
	const e = email.toLowerCase();
	return text
		.toLowerCase()
		.split(',')
		.some((part) => part.trim() === e || part.includes(`<${e}>`));
}
const present = (email: string) => listed(value, email);

/** A contact adds one address; a group adds each member not already there. The entry
 *  being typed is replaced. */
function pick(s: Suggestion) {
	const head = value.slice(0, value.lastIndexOf(',') + 1);
	const adding: Address[] =
		s.kind === 'group' ? s.members : [{ name: s.name || null, email: s.email }];
	const fresh = adding.filter((a) => !listed(head, a.email));
	value = `${head ? `${head} ` : ''}${fresh.map(full).join(', ')}${fresh.length ? ', ' : ''}`;
	hits = [];
	input?.focus();
}

const key = (s: Suggestion) => `${s.kind}-${s.id}`;
const preview = (members: Address[]) => {
	const names = members.slice(0, 3).map(display).join(', ');
	return members.length > 3 ? `${names} +${members.length - 3}` : names;
};

function onkeydown(e: KeyboardEvent) {
	if (!hits.length) return;
	if (e.key === 'ArrowDown') active = (active + 1) % hits.length;
	else if (e.key === 'ArrowUp') active = (active - 1 + hits.length) % hits.length;
	else if (e.key === 'Enter' || e.key === 'Tab') pick(hits[active]);
	else if (e.key === 'Escape') hits = [];
	else return;
	e.preventDefault();
	e.stopPropagation();
}
</script>

<div class="wrap">
	<input
		bind:this={input}
		bind:value
		{oninput}
		{onkeydown}
		onblur={() => setTimeout(() => (hits = []), 150)}
		autocomplete="off"
		spellcheck="false"
		aria-label={label}
		role="combobox"
		aria-expanded={hits.length > 0}
		aria-controls={listId}
		aria-autocomplete="list"
		aria-activedescendant={hits.length ? `${listId}-${active}` : undefined}
	/>
	{#if hits.length}
		<ul id={listId} role="listbox">
			{#each hits as c, i (key(c))}
				<li
					id="{listId}-{i}"
					role="option"
					aria-selected={i === active}
					class:active={i === active}
					onmousedown={(e) => {
						e.preventDefault();
						pick(c);
					}}
				>
					{#if c.kind === 'group'}
						<span class="g" aria-hidden="true">●</span>
						<strong>{c.name}</strong>
						<span>Group · {c.members.length} {c.members.length === 1 ? 'person' : 'people'}: {preview(c.members)}</span>
					{:else}
						{#if c.name}<strong>{c.name}</strong>{/if}
						<span>{c.email}</span>
					{/if}
				</li>
			{/each}
		</ul>
	{/if}
</div>

<style>
	.wrap {
		position: relative;
		flex: 1;
		min-width: 0;
	}
	input {
		width: 100%;
		height: 42px;
		border: 0;
		outline: none;
		background: none;
	}
	ul {
		position: absolute;
		top: 100%;
		left: -8px;
		z-index: 20;
		min-width: 300px;
		max-width: min(480px, 90vw);
		margin: 0;
		padding: 4px;
		list-style: none;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg);
		box-shadow: var(--shadow);
	}
	li {
		display: flex;
		gap: 8px;
		align-items: baseline;
		padding: 7px 10px;
		border-radius: 6px;
		cursor: pointer;
		overflow: hidden;
		white-space: nowrap;
		text-overflow: ellipsis;
	}
	li.active {
		background: var(--accent-soft);
	}
	li span {
		color: var(--text-soft);
		font-size: 13px;
		overflow: hidden;
		text-overflow: ellipsis;
	}
	li .g {
		color: var(--accent);
		font-size: 9px;
		align-self: center;
	}
</style>

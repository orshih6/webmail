<script lang="ts">
import type { Snippet } from 'svelte';

/** `checked` makes it one of a set of choices (shown with a tick); `heading` labels the
 *  items after it. */
export type MenuItem =
	| { label: string; run: () => void; danger?: boolean; checked?: boolean }
	| { heading: string }
	| 'separator';

let {
	items,
	label,
	trigger,
	align = 'right',
	up = false
}: {
	items: MenuItem[];
	label: string;
	trigger: Snippet;
	align?: 'left' | 'right';
	up?: boolean;
} = $props();

let open = $state(false);
let root = $state<HTMLElement>();
/** Where the menu goes. It is `position: fixed` and measured from the button, so a toolbar
 *  that scrolls sideways (phones) can't clip it, and it always fits in the window. */
let place = $state('');

function measure() {
	const t = root?.querySelector('.trigger')?.getBoundingClientRect();
	if (!t) return;
	const vw = document.documentElement.clientWidth;
	const vh = window.innerHeight;
	const below = vh - t.bottom - 8;
	const above = t.top - 8;
	const goUp = up ? above >= 160 || above > below : below < 220 && above > below;
	const room = Math.max(120, (goUp ? above : below) - 4);
	const v = goUp ? `bottom:${vh - t.top + 4}px` : `top:${t.bottom + 4}px`;
	const h =
		align === 'left'
			? `left:${Math.max(8, Math.min(t.left, vw - 196))}px`
			: `right:${Math.max(8, vw - t.right)}px`;
	place = `${v};${h};max-height:${room}px;max-width:${vw - 16}px`;
}

function onscroll(e: Event) {
	if (open && !(e.target instanceof Node && root?.querySelector('.pop')?.contains(e.target)))
		measure();
}

function onwindowclick(e: MouseEvent) {
	if (open && root && !root.contains(e.target as Node)) open = false;
}

function onkeydown(e: KeyboardEvent) {
	if (!open) return;
	const buttons = [...(root?.querySelectorAll<HTMLButtonElement>('[role^=menuitem]') ?? [])];
	const i = buttons.indexOf(document.activeElement as HTMLButtonElement);
	if (e.key === 'Escape') {
		open = false;
		(root?.querySelector('.trigger') as HTMLElement | null)?.focus();
	} else if (e.key === 'ArrowDown') buttons[(i + 1) % buttons.length]?.focus();
	else if (e.key === 'ArrowUp') buttons[(i - 1 + buttons.length) % buttons.length]?.focus();
	else return;
	e.preventDefault();
	e.stopPropagation();
}
</script>

<svelte:window onclick={onwindowclick} onresize={() => open && measure()} onscrollcapture={onscroll} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="menu" bind:this={root} {onkeydown}>
	<button
		class="icon-btn trigger"
		aria-label={label}
		title={label}
		aria-haspopup="menu"
		aria-expanded={open}
		onclick={(e) => {
			e.stopPropagation();
			open = !open;
			if (open) measure();
			if (open) queueMicrotask(() => (root?.querySelector<HTMLElement>('[aria-checked=true]') ?? root?.querySelector<HTMLElement>('[role^=menuitem]'))?.focus());
		}}>{@render trigger()}</button
	>
	{#if open}
		<div class="pop" style={place} role="menu">
			{#each items as item, i (i)}
				{#if item === 'separator'}
					<hr />
				{:else if 'heading' in item}
					<div class="heading" role="presentation">{item.heading}</div>
				{:else}
					<button
						role={item.checked === undefined ? 'menuitem' : 'menuitemradio'}
						aria-checked={item.checked}
						class:danger={item.danger}
						onclick={(e) => {
							e.stopPropagation();
							open = false;
							item.run();
						}}
						>{#if item.checked !== undefined}<span class="tick" aria-hidden="true">{item.checked ? '✓' : ''}</span>{/if}{item.label}</button
					>
				{/if}
			{/each}
		</div>
	{/if}
</div>

<style>
	.menu {
		position: relative;
		display: inline-flex;
	}
	.pop {
		position: fixed;
		z-index: 60;
		overflow-y: auto;
		overscroll-behavior: contain;
		min-width: 180px;
		padding: 4px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg);
		box-shadow: var(--shadow);
	}
	.heading {
		padding: 6px 10px 2px;
		font-size: 11.5px;
		font-weight: 600;
		letter-spacing: 0.04em;
		text-transform: uppercase;
		color: var(--text-faint);
	}
	.tick {
		display: inline-block;
		width: 18px;
		color: var(--accent);
		font-weight: 700;
	}
	[role^='menuitem'] {
		display: block;
		width: 100%;
		padding: 7px 10px;
		border: 0;
		border-radius: 6px;
		background: none;
		text-align: left;
		white-space: nowrap;
	}
	[role^='menuitem']:hover,
	[role^='menuitem']:focus-visible {
		background: var(--bg-hover);
		outline: none;
	}
	.danger {
		color: var(--danger);
	}
	hr {
		margin: 4px 2px;
		border: 0;
		border-top: 1px solid var(--border);
	}
</style>

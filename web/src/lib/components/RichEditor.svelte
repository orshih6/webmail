<script lang="ts" module>
/** Plain text → editor HTML. Lines starting with "> " become blockquotes. */
export function textToHtml(text: string): string {
	const esc = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
	const out: string[] = [];
	let quote: string[] = [];
	const flush = () => {
		if (quote.length) out.push(`<blockquote>${textToHtml(quote.join('\n'))}</blockquote>`);
		quote = [];
	};
	for (const line of text.split('\n')) {
		if (/^> ?/.test(line)) {
			quote.push(line.replace(/^> ?/, ''));
			continue;
		}
		flush();
		out.push(`${esc(line)}<br>`);
	}
	flush();
	return out.join('');
}
</script>

<script lang="ts">
	import Icon, { type IconName } from './Icon.svelte';

	let {
		html = $bindable(''),
		onimage,
		oninput,
		spellcheck = true,
		lang
	}: {
		html: string;
		/** The browser's own spell checker, and the language it should check in. */
		spellcheck?: boolean;
		lang?: string;
		/** Uploads a pasted/dropped image and returns its preview URL and id. */
		onimage: (file: File) => Promise<{ id: string; url: string } | null>;
		oninput?: () => void;
	} = $props();

	let el = $state<HTMLDivElement>();
	let uploading = $state(0);

	/** The rendered text, for the plain-text alternative of the message. */
	export function text(): string {
		return el?.innerText.replace(/ /g, ' ').trimEnd() ?? '';
	}

// Where the caret was last inside the editor: a menu click takes focus away from it.
let caret: Range | null = null;
function keepCaret() {
	const s = getSelection();
	if (s?.rangeCount && el?.contains(s.anchorNode)) caret = s.getRangeAt(0).cloneRange();
}

/** Inserts plain text where the caret was (at the top if it never was in the editor). */
export function insertText(t: string) {
	if (!el) return;
	el.focus();
	const sel = getSelection();
	if (caret && el.contains(caret.startContainer)) {
		sel?.removeAllRanges();
		sel?.addRange(caret);
	} else focus();
	document.execCommand('insertText', false, t);
	keepCaret();
}

/** Focus with the caret at the very top — above any signature or quoted text. */
export function focus() {
	if (!el) return;
	el.focus();
	const r = document.createRange();
	r.setStart(el, 0);
	r.collapse(true);
	const sel = getSelection();
	sel?.removeAllRanges();
	sel?.addRange(r);
}

	// Push external changes (initial value, signature swap) into the editor; edits made in
	// the editor flow out through `input` and are equal here, so the caret is left alone.
	$effect(() => {
		if (el && el.innerHTML !== html) el.innerHTML = html;
	});

	function sync() {
		if (!el) return;
		html = el.innerHTML;
		oninput?.();
	}

	/** Runs a formatting command on the selection, put back first if a menu, colour picker
	 *  or select took focus. Colours and fonts are written as CSS (`<span style>`), not `<font>`. */
	function cmd(command: string, value?: string) {
		if (!el) return;
		el.focus();
		const sel = getSelection();
		if (caret && el.contains(caret.startContainer) && !(sel?.rangeCount && el.contains(sel.anchorNode))) {
			sel?.removeAllRanges();
			sel?.addRange(caret);
		}
		// CSS only where HTML has no tag of its own (colour, highlight, font, size): bold,
		// italic, lists and alignment stay plain tags that every mail client understands.
		const css = ['foreColor', 'hiliteColor', 'fontName', 'fontSize'].includes(command);
		document.execCommand('styleWithCSS', false, String(css));
		document.execCommand(command, false, value);
		keepCaret();
		sync();
	}

	const FONTS: [string, string][] = [
		['', 'Font'],
		['Arial, Helvetica, sans-serif', 'Sans serif'],
		['Georgia, "Times New Roman", serif', 'Serif'],
		['"Courier New", Courier, monospace', 'Monospace'],
		['Verdana, Geneva, sans-serif', 'Verdana'],
		['Tahoma, Geneva, sans-serif', 'Tahoma'],
		['"Trebuchet MS", sans-serif', 'Trebuchet']
	];
	/** execCommand's 1–7 scale: 2 small … 6 huge. */
	const SIZES: [string, string][] = [
		['', 'Size'],
		['2', 'Small'],
		['3', 'Normal'],
		['4', 'Large'],
		['5', 'Larger'],
		['6', 'Huge']
	];

	function table(rows: number, cols: number) {
		const cell = '<td style="border:1px solid #c8ccd4;padding:4px 8px;min-width:40px">&nbsp;</td>';
		const tr = `<tr>${cell.repeat(cols)}</tr>`;
		cmd(
			'insertHTML',
			`<table style="border-collapse:collapse;margin:6px 0">${tr.repeat(rows)}</table><p><br></p>`
		);
	}
	let tableOpen = $state(false);

	function link() {
		const url = prompt('Link address (https://…)');
		if (!url) return;
		const u = url.trim();
		if (!/^(https?:|mailto:)/i.test(u)) return alert('Only http(s) and mailto links are allowed.');
		cmd('createLink', u);
	}

	async function insertImages(files: File[]) {
		for (const f of files) {
			uploading++;
			try {
				const up = await onimage(f);
				if (up) {
					el?.focus();
					document.execCommand(
						'insertHTML',
						false,
						`<img src="${up.url}" data-upload="${up.id}" alt="" style="max-width:100%">`
					);
					sync();
				}
			} finally {
				uploading--;
			}
		}
	}

	const imagesOf = (list: DataTransferItemList | FileList | undefined | null) =>
		[...(list ?? [])]
			.map((x) => (x instanceof File ? x : (x as DataTransferItem).getAsFile()))
			.filter((f): f is File => !!f && /^image\/(png|jpeg|gif|webp)$/.test(f.type));

	function onpaste(e: ClipboardEvent) {
		const imgs = imagesOf(e.clipboardData?.items);
		if (imgs.length) {
			e.preventDefault();
			insertImages(imgs);
		}
	}

	function ondrop(e: DragEvent) {
		const imgs = imagesOf(e.dataTransfer?.files);
		if (imgs.length) {
			e.preventDefault();
			e.stopPropagation();
			insertImages(imgs);
		}
	}

	function onkeydown(e: KeyboardEvent) {
		const mod = e.metaKey || e.ctrlKey;
		if (mod && e.key.toLowerCase() === 'k') {
			e.preventDefault();
			link();
		}
	}

	const tools: { icon: IconName; title: string; run: () => void }[] = [
		{ icon: 'bold', title: 'Bold (⌘B)', run: () => cmd('bold') },
		{ icon: 'italic', title: 'Italic (⌘I)', run: () => cmd('italic') },
		{ icon: 'underline', title: 'Underline (⌘U)', run: () => cmd('underline') },
		{ icon: 'strike', title: 'Strikethrough', run: () => cmd('strikeThrough') },
		{ icon: 'list', title: 'Bulleted list', run: () => cmd('insertUnorderedList') },
		{ icon: 'listOrdered', title: 'Numbered list', run: () => cmd('insertOrderedList') },
		{ icon: 'quote', title: 'Quote', run: () => cmd('formatBlock', 'blockquote') },
		{ icon: 'link', title: 'Link (⌘K)', run: link },
		{ icon: 'unlink', title: 'Remove link', run: () => cmd('unlink') },
		{ icon: 'alignLeft', title: 'Align left', run: () => cmd('justifyLeft') },
		{ icon: 'alignCenter', title: 'Align center', run: () => cmd('justifyCenter') },
		{ icon: 'alignRight', title: 'Align right', run: () => cmd('justifyRight') },
		{ icon: 'outdent', title: 'Decrease indent', run: () => cmd('outdent') },
		{ icon: 'indent', title: 'Increase indent', run: () => cmd('indent') },
		{ icon: 'hr', title: 'Horizontal line', run: () => cmd('insertHorizontalRule') },
		{ icon: 'eraser', title: 'Clear formatting', run: () => cmd('removeFormat') }
	];
</script>

<div class="rich">
	<div class="toolbar" role="toolbar" aria-label="Formatting">
		{#each tools as t (t.title)}
			<button type="button" title={t.title} aria-label={t.title} onmousedown={(e) => e.preventDefault()} onclick={t.run}
				><Icon name={t.icon} size={16} /></button
			>
		{/each}
		<span class="sep"></span>
		<select
			class="pick"
			aria-label="Font"
			onmousedown={keepCaret}
			onchange={(e) => {
				if (e.currentTarget.value) cmd('fontName', e.currentTarget.value);
				e.currentTarget.value = '';
			}}
		>
			{#each FONTS as [v, label] (label)}<option value={v} style:font-family={v || undefined}>{label}</option>{/each}
		</select>
		<select
			class="pick"
			aria-label="Text size"
			onmousedown={keepCaret}
			onchange={(e) => {
				if (e.currentTarget.value) cmd('fontSize', e.currentTarget.value);
				e.currentTarget.value = '';
			}}
		>
			{#each SIZES as [v, label] (label)}<option value={v}>{label}</option>{/each}
		</select>
		<label class="img" title="Text colour" aria-label="Text colour">
			<Icon name="textColor" size={16} />
			<input type="color" class="sr-only" value="#c92a2a" onchange={(e) => cmd('foreColor', e.currentTarget.value)} />
		</label>
		<label class="img" title="Highlight" aria-label="Highlight colour">
			<Icon name="highlight" size={16} />
			<input type="color" class="sr-only" value="#fff3a3" onchange={(e) => cmd('hiliteColor', e.currentTarget.value)} />
		</label>
		<span class="table-pick">
			<button
				type="button"
				title="Table"
				aria-label="Insert table"
				aria-expanded={tableOpen}
				onmousedown={(e) => {
					e.preventDefault();
					keepCaret();
				}}
				onclick={() => (tableOpen = !tableOpen)}><Icon name="table" size={16} /></button
			>
			{#if tableOpen}
				<span class="sizes" role="menu">
					{#each [[2, 2], [2, 3], [3, 3], [4, 4]] as [r, c] (`${r}x${c}`)}
						<button
							type="button"
							role="menuitem"
							onmousedown={(e) => e.preventDefault()}
							onclick={() => {
								tableOpen = false;
								table(r, c);
							}}>{r} × {c}</button
						>
					{/each}
				</span>
			{/if}
		</span>
		<label class="img" title="Insert image">
			<Icon name="image" size={16} />
			<input
				type="file"
				accept="image/png,image/jpeg,image/gif,image/webp"
				multiple
				class="sr-only"
				onchange={(e) => {
					insertImages(imagesOf(e.currentTarget.files));
					e.currentTarget.value = '';
				}}
			/>
		</label>
		{#if uploading}<span class="busy">Uploading image…</span>{/if}
	</div>
	<div
		bind:this={el}
		class="area"
		contenteditable="true"
		{spellcheck}
		lang={lang || undefined}
		role="textbox"
		aria-multiline="true"
		aria-label="Message"
		tabindex="0"
		oninput={sync}
		onkeyup={keepCaret}
		onmouseup={keepCaret}
		onblur={keepCaret}
		{onpaste}
		{ondrop}
		{onkeydown}
	></div>
</div>

<style>
	.rich {
		flex: 1;
		display: flex;
		flex-direction: column;
		min-height: 0;
	}
	.toolbar {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 2px;
		padding: 6px 12px;
		border-bottom: 1px solid var(--border);
	}
	.toolbar button,
	.img {
		display: inline-grid;
		place-items: center;
		min-width: 30px;
		height: 30px;
		padding: 0 6px;
		border: 0;
		border-radius: 6px;
		background: none;
		color: var(--text-soft);
		font-size: 14px;
		cursor: pointer;
	}
	.toolbar button:hover,
	.img:hover {
		background: var(--bg-hover);
		color: var(--text);
	}
	.sep {
		width: 1px;
		height: 20px;
		margin: 0 4px;
		background: var(--border);
	}
	.pick {
		height: 30px;
		padding: 0 8px;
		border: 0;
		border-radius: 6px;
		background-color: transparent;
		color: var(--text-soft);
		font-size: 13px;
	}
	.pick:hover {
		background-color: var(--bg-hover);
	}
	.table-pick {
		position: relative;
	}
	.sizes {
		position: absolute;
		top: 100%;
		left: 0;
		z-index: 20;
		display: flex;
		flex-direction: column;
		padding: 4px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg);
		box-shadow: var(--shadow);
	}
	.sizes button {
		justify-content: start;
		white-space: nowrap;
	}
	.busy {
		margin-left: 8px;
		font-size: 12px;
		color: var(--text-faint);
	}
	.area {
		flex: 1;
		min-height: 240px;
		padding: 16px 18px;
		overflow-y: auto;
		outline: none;
		line-height: 1.55;
		overflow-wrap: anywhere;
	}
	.area :global(blockquote) {
		margin: 0 0 0 0.25em;
		padding-left: 0.75em;
		border-left: 3px solid var(--border);
		color: var(--text-soft);
	}
	.area :global(table) {
		border-collapse: collapse;
	}
	.area :global(td),
	.area :global(th) {
		border: 1px solid var(--border);
		padding: 4px 8px;
	}
	.area :global(img) {
		max-width: 100%;
		height: auto;
	}
</style>

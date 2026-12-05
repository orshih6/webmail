// Installing webmail as an app (PWA): Chrome/Edge/Android offer an install prompt we keep
// for a button; iPhone and iPad have none (Share → Add to Home Screen), so we explain.

interface InstallPromptEvent extends Event {
	prompt(): Promise<void>;
	userChoice: Promise<{ outcome: 'accepted' | 'dismissed' }>;
}

export const pwa = $state<{ prompt: InstallPromptEvent | null; installed: boolean }>({
	prompt: null,
	installed: false
});

/** Running as the installed app, not in a browser tab. */
export const standalone = () =>
	typeof window !== 'undefined' &&
	(window.matchMedia('(display-mode: standalone)').matches ||
		(navigator as Navigator & { standalone?: boolean }).standalone === true);

/** iPhone / iPad (iPadOS reports itself as a Mac with touch). */
export const appleMobile = () =>
	/iPhone|iPad|iPod/.test(navigator.userAgent) ||
	(navigator.userAgent.includes('Macintosh') && navigator.maxTouchPoints > 1);

/** Call once, early: the browser fires the prompt event soon after load. */
export function watchInstall() {
	pwa.installed = standalone();
	window.addEventListener('beforeinstallprompt', (e) => {
		e.preventDefault();
		pwa.prompt = e as InstallPromptEvent;
	});
	window.addEventListener('appinstalled', () => {
		pwa.prompt = null;
		pwa.installed = true;
	});
}

export async function install() {
	const p = pwa.prompt;
	if (!p) return false;
	await p.prompt();
	const { outcome } = await p.userChoice;
	pwa.prompt = null;
	return outcome === 'accepted';
}

/** Unread Inbox count on the app icon (installed app; Chrome, Edge, Safari 17+). */
export function badge(n: number) {
	const nav = navigator as Navigator & {
		setAppBadge?: (n?: number) => Promise<void>;
		clearAppBadge?: () => Promise<void>;
	};
	try {
		if (n > 0) nav.setAppBadge?.(n)?.catch(() => {});
		else nav.clearAppBadge?.()?.catch(() => {});
	} catch {}
}

/** The name an iPhone gives the home-screen icon. */
export function appleTitle(name: string) {
	document.querySelector('meta[name="apple-mobile-web-app-title"]')?.setAttribute('content', name);
}

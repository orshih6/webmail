// New-mail alerts while the app is open in a tab: a desktop notification (when the tab
// isn't in front) and a short chime. Both are preferences (Settings → General); the
// browser must also allow notifications for this site.
import { goto } from '$app/navigation';
import { api, qs } from '$lib/api/client';
import type { MessagePage } from '$lib/api/types/MessagePage';
import { display } from '$lib/format';
import { app, brand } from '$lib/state.svelte';

export const canNotify = () => typeof window !== 'undefined' && 'Notification' in window;

/** 'granted' | 'denied' | 'default', or 'unsupported' in browsers without notifications. */
export const permission = () => (canNotify() ? Notification.permission : 'unsupported');

/** Asks the browser for permission (must run from a click). */
export async function askPermission(): Promise<NotificationPermission | 'unsupported'> {
	if (!canNotify()) return 'unsupported';
	if (Notification.permission !== 'default') return Notification.permission;
	return Notification.requestPermission();
}

let audio: AudioContext | undefined;

/** Two soft tones, made on the spot: no sound file to download or allow in the CSP. */
export function chime() {
	try {
		audio ??= new AudioContext();
		void audio.resume();
		const t = audio.currentTime;
		for (const [i, freq] of [880, 1318.5].entries()) {
			const osc = audio.createOscillator();
			const gain = audio.createGain();
			osc.type = 'sine';
			osc.frequency.value = freq;
			const start = t + i * 0.13;
			gain.gain.setValueAtTime(0.0001, start);
			gain.gain.exponentialRampToValueAtTime(0.18, start + 0.02);
			gain.gain.exponentialRampToValueAtTime(0.0001, start + 0.35);
			osc.connect(gain).connect(audio.destination);
			osc.start(start);
			osc.stop(start + 0.4);
		}
	} catch {
		// No audio in this browser, or not allowed yet: stay silent.
	}
}

function show(title: string, body: string, url: string) {
	const n = new Notification(title, {
		body,
		tag: 'new-mail', // a newer alert replaces the older one instead of stacking
		icon: '/icons/icon-192.png'
	});
	n.onclick = () => {
		window.focus();
		goto(url);
		n.close();
	};
}

/** Called when `count` new messages arrived in Inbox (not the user's own moves). */
export async function newMail(count: number) {
	if (app.prefs.notify_sound) chime();
	if (!app.prefs.notify_desktop || permission() !== 'granted') return;
	// The user is looking at the list already: the new rows say it.
	if (document.visibilityState === 'visible' && document.hasFocus()) return;
	let newest: MessagePage['messages'][number] | undefined;
	try {
		// Only the list headers: reading them never marks anything read.
		const page = await api<MessagePage>(
			'GET',
			`/messages?${qs({ folder: 'INBOX', filter: 'unread', page_size: 10 })}`
		);
		newest = page.messages[0];
	} catch {}
	if (count === 1 && newest) {
		show(
			display(newest.from) || 'New message',
			newest.subject || '(no subject)',
			`/mail?${qs({ f: 'INBOX', m: newest.uid })}`
		);
	} else {
		const latest = newest
			? `Latest: ${display(newest.from)} — ${newest.subject || '(no subject)'}`
			: '';
		show(`${count} new messages · ${brand.app_name}`, latest, '/mail?f=INBOX');
	}
}

/** Settings → "Test": what an alert looks and sounds like, with the current choices. */
export function test(desktop: boolean, sound: boolean) {
	if (sound) chime();
	if (desktop && permission() === 'granted')
		show('Alex Example', 'This is how new mail will be announced', '/mail?f=INBOX');
}

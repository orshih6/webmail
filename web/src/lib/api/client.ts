import { goto } from '$app/navigation';
import { app } from '$lib/state.svelte';

export class ApiError extends Error {
	constructor(
		public status: number,
		message: string,
		/** The mail server (or the network) was unreachable: the connection banner covers it. */
		public transient = false,
		public path = ''
	) {
		super(message);
	}
}

type Method = 'GET' | 'POST' | 'PUT' | 'DELETE';

let reauthPending: Promise<boolean> | null = null;

/** Opens the sign-in dialog (once, however many requests hit 401 together) and resolves
 *  true when the user has signed in again, false if they chose to leave. */
function reauthenticate(): Promise<boolean> {
	reauthPending ??= new Promise<boolean>((resolve) => {
		app.reauth = {
			resolve: (ok) => {
				app.reauth = null;
				reauthPending = null;
				resolve(ok);
			}
		};
	});
	return reauthPending;
}

/** Endpoints that only touch our own database: their success says nothing about the mail
 *  server, so it must not clear the "can't reach the mail server" banner. */
const DB_ONLY = /^\/(prefs|identities|contacts|session|config|health|uploads\/)/;

/** Calls the Rust API. Adds the CSRF header to mutations; a 401 sends the user to sign-in;
 *  unreachable mail server / network flips `app.connection` for the banner. */
export async function api<T = void>(
	method: Method,
	path: string,
	body?: unknown,
	retried = false,
	signal?: AbortSignal
): Promise<T> {
	const headers: Record<string, string> = {};
	const init: RequestInit = { method, headers, credentials: 'same-origin', signal };
	if (body instanceof FormData || body instanceof Blob) {
		// A Blob goes as itself (e.g. a contact photo), with its own type.
		init.body = body;
		if (body instanceof Blob && body.type) headers['content-type'] = body.type;
	} else if (body !== undefined) {
		headers['content-type'] = 'application/json';
		init.body = JSON.stringify(body);
	}
	if (method !== 'GET') headers['x-csrf-token'] = app.csrf;
	// Our own moves/flags change unread counts; see app.selfChangeUntil.
	if (method === 'POST' && /^\/(messages|folders)\//.test(path))
		app.selfChangeUntil = Date.now() + 5000;

	let res: Response;
	try {
		res = await fetch(`/api${path}`, init);
	} catch {
		// Cancelled on purpose (the view that wanted it is gone): not a connectivity problem.
		if (signal?.aborted) throw new ApiError(0, 'cancelled', false, path);
		app.connection = navigator.onLine ? 'mail' : 'offline';
		throw new ApiError(0, 'Network error — check your connection', true, path);
	}
	if (res.status === 401 && path !== '/login') {
		// Mid-session expiry: sign in again over the page and retry, so nothing is lost.
		if (app.email && path !== '/session' && path !== '/logout' && !retried) {
			if (await reauthenticate()) return api<T>(method, path, body, true, signal);
		}
		app.email = '';
		// Already there (e.g. signed out for inactivity): keep that page and its note.
		if (!location.pathname.startsWith('/login')) await goto('/login');
		throw new ApiError(401, 'Your session ended. Please sign in again.', false, path);
	}
	if (!res.ok) {
		let message = res.statusText || `Error ${res.status}`;
		let code: string | undefined;
		try {
			const b = await res.json();
			message = b.error ?? message;
			code = b.code;
		} catch {}
		// 502/504 come from the gateway when our server itself is restarting.
		const transient = code === 'mail_unavailable' || res.status === 502 || res.status === 504;
		if (transient) app.connection = 'mail';
		throw new ApiError(res.status, message, transient, path);
	}
	if (!DB_ONLY.test(path)) app.connection = 'ok';
	if (res.status === 204) return undefined as T;
	const text = await res.text();
	return (text ? JSON.parse(text) : undefined) as T;
}

export const qs = (params: Record<string, string | number | undefined | null>) =>
	new URLSearchParams(
		Object.entries(params)
			.filter(([, v]) => v !== undefined && v !== null && v !== '')
			.map(([k, v]) => [k, String(v)])
	).toString();

/** GET that is cancelled when `signal` aborts — for views that may go away before the
 *  answer arrives (moving through messages, deleting the open one). */
export const get = <T>(path: string, signal: AbortSignal) =>
	api<T>('GET', path, undefined, false, signal);

// Phone and installed-app touches: swipe a row to archive or mark read, pull to refresh,
// "mark as read" delay, spell checking, contact details, and the install section.
import { BASE as base, EXPECTED_NOISE, SHOTS, apiClient, finish, launch, resetAll } from './lib.mjs';

const tag = Date.now() % 100000;
const problems = [];
const step = (s) => console.log('✓', s);
const check = (ok, what) => (ok ? step(what) : problems.push(what));
await resetAll();
const alice = await apiClient('alice@example.test', 'alicepass');
const bob = await apiClient('bob@example.test', 'bobpass');
const mail = (subject) =>
  alice('POST', '/api/send', { to: 'bob@example.test', cc: '', bcc: '', subject, text: 'hi', uploads: [], keep: null, in_reply_to: null, references: [], reply_of: null, forward_of: null, draft: null });
const until = async (fn, what, ms = 20000) => {
  for (let t = 0; t < ms; t += 250) {
    if (await fn()) return true;
    await new Promise((r) => setTimeout(r, 250));
  }
  problems.push(`timed out: ${what}`);
  return false;
};
const inbox = async (q) =>
  (await bob('GET', `/api/messages?folder=INBOX&q=${encodeURIComponent(q.includes(':') ? q : `subject:"${q}"`)}`)).messages;
for (const s of ['swipe-read', 'swipe-archive', 'delay']) await mail(`${s} ${tag}`);
for (const s of ['swipe-read', 'swipe-archive', 'delay'])
  await until(async () => (await inbox(`subject:"${s} ${tag}"`)).length === 1, `"${s}" arrived`);

const browser = await launch();
const ctx = await browser.newContext({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 });
const p = await ctx.newPage();
p.on('pageerror', (e) => problems.push(`pageerror: ${e.message}`));
p.on('console', (m) => m.type() === 'error' && !EXPECTED_NOISE.test(m.text()) && problems.push(`console: ${m.text()}`));
p.on('dialog', (d) => d.accept());
const cdp = await ctx.newCDPSession(p);
/** A real finger: touchStart, moves, touchEnd, through Chrome's input pipeline. */
async function drag(x0, y0, x1, y1, steps = 12) {
  await cdp.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x: x0, y: y0 }] });
  for (let i = 1; i <= steps; i++) {
    const x = x0 + ((x1 - x0) * i) / steps;
    const y = y0 + ((y1 - y0) * i) / steps;
    await cdp.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x, y }] });
    await p.waitForTimeout(16);
  }
  await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
}
const rowBox = async (subject) => p.locator(`.rows li:has-text("${subject}")`).boundingBox();

await p.goto(base + '/login');
await p.fill('input[type=email]', 'bob@example.test');
await p.fill('input[type=password]', 'bobpass');
await p.click('button[type=submit]');
await p.waitForURL('**/mail?f=INBOX');
await p.waitForSelector(`.rows li:has-text("swipe-read ${tag}")`);

// ---- Swipe right: mark read ---------------------------------------------------------------
let b = await rowBox(`swipe-read ${tag}`);
check(await p.locator(`.rows li.unread:has-text("swipe-read ${tag}")`).count() === 1, 'starts unread');
await drag(b.x + 40, b.y + b.height / 2, b.x + b.width * 0.8, b.y + b.height / 2 + 4);
await until(async () => (await inbox(`swipe-read ${tag}`))[0]?.flags.seen, 'swipe right marks it read');
check(p.url().includes('m=') === false, 'swiping does not open the message');
step('swipe right marks read');

// ---- Swipe left: archive, with Undo ---------------------------------------------------------
b = await rowBox(`swipe-archive ${tag}`);
await drag(b.x + b.width - 40, b.y + b.height / 2, b.x + 20, b.y + b.height / 2 - 3);
await p.waitForSelector('.toast:has-text("archived")');
await p.screenshot({ path: SHOTS + 'phone-swiped.png' });
check((await p.locator(`.rows li:has-text("swipe-archive ${tag}")`).count()) === 0, 'swipe left archives the row');
await p.click('.toast button:has-text("Undo")');
await until(async () => (await inbox(`swipe-archive ${tag}`)).length === 1, 'Undo brings it back');

// ---- A short or vertical drag does nothing --------------------------------------------------
b = await rowBox(`swipe-archive ${tag}`);
await drag(b.x + b.width - 40, b.y + b.height / 2, b.x + b.width - 90, b.y + b.height / 2);
await drag(b.x + 150, b.y + b.height / 2, b.x + 160, b.y + b.height / 2 + 120);
await p.waitForTimeout(400);
check((await inbox(`swipe-archive ${tag}`)).length === 1, 'short and vertical drags leave the message alone');

// ---- Pull to refresh -------------------------------------------------------------------------
const list = await p.locator('ul.rows').boundingBox();
const before = Date.now();
const refreshed = p.waitForRequest((r) => r.url().includes('/api/messages?') && Date.now() > before, { timeout: 5000 }).then(() => true).catch(() => false);
await drag(list.x + 200, list.y + 20, list.x + 200, list.y + 260, 16);
check(await refreshed, 'pulling the list down refreshes it');

// ---- Mark as read after 5 seconds -----------------------------------------------------------
let prefs = await bob('GET', '/api/prefs');
await bob('POST', '/api/prefs', { ...prefs, mark_read_seconds: 5 });
await p.reload();
await p.waitForSelector(`.rows li:has-text("delay ${tag}")`);
await p.click(`.rows li:has-text("delay ${tag}") .row`);
await p.waitForSelector('article h2');
await p.waitForTimeout(2000);
check(!(await inbox(`delay ${tag}`))[0].flags.seen, 'with a 5 s delay it is still unread after 2 s');
await until(async () => (await inbox(`delay ${tag}`))[0].flags.seen, 'and read after 5 s', 8000);
step('mark-as-read delay');
await bob('POST', '/api/messages/flag', { folder: 'INBOX', uids: [(await inbox(`delay ${tag}`))[0].uid], flag: 'seen', value: false });
await bob('POST', '/api/prefs', { ...prefs, mark_read_seconds: -1 });
await p.goto(base + '/mail?f=INBOX');
await p.click(`.rows li:has-text("delay ${tag}") .row`);
await p.waitForSelector('article h2');
await p.waitForTimeout(1500);
check(!(await inbox(`delay ${tag}`))[0].flags.seen, '"Never" leaves it unread');

// ---- Spell checking follows the settings ----------------------------------------------------
await bob('POST', '/api/prefs', { ...prefs, mark_read_seconds: 0, spellcheck: true, compose_lang: 'en-GB' });
await p.goto(base + '/mail/compose');
await p.waitForSelector('textarea[aria-label=Message]');
const attrs = await p.$eval('textarea[aria-label=Message]', (t) => [t.spellcheck, t.lang]);
check(attrs[0] === true && attrs[1] === 'en-GB', `compose checks spelling in en-GB: ${attrs}`);
await bob('POST', '/api/prefs', { ...prefs, mark_read_seconds: 0, spellcheck: false, compose_lang: '' });
await p.reload();
await p.waitForSelector('textarea[aria-label=Message]');
check((await p.$eval('textarea[aria-label=Message]', (t) => t.spellcheck)) === false, 'and can be turned off');
await bob('POST', '/api/prefs', prefs);

// ---- Contact details --------------------------------------------------------------------------
const c = await bob('POST', '/api/contacts', { id: null, name: `Pho ${tag}`, email: `pho${tag}@example.test` });
await p.goto(base + '/mail/settings?tab=contacts');
await p.waitForSelector(`.contacts li:has-text("Pho ${tag}")`);
await p.click(`.contacts li:has-text("Pho ${tag}") button[aria-label="Edit contact"]`);
await p.fill('.contact-form label:has-text("Phone") input', '+976 9900 1234');
await p.fill('.contact-form label:has-text("Organization") input', 'Acme');
await p.fill('.contact-form label:has-text("Job title") input', 'Buyer');
await p.fill('.contact-form label:has-text("Notes") textarea', 'Met at the fair');
await p.screenshot({ path: SHOTS + 'phone-contact-edit.png' });
await p.click('.contact-form button:has-text("Save")');
await p.waitForSelector(`.contacts li:has-text("Buyer · Acme")`);
const tel = await p.getAttribute(`.contacts li:has-text("Pho ${tag}") a[href^="tel:"]`, 'href');
check(tel === 'tel:+97699001234', `phone is a call link: ${tel}`);
await bob('DELETE', `/api/contacts/${c.id}`);

// ---- Install section and manifest --------------------------------------------------------------
await p.goto(base + '/mail/settings?tab=general');
await p.waitForSelector('h2:has-text("App")');
await p.screenshot({ path: SHOTS + 'phone-settings.png', fullPage: true });
const m = await (await fetch(base + '/manifest.webmanifest')).json();
check(m.display === 'standalone' && m.shortcuts?.some((s) => s.url === '/mail/compose'), 'manifest: standalone with a Compose shortcut');

await browser.close();
finish('phone', problems);

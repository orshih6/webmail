// Saved replies, read receipts, calendar invitations, folded quotes, download all, send
// later and snooze — the flows as a user clicks through them.
import { BASE as base, EXPECTED_NOISE, SHOTS, apiClient, finish, launch, resetAll } from './lib.mjs';

const tag = Date.now() % 100000;
const problems = [];
const step = (s) => console.log('✓', s);
const check = (ok, what) => (ok ? step(what) : problems.push(what));
await resetAll();
const alice = await apiClient('alice@example.test', 'alicepass');
const bobApi = await apiClient('bob@example.test', 'bobpass');
const mail = (subject, text, extra = {}) =>
  alice('POST', '/api/send', { to: 'bob@example.test', cc: '', bcc: '', subject, text, uploads: [], keep: null, in_reply_to: null, references: [], reply_of: null, forward_of: null, draft: null, ...extra });
const uploadAs = async (name, type, body) => {
  const form = new FormData();
  form.append('file', new Blob([body], { type }), name);
  const login = await fetch(`${base}/api/login`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ email: 'alice@example.test', password: 'alicepass' }) });
  const cookie = login.headers.get('set-cookie').split(';')[0];
  const { csrf } = await login.json();
  const r = await fetch(`${base}/api/uploads`, { method: 'POST', headers: { cookie, 'x-csrf-token': csrf }, body: form });
  return { up: await r.json(), cookie, csrf };
};
const sendWith = async (session, payload) =>
  fetch(`${base}/api/send`, { method: 'POST', headers: { cookie: session.cookie, 'x-csrf-token': session.csrf, 'content-type': 'application/json' }, body: JSON.stringify(payload) });
const until = async (fn, what, ms = 30000) => {
  for (let t = 0; t < ms; t += 500) {
    if (await fn()) return true;
    await new Promise((r) => setTimeout(r, 500));
  }
  problems.push(`timed out: ${what}`);
  return false;
};
const findIn = async (api, folder, subject) => (await api('GET', `/api/messages?folder=${encodeURIComponent(folder)}&q=${encodeURIComponent(subject)}`)).messages.find((m) => m.subject === subject);

const browser = await launch();
// A fixed zone, so the invitation (10:00 Asia/Ulaanbaatar) reads the same on any machine.
const ctx = await browser.newContext({ viewport: { width: 1400, height: 860 }, acceptDownloads: true, timezoneId: 'Asia/Ulaanbaatar' });
const b = await ctx.newPage();
b.on('pageerror', (e) => problems.push(`pageerror: ${e.message}`));
// Playwright looking inside the sandboxed message frame (to check folded quotes) is refused
// script access there; that refusal is the sandbox working, not a page error.
const SANDBOX = /Blocked script execution in 'about:srcdoc'/;
b.on('console', (m) => m.type() === 'error' && !EXPECTED_NOISE.test(m.text()) && !SANDBOX.test(m.text()) && problems.push(`console: ${m.text()}`));
b.on('dialog', (d) => d.accept());
await b.goto(base + '/login');
await b.fill('input[type=email]', 'bob@example.test');
await b.fill('input[type=password]', 'bobpass');
await b.click('button[type=submit]');
await b.waitForURL('**/mail?f=INBOX');
const openMail = async (subject) => {
  await b.goto(`${base}/mail?f=INBOX&q=${encodeURIComponent(subject)}`);
  await until(async () => (await b.locator(`.rows li button.row:has-text("${subject}")`).count()) > 0 || (await b.click('button[title=Refresh]').then(() => false)), `"${subject}" in the list`);
  await b.click(`.rows li button.row:has-text("${subject}")`);
  await b.waitForSelector('article h2');
};

// ---- Saved replies -----------------------------------------------------------------------
await b.goto(base + '/mail/settings?tab=responses');
await b.waitForSelector('text=No saved replies yet');
await b.click('button:has-text("New saved reply")');
await b.fill('label:has-text("Name") input', `Thanks ${tag}`);
await b.fill('label:has-text("Text") textarea', 'Thanks — got it.\nI will reply by Friday.');
await b.click('form.editor button:has-text("Save")');
await b.waitForSelector(`.cards li:has-text("Thanks ${tag}")`);
await b.click('a:has-text("Compose")');
await b.waitForSelector('textarea[aria-label=Message]');
await b.fill('textarea[aria-label=Message]', 'Hi Alice,\n\n');
await b.click('button[aria-label="Saved replies"]');
await b.screenshot({ path: SHOTS + 'ex-saved-replies.png' });
await b.click(`[role=menuitem]:has-text("Thanks ${tag}")`);
const body = await b.inputValue('textarea[aria-label=Message]');
check(body.includes('Hi Alice,\n\nThanks — got it.\nI will reply by Friday.'), `saved reply inserted at the cursor: ${JSON.stringify(body.slice(0, 80))}`);

// ---- Asking for a read receipt from compose -----------------------------------------------
await b.fill('input[aria-label=To]', 'alice@example.test');
await b.fill('label:has-text("Subject") input', `asks receipt ${tag}`);
await b.check('label:has-text("Read receipt") input');
await b.click('button.send');
await b.waitForSelector('.toast:has-text("Message sent")');
await until(async () => !!(await findIn(alice, 'INBOX', `asks receipt ${tag}`)), 'alice gets the message');
const am = await findIn(alice, 'INBOX', `asks receipt ${tag}`);
const ad = await alice('GET', `/api/message?folder=INBOX&uid=${am.uid}`);
check(ad.receipt_to === 'bob@example.test', `the sent message asks for a receipt: ${ad.receipt_to}`);

// ---- Answering a read receipt ------------------------------------------------------------
await mail(`receipt ${tag}`, 'did you read it?', { receipt: true });
await openMail(`receipt ${tag}`);
await b.waitForSelector('.notice.receipt');
await b.screenshot({ path: SHOTS + 'ex-receipt.png' });
await b.click('.notice.receipt button:has-text("Send receipt")');
await b.waitForSelector('.toast:has-text("Read receipt sent")');
check((await b.locator('.notice.receipt').count()) === 0, 'the request goes away once answered');
await until(async () => !!(await findIn(alice, 'INBOX', `Read: receipt ${tag}`)), 'alice gets the receipt');
await b.reload();
await b.waitForSelector('article h2');
check((await b.locator('.notice.receipt').count()) === 0, 'and is not asked again');

// ---- Calendar invitation -----------------------------------------------------------------
const ics = `BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//EN\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:e2e-${tag}\r\nDTSTAMP:20261205T000000Z\r\nDTSTART;TZID=Asia/Ulaanbaatar:20261210T100000\r\nDTEND;TZID=Asia/Ulaanbaatar:20261210T110000\r\nSUMMARY:Kickoff ${tag}\r\nLOCATION:Room 3\r\nDESCRIPTION:Agenda:\\nscope\\, owners\r\nORGANIZER;CN=Alice:mailto:alice@example.test\r\nATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:bob@example.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n`;
const inv = await uploadAs('invite.ics', 'application/ics', ics);
await sendWith(inv, { to: 'bob@example.test', cc: '', bcc: '', subject: `invite ${tag}`, text: 'join us', uploads: [inv.up.id], keep: null, in_reply_to: null, references: [], reply_of: null, forward_of: null, draft: null });
await openMail(`invite ${tag}`);
await b.waitForSelector('.invite');
const card = await b.locator('.invite').innerText();
check(card.includes(`Kickoff ${tag}`) && card.includes('Room 3') && /10:00|10:00\s?AM/.test(card), `invitation card: ${card.replace(/\n+/g, ' | ')}`);
await b.screenshot({ path: SHOTS + 'ex-invite.png' });
await b.click('.invite button:has-text("Yes")');
await b.waitForSelector('.toast:has-text("Accepted")');
check((await b.locator('.invite button.chosen:has-text("Yes")').count()) === 1, 'the answer shows as chosen');
await until(async () => !!(await findIn(alice, 'INBOX', `Accepted: Kickoff ${tag}`)), 'organizer gets the acceptance');

// ---- Folded quotes (plain text and HTML) --------------------------------------------------
const quoted = 'Sounds good.\n\nOn Mon, Alice wrote:\n' + Array.from({ length: 12 }, (_, i) => `> point ${i + 1}`).join('\n');
await mail(`quoted ${tag}`, quoted);
await openMail(`quoted ${tag}`);
check((await b.locator('.text details.quote:not([open])').count()) === 1, 'a long plain-text quote starts folded');
check(!(await b.locator('.text details.quote .q').isVisible()), 'its lines are hidden');
await b.click('.text details.quote summary');
check(await b.locator('.text details.quote .q').isVisible(), 'Show quoted text opens it');
const html = '<p>Sounds good.</p><blockquote>' + Array.from({ length: 8 }, (_, i) => `<p>earlier point ${i + 1}</p>`).join('') + '</blockquote>';
await mail(`html quoted ${tag}`, 'Sounds good.', { html, inline_uploads: [] });
await openMail(`html quoted ${tag}`);
await b.waitForSelector('iframe');
const frame = b.frames().find((f) => f !== b.mainFrame());
await frame.waitForSelector('details.wm-q');
check(!(await frame.locator('details.wm-q blockquote').isVisible()), 'an HTML quote starts folded');
await b.screenshot({ path: SHOTS + 'ex-quote-html.png' });
await frame.click('details.wm-q summary');
check(await frame.locator('details.wm-q blockquote').isVisible(), 'and opens without scripts');

// ---- Download all attachments -------------------------------------------------------------
const f1 = await uploadAs('a.txt', 'text/plain', 'one');
const f2 = await uploadAs('b.txt', 'text/plain', 'two');
await sendWith(f2, { to: 'bob@example.test', cc: '', bcc: '', subject: `files ${tag}`, text: 'two files', uploads: [f2.up.id], keep: null, in_reply_to: null, references: [], reply_of: null, forward_of: null, draft: null });
const multi = await uploadAs('c.txt', 'text/plain', 'three');
const multi2 = await fetch(`${base}/api/uploads`, { method: 'POST', headers: { cookie: multi.cookie, 'x-csrf-token': multi.csrf }, body: (() => { const f = new FormData(); f.append('file', new Blob(['four'], { type: 'text/plain' }), 'd.txt'); return f; })() }).then((r) => r.json());
await sendWith(multi, { to: 'bob@example.test', cc: '', bcc: '', subject: `zip ${tag}`, text: 'files', uploads: [multi.up.id, multi2.id], keep: null, in_reply_to: null, references: [], reply_of: null, forward_of: null, draft: null });
void f1;
await openMail(`zip ${tag}`);
const [dl] = await Promise.all([b.waitForEvent('download'), b.click('a.all:has-text("Download all (2)")')]);
check(dl.suggestedFilename() === `zip ${tag}.zip`, `zip download: ${dl.suggestedFilename()}`);

// ---- Send later -------------------------------------------------------------------------
await b.click('a:has-text("Compose")');
await b.waitForSelector('textarea[aria-label=Message]');
await b.fill('input[aria-label=To]', 'alice@example.test');
await b.fill('label:has-text("Subject") input', `later ${tag}`);
await b.fill('textarea[aria-label=Message]', 'from the future');
await b.click('button[aria-label="Schedule send"]');
await b.screenshot({ path: SHOTS + 'ex-schedule-menu.png' });
await b.click('[role=menuitem]:has-text("Tomorrow morning")');
await b.waitForSelector('.toast:has-text("Scheduled for")');
await b.waitForSelector('nav a:has-text("Scheduled")');
step('scheduled: the sidebar shows Scheduled');
await b.click('nav a:has-text("Scheduled")');
await b.waitForSelector(`.page li:has-text("later ${tag}")`);
await b.screenshot({ path: SHOTS + 'ex-scheduled.png' });
await b.click(`.page li:has-text("later ${tag}") button:has-text("Send now")`);
await until(async () => !!(await findIn(alice, 'INBOX', `later ${tag}`)), 'Send now delivers it');
await until(async () => (await b.locator(`.page li:has-text("later ${tag}")`).count()) === 0, 'and it leaves the Scheduled list');
// Undo puts it back in Drafts and reopens it. (Wait out the first toast, whose Undo is stale.)
await b.waitForSelector('.toast:has-text("Scheduled for")', { state: 'detached', timeout: 15000 });
await b.click('a:has-text("Compose")');
await b.waitForSelector('textarea[aria-label=Message]');
await b.fill('input[aria-label=To]', 'alice@example.test');
await b.fill('label:has-text("Subject") input', `undo later ${tag}`);
await b.click('button[aria-label="Schedule send"]');
await b.click('[role=menuitem]:has-text("Tomorrow afternoon")');
await b.locator('.toast:has-text("Scheduled for") button:has-text("Undo")').last().click();
await b.waitForURL((u) => u.pathname === '/mail/compose' && u.searchParams.get('mode') === 'draft');
await b.waitForFunction((s) => document.querySelector('label input:not([aria-label])')?.value === s || [...document.querySelectorAll('input')].some((i) => i.value === s), `undo later ${tag}`);
step('Undo reopens it as a draft');

// ---- Snooze -----------------------------------------------------------------------------
await mail(`snooze ${tag}`, 'remind me later');
await openMail(`snooze ${tag}`);
await b.click('.reader button[aria-label="Snooze (b)"]');
await b.screenshot({ path: SHOTS + 'ex-snooze-menu.png' });
await b.click('[role=menuitem]:has-text("Tomorrow")');
await b.waitForSelector('.toast:has-text("snoozed until")');
check((await b.locator(`.rows li:has-text("snooze ${tag}")`).count()) === 0, 'it leaves the Inbox');
await b.waitForSelector('nav a:has-text("Snoozed")');
await b.click('nav a:has-text("Snoozed")');
await b.waitForSelector(`.rows li:has-text("snooze ${tag}") .until`);
await b.click(`.rows li button.row:has-text("snooze ${tag}")`);
await b.waitForSelector('.snoozed-note');
await b.screenshot({ path: SHOTS + 'ex-snoozed.png' });
await b.click('.reader button[title="Unsnooze (b)"]');
await b.waitForSelector('.toast:has-text("back in Inbox")');
check(!!(await findIn(bobApi, 'INBOX', `snooze ${tag}`)), 'Unsnooze puts it back in Inbox');

await browser.close();
// Clean up what the walkthrough left: the reopened draft, saved replies.
for (const r of await bobApi('GET', '/api/responses')) await bobApi('DELETE', `/api/responses/${r.id}`);
for (const s of await bobApi('GET', '/api/scheduled')) await bobApi('POST', `/api/scheduled/${s.id}/cancel`);
finish('extras', problems);

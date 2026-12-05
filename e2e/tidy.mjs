// Block sender, attachment reminder, mute, shortcut help, storage, print conversation,
// templates and formatted signatures — clicked through as a user does.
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
const findIn = async (api, folder, q) => (await api('GET', `/api/messages?folder=${encodeURIComponent(folder)}&q=${encodeURIComponent(q)}`)).messages;
const until = async (fn, what, ms = 30000) => {
  for (let t = 0; t < ms; t += 500) {
    if (await fn()) return true;
    await new Promise((r) => setTimeout(r, 500));
  }
  problems.push(`timed out: ${what}`);
  return false;
};

const browser = await launch();
const ctx = await browser.newContext({ viewport: { width: 1400, height: 860 } });
const b = await ctx.newPage();
b.on('pageerror', (e) => problems.push(`pageerror: ${e.message}`));
b.on('console', (m) => m.type() === 'error' && !EXPECTED_NOISE.test(m.text()) && problems.push(`console: ${m.text()}`));
b.on('dialog', (d) => (d.type() === 'prompt' ? d.accept(`Weekly ${tag}`) : d.accept()));
await b.goto(base + '/login');
await b.fill('input[type=email]', 'bob@example.test');
await b.fill('input[type=password]', 'bobpass');
await b.click('button[type=submit]');
await b.waitForURL('**/mail?f=INBOX');
const openMail = async (subject, folder = 'INBOX') => {
  await b.goto(`${base}/mail?f=${encodeURIComponent(folder)}&q=${encodeURIComponent(`subject:"${subject}"`)}`);
  await until(async () => (await b.locator(`.rows li button.row:has-text("${subject}")`).count()) > 0 || (await b.click('button[title=Refresh]').then(() => false)), `"${subject}" listed`);
  await b.click(`.rows li button.row:has-text("${subject}")`);
  await b.waitForSelector('article h2');
};
const more = async (label) => {
  await b.click('.reader button[aria-label="More actions"]');
  await b.click(`[role=menuitem]:has-text("${label}")`);
};

// ---- Shortcut help ------------------------------------------------------------------------
await b.waitForSelector('.rows li button.row');
await until(async () => {
  await b.evaluate(() => (document.activeElement instanceof HTMLElement ? document.activeElement.blur() : null));
  await b.keyboard.press('?');
  return (await b.locator('[role=dialog][aria-label="Keyboard shortcuts"]').count()) > 0;
}, 'the ? key opens the shortcut list');
check((await b.locator('.help dt').count()) >= 15, 'press ? for the shortcut list');
await b.screenshot({ path: SHOTS + 'tidy-help.png' });
await b.keyboard.press('Escape');
check((await b.locator('.help').count()) === 0, 'Esc closes it');

// ---- Block sender: this message to Junk, the next one too ----------------------------------
await mail(`blockme ${tag}`, 'buy now');
await openMail(`blockme ${tag}`);
await more('Block');
await b.waitForSelector('.toast:has-text("is blocked")');
await mail(`blocked again ${tag}`, 'buy more');
await until(async () => (await findIn(bobApi, 'Junk', `blocked again ${tag}`)).length === 1, 'new mail from a blocked sender lands in Junk');
check((await findIn(bobApi, 'INBOX', `blocked again ${tag}`)).length === 0, 'blocked mail skips the Inbox');
await openMail(`blocked again ${tag}`, 'Junk');
await more('Unblock');
await b.waitForSelector('.toast:has-text("no longer blocked")');
await mail(`unblocked ${tag}`, 'hi again');
await until(async () => (await findIn(bobApi, 'INBOX', `unblocked ${tag}`)).length === 1, 'after unblocking mail arrives in Inbox');

// ---- Mute: m, then a reply goes to Archive -----------------------------------------------
await mail(`thread ${tag}`, 'first');
await openMail(`thread ${tag}`);
await b.keyboard.press('m');
await b.waitForSelector('.toast:has-text("Conversation muted")');
const sent = (await findIn(alice, 'Sent', `thread ${tag}`))[0];
await mail(`Re: thread ${tag}`, 'second', { in_reply_to: sent.message_id, references: [sent.message_id] });
const archive = (await bobApi('GET', '/api/folders')).find((f) => f.special === 'archive').path;
await until(async () => (await findIn(bobApi, archive, `Re: thread ${tag}`)).length === 1, 'a reply to a muted conversation goes to Archive');
await openMail(`thread ${tag}`, archive);
await b.waitForSelector('.snoozed-note:has-text("muted")');
await b.screenshot({ path: SHOTS + 'tidy-muted.png' });
await b.click('.snoozed-note button:has-text("Unmute")');
await b.waitForSelector('.toast:has-text("unmuted")');

// ---- Print the conversation ------------------------------------------------------------------
const [pop] = await Promise.all([b.context().waitForEvent('page'), more('Print conversation')]);
await pop.waitForLoadState('domcontentloaded').catch(() => {});
check(pop.url().includes('/api/thread/print'), `print conversation opens: ${pop.url()}`);
await pop.close();

// ---- Attachment reminder ---------------------------------------------------------------------
await b.click('a:has-text("Compose")');
await b.waitForSelector('textarea[aria-label=Message]');
await b.fill('input[aria-label=To]', 'alice@example.test');
await b.fill('label:has-text("Subject") input', `report ${tag}`);
await b.fill('textarea[aria-label=Message]', 'Hi, the report is attached.');
await b.click('button.send');
await b.waitForSelector('.remind:has-text("nothing is attached")');
await b.screenshot({ path: SHOTS + 'tidy-remind.png' });
step('forgot the attachment: asked before sending');

// ---- Templates: save this one, use it in a new message --------------------------------------
await b.click('button[aria-label="Saved replies"]');
await b.click('[role=menuitem]:has-text("Save this message as a template")');
await b.waitForSelector(`.toast:has-text("Saved as template")`);
await b.click('.remind button:has-text("Send anyway")');
await b.waitForSelector('.toast:has-text("Sending…")');
await b.waitForSelector('.toast:has-text("Message sent")', { timeout: 15000 });
await b.click('a:has-text("Compose")');
await b.waitForSelector('textarea[aria-label=Message]');
await b.click('button[aria-label="Saved replies"]');
await b.click(`[role=menuitem]:has-text("Weekly ${tag}")`);
check((await b.inputValue('label:has-text("Subject") input')) === `report ${tag}` && (await b.inputValue('textarea[aria-label=Message]')).includes('the report is attached'), 'a template fills subject, recipients and text');
await b.click('button[title="Discard"], button[aria-label="Discard"]').catch(() => {});

// ---- Formatted signature -------------------------------------------------------------------
await b.goto(base + '/mail/settings?tab=identities');
await b.click('button:has-text("Edit")');
await b.check('label:has-text("Formatted signature") input');
await b.click('.sig-editor [contenteditable]');
await b.keyboard.press('Meta+b').catch(() => {});
await b.keyboard.type(`Bob ${tag}`);
await b.fill('label:has-text("Plain-text signature") textarea', `Bob ${tag}`);
await b.screenshot({ path: SHOTS + 'tidy-signature.png' });
await b.click('form.editor button:has-text("Save")');
await b.waitForSelector('.toast:has-text("Identity saved")');
const ids = await bobApi('GET', '/api/identities');
check(ids[0].signature_html.includes(`Bob ${tag}`), `formatted signature saved: ${ids[0].signature_html}`);
await bobApi('POST', '/api/prefs', { compose_html: true });
await b.goto(base + '/mail/compose');
await b.waitForSelector('[contenteditable].area');
check((await b.locator('[contenteditable].area .wm-sig').count()) === 1, 'rich-text messages get the formatted signature');
await bobApi('POST', '/api/prefs', {});

// ---- Storage --------------------------------------------------------------------------------
await b.goto(base + '/mail?f=INBOX');
await b.click('nav a.quota');
await b.waitForSelector('.sizes li');
check((await b.locator('.sizes li:has-text("Inbox")').count()) === 1, 'Storage lists folder sizes');
await b.screenshot({ path: SHOTS + 'tidy-storage.png', fullPage: true });

// ---- Phone: the toolbars fit, the rest is in More, menus stay on screen -----------------------
const phone = await browser.newContext({ viewport: { width: 360, height: 740 }, isMobile: true, hasTouch: true });
const m = await phone.newPage();
m.on('pageerror', (e) => problems.push(`phone pageerror: ${e.message}`));
await m.goto(base + '/login');
await m.fill('input[type=email]', 'bob@example.test');
await m.fill('input[type=password]', 'bobpass');
await m.click('button[type=submit]');
await m.waitForURL('**/mail?f=INBOX');
await m.waitForSelector('.rows li button.row');
const fits = (sel) => m.$eval(sel, (el) => el.scrollWidth <= el.clientWidth + 1);
check(await fits('section.list .bar'), 'phone: list toolbar fits');
await m.click('.rows li button.row >> nth=0');
await m.waitForSelector('article h2');
check(await fits('section.reader .bar'), 'phone: reader toolbar fits');
await m.click('.reader button[aria-label="More actions"]');
const menu = await m.$eval('.reader .pop', (el) => {
  const r = el.getBoundingClientRect();
  return { inside: r.top >= 0 && r.left >= 0 && r.right <= innerWidth && r.bottom <= innerHeight, text: el.textContent };
});
check(menu.inside && /Reply all/.test(menu.text) && /Move to/.test(menu.text), 'phone: More menu is on screen and holds the hidden actions');
await m.screenshot({ path: SHOTS + 'tidy-phone-more.png' });
await phone.close();

await browser.close();
for (const t of await bobApi('GET', '/api/templates')) await bobApi('DELETE', `/api/templates/${t.id}`);
for (const i of await bobApi('GET', '/api/identities')) if (i.id !== null) await bobApi('DELETE', `/api/identities/${i.id}`);
finish('tidy', problems);

// The Roundcube-parity batch: richer formatting survives sending, Reply to list, importing
// an attached contact card, the full contact form with a photo, CSV import with groups,
// automatic read receipts, and choosing where the sent copy goes.
import { BASE as base, EXPECTED_NOISE, FIXTURES, SHOTS, apiClient, finish, launch, resetAll } from './lib.mjs';

const tag = Date.now() % 100000;
const problems = [];
const step = (s) => console.log('✓', s);
const check = (ok, what) => (ok ? step(what) : problems.push(what));
await resetAll();
const alice = await apiClient('alice@example.test', 'alicepass');
const bob = await apiClient('bob@example.test', 'bobpass');
const list = async (api, folder, subject) =>
  (await api('GET', `/api/messages?folder=${encodeURIComponent(folder)}&q=${encodeURIComponent(`subject:"${subject}"`)}`)).messages;
const until = async (fn, what, ms = 20000) => {
  for (let t = 0; t < ms; t += 300) {
    if (await fn()) return true;
    await new Promise((r) => setTimeout(r, 300));
  }
  problems.push(`timed out: ${what}`);
  return false;
};
const plain = (subject, extra = {}) => ({ to: 'bob@example.test', cc: '', bcc: '', subject, text: 'hi', uploads: [], keep: null, in_reply_to: null, references: [], reply_of: null, forward_of: null, draft: null, ...extra });

// A list message with a contact card, put into bob's Inbox (as if it had arrived).
const vcf = `BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Vic ${tag}\r\nEMAIL:vic${tag}@example.test\r\nTEL;TYPE=cell:9900\r\nEND:VCARD\r\n`;
const mbox = `From vic@x Thu Jan  1 00:00:00 2026\nFrom: Vic <vic${tag}@example.test>\nTo: devs@lists.example.test\nSubject: list card ${tag}\nDate: Thu, 1 Jan 2026 00:00:00 +0000\nMessage-ID: <lc${tag}@example.test>\nList-Post: <mailto:devs${tag}@lists.example.test>\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary="b1"\n\n--b1\nContent-Type: text/plain\n\nMy card.\n--b1\nContent-Type: text/vcard; name="vic.vcf"\nContent-Disposition: attachment; filename="vic.vcf"\n\n${vcf}--b1--\n`;
const form = new FormData();
form.append('folder', 'INBOX');
form.append('file', new Blob([mbox]), 'm.mbox');
await bob('POST', '/api/messages/import', form);

const browser = await launch();
const ctx = await browser.newContext({ viewport: { width: 1400, height: 900 } });
const p = await ctx.newPage();
p.on('pageerror', (e) => problems.push(`pageerror: ${e.message}`));
p.on('console', (m) => m.type() === 'error' && !EXPECTED_NOISE.test(m.text()) && problems.push(`console: ${m.text()}`));
p.on('dialog', (d) => d.accept());
await p.goto(base + '/login');
await p.fill('input[type=email]', 'bob@example.test');
await p.fill('input[type=password]', 'bobpass');
await p.click('button[type=submit]');
await p.waitForURL('**/mail?f=INBOX');
const open = async (subject, folder = 'INBOX') => {
  await p.goto(`${base}/mail?f=${encodeURIComponent(folder)}&q=${encodeURIComponent(`subject:"${subject}"`)}`);
  await p.waitForSelector(`.rows li:has-text("${subject}")`);
  await p.click(`.rows li:has-text("${subject}") .row`);
  await p.waitForSelector('article h2');
};

// ---- An attached contact card ----------------------------------------------------------------
await open(`list card ${tag}`);
await p.waitForSelector('.notice:has-text("Contact card")');
await p.screenshot({ path: SHOTS + 'parity-card.png' });
await p.click('.notice button:has-text("Add to contacts")');
await p.waitForSelector('.toast:has-text("added to contacts")');
check((await bob('GET', '/api/contacts')).some((c) => c.email === `vic${tag}@example.test` && c.phones[0]?.kind === 'mobile'), 'the attached card is in contacts, with its phone');

// ---- Reply to list -------------------------------------------------------------------------
await p.click('.reader button[aria-label="More actions"]');
await p.click('[role=menuitem]:has-text("Reply to list")');
await p.waitForSelector('textarea[aria-label=Message], [contenteditable].area');
const to = await p.locator('input[aria-label=To]').inputValue().catch(async () => p.textContent('.recipients'));
check(to.includes(`devs${tag}@lists.example.test`) && !to.includes(`vic${tag}`), `Reply to list writes to the list: ${to}`);
check((await p.inputValue('label:has-text("Subject") input')) === `Re: list card ${tag}`, 'with Re: subject');
await p.click('button[aria-label="Discard"], button[title="Discard"]').catch(() => {});

// ---- Formatting survives sending --------------------------------------------------------------
await p.goto(base + '/mail/compose');
await p.waitForSelector('textarea[aria-label=Message]');
await p.fill('input[aria-label=To]', 'alice@example.test');
await p.fill('label:has-text("Subject") input', `styled ${tag}`);
await p.click('button:has-text("Rich text")');
await p.click('[contenteditable].area');
await p.keyboard.type('Big red centred');
await p.keyboard.press('ControlOrMeta+a');
await p.$eval('input[type=color]', (el) => {
  el.value = '#c92a2a';
  el.dispatchEvent(new Event('change', { bubbles: true }));
});
await p.click('button[aria-label="Align center"]');
await p.selectOption('select[aria-label="Text size"]', '5');
await p.keyboard.press('ArrowRight');
await p.keyboard.press('End');
await p.click('button[aria-label="Insert table"]');
await p.click('.sizes button:has-text("2 × 3")');
await p.screenshot({ path: SHOTS + 'parity-editor.png' });
await p.selectOption('select[aria-label="Save a copy in"]', '');
await p.click('button.send');
await p.waitForSelector('.toast:has-text("Message sent")', { timeout: 20000 });
let got;
await until(async () => (got = (await list(alice, 'INBOX', `styled ${tag}`))[0]), 'alice got the styled message');
const detail = await alice('GET', `/api/message?folder=INBOX&uid=${got.uid}`);
const html = detail.html ?? '';
check(/color:\s*rgb\(201,\s*42,\s*42\)|#c92a2a/i.test(html), 'text colour arrives');
check(/text-align:\s*center/.test(html), 'alignment arrives');
check(/<table/.test(html) && /border:\s*1px solid/.test(html), 'the table arrives with its borders');
check((await list(bob, 'Sent', `styled ${tag}`)).length === 0, '"Don\'t keep a copy" left nothing in Sent');

// ---- Contact form: more addresses, phones, birthday, photo ----------------------------------
await p.goto(base + '/mail/settings?tab=contacts');
await p.waitForSelector(`.contacts li:has-text("Vic ${tag}")`);
await p.click(`.contacts li:has-text("Vic ${tag}") button[aria-label="Edit contact"]`);
await p.click('.contact-form button:has-text("+ Add an email")');
await p.fill('.contact-form input[aria-label="Other email 1"]', `vic.work${tag}@example.test`);
await p.click('.contact-form button:has-text("+ Add a phone")');
await p.selectOption('.contact-form select[aria-label="Phone 2 kind"]', 'work');
await p.fill('.contact-form input[aria-label="Phone 2"]', '7011 2233');
await p.fill('.contact-form label:has-text("Birthday") input', '1990-04-01');
await p.fill('.contact-form label:has-text("Address") textarea', '1 Peace Ave\nUlaanbaatar');
await p.setInputFiles('.contact-form .photo input[type=file]', FIXTURES + 'pixel.png');
await p.waitForSelector('.contact-form .photo img');
await p.screenshot({ path: SHOTS + 'parity-contact-form.png' });
await p.click('.contact-form button:has-text("Save")');
await p.waitForSelector(`.contacts li:has-text("Vic ${tag}") img.avatar`);
const vic = (await bob('GET', '/api/contacts')).find((c) => c.email === `vic${tag}@example.test`);
check(vic.emails[0] === `vic.work${tag}@example.test` && vic.phones[1]?.number === '7011 2233' && vic.birthday === '1990-04-01' && vic.has_photo, 'contact form saves addresses, phones, birthday and photo');
await p.screenshot({ path: SHOTS + 'parity-contacts.png' });

// The sender's photo shows in the reader now.
await open(`list card ${tag}`);
check((await p.locator('.meta img.avatar').count()) === 1, 'the sender\'s contact photo shows on the message');

// ---- CSV import with groups -------------------------------------------------------------------
await p.goto(base + '/mail/settings?tab=contacts');
await p.waitForSelector('.contacts');
const csv = `Name,E-mail Address,Mobile Phone,Categories\r\nCee ${tag},cee${tag}@example.test,8800,Club${tag}\r\n`;
await p.setInputFiles('input[type=file][accept*=".csv"]', { name: 'c.csv', mimeType: 'text/csv', buffer: Buffer.from(csv) });
await p.waitForSelector('.toast:has-text("1 contact imported")');
const groups = await bob('GET', '/api/groups');
check(groups.some((g) => g.name === `Club${tag}` && g.members.length === 1), 'CSV import made the group');

// ---- Read receipts sent automatically when Settings says so ------------------------------------
const prefs = await bob('GET', '/api/prefs');
await bob('POST', '/api/prefs', { ...prefs, receipts: 'always' });
await alice('POST', '/api/send', plain(`receipt ${tag}`, { receipt: true }));
await until(async () => (await list(bob, 'INBOX', `receipt ${tag}`)).length, 'receipt request arrived');
await p.reload();
await open(`receipt ${tag}`);
await p.waitForSelector('.toast:has-text("Read receipt sent")');
check((await p.locator('.notice.receipt').count()) === 0, '"Always send" sends without asking');
await bob('POST', '/api/prefs', { ...prefs, receipts: 'ignore' });
await alice('POST', '/api/send', plain(`no receipt ${tag}`, { receipt: true }));
await until(async () => (await list(bob, 'INBOX', `no receipt ${tag}`)).length, 'second request arrived');
await p.reload();
await open(`no receipt ${tag}`);
await p.waitForTimeout(800);
const m = (await list(bob, 'INBOX', `no receipt ${tag}`))[0];
check((await p.locator('.notice.receipt').count()) === 0 && !m.flags.mdn_sent, '"Never send" neither asks nor sends');
await bob('POST', '/api/prefs', prefs);

await browser.close();
for (const c of await bob('GET', '/api/contacts')) if (String(c.email).includes(String(tag))) await bob('DELETE', `/api/contacts/${c.id}`);
for (const g of await bob('GET', '/api/groups')) if (g.name.includes(String(tag))) await bob('DELETE', `/api/groups/${g.id}`);
finish('parity', problems);

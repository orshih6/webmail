// Undo send, unsubscribe, filter from a message, forward as attachment, redirect, priority,
// PDF preview, advanced search, labels, folder visibility, import / export, changing the
// password and auto sign-out — clicked through as a user does.
import http from 'node:http';
import { execFileSync } from 'node:child_process';
import { BASE as base, EXPECTED_NOISE, SHOTS, apiClient, finish, launch, resetAll } from './lib.mjs';

const tag = Date.now() % 100000;
const problems = [];
const step = (s) => console.log('✓', s);
const check = (ok, what) => (ok ? step(what) : problems.push(what));
await resetAll();
const alice = await apiClient('alice@example.test', 'alicepass');
const bobApi = await apiClient('bob@example.test', 'bobpass');
const findIn = async (api, folder, q) =>
  (await api('GET', `/api/messages?folder=${encodeURIComponent(folder)}&q=${encodeURIComponent(q)}`)).messages;
/** Whether the dev mail server accepts this password yet (asked directly, so waiting
 *  doesn't count failed sign-ins against the app's rate limiter). */
const accepts = (user, pass) => {
  try {
    execFileSync('docker', ['exec', 'webmail-dev-mail-1', 'doveadm', 'auth', 'test', user, pass], { stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
};
const until = async (fn, what, ms = 30000) => {
  for (let t = 0; t < ms; t += 500) {
    if (await fn()) return true;
    await new Promise((r) => setTimeout(r, 500));
  }
  problems.push(`timed out: ${what}`);
  return false;
};
const mail = (subject, text, extra = {}) =>
  alice('POST', '/api/send', { to: 'bob@example.test', cc: '', bcc: '', subject, text, uploads: [], keep: null, in_reply_to: null, references: [], reply_of: null, forward_of: null, draft: null, ...extra });

// A stand-in for dms-admin's PATCH /api/users/{email}, as dev/dev.env points at.
const pwApi = http.createServer((req, res) => {
  let body = '';
  req.on('data', (c) => (body += c));
  req.on('end', () => {
    const m = req.url.match(/^\/api\/users\/([^/]+)$/);
    if (req.method !== 'PATCH' || !m || req.headers.authorization !== 'Bearer dev-password-key') {
      res.writeHead(401).end('{"ok":false,"error":"no"}');
      return;
    }
    try {
      execFileSync('docker', ['exec', 'webmail-dev-mail-1', 'setup', 'email', 'update', decodeURIComponent(m[1]), JSON.parse(body).password]);
      res.writeHead(200, { 'content-type': 'application/json' }).end('{"ok":true}');
    } catch {
      res.writeHead(400).end('{"ok":false,"error":"setup failed"}');
    }
  });
});
await new Promise((r) => pwApi.listen(34199, '127.0.0.1', r));

const browser = await launch();
async function signIn(email, pass, opts = {}) {
  const ctx = await browser.newContext({ viewport: { width: 1400, height: 860 }, acceptDownloads: true });
  const p = await ctx.newPage();
  if (opts.clock) await p.clock.install();
  p.on('pageerror', (e) => problems.push(`${email} pageerror: ${e.message}`));
  p.on('console', (m) => m.type() === 'error' && !EXPECTED_NOISE.test(m.text()) && !/srcdoc/.test(m.text()) && problems.push(`${email} console: ${m.text()}`));
  p.on('dialog', (d) => d.accept());
  await p.goto(base + '/login');
  await p.fill('input[type=email]', email);
  await p.fill('input[type=password]', pass);
  await p.click('button[type=submit]');
  await p.waitForURL('**/mail?f=INBOX');
  return p;
}
const b = await signIn('bob@example.test', 'bobpass');
const openMail = async (subject) => {
  await b.goto(`${base}/mail?f=INBOX&q=${encodeURIComponent(`subject:"${subject}"`)}`);
  await until(async () => (await b.locator(`.rows li button.row:has-text("${subject}")`).count()) > 0 || (await b.click('button[title=Refresh]').then(() => false)), `"${subject}" listed`);
  await b.click(`.rows li button.row:has-text("${subject}")`);
  await b.waitForSelector('article h2');
};

// ---- Undo send: Undo brings the message back, attachment included; then it goes. ---------
await b.click('a:has-text("Compose")');
await b.waitForSelector('textarea[aria-label=Message]');
await b.fill('input[aria-label=To]', 'alice@example.test');
await b.fill('label:has-text("Subject") input', `undo ${tag}`);
await b.fill('textarea[aria-label=Message]', 'not yet');
await b.setInputFiles('label.attach input[type=file]', { name: 'note.txt', mimeType: 'text/plain', buffer: Buffer.from('hi') });
await b.waitForSelector('.files li:has-text("note.txt")');
await b.click('button.send');
await b.waitForSelector('.toast:has-text("Sending…")');
await b.click('.toast:has-text("Sending…") button:has-text("Undo")');
await b.waitForURL((u) => u.pathname === '/mail/compose');
await b.waitForSelector('.files li:has-text("note.txt")');
check((await b.inputValue('textarea[aria-label=Message]')) === 'not yet', 'Undo reopens the message with its text and attachment');
await b.fill('textarea[aria-label=Message]', 'now it goes');
await b.click('button.send');
await b.waitForSelector('.toast:has-text("Sending…")');
await b.waitForSelector('.toast:has-text("Message sent")', { timeout: 15000 });
await until(async () => (await findIn(alice, 'INBOX', `undo ${tag}`)).length === 1, 'the sent message arrives once');

// ---- Priority -------------------------------------------------------------------------------
await mail(`urgent ${tag}`, 'now', { priority: 1 });
await openMail(`urgent ${tag}`);
check((await b.locator('.rows li .prio').count()) >= 1 && (await b.locator('article .prio.high').count()) === 1, 'high priority shows on the row and the message');

// ---- Labels -------------------------------------------------------------------------------
await b.click('.reader button[aria-label="Label"]');
await b.click('[role=menuitemradio]:has-text("Work")');
await b.waitForSelector('.label-chips a:has-text("Work")');
check((await b.locator('.rows li .dot').count()) >= 1, 'a labelled message gets a coloured dot');
await b.screenshot({ path: SHOTS + 'tools-label.png' });
await b.click('nav ul.labels a:has-text("Work")');
await b.waitForSelector(`.rows li:has-text("urgent ${tag}")`);
step('the sidebar label lists labelled mail');

// ---- Forward as attachment and redirect ----------------------------------------------------
await openMail(`urgent ${tag}`);
await b.click('.reader button[aria-label="Forward"]');
await b.click('[role=menuitem]:has-text("Forward as attachment")');
await b.waitForSelector(`.files li:has-text("urgent ${tag}.eml")`);
await b.fill('input[aria-label=To]', 'alice@example.test');
await b.click('button.send');
await b.waitForSelector('.toast:has-text("Message sent")', { timeout: 15000 });
await until(async () => {
  const m = (await findIn(alice, 'INBOX', `Fwd: urgent ${tag}`))[0];
  if (!m) return false;
  const d = await alice('GET', `/api/message?folder=INBOX&uid=${m.uid}`);
  return d.attachments[0]?.content_type === 'message/rfc822';
}, 'forwarded as an attached message');
await openMail(`urgent ${tag}`);
await b.click('.reader button[aria-label="Forward"]');
await b.click('[role=menuitem]:has-text("Redirect")');
await b.locator('.redirect input').pressSequentially('alice@example.test', { delay: 10 });
await b.screenshot({ path: SHOTS + 'tools-redirect.png' });
await b.click('.redirect button:has-text("Redirect")');
await b.waitForSelector('.toast:has-text("Redirected to")');
await until(async () => (await findIn(alice, 'INBOX', `subject:"urgent ${tag}"`)).length >= 1, 'redirected copy arrives');

// ---- Filter from a message ---------------------------------------------------------------
await openMail(`urgent ${tag}`);
await b.click('.reader button[aria-label="More actions"]');
await b.click('[role=menuitem]:has-text("Filter messages like this")');
await b.waitForSelector('form.editor');
check((await b.inputValue('input[aria-label=Value]')) === 'alice@example.test', 'the new filter starts from the sender');
await b.click('form.editor button:has-text("Cancel")');

// ---- Unsubscribe --------------------------------------------------------------------------
const raw = (subject, lu) => `From: List <alice@example.test>\r\nTo: bob@example.test\r\nSubject: ${subject}\r\nDate: ${new Date().toUTCString()}\r\nMessage-ID: <${subject.replace(/\s/g, '.')}@t>\r\nList-Unsubscribe: ${lu}\r\n\r\nnews\r\n`;
const alicePage = await signIn('alice@example.test', 'alicepass');
await alicePage.close();
// Sent as raw SMTP through the dev server so the list headers survive.
execFileSync('python3', ['-c', `
import smtplib, ssl, sys
ctx = ssl._create_unverified_context()
with smtplib.SMTP_SSL('localhost', 3465, context=ctx) as s:
    s.login('alice@example.test', 'alicepass')
    for m in sys.argv[1:]:
        s.sendmail('alice@example.test', ['bob@example.test'], m.encode())
`, raw(`list mail ${tag}`, `<mailto:alice@example.test?subject=leave%20${tag}>`), raw(`list web ${tag}`, '<https://lists.example.test/unsub>')]);
await openMail(`list mail ${tag}`);
await b.waitForSelector('button.unsub');
await b.screenshot({ path: SHOTS + 'tools-unsubscribe.png' });
await b.click('button.unsub');
await b.waitForSelector('.toast:has-text("Unsubscribed from")');
check((await b.locator('.unsub.done').count()) === 1, 'shows Unsubscribed afterwards');
await until(async () => (await findIn(alice, 'INBOX', `leave ${tag}`)).length === 1, 'the list got the unsubscribe email');
await b.context().route('https://lists.example.test/**', (r) => r.fulfill({ status: 200, contentType: 'text/html', body: 'unsubscribe page' }));
await openMail(`list web ${tag}`);
const [popup] = await Promise.all([b.context().waitForEvent('page'), b.click('button.unsub')]);
check(popup.url().startsWith('https://lists.example.test/unsub'), `a web-only list opens its page: ${popup.url()}`);
await popup.close();

// ---- PDF opens in the browser's viewer ----------------------------------------------------
const pdf = Buffer.from('%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj 2 0 obj<</Type/Pages/Kids[]/Count 0>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n');
const form = new FormData();
form.append('file', new Blob([pdf], { type: 'application/pdf' }), 'report.pdf');
const login = await fetch(`${base}/api/login`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ email: 'alice@example.test', password: 'alicepass' }) });
const cookie = login.headers.get('set-cookie').split(';')[0];
const { csrf } = await login.json();
const up = await (await fetch(`${base}/api/uploads`, { method: 'POST', headers: { cookie, 'x-csrf-token': csrf }, body: form })).json();
await fetch(`${base}/api/send`, { method: 'POST', headers: { cookie, 'x-csrf-token': csrf, 'content-type': 'application/json' }, body: JSON.stringify({ to: 'bob@example.test', cc: '', bcc: '', subject: `pdf ${tag}`, text: 'see pdf', uploads: [up.id], keep: null, in_reply_to: null, references: [], reply_of: null, forward_of: null, draft: null }) });
await openMail(`pdf ${tag}`);
const openHref = await b.locator('.attachments a.open').getAttribute('href');
const res = await b.request.get(base + openHref);
check(res.headers()['content-type'] === 'application/pdf' && /^inline/.test(res.headers()['content-disposition']) && /sandbox/.test(res.headers()['content-security-policy']), 'Open serves the PDF inline, still sandboxed');

// ---- Advanced search ---------------------------------------------------------------------
await b.goto(base + '/mail?f=INBOX');
await b.click('button[aria-label="Search options"]');
await b.fill('.advanced label:has-text("From") input', 'alice');
await b.fill('.advanced label:has-text("Subject") input', `pdf ${tag}`);
await b.check('.advanced label:has-text("Has attachment") input');
await b.screenshot({ path: SHOTS + 'tools-search.png' });
await b.click('.advanced button:has-text("Search")');
await b.waitForSelector(`.rows li:has-text("pdf ${tag}")`);
check(decodeURIComponent(b.url()).includes('has:attachment'), 'search options build the query');

// ---- Download selected, folder export / import, hide a folder -----------------------------
await b.goto(`${base}/mail?f=INBOX&q=${encodeURIComponent(`${tag}`)}`);
await b.waitForSelector('.rows li button.row');
await b.locator('.rows li input.check').nth(0).check();
await b.locator('.rows li input.check').nth(1).check();
const [zipDl] = await Promise.all([b.waitForEvent('download'), b.click('a[aria-label="Download selected"]')]);
check(zipDl.suggestedFilename() === 'messages.zip', `selected messages download: ${zipDl.suggestedFilename()}`);
await bobApi('POST', '/api/folders/create', { parent: null, name: `Box ${tag}` });
await b.goto(base + '/mail?f=INBOX');
await b.waitForSelector(`nav li:has-text("Box ${tag}")`);
await b.hover(`nav li:has-text("Box ${tag}")`);
await b.click(`nav li:has-text("Box ${tag}") button[aria-label^="Folder actions"]`);
const [chooser] = await Promise.all([b.waitForEvent('filechooser'), b.click('[role=menuitem]:has-text("Import messages")')]);
await chooser.setFiles({ name: 'two.mbox', mimeType: 'application/mbox', buffer: Buffer.from(`From a@x Thu Jan  1 00:00:00 2026\nFrom: a@x\nSubject: imp1 ${tag}\nDate: Thu, 1 Jan 2026 00:00:00 +0000\n\none\n\nFrom b@x Thu Jan  1 00:00:00 2026\nFrom: b@x\nSubject: imp2 ${tag}\nDate: Thu, 1 Jan 2026 00:00:00 +0000\n\ntwo\n`) });
await b.waitForSelector('.toast:has-text("2 messages imported")');
await b.hover(`nav li:has-text("Box ${tag}")`);
await b.click(`nav li:has-text("Box ${tag}") button[aria-label^="Folder actions"]`);
const [mbox] = await Promise.all([b.waitForEvent('download'), b.click('[role=menuitem]:has-text("Export (mbox)")')]);
check(mbox.suggestedFilename() === `Box ${tag}.mbox`, `folder export: ${mbox.suggestedFilename()}`);
await b.hover(`nav li:has-text("Box ${tag}")`);
await b.click(`nav li:has-text("Box ${tag}") button[aria-label^="Folder actions"]`);
await b.click('[role=menuitem]:has-text("Hide from this list")');
await until(async () => (await b.locator(`nav li:has-text("Box ${tag}")`).count()) === 0, 'hidden folder leaves the list');
await b.goto(base + '/mail/settings?tab=folders');
await b.check(`.folders li:has-text("Box ${tag}") input[type=checkbox]`);
await b.click('a:has-text("Inbox")');
await b.waitForSelector(`nav li:has-text("Box ${tag}")`);
step('Settings → Folders shows it again');

// ---- Contacts vCard -------------------------------------------------------------------------
await b.goto(base + '/mail/settings?tab=contacts');
const [vc] = await Promise.all([b.waitForEvent('filechooser'), b.click('button:has-text("Import vCard")')]);
await vc.setFiles({ name: 'c.vcf', mimeType: 'text/vcard', buffer: Buffer.from(`BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Vera ${tag}\r\nEMAIL:vera${tag}@example.test\r\nEND:VCARD\r\n`) });
await b.waitForSelector(`.contacts li:has-text("vera${tag}@example.test")`);
const [vexp] = await Promise.all([b.waitForEvent('download'), b.click('a:has-text("Export all")')]);
check(vexp.suggestedFilename() === 'contacts.vcf', 'contacts export as vCard');

// ---- Auto sign-out (dave): idle past the limit, signed out with a note -----------------
const idle = await signIn('dave@example.test', 'davepass', { clock: true });
await idle.goto(base + '/mail/settings?tab=general');
await Promise.all([
  idle.waitForResponse((r) => r.url().endsWith('/api/prefs') && r.request().method() === 'POST'),
  idle.selectOption('label:has-text("Sign out after") select', '5')
]);
await idle.goto(base + '/mail?f=INBOX');
await idle.waitForSelector('nav li a');
await idle.clock.fastForward('06:00');
await idle.waitForURL((u) => u.pathname === '/login' && u.searchParams.get('idle') === '5', { timeout: 30000 }).catch(() => problems.push('auto sign-out did not happen'));
check((await idle.locator('.note:has-text("signed out after 5 minutes")').count()) === 1, 'idle sign-out explains itself');
await (await apiClient('dave@example.test', 'davepass'))('POST', '/api/prefs', {});

// ---- Change password (dave) ---------------------------------------------------------------
const d = await signIn('dave@example.test', 'davepass');
// The mail server reloads its accounts after a password change; requests in that moment get
// 503 (the app shows its reconnecting banner). Expected here.
d.removeAllListeners('console');
await d.goto(base + '/mail/settings?tab=password');
await d.fill('label:has-text("Current password") input', 'davepass');
await d.fill('label:has-text("New password (at") input', 'dave-new-password');
await d.fill('label:has-text("New password again") input', 'dave-new-password');
await d.screenshot({ path: SHOTS + 'tools-password.png' });
await d.click('button:has-text("Change password")');
await d.waitForSelector('.toast:has-text("Password changed")', { timeout: 20000 });
check(await until(async () => accepts('dave@example.test', 'dave-new-password'), 'the new password works', 60000), 'password changed on the mail server');
await d.reload();
await d.waitForSelector('nav li a');
step('this browser stays signed in');
execFileSync('docker', ['exec', 'webmail-dev-mail-1', 'setup', 'email', 'update', 'dave@example.test', 'davepass']);
// The mail server applies it within seconds; later suites sign in as dave.
await until(async () => accepts('dave@example.test', 'davepass'), "dave's password restored", 60000);
// …and the server has finished reloading: webmail reaches the mailbox again.
await until(async () => {
  try {
    const dv = await apiClient('dave@example.test', 'davepass');
    await dv('GET', '/api/folders');
    return true;
  } catch {
    return false;
  }
}, 'mail server back after the password change', 60000);

await browser.close();
pwApi.close();
for (const r of await bobApi('GET', '/api/contacts')) if (r.email.startsWith('vera')) await bobApi('DELETE', `/api/contacts/${r.id}`);
finish('tools', problems);

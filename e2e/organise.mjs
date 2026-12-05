// Organising mail, as Roundcube does it: sort orders, Archive, Not junk, quota, filters
// and the automatic reply (ManageSieve), new-mail alerts and contact groups.
import { BASE as base, EXPECTED_NOISE, SHOTS, apiClient, finish, launch, resetAll } from './lib.mjs';

const tag = Date.now() % 100000;
const problems = [];
const step = (s) => console.log('✓', s);
const check = (ok, what) => (ok ? step(what) : problems.push(what));
await resetAll();
const alice = await apiClient('alice@example.test', 'alicepass');
const send = (subject, text = 'hello') =>
  alice('POST', '/api/send', { to: 'bob@example.test', cc: '', bcc: '', subject, text, uploads: [], keep: null, in_reply_to: null, references: [], reply_of: null, forward_of: null, draft: null });

const browser = await launch();
const ctx = await browser.newContext({ viewport: { width: 1400, height: 860 } });
await ctx.grantPermissions(['notifications'], { origin: base });
// Record notifications instead of showing them; pretend the tab is in the background.
await ctx.addInitScript(() => {
  window.__notes = [];
  const Real = window.Notification;
  class Fake {
    constructor(title, opts) {
      window.__notes.push({ title, body: opts?.body ?? '' });
    }
    close() {}
    static get permission() {
      return Real.permission;
    }
    static requestPermission() {
      return Real.requestPermission();
    }
  }
  window.Notification = Fake;
  document.hasFocus = () => !window.__background;
});
const b = await ctx.newPage();
b.on('pageerror', (e) => problems.push(`pageerror: ${e.message}`));
b.on('console', (m) => m.type() === 'error' && !EXPECTED_NOISE.test(m.text()) && problems.push(`console: ${m.text()}`));
b.on('dialog', (d) => d.accept());
await b.goto(base + '/login');
await b.fill('input[type=email]', 'bob@example.test');
await b.fill('input[type=password]', 'bobpass');
await b.click('button[type=submit]');
await b.waitForURL('**/mail?f=INBOX');

const rowSubjects = () => b.locator('.rows li button.row .subject').allInnerTexts();
const s = (x) => `org${tag} ${x}`;
await send(s('Alpha'), 'short');
await send(s('Bravo'), 'big '.repeat(3000));
await send(s('Charlie'), 'mid '.repeat(200));
await b.fill('input[aria-label=Search]', `org${tag}`);
await b.press('input[aria-label=Search]', 'Enter');
for (let i = 0; i < 60 && (await rowSubjects()).length < 3; i++) {
  await b.waitForTimeout(500);
  await b.click('button[title=Refresh]');
}

// ---- Sort --------------------------------------------------------------------------------
const sortBy = async (label) => {
  await b.click('button[aria-label="Sort messages"]');
  await b.click(`[role=menuitemradio]:has-text("${label}")`);
  await b.waitForTimeout(600);
};
await b.click('button[aria-label="Sort messages"]');
await b.waitForSelector('[role=menu] >> text=Sort by');
await b.screenshot({ path: SHOTS + 'org-sort-menu.png' });
const checkedNow = await b.locator('[role=menuitemradio][aria-checked=true]').allInnerTexts();
check(checkedNow.some((t) => t.includes('Received')) && checkedNow.some((t) => t.includes('Newest first')), `default order ticked: ${checkedNow}`);
await b.keyboard.press('Escape');
await sortBy('Subject');
check(JSON.stringify(await rowSubjects()) === JSON.stringify([s('Alpha'), s('Bravo'), s('Charlie')]), `subject A→Z: ${await rowSubjects()}`);
check(await b.locator('.sort.on').count() === 1, 'sort button shows a non-default order');
await sortBy('Z to A');
check((await rowSubjects())[0] === s('Charlie'), `subject Z→A: ${await rowSubjects()}`);
await sortBy('Size');
check((await rowSubjects())[0] === s('Bravo'), `size, largest first: ${await rowSubjects()}`);
await b.reload();
await b.waitForSelector('.rows li button.row');
check((await rowSubjects())[0] === s('Bravo'), 'sort order is remembered after reload');
await sortBy('Received');
await sortBy('Newest first');
check(await b.locator('.sort.on').count() === 0, 'back to the default order');

// ---- Archive -----------------------------------------------------------------------------
await b.click(`.rows li button.row:has-text("${s('Alpha')}")`);
await b.waitForSelector('.reader h1, .reader .subject, iframe, .text');
await b.click('.reader button[title="Archive (e)"]');
await b.waitForSelector('.toast:has-text("Message archived")');
check(await b.locator('.toast:has-text("Message archived") button:has-text("Undo")').count() === 1, 'archive offers Undo');
await b.screenshot({ path: SHOTS + 'org-archived.png' });
await b.waitForSelector('nav a:has-text("Archive")');
step('Archive folder created on first use and listed');
check(!(await rowSubjects()).includes(s('Alpha')), 'archived message left the list');
await b.click('.toast:has-text("Message archived") button:has-text("Undo")');
await b.waitForSelector('.toast:has-text("Undone")');
await b.waitForSelector(`.rows li button.row:has-text("${s('Alpha')}")`);
step('Undo brings it back');
await b.click(`.rows li button.row:has-text("${s('Alpha')}")`);
await b.waitForTimeout(400);
await b.keyboard.press('e');
await b.waitForSelector('.toast:has-text("Message archived")');
step('e archives the open message');
await b.click('nav a:has-text("Archive")');
await b.waitForSelector(`.rows li button.row:has-text("${s('Alpha')}")`);
await b.click(`.rows li button.row:has-text("${s('Alpha')}")`);
await b.waitForTimeout(400);
check(await b.locator('.reader button[title="Archive (e)"]').count() === 0, 'no Archive button inside Archive');

// ---- Junk and Not junk -------------------------------------------------------------------
await b.click('nav a:has-text("Inbox")');
await b.waitForSelector(`.rows li button.row:has-text("${s('Bravo')}")`);
await b.click(`.rows li button.row:has-text("${s('Bravo')}")`);
await b.waitForTimeout(400);
await b.click('.reader button[title="Junk (!)"]');
await b.waitForSelector('.toast:has-text("marked as junk")');
await b.click('nav a:has-text("Junk")');
await b.waitForSelector(`.rows li button.row:has-text("${s('Bravo')}")`);
await b.click(`.rows li button.row:has-text("${s('Bravo')}")`);
await b.waitForTimeout(400);
check(await b.locator('.reader button:has-text("Not junk")').count() === 1, 'Not junk button inside Junk');
check(await b.locator('.reader button[title="Junk (!)"]').count() === 0, 'no Junk button inside Junk');
await b.screenshot({ path: SHOTS + 'org-junk-folder.png' });
await b.click('.reader button:has-text("Not junk")');
await b.waitForSelector('.toast:has-text("not junk")');
await b.click('nav a:has-text("Inbox")');
await b.waitForSelector(`.rows li button.row:has-text("${s('Bravo')}")`);
step('Not junk moves it back to Inbox');

// ---- Quota -------------------------------------------------------------------------------
const quota = await b.locator('nav .quota').innerText().catch(() => '');
check(/used/.test(quota), `storage shown in the sidebar: ${JSON.stringify(quota)}`);

// ---- Filters -----------------------------------------------------------------------------
await b.click('nav a:has-text("Settings")');
await b.click('.tabs a:has-text("Filters")');
await b.waitForSelector('text=No filters yet');
await b.click('button:has-text("New filter")');
await b.fill('label:has-text("Name") input', `Org ${tag}`);
await b.fill('input[aria-label=Value]', `org${tag}-filter`);
await b.selectOption('select[aria-label=Folder]', { label: 'Archive' });
await b.click('button:has-text("Add an action")');
await b.screenshot({ path: SHOTS + 'org-filter-editor.png', fullPage: true });
await b.click('button:has-text("Save filter")');
await b.waitForSelector('.toast:has-text("Filter saved")');
const desc = await b.locator('.filters li .sub').first().innerText();
check(desc.includes(`Subject contains “org${tag}-filter”`) && desc.includes('move to Archive') && desc.includes('mark as read'), `filter summary: ${desc}`);
await send(`org${tag}-filter report`);
await b.click('nav a:has-text("Archive")');
let filed = false;
for (let i = 0; i < 40 && !filed; i++) {
  filed = (await b.locator(`.rows li:has-text("org${tag}-filter report")`).count()) > 0;
  if (!filed) {
    await b.waitForTimeout(500);
    await b.click('button[title=Refresh]');
  }
}
check(filed, 'the filter filed new mail into Archive');
check(filed && (await b.locator(`.rows li.unread:has-text("org${tag}-filter report")`).count()) === 0, 'and marked it read');
await b.click('nav a:has-text("Settings")');
await b.click('.tabs a:has-text("Filters")');
await b.waitForSelector(`.filters li:has-text("Org ${tag}")`);
await b.click('.filters li input[role=switch]');
await b.waitForSelector('.toast:has-text("Filter turned off")');
check(await b.locator('.filters li .badge:has-text("Off")').count() === 1, 'switching a filter off marks it Off');
await b.click('.filters li button:has-text("Edit")');
await b.fill('label:has-text("Name") input', `Org renamed ${tag}`);
await b.click('button:has-text("Save filter")');
await b.waitForSelector(`.filters li:has-text("Org renamed ${tag}")`);
step('filter edited');
await b.click(`button[aria-label="Delete filter Org renamed ${tag}"]`);
await b.waitForSelector('text=No filters yet');
step('filter deleted');

// ---- Out of office -----------------------------------------------------------------------
await b.click('.tabs a:has-text("Out of office")');
await b.waitForSelector('text=Status:');
await b.check('label:has-text("Send an automatic reply") input');
await b.fill('label:has-text("Subject") input', 'Away');
await b.fill('label:has-text("Message") textarea', 'Back next week.');
await b.fill('label:has-text("First day") input', '2099-03-01');
await b.fill('label:has-text("Last day") input', '2099-03-08');
await b.click('form.editor button:has-text("Save")');
await b.waitForSelector('.toast:has-text("Automatic reply is on")');
const status = await b.locator('.status').innerText();
check(status.includes('Scheduled'), `scheduled reply status: ${status}`);
await b.screenshot({ path: SHOTS + 'org-vacation.png', fullPage: true });
await b.uncheck('label:has-text("Send an automatic reply") input');
await b.click('form.editor button:has-text("Save")');
await b.waitForSelector('.status:has-text("Off")');
step('automatic reply scheduled, then turned off');

// ---- New-mail alerts ---------------------------------------------------------------------
await b.click('.tabs a:has-text("General")');
await b.check('label:has-text("desktop notification") input');
await b.check('label:has-text("Play a sound") input');
await b.waitForTimeout(500);
await b.click('button:has-text("Test")');
check((await b.evaluate(() => window.__notes.length)) === 1, 'Test shows a notification');
await b.click('nav a:has-text("Inbox")');
await b.waitForSelector('.rows li button.row');
await b.evaluate(() => {
  window.__notes = [];
  window.__background = true;
});
// Inbox changes within 5 s of the user's own moves (Not junk above) count as theirs, not
// as new mail; let that window pass.
await b.waitForTimeout(5500);
await send(s('Delta alert'));
let note = null;
for (let i = 0; i < 40 && !note; i++) {
  await b.waitForTimeout(500);
  note = await b.evaluate(() => window.__notes[0] ?? null);
}
check(note && note.title.includes('alice') && note.body.includes(s('Delta alert')), `new mail notification: ${JSON.stringify(note)}`);
await b.evaluate(() => (window.__background = false));

// ---- Contact groups ----------------------------------------------------------------------
await b.click('nav a:has-text("Contacts")');
for (const [n, e] of [['Gina', `gina${tag}@example.test`], ['Hal', `hal${tag}@example.test`]]) {
  await b.fill('form.add input[aria-label=Name]', n);
  await b.fill('form.add input[aria-label=Email]', e);
  await b.click('form.add button:has-text("Add")');
  await b.waitForSelector(`.contacts li:has-text("${e}")`);
}
await b.click('button:has-text("+ New group")');
await b.fill('input[aria-label="Group name"]', `Team${tag}`);
await b.click('button:has-text("Create")');
await b.waitForSelector(`.chip.on:has-text("Team${tag}")`);
check((await b.locator('.contacts li.empty').count()) === 1, 'a new group starts empty');
await b.click('.chip:has-text("All contacts")');
for (const n of ['Gina', 'Hal']) {
  await b.click(`button[aria-label="Groups for ${n}"]`);
  await b.click(`[role=menuitemradio]:has-text("Team${tag}")`);
  await b.waitForSelector(`.toast:has-text("Added to Team${tag}")`);
}
await b.click(`.chip:has-text("Team${tag}")`);
check((await b.locator('.contacts li:not(.empty)').count()) === 2, 'group shows its two members');
await b.screenshot({ path: SHOTS + 'org-group.png' });
await b.click('button:has-text("Write to group")');
await b.waitForURL('**/mail/compose**');
const to = await b.inputValue('input[aria-label=To]');
check(to.includes(`gina${tag}@example.test`) && to.includes(`hal${tag}@example.test`), `Write to group fills To: ${to}`);
await b.fill('input[aria-label=To]', '');
await b.locator('input[aria-label=To]').pressSequentially(`Team${tag}`.slice(0, 6), { delay: 30 });
await b.waitForSelector('[role=listbox] li:has-text("Group")');
await b.screenshot({ path: SHOTS + 'org-group-autocomplete.png' });
await b.keyboard.press('Enter');
const to2 = await b.inputValue('input[aria-label=To]');
check(to2.includes(`gina${tag}@example.test`) && to2.includes(`hal${tag}@example.test`), `picking the group adds every member: ${to2}`);

// ---- Phone -------------------------------------------------------------------------------
await b.setViewportSize({ width: 390, height: 844 });
await b.goto(base + '/mail/settings?tab=filters');
await b.waitForSelector('text=No filters yet');
await b.click('button:has-text("New filter")');
const overflow = await b.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
check(overflow <= 0, `filter editor fits a phone (overflow ${overflow}px)`);
await b.screenshot({ path: SHOTS + 'org-phone-filter.png', fullPage: true });

await browser.close();
await resetAll();
finish('organise', problems);

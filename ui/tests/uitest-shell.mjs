// App shell: Graphite theme and VIEW choices (theme, accent, density, rail, task panel), quick access toolbar, title-bar search,
// breadcrumbs, health banner, status-bar task progress, task panel with Cancel, notification center, toasts with Undo, first-run tour.
// Run the app with a fresh RHYPER_HOME / RHYPER_RUNTIME / RHYPER_WEBVIEW_DATA (see README): the tour shows only on a first run.
import { writeFileSync, mkdtempSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
setTimeout(() => { console.log("TIMEOUT: test hung"); process.exit(2); }, 5 * 60 * 1000);
const VM = "uitest-shell";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pages = await (await fetch(`http://127.0.0.1:${process.env.RHYPER_DEVTOOLS_PORT || 9333}/json`)).json();
const ws = new WebSocket(pages.find((p) => p.type === "page").webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let id = 0;
const pending = new Map();
ws.onmessage = (m) => { const d = JSON.parse(m.data); pending.get(d.id)?.(d); };
const send = (method, params) => new Promise((r) => { pending.set(++id, r); ws.send(JSON.stringify({ id, method, params })); });
async function js(expr) {
  const d = await send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
  if (d.result.exceptionDetails) throw new Error(d.result.exceptionDetails.exception?.description);
  return d.result.result.value;
}
let failed = 0;
const check = (name, ok, info = "") => { console.log(`${ok ? "PASS" : "FAIL"}  ${name}${ok ? "" : "  " + JSON.stringify(info)}`); if (!ok) failed++; };
const until = async (cond, ms = 30000) => { const end = Date.now() + ms; while (Date.now() < end) { if (await (typeof cond === "function" ? cond() : js(cond))) return true; await sleep(300); } return false; };
const row = (n) => `[...document.querySelectorAll('#rows tr')].find(r => r.cells[0].textContent === ${JSON.stringify(n)})`;
const qat = (a) => js(`document.querySelector('[data-qat="${a}"]').disabled`);
const notes = () => js(`rhyperUI.notifications().map(n => n.level + ':' + n.text)`);
async function shot(file) {
  await send("Emulation.setDeviceMetricsOverride", { width: 1920, height: 1080, deviceScaleFactor: 1, mobile: false });
  await sleep(600);
  const s = await send("Page.captureScreenshot", { format: "png" });
  writeFileSync(file, Buffer.from(s.result.data, "base64"));
  await send("Emulation.clearDeviceMetricsOverride", {});
  console.log(`      screenshot ${file}`);
}
const out = process.env.RHYPER_SHOTS || tmpdir();

// First run: the tour (fresh WebView profile)
check("tour shows on first run", await until(`document.getElementById('tour')?.dataset.step === '1'`, 8000));
check("tour step 1 points at New VM", await js(`document.querySelector('.tourring') !== null && document.getElementById('tour-title').textContent === 'Create your first VM'`));
await js(`document.querySelector('#tour .next').click()`);
check("tour Next goes to step 2 of 5", await js(`document.getElementById('tour').dataset.step === '2' && /Step 2 of 5/.test(document.getElementById('tour').textContent)`));
await js(`document.querySelector('#tour .skip').click()`);
check("Skip tour closes it", await js(`!document.getElementById('tour') && !document.querySelector('.tourring')`));
await js(`location.reload()`); await sleep(3000);
await until(`document.querySelectorAll('#rows tr').length > 0`);
await sleep(1200);
check("tour shown only once", await js(`!document.getElementById('tour') && localStorage.getItem('rhyper.tourDone') === '1'`));
await js(`window.confirm = () => true`);

// Theme defaults and VIEW choices
check("Graphite is the default accent", await js(`getComputedStyle(document.querySelector('.titlebar')).backgroundColor === 'rgb(47, 59, 74)'`));
check("light theme by default", await js(`!document.documentElement.classList.contains('dark')`));
check("ribbon tabs sit in the title bar", await js(`!!document.querySelector('.titlebar .tabs .tab[data-ribbon=home]')`));
await js(`document.querySelector('.tab[data-ribbon=view]').click()`);
const pref = (p) => `document.querySelector('[data-pref="${p}"]')`;
check("VIEW: Theme, Accent, Density, Shell groups", await js(`['Theme','Accent','Density','Shell'].every(g => [...document.querySelectorAll('#ribbon-view .glabel')].some(l => l.textContent === g))`));
await js(`${pref("theme:dark")}.click()`);
check("Dark theme applies and is saved", await js(`document.documentElement.classList.contains('dark') && localStorage.getItem('rhyper.theme') === 'dark' && ${pref("theme:dark")}.getAttribute('aria-pressed') === 'true'`));
check("Dark theme: dark background", await js(`getComputedStyle(document.body).backgroundColor === 'rgb(18, 23, 30)'`));
await js(`${pref("accent:Teal")}.click()`);
check("Accent Teal applies and is saved", await js(`getComputedStyle(document.querySelector('.titlebar')).backgroundColor === 'rgb(15, 110, 102)' && localStorage.getItem('rhyper.accent') === 'Teal'`));
await js(`${pref("density:Compact")}.click()`);
check("Density Compact applies and is saved", await js(`document.documentElement.classList.contains('compact') && localStorage.getItem('rhyper.density') === 'Compact'`));
await js(`location.reload()`); await sleep(3000);
await js(`window.confirm = () => true`);
check("choices survive a reload", await js(`document.documentElement.classList.contains('dark') && document.documentElement.classList.contains('compact') && getComputedStyle(document.querySelector('.titlebar')).backgroundColor === 'rgb(15, 110, 102)'`));
await js(`document.querySelector('.tab[data-ribbon=view]').click()`);
await js(`${pref("theme:light")}.click(); ${pref("accent:Graphite")}.click(); ${pref("density:Normal")}.click()`);
check("back to Light Graphite Normal", await js(`!document.documentElement.classList.contains('dark') && !document.documentElement.classList.contains('compact') && getComputedStyle(document.querySelector('.titlebar')).backgroundColor === 'rgb(47, 59, 74)'`));

// Icon rail
await js(`${pref("rail")}.click()`);
check("Nav rail on: rail shown, section list hidden", await js(`getComputedStyle(document.getElementById('rail')).display !== 'none' && getComputedStyle(document.querySelector('.sections')).display === 'none'`));
check("rail buttons: icon-only with tooltip and label", await js(`[...document.querySelectorAll('#rail button')].every(b => b.title && b.getAttribute('aria-label') === b.title)`));
await js(`document.querySelector('#rail button[data-view=switches]').click()`);
check("rail switches the view", await until(`view === 'switches' && document.querySelector('#rail button[data-view=switches]').getAttribute('aria-current') === 'page'`, 5000));
await js(`document.querySelector('#rail button[data-view=machines]').click()`);
await js(`${pref("rail")}.click()`);
check("Nav rail off", await js(`getComputedStyle(document.getElementById('rail')).display === 'none' && localStorage.getItem('rhyper.rail') === '0'`));

// Status bar toggle still hides app.js's #status (and the shell's bar)
await js(`document.getElementById('toggle-status').click()`);
check("status bar toggles off", await js(`getComputedStyle(document.getElementById('status')).display === 'none' && getComputedStyle(document.getElementById('statusbar')).display === 'none'`));
await js(`document.getElementById('toggle-status').click()`);
await js(`document.querySelector('.tab[data-ribbon=home]').click()`);

// Title-bar search: palette hook, else the grid search
// machines.js always provides the palette: the real one opens, then the fallback runs without it
await js(`document.getElementById('gsearch').click()`);
check("search opens the machines palette", await until(`typeof rhyperUI.openPalette === 'function' && document.activeElement?.closest('[role=dialog], dialog, .palette, #palette') && document.activeElement !== document.getElementById('search')`, 3000));
await js(`document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`);
await js(`window.__realPal = rhyperUI.openPalette; delete rhyperUI.openPalette; document.getElementById('gsearch').click()`);
check("search without a palette focuses the grid search", await js(`document.activeElement === document.getElementById('search')`));
await js(`window.__pal = 0; rhyperUI.openPalette = () => { window.__pal++; }`);
await js(`document.getElementById('gsearch').click(); window.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', ctrlKey: true }))`);
check("search and Ctrl+K open the palette when it exists", await js(`window.__pal === 2`));
await js(`rhyperUI.openPalette = window.__realPal`);

// Notifications API, toast with action, center
const n0 = (await notes()).length;
await js(`window.__act = 0; rhyperUI.notify('warn', 'shell test warning', { label: 'Act', fn: () => window.__act++ })`);
check("notify: toast with action button", await js(`[...document.querySelectorAll('.toast')].some(t => t.textContent.includes('shell test warning') && [...t.querySelectorAll('button')].some(b => b.textContent === 'Act'))`));
await js(`[...document.querySelectorAll('.toast button')].find(b => b.textContent === 'Act').click()`);
check("toast action runs", await js(`window.__act === 1`));
check("bell shows an unread count", await js(`+document.querySelector('#bell .n').textContent >= 1 && !document.querySelector('#bell .n').hidden`));
await js(`document.getElementById('bell').click()`);
check("bell opens the notification center", await until(`document.getElementById('nc').classList.contains('open') && document.getElementById('bell').getAttribute('aria-expanded') === 'true'`, 3000));
check("center lists the notification", await js(`document.querySelector('#nc li').textContent.includes('shell test warning')`) && (await notes()).length === n0 + 1);
check("unread count cleared", await js(`document.querySelector('#bell .n').hidden`));
await js(`document.querySelector('#nc h2 button').click()`);
check("Clear all empties it", (await notes()).length === 0);
await js(`document.body.click()`);
check("click outside closes it", await js(`!document.getElementById('nc').classList.contains('open')`));

// Task registry: progress in the status bar, task panel, Cancel
await js(`${pref("tasks")}.click()`);
check("Task panel on", await js(`getComputedStyle(document.getElementById('tasks')).display !== 'none'`));
await js(`window.__cancel = 0; void rhyperUI.task('Shell test task', new Promise(() => {}), { cancel: () => { window.__cancel++; } }).catch(() => {})`);
check("running task shows progress in the status bar", await js(`!document.getElementById('st-task').hidden && document.getElementById('st-task').textContent.includes('Shell test task') && !!document.querySelector('#st-task .pbar.indet')`));
const cancel = `[...document.querySelectorAll('#tasks .tr')].find(r => r.textContent.includes('Shell test task'))?.querySelector('button')`;
check("task panel row with Cancel", await js(`${cancel}?.textContent === 'Cancel'`));
await js(`${cancel}.click()`);
check("Cancel calls the task's cancel", await js(`window.__cancel === 1`));
await js(`rhyperUI.task('Shell ok task', Promise.resolve(1))`);
check("finished task: Done and a success notification", await until(async () => (await notes()).includes("success:Shell ok task: done")));
await js(`rhyperUI.task('Shell bad task', Promise.reject('boom')).catch(() => {})`);
check("failed task: error notification", await until(async () => (await notes()).some((n) => n === "error:Shell bad task failed: boom")));

// Health banner: real data (host memory from host_health), shown and dismissed
await js(`rhyperUI.checkHealth()`);
check("daemon connected in the status bar", await until(`document.getElementById('st-daemon').textContent === 'daemon connected'`, 10000));
const mem = await js(`rhyper('host_health').then(h => JSON.parse(h).memory)`);
check("host_health reports host memory", mem && mem.commit_limit_mb > 0 && mem.committed_mb > 0, mem);
check("banner matches the real condition", (await js(`document.getElementById('banner').hidden`)) === !(mem.committed_mb / mem.commit_limit_mb > 0.85));
await js(`window.__ht = rhyperUI.healthText; rhyperUI.healthText = () => ['Host memory 91% committed.', 'web has checkpoints older than 30 days.']; rhyperUI.checkHealth()`);
check("banner shows the conditions", await until(`!document.getElementById('banner').hidden && document.getElementById('banner').textContent.includes('91% committed')`, 5000));
await js(`document.querySelector('#banner .x').click()`);
check("banner can be dismissed", await js(`document.getElementById('banner').hidden`));
await js(`rhyperUI.checkHealth()`); await sleep(500);
check("dismissed banner stays hidden for the same conditions", await js(`document.getElementById('banner').hidden`));
await js(`rhyperUI.healthText = window.__ht; sessionStorage.removeItem('rhyper.bannerDismissed'); rhyperUI.checkHealth()`);

// A real VM through the QAT: Start (task + status bar), Checkpoint, Stop; Delete with Undo
const dir = mkdtempSync(join(tmpdir(), "rhyper-uishell-"));
const disk = join(dir, "blank.vhd");
try {
  await js(`rhyper('disk_create', { path: ${JSON.stringify(disk)}, size_gb: 1, format: 'vhd' })`);
  check("disk compact runs as a task", await js(`rhyperUI.task('Compact blank.vhd', rhyper('disk_compact', { path: ${JSON.stringify(disk)} })).then(() => true, e => String(e))`) === true);
  check("compact shows Done in the task panel", await js(`[...document.querySelectorAll('#tasks .tr')].some(r => r.textContent.includes('Compact blank.vhd') && r.textContent.includes('Done'))`));
  await js(`rhyper('vm_create', { name: '${VM}', memory_mb: 256, disk: ${JSON.stringify(disk)}, firmware: 'bios' }).then(() => refresh())`);
  await until(`${row(VM)} !== undefined`, 10000);
  await js(`select(null)`);
  check("QAT: nothing selected, all off", (await qat("start")) && (await qat("stop")) && (await qat("checkpoint")));
  check("QAT buttons are icon-only with tooltip and aria-label", await js(`[...document.querySelectorAll('[data-qat]')].every(b => b.title && b.getAttribute('aria-label') && !b.textContent.trim())`));
  await js(`${row(VM)}.click()`);
  check("breadcrumbs end in the selected VM", await js(`document.querySelector('#crumbs b').textContent === '${VM}' && document.getElementById('crumbs').textContent.startsWith('This computer')`));
  check("QAT: stopped VM: Start and Checkpoint on, Stop off", !(await qat("start")) && !(await qat("checkpoint")) && (await qat("stop")));
  await js(`document.querySelector('[data-qat=checkpoint]').click()`);
  check("QAT Checkpoint opens the checkpoints dialog", await until(`document.getElementById('cp').open`, 5000));
  await js(`document.getElementById('cp-close').click()`);

  await js(`document.querySelector('[data-qat=start]').click()`);
  check("Start shows a running task", await until(`rhyperUI.tasks().some(t => t.label === 'Start ${VM}')`, 3000));
  check("Start: success notification", await until(async () => (await notes()).includes(`success:Start ${VM}: done`), 30000), await notes());
  check("QAT: running VM: Stop on", await until(async () => !(await qat("stop")), 10000));
  await shot(join(out, "shell-light-graphite.png"));
  await js(`document.querySelector('[data-qat=stop]').click()`);
  check("Stop: success notification", await until(async () => (await notes()).includes(`success:Stop ${VM}: done`), 30000), await notes());
  await until(async () => !(await qat("start")), 10000);

  // Delete: Undo inside the window keeps the VM
  await js(`document.querySelector('.rb[data-act=delete]').click()`);
  check("Delete waits in an undo window", await until(`[...document.querySelectorAll('.toast')].some(t => t.textContent.includes('Delete ${VM}'))`, 3000));
  await js(`[...document.querySelectorAll('.toast')].find(t => t.textContent.includes('Delete ${VM}')).querySelector('button').click()`);
  check("Undo: notification", await until(async () => (await notes()).includes(`info:Delete ${VM}: undone`), 3000));
  await refreshWait();
  check("Undo: VM kept", await js(`${row(VM)} !== undefined`));
  // Delete commits after the window
  await js(`${row(VM)}.click(); document.querySelector('.rb[data-act=delete]').click()`);
  check("Delete commits after the window", await until(async () => (await notes()).includes(`success:Delete ${VM}: done`), 15000), await notes());
  check("VM gone", await until(`${row(VM)} === undefined`, 5000));

  // notification center and dark screenshot for review
  await js(`document.getElementById('bell').click()`);
  await sleep(400);
  await shot(join(out, "shell-notifications.png"));
  await js(`document.getElementById('bell').click()`);
  await js(`document.querySelector('[data-pref="theme:dark"]').click(); document.getElementById('newdisk').click()`);
  await shot(join(out, "shell-dark-dialog.png"));
  check("dark: dialogs use the dark background", await js(`getComputedStyle(document.getElementById('newdisk-dlg')).backgroundColor === 'rgb(18, 23, 30)'`));
  await js(`document.getElementById('newdisk-cancel').click(); document.querySelector('[data-pref="theme:light"]').click()`);
} finally {
  await js(`rhyper('vm_stop', { name: '${VM}' }).catch(() => {}).then(() => rhyper('vm_delete', { name: '${VM}' })).catch(() => {})`);
  await js(`${pref("tasks")}.getAttribute('aria-pressed') === 'true' && ${pref("tasks")}.click()`);
}
async function refreshWait() { await js(`refresh()`); await sleep(300); }

console.log(failed ? `\n${failed} FAILED` : "\nALL PASSED");
ws.close();
process.exit(failed ? 1 : 0);

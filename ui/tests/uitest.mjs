// Drives the running rhyper UI over CDP (WebView2 --remote-debugging-port=9333).
setTimeout(() => { console.log("TIMEOUT: test hung"); process.exit(2); }, 8 * 60 * 1000);
import { execFileSync } from "node:child_process";

const T = "rhyper-test";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pages = await (await fetch(`http://127.0.0.1:${process.env.RHYPER_DEVTOOLS_PORT || 9333}/json`)).json();
const ws = new WebSocket(pages.find((p) => p.type === "page").webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let id = 0;
const pending = new Map();
ws.onmessage = (m) => { const d = JSON.parse(m.data); pending.get(d.id)?.(d); };
async function js(expr) {
  const d = await new Promise((r) => { pending.set(++id, r); ws.send(JSON.stringify({ id, method: "Runtime.evaluate", params: { expression: expr, awaitPromise: true, returnByValue: true } })); });
  if (d.result.exceptionDetails) throw new Error(d.result.exceptionDetails.exception?.description);
  return d.result.result.value;
}
function wslList() {
  const out = execFileSync("wsl.exe", ["-l", "-v"]).toString("utf16le").replace(/\0/g, "");
  return Object.fromEntries(out.split(/\r?\n/).slice(1).map((l) => l.trim()).filter(Boolean).map((l) => {
    const def = l.startsWith("*"); const [name, state] = l.replace("*", "").trim().split(/\s+/);
    return [name, { state, def }];
  }));
}
let failed = 0;
function check(name, ok, info = "") { console.log(`${ok ? "PASS" : "FAIL"}  ${name}${ok ? "" : "  " + info}`); if (!ok) failed++; }
async function until(fn, ms = 30000) { const end = Date.now() + ms; while (Date.now() < end) { if (await fn()) return true; await sleep(500); } return false; }
const rows = () => js(`[...document.querySelectorAll('#rows tr:not(.empty)')].map(r => r.cells[0].textContent)`);
const click = (sel) => js(`document.querySelector(${JSON.stringify(sel)}).click()`);
const selectRow = (n) => js(`[...document.querySelectorAll('#rows tr')].find(r => r.cells[0].textContent === ${JSON.stringify(n)}).click()`);
const btn = (a) => js(`document.querySelector('.rb[data-act="${a}"]').disabled`);
const confirmReturns = (v) => js(`window.__confirms = []; window.confirm = (m) => { window.__confirms.push(m); return ${v}; }`);
const reload = () => js(`refresh()`);
const termText = () => js(`(() => { const b = dock?.term?.buffer.active; if (!b) return ''; let s = ''; for (let i = 0; i < b.length; i++) s += b.getLine(i).translateToString(true) + '\\n'; return s; })()`);
const typeInTerm = (text) => js(`dock.term.input(${JSON.stringify(text)}, true)`);
const cdp = (method, params = {}) => new Promise((r) => { pending.set(++id, r); ws.send(JSON.stringify({ id, method, params })); });
// Real keystrokes through the browser input pipeline (not synthetic DOM events).
async function termKey(key, opts = {}) {
  await js(`dock.term.focus()`);
  const modifiers = (opts.ctrlKey ? 2 : 0) | (opts.shiftKey ? 8 : 0);
  const k = key.toLowerCase(), code = "Key" + key.toUpperCase(), vk = key.toUpperCase().charCodeAt(0);
  await cdp("Input.dispatchKeyEvent", { type: "rawKeyDown", modifiers, key: opts.shiftKey ? key.toUpperCase() : k, code, windowsVirtualKeyCode: vk, nativeVirtualKeyCode: vk });
  await cdp("Input.dispatchKeyEvent", { type: "keyUp", modifiers, key: opts.shiftKey ? key.toUpperCase() : k, code, windowsVirtualKeyCode: vk, nativeVirtualKeyCode: vk });
}


await js(`location.reload()`); await sleep(3000); // start from a fresh page

// Listing
await reload();
let r = await rows();
check("grid lists all WSL distros", ["Ubuntu", "docker-desktop", T].every((n) => r.includes(n)), r);
check("status bar counts machines", /3 machines, \d running/.test(await js(`document.getElementById('status').textContent`)));
check("default column marks Ubuntu", await js(`[...document.querySelectorAll('#rows tr')].find(r => r.cells[0].textContent === 'Ubuntu').cells[5].textContent === 'Yes'`));
check("every WSL distro shown as protected", await js(`[...document.querySelectorAll('#rows tr')].find(r => r.cells[0].textContent === 'docker-desktop').cells[6].textContent === 'Yes'`));

// Tree filter
await js(`[...document.querySelectorAll('#tree div')].find(d => d.textContent.startsWith('rhyper machines')).click()`);
check("tree: rhyper machines shows empty state", (await rows()).length === 0 && await js(`!!document.querySelector('#rows .empty')`));
await js(`[...document.querySelectorAll('#tree div')].find(d => d.textContent.startsWith('WSL distributions')).click()`);
check("tree: WSL distributions shows 3", (await rows()).length === 3);
check("tree: count label (3)", await js(`[...document.querySelectorAll('#tree div')].some(d => d.textContent === 'WSL distributions(3)')`));
await js(`[...document.querySelectorAll('#tree div')].find(d => d.textContent.startsWith('All machines')).click()`);

// Search
await js(`{ const s = document.getElementById('search'); s.value = 'TEST'; s.dispatchEvent(new Event('input')) }`);
r = await rows();
check("search filters case-insensitively", r.length === 1 && r[0] === T, r);
await js(`{ const s = document.getElementById('search'); s.value = ''; s.dispatchEvent(new Event('input')) }`);

// Sort
const first = (await rows())[0];
await click(`th[data-sort="name"]`);
const flipped = await rows();
check("sort: clicking NAME reverses order", flipped[flipped.length - 1] === first && await js(`document.querySelector('th[data-sort=name]').getAttribute('aria-sort') === 'descending'`));
await click(`th[data-sort="name"]`);

// Selection + enabled state. The shared test distro may be up from another run: stop it first and wait.
await until(async () => { execFileSync("wsl.exe", ["--terminate", T]); await reload(); return await js(`[...document.querySelectorAll('#rows tr')].find(r => r.cells[0].textContent === ${JSON.stringify(T)})?.textContent.includes('Stopped')`); }, 30000);
await selectRow(T);
check("selection shows MACHINE context tab", await js(`!document.getElementById('ctx-tab').hidden`));
check("stopped distro: Start on, Stop off, Delete off (protected)", !(await btn("start")) && (await btn("stop")) && (await btn("delete")));
await selectRow("docker-desktop");
check("docker-desktop: Delete disabled", await btn("delete"));
await selectRow("Ubuntu");
check("default distro: Set default disabled", await btn("default"));
check("Checkpoint disabled, New VM enabled in Machines", (await btn("checkpoint")) && !(await btn("new")));

// MACHINE contextual ribbon: a WSL row gets only its WSL actions, and they work
const ctxActs = () => js(`[...document.querySelectorAll('#ribbon-ctx .rb[data-act]')].map(b => b.dataset.act).sort()`);
const homeEnabled = () => js(`[...document.querySelectorAll('#ribbon-home .rb[data-act]')].filter(b => !b.disabled && b.dataset.act !== 'new').map(b => b.dataset.act).sort()`);
await selectRow(T);
await click(`#ctx-tab`);
check("MACHINE tab opens its own ribbon", await js(`!document.getElementById('ribbon-ctx').hidden && document.getElementById('ribbon-home').hidden && document.getElementById('ctx-tab').classList.contains('active')`));
let ca = await ctxActs();
check("WSL ctx ribbon: the selection's enabled actions only", JSON.stringify(ca) === JSON.stringify(await homeEnabled()), [ca, await homeEnabled()]);
check("WSL ctx ribbon: Start, no Stop/Delete, no rhyper-only actions", ca.includes("start") && !ca.includes("stop") && !ca.includes("delete") && !ca.some((a) => ["settings", "checkpoint", "console", "pause", "resume", "new"].includes(a)), ca);

// Start (MACHINE ribbon) + keep-alive
await click(`#ribbon-ctx .rb[data-act="start"]`);
check("Start: distro running", await until(() => wslList()[T]?.state === "Running"));
check("WSL ctx ribbon rebuilds: Stop instead of Start", await until(async () => { await reload(); const a = await ctxActs(); return a.includes("stop") && !a.includes("start"); }, 15000), await ctxActs());
await js(`select(null)`);
check("selecting nothing returns to HOME", await until(() => js(`document.getElementById('ctx-tab').hidden && !document.getElementById('ribbon-home').hidden && document.getElementById('ribbon-ctx').hidden`), 5000));
await selectRow(T);
await sleep(20000);
check("Start: still running after 20s (keep-alive)", wslList()[T]?.state === "Running");
await reload();
console.log("  debug:", JSON.stringify(await js(`({ selected, n: rows.length, sel: rows.find(r => r.id === selected) })`)));
check("Start: grid shows Running, Stop enabled", !(await btn("stop")) && await btn("start"));

// Restart (ribbon, confirm accepted)
await confirmReturns(true);
await click(`.rb[data-act="restart"]`);
await sleep(1500);
check("Restart: asked for confirmation", (await js(`window.__confirms.length`)) === 1);
check("Restart: running again", await until(() => wslList()[T]?.state === "Running"));

// Stop via context menu
await confirmReturns(true);
await js(`[...document.querySelectorAll('#rows tr')].find(r => r.cells[0].textContent === '${T}').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 300, clientY: 300 }))`);
check("context menu opens", await js(`!document.getElementById('ctxmenu').hidden`));
check("context menu: Start greyed while running", await js(`document.querySelector('#ctxmenu [data-act=start]').classList.contains('disabled')`));
await js(`document.querySelector('#ctxmenu [data-act=stop]').click()`);
check("Stop (context menu): distro stopped", await until(() => wslList()[T]?.state === "Stopped"));
await js(`document.body.click()`);
check("context menu closes on outside click", await js(`document.getElementById('ctxmenu').hidden`));
await js(`document.querySelector('#rows tr').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 300, clientY: 300 }))`);
await js(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))`);
check("context menu closes on Escape", await js(`document.getElementById('ctxmenu').hidden`));

// Set default, then restore Ubuntu through the UI
await reload(); await selectRow(T);
await click(`.rb[data-act="default"]`);
check("Set default: rhyper-test is default", await until(() => wslList()[T]?.def));
await reload(); await selectRow("Ubuntu");
await click(`.rb[data-act="default"]`);
check("Set default: Ubuntu restored", await until(() => wslList().Ubuntu?.def));

// Terminal: double-click opens an inline terminal in the app (no new window)
const savedClip = await js(`invoke('clipboard_read').catch(() => '')`);
const winsBefore = execFileSync("powershell.exe", ["-NoProfile", "-c", "(Get-Process | ? MainWindowTitle -like '*rhyper-test*').Count"]).toString().trim();
await reload();
await js(`[...document.querySelectorAll('#rows tr')].find(r => r.cells[0].textContent === '${T}').dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))`);
check("Terminal: dock opens inline", await js(`!document.getElementById('dock').hidden && !!document.querySelector('#term .xterm')`));
check("Terminal: titled with distro", await js(`document.getElementById('dock-title').textContent === 'Terminal: ${T}'`));
check("Terminal: session opened", await until(() => js(`!!dock?.sid`), 15000));
await typeInTerm("echo rhyper-$((40+2))\r");
check("Terminal: command runs and output shows", await until(async () => (await termText()).includes("rhyper-42"), 15000), (await termText()).slice(-300));
check("Terminal: no extra window opened", execFileSync("powershell.exe", ["-NoProfile", "-c", "(Get-Process | ? MainWindowTitle -like '*rhyper-test*').Count"]).toString().trim() === winsBefore);
const sizeOf = async () => js(`dock.term.rows + " " + dock.term.cols`);
await typeInTerm("stty size\r");
const s1 = await sizeOf();
check("Terminal: shell size matches the terminal", await until(async () => (await termText()).includes(s1), 10000), [s1, (await termText()).slice(-120)]);
await js(`document.getElementById('toggle-pane').click()`);  // hide inventory pane: terminal gets wider
await sleep(800);
const s2 = await sizeOf();
await typeInTerm("stty size\r");
check("Terminal: layout change resizes the shell", s2 !== s1 && await until(async () => (await termText()).includes(s2), 10000), [s1, s2]);
await js(`document.getElementById('toggle-pane').click()`);

// Clipboard in the terminal
await js(`dock.term.selectAll()`);
await termKey("C", { ctrlKey: true, shiftKey: true });
await sleep(500);
check("Terminal clipboard: Ctrl+Shift+C copies selection", (await js(`invoke('clipboard_read')`)).includes("rhyper-42"));
await js(`invoke('clipboard_write', { text: 'echo pasted-$((1+1))' })`);
await termKey("v", { ctrlKey: true });
await sleep(500);
await typeInTerm("\r");
check("Terminal clipboard: Ctrl+V pastes into the shell", await until(async () => (await termText()).includes("pasted-2"), 10000), (await termText()).slice(-200));
check("Terminal clipboard: Ctrl+V pastes exactly once", ((await termText()).match(/echo pasted-/g) || []).length === 1, (await termText()).slice(-200));
await js(`invoke('clipboard_write', { text: 'echo right-$((2+3))' })`);
await js(`dock.term.clearSelection(); document.getElementById('term').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))`);
await sleep(500);
await typeInTerm("\r");
check("Terminal clipboard: right-click pastes", await until(async () => (await termText()).includes("right-5"), 10000));
await js(`document.getElementById('dock-copy').click()`);
await sleep(500);
check("Terminal: Copy all copies the whole buffer", (await js(`invoke('clipboard_read')`)).includes("right-5"));
await typeInTerm("sleep 30\r");
await sleep(800);
await js(`dock.term.clearSelection()`);
await termKey("c", { ctrlKey: true });  // no selection: xterm sends ^C to the shell
await typeInTerm("echo after-$((3*3))\r");
check("Terminal: Ctrl+C without selection interrupts", await until(async () => (await termText()).includes("after-9"), 8000), (await termText()).slice(-200));

const sessions = () => +execFileSync("powershell.exe", ["-NoProfile", "-c", `(Get-CimInstance Win32_Process -Filter "Name='wsl.exe'" | ? CommandLine -like '*${T} --cd*').Count`]).toString().trim();
check("Terminal: shell process exists while open", sessions() >= 1);
await js(`document.getElementById('dock-close').click()`);
check("Terminal: closing the dock ends the session", await until(async () => sessions() === 0, 10000));
await js(`invoke('clipboard_write', { text: ${JSON.stringify(savedClip)} })`);

// Delete: refused for every WSL distro, in the UI and in the backend
await reload(); await selectRow(T);
await js(`document.querySelector('#rows tr.sel').dispatchEvent(new KeyboardEvent('keydown', { key: 'Delete', bubbles: true }))`);
await sleep(1500);
check("Delete key on protected distro does nothing", !!wslList()[T]);
for (const n of [T, "Ubuntu", "docker-desktop"]) {
  const refusal = await js(`invoke('wsl_action', { name: '${n}', action: 'delete' }).then(() => 'deleted', (e) => String(e))`);
  check(`Backend refuses deleting ${n}`, /protected WSL distribution/.test(refusal) && !!wslList()[n], refusal);
}
const unknown = await js(`invoke('wsl_action', { name: 'no-such-distro', action: 'stop' }).then(() => 'ran', (e) => String(e))`);
check("Backend rejects unknown distro names", /unknown WSL distribution/.test(unknown), unknown);

// Shut down WSL: cancel path only (accepting would stop Docker Desktop)
await confirmReturns(false);
await click(`#wsl-shutdown`);
await sleep(1500);
check("Shut down WSL cancelled: Ubuntu still running", wslList().Ubuntu?.state === "Running");

// Refresh clears errors
await js(`showError('x')`);
await click(`#refresh`);
check("Refresh clears error banner", await js(`document.getElementById('error').hidden`));

console.log(failed ? `\n${failed} FAILED` : "\nALL PASSED");
ws.close();
process.exit(failed ? 1 : 0);

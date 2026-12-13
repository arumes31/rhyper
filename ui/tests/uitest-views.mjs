// Read-only UI checks over CDP: views, tabs, toggles, tree, sort, search, window buttons. Changes no system state.
setTimeout(() => { console.log("TIMEOUT: test hung"); process.exit(2); }, 8 * 60 * 1000);
import { writeFileSync } from "node:fs";

const OUT = (await import("node:os")).tmpdir() + "/";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pages = await (await fetch(`http://127.0.0.1:${process.env.RHYPER_DEVTOOLS_PORT || 9333}/json`)).json();
const ws = new WebSocket(pages.find((p) => p.type === "page").webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let id = 0;
const pending = new Map();
ws.onmessage = (m) => { const d = JSON.parse(m.data); pending.get(d.id)?.(d); };
const cdp = (method, params = {}) => new Promise((r) => { pending.set(++id, r); ws.send(JSON.stringify({ id, method, params })); });
async function js(expr) {
  const d = await cdp("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
  if (d.result.exceptionDetails) throw new Error(d.result.exceptionDetails.exception?.description);
  return d.result.result.value;
}
async function shot(name) {
  const d = await cdp("Page.captureScreenshot", { format: "png" });
  writeFileSync(OUT + name, Buffer.from(d.result.data, "base64"));
}
let failed = 0;
const check = (name, ok, info = "") => { console.log(`${ok ? "PASS" : "FAIL"}  ${name}${ok ? "" : "  " + JSON.stringify(info)}`); if (!ok) failed++; };
const until = async (cond, ms = 20000) => { const end = Date.now() + ms; while (Date.now() < end) { if (await (typeof cond === 'function' ? cond() : js(cond))) return true; await sleep(300); } return false; };
const rowCount = () => js(`document.querySelectorAll('#rows tr:not(.empty):not(.group-row)').length`);
const termText = () => js(`(() => { const b = dock?.term?.buffer.active; if (!b) return ''; let s = ''; for (let i = 0; i < b.length; i++) s += b.getLine(i).translateToString(true) + '\\n'; return s; })()`);
const typeInTerm = (text) => js(`dock.term.input(${JSON.stringify(text)}, true)`);
const termKey = (key, opts) => js(`document.querySelector('#term textarea').dispatchEvent(new KeyboardEvent('keydown', { key: ${JSON.stringify(key)}, bubbles: true, cancelable: true, ...${JSON.stringify(opts)} }))`);

const heads = () => js(`[...document.querySelectorAll('#head th')].map(t => t.textContent)`);
const section = (v) => js(`document.querySelector('.section[data-view=${v}]').click()`);
const errorShown = () => js(`document.getElementById('error').hidden ? '' : document.getElementById('error').textContent`);

await js(`location.reload()`); await sleep(3000); // start from a fresh page

// Title bar
check("native title bar removed, custom window buttons present", await js(`['win-min','win-max','win-close'].every(id => document.getElementById(id))`));
check("title bar is a drag region", await js(`document.querySelector('.titlebar').hasAttribute('data-tauri-drag-region')`));
const winApi = await js(`(async () => { const w = window.__TAURI__.window.getCurrentWindow(); await w.toggleMaximize(); const m1 = await w.isMaximized(); await w.toggleMaximize(); const m2 = await w.isMaximized(); return [m1, m2]; })()`);
check("maximize button permission: toggleMaximize works both ways", winApi[0] !== winApi[1], winApi);

// Machines
await until(`document.querySelectorAll('#rows tr:not(.empty)').length > 0`);
check("Machines: WSL rows shown", (await rowCount()) >= 2);
await shot("view-machines.png");

// Ribbon tabs
await js(`document.querySelector('.tab[data-ribbon=view]').click()`);
check("VIEW tab shows the view ribbon", await js(`getComputedStyle(document.getElementById('ribbon-view')).display !== 'none' && getComputedStyle(document.getElementById('ribbon-home')).display === 'none'`));
check("VIEW tab marked selected", await js(`document.querySelector('.tab[data-ribbon=view]').getAttribute('aria-selected') === 'true'`));
await shot("ribbon-view.png");
await js(`document.getElementById('toggle-pane').click()`);
check("Inventory pane toggles off", await js(`getComputedStyle(document.querySelector('.pane')).display === 'none'`));
await js(`document.getElementById('toggle-pane').click()`);
check("Inventory pane toggles back on", await js(`getComputedStyle(document.querySelector('.pane')).display !== 'none'`));
await js(`document.getElementById('toggle-status').click()`);
check("Status bar toggles off", await js(`getComputedStyle(document.getElementById('status')).display === 'none'`));
await js(`document.getElementById('toggle-status').click()`);
check("Status bar toggles back on", await js(`getComputedStyle(document.getElementById('status')).display !== 'none'`));
await js(`document.getElementById('toggle-auto').click()`);
check("Auto refresh toggles off", await js(`auto === false && document.getElementById('toggle-auto').getAttribute('aria-pressed') === 'false'`));
await js(`document.getElementById('toggle-auto').click()`);
check("Auto refresh toggles back on", await js(`auto === true`));
await js(`document.getElementById('refresh-view').click()`);
check("Refresh now: no error", (await errorShown()) === "");
await js(`document.querySelector('.tab[data-ribbon=home]').click()`);
check("HOME tab shows the home ribbon", await js(`getComputedStyle(document.getElementById('ribbon-home')).display !== 'none' && getComputedStyle(document.getElementById('ribbon-view')).display === 'none'`));

// Docker
await section("docker");
check("Docker: columns", JSON.stringify(await heads()) === JSON.stringify(["NAME", "STATE", "STACK", "CPU", "MEMORY", "IMAGE", "STATUS", "PORTS", "ID"]), await heads());
await until(`/^[1-9]\d* containers/.test(document.getElementById('status').textContent)`);
check("Docker: loads without error", (await errorShown()) === "", await errorShown());
const usage = await js(`[...document.querySelectorAll('#rows tr:not(.group-row)')].filter(r => r.cells[1].textContent.includes('running')).map(r => [r.cells[3].textContent, r.cells[4].textContent])`);
check("Docker: running containers show CPU % and memory", usage.length > 0 && usage.every(([c, m]) => /^\d+(\.\d+)?%$/.test(c) && /iB \/ .*iB \(\d+(\.\d+)?%\)$/.test(m)), usage.slice(0, 3));
check("Docker: status bar counts containers", /\d+ containers, \d+ running/.test(await js(`document.getElementById('status').textContent`)));
check("Docker: section button active", await js(`document.querySelector('.section[data-view=docker]').classList.contains('active')`));
const dockerRows = await rowCount();
if (dockerRows) {
  await js(`document.querySelector('#rows tr:not(.group-row)').click()`);
  check("Docker: selecting shows CONTAINER tab", await js(`!document.getElementById('ctx-tab').hidden && document.getElementById('ctx-tab').textContent === 'CONTAINER'`));
  check("Docker: WSL-only buttons disabled", await js(`['default','delete','checkpoint','new'].every(a => document.querySelector('.rb[data-act=' + a + ']').disabled)`));
}
if (dockerRows) {
  // Logs: ribbon button opens the panel for the selected container
  await js(`document.querySelector('#rows tr:not(.group-row)').click()`);
  const cname = await js(`document.querySelector('#rows tr.sel').cells[0].textContent`);
  check("Docker: Logs button enabled", await js(`!document.querySelector('.rb[data-act=logs]').disabled`));
  await js(`document.querySelector('.rb[data-act=logs]').click()`);
  check("Docker: log panel opens", await js(`getComputedStyle(document.getElementById('dock')).display !== 'none'`));
  check("Docker: log panel titled with container", await js(`document.getElementById('dock-title').textContent.includes(${JSON.stringify(cname)})`));
  check("Docker: logs loaded", await until(`!/^(Loading|unknown|Error)/.test(document.getElementById('logs-text').textContent) && document.getElementById('logs-text').textContent.length > 0`), await js(`document.getElementById('logs-text').textContent.slice(0, 200)`));
  await shot("docker-logs.png");
  await js(`document.getElementById('dock-close').click()`);
  check("Docker: log panel closes", await js(`getComputedStyle(document.getElementById('dock')).display === 'none'`));
  // Context menu "Show logs" works too
  await js(`document.querySelector('#rows tr').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 300, clientY: 300 }))`);
  check("Docker: context menu offers Show logs", await js(`!document.querySelector('#ctxmenu [data-act=logs]').classList.contains('disabled')`));
  await js(`document.querySelector('#ctxmenu [data-act=logs]').click()`);
  check("Docker: Show logs from context menu opens panel", await js(`!document.getElementById('dock').hidden`));
  await js(`document.getElementById('dock-close').click()`);

  // Log clipboard: Copy all
  const savedClip = await js(`invoke('clipboard_read').catch(() => '')`);
  await js(`document.querySelector('#rows tr:not(.group-row)').click()`);
  await js(`document.querySelector('.rb[data-act=logs]').click()`);
  await until(`!/^Loading/.test(document.getElementById('logs-text').textContent)`);
  await js(`document.getElementById('dock-copy').click()`);
  await sleep(500);
  check("Logs: Copy all puts the log on the clipboard", (await js(`invoke('clipboard_read')`)) === (await js(`document.getElementById('logs-text').textContent`)));
  await js(`document.getElementById('logs-text').focus(); document.getElementById('logs-text').dispatchEvent(new KeyboardEvent('keydown', { key: 'a', ctrlKey: true, bubbles: true, cancelable: true }))`);
  check("Logs: Ctrl+A selects only the log", await js(`getSelection().toString().length > 0 && getSelection().toString().length <= document.getElementById('logs-text').textContent.length + 1`));
  await js(`document.getElementById('dock-close').click()`);

  // Shell: double-click a running container opens an inline shell for THAT row
  const target = await js(`[...document.querySelectorAll('#rows tr:not(.group-row)')].find(r => r.cells[1].textContent.includes('running')).cells[0].textContent`);
  await js(`[...document.querySelectorAll('#rows tr:not(.group-row)')].find(r => r.cells[0].textContent === ${JSON.stringify(target)}).dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))`);
  check("Docker: double-click selects that row", await js(`document.querySelector('#rows tr.sel')?.cells[0].textContent === ${JSON.stringify(target)}`));
  check("Docker: inline shell opens", await js(`!document.getElementById('dock').hidden && document.getElementById('dock-title').textContent === 'Shell: ' + ${JSON.stringify(target)}`));
  check("Docker: shell session opened", await until(`!!dock?.sid`, 15000));
  await typeInTerm("echo in-container-$((6*7)) $(hostname)\r");
  check("Docker: command runs inside the container", await until(async () => (await termText()).includes("in-container-42"), 15000), (await termText()).slice(-300));
  await js(`dock.term.selectAll()`);
  await termKey("c", { ctrlKey: true });
  await sleep(500);
  check("Docker shell clipboard: Ctrl+C with selection copies", (await js(`invoke('clipboard_read')`)).includes("in-container-42"));
  await js(`document.getElementById('dock-close').click()`);
  await sleep(1500);
  const execs = +(await import("node:child_process")).execFileSync("powershell.exe", ["-NoProfile", "-c", "(Get-CimInstance Win32_Process -Filter \"Name='docker.exe'\" | ? CommandLine -like '*exec -it*').Count"]).toString().trim();
  check("Docker: closing the shell ends docker exec", execs === 0, execs);
  await js(`invoke('clipboard_write', { text: ${JSON.stringify(savedClip)} })`);

  // Compose stacks
  const stacks = await js(`[...document.querySelectorAll('#rows tr.group-row')].map(r => r.textContent)`);
  check("Docker: grid grouped by stack", stacks.length >= 1, stacks);
  check("Docker: stack header spans the full table", await js(`Math.abs(document.querySelector('#rows tr.group-row td').offsetWidth - document.querySelector('.grid').offsetWidth) < 3`));
  check("Docker: STACK column", (await heads()).includes("STACK"));
  const stackNodes = await js(`[...document.querySelectorAll('#tree div')].slice(3).map(d => d.textContent)`);
  check("Docker: stacks listed in the tree", stackNodes.length === stacks.length, [stackNodes, stacks]);
  await js(`[...document.querySelectorAll('#tree div')][3].click()`);
  const inStack = await js(`[...document.querySelectorAll('#rows tr.group-row')].length === 1 && document.querySelector('#rows tr.group-row').textContent.startsWith(document.querySelectorAll('#tree div')[3].querySelector('span').textContent)`);
  check("Docker: clicking a stack filters to it", inStack);
  await js(`[...document.querySelectorAll('#tree div')][0].click()`);
}
const treeCounts = await js(`[...document.querySelectorAll('#tree .count')].map(c => +c.textContent.slice(1, -1))`);
check("Docker: tree Running + Stopped = All", treeCounts[1] + treeCounts[2] === treeCounts[0], treeCounts);
await shot("view-docker.png");

// Logs are a Docker-only feature
await section("machines");
await until(`document.querySelectorAll('#rows tr:not(.empty)').length > 0`);
await js(`document.querySelector('#rows tr:not(.group-row)').click()`);
check("Machines: Logs disabled", await js(`document.querySelector('.rb[data-act=logs]').disabled`));

// Networks
await section("networks");
await until(`/^[1-9]\d* adapters/.test(document.getElementById('status').textContent)`);
check("Networks: loads without error", (await errorShown()) === "", await errorShown());
check("Networks: adapters listed", (await rowCount()) >= 1);
check("Networks: no selection actions", await js(`[...document.querySelectorAll('.rb[data-act]')].every(b => b.disabled)`));
await js(`[...document.querySelectorAll('#tree div')][1].click()`);
const nats = await js(`[...document.querySelectorAll('#rows tr:not(.empty)')].map(r => r.cells[0].textContent)`);
check("Networks: NAT node lists NAT networks", nats.length === +(await js(`document.querySelectorAll('#tree .count')[1].textContent.slice(1,-1)`)), nats);
await js(`[...document.querySelectorAll('#tree div')][0].click()`);
await shot("view-networks.png");

// Host
await section("host");
await until(`document.querySelectorAll('#rows tr:not(.empty)').length > 3`);
check("Host: loads without error", (await errorShown()) === "", await errorShown());
const host = await js(`Object.fromEntries([...document.querySelectorAll('#rows tr')].map(r => [r.cells[0].textContent, r.cells[1].textContent]))`);
check("Host: hypervisor running", host["Hypervisor running"] === "Yes", host);
check("Host: WSL and Docker versions present", host.WSL !== "not available" && /^\d/.test(host["Docker engine"] || ""), host);
check("Host: pane title HOST", await js(`document.getElementById('pane-title').textContent === 'HOST'`));
await shot("view-host.png");

// Back to machines: sort + search still work after switching
await section("machines");
await until(`document.querySelectorAll('#rows tr:not(.empty)').length > 0`);
const names = await js(`[...document.querySelectorAll('#rows tr')].map(r => r.cells[0].textContent)`);
await js(`document.querySelector('#head th').click()`);
const rev = await js(`[...document.querySelectorAll('#rows tr')].map(r => r.cells[0].textContent)`);
check("Machines: sort toggles after view switch", JSON.stringify(rev) === JSON.stringify([...names].reverse()), [names, rev]);
await js(`document.querySelector('#head th').click()`);
await js(`{ const s = document.getElementById('search'); s.value = 'ubu'; s.dispatchEvent(new Event('input')) }`);
check("Machines: search filters", JSON.stringify(await js(`[...document.querySelectorAll('#rows tr')].map(r => r.cells[0].textContent)`)) === '["Ubuntu"]');
await js(`{ const s = document.getElementById('search'); s.value = ''; s.dispatchEvent(new Event('input')) }`);

console.log(failed ? `\n${failed} FAILED` : "\nALL PASSED");
ws.close();
process.exit(failed ? 1 : 0);

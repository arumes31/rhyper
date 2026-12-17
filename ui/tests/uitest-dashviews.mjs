// Dashboard, Network map, Storage, Console wall and console dock tabs, against real VMs:
// BIOS VMs on blank disks with a VNC port (BIOS prints "no boot device", a real picture), one without VNC (serial tail),
// one stopped VM that is dragged onto a private test switch, and a differencing disk for the chain.
// Run the app with RHYPER_HOME / RHYPER_RUNTIME pointing at a temp dir (see README). Screenshots: SHOTS dir (default %TEMP%).
import { writeFileSync, mkdtempSync, mkdirSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
setTimeout(() => { console.log("TIMEOUT: test hung"); process.exit(2); }, 8 * 60 * 1000);
const OUT = process.env.SHOTS || tmpdir();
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
let failed = 0;
const check = (name, ok, info = "") => { console.log(`${ok ? "PASS" : "FAIL"}  ${name}${ok ? "" : "  " + JSON.stringify(info)}`); if (!ok) failed++; };
const until = async (cond, ms = 30000) => { const end = Date.now() + ms; while (Date.now() < end) { if (await (typeof cond === "function" ? cond() : js(cond))) return true; await sleep(400); } return false; };
const shot = async (name) => { const d = await cdp("Page.captureScreenshot", { format: "png" }); writeFileSync(join(OUT, name), Buffer.from(d.result.data, "base64")); console.log(`      screenshot ${join(OUT, name)}`); };
const section = (v) => js(`document.querySelector('.section[data-view=${v}]').click()`);
const center = (sel) => js(`(() => { const r = document.querySelector(${JSON.stringify(sel)}).getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
const mouse = (type, [x, y]) => cdp("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1 });
const nonBlank = (sel) => `(() => { const c = document.querySelector(${JSON.stringify(sel)}); if (!c || !c.width) return false;
  const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data; for (let i = 0; i < d.length; i += 4) if (d[i] | d[i + 1] | d[i + 2]) return true; return false; })()`;

await cdp("Emulation.setDeviceMetricsOverride", { width: 1920, height: 1080, deviceScaleFactor: 1, mobile: false });
await js(`location.reload()`); await sleep(3000);
await until(`typeof VIEWS !== 'undefined' && !!VIEWS.dashboard`);
await js(`window.confirm = () => true`);
// Light Graphite look for the screenshots (the theme itself is another change's job)
await js(`{ const s = document.documentElement.style; s.setProperty('--accent', '#2F3B4A'); s.setProperty('--accent-light', '#e6e9ee'); s.setProperty('--accent-hover', '#d9dee5'); }`);

const dir = mkdtempSync(join(tmpdir(), "rhyper-uidv-"));
const VA = "uitest-dv-a", VB = "uitest-dv-b", VS = "uitest-dv-serial", VO = "uitest-dv-off", SW = "uitest-dv-sw";
const VMS = [VA, VB, VS, VO];
const blank = (n) => { const p = join(dir, n); writeFileSync(p, Buffer.alloc(1 << 20)); return p; };
const port = 20000 + Math.floor(Math.random() * 10000);
let swMade = false, diffDir = "";
try {
  for (const [i, n] of [VA, VB].entries()) await js(`rhyper('vm_create', { name: '${n}', memory_mb: 256, disk: ${JSON.stringify(blank(n + ".img"))}, vnc_port: ${port + i}, firmware: 'bios', network: ${!i} })`);
  await js(`rhyper('vm_create', { name: '${VS}', memory_mb: 256, disk: ${JSON.stringify(blank(VS + ".img"))}, firmware: 'bios' })`);
  await js(`rhyper('vm_create', { name: '${VO}', memory_mb: 256, disk: ${JSON.stringify(blank(VO + ".img"))}, firmware: 'bios', network: true })`);
  for (const n of [VA, VB, VS]) await js(`rhyper('vm_start', { name: '${n}' })`);
  const sw = await js(`rhyper('switch_create', { name: '${SW}', kind: 'private' }).then(() => 'ok', String)`);
  swMade = sw === "ok";
  check("private test switch created", swMade, sw);
  // a differencing disk in the VM store: no VM uses it, so it is an orphan, and its chain is base -> child
  const home = await js(`rhyper('host_storage').then(t => JSON.parse(t).locations[0].path)`);
  diffDir = join(home, "uitest-dv");
  mkdirSync(diffDir, { recursive: true });
  const made = await js(`rhyper('disk_create', { path: ${JSON.stringify(join(diffDir, "base.qcow2"))}, size_gb: 1, format: 'qcow2' })
    .then(() => rhyper('disk_create', { path: ${JSON.stringify(join(diffDir, "child.qcow2"))}, parent: ${JSON.stringify(join(diffDir, "base.qcow2"))} })).then(() => 'ok', String)`);
  check("differencing disk created", made === "ok", made);

  // ---- Dashboard ----
  await section("dashboard");
  check("Dashboard: tiles drawn", await until(`document.querySelectorAll('#view-root .dash .tile').length >= 10`), await js(`document.getElementById('error').textContent`));
  check("Dashboard: grid hidden", await js(`document.querySelector('table.grid').hidden && document.querySelector('.search').hidden`));
  const tile = (t) => js(`[...document.querySelectorAll('#view-root .tile')].find(x => x.querySelector('.tt').textContent === '${t}')?.textContent`);
  check("Dashboard: 3 of 4 VMs running", await until(async () => /^RUNNING3of 4/.test(await tile("RUNNING")), 20000), await tile("RUNNING"));
  check("Dashboard: memory committed vs total", /committed of [\d.]+ GB/.test(await tile("MEMORY")), await tile("MEMORY"));
  check("Dashboard: storage free", /free on/.test(await tile("STORAGE")), await tile("STORAGE"));
  check("Dashboard: WSL / Docker tile", /Docker Desktop/.test(await tile("WSL / DOCKER")), await tile("WSL / DOCKER"));
  check("Dashboard: top consumers lists running VMs", await until(async () => /uitest-dv-/.test(await tile("TOP CONSUMERS (MEMORY)")), 15000), await tile("TOP CONSUMERS (MEMORY)"));
  check("Dashboard: host CPU sampled", await until(`rhyperUI.views.cpu.length >= 1 && /\\d+%/.test(document.querySelector('#view-root .tile:nth-child(3) .big').textContent)`, 25000));
  check("Dashboard: CPU chart has 60 minute bars and a sample", await until(`document.querySelectorAll('#view-root .chart i').length === 60 && document.querySelectorAll('#view-root .chart i:not(.none)').length >= 1`, 15000));
  await js(`window.__dvTasks = rhyperUI.views.tasks().length`);
  await shot("dv-dashboard.png");

  // ---- Network map ----
  await section("switches");
  await until(`[...document.querySelectorAll('#tree [role=treeitem]')].some(t => t.textContent.startsWith('Network map'))`);
  check("Virtual switches: grid is still the default", await js(`!document.querySelector('table.grid').hidden && document.getElementById('view-root').hidden`));
  await js(`[...document.querySelectorAll('#tree [role=treeitem] div')].find(t => t.textContent.startsWith('Network map')).click()`);
  check("Map: drawn with the test switch", await until(`!!document.querySelector('.mapsvg [data-sw="${SW}"]')`), await js(`document.getElementById('error').textContent`));
  check("Map: VMs on the built-in NAT, uplink shown", await js(`!!document.querySelector('.mapsvg .nd.sw.builtin') && !!document.querySelector('.mapsvg .nd.up') && !!document.querySelector('.mapsvg .lk.up')`));
  check("Map: every test VM is a node", await js(`${JSON.stringify(VMS)}.every(n => document.querySelector('.mapsvg [data-vm="' + n + '"]'))`));
  check("Map: legend and minimap", await js(`!!document.querySelector('.netmap .legend') && !!document.querySelector('.minimap .vp') && document.querySelectorAll('.minimap .nd').length > 4`));
  const z0 = await js(`rhyperUI.views.map.view.k`);
  await js(`document.querySelector('.maptools [title="Zoom in"]').click()`);
  check("Map: zoom in", (await js(`rhyperUI.views.map.view.k`)) > z0 && /%$/.test(await js(`document.querySelector('.zoomlbl').textContent`)));
  await js(`document.querySelector('.maptools .btn').click()`); // Fit
  const before = await js(`rhyperUI.views.map.view.x`);
  const bg = await js(`(() => { const r = document.querySelector('.mapsvg').getBoundingClientRect(); return [r.x + r.width - 300, r.y + 40]; })()`);
  await mouse("mousePressed", bg); await mouse("mouseMoved", [bg[0] - 60, bg[1] + 20]); await mouse("mouseReleased", [bg[0] - 60, bg[1] + 20]);
  check("Map: pan by dragging the background", Math.round((await js(`rhyperUI.views.map.view.x`)) - before) === -60);
  await js(`document.querySelector('.maptools .btn').click()`);
  check("Zoom buttons have tooltips; text buttons none", await js(`[...document.querySelectorAll('.maptools .icon-btn')].every(b => b.title) && [...document.querySelectorAll('.maptools .btn')].every(b => !b.title)`));
  // a running VM cannot move
  const runA = await center(`.mapsvg [data-vm="${VA}"]`), swC = await center(`.mapsvg [data-sw="${SW}"]`);
  await mouse("mousePressed", runA); await mouse("mouseMoved", [runA[0] + 20, runA[1]]); await mouse("mouseMoved", swC); await mouse("mouseReleased", swC);
  check("Map: dragging a running VM is refused", await until(`/running: stop it/.test(document.querySelector('.maptools .msg').textContent)`, 5000), await js(`document.querySelector('.maptools .msg').textContent`));
  // drag the stopped VM onto the switch: confirm, then vm_configure
  await js(`window.__asked = ''; window.confirm = (m) => { window.__asked = m; return true; }`);
  const off = await center(`.mapsvg [data-vm="${VO}"]`), sw2 = await center(`.mapsvg [data-sw="${SW}"]`);
  await mouse("mousePressed", off); await mouse("mouseMoved", [off[0] + 20, off[1] - 10]); await mouse("mouseMoved", sw2);
  check("Map: switch highlights as a drop target", await js(`document.querySelector('.mapsvg [data-sw="${SW}"]').classList.contains('drop')`));
  await mouse("mouseReleased", sw2);
  check("Map: drop asks to confirm", await until(`/Move ${VO} from the built-in NAT to switch ${SW}/.test(window.__asked)`, 5000), await js(`window.__asked`));
  check("Map: VM reattached (vm_configure)", await until(`rhyper('vm_list').then(t => JSON.parse(t).find(v => v.vm.name === '${VO}').vm).then(v => v.switch === '${SW}' && !v.network)`, 15000));
  check("Map: node now under the switch", await until(`!!document.querySelector('.mapsvg [data-vm="${VO}"]') && rhyperUI.views.map.vms.find(v => v.vm.name === '${VO}').vm.switch === '${SW}'`, 10000));
  // keyboard path: select the VM node with Enter and Move back to the built-in NAT
  await js(`document.querySelector('.mapsvg [data-vm="${VO}"]').focus(); document.querySelector('.mapsvg [data-vm="${VO}"]').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))`);
  check("Map: Enter on a VM node selects it for Move", await until(`document.getElementById('map-vm').value === '${VO}' && document.activeElement.id === 'map-move'`, 5000));
  await js(`document.getElementById('map-sw').value = '\\u0000nat'; document.getElementById('map-move').click()`);
  check("Map: Move form reattaches to the built-in NAT", await until(`rhyper('vm_list').then(t => JSON.parse(t).find(v => v.vm.name === '${VO}').vm).then(v => v.network && !v.switch)`, 15000));
  check("Map: redrawn with the VM back on the NAT", await until(`/moved to the built-in NAT/.test(document.querySelector('.maptools .msg').textContent)`, 10000));
  await js(`document.querySelector('.maptools .btn').click()`);
  await sleep(500);
  await shot("dv-netmap.png");

  // ---- Storage ----
  await section("storage");
  check("Storage: location bars", await until(`document.querySelectorAll('#view-root .locs .tile .meter').length >= 1`, 60000), await js(`document.getElementById('error').textContent`));
  const disks = await js(`[...document.querySelectorAll('#view-root .disks tbody tr')].map(r => [...r.cells].map(c => c.textContent))`);
  check("Storage: VM disks listed with format, size and user", VMS.every((n) => disks.some((r) => r[0] === n + ".img" && r[1] === "Raw" && r[4] === n)), disks);
  check("Storage: differencing disk is an orphan", disks.some((r) => r[0] === "child.qcow2" && r[1].startsWith("Differencing") && r[5] === "Orphan"), disks);
  await js(`[...document.querySelectorAll('#view-root .disks tbody tr')].find(r => r.cells[0].textContent === 'child.qcow2').click()`);
  check("Storage: chain base -> child", await until(`[...document.querySelectorAll('.chain .link')].map(l => l.textContent.split(' ')[0]).join('>') === 'base.qcow2>child.qcow2'`, 5000),
    await js(`document.querySelector('.chain')?.textContent`));
  await js(`[...document.querySelectorAll('.diskdet .btn')].find(b => b.textContent === 'Check').click()`);
  check("Storage: Check runs (disk_check)", await until(`/^Check: /.test(document.querySelector('.diskdet .msg')?.textContent)`, 30000), await js(`document.querySelector('.diskdet .msg')?.textContent`));
  await js(`[...document.querySelectorAll('#view-root .disks tbody tr')].find(r => r.cells[0].textContent === 'base.qcow2').click()`);
  await js(`document.getElementById('disk-size').value = '2'; [...document.querySelectorAll('.diskdet .btn')].find(b => b.textContent === 'Resize').click()`);
  check("Storage: Resize (disk_resize) to 2 GB", await until(`[...document.querySelectorAll('#view-root .disks tbody tr')].find(r => r.cells[0].textContent === 'base.qcow2')?.cells[2].textContent === '2.0 GB'`, 30000),
    await js(`document.querySelector('.diskdet .msg')?.textContent`));
  await js(`[...document.querySelectorAll('#view-root .disks tbody tr')].find(r => r.cells[0].textContent === '${VA}.img').click()`);
  check("Storage: running VM's disk: Compact/Resize/Convert off, Check on", await until(`[...document.querySelectorAll('.diskdet .btn')].every(b => b.disabled === (b.textContent !== 'Check'))`, 5000));
  await js(`[...document.querySelectorAll('#view-root .disks tbody tr')].find(r => r.cells[0].textContent === 'child.qcow2').click()`);
  await shot("dv-storage.png");

  // ---- Console wall ----
  await section("wall");
  check("Wall: a tile per running VM", await until(`document.querySelectorAll('#view-root .wtile').length === 3`, 20000), await js(`document.querySelectorAll('#view-root .wtile').length`));
  for (const n of [VA, VB]) check(`Wall: ${n} live picture`, await until(nonBlank(`.wtile[data-name="${n}"] canvas`), 60000));
  check("Wall: thumbnails are view-only and scaled", await js(`[...rhyperUI.views.wall.values()].filter(t => t.rfb).every(t => t.rfb.viewOnly && t.rfb.scaleViewport)`));
  check("Wall: no VNC port: serial tail", await until(`document.querySelector('.wtile[data-name="${VS}"] pre.serial')?.textContent.length > 0`, 10000));
  await shot("dv-wall.png");
  await js(`document.querySelector('.wtile[data-name="${VA}"]').click()`);
  check("Wall: click opens the console in the dock", await until(`dock?.mode === 'vnc' && document.getElementById('dock-title').textContent === 'Console: ${VA}'`, 5000));
  check("Wall: tile lets go while docked (one VNC client)", await until(`!rhyperUI.views.wall.get('${VA}')?.rfb && /console dock/.test(document.querySelector('.wtile[data-name="${VA}"]')?.textContent)`, 10000));
  await js(`document.querySelector('.wtile[data-name="${VB}"]').click()`);
  check("Dock: two console tabs", await until(`document.querySelectorAll('#dock-tabs .ctab').length === 2 && consoles.size === 2`, 5000));
  check("Dock: second tab active and drawing", await until(`dock.id === 'rhyper:${VB}' && document.querySelector('#dock-tabs .ctab[aria-selected=true]').textContent === '${VB}'`, 5000) && await until(nonBlank(`#vnc .vnc-pane:not([hidden]) canvas`), 60000));
  check("Dock: tab close buttons have tooltips", await js(`[...document.querySelectorAll('#dock-tabs .ctab-x')].every(b => b.title && b.getAttribute('aria-label'))`));
  await until(`!document.querySelector('#vnc .vnc-pane:not([hidden]) .vnc-splash')`, 10000);
  await sleep(5500); // the wall's next refresh marks the docked tiles
  await shot("dv-dock-tabs.png");
  await js(`[...document.querySelectorAll('#dock-tabs .ctab')].find(t => t.textContent === '${VA}').click()`);
  check("Dock: switch tabs", await js(`dock.id === 'rhyper:${VA}' && document.querySelectorAll('#vnc .vnc-pane:not([hidden])').length === 1 && document.getElementById('dock-title').textContent === 'Console: ${VA}'`));
  check("Dock: both connections stay up", await js(`[...consoles.values()].every(c => c.rfb?._rfbConnectionState === 'connected')`));
  await js(`document.querySelector('#dock-tabs .ctab-w.on .ctab-x').click()`);
  check("Dock: closing a tab keeps the other", await until(`consoles.size === 1 && dock.id === 'rhyper:${VB}' && !document.getElementById('dock').hidden`, 5000));
  check("Wall: closed console's tile reconnects", await until(nonBlank(`.wtile[data-name="${VA}"] canvas`), 60000));
  await section("machines");
  check("Dock: console tabs survive a view switch", await js(`consoles.size === 1 && !document.getElementById('dock').hidden`));
  check("Wall: leaving the wall disconnects its thumbnails", await js(`rhyperUI.views.wall.size === 0`));
  await js(`document.getElementById('dock-close').click()`);
  check("Dock: close clears every console", await js(`consoles.size === 0 && dock === null && document.getElementById('vnc').childElementCount === 0`));
  await section("dashboard");
  check("Dashboard: recent tasks list this session's actions", await until(`/Move ${VO}.*· done/.test(document.querySelector('#view-root').textContent)`, 10000), await js(`rhyperUI.views.tasks().map(t => t.label + ' ' + t.state)`));
  check("no error shown", await js(`document.getElementById('error').hidden`), await js(`document.getElementById('error').textContent`));
} finally {
  await js(`closeDock()`);
  for (const n of VMS) await js(`rhyper('vm_stop', { name: '${n}' }).catch(() => {})`);
  for (const n of VMS) await js(`rhyper('vm_delete', { name: '${n}' }).catch(() => {})`);
  if (swMade) console.log(`cleanup ${SW}: ${await js(`rhyper('switch_delete', { name: '${SW}' }).then(() => 'deleted', String)`)}`);
  if (diffDir) rmSync(diffDir, { recursive: true, force: true });
  rmSync(dir, { recursive: true, force: true });
  await cdp("Emulation.clearDeviceMetricsOverride");
  await js(`refresh()`);
}
console.log(failed ? `\n${failed} FAILED` : "\nALL PASSED");
ws.close();
process.exit(failed ? 1 : 0);

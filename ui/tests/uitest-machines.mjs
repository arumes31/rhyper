// Machines view: filter chips, grouped and zebra rows, CPU sparklines, tags and folders (drag onto a folder),
// node health tree, VM context menu (keyboard, Revert to, Clone), command palette and the checkpoint timeline.
// Run the app with RHYPER_HOME / RHYPER_RUNTIME pointing at a temp dir (see README).
// SHOT=path.png also saves a 1920x1080 screenshot with grouped rows and the Clone submenu open.
import { writeFileSync, mkdtempSync, existsSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
setTimeout(() => { console.log("TIMEOUT: test hung"); process.exit(2); }, 8 * 60 * 1000);
const PKG = String.raw`D:\BUILD\openvmm\.packages\underhill-deps-private\x64`;
const [A, B] = ["uitm-web", "uitm-db"];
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
const row = (n) => `[...document.querySelectorAll('#rows tr')].find(r => r.cells[0].textContent === ${JSON.stringify(n)})`;
const shown = () => js(`[...document.querySelectorAll('#rows tr[data-id]')].map(r => r.cells[0].textContent).filter(n => n.startsWith('uitm-')).sort().join()`);
const chip = (c) => js(`document.querySelector('.chip[data-chip="${c}"]').click()`);
const menuItem = (label) => `[...document.querySelectorAll('#vmmenu li[role=menuitem]')].find(l => l.firstChild.textContent === ${JSON.stringify(label)})`;
const openMenu = (n) => js(`${row(n)}.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 400, clientY: 300 }))`);
const vmCfg = (n) => js(`rhyper('vm_list').then(l => JSON.stringify(JSON.parse(l).find(v => v.vm.name === '${n}')))`).then((t) => t && JSON.parse(t));

await js(`localStorage.clear(); location.reload()`); await sleep(3000);
await until(`document.querySelectorAll('#rows tr:not(.empty)').length > 0`);
await js(`window.confirm = () => true`);
const dir = mkdtempSync(join(tmpdir(), "rhyper-uimach-"));
const disk = join(dir, "blank.img");
writeFileSync(disk, Buffer.alloc(1 << 20));
try {
  await js(`rhyper('vm_create', { name: '${A}', memory_mb: 512, kernel: ${JSON.stringify(PKG + "\\vmlinux")}, initrd: ${JSON.stringify(PKG + "\\initrd")}, agent: true, network: true, tags: ['prod', 'web'], folder: 'Production/Web' })`);
  await js(`rhyper('vm_create', { name: '${B}', memory_mb: 256, disk: ${JSON.stringify(disk)}, firmware: 'bios', tags: ['dev'], secure_boot_template: '' })`);
  await js(`rhyper('vm_checkpoint', { name: '${B}', op: 'create', checkpoint: 'before-upgrade', notes: 'clean install' })`);
  await js(`rhyper('vm_start', { name: '${A}', force: true }).then(() => refresh())`);
  check("both VMs listed", await until(async () => (await shown()) === `${B},${A}`), await shown());
  const l = JSON.parse(await js(`rhyper('vm_list')`));
  check("this worktree's daemon: vm_list has cpu_percent and checkpoints", l.every((v) => "cpu_percent" in v && "checkpoints" in v), l[0]);

  // columns, tags, sparklines
  check("CPU (5 MIN) and TAGS columns appended", await js(`[...document.querySelectorAll('#head th')].slice(-2).map(t => t.textContent).join()`) === "CPU (5 MIN),TAGS");
  check("tags rendered as chips", await js(`[...${row(A)}.cells[11].querySelectorAll('.mtag')].map(t => t.textContent).join()`) === "prod,web");
  check("CPU sparkline grows over refreshes", await until(`(${row(A)}?.querySelector('svg.spark polyline')?.getAttribute('points') || '').split(' ').length >= 3 && /\\d+%$/.test(${row(A)}.cells[10].textContent)`, 30000), await js(`${row(A)}?.cells[10].innerHTML`));
  check("no sparkline for a stopped VM", await js(`${row(B)}.cells[10].textContent === ''`));

  // filter chips
  check("chips: All pressed by default", await js(`document.querySelector('.chip[aria-pressed=true]').dataset.chip`) === "All");
  await chip("Running"); check("Running chip", (await shown()) === A, await shown());
  await chip("Off"); check("Off chip", (await shown()) === B, await shown());
  await chip("Linux"); check("Linux chip (direct boot)", (await shown()) === A, await shown());
  await chip("Windows"); check("Windows chip", (await shown()) === "", await shown());
  await chip("Has checkpoints"); check("Has checkpoints chip", (await shown()) === B, await shown());
  await chip("All"); check("All chip", (await shown()) === `${B},${A}`);

  // grouped rows, collapse, zebra
  await js(`(() => { const s = document.getElementById('group-by'); s.value = 'state'; s.dispatchEvent(new Event('change')); })()`);
  const heads = () => js(`[...document.querySelectorAll('#rows tr.group-row')].map(r => r.textContent).join('|')`);
  check("group by state: Running before Stopped", /^RUNNING \(\d+\)\|STOPPED \(\d+\)$/.test(await heads()), await heads());
  await js(`document.querySelector('#rows tr.group-row .group-toggle').click()`);
  check("collapsing a group hides its rows", (await js(`document.querySelector('#rows tr.group-row .group-toggle').getAttribute('aria-expanded')`)) === "false" && !(await shown()).includes(A));
  await js(`document.querySelector('#rows tr.group-row .group-toggle').click()`);
  check("expanding shows them again", (await shown()).includes(A));
  await js(`(() => { const s = document.getElementById('group-by'); s.value = 'tag'; s.dispatchEvent(new Event('change')); })()`);
  check("group by tag: a VM sits under each of its tags", await js(`(() => { let g = '', out = []; for (const r of document.querySelectorAll('#rows tr')) { if (r.classList.contains('group-row')) g = r.textContent.split(' ')[0]; else if (r.cells[0].textContent === '${A}') out.push(g); } return out.join(); })()`) === "PROD,WEB");
  await js(`document.getElementById('toggle-zebra').click()`);
  check("zebra rows toggle", await js(`document.querySelector('.grid').classList.contains('zebra') && document.getElementById('toggle-zebra').getAttribute('aria-pressed') === 'true'`));

  await js(`(() => { const s = document.getElementById('group-by'); s.value = ''; s.dispatchEvent(new Event('change')); })()`);
  // inventory: nodes, folders, tags
  const treeLabels = () => js(`[...document.querySelectorAll('#tree li')].map(l => l.classList.contains('tree-head') ? '#' + l.textContent : l.querySelector('span').textContent).join('|')`);
  const t = await treeLabels();
  check("tree: node, folder and tag sections", /#NODES\|This computer/.test(t) && /#FOLDERS\|Production\|Web\|No folder/.test(t) && /#TAGS\|dev\|prod\|web/.test(t), t);
  check("node health dot for this computer", await js(`[...document.querySelectorAll('#tree div')].find(d => d.textContent.startsWith('This computer')).querySelector('.hdot.ok') !== null`));
  check("New folder button has a tooltip", await js(`!!document.querySelector('#tree .tree-add')?.title`));
  await js(`[...document.querySelectorAll('#tree div')].find(d => d.dataset.folder === 'Production').click()`);
  check("folder filters to its VMs (with subfolders)", (await shown()) === A, await shown());
  // drag uitm-db onto the Production folder (synthetic DragEvents: WebView2's native drop is off via dragDropEnabled: false)
  await js(`[...document.querySelectorAll('#tree div')][0].click()`);
  await js(`(() => { const dt = new DataTransfer(); const td = ${row(B)}.cells[0];
    td.dispatchEvent(new DragEvent('dragstart', { bubbles: true, dataTransfer: dt }));
    const f = [...document.querySelectorAll('#tree div')].find(d => d.dataset.folder === 'Production');
    f.dispatchEvent(new DragEvent('dragover', { bubbles: true, cancelable: true, dataTransfer: dt }));
    f.dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: dt }));
    td.dispatchEvent(new DragEvent('dragend', { bubbles: true, dataTransfer: dt })); })()`);
  check("drop onto a folder moves the VM there", await until(async () => (await vmCfg(B))?.vm.folder === "Production", 10000));
  check("name cell is draggable", await js(`${row(B)}.cells[0].draggable === true`));

  // context menu
  await openMenu(A);
  check("context menu opens for an rhyper VM", await js(`!!document.getElementById('vmmenu') && document.getElementById('ctxmenu').hidden`));
  const labels = await js(`[...document.querySelectorAll('#vmmenu > li[role=menuitem]')].map(l => l.firstChild.textContent).join()`);
  check("menu items", labels === "Connect console,Start,Shut down,Turn off,Pause,Checkpoint,Revert to,Replication,Clone,Move to node,Move to folder…,Edit tags…,Copy IP address,Add database…,Open folder,Settings…,Delete", labels);
  const dis = (l) => js(`${menuItem(l)}.getAttribute('aria-disabled') === 'true'`);
  check("running diskless VM: Start, Checkpoint (no disk), Delete, Clone disabled; Shut down, Pause enabled", (await dis("Start")) && (await dis("Checkpoint")) && (await dis("Delete")) && (await dis("Clone")) && !(await dis("Shut down")) && !(await dis("Pause")));
  check("no nodes: Move to node disabled; console disabled without VNC", (await dis("Move to node")) && (await dis("Connect console")));
  check("focus on the first enabled item", await js(`document.activeElement.closest('#vmmenu') !== null && document.activeElement.getAttribute('aria-disabled') !== 'true'`));
  await js(`document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }))`);
  check("ArrowDown moves focus", await js(`document.activeElement.firstChild.textContent`) !== "Start");
  await js(`${menuItem("Start")}.click()`);
  check("disabled item is inert", await js(`!!document.getElementById('vmmenu')`));
  await js(`document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`);
  check("Escape closes and returns focus to the row", await js(`!document.getElementById('vmmenu') && document.activeElement === ${row(A)}`));
  await js(`${row(A)}.dispatchEvent(new KeyboardEvent('keydown', { key: 'F10', shiftKey: true, bubbles: true }))`);
  check("Shift+F10 opens the menu", await js(`!!document.getElementById('vmmenu')`));
  await js(`window.prompt = () => 'prod, linux'`);
  await js(`${menuItem("Edit tags…")}.click()`);
  check("Edit tags works while the VM runs", await until(async () => (await vmCfg(A))?.vm.tags.join() === "prod,linux", 10000));
  await openMenu(A);
  await js(`${menuItem("Copy IP address")}.click()`);
  check("Copy IP address asks the guest", await until(`/^Copied \\d+\\.\\d+\\.\\d+\\.\\d+$/.test(document.getElementById('status').textContent) || /no IPv4/.test(document.getElementById('error').textContent)`, 60000),
    [await js(`document.getElementById('status').textContent`), await js(`document.getElementById('error').textContent`)]);
  await js(`document.getElementById('error').hidden = true`);

  // running VM with a disk: Checkpoint and Revert to enabled (live checkpoints), in the menu and the ribbon
  await js(`rhyper('vm_start', { name: '${B}', force: true }).then(() => refresh())`);
  await until(async () => (await vmCfg(B))?.running === true, 30000);
  await until(`${row(B)} && /running/i.test(${row(B)}.textContent)`, 15000);
  await openMenu(B);
  check("running disk VM: Checkpoint and Revert to enabled, Start disabled", !(await dis("Checkpoint")) && !(await dis("Revert to")) && (await dis("Start")));
  await js(`document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`);
  await js(`${row(B)}.click()`);
  check("running disk VM: ribbon Checkpoint enabled", await until(`document.querySelector('.rb[data-act=checkpoint]').disabled === false`, 5000));
  await js(`rhyper('vm_stop', { name: '${B}' }).then(() => refresh())`);
  await until(async () => (await vmCfg(B))?.running === false, 30000);
  await until(`!/running/i.test(${row(B)}.textContent)`, 15000);

  // Replication: without another node it says how to get one
  await openMenu(B);
  await js(`${menuItem("Replication")}.click()`);
  check("Replication submenu: no other node", await until(`[...document.querySelectorAll('#vmmenu .sub li')].some(l => /Add another rhyper node/.test(l.textContent))`, 10000));
  await js(`document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`);
  await js(`document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`);

  // stopped VM with a disk: Revert to, Clone
  await openMenu(B);
  check("stopped VM: Start, Checkpoint, Delete, Clone, Open folder enabled", !(await dis("Start")) && !(await dis("Checkpoint")) && !(await dis("Delete")) && !(await dis("Clone")) && !(await dis("Open folder")));
  await js(`${menuItem("Revert to")}.click()`);
  check("Revert to lists the checkpoints", await until(`[...document.querySelectorAll('#vmmenu .sub li[role=menuitem]')].some(l => l.textContent.startsWith('before-upgrade'))`, 10000));
  check("submenu: aria-expanded and focus inside", await js(`${menuItem("Revert to")}.getAttribute('aria-expanded') === 'true' && document.activeElement.closest('.sub') !== null`));
  await js(`document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true }))`);
  check("ArrowLeft closes the submenu", await js(`!document.querySelector('#vmmenu .sub') && document.activeElement === ${menuItem("Revert to")}`));
  await js(`${menuItem("Revert to")}.click()`);
  await until(`!!document.querySelector('#vmmenu .sub li[role=menuitem]')`, 10000);
  await js(`document.querySelector('#vmmenu .sub li[role=menuitem]').click()`);
  check("revert applies the checkpoint", await until(`/Reverted ${B} to before-upgrade/.test(document.getElementById('status').textContent)`, 20000), await js(`document.getElementById('error').textContent`));
  await openMenu(B);
  await js(`${menuItem("Clone")}.click()`);
  await until(`!!document.querySelector('#vmmenu .sub li[role=menuitem]')`, 5000);
  const sub = await js(`[...document.querySelectorAll('#vmmenu .sub li[role=menuitem]')].map(l => l.textContent + (l.getAttribute('aria-disabled') === 'true' ? '(off)' : '')).join()`);
  check("Clone submenu: linked off for a disk VM, full copy on", sub === "Clone (linked)(off),Clone (full copy),Clone to node(off)", sub);
  await js(`window.prompt = () => 'uitm-db2'`);
  await js(`[...document.querySelectorAll('#vmmenu .sub li[role=menuitem]')][1].click()`);
  check("full clone listed and selected", await until(`!!${row("uitm-db2")} && selected === 'rhyper:uitm-db2'`, 30000), await js(`document.getElementById('error').textContent`));
  const c = await vmCfg("uitm-db2");
  const folderPath = await js(`rhyper('vm_open_folder', { name: 'uitm-db2', open: false })`);
  check("clone has its own disk copy and the source's tags", c?.vm.disk.startsWith(folderPath + "\\") && existsSync(c.vm.disk) && c.vm.tags.join() === "dev", [c?.vm.disk, folderPath]);

  // checkpoint timeline in the details pane
  await js(`${row(B)}.click()`);
  await js(`document.querySelector('[data-det=cp]').click()`);
  check("checkpoint timeline: name, date, notes and Now", await until(`(() => { const t = document.querySelector('#det-body table.timeline'); if (!t) return false; const r = t.tBodies[0].rows[0];
    return r.cells[0].textContent === 'before-upgrade' && r.cells[1].textContent.includes('${new Date().getFullYear()}') && r.cells[2].textContent === 'clean install' && t.tFoot.textContent === 'Now'; })()`, 10000));
  check("timeline keeps Apply, Rename, Notes, Delete", await js(`[...document.querySelectorAll('#det-body tbody tr:first-child button')].map(b => b.textContent).join()`) === "Apply,Rename,Notes,Delete");
  await js(`document.querySelector('[data-det=summary]').click()`);

  // command palette
  const key = (k, o = {}) => js(`document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: '${k}', bubbles: true, cancelable: true, ...${JSON.stringify(o)} }))`);
  const type = (q) => js(`(() => { const i = document.getElementById('pal-input'); i.value = ${JSON.stringify(q)}; i.dispatchEvent(new Event('input')); })()`);
  const palTop = () => js(`document.querySelector('#pal-list [aria-selected=true]')?.textContent`);
  await key("k", { ctrlKey: true });
  check("Ctrl+K opens the palette with focus in the search box", await js(`!document.getElementById('palette').hidden && document.activeElement.id === 'pal-input'`));
  check("palette sections", await js(`[...document.querySelectorAll('.pal-sec')].map(s => s.textContent).join()`).then((s) => s.startsWith("COMMANDS,MACHINES") && s.endsWith("SETTINGS")));
  await type("uitmdb2");
  check("fuzzy match finds a machine", (await palTop())?.startsWith("uitm-db2"), await palTop());
  await key("Enter");
  check("Enter selects the machine and closes", await js(`document.getElementById('palette').hidden && selected === 'rhyper:uitm-db2'`));
  await key("k", { ctrlKey: true });
  await type("start uitm-db2");
  check("ribbon action for the selected VM", (await palTop()) === "Start: uitm-db2", await palTop());
  await type("zebra");
  check("settings: zebra toggle shows its state", (await palTop()) === "Zebra rowsOn", await palTop());
  await key("Enter");
  check("running a setting toggles it", await js(`!document.querySelector('.grid').classList.contains('zebra')`));
  await js(`window.rhyperUI.addCommands([{ label: 'Machines test command', hint: 'test', run: () => { window.__palRan = true; } }])`);
  await js(`window.rhyperUI.openPalette('machines test')`);
  check("addCommands: other modules' commands are listed", (await palTop()) === "Machines test commandtest", await palTop());
  await key("ArrowDown"); await key("ArrowUp");
  await key("Enter");
  check("Enter runs the command", await until(`window.__palRan === true`, 3000));
  await js(`window.rhyperUI.openPalette()`);
  await key("Escape");
  check("Escape closes the palette", await js(`document.getElementById('palette').hidden`));
  check("palette input is a labelled combobox over a listbox", await js(`(() => { const i = document.getElementById('pal-input'); return i.getAttribute('role') === 'combobox' && !!i.ariaLabel && document.getElementById('pal-list').getAttribute('role') === 'listbox'; })()`));

  if (process.env.SHOT) {
    await js(`(() => { const s = document.getElementById('group-by'); s.value = 'state'; s.dispatchEvent(new Event('change')); document.getElementById('toggle-zebra').click(); })()`);
    await cdp("Emulation.setDeviceMetricsOverride", { width: 1920, height: 1080, deviceScaleFactor: 1, mobile: false });
    await sleep(800);
    // Light Graphite accent, as concept #8 (the theme itself belongs to the shell)
    await js(`document.documentElement.style.setProperty('--accent', '#2F3B4A'); document.documentElement.style.setProperty('--accent-light', '#E8ECF1'); document.documentElement.style.setProperty('--accent-hover', '#DCE2EA')`);
    await js(`${row(B)}.click()`);
    await js(`(() => { const b = ${row(B)}.getBoundingClientRect(); ${row(B)}.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: b.left + 380, clientY: b.bottom })); })()`);
    await js(`${menuItem("Clone")}.dispatchEvent(new MouseEvent('mouseover', { bubbles: true }))`);
    await sleep(600);
    const s = await cdp("Page.captureScreenshot", { format: "png" });
    writeFileSync(process.env.SHOT, Buffer.from(s.result.data, "base64"));
    await cdp("Emulation.clearDeviceMetricsOverride");
    await js(`document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`);
    console.log(`screenshot: ${process.env.SHOT}`);
  }
} finally {
  await js(`localStorage.clear(); document.getElementById('vmmenu')?.remove()`).catch(() => {});
  await js(`rhyper('vm_stop', { name: '${A}' }).catch(() => {})`).catch(() => {});
  await js(`rhyper('vm_stop', { name: '${B}' }).catch(() => {})`).catch(() => {});
  for (const n of [A, B, "uitm-db2"]) await js(`rhyper('vm_delete', { name: '${n}' }).catch(() => {})`).catch(() => {});
  await js(`location.reload()`).catch(() => {});
}

console.log(failed ? `\n${failed} FAILED` : "\nALL PASSED");
ws.close();
process.exit(failed ? 1 : 0);

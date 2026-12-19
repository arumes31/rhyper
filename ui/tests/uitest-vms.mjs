// rhyper VMs in the UI: New VM dialog, serial console, power actions, delete.
// Run the app with RHYPER_HOME / RHYPER_RUNTIME pointing at a temp dir (see README).
setTimeout(() => { console.log("TIMEOUT: test hung"); process.exit(2); }, 12 * 60 * 1000);
const PKG = String.raw`D:\BUILD\openvmm\.packages\underhill-deps-private\x64`;
const VM = "uitest-vm";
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
let failed = 0;
const check = (name, ok, info = "") => { console.log(`${ok ? "PASS" : "FAIL"}  ${name}${ok ? "" : "  " + JSON.stringify(info)}`); if (!ok) failed++; };
const until = async (cond, ms = 30000) => { const end = Date.now() + ms; while (Date.now() < end) { if (await (typeof cond === "function" ? cond() : js(cond))) return true; await sleep(400); } return false; };
const row = (n) => `[...document.querySelectorAll('#rows tr')].find(r => r.cells[0].textContent === ${JSON.stringify(n)})`;
const cell = (n, i) => js(`${row(n)}?.cells[${i}].textContent`);
const btn = (a) => js(`document.querySelector('.rb[data-act="${a}"]').disabled`);
const fill = (fields) => js(`(() => { const f = document.getElementById('newvm-form'); for (const [k, v] of Object.entries(${JSON.stringify(fields)})) { if (f[k].type === 'checkbox') f[k].checked = v; else if (f[k] instanceof RadioNodeList) { f[k].value = v; [...f[k]].find(r => r.checked).dispatchEvent(new Event('change', { bubbles: true })); } else f[k].value = v; } })()`);
const submit = () => js(`document.getElementById('newvm-create').click()`); // validates every wizard step, then creates
const dialogOpen = () => js(`document.getElementById('newvm').open`);
const confirmYes = () => js(`window.confirm = () => true`);

await js(`location.reload()`); await sleep(3000);
await until(`document.querySelectorAll('#rows tr:not(.empty)').length > 0`);
check("isolated store: no rhyper VMs yet", (await js(`rows.filter(r => r.kind === 'rhyper').length`)) === 0);
check("no daemon error shown", await js(`document.getElementById('error').hidden`), await js(`document.getElementById('error').textContent`));
check("New VM enabled without a selection", !(await btn("new")));

// Dialog validation
await js(`document.querySelector('.rb[data-act=new]').click()`);
check("New VM opens the dialog", await dialogOpen());
await fill({ boot: "kernel", name: "../evil", kernel: `${PKG}\\vmlinux` });
await submit(); await sleep(500);
check("invalid name blocked by the form", await dialogOpen() && (await js(`rows.filter(r => r.kind === 'rhyper').length`)) === 0);
await fill({ boot: "kernel", name: VM, kernel: String.raw`C:\no\such\vmlinux` });
await submit();
check("missing kernel file reported in the dialog", await until(`!document.getElementById('newvm-error').hidden`, 10000) && /file not found/.test(await js(`document.getElementById('newvm-error').textContent`)));
await fill({ boot: "disk" });
check("UEFI mode shows the disk field only", await js(`!document.querySelector('[data-boot=disk]').hidden && document.querySelector('[data-boot=kernel]').hidden`));
await fill({ boot: "kernel" });
await js(`document.getElementById('newvm-cancel').click()`);
check("Cancel closes the dialog", !(await dialogOpen()));

// Create + start
await js(`document.querySelector('.rb[data-act=new]').click()`);
await fill({ boot: "kernel", name: VM, cpus: 2, memory_mb: 512, kernel: `${PKG}\\vmlinux`, initrd: `${PKG}\\initrd`, agent: true, start: true });
await submit();
check("Create closes the dialog", await until(async () => !(await dialogOpen()), 20000), await js(`document.getElementById('newvm-error').textContent`));
check("new VM listed as RHYPER, running", await until(async () => (await cell(VM, 2)) === "RHYPER" && (await cell(VM, 1)) === "Running"));
check("new VM is selected", await js(`selected === 'rhyper:${VM}'`));
check("NODE, CPUS and MEMORY columns", (await cell(VM, 7)) === "2" && (await cell(VM, 8)) === "512 MB" && (await cell(VM, 3)) === "This computer");
check("MEMORY USAGE column: working set of the running VM", await until(async () => /^\d+ MB$/.test(await cell(VM, 9)) && parseInt(await cell(VM, 9)) > 1, 10000), await cell(VM, 9));
check("details pane shows for the selected VM", await js(`!document.getElementById('details').hidden && document.querySelector('[data-det=summary]').getAttribute('aria-selected') === 'true'`));
const detText = () => js(`document.getElementById('det-body').textContent`);
check("Summary: state, firmware, CPUs, memory, uptime", await until(async () => { const t = await detText(); return /StateRunning/.test(t) && /FirmwareLinux direct boot/.test(t) && /Processors2/.test(t) && /Assigned memory512 MB/.test(t) && /Uptime\d\d:\d\d:\d\d/.test(t); }, 10000), await detText());
check("Summary: guest info through the agent", await until(async () => /Guest kernel\S+/.test(await detText()) && /Guest host name/.test(await detText()), 120000), await detText());
await js(`document.querySelector('[data-det=net]').click()`);
check("Networking tab: no adapter", /Virtual switchNone/.test(await detText()) && /rhyper NATNot connected/.test(await detText()), await detText());
await js(`document.querySelector('[data-det=summary]').click()`);
check("tree counts rhyper machines (1)", await js(`[...document.querySelectorAll('#tree div')].some(d => d.textContent === 'rhyper machines(1)')`));
check("running VM: Stop/Restart/Logs on, Start/Delete/Terminal off", !(await btn("stop")) && !(await btn("restart")) && !(await btn("logs")) && (await btn("start")) && (await btn("delete")) && (await btn("terminal")));

// Serial console in the dock
await js(`document.querySelector('.rb[data-act=logs]').click()`);
check("serial console opens in the dock", await js(`document.getElementById('dock-title').textContent.startsWith('Serial console: ${VM}')`));
check("guest boots to a shell (seen on serial)", await until(`document.getElementById('logs-text').textContent.includes('~ #')`, 60000), (await js(`document.getElementById('logs-text').textContent`)).slice(-300));
check("serial shows the Linux boot log", await js(`document.getElementById('logs-text').textContent.includes('Linux version')`));
check("guest agent installed and listening (seen on serial)", await until(`document.getElementById('logs-text').textContent.includes('rhyper-agent: 0.1.0 listening on /dev/ttyS1')`, 20000));
await js(`document.getElementById('dock-close').click()`);

// Restart, Stop, Start via context menu, Delete
await confirmYes();
await js(`document.querySelector('.rb[data-act=restart]').click()`);
check("while an action runs, all actions are disabled", await js(`busy && [...document.querySelectorAll('.rb[data-act]')].every(b => b.disabled)`));
await js(`document.querySelector('.rb[data-act=stop]').disabled = false; document.querySelector('.rb[data-act=stop]').click()`); // forced click mid-restart must be ignored
check("Restart: finishes and VM is running", await until(async () => !(await js(`busy`)) && (await cell(VM, 1)) === "Running", 30000));
check("Restart: no interleaved-action error", await js(`document.getElementById('error').hidden`), await js(`document.getElementById('error').textContent`));
await js(`document.querySelector('.rb[data-act=stop]').click()`);
check("stopped VM: MEMORY USAGE empty", await until(async () => (await cell(VM, 1)) === "Stopped" && (await cell(VM, 9)) === "", 30000));
check("Stop: VM stopped", await until(async () => (await cell(VM, 1)) === "Stopped", 30000), { state: await cell(VM, 1), error: await js(`document.getElementById('error').textContent`), status: await js(`document.getElementById('status').textContent`), sel: await js(`selected`), stopDisabled: await btn("stop") });
check("stopped VM: Delete and Start enabled", !(await btn("delete")) && !(await btn("start")));
// MACHINE contextual ribbon: the rhyper VM's own actions, which work
{
  const ctxActs = () => js(`[...document.querySelectorAll('#ribbon-ctx .rb[data-act]')].map(b => b.dataset.act).sort()`);
  const homeEnabled = () => js(`[...document.querySelectorAll('#ribbon-home .rb[data-act]')].filter(b => !b.disabled && b.dataset.act !== 'new').map(b => b.dataset.act).sort()`);
  await js(`document.getElementById('ctx-tab').click()`);
  check("MACHINE tab opens its own ribbon", await js(`!document.getElementById('ribbon-ctx').hidden && document.getElementById('ribbon-home').hidden`));
  let ca = await ctxActs();
  check("VM ctx ribbon: the stopped VM's enabled actions only", JSON.stringify(ca) === JSON.stringify(await homeEnabled()) && ["start", "settings", "delete"].every((a) => ca.includes(a)) && !ca.includes("stop") && !ca.includes("terminal"), [ca, await homeEnabled()]);
  await js(`document.querySelector('#ribbon-ctx .rb[data-act=start]').click()`);
  check("Start (MACHINE ribbon): running", await until(async () => (await cell(VM, 1)) === "Running", 30000));
  check("VM ctx ribbon rebuilds: Stop, no Start/Delete", await until(async () => { const a = await ctxActs(); return a.includes("stop") && !a.includes("start") && !a.includes("delete"); }, 10000), await ctxActs());
  await js(`document.querySelector('#ribbon-ctx .rb[data-act=stop]').click()`);
  check("Stop (MACHINE ribbon): stopped", await until(async () => (await cell(VM, 1)) === "Stopped", 30000));
  await js(`select(null)`);
  check("selecting nothing returns to HOME", await until(`document.getElementById('ctx-tab').hidden && !document.getElementById('ribbon-home').hidden && document.getElementById('ribbon-ctx').hidden`, 5000));
  await js(`select('rhyper:${VM}')`);
}
await js(`${row(VM)}.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 300, clientY: 300 }))`);
await js(`document.querySelector('#ctxmenu [data-act=start]').click()`);
check("Start (context menu): running", await until(async () => (await cell(VM, 1)) === "Running", 30000));
check("Delete refused while running (button off)", await btn("delete"));
await js(`document.querySelector('.rb[data-act=stop]').click()`);
await until(async () => (await cell(VM, 1)) === "Stopped", 30000);
let asked = "";
await js(`window.confirm = (m) => { window.__asked = m; return true; }`);
await js(`document.querySelector('.rb[data-act=delete]').click()`);
check("Delete asks for confirmation", /Delete VM uitest-vm/.test(await js(`window.__asked`)));
check("Delete removes the VM", await until(async () => (await js(`${row(VM)} === undefined`)), 15000));
check("selection cleared after delete", await js(`selected === null`));

// A VM with a converted VMDK disk and the agent: Shut down, then the checkpoints dialog
{
  const { writeFileSync, mkdtempSync } = await import("node:fs");
  const { join } = await import("node:path");
  const { tmpdir } = await import("node:os");
  const dir = mkdtempSync(join(tmpdir(), "rhyper-uidisk-"));
  const img = join(dir, "src.img"), vmdk = join(dir, "d.vmdk");
  writeFileSync(img, Buffer.alloc(1 << 20));
  const D = "uitest-disk";
  await js(`rhyper('disk_convert', { source: ${JSON.stringify(img)}, dest: ${JSON.stringify(vmdk)}, format: 'vmdk' })`);
  await js(`rhyper('vm_create', { name: '${D}', memory_mb: 512, kernel: ${JSON.stringify(PKG + "\\vmlinux")}, initrd: ${JSON.stringify(PKG + "\\initrd")}, agent: true, disk: ${JSON.stringify(vmdk)} }).then(() => rhyper('vm_start', { name: '${D}' })).then(() => refresh())`);
  await until(async () => (await cell(D, 1)) === "Running", 30000);
  await js(`document.querySelector('[data-det=net]').click()`); // no guest-info call while the power checks run
  await js(`${row(D)}.click()`);
  check("running VM with agent: Shut down and Checkpoint on (live checkpoints)", !(await btn("shutdown")) && !(await btn("checkpoint")));
  await js(`document.querySelector('.rb[data-act=pause]').click()`);
  check("Pause: state Paused; Resume on, Pause and Shut down off", await until(async () => (await cell(D, 1)) === "Paused", 15000) && !(await btn("resume")) && (await btn("pause")) && (await btn("shutdown")));
  await js(`document.querySelector('#ctxmenu [data-act=resume]').click()`);
  check("Resume (context menu): Running again", await until(async () => (await cell(D, 1)) === "Running", 15000) && (await btn("resume")));
  await confirmYes();
  await sleep(4000); // let the guest finish booting so the agent answers
  await js(`document.querySelector('.rb[data-act=shutdown]').click()`);
  check("Shut down: guest powers off", await until(async () => (await cell(D, 1)) === "Stopped", 60000), await js(`document.getElementById('error').textContent`));
  check("stopped VM with a disk: Checkpoint on, Shut down off", !(await btn("checkpoint")) && (await btn("shutdown")));
  await js(`document.querySelector('.rb[data-act=checkpoint]').click()`);
  check("Checkpoint opens the dialog", await until(`document.getElementById('cp').open && document.querySelector('#cp-list li.none') !== null`, 10000));
  const cpItems = () => js(`[...document.querySelectorAll('#cp-list li:not(.none) span')].map(s => s.textContent).join()`);
  const detText = () => js(`document.getElementById('det-body').textContent`);
  await js(`document.getElementById('cp-form').cp.value = 'cp1'; document.getElementById('cp-form').requestSubmit()`);
  check("create lists the checkpoint", await until(async () => (await cpItems()) === "cp1", 20000));
  await js(`document.getElementById('cp-form').cp.value = 'cp1'; document.getElementById('cp-form').requestSubmit()`);
  check("duplicate name refused in the dialog", await until(`!document.getElementById('cp-error').hidden && /already exists/.test(document.getElementById('cp-error').textContent)`, 10000));
  await js(`window.__asked = ''; window.confirm = (m) => { window.__asked = m; return true; }`);
  await js(`[...document.querySelectorAll('#cp-list li')].find(l => l.textContent.startsWith('cp1')).querySelector('button').click()`);
  check("Apply asks first and succeeds", await until(`/Apply checkpoint cp1/.test(window.__asked) && document.getElementById('cp-error').hidden`, 20000));
  await js(`[...document.querySelectorAll('#cp-list li')].find(l => l.textContent.startsWith('cp1')).querySelectorAll('button')[1].click()`);
  check("Delete removes the checkpoint", await until(async () => (await cpItems()) === "", 10000));
  await js(`document.getElementById('cp-form').cp.value = 'cp2'; document.getElementById('cp-form').requestSubmit()`);
  await until(async () => (await cpItems()) === "cp2", 20000);
  await js(`document.getElementById('cp-close').click()`);
  check("Close closes the dialog", !(await js(`document.getElementById('cp').open`)));
  // Checkpoints tab in the details pane: list with timestamp, rename, notes, apply, delete
  await js(`document.querySelector('[data-det=cp]').click()`);
  const cpRow = (n) => `[...document.querySelectorAll('#det-body tbody tr')].find(t => t.cells[0].textContent === '${n}')`;
  const cpBtn = (n, label) => js(`[...${cpRow(n)}.querySelectorAll('button')].find(b => b.textContent === '${label}').click()`);
  check("Checkpoints tab lists cp2 with its creation time", await until(`(${cpRow("cp2")})?.cells[1].textContent.includes('${new Date().getFullYear()}')`, 10000), await detText());
  await js(`window.prompt = () => 'base'`);
  await cpBtn("cp2", "Rename");
  check("Rename: checkpoint renamed", await until(`!!(${cpRow("base")}) && !(${cpRow("cp2")})`, 10000), await detText());
  await js(`window.prompt = () => 'clean install'`);
  await cpBtn("base", "Notes");
  check("Notes: shown in the list", await until(`(${cpRow("base")})?.cells[2].textContent === 'clean install'`, 10000), await detText());
  const stored = JSON.parse(await js(`rhyper('vm_checkpoint', { name: '${D}', op: 'list' })`));
  check("rhyperd stores name, notes and timestamp", stored.length === 1 && stored[0].name === "base" && stored[0].notes === "clean install" && Math.abs(stored[0].created * 1000 - Date.now()) < 600000, stored);
  await js(`window.prompt = () => 'bad name'`);
  await cpBtn("base", "Rename");
  check("Rename to an invalid name: error in the pane", await until(`!document.getElementById('det-error').hidden && /invalid/.test(document.getElementById('det-error').textContent)`, 10000));
  await js(`window.__asked = ''`);
  await cpBtn("base", "Apply");
  check("Apply (pane) asks first and succeeds", await until(`/Apply checkpoint base/.test(window.__asked) && document.getElementById('det-error').hidden`, 20000));
  await cpBtn("base", "Delete");
  check("Delete (pane) removes the checkpoint", await until(`!(${cpRow("base")}) && /No checkpoints yet/.test(document.getElementById('det-body').textContent)`, 10000), await detText());
  check("main error bar stays hidden", await js(`document.getElementById('error').hidden`), await js(`document.getElementById('error').textContent`));
  await js(`document.querySelector('[data-det=summary]').click()`);
  // Settings dialog (VM stopped)
  check("Settings enabled", !(await btn("settings")));
  await js(`document.querySelector('.rb[data-act=settings]').click()`);
  check("Settings opens with the VM's values", await js(`document.getElementById('vmset').open && document.getElementById('vmset-form').memory_mb.value === '512' && !document.getElementById('vmset-save').disabled`));
  check("Linux direct boot: firmware section hidden", await js(`document.querySelector('#vmset [data-fw]').hidden`));
  await js(`(() => { const f = document.getElementById('vmset-form'); f.cpus.value = 3; f.network.checked = true; f.mac.value = 'bad-mac'; f.requestSubmit(); })()`);
  check("invalid MAC refused in the dialog", await until(`!document.getElementById('vmset-error').hidden && /mac/.test(document.getElementById('vmset-error').textContent)`, 10000));
  // free host ports: the daemon refuses forwards on ports in use (mDNS often holds udp 5353)
  const freePort = async (udp) => { const m = await import(udp ? "node:dgram" : "node:net"); const s = udp ? m.createSocket("udp4") : m.createServer();
    await new Promise((r) => (udp ? s.bind(0, "127.0.0.1", r) : s.listen(0, "127.0.0.1", r))); const p = s.address().port; await new Promise((r) => s.close(r)); return p; };
  const tport = await freePort(false), uport = await freePort(true);
  await js(`(() => { const f = document.getElementById('vmset-form'); f.mac.value = '00-15-5D-AA-BB-CC'; f.auto_start.checked = true;
    document.getElementById('vmset-add-fwd').click(); document.getElementById('vmset-add-fwd').click();
    const fw = [...document.querySelectorAll('#vmset-fwd li')]; fw[0].querySelector('[data-k=host]').value = ${tport}; fw[0].querySelector('[data-k=guest]').value = 22;
    fw[1].querySelector('[data-k=proto]').value = 'udp'; fw[1].querySelector('[data-k=addr]').value = '127.0.0.1'; fw[1].querySelector('[data-k=host]').value = ${uport}; fw[1].querySelector('[data-k=guest]').value = 53; f.notes.value = 'from the UI';
    document.getElementById('vmset-add-drive').click(); const li = [...document.querySelectorAll('#vmset-drives li')].pop();
    li.querySelector('[data-k=path]').value = ${JSON.stringify(img)}; li.querySelector('[data-k=read_only]').checked = true;
    document.getElementById('vmset-add-drive').click(); const li2 = [...document.querySelectorAll('#vmset-drives li')].pop();
    li2.querySelector('[data-k=path]').value = ${JSON.stringify(img)}; li2.querySelector('[data-k=dvd]').checked = true; li2.querySelector('[data-k=dvd]').dispatchEvent(new Event('change'));
    window.__roOff = li2.querySelector('[data-k=read_only]').disabled; f.requestSubmit(); })()`);
  check("DVD drive: read-only toggle disabled", await js(`window.__roOff`));
  check("Save closes the dialog", await until(`!document.getElementById('vmset').open`, 10000), await js(`document.getElementById('vmset-error').textContent`));
  const saved = JSON.parse(await js(`rhyper('vm_list').then(l => JSON.stringify(JSON.parse(l).find(v => v.vm.name === '${D}').vm))`));
  check("settings stored by rhyperd", saved.cpus === 3 && saved.network && saved.mac === "00-15-5D-AA-BB-CC" && saved.port_forwards.join() === `tcp::${tport}-:22,udp:127.0.0.1:${uport}-:53` && saved.auto_start && saved.notes === "from the UI" && saved.drives[1].dvd && saved.drives[0].path === img, saved);
  check("read-only toggle stored", saved.drives[0].read_only === true && !saved.drives[0].dvd, saved.drives);
  check("grid shows 3 CPUs", await until(async () => (await cell(D, 7)) === "3", 10000));
  await js(`document.querySelector('.rb[data-act=settings]').click()`);
  check("reopened dialog shows the saved drives, read-only and forwards", await js(`(() => { const d = [...document.querySelectorAll('#vmset-drives li')], fw = [...document.querySelectorAll('#vmset-fwd li')];
    return d.length === 2 && d[0].querySelector('[data-k=read_only]').checked && fw.length === 2 && fw[1].querySelector('[data-k=proto]').value === 'udp' && fw[1].querySelector('[data-k=addr]').value === '127.0.0.1' && fw[1].querySelector('[data-k=guest]').value === '53'; })()`));
  await js(`(() => { document.querySelector('#vmset-fwd li button').click(); const d = document.querySelector('#vmset-drives li [data-k=read_only]'); d.checked = false; document.getElementById('vmset-form').requestSubmit(); })()`);
  await until(`!document.getElementById('vmset').open`, 10000);
  const saved2 = JSON.parse(await js(`rhyper('vm_list').then(l => JSON.stringify(JSON.parse(l).find(v => v.vm.name === '${D}').vm))`));
  check("removing a forward and clearing read-only are stored", saved2.port_forwards.join() === `udp:127.0.0.1:${uport}-:53` && saved2.drives[0].read_only === false, saved2);
  await js(`document.querySelector('[data-det=net]').click()`);
  check("Networking tab: NAT, MAC and port forwards", await until(async () => { const t = await detText(); return /rhyper NATConnected/.test(t) && /MAC address00-15-5D-AA-BB-CC/.test(t) && t.includes(`Port forwardsudp:127.0.0.1:${uport}-:53`); }, 10000), await detText());
  await js(`document.querySelector('[data-det=summary]').click()`);
  check("Summary: notes", await until(async () => /Notesfrom the UI/.test(await detText()), 10000), await detText());
  await js(`document.querySelector('.rb[data-act=delete]').click()`);
  check("disk VM deleted", await until(async () => (await js(`${row(D)} === undefined`)), 15000));
}

console.log(failed ? `\n${failed} FAILED` : "\nALL PASSED");
ws.close();
process.exit(failed ? 1 : 0);

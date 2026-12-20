// New VM wizard (ISO, existing disk, Linux kernel, template) and the Settings dialog (every section).
// Run the app with RHYPER_HOME / RHYPER_RUNTIME pointing at a temp dir (see README).
// RHYPER_ISO: a real installer ISO (attached read-only); SHOT_DIR: where the 1920x1080 screenshots go.
import { writeFileSync, mkdtempSync, existsSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
setTimeout(() => { console.log("TIMEOUT: test hung"); process.exit(2); }, 6 * 60 * 1000);
const PKG = String.raw`D:\BUILD\openvmm\.packages\underhill-deps-private\x64`;
const ISO = process.env.RHYPER_ISO || String.raw`D:\ISO\ubuntu-26.04.1-live-server-amd64.iso`;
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
const cell = (n, i) => js(`${row(n)}?.cells[${i}].textContent`);
const cfg = (n) => js(`rhyper('vm_list').then(l => JSON.parse(l).find(v => v.vm.name === '${n}')?.vm)`);
const OUT = process.env.SHOT_DIR || mkdtempSync(join(tmpdir(), "rhyper-uidlg-shots-"));
async function shot(name) {
  const d = await cdp("Page.captureScreenshot", { format: "png" });
  writeFileSync(join(OUT, name), Buffer.from(d.result.data, "base64"));
}
const F = `document.getElementById('newvm-form')`, S = `document.getElementById('vmset-form')`;
const step = () => js(`[...document.querySelectorAll('#newvm-steps li')].findIndex(li => li.className === 'on')`);
const next = () => js(`document.getElementById('newvm-next').click()`);
const set = (fields) => js(`(() => { const f = ${F}; for (const [k, v] of Object.entries(${JSON.stringify(fields)})) {
  if (f[k] instanceof RadioNodeList) { f.querySelector('input[name=' + k + '][value=' + v + ']').click(); continue; }
  if (f[k].type === 'checkbox') f[k].checked = v; else f[k].value = v; f[k].dispatchEvent(new Event('change', { bubbles: true })); } })()`);
const openWizard = async () => { await js(`rhyperUI.openNewVm()`); return until(`document.getElementById('newvm').open`, 5000); };
const create = () => js(`document.getElementById('newvm-create').click()`);
const closed = (d) => until(`!document.getElementById('${d}').open`, 30000);
const esc = async () => { for (const type of ["keyDown", "keyUp"]) await cdp("Input.dispatchKeyEvent", { type, key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 }); };

await cdp("Emulation.setDeviceMetricsOverride", { width: 1920, height: 1080, deviceScaleFactor: 1, mobile: false });
await js(`location.reload()`); await sleep(3000);
await until(`document.querySelectorAll('#rows tr:not(.empty)').length > 0`);
await js(`window.confirm = () => true; localStorage.removeItem('rhyper.isoLibrary')`);
// the throwaway store's runtime dir: a busy host must not refuse the ISO VM's start (the UI may not call host_settings)
if (process.env.RHYPER_RUNTIME) writeFileSync(join(process.env.RHYPER_RUNTIME, "host_settings.json"), JSON.stringify({ reserve_mb: 0 }));
const dir = mkdtempSync(join(tmpdir(), "rhyper-uidlg-"));
const blank = join(dir, "blank.img");
writeFileSync(blank, Buffer.alloc(1 << 20));
const V = { iso: "dlg-iso", disk: "dlg-disk", kernel: "dlg-kernel", tpl: "dlg-clone" };

try {
  // ---- Wizard: rail, chips, validation ----
  check("wizard opens (Esc closes it)", await openWizard() && (await esc(), await closed("newvm")));
  await openWizard();
  check("seven steps on the rail", (await js(`[...document.querySelectorAll('#newvm-steps button')].map(b => b.textContent.replace(/^\\S+\\s+/, '')).join('|')`)) === "Name and location|Install media|Firmware|CPU and memory|Disk|Network|Summary");
  check("Install from: ISO, Existing disk, Linux kernel, Template", (await js(`[...${F}.querySelectorAll('.rx-chips label')].map(l => l.textContent.trim()).join('|')`)) === "ISO image|Existing disk|Linux kernel|Template");
  check("firmware defaults to UEFI", await js(`${F}.firmware.value === ''`));
  await next();
  check("Next is blocked without a name", (await step()) === 0);
  await set({ name: "bad name!" }); await next();
  check("Next is blocked by an invalid name", (await step()) === 0);
  await set({ name: V.iso }); await next();
  check("Next goes to Install media", (await step()) === 1);
  await next();
  check("Next is blocked without an ISO", (await step()) === 1);
  check("rail step jump forward is validated too", (await js(`document.querySelectorAll('#newvm-steps button')[6].click(), 0`), await step()) === 1);

  // OS detection and recommendations
  await set({ iso: String.raw`D:\iso\Win11_24H2_English_x64.iso` });
  check("Windows ISO: detected, UEFI + Secure Boot (windows) + TPM, 4 vCPUs, 8 GB, 64 GB", await js(`(() => { const f = ${F}; return /Windows 11/.test(document.getElementById('newvm-os').textContent)
    && f.firmware.value === '' && f.secure_boot.checked && f.secure_boot_template.value === 'windows' && f.tpm.checked && f.cpus.value === '4' && f.memory_mb.value === '8192' && f.disk_size_gb.value === '64'; })()`),
    await js(`document.getElementById('newvm-os').textContent`));
  await set({ iso: ISO });
  check("Ubuntu ISO detected, 4 GB / 32 GB, no Secure Boot", await js(`(() => { const f = ${F}; return /^Ubuntu Server 26\\.04/.test(document.getElementById('newvm-os').textContent)
    && f.memory_mb.value === '4096' && f.disk_size_gb.value === '32' && !f.secure_boot.checked && !f.tpm.checked; })()`), await js(`document.getElementById('newvm-os').textContent`));
  await shot("wizard-install-media.png");
  await next();
  check("Firmware step", (await step()) === 2);
  await set({ firmware: "bios" });
  check("BIOS clears and disables Secure Boot and TPM", await js(`(() => { const f = ${F}; return !f.secure_boot.checked && f.secure_boot.disabled && f.tpm.disabled; })()`));
  await set({ firmware: "" });
  await next(); await set({ memory_mb: "1" }); await next();
  check("CPU and memory: too little memory blocks Next", (await step()) === 3);
  await set({ memory_mb: "2048" }); await next(); await set({ disk_size_gb: "8" }); await next();
  check("Network: NAT on for ISO installs", (await step()) === 5 && await js(`${F}.network.checked`));
  await next();
  check("Summary lists the choices", (await step()) === 6 && await js(`(() => { const t = document.getElementById('newvm-sum').textContent; return t.includes('${V.iso}') && t.includes('new 8 GB fixed VHD') && t.includes('UEFI') && t.includes('NAT'); })()`),
    await js(`document.getElementById('newvm-sum').textContent`));
  check("Create shown only on the summary", await js(`!document.getElementById('newvm-create').hidden && document.getElementById('newvm-next').hidden`));
  await shot("wizard-summary.png");
  await js(`document.querySelectorAll('#newvm-steps button')[1].click()`);
  check("rail goes back to a done step", (await step()) === 1 && await js(`document.querySelector('#newvm-steps li').className === 'done'`));
  await create(); // from any step: validates all, then creates
  check("ISO VM created, started, console opens", await closed("newvm") && await until(async () => (await cell(V.iso, 1)) === "Running", 30000)
    && await until(`document.getElementById('dock-title').textContent === 'Console: ${V.iso}'`, 15000), await js(`document.getElementById('newvm-error').textContent`));
  const ci = await cfg(V.iso);
  check("ISO VM: DVD read-only, new 8 GB disk, UEFI, NAT, VNC", ci && ci.drives[0].path === ISO && ci.drives[0].dvd && ci.drives[0].read_only && /disk\.vhd$/.test(ci.disk) && ci.firmware !== "bios" && ci.network && ci.vnc_port > 0 && ci.memory_mb === 2048, ci);
  await js(`document.getElementById('dock-close').click()`);
  check("ISO library remembers the ISO", (await js(`JSON.parse(localStorage.getItem('rhyper.isoLibrary'))[0]`)) === ISO);

  // Settings on a running VM: read-only
  await js(`rhyperUI.openSettings(rows.find(r => r.name === '${V.iso}'))`);
  check("running VM: note shown, OK and Apply disabled", await until(`document.getElementById('vmset').open`, 5000) && await js(`!document.getElementById('vmset-running').hidden && document.getElementById('vmset-save').disabled && document.getElementById('vmset-apply').disabled`));
  await shot("settings-running.png");
  await js(`document.getElementById('vmset-cancel').click()`);
  await js(`rhyper('vm_stop', { name: '${V.iso}' })`);

  // ---- Wizard: existing disk ----
  await openWizard();
  check("ISO library lists the ISO", await js(`[...document.querySelectorAll('#newvm-lib button')].some(b => b.textContent.includes('Ubuntu'))`));
  await set({ name: V.disk, boot: "disk" }); await next();
  check("disk mode shows the disk field", await js(`!${F}.disk.closest('[hidden]') && !!${F}.iso.closest('[hidden]')`));
  await create();
  check("Create without a disk path stays on Install media", (await step()) === 1 && await js(`document.getElementById('newvm').open`));
  await set({ disk: blank, firmware: "bios", start: false }); await create();
  check("disk VM created (stopped), raw disk used in place, BIOS", await closed("newvm") && await until(async () => (await cell(V.disk, 1)) === "Stopped", 15000) && (await cfg(V.disk))?.disk === blank && (await cfg(V.disk)).firmware === "bios", await js(`document.getElementById('newvm-error').textContent`));

  // ---- Wizard: Linux kernel ----
  if (existsSync(`${PKG}\\vmlinux`)) {
    await openWizard();
    await set({ name: V.kernel, boot: "kernel", kernel: `${PKG}\\vmlinux`, initrd: `${PKG}\\initrd`, cmdline: "console=ttyS0", agent: true, start: false });
    check("kernel mode: no network by default, firmware hidden", await js(`!${F}.network.checked && !!${F}.firmware.closest('[hidden]')`));
    await create();
    const ck = await closed("newvm") && await cfg(V.kernel);
    check("kernel VM: kernel, initrd, cmdline, agent", ck && ck.kernel.endsWith("vmlinux") && ck.initrd.endsWith("initrd") && ck.cmdline === "console=ttyS0" && ck.agent, ck || await js(`document.getElementById('newvm-error').textContent`));
  } else console.log(`SKIP  kernel path: no ${PKG}\\vmlinux`);

  // ---- Wizard: template ----
  await openWizard();
  await set({ name: V.tpl, boot: "template" });
  check("template lists stopped VMs with a disk", await until(`[...${F}.template.options].some(o => o.value === '${V.disk}')`, 10000));
  await set({ template: V.disk, start: false });
  check("template prefills firmware from the source", await js(`${F}.firmware.value === 'bios'`));
  await create();
  const ct = await closed("newvm") && await cfg(V.tpl);
  check("cloned VM has its own copy of the disk", ct && ct.disk !== blank && /disk\.vhd$/.test(ct.disk) && ct.firmware === "bios", ct);

  // ---- Settings: every section on the stopped disk VM ----
  await js(`rhyperUI.openSettings(rows.find(r => r.name === '${V.disk}'))`);
  await until(`document.getElementById('vmset').open`, 5000);
  check("hardware tree", (await js(`[...document.querySelectorAll('#vmset-tree > *')].map(b => b.textContent).join('|')`))
    === "Hardware|Firmware|Security|Memory|Processor|SCSI controller|Network adapter|Console|Management|Name|Notes|Integration services|Checkpoints|Automatic start and stop");
  check("nothing changed yet: Revert and Apply disabled", await js(`document.getElementById('vmset-revert').disabled && document.getElementById('vmset-apply').disabled`));
  const sec = (k) => js(`document.querySelector('#vmset-tree button[data-sec=${k}]').click()`);
  const edit = (expr) => js(`(() => { const f = ${S}; ${expr}; f.dispatchEvent(new Event('input')); })()`);
  const marked = (k) => js(`document.querySelector('#vmset-tree button[data-sec=${k}]').classList.contains('rx-changed')`);
  await sec("firmware"); await edit(`f.firmware.value = ''; f.boot_order.value = ''`);
  check("Firmware: change marked on field and tree", await marked("firmware") && await js(`${S}.firmware.closest('.rx-fld').classList.contains('rx-changed')`));
  await sec("security"); await edit(`f.secure_boot.checked = true; f.tpm.checked = true; f.secure_boot_template.value = 'uefi-ca'`);
  await sec("memory"); await edit(`f.memory_mb.value = 768`);
  await sec("processor"); await edit(`f.cpus.value = 3`);
  await sec("drives"); await js(`document.getElementById('vmset-add-drive').click(); document.querySelector('#vmset-drives li:last-child [data-k=path]').value = ${JSON.stringify(ISO)}; const d = document.querySelector('#vmset-drives li:last-child [data-k=dvd]'); d.checked = true; d.dispatchEvent(new Event('change', { bubbles: true }))`);
  check("SCSI controller: the new DVD drive shows in the tree", await js(`[...document.querySelectorAll('#vmset-tree button')].some(b => b.textContent.startsWith('DVD drive: ubuntu'))`));
  await sec("network"); await edit(`f.network.checked = true; f.mac.value = '00-15-5D-01-02-03'; document.getElementById('vmset-add-fwd').click(); const li = document.querySelector('#vmset-fwd li'); li.querySelector('[data-k=host]').value = 38080; li.querySelector('[data-k=guest]').value = 80`);
  await sec("console"); await edit(`f.vnc_port.value = 25901; f.display_resolution.value = '1920x1080'`);
  await sec("notes"); await edit(`f.notes.value = 'dialog test'`);
  await sec("auto"); await edit(`f.auto_start.checked = true; f.start_order.value = 2; f.auto_start_delay_s.value = 5; f.on_guest_reset.value = 'halt'`);
  check("every edited section is marked", (await Promise.all(["firmware", "security", "memory", "processor", "drives", "network", "console", "notes", "auto"].map(marked))).every(Boolean));
  await sec("network");
  await shot("settings-network.png");
  await js(`document.getElementById('vmset-revert').click()`);
  check("Revert drops every change", await js(`!document.querySelector('#vmset-tree .rx-changed') && ${S}.memory_mb.value === '${(await cfg(V.disk)).memory_mb}' && !document.querySelector('#vmset-fwd li')`));
  // the same edits again, then Apply
  await sec("firmware"); await edit(`f.firmware.value = ''`);
  await edit(`f.secure_boot.checked = true; f.tpm.checked = true; f.memory_mb.value = 768; f.cpus.value = 3; f.network.checked = true; f.mac.value = '00-15-5D-01-02-03';
    document.getElementById('vmset-add-fwd').click(); const li = document.querySelector('#vmset-fwd li'); li.querySelector('[data-k=host]').value = 38080; li.querySelector('[data-k=guest]').value = 80;
    f.vnc_port.value = 25901; f.display_resolution.value = '1920x1080'; f.notes.value = 'dialog test'; f.auto_start.checked = true; f.start_order.value = 2; f.auto_start_delay_s.value = 5; f.on_guest_reset.value = 'halt';
    document.getElementById('vmset-add-drive').click(); document.querySelector('#vmset-drives li:last-child [data-k=path]').value = ${JSON.stringify(ISO)}; document.querySelector('#vmset-drives li:last-child [data-k=dvd]').checked = true`);
  await js(`document.getElementById('vmset-apply').click()`);
  check("Apply keeps the dialog open and clears the marks", await until(`document.getElementById('vmset-error').hidden && !document.querySelector('#vmset-tree .rx-changed') && document.getElementById('vmset-apply').disabled`, 10000) && await js(`document.getElementById('vmset').open`), await js(`document.getElementById('vmset-error').textContent`));
  const cs = await cfg(V.disk);
  check("every section stored", cs.firmware !== "bios" && cs.secure_boot && cs.tpm && cs.memory_mb === 768 && cs.cpus === 3 && cs.drives[0]?.dvd && cs.network && cs.mac === "00-15-5D-01-02-03"
    && cs.port_forwards.join() === "tcp::38080-:80" && cs.vnc_port === 25901 && cs.display_resolution === "1920x1080" && cs.notes === "dialog test" && cs.auto_start && cs.start_order === 2 && cs.auto_start_delay_s === 5 && cs.on_guest_reset === "halt", cs);
  await sec("name");
  check("Name is read-only", await js(`document.getElementById('vmset-name').readOnly && document.getElementById('vmset-name').value === '${V.disk}'`));
  await sec("integration");
  check("Integration services: agent state", /Guest agent: not installed/.test(await js(`document.getElementById('vmset-agent').textContent`)));
  await sec("checkpoints");
  check("Checkpoints opens the checkpoint dialog", await js(`document.getElementById('vmset-cp').click(), 0`) === 0 && await until(`document.getElementById('cp').open && !document.getElementById('vmset').open`, 5000));
  await js(`document.getElementById('cp-close').click()`);
  // OK = apply + close; invalid MAC is shown in the dialog
  await js(`rhyperUI.openSettings(rows.find(r => r.name === '${V.disk}'))`);
  await until(`document.getElementById('vmset').open && ${S}.memory_mb.value === '768'`, 10000);
  await edit(`f.mac.value = 'bad'; f.requestSubmit()`);
  check("daemon error shown, dialog stays open", await until(`!document.getElementById('vmset-error').hidden`, 10000) && await js(`document.getElementById('vmset').open`));
  await edit(`f.mac.value = ''; f.notes.value = 'ok'`);
  await js(`document.getElementById('vmset-save').click()`);
  check("OK applies and closes", await closed("vmset") && (await cfg(V.disk)).notes === "ok" && (await cfg(V.disk)).mac === "");

  // kernel VM: firmware and security hidden
  if (existsSync(`${PKG}\\vmlinux`)) {
    await until(`rows.some(r => r.name === '${V.kernel}')`, 10000);
    await js(`rhyperUI.openSettings(rows.find(r => r.name === '${V.kernel}'))`);
    check("Linux VM: firmware hidden, kernel shown, agent installed", await until(`document.getElementById('vmset').open`, 5000) && await js(`document.querySelector('#vmset [data-fw]').hidden && /vmlinux/.test(document.getElementById('vmset-kernel').textContent) && /installed\\./.test(document.getElementById('vmset-agent').textContent)`));
    await esc();
    check("Esc closes Settings", await closed("vmset"));
  }
} finally {
  await js(`document.getElementById('newvm').close(); document.getElementById('vmset').close()`).catch(() => {});
  for (const n of Object.values(V)) await js(`rhyper('vm_stop', { name: '${n}' }).catch(() => {}).then(() => rhyper('vm_delete', { name: '${n}' })).catch(() => {})`);
  await cdp("Emulation.clearDeviceMetricsOverride");
  await js(`refresh()`);
}
console.log(`screenshots: ${OUT}`);
console.log(failed ? `\n${failed} FAILED` : "\nALL PASSED");
ws.close();
process.exit(failed ? 1 : 0);

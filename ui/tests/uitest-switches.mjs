// Virtual switches view, New switch / Delete, the VM Settings switch select, and the disk tool dialogs.
// Creates real HNS networks (private ones and one internal) and deletes them again.
// Run the app with RHYPER_HOME / RHYPER_RUNTIME pointing at a temp dir (see README).
setTimeout(() => { console.log("TIMEOUT: test hung"); process.exit(2); }, 5 * 60 * 1000);
const PKG = String.raw`D:\BUILD\openvmm\.packages\underhill-deps-private\x64`;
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
const setForm = (form, fields) => js(`(() => { const f = document.getElementById('${form}'); for (const [k, v] of Object.entries(${JSON.stringify(fields)})) { f[k].value = v; f[k].dispatchEvent(new Event('change')); } f.requestSubmit(); })()`);
const open = (dlg) => js(`document.getElementById('${dlg}').open`);
const err = (name) => js(`document.getElementById('${name}-error').hidden ? '' : document.getElementById('${name}-error').textContent`);
const P1 = "uitest-sw-p1", P2 = "uitest-sw-p2", I1 = "uitest-sw-in";
const created = [];

try {
  await js(`location.reload()`); await sleep(3000);
  await js(`window.confirm = () => true`);

  // Disk tools
  {
    const { mkdtempSync, existsSync } = await import("node:fs");
    const { join } = await import("node:path");
    const { tmpdir } = await import("node:os");
    const dir = mkdtempSync(join(tmpdir(), "rhyper-uidisk-"));
    const vhd = join(dir, "new.vhd"), qcow = join(dir, "out.qcow2");
    check("New disk / Convert disk always enabled (no data-act)", await js(`!document.getElementById('newdisk').disabled && !document.getElementById('convdisk').disabled`));
    await js(`document.getElementById('newdisk').click()`);
    check("New disk opens the dialog", await open("newdisk-dlg"));
    await setForm("newdisk-form", { path: vhd, size_gb: 1, format: "vhd" });
    check("New disk creates the file and closes", await until(async () => !(await open("newdisk-dlg")), 30000) && existsSync(vhd), await err("newdisk"));
    await js(`document.getElementById('convdisk').click()`);
    check("Convert disk opens with info hidden", await open("convdisk-dlg") && await js(`document.getElementById('convdisk-info').hidden`));
    await js(`document.getElementById('convdisk-form').source.value = ${JSON.stringify(vhd)}; document.getElementById('convdisk-inspect').click()`);
    check("Inspect shows disk_info", await until(`!document.getElementById('convdisk-info').hidden && /vpc|vhd/i.test(document.getElementById('convdisk-info').textContent)`, 15000), await js(`document.getElementById('convdisk-info').textContent`));
    await setForm("convdisk-form", { dest: qcow, format: "qcow2" });
    // Convert closes at once and runs as a background task; the result reaches the notifications
    const notes = () => js(`rhyperUI.notifications().map(n => n.level + ':' + n.text)`);
    check("Convert closes at once", await until(async () => !(await open("convdisk-dlg")), 5000), await err("convdisk"));
    check("Convert writes the QCOW2 (task done)", await until(async () => (await notes()).some((n) => n.startsWith("success:Convert") && n.includes("qcow2")), 60000) && existsSync(qcow), await notes());
    await js(`document.getElementById('convdisk').click()`);
    await setForm("convdisk-form", { source: join(dir, "missing.vmdk"), dest: join(dir, "x.vhd"), format: "vhd" });
    check("Convert error reaches the user as an error notification", await until(async () => (await notes()).some((n) => n.startsWith("error:Convert") && n.includes("missing.vmdk")), 15000), await notes());
  }

  // Switches view
  check("New switch disabled outside the switches view", await btn("newswitch"));
  await js(`document.querySelector('.section[data-view=switches]').click()`);
  check("switches view: columns", await until(`[...document.querySelectorAll('#head th')].map(t => t.textContent).join() === 'NAME,STATE,TYPE,SUBNET,ADAPTER'`, 10000));
  check("switches view: New switch enabled, tree entry shown", !(await btn("newswitch")) && await js(`document.querySelector('#tree div').textContent.startsWith('Virtual switches')`));

  await js(`document.querySelector('.rb[data-act=newswitch]').click()`);
  check("New switch opens; subnet and adapter hidden for private", await open("newswitch-dlg") && await js(`document.querySelector('#newswitch-dlg [data-sw=subnet]').hidden && document.querySelector('#newswitch-dlg [data-sw=adapter]').hidden`));
  await js(`(() => { const f = document.getElementById('newswitch-form'); f.type.value = 'internal'; f.type.dispatchEvent(new Event('change')); })()`);
  check("internal shows the subnet field", await js(`!document.querySelector('#newswitch-dlg [data-sw=subnet]').hidden`));
  await js(`(() => { const f = document.getElementById('newswitch-form'); f.type.value = 'external'; f.type.dispatchEvent(new Event('change')); })()`);
  check("external shows the adapter select", await js(`!document.querySelector('#newswitch-dlg [data-sw=adapter]').hidden`));
  await setForm("newswitch-form", { name: P1, type: "private" });
  created.push(P1);
  check("create private switch closes the dialog", await until(async () => !(await open("newswitch-dlg")), 60000), await err("newswitch"));
  check("private switch listed, selected", await until(async () => (await cell(P1, 2)) === "private") && await js(`selected === '${P1}'`));
  check("switch row selected: Delete enabled, Start off", !(await btn("delete")) && (await btn("start")));

  await js(`document.querySelector('.rb[data-act=newswitch]').click()`);
  await setForm("newswitch-form", { name: P1, type: "private" });
  check("duplicate name refused in the dialog", await until(async () => /already exists/.test(await err("newswitch")), 20000));
  await setForm("newswitch-form", { name: P2, type: "private" });
  created.push(P2);
  check("second private switch", await until(async () => !(await open("newswitch-dlg")), 60000) && await until(async () => (await cell(P2, 2)) === "private"), await err("newswitch"));

  await js(`document.querySelector('.rb[data-act=newswitch]').click()`);
  await setForm("newswitch-form", { name: I1, type: "internal", subnet: "192.168.231.0/24" });
  created.push(I1);
  const inErr = await (async () => { await until(async () => !(await open("newswitch-dlg")) || (await err("newswitch")) !== "", 90000); return err("newswitch"); })();
  if (/only one internal or nat|failed to create switch port/.test(inErr)) { console.log("SKIP  internal switch: host already has a host-attached switch (maybe another test run)"); created.pop(); await js(`document.getElementById('newswitch-cancel').click(); rhyper('switch_delete', { name: '${I1}' }).catch(() => {})`); }
  else check("internal switch with subnet listed", !inErr && await until(async () => (await cell(I1, 3)) === "192.168.231.0/24"), inErr);

  // VM Settings: Network switch select
  const VM = "uitest-swvm";
  await js(`rhyper('vm_create', { name: '${VM}', memory_mb: 256, kernel: ${JSON.stringify(PKG + "\\vmlinux")} })`);
  await js(`document.querySelector('.section[data-view=machines]').click()`);
  await until(async () => (await cell(VM, 1)) === "Stopped", 15000);
  await js(`${row(VM)}.click()`);
  await js(`document.querySelector('.rb[data-act=settings]').click()`);
  check("Settings: switch select lists None + the switches", await until(`document.getElementById('vmset').open && ['', '${P1}', '${P2}'].every(v => [...document.getElementById('vmset-form').switch.options].some(o => o.value === v))`, 10000) && await js(`document.getElementById('vmset-form').switch.value === ''`));
  await js(`(() => { const f = document.getElementById('vmset-form'); f.switch.value = '${P1}'; f.requestSubmit(); })()`);
  check("Save closes", await until(`!document.getElementById('vmset').open`, 10000), await err("vmset"));
  const sw = () => js(`rhyper('vm_list').then(l => JSON.parse(l).find(v => v.vm.name === '${VM}').vm.switch ?? '')`);
  check("switch stored by rhyperd", (await sw()) === P1, await sw());
  await js(`document.querySelector('.rb[data-act=settings]').click()`);
  check("reopened dialog shows the switch", await until(`document.getElementById('vmset').open && document.getElementById('vmset-form').switch.value === '${P1}'`, 10000));
  await js(`(() => { const f = document.getElementById('vmset-form'); f.switch.value = ''; f.requestSubmit(); })()`);
  await until(`!document.getElementById('vmset').open`, 10000);
  check("None clears the switch", (await sw()) === "", await sw());
  // in-use refusal: attach again, try deleting the switch
  await js(`rhyper('vm_configure', { name: '${VM}', switch: '${P2}' })`);
  await js(`document.querySelector('.section[data-view=switches]').click()`);
  await until(async () => (await cell(P2, 0)) === P2, 10000);
  await js(`${row(P2)}.click()`);
  await js(`window.__asked = ''; window.confirm = (m) => { window.__asked = m; return true; }`);
  await js(`document.querySelector('.rb[data-act=delete]').click()`);
  check("Delete asks first", /Delete virtual switch/.test(await js(`window.__asked`)));
  check("Delete refused while a VM uses the switch", await until(`!document.getElementById('error').hidden && /used by/.test(document.getElementById('error').textContent)`, 20000) && (await cell(P2, 0)) === P2);
  await js(`rhyper('vm_delete', { name: '${VM}' })`);
  await js(`document.getElementById('error').hidden = true`);

  // Delete via the context menu and the ribbon
  for (const n of [...created]) {
    await until(async () => (await cell(n, 0)) === n, 10000);
    await js(`${row(n)}.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 300, clientY: 300 }))`);
    await js(`document.querySelector('#ctxmenu [data-act=delete]').click()`);
    const gone = await until(async () => (await js(`${row(n)} === undefined`)), 60000);
    check(`Delete removes ${n}`, gone, await js(`document.getElementById('error').textContent`));
    if (gone) created.splice(created.indexOf(n), 1);
  }
  check("selection cleared after delete", await js(`selected === null`));
} finally {
  for (const n of created) await js(`rhyper('switch_delete', { name: '${n}' }).catch(String)`).then((r) => console.log(`cleanup ${n}: ${r}`));
  await js(`rhyper('vm_delete', { name: 'uitest-swvm' }).catch(() => {})`);
  await js(`document.querySelector('.section[data-view=machines]').click()`);
}

console.log(failed ? `\n${failed} FAILED` : "\nALL PASSED");
ws.close();
process.exit(failed ? 1 : 0);

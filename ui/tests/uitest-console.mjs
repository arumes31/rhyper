// Graphical console: a firmware-booted VM with a VNC port and a blank disk (BIOS: it prints "no boot device"
// on screen; this OpenVMM's UEFI draws nothing when it cannot boot), noVNC in the dock, screenshot, scale, fullscreen and Ctrl+Alt+Del.
// Run the app with RHYPER_HOME / RHYPER_RUNTIME pointing at a temp dir (see README).
import { writeFileSync, readFileSync, existsSync, rmSync, mkdtempSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
setTimeout(() => { console.log("TIMEOUT: test hung"); process.exit(2); }, 5 * 60 * 1000);
const VM = "uitest-console";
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
const pressed = (b) => js(`document.getElementById('${b}').getAttribute('aria-pressed') === 'true'`);
const nonBlank = `(() => { const c = document.querySelector('#vnc canvas'); if (!c || !c.width) return false;
  const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
  for (let i = 0; i < d.length; i += 4) if (d[i] | d[i + 1] | d[i + 2]) return true; return false; })()`;

await js(`location.reload()`); await sleep(3000);
await until(`document.querySelectorAll('#rows tr:not(.empty)').length > 0`);
await js(`window.confirm = () => true`);

const dir = mkdtempSync(join(tmpdir(), "rhyper-uicon-"));
const disk = join(dir, "blank.img");
writeFileSync(disk, Buffer.alloc(1 << 20)); // raw and empty: nothing to boot
const port = 20000 + Math.floor(Math.random() * 10000);
try {
  await js(`rhyper('vm_create', { name: '${VM}', memory_mb: 512, disk: ${JSON.stringify(disk)}, vnc_port: ${port}, firmware: 'bios' }).then(() => refresh())`);
  await until(`${row(VM)} !== undefined`, 10000);
  await js(`${row(VM)}.click()`);
  check("stopped VM: Console off", await btn("console"));
  await js(`rhyper('vm_start', { name: '${VM}' }).then(() => refresh())`);
  check("VM running", await until(async () => (await cell(VM, 1)) === "Running", 30000));
  check("running VM with a VNC port: Console on", await until(async () => !(await btn("console")), 10000));

  await js(`document.querySelector('.rb[data-act=console]').click()`);
  check("console opens in the dock", await js(`document.getElementById('dock-title').textContent === 'Console: ${VM}' && !document.getElementById('vnc').hidden`));
  check("console buttons shown, Copy all hidden", await js(`[...document.querySelectorAll('.vnc-only')].every(b => !b.hidden && b.title) && document.getElementById('dock-copy').hidden`));
  check("noVNC connects", await until(`dock?.rfb?._rfbConnectionState === 'connected'`, 30000), await js(`document.getElementById('vnc').textContent`));
  check("canvas shows the BIOS screen (non-blank pixels)", await until(nonBlank, 60000));
  check("boot splash gone once the VM draws", await until(`!document.querySelector('#vnc .vnc-splash')`, 5000));

  // Screenshot to PNG
  await js(`document.getElementById('vnc-shot').click()`);
  check("screenshot saved", await until(`!!dock?.shot`, 10000), await js(`document.getElementById('error').textContent`));
  const shot = await js(`dock.shot`);
  check("screenshot is a PNG file", !!shot && existsSync(shot) && readFileSync(shot).subarray(1, 4).toString() === "PNG", shot);
  if (shot && existsSync(shot)) rmSync(shot);

  // Scale to fit
  check("scale to fit on by default", (await pressed("vnc-scale")) && (await js(`dock.rfb.scaleViewport`)));
  await js(`document.getElementById('vnc-scale').click()`);
  check("scale toggled off", !(await pressed("vnc-scale")) && !(await js(`dock.rfb.scaleViewport`)));
  await js(`document.getElementById('vnc-scale').click()`);
  check("scale toggled on", (await pressed("vnc-scale")) && (await js(`dock.rfb.scaleViewport`)));

  // Fullscreen
  await js(`document.getElementById('vnc-full').click()`);
  check("fullscreen on: dock fills the window", await until(`document.body.classList.contains('console-full') && document.getElementById('dock').offsetHeight >= innerHeight - 1`, 5000));
  check("fullscreen on: window is fullscreen", await until(`appWindow.isFullscreen()`, 5000));
  await js(`document.getElementById('vnc-full').click()`);
  check("fullscreen off", await until(`!document.body.classList.contains('console-full') && appWindow.isFullscreen().then(f => !f)`, 5000));

  // Ctrl+Alt+Del: three keys down and up over the live connection
  await js(`window.__keys = []; { const s = dock.rfb.sendKey.bind(dock.rfb); dock.rfb.sendKey = (k, c, down) => { window.__keys.push(c + (down ? '+' : '-')); return s(k, c, down); }; }`);
  await js(`document.getElementById('vnc-cad').click()`);
  const keys = await js(`window.__keys.join()`);
  check("Ctrl+Alt+Del sent", keys === "ControlLeft+,AltLeft+,Delete+,Delete-,AltLeft-,ControlLeft-", keys);
  check("no error shown", await js(`document.getElementById('error').hidden`), await js(`document.getElementById('error').textContent`));

  await js(`document.getElementById('dock-close').click()`);
  check("close clears the console", await js(`document.getElementById('dock').hidden && document.getElementById('vnc').childElementCount === 0 && dock === null`));
  check("closing in fullscreen is not needed to restore layout", await js(`!document.body.classList.contains('console-full')`));

  // UEFI with nothing to boot draws nothing: the rhyper splash covers the black canvas, then explains
  await js(`rhyper('vm_stop', { name: '${VM}' }).then(() => rhyper('vm_configure', { name: '${VM}', firmware: 'uefi' })).then(() => rhyper('vm_start', { name: '${VM}' })).then(() => refresh())`);
  check("UEFI VM running", await until(async () => (await cell(VM, 1)) === "Running", 30000));
  await until(async () => !(await btn("console")), 10000);
  await js(`document.querySelector('.rb[data-act=console]').click()`);
  check("UEFI: splash with logo and spinner while the display is black", await until(`!!document.querySelector('#vnc .vnc-splash img[src="logo.svg"]') && !!document.querySelector('#vnc .vnc-splash .spinner') && document.querySelector('#vnc .vnc-splash img').naturalWidth > 0`, 10000));
  check("UEFI: splash explains after 20 s without a picture", await until(`document.querySelector('#vnc .vnc-splash.idle')?.textContent.includes('does not draw UEFI')`, 40000));
  await js(`document.getElementById('dock-close').click()`);

  // New VM > Install from ISO: new disk + ISO on a DVD drive, BIOS by default, NAT, console opens by itself
  await js(`rhyper('vm_stop', { name: '${VM}' }).catch(() => {})`);
  const iso = join(dir, "installer.iso");
  writeFileSync(iso, Buffer.alloc(1 << 20));
  const ISO_VM = "uitest-iso";
  await js(`document.querySelector('.rb[data-act=new]')?.click() ?? openNewVm()`);
  await until(`document.getElementById('newvm').open`, 5000);
  check("New VM offers Install from ISO", await js(`!!document.querySelector('#newvm input[name=boot][value=iso]')`));
  await js(`{ const f = document.getElementById('newvm-form'); f.name.value = '${ISO_VM}'; f.querySelector('input[name=boot][value=iso]').click();
    f.iso.value = ${JSON.stringify(iso)}; f.disk_size_gb.value = '2'; }`);
  check("ISO install defaults to BIOS, no UEFI warning", await js(`{ const f = document.getElementById('newvm-form'); f.firmware.value === 'bios' && document.getElementById('newvm-fw-hint').hidden && !f.querySelector('[data-boot~=iso]').hidden && f.network.checked }`));
  await js(`{ const f = document.getElementById('newvm-form'); f.firmware.value = ''; f.firmware.dispatchEvent(new Event('change', { bubbles: true })); }`);
  check("choosing UEFI shows the boot-screen warning", await js(`!document.getElementById('newvm-fw-hint').hidden`));
  await js(`{ const f = document.getElementById('newvm-form'); f.firmware.value = 'bios'; f.firmware.dispatchEvent(new Event('change', { bubbles: true })); }`);
  await js(`document.getElementById('newvm-create').click()`);
  check("ISO VM created and running", await until(async () => (await cell(ISO_VM, 1)) === "Running", 40000), await js(`document.getElementById('newvm-error').textContent`));
  const cfg = await js(`rhyper('vm_list', {}).then(t => JSON.parse(t)).then(l => l.find(v => v.vm.name === '${ISO_VM}')?.vm)`);
  check("ISO on a read-only DVD, new disk, BIOS, NAT, VNC", cfg && cfg.firmware === "bios" && cfg.drives?.[0]?.dvd && cfg.drives[0].path === iso && /disk\.vhd$/.test(cfg.disk) && cfg.network && cfg.vnc_port > 0, cfg);
  check("grid shows BIOS", (await cell(ISO_VM, 4)) === "BIOS", await cell(ISO_VM, 4));
  check("console opened by itself", await until(`document.getElementById('dock-title').textContent === 'Console: ${ISO_VM}'`, 10000));
  check("installer screen visible (BIOS draws)", await until(nonBlank, 60000));
  await js(`document.getElementById('dock-close').click()`);
  await js(`rhyper('vm_stop', { name: '${ISO_VM}' }).catch(() => {})`);
  await js(`rhyper('vm_delete', { name: '${ISO_VM}' }).catch(() => {}).then(() => refresh())`);
  check("ISO VM deleted", await until(`${row(ISO_VM)} === undefined`, 15000));
} finally {
  await js(`rhyper('vm_stop', { name: 'uitest-iso' }).catch(() => {})`);
  await js(`rhyper('vm_delete', { name: 'uitest-iso' }).catch(() => {})`);
  await js(`rhyper('vm_stop', { name: '${VM}' }).catch(() => {})`);
  await js(`rhyper('vm_delete', { name: '${VM}' }).catch(() => {}).then(() => refresh())`);
  check("VM deleted", await until(`${row(VM)} === undefined`, 15000));
  rmSync(dir, { recursive: true, force: true });
}

console.log(failed ? `\n${failed} FAILED` : "\nALL PASSED");
ws.close();
process.exit(failed ? 1 : 0);

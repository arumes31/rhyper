// rhyper nodes in the UI: Add node dialog (refusals, success), VMs on the node, Remove node.
// Starts its own node daemon (rhyperd serve --listen) with a separate store; the app runs as for uitest-vms.
setTimeout(() => { console.log("TIMEOUT: test hung"); process.exit(2); }, 8 * 60 * 1000);
const PKG = String.raw`D:\BUILD\openvmm\.packages\underhill-deps-private\x64`;
const VM = "nodevm";
import { spawn, execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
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
const nfill = (fields) => js(`(() => { const f = document.getElementById('addnode-form'); for (const [k, v] of Object.entries(${JSON.stringify(fields)})) f[k].value = v; f.requestSubmit(); })()`);
const nodeErr = () => js(`document.getElementById('addnode').open && !document.getElementById('addnode-error').hidden ? document.getElementById('addnode-error').textContent : ''`);
const treeHas = (label) => js(`[...document.querySelectorAll('#tree div span:first-of-type')].some(s => s.textContent === ${JSON.stringify(label)})`);

// the node: a second daemon with its own store and identity, TLS on 127.0.0.1
const RHYPERD = process.env.RHYPERD_EXE || String.raw`D:\BUILD\rhyper\rhyperd\target\debug\rhyperd.exe`;
const nodeHome = mkdtempSync(join(tmpdir(), "rhyper-uinode-"));
const env = { ...process.env, RHYPER_HOME: join(nodeHome, "vms"), RHYPER_RUNTIME: join(nodeHome, "run") };
// remote clients may only use files under the store or remote_roots: allow the test kernel folder
mkdirSync(join(nodeHome, "run"), { recursive: true });
writeFileSync(join(nodeHome, "run", "host_settings.json"), JSON.stringify({ remote_roots: [PKG] }));
const port = 17000 + Math.floor(Math.random() * 2000);
const daemon = spawn(RHYPERD, ["serve", "--listen", `127.0.0.1:${port}`], { env, stdio: "ignore" });
await sleep(1500);
const info = JSON.parse(JSON.parse(execFileSync(RHYPERD, ["mcp"], { env, input: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "node_info", arguments: {} } }) + "\n" }).toString().split("\n")[0]).result.content[0].text);
const cleanup = () => { try { daemon.kill(); } catch {} try { rmSync(nodeHome, { recursive: true, force: true }); } catch {} };

try {
  await js(`location.reload()`); await sleep(3000);
  await until(`document.querySelectorAll('#rows tr:not(.empty)').length > 0`);
  check("Add node enabled, Remove node disabled (no node selected)", !(await btn("addnode")) && (await btn("rmnode")));
  check("NODE column present", await js(`[...document.querySelectorAll('#head th')].some(h => h.textContent === 'NODE')`));

  await js(`document.querySelector('.rb[data-act=addnode]').click()`);
  check("Add node opens the dialog", await js(`document.getElementById('addnode').open`));
  // fingerprint with colons and upper case, as people copy it, is accepted later; first the refusals
  await nfill({ name: "n1", address: `127.0.0.1:${port}`, fingerprint: "ab".repeat(32), token: info.token });
  check("wrong fingerprint refused in the dialog", await until(async () => /fingerprint/.test(await nodeErr()), 15000), await nodeErr());
  await nfill({ name: "n1", address: `127.0.0.1:${port}`, fingerprint: info.fingerprint, token: "nope" });
  check("wrong token refused in the dialog", await until(async () => (await nodeErr()) !== "" && !/fingerprint/.test(await nodeErr()), 15000));
  const colons = info.fingerprint.toUpperCase().match(/../g).join(":");
  await nfill({ name: "n1", address: `127.0.0.1:${port}`, fingerprint: colons, token: info.token });
  check("Add closes the dialog", await until(`!document.getElementById('addnode').open`, 15000), await nodeErr());
  check("node appears in the tree and is selected", await until(() => treeHas("Node n1"), 10000) && await js(`node === 'Node n1'`));
  check("Remove node enabled on the node", !(await btn("rmnode")));

  // New VM on the node (dialog defaults to the selected node)
  await js(`document.querySelector('.rb[data-act=new]').click()`);
  check("New VM dialog offers the node and preselects it", await js(`document.getElementById('newvm-form').node.value === 'n1'`));
  await fill({ boot: "kernel", name: VM, memory_mb: 512, kernel: `${PKG}\\vmlinux`, initrd: `${PKG}\\initrd`, start: true });
  await submit();
  check("VM created on the node", await until(async () => !(await dialogOpen()), 30000), await js(`document.getElementById('newvm-error').textContent`));
  check("listed with NODE n1, running", await until(async () => (await cell(VM, 3)) === "n1" && (await cell(VM, 1)) === "Running", 30000));
  check("VM is filed under the node in the tree", await js(`rows.filter(currentNode().filter).some(r => r.name === '${VM}')`));
  check("it lives in the node's store", existsSync(join(nodeHome, "vms", VM, "vm.json")));

  await js(`document.querySelector('.rb[data-act=logs]').click()`);
  check("node VM serial console in the dock", await until(`document.getElementById('logs-text').textContent.includes('Linux version')`, 30000));
  await js(`document.getElementById('dock-close').click()`);
  await confirmYes();
  await js(`document.querySelector('.rb[data-act=stop]').click()`);
  check("Stop on the node", await until(async () => (await cell(VM, 1)) === "Stopped", 30000));
  await js(`document.querySelector('.rb[data-act=delete]').click()`);
  check("Delete on the node", await until(async () => (await js(`${row(VM)} === undefined`)), 15000));

  await js(`document.querySelector('.rb[data-act=rmnode]').click()`);
  check("Remove node removes it from the tree", await until(async () => !(await treeHas("Node n1")), 10000));
  check("no error shown", await js(`document.getElementById('error').hidden`), await js(`document.getElementById('error').textContent`));
} finally {
  cleanup();
}
console.log(failed ? `\n${failed} FAILED` : "\nALL PASSED");
ws.close();
process.exit(failed ? 1 : 0);

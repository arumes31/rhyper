// Databases view: the server list, a server's actions, the New database dialog with its target picker, and the
// Import dialog. Run the app against a store with a running VM that has database servers (DB_VM, default "dbdev",
// with PostgreSQL installed, e.g. by the mcp_e2e databases test kept running); without one only the empty view and
// the dialogs are checked. Never point it at the installed service's store.
setTimeout(() => { console.log("TIMEOUT: test hung"); process.exit(2); }, 6 * 60 * 1000);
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
const until = async (cond, ms = 30000) => { const end = Date.now() + ms; while (Date.now() < end) { if (await js(cond)) return true; await sleep(400); } return false; };
const VM = process.env.DB_VM || "dbdev";

// a refused scan is not an empty result: vm_databases is rejected for one page load. app.js takes invoke when it
// loads, so Tauri's global is replaced before the deferred scripts run; skipped where it cannot be replaced
const dbText = `(document.querySelector('.dbview')?.textContent ?? '')`;
await cdp("Page.enable"); // without it Chrome does not run the script
const refuse = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: `document.addEventListener('readystatechange', () => {
  if (document.readyState !== 'interactive') return;
  try {
    const t = window.__TAURI__, c = t.core;
    t.core = { ...c, invoke: (cmd, a, ...r) => (a?.tool === 'vm_databases' ? Promise.reject('scan refused (uitest)') : c.invoke(cmd, a, ...r)) };
    window.__dbRefused = t.core !== c;
  } catch {}
})` });
await js(`location.reload()`); await sleep(3000);
await until(`typeof VIEWS !== 'undefined' && !!VIEWS.databases`);
if (await js(`!!window.__dbRefused`)) {
  await js(`document.querySelector('.section[data-view=databases]').click()`);
  check("a refused scan says so, with the reason", await until(`${dbText}.includes('Scan failed') && ${dbText}.includes('This computer: scan refused (uitest)')`), await js(dbText));
  check("a refused scan does not read as no servers", await js(`!${dbText}.includes('No database servers found') && document.querySelector('.dbview tr.empty')?.textContent === 'Unknown: the scan failed.'`));
  check("status bar marks the list incomplete", await js(`document.getElementById('status').textContent.includes('scan failed')`));
} else console.log("      window.__TAURI__.core cannot be replaced here: refused-scan checks skipped");
await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: refuse.result.identifier });

await js(`location.reload()`); await sleep(3000);
await until(`typeof VIEWS !== 'undefined' && !!VIEWS.databases`);
await js(`window.confirm = () => true`);
check("Databases section and rail button", await js(`!!document.querySelector('.section[data-view=databases]') && !!document.querySelector('#rail [data-view=databases]')`));
await js(`document.querySelector('.section[data-view=databases]').click()`);
check("view drawn", await until(`!!document.querySelector('.dbview table.dbs')`));
check("a working scan reports no failure", await js(`!${dbText}.includes('Scan failed') && !document.getElementById('status').textContent.includes('scan failed')`));
const vmUp = await js(`rhyper('vm_list').then(t => JSON.parse(t).some(x => x.vm.name === '${VM}' && x.running))`);
if (vmUp) {
  // detection runs in the background: Rescan waits for it
  await js(`[...document.querySelectorAll('.dbview .bar button')].find(b => b.textContent === 'Rescan').click()`);
  check("servers listed", await until(`[...document.querySelectorAll('.dbview table.dbs tbody tr')].some(tr => tr.textContent.includes('PostgreSQL') && tr.textContent.includes('${VM}'))`, 120000));
  check("node and state columns", await js(`(() => { const tr = [...document.querySelectorAll('.dbview table.dbs tbody tr')].find(tr => tr.textContent.includes('PostgreSQL')); return tr.cells[1].textContent === 'This computer' && tr.cells[5].textContent === 'Running'; })()`));
  await js(`[...document.querySelectorAll('.dbview table.dbs tbody tr')].find(tr => tr.textContent.includes('PostgreSQL')).click()`);
  check("server detail", await until(`!!document.querySelector('.dbdet h2')`));
  await js(`[...document.querySelectorAll('.dbdet button')].find(b => b.textContent === 'Health').click()`);
  check("health action", await until(`document.querySelector('.dbdet .dbout')?.textContent.includes('health: ok')`, 60000), await js(`document.querySelector('.dbout')?.textContent`));
  check("access reported", await js(`document.querySelector('.dbdet .dbout').textContent.includes('rhyper admin access')`));

  // New database on the existing server, picked in the target picker
  await js(`[...document.querySelectorAll('.dbview .bar button')].find(b => b.textContent.startsWith('New database')).click()`);
  check("New database dialog", await until(`!!document.querySelector('dialog.dbdlg[open]')`));
  const groups = await js(`[...document.querySelectorAll('dialog.dbdlg select[name=target] optgroup')].map(g => g.label)`);
  check("target picker grouped by node and VM, with New server", groups.some((g) => g.includes(VM)) && groups.includes("New server"), groups);
  check("new VM offered", await js(`[...document.querySelectorAll('dialog.dbdlg select[name=target] option')].some(o => o.value === 'new')`));
  await js(`(() => { const f = document.querySelector('dialog.dbdlg form'); const s = f.elements.target; s.value = [...s.options].find(o => o.value.startsWith('s:') && o.textContent.startsWith('PostgreSQL')).value;
    f.elements.database.value = 'uitest_db'; f.querySelector('button[type=submit]').click(); })()`);
  check("database created", await until(`document.querySelector('.dbout')?.textContent.includes('created database uitest_db')`, 90000), await js(`document.querySelector('.dbout')?.textContent`));
  await js(`[...document.querySelectorAll('.dbview table.dbs tbody tr')].find(tr => tr.textContent.includes('PostgreSQL')).click()`);
  await until(`!!document.querySelector('.dbdet')`);
  await js(`[...document.querySelectorAll('.dbdet button')].find(b => b.textContent === 'Databases').click()`);
  check("databases table", await until(`[...document.querySelectorAll('.dbdet table tr')].some(tr => tr.textContent.includes('uitest_db'))`, 60000));
  await js(`[...document.querySelectorAll('.dbdet table tr')].find(tr => tr.textContent.includes('uitest_db')).querySelector('button:last-child').click()`);
  check("drop with confirmation", await until(`document.querySelector('.dbout')?.textContent.includes('dropped database uitest_db')`, 60000));
  // a password field is masked and checked before anything is sent
  await js(`[...document.querySelectorAll('.dbview table.dbs tbody tr')].find(tr => tr.textContent.includes('PostgreSQL')).click()`);
  await until(`!!document.querySelector('.dbdet')`);
  await js(`[...document.querySelectorAll('.dbdet button')].find(b => b.textContent.startsWith('New user')).click()`);
  await until(`!!document.querySelector('dialog.dbdlg[open]')`);
  check("password input masked", await js(`document.querySelector('dialog.dbdlg input[name=password]').type === 'password'`));
  await js(`(() => { const f = document.querySelector('dialog.dbdlg form'); f.elements.user.value = 'x'; f.elements.password.value = 'bad pw'; f.querySelector('button[type=submit]').click(); })()`);
  check("weak password refused in the dialog", await js(`!document.querySelector('dialog.dbdlg .error').hidden`));
  await js(`[...document.querySelectorAll('dialog.dbdlg button')].find(b => b.textContent === 'Cancel').click()`);
} else console.log(`      no running VM ${VM}: server checks skipped`);

// Import dialog: target picker, file-or-URL source, replace
await js(`[...document.querySelectorAll('.dbview .bar button')].find(b => b.textContent.startsWith('Import')).click()`);
check("Import dialog", await until(`!!document.querySelector('dialog.dbdlg[open]')`));
check("import fields", await js(`['target', 'engine', 'source', 'database', 'replace'].every(n => document.querySelector('dialog.dbdlg [name=' + n + ']'))`));
await js(`(() => { const f = document.querySelector('dialog.dbdlg form'); f.elements.engine.value = 'mssql'; f.elements.engine.dispatchEvent(new Event('change')); })()`);
check("SQL Server shows the licence checkbox, unchecked", await js(`(() => { const l = document.querySelector('dialog.dbdlg [data-f=accept_eula]'); return !l.hidden && !l.querySelector('input').checked; })()`));
await js(`[...document.querySelectorAll('dialog.dbdlg button')].find(b => b.textContent === 'Cancel').click()`);
check("dialog closed", await until(`!document.querySelector('dialog.dbdlg')`));
// the VM context menu offers it
await js(`document.querySelector('.section[data-view=machines]').click()`);
await sleep(1500);
check("Add database… in the VM menu", await js(`(() => { const r = rows.find(r => r.kind === 'rhyper'); if (!r) return true; rhyperUI && VIEWS.machines.menu(r, 10, 10); const ok = [...document.querySelectorAll('#vmmenu li')].some(li => li.textContent.startsWith('Add database')); document.dispatchEvent(new MouseEvent('mousedown')); return ok; })()`));
console.log(failed ? `FAILED ${failed}` : "PASSED");
process.exit(failed ? 1 : 0);

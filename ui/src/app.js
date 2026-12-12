const { invoke } = window.__TAURI__.core;
const $ = (id) => document.getElementById(id);
const svg = (icon) => `<svg><use href="#i-${icon}"/></svg>`;

const KINDS = { wsl: "WSL distributions", rhyper: "rhyper machines" };
let vms = [];
let filterKind = null;   // tree selection: null = all
let selected = null;     // selected vm name
let sort = { key: "name", dir: 1 };

function el(tag, props = {}, children = []) {
  const e = Object.assign(document.createElement(tag), props);
  e.append(...children);
  return e;
}

function renderTree() {
  const counts = {};
  for (const v of vms) counts[v.kind] = (counts[v.kind] || 0) + 1;
  const node = (label, icon, kind, count) => {
    const row = el("div", { className: filterKind === kind ? "sel" : "", tabIndex: 0 });
    row.innerHTML = svg(icon);
    row.append(el("span", { textContent: label }), el("span", { className: "count", textContent: count == null ? "" : `(${count})` }));
    row.onclick = () => { filterKind = kind; render(); };
    return row;
  };
  const kids = el("ul", { role: "group" }, Object.entries(KINDS).map(([k, label]) =>
    el("li", { role: "treeitem" }, [node(label, "vm", k, counts[k] || 0)])));
  $("tree").replaceChildren(el("li", { role: "treeitem" }, [node("This computer", "host", null), kids]));
}

function renderRows() {
  const q = $("search").value.trim().toLowerCase();
  const rows = vms
    .filter((v) => (!filterKind || v.kind === filterKind) && v.name.toLowerCase().includes(q))
    .sort((a, b) => String(a[sort.key]).localeCompare(String(b[sort.key])) * sort.dir);
  if (!rows.length) {
    $("rows").replaceChildren(el("tr", { className: "empty" }, [el("td", { colSpan: 6, textContent: "No machines to show." })]));
    return;
  }
  $("rows").replaceChildren(...rows.map((v) => {
    const name = el("td");
    name.innerHTML = svg("vm");
    name.append(el("span", { textContent: v.name })); // textContent: names come from the system
    const state = el("td", {}, [el("span", { className: "dot" + (v.running ? " on" : "") }), v.running ? "Running" : "Stopped"]);
    const tr = el("tr", { className: v.name === selected ? "sel" : "", tabIndex: 0 }, [
      name, state, el("td", { textContent: v.kind.toUpperCase() }), el("td", { textContent: v.version }),
      el("td", { textContent: v.default ? "Yes" : "" }), el("td", { textContent: v.protected ? "Yes" : "No" }),
    ]);
    tr.onclick = () => select(v.name);
    tr.ondblclick = () => run("terminal");
    tr.onkeydown = (e) => { if (e.key === "Enter") run("terminal"); if (e.key === "Delete") run("delete"); };
    tr.oncontextmenu = (e) => { e.preventDefault(); select(v.name); openMenu(e.clientX, e.clientY); };
    return tr;
  }));
}

// rhyper VM actions need rhyperd; until then only WSL distros have actions.
function actionEnabled(act) {
  const v = vms.find((x) => x.name === selected);
  if (!v || v.kind !== "wsl") return false;
  return {
    start: !v.running, stop: v.running, restart: v.running, terminal: true,
    default: !v.default, delete: !v.protected,
  }[act] ?? false;
}

const CONFIRM = {
  stop: (n) => `Stop ${n}? Programs running in it will be closed.`,
  restart: (n) => `Restart ${n}? Programs running in it will be closed.`,
  delete: (n) => `Delete ${n}? This unregisters the distribution and permanently erases its files.`,
};

async function run(act) {
  const v = vms.find((x) => x.name === selected);
  if (!v || !actionEnabled(act)) return;
  if (CONFIRM[act] && !confirm(CONFIRM[act](v.name))) return;
  if (v.name.startsWith("docker-desktop") && (act === "stop" || act === "restart") && !confirm(`${v.name} runs Docker Desktop's engine. Stop it anyway?`)) return;
  $("status").textContent = `${act} ${v.name}…`;
  try {
    if (act === "restart") {
      await invoke("wsl_action", { name: v.name, action: "stop" });
      await invoke("wsl_action", { name: v.name, action: "start" });
    } else {
      await invoke("wsl_action", { name: v.name, action: act });
    }
    if (act === "delete") selected = null;
  } catch (e) {
    showError(e);
  }
  await refresh();
}

function showError(e) {
  $("error").textContent = String(e);
  $("error").hidden = false;
}

function renderSelection() {
  const has = vms.some((v) => v.name === selected);
  $("ctx-tab").hidden = $("ctx-label").hidden = !has;
  document.querySelectorAll(".rb[data-act]").forEach((b) => { b.disabled = !actionEnabled(b.dataset.act); });
}

function render() {
  renderTree();
  renderRows();
  renderSelection();
  document.querySelectorAll(".grid th").forEach((th) => {
    th.setAttribute("aria-sort", th.dataset.sort === sort.key ? (sort.dir > 0 ? "ascending" : "descending") : "none");
  });
  const running = vms.filter((v) => v.running).length;
  $("status").textContent = `${vms.length} machines, ${running} running`;
}

function select(name) { selected = name; render(); }

function openMenu(x, y) {
  const m = $("ctxmenu");
  m.querySelectorAll("[data-act]").forEach((li) => li.classList.toggle("disabled", !actionEnabled(li.dataset.act)));
  m.hidden = false;
  m.style.left = Math.min(x, innerWidth - m.offsetWidth - 4) + "px";
  m.style.top = Math.min(y, innerHeight - m.offsetHeight - 4) + "px";
}

async function refresh() {
  try {
    vms = await invoke("list_vms");
  } catch (e) {
    showError(e);
  }
  render();
}

document.querySelectorAll(".grid th").forEach((th) => th.addEventListener("click", () => {
  sort = { key: th.dataset.sort, dir: sort.key === th.dataset.sort ? -sort.dir : 1 };
  render();
}));
$("search").addEventListener("input", renderRows);
$("refresh").addEventListener("click", () => { $("error").hidden = true; refresh(); });
document.querySelectorAll(".rb[data-act]").forEach((b) => b.addEventListener("click", () => run(b.dataset.act)));
$("ctxmenu").addEventListener("click", (e) => { const a = e.target.dataset.act; if (a) run(a); });
$("wsl-shutdown").addEventListener("click", async () => {
  if (!confirm("Shut down WSL? Every distribution stops, including Docker Desktop's engine.")) return;
  try { await invoke("wsl_shutdown"); } catch (e) { showError(e); }
  await refresh();
});
document.addEventListener("click", () => { $("ctxmenu").hidden = true; });
document.addEventListener("keydown", (e) => { if (e.key === "Escape") $("ctxmenu").hidden = true; });
const appWindow = window.__TAURI__.window.getCurrentWindow();
$("win-min").addEventListener("click", () => appWindow.minimize());
$("win-max").addEventListener("click", () => appWindow.toggleMaximize());
$("win-close").addEventListener("click", () => appWindow.close());
refresh();
setInterval(refresh, 5000);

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
    $("rows").replaceChildren(el("tr", { className: "empty" }, [el("td", { colSpan: 4, textContent: "No machines to show." })]));
    return;
  }
  $("rows").replaceChildren(...rows.map((v) => {
    const name = el("td");
    name.innerHTML = svg("vm");
    name.append(el("span", { textContent: v.name })); // textContent: names come from the system
    const state = el("td", {}, [el("span", { className: "dot" + (v.running ? " on" : "") }), v.running ? "Running" : "Stopped"]);
    const tr = el("tr", { className: v.name === selected ? "sel" : "", tabIndex: 0 }, [
      name, state, el("td", { textContent: v.kind.toUpperCase() }), el("td", { textContent: v.protected ? "Yes" : "No" }),
    ]);
    tr.onclick = () => select(v.name);
    tr.oncontextmenu = (e) => { e.preventDefault(); select(v.name); openMenu(e.clientX, e.clientY); };
    return tr;
  }));
}

// shortcut: no VM actions exist until rhyperd runs, so every action stays disabled.
function actionEnabled(act) {
  return false;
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
  $("error").hidden = true;
  try {
    vms = await invoke("list_vms");
  } catch (e) {
    $("error").textContent = String(e);
    $("error").hidden = false;
  }
  render();
}

document.querySelectorAll(".grid th").forEach((th) => th.addEventListener("click", () => {
  sort = { key: th.dataset.sort, dir: sort.key === th.dataset.sort ? -sort.dir : 1 };
  render();
}));
$("search").addEventListener("input", renderRows);
$("refresh").addEventListener("click", refresh);
document.addEventListener("click", () => { $("ctxmenu").hidden = true; });
document.addEventListener("keydown", (e) => { if (e.key === "Escape") $("ctxmenu").hidden = true; });
refresh();
setInterval(refresh, 5000);

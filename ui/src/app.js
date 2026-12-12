const { invoke } = window.__TAURI__.core;
const $ = (id) => document.getElementById(id);
const svg = (icon) => `<svg><use href="#i-${icon}"/></svg>`;
const yes = (b) => (b ? "Yes" : "No");

// Each section: tree nodes (filters), columns, how to load rows, and its actions.
// Rows carry `id` (unique key) and `name` (search text).
const VIEWS = {
  machines: {
    icon: "vm",
    tree: [
      { label: "This computer", icon: "host", filter: null },
      { label: "WSL distributions", icon: "vm", filter: (r) => r.kind === "wsl", indent: true },
      { label: "rhyper machines", icon: "vm", filter: (r) => r.kind === "rhyper", indent: true },
    ],
    columns: [["name", "NAME"], ["state", "STATE"], ["kindLabel", "TYPE"], ["version", "VERSION"], ["defaultLabel", "DEFAULT"], ["protectedLabel", "PROTECTED"]],
    async load() {
      return (await invoke("list_vms")).map((v) => ({
        ...v, id: v.name, state: v.running ? "Running" : "Stopped", kindLabel: v.kind.toUpperCase(),
        defaultLabel: v.default ? "Yes" : "", protectedLabel: yes(v.protected),
      }));
    },
    enabled(v, act) {
      if (v.kind !== "wsl") return false;
      return { start: !v.running, stop: v.running, restart: v.running, terminal: true, default: !v.default, delete: !v.protected }[act] ?? false;
    },
    confirm: {
      stop: (v) => `Stop ${v.name}? Programs running in it will be closed.` + (v.name.startsWith("docker-desktop") ? " This also stops Docker Desktop's engine." : ""),
      restart: (v) => `Restart ${v.name}? Programs running in it will be closed.` + (v.name.startsWith("docker-desktop") ? " This also restarts Docker Desktop's engine." : ""),
      delete: (v) => `Delete ${v.name}? This permanently erases its files.`,
    },
    async act(v, act) {
      if (act === "restart") {
        await invoke("wsl_action", { name: v.name, action: "stop" });
        return invoke("wsl_action", { name: v.name, action: "start" });
      }
      return invoke("wsl_action", { name: v.name, action: act });
    },
    status: (rows) => `${rows.length} machines, ${rows.filter((r) => r.running).length} running`,
  },
  docker: {
    icon: "container",
    tree: [
      { label: "All containers", icon: "container", filter: null },
      { label: "Running", icon: "container", filter: (r) => r.state === "running", indent: true },
      { label: "Stopped", icon: "container", filter: (r) => r.state !== "running", indent: true },
    ],
    columns: [["name", "NAME"], ["state", "STATE"], ["image", "IMAGE"], ["status", "STATUS"], ["ports", "PORTS"], ["short", "ID"]],
    async load() {
      return (await invoke("docker_list")).map((c) => ({
        id: c.ID, short: c.ID.slice(0, 12), name: c.Names, state: c.State, image: c.Image, status: c.Status, ports: c.Ports, running: c.State === "running",
      }));
    },
    enabled: (c, act) => ({ start: !c.running, stop: c.running, restart: c.running }[act] ?? false),
    confirm: {
      stop: (c) => `Stop container ${c.name}?`,
      restart: (c) => `Restart container ${c.name}?`,
    },
    act: (c, act) => invoke("docker_action", { id: c.id, action: act }),
    status: (rows) => `${rows.length} containers, ${rows.filter((r) => r.running).length} running`,
  },
  networks: {
    icon: "net",
    tree: [
      { label: "Network adapters", icon: "net", filter: (r) => r.type === "adapter" },
      { label: "NAT networks", icon: "net", filter: (r) => r.type === "nat" },
    ],
    defaultNode: 0,
    columns: [["name", "NAME"], ["state", "STATE"], ["detail", "DETAIL"], ["ipv4", "IPV4 / PREFIX"], ["mac", "MAC"], ["speed", "SPEED"]],
    async load() {
      const n = await invoke("networks");
      return [
        ...n.adapters.map((a) => ({ id: "a:" + a.Name, type: "adapter", name: a.Name, state: a.Status, detail: a.Description, ipv4: a.IPv4, mac: a.Mac, speed: a.Speed, running: a.Status === "Up" })),
        ...n.nats.map((x) => ({ id: "n:" + x.Name, type: "nat", name: x.Name, state: x.Active ? "Active" : "Inactive", detail: "NAT", ipv4: x.Prefix, mac: "", speed: "", running: x.Active })),
      ];
    },
    enabled: () => false,
    status: (rows) => `${rows.filter((r) => r.type === "adapter").length} adapters, ${rows.filter((r) => r.type === "nat").length} NAT networks`,
  },
  host: {
    icon: "host",
    tree: [{ label: "This computer", icon: "host", filter: null }],
    columns: [["name", "PROPERTY"], ["value", "VALUE"]],
    noSort: true,
    async load() {
      return Object.entries(await invoke("host_info")).map(([k, v]) => ({ id: k, name: k, value: typeof v === "boolean" ? yes(v) : String(v) }));
    },
    enabled: () => false,
    status: () => "Host information",
  },
};

let view = "machines";
let rows = [];
let node = 0;            // selected tree node index
let selected = null;     // selected row id
let sort = { key: "name", dir: 1 };
let auto = true;

function el(tag, props = {}, children = []) {
  const e = Object.assign(document.createElement(tag), props);
  e.append(...children);
  return e;
}

const V = () => VIEWS[view];
const current = () => rows.find((r) => r.id === selected);
const enabled = (act) => { const r = current(); return !!r && V().enabled(r, act); };

function renderTree() {
  const items = V().tree.map((t, i) => {
    const count = t.filter ? rows.filter(t.filter).length : rows.length;
    const row = el("div", { className: i === node ? "sel" : "", tabIndex: 0 });
    row.innerHTML = svg(t.icon);
    row.append(el("span", { textContent: t.label }), el("span", { className: "count", textContent: `(${count})` }));
    row.onclick = () => { node = i; selected = null; render(); };
    row.onkeydown = (e) => { if (e.key === "Enter") row.onclick(); };
    const li = el("li", { role: "treeitem" }, [row]);
    if (t.indent) li.style.paddingLeft = "16px";
    return li;
  });
  $("tree").replaceChildren(...items);
}

function renderHead() {
  $("head").replaceChildren(...V().columns.map(([key, label]) => {
    const th = el("th", { textContent: label });
    th.dataset.sort = key;
    th.setAttribute("aria-sort", !V().noSort && sort.key === key ? (sort.dir > 0 ? "ascending" : "descending") : "none");
    th.onclick = () => { if (V().noSort) return; sort = { key, dir: sort.key === key ? -sort.dir : 1 }; render(); };
    return th;
  }));
}

function visibleRows() {
  const q = $("search").value.trim().toLowerCase();
  const f = V().tree[node]?.filter;
  let out = rows.filter((r) => (!f || f(r)) && r.name.toLowerCase().includes(q));
  if (!V().noSort) out = out.sort((a, b) => String(a[sort.key] ?? "").localeCompare(String(b[sort.key] ?? ""), undefined, { numeric: true }) * sort.dir);
  return out;
}

function renderRows() {
  const cols = V().columns;
  const list = visibleRows();
  if (!list.length) {
    $("rows").replaceChildren(el("tr", { className: "empty" }, [el("td", { colSpan: cols.length, textContent: "Nothing to show." })]));
    return;
  }
  $("rows").replaceChildren(...list.map((r) => {
    const cells = cols.map(([key], i) => {
      const td = el("td");
      if (i === 0) td.innerHTML = svg(V().icon);
      if (key === "state" && r.running !== undefined) td.append(el("span", { className: "dot" + (r.running ? " on" : "") }));
      td.append(String(r[key] ?? "")); // text nodes: values come from the system, never HTML
      return td;
    });
    const tr = el("tr", { className: r.id === selected ? "sel" : "", tabIndex: 0 }, cells);
    tr.dataset.id = r.id;
    tr.onclick = () => select(r.id);
    tr.ondblclick = () => run("terminal");
    tr.onkeydown = (e) => { if (e.key === "Enter") run("terminal"); if (e.key === "Delete") run("delete"); };
    tr.oncontextmenu = (e) => { e.preventDefault(); select(r.id); openMenu(e.clientX, e.clientY); };
    return tr;
  }));
}

function renderSelection() {
  const has = !!current() && !!V().act;
  $("ctx-tab").hidden = $("ctx-label").hidden = !has;
  $("ctx-tab").textContent = view === "docker" ? "CONTAINER" : "MACHINE";
  $("ctx-label").textContent = view === "docker" ? "CONTAINER TOOLS" : "MACHINE TOOLS";
  document.querySelectorAll(".rb[data-act]").forEach((b) => { b.disabled = !enabled(b.dataset.act); });
}

function render() {
  document.querySelectorAll(".section").forEach((b) => b.classList.toggle("active", b.dataset.view === view));
  $("pane-title").textContent = view === "host" ? "HOST" : "INVENTORY";
  renderTree();
  renderHead();
  renderRows();
  renderSelection();
  $("status").textContent = V().status(rows);
}

function select(id) { selected = id; render(); }

function openMenu(x, y) {
  const m = $("ctxmenu");
  m.querySelectorAll("[data-act]").forEach((li) => li.classList.toggle("disabled", !enabled(li.dataset.act)));
  m.hidden = false;
  m.style.left = Math.min(x, innerWidth - m.offsetWidth - 4) + "px";
  m.style.top = Math.min(y, innerHeight - m.offsetHeight - 4) + "px";
}

async function run(act) {
  const r = current();
  if (!r || !enabled(act)) return;
  const ask = V().confirm?.[act];
  if (ask && !confirm(ask(r))) return;
  $("status").textContent = `${act} ${r.name}…`;
  try {
    await V().act(r, act);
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

let loading = 0;
async function refresh() {
  const v = view, ticket = ++loading;
  try {
    const data = await VIEWS[v].load();
    if (ticket !== loading || v !== view) return; // a newer load or a view switch won
    rows = data;
  } catch (e) {
    if (ticket !== loading) return;
    rows = [];
    showError(e);
  }
  render();
}

function switchView(v) {
  if (v === view) return;
  view = v;
  rows = [];
  node = VIEWS[v].defaultNode ?? 0;
  selected = null;
  sort = { key: "name", dir: 1 };
  $("search").value = "";
  $("error").hidden = true;
  render();
  refresh();
}

function switchRibbon(name) {
  document.querySelectorAll(".tab[data-ribbon]").forEach((t) => {
    const on = t.dataset.ribbon === name;
    t.classList.toggle("active", on);
    t.setAttribute("aria-selected", on);
  });
  $("ribbon-home").hidden = name !== "home";
  $("ribbon-view").hidden = name !== "view";
}

function toggle(btn, apply) {
  const on = btn.getAttribute("aria-pressed") !== "true";
  btn.setAttribute("aria-pressed", on);
  apply(on);
}

document.querySelectorAll(".section").forEach((b) => b.addEventListener("click", () => switchView(b.dataset.view)));
document.querySelectorAll(".tab[data-ribbon]").forEach((t) => t.addEventListener("click", () => switchRibbon(t.dataset.ribbon)));
$("ctx-tab").addEventListener("click", () => switchRibbon("home"));
$("toggle-pane").addEventListener("click", (e) => toggle(e.currentTarget, (on) => document.body.classList.toggle("no-pane", !on)));
$("toggle-status").addEventListener("click", (e) => toggle(e.currentTarget, (on) => document.body.classList.toggle("no-status", !on)));
$("toggle-auto").addEventListener("click", (e) => toggle(e.currentTarget, (on) => { auto = on; }));
$("search").addEventListener("input", renderRows);
for (const id of ["refresh", "refresh-view"]) $(id).addEventListener("click", () => { $("error").hidden = true; refresh(); });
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

render();
refresh();
setInterval(() => { if (auto) refresh(); }, 5000);

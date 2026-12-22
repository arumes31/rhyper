const { invoke } = window.__TAURI__.core;
const $ = (id) => document.getElementById(id);
const svg = (icon) => `<svg><use href="#i-${icon}"/></svg>`;
const yes = (b) => (b ? "Yes" : "No");

// Each section: tree nodes (filters), columns, how to load rows, and its actions.
// Rows carry `id` (unique key) and `name` (search text).
const VIEWS = {
  machines: {
    icon: "vm",
    tree: () => [
      { label: "All machines", icon: "host", filter: null },
      { label: "WSL distributions", icon: "vm", filter: (r) => r.kind === "wsl", indent: true },
      { label: "rhyper machines", icon: "vm", filter: (r) => r.kind === "rhyper" && !r.node, indent: true },
      ...nodes.map((n) => ({
        label: `Node ${n.name}${n.online ? "" : " (offline)"}`, icon: "host", nodeName: n.name, filter: (r) => r.node === n.name,
      })),
    ],
    columns: [["name", "NAME"], ["state", "STATE"], ["kindLabel", "TYPE"], ["nodeLabel", "NODE"], ["version", "VERSION"], ["defaultLabel", "DEFAULT"], ["protectedLabel", "PROTECTED"], ["cpus", "CPUS"], ["memory", "MEMORY"], ["usage", "MEMORY USAGE"]],
    async load() {
      const [wsl, rh, nl] = await Promise.all([
        invoke("list_vms"),
        rhyper("vm_list").then(JSON.parse).catch((e) => { showError(`rhyperd: ${e}`); return []; }),
        rhyper("node_list").then(JSON.parse).catch(() => []),
      ]);
      nodes = nl;
      const remote = await Promise.all(nl.filter((n) => n.online).map((n) =>
        rhyper("vm_list", { node: n.name }).then((l) => JSON.parse(l).map((x) => ({ ...x, node: n.name }))).catch(() => [])));
      return [
        ...wsl.map((v) => ({
          ...v, id: v.name, state: v.running ? "Running" : "Stopped", kindLabel: v.kind.toUpperCase(), nodeLabel: "This computer",
          defaultLabel: v.default ? "Yes" : "", protectedLabel: yes(v.protected), cpus: "", memory: "", usage: "", tags: [], folder: "",
        })),
        ...[...rh, ...remote.flat()].map(({ vm, running, paused, node, memory_bytes, uptime_s, cpu_percent, checkpoints, replication }) => ({
          id: vmId(vm.name, node), name: vm.name, node, nodeLabel: node || "This computer",
          kind: "rhyper", running, paused, state: paused ? "Paused" : running ? "Running" : replication?.replica_of != null ? "Replica" : "Stopped", kindLabel: "RHYPER",
          replicaOf: replication?.replica_of ?? null, replication: replication?.replication ?? null,
          version: vm.kernel ? "Linux" : vm.firmware === "bios" ? "BIOS" : "UEFI", defaultLabel: "", protected: false, protectedLabel: "No",
          cpus: vm.cpus, memory: `${vm.memory_mb} MB`, agent: vm.agent, disk: vm.disk, cfg: vm,
          usage: memory_bytes == null ? "" : `${Math.round(memory_bytes / 1048576)} MB`, uptime_s,
          cpu_percent, checkpoints: checkpoints ?? 0, tags: vm.tags || [], folder: vm.folder || "", // older nodes lack these
        })),
      ];
    },
    enabled(v, act) {
      if (v.kind === "rhyper") return { console: v.running && !v.node && v.cfg.vnc_port != null, settings: true, start: !v.running && v.replicaOf == null, stop: v.running, restart: v.running, pause: v.running && !v.paused, resume: !!v.paused, shutdown: v.running && v.agent && !v.paused, checkpoint: !!v.disk, delete: !v.running, logs: true }[act] ?? false;
      return { start: !v.running, stop: v.running, restart: v.running, terminal: true, default: !v.default, delete: !v.protected }[act] ?? false;
    },
    confirm: {
      stop: (v) => v.kind === "rhyper" ? `Turn off ${v.name}? Like pulling the power: unsaved data in the VM is lost.`
        : `Stop ${v.name}? Programs running in it will be closed.` + (v.name.startsWith("docker-desktop") ? " This also stops Docker Desktop's engine." : ""),
      shutdown: (v) => `Shut down ${v.name}? The guest powers off cleanly.`,
      restart: (v) => v.kind === "rhyper" ? `Restart ${v.name}? It is turned off first: unsaved data in the VM is lost.`
        : `Restart ${v.name}? Programs running in it will be closed.` + (v.name.startsWith("docker-desktop") ? " This also restarts Docker Desktop's engine." : ""),
      delete: (v) => v.kind === "rhyper" ? `Delete VM ${v.name}? Its definition and logs are removed; disk files you gave it are kept.`
        : `Delete ${v.name}? This permanently erases its files.`,
    },
    logs: (v) => rhyper("vm_serial", { ...vmArgs(v), lines: 500 }),
    async act(v, act) {
      if (v.kind === "rhyper") {
        if (act === "restart") { await rhyper("vm_stop", vmArgs(v)); return rhyper("vm_start", vmArgs(v)); }
        return rhyper("vm_" + act, vmArgs(v));
      }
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
    tree: (rows) => [
      { label: "All containers", icon: "container", filter: null },
      { label: "Running", icon: "container", filter: (r) => r.state === "running", indent: true },
      { label: "Stopped", icon: "container", filter: (r) => r.state !== "running", indent: true },
      ...[...new Set(rows.map((r) => r.stack))].sort().map((st) => ({ label: st, icon: "stack", filter: (r) => r.stack === st, indent: true })),
    ],
    groupBy: "stack",
    columns: [["name", "NAME"], ["state", "STATE"], ["stack", "STACK"], ["cpu", "CPU"], ["mem", "MEMORY"], ["image", "IMAGE"], ["status", "STATUS"], ["ports", "PORTS"], ["short", "ID"]],
    async load() {
      // stats failing (e.g. engine busy) must not hide the container list
      const [list, stats] = await Promise.all([invoke("docker_list"), invoke("docker_stats").catch(() => [])]);
      const byId = new Map(stats.map((x) => [x.ID, x]));
      return list.map((c) => ({
        cpu: byId.get(c.ID)?.CPUPerc ?? "", mem: byId.get(c.ID) ? `${byId.get(c.ID).MemUsage} (${byId.get(c.ID).MemPerc})` : "",
        id: c.ID, short: c.ID.slice(0, 12), name: c.Names, state: c.State, stack: composeProject(c.Labels) || NO_STACK,
        image: c.Image.startsWith("sha256:") ? c.Image.slice(0, 19) : c.Image, status: c.Status, ports: c.Ports, running: c.State === "running",
      }));
    },
    enabled: (c, act) => ({ start: !c.running, stop: c.running, restart: c.running, terminal: c.running, logs: true }[act] ?? false),
    confirm: {
      stop: (c) => `Stop container ${c.name}?`,
      restart: (c) => `Restart container ${c.name}?`,
    },
    act: (c, act) => invoke("docker_action", { id: c.id, action: act }),
    logs: (c) => invoke("docker_logs", { id: c.id, tail: 500 }),
    status: (rows) => `${rows.length} containers, ${rows.filter((r) => r.running).length} running`,
  },
  networks: {
    icon: "net",
    tree: [
      { label: "Network adapters", icon: "net", filter: (r) => r.type === "adapter" },
      { label: "NAT networks", icon: "net", filter: (r) => r.type === "nat" },
    ],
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
  switches: {
    icon: "switch",
    tree: [{ label: "Virtual switches", icon: "switch", filter: null }],
    columns: [["name", "NAME"], ["state", "STATE"], ["kind", "TYPE"], ["subnet", "SUBNET"], ["adapter", "ADAPTER"]],
    async load() {
      const l = JSON.parse(await rhyper("switch_list"));
      adapters = l.adapters;
      return l.switches.map(({ switch: s, active }) => ({ ...s, id: s.name, state: active ? "Active" : "Inactive", running: active }));
    },
    enabled: (s, act) => act === "delete",
    confirm: { delete: (s) => `Delete virtual switch ${s.name}? VMs must not use it.` },
    act: (s) => rhyper("switch_delete", { name: s.name }),
    status: (rows) => `${rows.length} virtual switches, ${rows.filter((r) => r.running).length} active`,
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

const NO_STACK = "(no stack)";
const rhyper = (tool, args = {}) => invoke("rhyper_tool", { tool, args });
// shell.js hooks: task() shows progress and a success/failure notification; without the shell it is the bare promise
const task = (label, p, opts) => (window.rhyperUI?.task ? window.rhyperUI.task(label, p, opts) : p);
let nodes = []; // other rhyper nodes (node_list)
let adapters = []; // physical adapters for external switches (switch_list)
const vmId = (name, node) => (node ? `rhyper:${node}:${name}` : `rhyper:${name}`);
const vmArgs = (v) => (v.node ? { name: v.name, node: v.node } : { name: v.name });

/// docker ps prints labels as "k=v,k=v"; values may contain '=' but compose project names cannot contain ','.
function composeProject(labels) {
  for (const kv of (labels || "").split(",")) {
    const i = kv.indexOf("=");
    if (kv.slice(0, i) === "com.docker.compose.project") return kv.slice(i + 1);
  }
  return "";
}

let view = "machines";
let rows = [];
let node = null;         // selected tree node label (null = first)
let selected = null;     // selected row id
let sort = { key: "name", dir: 1 };
let auto = true;

function el(tag, props = {}, children = []) {
  const e = Object.assign(document.createElement(tag), props);
  e.append(...children);
  return e;
}

const V = () => VIEWS[view];
const treeNodes = () => (typeof V().tree === "function" ? V().tree(rows) : V().tree);
const currentNode = () => treeNodes().find((t) => !t.header && (t.key ?? t.label) === node) || treeNodes()[0];
const current = () => rows.find((r) => r.id === selected);
const GB = 1073741824;
const fmtB = (b, empty = "?", minMb = 0) => (b == null || b === "" ? empty : b >= GB ? `${(b / GB).toFixed(b >= 100 * GB ? 0 : 1)} GB` : `${Math.max(minMb, Math.round(b / 1048576))} MB`);
const base = (p) => String(p || "").split(/[\\/]/).pop();

const det = { tab: "summary", guest: null, cps: null, guestBusy: false, cpBusy: false }; // details pane state
let busyCount = 0; // overlapping actions: no second action may interleave with one (e.g. Stop inside a Restart)
Object.defineProperty(window, "busy", { get: () => busyCount > 0, configurable: true });
const isBusy = () => busyCount > 0;
const enabled = (act) => {
  if (isBusy()) return false;
  if (act === "new" || act === "addnode") return view === "machines";
  if (act === "newswitch") return view === "switches";
  if (act === "rmnode") return view === "machines" && !!currentNode().nodeName;
  const r = current();
  return !!r && V().enabled(r, act);
};

function renderTree() {
  const cur = currentNode();
  const items = treeNodes().map((t) => {
    if (t.header) return el("li", { className: "tree-head", role: "presentation", textContent: t.label });
    const count = t.filter ? rows.filter(t.filter).length : rows.length;
    const row = el("div", { className: t === cur ? "sel" : "", tabIndex: 0 });
    row.innerHTML = svg(t.icon);
    row.append(el("span", { textContent: t.label }), el("span", { className: "count", textContent: `(${count})` }));
    row.onclick = () => { node = t.key ?? t.label; selected = null; render(); };
    row.onkeydown = (e) => { if (e.key === "Enter") row.onclick(); };
    const li = el("li", { role: "treeitem" }, [row]);
    if (t.indent) li.style.paddingLeft = "16px";
    t.decorate?.(row, li); // machines.js: health dots, drop targets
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
  const f = currentNode()?.filter;
  let out = rows.filter((r) => (!f || f(r)) && (!V().keep || V().keep(r)) && r.name.toLowerCase().includes(q));
  const cmp = (k, a, b) => String(a[k] ?? "").localeCompare(String(b[k] ?? ""), undefined, { numeric: true });
  const g = V().groupBy;
  if (!V().noSort) out = out.sort((a, b) => (g ? cmp(g, a, b) : 0) || cmp(sort.key, a, b) * sort.dir);
  return out;
}

function renderRows() {
  const cols = V().columns;
  const list = visibleRows();
  if (!list.length) {
    $("rows").replaceChildren(el("tr", { className: "empty" }, [el("td", { colSpan: cols.length, textContent: "Nothing to show." })]));
    return;
  }
  if (V().renderGroups) return $("rows").replaceChildren(...V().renderGroups(list, cols)); // machines.js: collapsible groups
  const g = V().groupBy;
  const out = [];
  list.forEach((r, i) => {
    if (g && (i === 0 || list[i - 1][g] !== r[g])) {
      const n = list.filter((x) => x[g] === r[g]).length;
      out.push(el("tr", { className: "group-row" }, [el("td", { colSpan: cols.length, textContent: `${r[g]} (${n})` })]));
    }
    out.push(rowEl(r, cols));
  });
  $("rows").replaceChildren(...out);
}

function rowEl(r, cols) {
  {
    const cells = cols.map(([key], i) => {
      const td = el("td");
      if (i === 0) td.innerHTML = svg(V().icon);
      if (key === "state" && r.running !== undefined) td.append(el("span", { className: "dot" + (r.running ? " on" : "") }));
      if (!V().cell?.(key, r, td)) td.append(String(r[key] ?? "")); // text nodes: values come from the system, never HTML
      return td;
    });
    const tr = el("tr", { className: r.id === selected ? "sel" : "", tabIndex: 0 }, cells);
    tr.dataset.id = r.id;
    tr.onclick = () => select(r.id);
    tr.ondblclick = () => { select(r.id); run("terminal"); };
    tr.onkeydown = (e) => {
      if (e.key === "Enter") { if (selected !== r.id) select(r.id); run("terminal"); }
      if (e.key === "Delete") { if (selected !== r.id) select(r.id); run("delete"); }
      if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
        e.preventDefault();
        const b = tr.getBoundingClientRect();
        tr.oncontextmenu({ preventDefault() {}, clientX: b.left + 40, clientY: b.bottom });
      }
    };
    tr.oncontextmenu = (e) => {
      e.preventDefault();
      select(r.id);
      if (V().menu?.(r, e.clientX, e.clientY)) return; // machines.js: rhyper VM menu
      openMenu(e.clientX, e.clientY);
    };
    return tr;
  }
}

function renderSelection() {
  const has = !!current() && !!V().act;
  $("ctx-tab").hidden = $("ctx-label").hidden = !has;
  if (!has && $("ctx-tab").classList.contains("active")) switchRibbon("home");
  else if (has && !$("ribbon-ctx").hidden) buildCtxRibbon();
  const kind = { docker: "CONTAINER", switches: "SWITCH" }[view] || "MACHINE";
  $("ctx-tab").textContent = kind;
  $("ctx-label").textContent = `${kind} TOOLS`;
  document.querySelectorAll(".rb[data-act]").forEach((b) => { b.disabled = !enabled(b.dataset.act); });
}

// What the user typed or picked in a panel's fields, to put back after the panel is rebuilt.
function keepFields(root, draw) {
  const fields = () => [...root.querySelectorAll("input, textarea, select")];
  const old = fields().map((f) => ({ tag: f.tagName + f.type, value: f.value, checked: f.checked, focus: f === document.activeElement, sel: f.tagName === "TEXTAREA" ? [f.selectionStart, f.selectionEnd] : null }));
  draw();
  const now = fields();
  // the same form as before (same fields in the same order): another layout gets its own defaults
  if (now.length !== old.length || now.some((f, i) => f.tagName + f.type !== old[i].tag)) return;
  now.forEach((f, i) => {
    const o = old[i];
    if (f.type === "checkbox" || f.type === "radio") f.checked = o.checked; else if (f.type !== "file") f.value = o.value;
    if (o.focus) { f.focus(); if (o.sel) f.setSelectionRange(...o.sel); }
  });
}

// keep: an automatic refresh, which must not wipe what the user is typing into a panel
function render(keep) {
  document.querySelectorAll(".section").forEach((b) => b.classList.toggle("active", b.dataset.view === view));
  $("pane-title").textContent = view === "host" ? "HOST" : "INVENTORY";
  // views.js panels (dashboard, storage, console wall, network map) draw into #view-root instead of the grid
  const panel = currentNode()?.panel ?? V().panel;
  $("view-root").hidden = !panel;
  document.querySelector(".grid").hidden = $("search").parentElement.hidden = !!panel;
  if (panel && keep === true) keepFields($("view-root"), () => panel($("view-root"), rows));
  else if (panel) panel($("view-root"), rows);
  renderTree();
  renderHead();
  renderRows();
  renderSelection();
  renderDetails();
  $("status").textContent = V().status(rows);
  window.rhyperUI?.onRender?.();
  window.rhyperUI?.afterRender?.();
}

function select(id) { selected = id; render(); }

function openMenu(x, y) {
  const m = $("ctxmenu");
  m.querySelectorAll("[data-act]").forEach((li) => li.classList.toggle("disabled", !enabled(li.dataset.act)));
  m.hidden = false;
  m.style.left = Math.min(x, innerWidth - m.offsetWidth - 4) + "px";
  m.style.top = Math.min(y, innerHeight - m.offsetHeight - 4) + "px";
}

// Bottom dock: container logs or an interactive shell, one at a time; or graphical consoles, one tab each.
let dock = null; // the shown one: { mode, id, view, title, sid?, term?, fit?, ro?, rfb?, el? }
const consoles = new Map(); // id -> dock state of each open console tab
const early = new Map(); // terminal output that arrived before term_open returned its sid

async function copyText(text) {
  try { await invoke("clipboard_write", { text }); } catch (e) { showError(`Copy failed: ${e}`); }
}

async function pasteInto(term) {
  try { term.paste(await invoke("clipboard_read")); } catch (e) { showError(`Paste failed: ${e}`); }
}

function openDock(mode, r, title) {
  if (mode !== "vnc" || dock?.mode !== "vnc") closeDock();
  dock = { mode, id: r.id, view, title };
  $("dock-title").textContent = title;
  $("logs-text").hidden = mode !== "logs";
  $("term").hidden = mode !== "term";
  $("vnc").hidden = mode !== "vnc";
  document.querySelectorAll(".vnc-only").forEach((b) => { b.hidden = mode !== "vnc"; });
  $("dock-copy").hidden = mode === "vnc";
  $("dock").hidden = false;
  renderDetails();
}

function closeDock() {
  if (!dock) return;
  const d = dock;
  dock = null;
  $("dock").hidden = true;
  renderDetails();
  if (d.sid) invoke("term_close", { sid: d.sid }).catch(() => {});
  d.ro?.disconnect();
  d.term?.dispose();
  for (const c of consoles.values()) c.rfb?.disconnect();
  const closed = [...consoles.keys()];
  consoles.clear();
  renderConsoleTabs();
  closed.forEach((id) => window.rhyperUI?.consoleClosed?.(id));
  if (document.body.classList.contains("console-full")) setFullscreen(false);
  $("vnc").replaceChildren();
  $("term").replaceChildren();
  $("logs-text").textContent = "";
}

async function loadLogs() {
  const d = dock;
  const r = rows.find((x) => x.id === d?.id);
  if (!r || !V().logs || d.view !== view) return closeDock();
  try {
    const pre = $("logs-text");
    const atEnd = pre.scrollTop + pre.clientHeight >= pre.scrollHeight - 4;
    const text = (await V().logs(r)) || "(no output)";
    if (dock !== d) return;
    // keep the user's text selection: don't replace content they are copying from
    const sel = getSelection();
    if (sel && !sel.isCollapsed && pre.contains(sel.anchorNode)) return;
    pre.textContent = text;
    if (atEnd) pre.scrollTop = pre.scrollHeight; // follow unless the user scrolled up
  } catch (e) {
    if (dock === d) $("logs-text").textContent = String(e);
  }
}

function openLogs(r) {
  openDock("logs", r, r.kind === "rhyper" ? `Serial console: ${r.name} (last 500 lines)` : `Logs: ${r.name} (last 500 lines)`);
  $("logs-text").textContent = "Loading…";
  loadLogs();
}

async function openTerminal(r) {
  openDock("term", r, `${view === "docker" ? "Shell" : "Terminal"}: ${r.name}`);
  const d = dock;
  const term = new Terminal({
    fontSize: 12, fontFamily: 'Consolas, "Cascadia Mono", monospace', cursorBlink: true, scrollback: 5000,
    theme: { background: "#1e1e1e", selectionBackground: "#264f78" },
  });
  const fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  term.open($("term"));
  fit.fit();
  Object.assign(d, { term, fit });

  // Clipboard: Ctrl+C copies a selection (else interrupts), Ctrl+Shift+C always copies, Ctrl+V / Ctrl+Shift+V paste.
  term.attachCustomKeyEventHandler((e) => {
    if (e.type !== "keydown" || !e.ctrlKey || e.altKey) return true;
    const k = e.key.toLowerCase();
    if (k === "c" && (e.shiftKey || term.hasSelection())) {
      e.preventDefault();
      copyText(term.getSelection());
      term.clearSelection();
      return false;
    }
    if (k === "v") {
      e.preventDefault(); // stop the browser's own paste event so text isn't pasted twice
      pasteInto(term);
      return false;
    }
    return true;
  });
  $("term").oncontextmenu = (e) => {
    e.preventDefault();
    e.stopPropagation();
    if (term.hasSelection()) { copyText(term.getSelection()); term.clearSelection(); } else pasteInto(term);
  };
  term.onData((data) => { if (d.sid) invoke("term_write", { sid: d.sid, data }).catch(() => {}); });
  term.onResize(({ cols, rows }) => { if (d.sid) invoke("term_resize", { sid: d.sid, cols, rows }).catch(() => {}); });
  d.ro = new ResizeObserver(() => { try { fit.fit(); } catch {} });
  d.ro.observe($("term"));
  term.focus();
  try {
    const sid = await invoke("term_open", { kind: view === "docker" ? "docker" : "wsl", id: r.id, cols: term.cols, rows: term.rows });
    if (dock !== d) { early.delete(sid); return invoke("term_close", { sid }).catch(() => {}); } // closed while opening
    d.sid = sid;
    // resizes during opening were dropped (no sid yet): sync the final size now
    invoke("term_resize", { sid, cols: term.cols, rows: term.rows }).catch(() => {});
    for (const t of early.get(sid) || []) term.write(t);
    early.delete(sid);
  } catch (e) {
    term.writeln(`\x1b[31m${e}\x1b[0m`);
  }
}

window.__TAURI__.event.listen("term-data", ({ payload: [sid, text] }) => {
  if (dock?.sid === sid) dock.term.write(text);
  else {
    let q = early.get(sid);
    if (!q) { q = []; early.set(sid, q); }
    q.push(text);
    if (q.length > 500) q.shift();
  }
});
window.__TAURI__.event.listen("term-exit", ({ payload: sid }) => {
  if (dock?.sid === sid) dock.term.writeln("\r\n\x1b[90m[process exited]\x1b[0m");
  early.delete(sid);
});

// Graphical console: noVNC over the app's WebSocket-to-TCP bridge to the VM's VNC port.
async function openConsole(r) {
  if (consoles.has(r.id)) return showConsole(consoles.get(r.id));
  window.rhyperUI?.consoleOpening?.(r.id); // the console wall lets go of its thumbnail: one VNC client per VM
  openDock("vnc", r, `Console: ${r.name}`);
  const d = dock;
  d.el = el("div", { className: "vnc-pane" });
  $("vnc").append(d.el);
  consoles.set(r.id, d);
  showConsole(d);
  connectConsole(d, r, true);
}

// A guest reboot restarts the VM's VNC server and drops the connection: keep reconnecting while the console stays open.
async function connectConsole(d, r, first) {
  if (consoles.get(r.id) !== d) return; // closed while a retry waited
  const setTitle = (t) => { d.title = t; if (dock === d) $("dock-title").textContent = t; renderConsoleTabs(); };
  // why the pane is black, in the pane: the tab only has room for the name
  const note = (text) => { d.el.querySelector(".vnc-err")?.remove(); if (text) d.el.append(el("div", { className: "vnc-splash idle vnc-err" }, [el("p", { textContent: text })])); };
  try {
    const url = await invoke("vnc_open", { name: r.name });
    if (consoles.get(r.id) !== d) return;
    note("");
    const scale = d.rfb ? d.rfb.scaleViewport : $("vnc-scale").getAttribute("aria-pressed") === "true"; // a reconnect keeps this console's own setting
    d.rfb = new RFB(d.el, url);
    splash(d);
    d.rfb.scaleViewport = scale;
    d.rfb.addEventListener("connect", () => setTitle(`Console: ${r.name}`));
    d.rfb.addEventListener("disconnect", () => {
      if (consoles.get(r.id) !== d) return; // closed by the user
      setTitle(`Console: ${r.name} (disconnected)`);
      d.el.querySelector(".vnc-splash")?.remove();
      note("Disconnected. Reconnecting…");
      setTimeout(() => connectConsole(d, r), 2000);
    });
  } catch (e) {
    if (consoles.get(r.id) !== d) return;
    if (first) return note(String(e));
    // the VM is off (between stop and start of a reboot, or for good) or deleted: say so, and ask less often
    note(`${e}\nReconnecting when the VM runs again. Close this tab to stop.`);
    setTimeout(() => connectConsole(d, r), 10000);
  }
}

function showConsole(d) {
  dock = d;
  for (const c of consoles.values()) c.el.hidden = c !== d;
  $("dock-title").textContent = d.title;
  if (d.rfb) $("vnc-scale").setAttribute("aria-pressed", d.rfb.scaleViewport);
  renderConsoleTabs();
}

function closeConsole(d) {
  if (consoles.size === 1) return closeDock();
  d.rfb?.disconnect();
  d.el.remove();
  consoles.delete(d.id);
  window.rhyperUI?.consoleClosed?.(d.id);
  if (dock === d) showConsole([...consoles.values()].pop()); else renderConsoleTabs();
}

function renderConsoleTabs() {
  const tabs = [...consoles.values()].map((c) => {
    const name = c.title.replace(/^Console: /, "").replace(/ \(disconnected\)$/, "");
    const t = el("button", { className: "ctab", textContent: c.title.replace(/^Console: /, ""), role: "tab", tabIndex: c === dock ? 0 : -1 });
    t.setAttribute("aria-selected", c === dock);
    t.onclick = () => showConsole(c);
    const x = el("button", { className: "icon-btn ctab-x", title: `Close console ${name}`, innerHTML: svg("close") });
    x.setAttribute("aria-label", `Close console ${name}`);
    x.onclick = () => closeConsole(c);
    return el("span", { className: "ctab-w" + (c === dock ? " on" : "") }, [t, x]);
  });
  $("dock-tabs").replaceChildren(...tabs);
  $("dock-tabs").hidden = !tabs.length;
  $("dock-title").hidden = tabs.length > 0;
}

// UEFI draws nothing until the guest shows something (and nothing at all without a boot device):
// cover the black canvas with an rhyper splash until the first non-black frame.
function splash(d) {
  const el = document.createElement("div");
  el.className = "vnc-splash";
  el.innerHTML = '<img src="logo.svg" alt=""><div class="spinner" aria-hidden="true"></div><p>Waiting for the VM display…</p>';
  d.el.append(el);
  const probe = document.createElement("canvas");
  probe.width = probe.height = 16;
  const started = Date.now();
  const timer = setInterval(() => {
    if (!el.isConnected) return clearInterval(timer);
    const c = d.el.querySelector("canvas");
    if (c && c.width > 1) {
      const g = probe.getContext("2d", { willReadFrequently: true });
      g.drawImage(c, 0, 0, 16, 16);
      if (g.getImageData(0, 0, 16, 16).data.some((v, i) => i % 4 !== 3 && v > 8)) { el.remove(); return clearInterval(timer); }
    }
    if (Date.now() - started > 20000 && !el.classList.contains("idle")) {
      el.classList.add("idle");
      el.querySelector("p").textContent = "No picture yet. If the VM has nothing to boot or its OS has no display, check its serial console.";
    }
  }, 500);
}

function setFullscreen(on) {
  $("vnc-full").setAttribute("aria-pressed", on);
  document.body.classList.toggle("console-full", on);
  appWindow.setFullscreen(on).catch(showError);
}

async function screenshot() {
  const d = dock;
  if (!d?.rfb) return;
  try {
    const blob = await new Promise((res) => d.rfb.toBlob(res, "image/png"));
    if (!blob) throw new Error("canvas unavailable");
    d.shot = await invoke("save_screenshot", { name: d.id.split(":").pop(), png: [...new Uint8Array(await blob.arrayBuffer())] });
    $("status").textContent = `Screenshot saved: ${d.shot}`;
    window.rhyperUI?.notify?.("success", `Screenshot saved: ${d.shot}`);
  } catch (e) { showError(`Screenshot failed: ${e}`); }
}

async function run(act) {
  if (act === "new") return enabled("new") && window.rhyperUI.openNewVm();
  if (act === "addnode") return enabled("addnode") && openAddNode();
  if (act === "newswitch") return enabled("newswitch") && openNewSwitch();
  if (act === "rmnode") {
    const n = currentNode().nodeName;
    if (!enabled("rmnode") || !confirm(`Remove node ${n} from this computer? Its VMs keep running there.`)) return;
    try { await task(`Remove node ${n}`, rhyper("node_remove", { name: n })); node = null; } catch (e) { showError(e); }
    return refresh();
  }
  const r = current();
  if (!r || !enabled(act)) return;
  if (act === "logs") return openLogs(r);
  if (act === "terminal") return openTerminal(r);
  if (act === "console") return openConsole(r);
  if (act === "checkpoint") return openCheckpoints(r);
  if (act === "settings") return window.rhyperUI.openSettings(r).catch(showError);
  const targetView = view, targetId = r.id;
  const ask = V().confirm?.[act];
  if (ask && !confirm(ask(r))) return;
  // the delete commits only after the shell's Undo window (a toast) passes
  if (act === "delete" && window.rhyperUI?.undoWindow && !(await window.rhyperUI.undoWindow(`Delete ${r.name}`))) return;
  if (view !== targetView) return;
  busyCount++;
  render();
  $("status").textContent = `${act} ${r.name}…`;
  try {
    await task(`${act[0].toUpperCase()}${act.slice(1)} ${r.name}`, V().act(r, act));
    if (act === "delete" && selected === targetId) selected = null;
  } catch (e) {
    showError(e);
  } finally {
    busyCount = Math.max(0, busyCount - 1);
  }
  await refresh();
}

function showError(e) {
  $("error").textContent = String(e);
  $("error").hidden = false;
}

let loading = 0, inflight = false;
// tick: the automatic refresh
async function refresh(tick) {
  const v = view, ticket = ++loading;
  inflight = true; // the newest load only: one left hanging by a view switch does not count
  try {
    const data = await VIEWS[v].load();
    if (ticket !== loading || v !== view) return; // a newer load or a view switch won
    rows = data;
  } catch (e) {
    if (ticket !== loading) return;
    rows = [];
    showError(e);
  } finally {
    if (ticket === loading) inflight = false;
  }
  render(tick === true);
  if (dock?.mode === "logs") loadLogs();
}

function switchView(v) {
  if (v === view) return Promise.resolve();
  if (dock?.mode !== "vnc") closeDock(); // console tabs stay open across views
  view = v;
  rows = [];
  node = null;
  selected = null;
  sort = { key: "name", dir: 1 };
  $("search").value = "";
  $("error").hidden = true;
  render();
  return refresh();
}

function switchRibbon(name) {
  document.querySelectorAll(".tab[data-ribbon]").forEach((t) => {
    const on = t.dataset.ribbon === name;
    t.classList.toggle("active", on);
    t.setAttribute("aria-selected", on);
  });
  $("ribbon-home").hidden = name !== "home";
  $("ribbon-view").hidden = name !== "view";
  $("ribbon-ctx").hidden = name !== "ctx";
  if (name === "ctx") buildCtxRibbon();
}
// the contextual tab: the HOME groups reduced to the actions that apply to the selection
function buildCtxRibbon() {
  const skip = new Set(["new", "addnode", "rmnode", "newswitch"]);
  const groups = [...$("ribbon-home").querySelectorAll(".group")].map((g) => {
    const bs = [...g.querySelectorAll(".rb[data-act]")].filter((b) => enabled(b.dataset.act) && !skip.has(b.dataset.act));
    if (!bs.length) return null;
    const ng = g.cloneNode(false), nb = el("div", { className: "buttons" });
    bs.forEach((b) => { const c = b.cloneNode(true); c.disabled = false; c.addEventListener("click", () => run(b.dataset.act)); nb.append(c); });
    ng.append(nb);
    const lbl = g.querySelector(".glabel"); if (lbl) ng.append(lbl.cloneNode(true));
    return ng;
  }).filter(Boolean);
  $("ribbon-ctx").replaceChildren(...groups);
}

function toggle(btn, apply) {
  const on = btn.getAttribute("aria-pressed") !== "true";
  btn.setAttribute("aria-pressed", on);
  apply(on);
}

document.querySelectorAll(".section").forEach((b) => b.addEventListener("click", () => switchView(b.dataset.view)));
document.querySelectorAll(".tab[data-ribbon]").forEach((t) => t.addEventListener("click", () => switchRibbon(t.dataset.ribbon)));
$("toggle-pane").addEventListener("click", (e) => toggle(e.currentTarget, (on) => document.body.classList.toggle("no-pane", !on)));
$("toggle-status").addEventListener("click", (e) => toggle(e.currentTarget, (on) => document.body.classList.toggle("no-status", !on)));
$("toggle-auto").addEventListener("click", (e) => toggle(e.currentTarget, (on) => { auto = on; }));
$("search").addEventListener("input", renderRows);
$("dock-close").addEventListener("click", closeDock);
$("vnc-cad").addEventListener("click", () => dock?.rfb?.sendCtrlAltDel());
$("vnc-shot").addEventListener("click", screenshot);
$("vnc-scale").addEventListener("click", (e) => toggle(e.currentTarget, (on) => { if (dock?.rfb) dock.rfb.scaleViewport = on; }));
$("vnc-full").addEventListener("click", (e) => setFullscreen(e.currentTarget.getAttribute("aria-pressed") !== "true"));
$("dock-copy").addEventListener("click", () => {
  if (dock?.term) { dock.term.selectAll(); copyText(dock.term.getSelection()); dock.term.clearSelection(); }
  else copyText($("logs-text").textContent);
});
// Ctrl+A in the log selects only the log, not the whole window
$("logs-text").addEventListener("keydown", (e) => {
  if (e.ctrlKey && e.key.toLowerCase() === "a") { e.preventDefault(); getSelection().selectAllChildren($("logs-text")); }
});
for (const id of ["refresh", "refresh-view"]) $(id).addEventListener("click", () => { $("error").hidden = true; refresh(); });
document.querySelectorAll(".rb[data-act]").forEach((b) => b.addEventListener("click", () => run(b.dataset.act)));
$("ctxmenu").addEventListener("click", (e) => { const a = e.target.dataset.act; if (a) run(a); });
$("wsl-shutdown").addEventListener("click", async () => {
  if (!confirm("Shut down WSL? Every distribution stops, including Docker Desktop's engine.")) return;
  try { await task("Shut down WSL", invoke("wsl_shutdown")); } catch (e) { showError(e); }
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
// not while a load runs: a load slower than the interval would be thrown away by the next one, every time.
// shortcut: a load that never ends holds the automatic refresh back until Refresh is clicked or the view changes.
setInterval(() => { if (auto && !document.hidden && !window.rhyperUI?.dragging && !inflight) refresh(true); }, 5000);

// Add node dialog
function openAddNode() {
  $("addnode-form").reset();
  $("addnode-error").hidden = true;
  $("addnode").showModal();
}
$("addnode-cancel").addEventListener("click", () => $("addnode").close());
$("addnode-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const f = Object.fromEntries(new FormData(e.target));
  const args = { name: f.name.trim(), address: f.address.trim(), fingerprint: f.fingerprint.replace(/[\s:]/g, ""), token: f.token.trim() };
  $("addnode-ok").disabled = true;
  try {
    await task(`Add node ${args.name}`, rhyper("node_add", args));
    $("addnode").close();
    node = `Node ${args.name}`;
    await refresh();
  } catch (err) {
    $("addnode-error").textContent = String(err);
    $("addnode-error").hidden = false;
  } finally {
    $("addnode-ok").disabled = false;
  }
});

// Checkpoints dialog (rhyper VMs with a disk; running ones pause for a checkpoint and restart to apply one)
let cpVm = null, cpBusy = false;
async function openCheckpoints(v) {
  cpVm = v;
  $("cp-form").reset();
  $("cp-error").hidden = true;
  $("cp-title").textContent = `Checkpoints: ${v.name}`;
  $("cp").showModal();
  await loadCheckpoints();
}
function setCpDisabled(on) {
  $("cp-create").disabled = on;
  $("cp-list").querySelectorAll("button").forEach((b) => { b.disabled = on; });
}
async function cpRun(op, checkpoint) {
  if (cpBusy) return;
  cpBusy = true;
  setCpDisabled(true);
  $("cp-error").hidden = true;
  try {
    await task(`Checkpoint ${op} ${checkpoint}: ${cpVm.name}`, rhyper("vm_checkpoint", { ...vmArgs(cpVm), op, checkpoint }));
  } catch (err) {
    $("cp-error").textContent = String(err);
    $("cp-error").hidden = false;
  } finally {
    cpBusy = false;
  }
  await loadCheckpoints();
  setCpDisabled(false);
}
async function loadCheckpoints() {
  let list = [];
  try { list = JSON.parse(await rhyper("vm_checkpoint", { ...vmArgs(cpVm), op: "list" })); } catch (err) { $("cp-error").textContent = String(err); $("cp-error").hidden = false; }
  $("cp-list").replaceChildren(...(list.length ? list.map((c) => {
    const apply = el("button", { type: "button", textContent: "Apply", disabled: cpBusy });
    apply.onclick = () => confirm(`Apply checkpoint ${c.name} to ${cpVm.name}? The disk's current contents are replaced; a running VM is turned off and started again.`) && cpRun("restore", c.name);
    const del = el("button", { type: "button", textContent: "Delete", disabled: cpBusy });
    del.onclick = () => confirm(`Delete checkpoint ${c.name}?`) && cpRun("delete", c.name);
    return el("li", {}, [el("span", { textContent: c.name }), apply, del]);
  }) : [el("li", { className: "none", textContent: "No checkpoints yet." })]));
}
$("cp-close").addEventListener("click", () => $("cp").close());
$("cp").addEventListener("close", () => { det.cps = null; renderDetails(); });
$("cp-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  await cpRun("create", e.target.cp.value.trim());
  if ($("cp-error").hidden) e.target.reset();
});

// Simple form dialogs (<name>-dlg/-form/-ok/-cancel/-error): submit runs fn(values), errors stay in the dialog.
function formDialog(name, fn) {
  $(`${name}-cancel`).addEventListener("click", () => $(`${name}-dlg`).close());
  $(`${name}-form`).addEventListener("submit", async (e) => {
    e.preventDefault();
    $(`${name}-ok`).disabled = true;
    $(`${name}-error`).hidden = true;
    try {
      await fn(Object.fromEntries(new FormData(e.target)));
      $(`${name}-dlg`).close();
    } catch (err) {
      $(`${name}-error`).textContent = String(err);
      $(`${name}-error`).hidden = false;
    } finally {
      $(`${name}-ok`).disabled = false;
    }
  });
}
function openForm(name) {
  $(`${name}-form`).reset();
  $(`${name}-error`).hidden = true;
  $(`${name}-dlg`).showModal();
}

// Disk tools: disk_create, disk_convert, disk_info
$("newdisk").addEventListener("click", () => openForm("newdisk"));
$("convdisk").addEventListener("click", () => { $("convdisk-info").hidden = true; openForm("convdisk"); });
formDialog("newdisk", (f) => task(`Create disk ${f.path.trim()}`, rhyper("disk_create", { path: f.path.trim(), size_gb: +f.size_gb, format: f.format })));
// long-running: the dialog closes at once, progress and the result go to the status bar and notifications
formDialog("convdisk", (f) => { task(`Convert ${f.source.trim()} to ${f.format}`, rhyper("disk_convert", { source: f.source.trim(), dest: f.dest.trim(), format: f.format })).catch(() => {}); });
$("compactdisk").addEventListener("click", () => {
  const p = prompt("Compact which disk? Full path of the disk file (its VM must be stopped):");
  if (p?.trim()) task(`Compact ${p.trim()}`, rhyper("disk_compact", { path: p.trim() })).catch(() => {});
});
$("convdisk-inspect").addEventListener("click", async () => {
  const info = $("convdisk-info");
  try { info.textContent = await rhyper("disk_info", { path: $("convdisk-form").source.value.trim() }); } catch (err) { info.textContent = String(err); }
  info.hidden = false;
});

// New virtual switch dialog
function syncSwitchType() {
  const t = $("newswitch-form").type.value;
  document.querySelector("#newswitch-dlg [data-sw=subnet]").hidden = !["internal", "nat"].includes(t);
  document.querySelector("#newswitch-dlg [data-sw=adapter]").hidden = t !== "external";
}
function openNewSwitch() {
  $("newswitch-form").adapter.replaceChildren(...adapters.map((a) => el("option", { value: a, textContent: a })));
  openForm("newswitch");
  syncSwitchType();
}
$("newswitch-form").type.addEventListener("change", syncSwitchType);
formDialog("newswitch", async (f) => {
  const args = { name: f.name.trim(), type: f.type };
  if (["internal", "nat"].includes(f.type) && f.subnet.trim()) args.subnet = f.subnet.trim();
  if (f.type === "external") args.adapter = f.adapter;
  await task(`Create switch ${args.name}`, rhyper("switch_create", args));
  selected = args.name;
  await refresh();
});

// Details pane below the grid (Hyper-V Manager's bottom pane): Summary, Networking, Checkpoints of the selected rhyper VM.
const fmtUptime = (s) => s == null ? "" : `${Math.floor(s / 86400) ? Math.floor(s / 86400) + "d " : ""}${String(Math.floor(s / 3600) % 24).padStart(2, "0")}:${String(Math.floor(s / 60) % 60).padStart(2, "0")}:${String(Math.floor(s) % 60).padStart(2, "0")}`;
const dl = (pairs) => el("dl", {}, pairs.filter(([, v]) => v !== undefined).flatMap(([k, v]) => [el("dt", { textContent: k }), el("dd", { textContent: String(v) })]));
function detError(e) { $("det-error").textContent = e ? String(e) : ""; $("det-error").hidden = !e; }
function renderDetails() {
  const r = view === "machines" ? current() : null;
  const show = r?.kind === "rhyper" && !dock;
  $("details").hidden = !show;
  if (!show) return;
  if (det.id !== r.id) Object.assign(det, { id: r.id, guest: null, cps: null }), detError(null);
  document.querySelectorAll("[data-det]").forEach((b) => b.setAttribute("aria-selected", b.dataset.det === det.tab));
  const c = r.cfg;
  let body;
  if (det.tab === "summary") {
    // guest info through the agent: once per VM start, one call at a time
    const key = `${r.id}:${c.pid}`;
    if (r.running && r.agent && !r.paused && !isBusy() && det.guest?.key !== key && !det.guestBusy) {
      det.guestBusy = true;
      det.guest = { key, text: "Asking the guest agent…" };
      rhyper("vm_guest_info", vmArgs(r)).then((t) => ({ key, info: JSON.parse(t) }), (e) => ({ key, text: String(e) }))
        .then((g) => { det.guestBusy = false; if (det.guest?.key === key) det.guest = g; renderDetails(); });
    }
    const g = r.running && r.agent && det.guest?.key === key ? det.guest : null;
    body = dl([
      ["State", r.state], ["Firmware", c.kernel ? "Linux direct boot" : c.firmware === "bios" ? "BIOS (Generation 1)" : "UEFI (Generation 2)"],
      ["Processors", c.cpus], ["Assigned memory", `${c.memory_mb} MB`], ["Memory usage", r.usage || "—"], ["Uptime", r.running ? fmtUptime(r.uptime_s) : "—"],
      ["Notes", c.notes || "—"],
      ...(!c.agent ? [["Guest agent", "Not installed"]] : !g ? [["Guest agent", r.running ? (r.paused ? "VM paused" : "—") : "VM not running"]]
        : g.info ? [["Guest OS", g.info.os], ["Guest kernel", g.info.kernel], ["Guest host name", g.info.hostname], ["Guest uptime", fmtUptime(g.info.uptime_s)]]
        : [["Guest agent", g.text]]),
    ]);
  } else if (det.tab === "net") {
    const fw = c.port_forwards || [];
    body = dl([
      ["Virtual switch", c.switch || "None"], ["rhyper NAT", c.network ? "Connected" : "Not connected"],
      ["MAC address", c.network || c.switch ? c.mac || "Dynamic" : "—"],
      ["Port forwards", fw.length ? fw.join("\n") : "None"],
    ]);
  } else {
    if (!det.cps) loadDetCheckpoints(r);
    const list = det.cps?.list || [];
    const act = (label, fn, off) => { const b = el("button", { type: "button", textContent: label, disabled: !!off || isBusy() || det.cpBusy }); b.onclick = () => fn(); return b; };
    body = el("div", {}, [
      !c.disk ? el("p", { className: "hint", textContent: "This VM has no disk, so it has no checkpoints." })
      : !list.length ? el("p", { className: "hint", textContent: det.cps ? "No checkpoints yet. Create one with Checkpoint in the ribbon." : "Loading…" })
      : el("table", { className: "timeline" }, [el("thead", {}, [el("tr", {}, ["NAME", "CREATED", "NOTES", ""].map((h) => el("th", { textContent: h })))]),
        el("tbody", {}, list.map((cp) => el("tr", {}, [
          el("td", { textContent: cp.name }), el("td", { textContent: cp.created ? new Date(cp.created * 1000).toLocaleString() : "" }),
          el("td", { className: "notes", textContent: cp.notes }),
          el("td", {}, [
            act("Apply", () => confirm(`Apply checkpoint ${cp.name} to ${r.name}? The disk's current contents are replaced; a running VM is turned off and started again.`) && detCp(r, { op: "restore", checkpoint: cp.name })),
            act("Rename", () => { const n = prompt(`New name for checkpoint ${cp.name}:`, cp.name); if (n && n.trim() !== cp.name) detCp(r, { op: "rename", checkpoint: cp.name, new_name: n.trim() }); }),
            act("Notes", () => { const n = prompt(`Notes for checkpoint ${cp.name}:`, cp.notes); if (n !== null) detCp(r, { op: "notes", checkpoint: cp.name, notes: n }); }),
            act("Delete", () => confirm(`Delete checkpoint ${cp.name}?`) && detCp(r, { op: "delete", checkpoint: cp.name })),
          ]),
        ]))), el("tfoot", {}, [el("tr", {}, [el("td", { colSpan: 4, textContent: r.running ? "Now (running)" : "Now" })])])]),
      c.disk ? el("p", { className: "hint", textContent: "Checkpoints keep only the parts of the disk that changed since another one, and each stays whole on its own. A running VM pauses while one is taken, and restarts to apply one." }) : "",
    ]);
  }
  $("det-body").replaceChildren(body);
}
async function loadDetCheckpoints(r) {
  const cps = { id: r.id, list: null };
  det.cps = cps;
  if (!r.cfg.disk) return;
  try {
    const list = JSON.parse(await rhyper("vm_checkpoint", { ...vmArgs(r), op: "list" }));
    if (det.cps === cps) cps.list = list;
  } catch (e) {
    if (det.cps === cps) { detError(e); cps.list = []; }
  }
  if (det.cps === cps) renderDetails();
}
async function detCp(r, args) {
  if (det.cpBusy) return;
  det.cpBusy = true;
  detError(null);
  renderDetails();
  try { await task(`Checkpoint ${args.op} ${args.checkpoint}: ${r.name}`, rhyper("vm_checkpoint", { ...vmArgs(r), ...args })); } catch (e) { detError(e); }
  finally { det.cpBusy = false; }
  await loadDetCheckpoints(r);
}
document.querySelectorAll("[data-det]").forEach((b) => b.addEventListener("click", () => { det.tab = b.dataset.det; if (det.tab === "cp") det.cps = null; detError(null); renderDetails(); }));

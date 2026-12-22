// Machines view: command palette (Ctrl+K), VM context menu, filter chips, grouped and zebra rows,
// CPU sparklines, tags, folders and the node health tree. Loads after app.js and uses its globals
// (VIEWS, rows, view, selected, nodes, rhyper, run, enabled, render, refresh, el, copyText, showError).
(() => {
  const UI = (window.rhyperUI = window.rhyperUI || {});
  const M = VIEWS.machines;
  const saved = (k, d) => { try { return JSON.parse(localStorage.getItem("machines." + k)) ?? d; } catch { return d; } };
  const keep = (k, v) => localStorage.setItem("machines." + k, JSON.stringify(v));
  const opt = { chip: "All", group: saved("group", ""), zebra: saved("zebra", false), collapsed: new Set() };
  const hist = new Map(); // row id -> [[ms, cpu %]], about 5 minutes
  const HISTORY_MS = 5 * 60 * 1000;
  let machines = []; // last machines load, for the palette while another view is open
  let flash = null; // last message: kept in the status bar for a few seconds, over the refreshes
  const say = (msg, kind = "info") => { flash = { msg, until: Date.now() + 6000 }; $("status").textContent = msg; UI.notify?.(kind === "ok" ? "success" : kind, msg); };
  const fail = (e) => { showError(e); UI.notify?.("error", String(e)); };

  // shortcut: rhyperd has no guest OS field; guessed from tags, boot mode, Secure Boot template and name. Use guest info once the agent reports it for every VM.
  function osOf(r) {
    const t = r.tags || [], c = r.cfg || {};
    if (t.includes("windows")) return "Windows";
    if (t.includes("linux") || r.kind === "wsl" || c.kernel || c.secure_boot_template === "uefi-ca") return "Linux";
    if (c.secure_boot_template === "windows" || /win|dc\d/i.test(r.name)) return "Windows";
    return "";
  }

  // ---------- data: CPU history, OS, tags ----------
  const load0 = M.load;
  M.load = async function () {
    const list = await load0.call(this);
    const now = Date.now();
    for (const r of list) {
      r.os = osOf(r);
      r.tagsLabel = (r.tags || []).join(", ");
      r.cpu = r.cpu_percent ?? "";
      if (r.cpu_percent != null) hist.set(r.id, [...(hist.get(r.id) || []), [now, r.cpu_percent]].filter(([t]) => now - t <= HISTORY_MS));
      else hist.delete(r.id);
    }
    machines = list;
    return list;
  };
  M.columns = [...M.columns, ["cpu", "CPU (5 MIN)"], ["tagsLabel", "TAGS"]];

  const TAG_COLORS = ["#B5471B", "#0F6E66", "#5B3A9A", "#6B7685", "#2E6FB5", "#8A5A00", "#3B7A2A", "#4A5563"];
  const tagColor = (t) => TAG_COLORS[[...t].reduce((h, c) => (h * 31 + c.charCodeAt(0)) >>> 0, 7) % TAG_COLORS.length];
  const NS = "http://www.w3.org/2000/svg";
  function spark(points) {
    const s = document.createElementNS(NS, "svg");
    s.setAttribute("class", "spark");
    s.setAttribute("width", "80");
    s.setAttribute("height", "20");
    s.setAttribute("aria-hidden", "true");
    const now = Date.now();
    const p = document.createElementNS(NS, "polyline");
    const pts = points.map(([t, v]) => `${(80 - ((now - t) / HISTORY_MS) * 80).toFixed(1)},${(18 - (v / 100) * 16).toFixed(1)}`);
    if (pts.length === 1) pts.unshift(`0,${pts[0].split(",")[1]}`); // one sample: a flat line
    p.setAttribute("points", pts.join(" "));
    s.append(p);
    return s;
  }
  const tagEl = (t) => { const x = el("span", { className: "mtag", textContent: t }); x.style.background = tagColor(t); return x; };
  M.cell = (key, r, td) => {
    if (key === "name" && r.kind === "rhyper") td.draggable = true; // drag onto a folder in the inventory
    if (key === "cpu") {
      if (r.cpu_percent != null) td.append(spark(hist.get(r.id) || []), `${Math.round(r.cpu_percent)}%`);
      return true;
    }
    if (key === "tagsLabel") { td.append(...(r.tags || []).map(tagEl)); return true; }
    return false;
  };

  // ---------- filter chips ----------
  const CHIPS = {
    All: () => true,
    Running: (r) => r.running,
    Off: (r) => !r.running,
    Windows: (r) => r.os === "Windows",
    Linux: (r) => r.os === "Linux",
    "Has checkpoints": (r) => r.checkpoints > 0,
  };
  M.keep = (r) => CHIPS[opt.chip](r);
  const chips = el("div", { className: "chips", role: "group", ariaLabel: "Filter machines" }, Object.keys(CHIPS).map((c) => {
    const b = el("button", { type: "button", className: "chip", textContent: c });
    b.dataset.chip = c;
    b.onclick = () => { opt.chip = c; selected = null; render(); };
    return b;
  }));
  document.querySelector(".search").append(chips);

  // ---------- grouped rows ----------
  const GROUPS = {
    state: (r) => [r.state],
    node: (r) => [r.nodeLabel],
    tag: (r) => (r.tags?.length ? r.tags : ["(no tag)"]),
    folder: (r) => [r.folder || "(no folder)"],
  };
  const STATE_ORDER = ["Running", "Paused", "Stopped", "Replica"];
  function renderGroups(list, cols) {
    const groups = new Map();
    for (const r of list) for (const k of GROUPS[opt.group](r)) groups.set(k, [...(groups.get(k) || []), r]);
    const keys = [...groups.keys()].sort((a, b) => opt.group === "state" ? STATE_ORDER.indexOf(a) - STATE_ORDER.indexOf(b) : a.localeCompare(b, undefined, { numeric: true }));
    return keys.flatMap((k) => {
      const id = `${opt.group}:${k}`, open = !opt.collapsed.has(id);
      const b = el("button", { type: "button", className: "group-toggle", ariaExpanded: String(open), textContent: `${k.toUpperCase()} (${groups.get(k).length})` });
      b.onclick = () => { open ? opt.collapsed.add(id) : opt.collapsed.delete(id); renderRows(); };
      return [el("tr", { className: "group-row" }, [el("td", { colSpan: cols.length }, [b])]), ...(open ? groups.get(k).map((r) => rowEl(r, cols)) : [])];
    });
  }
  Object.defineProperty(M, "renderGroups", { get: () => (opt.group ? renderGroups : undefined) });

  // ---------- VIEW ribbon: zebra rows, group by ----------
  const zebraBtn = el("button", { className: "rb toggle", id: "toggle-zebra" });
  zebraBtn.innerHTML = '<svg><use href="#i-statusbar"/></svg>Zebra<br>rows';
  zebraBtn.setAttribute("aria-pressed", opt.zebra);
  zebraBtn.onclick = () => { opt.zebra = !opt.zebra; keep("zebra", opt.zebra); zebraBtn.setAttribute("aria-pressed", opt.zebra); UI.afterRender(); };
  const groupSel = el("select", { id: "group-by" }, [["", "None"], ["state", "State"], ["node", "Node"], ["tag", "Tag"], ["folder", "Folder"]]
    .map(([v, t]) => el("option", { value: v, textContent: t })));
  groupSel.value = opt.group;
  const setGroup = (g) => { opt.group = g; groupSel.value = g; keep("group", g); renderRows(); };
  groupSel.onchange = () => setGroup(groupSel.value);
  $("ribbon-view").append(el("div", { className: "group" }, [
    el("div", { className: "buttons" }, [zebraBtn, el("label", { className: "rb-select" }, ["Group by", groupSel])]),
    el("div", { className: "glabel", textContent: "Machines" }),
  ]));

  // ---------- inventory: nodes with health, folders, tags ----------
  const tree0 = M.tree;
  const dot = (cls, label) => (row) => row.insertBefore(el("span", { className: `hdot ${cls}`, role: "img", ariaLabel: label }), row.querySelector(".count"));
  const indent = (n) => (row, li) => { li.style.paddingLeft = `${16 * n}px`; };
  function folderPaths(list) {
    const out = new Set();
    for (const r of list) {
      const parts = (r.folder || "").split("/").filter(Boolean);
      parts.forEach((_, i) => out.add(parts.slice(0, i + 1).join("/")));
    }
    return [...out].sort((a, b) => a.localeCompare(b));
  }
  M.tree = (list) => {
    const base = tree0(list).filter((t) => !t.nodeName); // All, WSL, rhyper machines
    const inFolder = (f) => (r) => r.folder === f || (r.folder || "").startsWith(f + "/");
    const folders = folderPaths(list);
    const tags = [...new Set(list.flatMap((r) => r.tags || []))].sort();
    const drop = (f) => (row) => {
      row.ondragover = (e) => { if (e.dataTransfer.types.includes("text/x-rhyper-vm")) { e.preventDefault(); row.classList.add("drop"); } };
      row.ondragleave = () => row.classList.remove("drop");
      row.ondrop = (e) => { e.preventDefault(); row.classList.remove("drop"); const r = rows.find((x) => x.id === e.dataTransfer.getData("text/x-rhyper-vm")); if (r) moveToFolder(r, f); };
    };
    const health = (n) => !n.online ? ["bad", "offline"] : n.latency_ms > 500 ? ["warn", `slow (${n.latency_ms} ms)`] : ["ok", "online"];
    return [
      ...base,
      { header: true, label: "NODES" },
      { key: "node:local", label: "This computer", icon: "host", filter: (r) => !r.node, decorate: dot("ok", "online") },
      ...nodes.map((n) => ({ label: `Node ${n.name}`, icon: "host", nodeName: n.name, filter: (r) => r.node === n.name, decorate: dot(...health(n)) })),
      { header: true, label: "FOLDERS" },
      ...folders.map((f) => ({
        key: `folder:${f}`, label: f.split("/").pop(), icon: "stack", filter: inFolder(f),
        decorate: (row, li) => { indent(f.split("/").length)(row, li); drop(f)(row); row.dataset.folder = f; },
      })),
      { key: "folder:", label: "No folder", icon: "stack", filter: (r) => r.kind === "rhyper" && !r.folder, decorate: (row, li) => { indent(1)(row, li); drop("")(row); row.dataset.folder = ""; } },
      ...(tags.length ? [{ header: true, label: "TAGS" }] : []),
      ...tags.map((t) => ({ key: `tag:${t}`, label: t, icon: "default", filter: (r) => (r.tags || []).includes(t), decorate: (row) => { const d = el("span", { className: "hdot" }); d.style.background = tagColor(t); row.insertBefore(d, row.querySelector(".count")); } })),
    ];
  };
  $("rows").addEventListener("dragstart", (e) => {
    const tr = e.target.closest?.("tr[data-id]");
    if (!tr) return;
    e.dataTransfer.setData("text/x-rhyper-vm", tr.dataset.id);
    e.dataTransfer.effectAllowed = "move";
    UI.dragging = true;
  });
  document.addEventListener("dragend", () => { UI.dragging = false; });

  async function moveToFolder(r, folder) {
    try {
      await rhyper("vm_configure", { ...vmArgs(r), folder });
      say(folder ? `Moved ${r.name} to folder ${folder}` : `Removed ${r.name} from its folder`, "success");
    } catch (e) { fail(e); }
    await refresh();
  }
  const rhyperSel = () => (view === "machines" && current()?.kind === "rhyper" ? current() : null);
  function askFolder(r) {
    const f = prompt(`Folder for ${r.name} (levels separated by /, empty for none):`, r.folder || "");
    if (f !== null) moveToFolder(r, f.trim().replace(/\s*\/\s*/g, "/"));
  }
  async function editTags(r) {
    const t = prompt(`Tags for ${r.name}, separated by commas:`, (r.tags || []).join(", "));
    if (t === null) return;
    try {
      await rhyper("vm_configure", { ...vmArgs(r), tags: [...new Set(t.split(",").map((x) => x.trim()).filter(Boolean))] });
      say(`Tags of ${r.name} saved`, "success");
    } catch (e) { fail(e); }
    await refresh();
  }

  // ---------- after every render ----------
  UI.afterRender = () => {
    const on = view === "machines";
    if (flash && Date.now() < flash.until) $("status").textContent = flash.msg;
    chips.hidden = !on;
    chips.querySelectorAll(".chip").forEach((b) => b.setAttribute("aria-pressed", b.dataset.chip === opt.chip));
    document.querySelector(".grid").classList.toggle("zebra", on && opt.zebra);
    const head = [...document.querySelectorAll("#tree .tree-head")].find((h) => h.textContent.startsWith("FOLDERS"));
    if (head && !head.querySelector("button")) {
      const b = el("button", { type: "button", className: "icon-btn tree-add", title: "New folder for the selected VM", ariaLabel: "New folder for the selected VM" });
      b.innerHTML = '<svg><use href="#i-new"/></svg>';
      b.onclick = () => { const r = rhyperSel(); r ? askFolder(r) : say("Select an rhyper VM first, then choose its new folder."); };
      head.append(b);
    }
  };

  // ---------- context menu ----------
  let menu = null; // { root, row }
  function closeMenu(focusRow = true) {
    if (!menu) return;
    const id = menu.rowId;
    menu.root.remove();
    menu = null;
    if (focusRow) document.querySelector(`#rows tr[data-id="${CSS.escape(id)}"]`)?.focus();
  }
  function menuList(items, cls = "vmmenu") {
    const ul = el("ul", { className: cls, role: "menu" });
    for (const it of items) {
      if (it === "-") { ul.append(el("li", { className: "sep", role: "separator" })); continue; }
      if (it.note) { ul.append(el("li", { className: "note", role: "presentation", textContent: it.note })); continue; }
      const li = el("li", { role: "menuitem", tabIndex: -1 }, [el("span", { textContent: it.label }), el("span", { className: "kbd", textContent: it.sub ? "▸" : it.key || "" })]);
      if (it.disabled) li.setAttribute("aria-disabled", "true");
      if (it.sub) { li.setAttribute("aria-haspopup", "menu"); li.setAttribute("aria-expanded", "false"); }
      li._item = it;
      ul.append(li);
    }
    return ul;
  }
  const itemsOf = (ul) => [...ul.querySelectorAll(":scope > li[role=menuitem]")];
  async function openSub(li) {
    const ul = li.parentElement;
    ul.querySelectorAll(":scope > li > ul").forEach((s) => { s.remove(); s.parentElement?.setAttribute("aria-expanded", "false"); });
    ul.querySelectorAll(":scope > li[aria-expanded=true]").forEach((x) => x.setAttribute("aria-expanded", "false"));
    if (li.getAttribute("aria-disabled") === "true") return null;
    const sub = menuList([{ note: "Loading…" }], "vmmenu sub");
    li.append(sub);
    li.setAttribute("aria-expanded", "true");
    const items = await li._item.sub();
    if (!sub.isConnected) return null;
    sub.replaceWith(menuList(items.length ? items : [{ note: "Nothing here" }], "vmmenu sub"));
    const s = li.querySelector(":scope > ul");
    const b = s.getBoundingClientRect();
    if (b.right > innerWidth) s.classList.add("left");
    if (b.bottom > innerHeight) s.style.top = `${innerHeight - b.bottom}px`;
    return s;
  }
  function activate(li) {
    if (!li || li.getAttribute("aria-disabled") === "true") return;
    const it = li._item;
    if (it.sub) return openSub(li).then((s) => itemsOf(s || el("ul"))[0]?.focus());
    closeMenu(false);
    it.run();
  }

  const fullArgs = (r) => {
    const { name, pid, mac, port_forwards, ...rest } = r.cfg;
    return Object.fromEntries(Object.entries(rest).filter(([, v]) => v !== null && v !== undefined));
  };
  async function cloneTo(r, linked, node) {
    const n = prompt(`Name of the ${linked ? "linked clone" : node ? `copy on node ${node}` : "full copy"} of ${r.name}:`, `${r.name}-clone`);
    if (!n) return;
    const target = n.trim();
    say(`Cloning ${r.name}…`);
    try {
      const p = node ? rhyper("vm_create", { ...fullArgs(r), name: target, node }) : rhyper("vm_clone", { ...vmArgs(r), new_name: target, linked });
      await task(`Clone ${r.name} to ${target}`, p);
      selected = vmId(target, node || r.node);
      say(`Cloned ${r.name} to ${target}`, "success");
    } catch (e) { fail(e); }
    await refresh();
  }
  const normPath = (p) => String(p || "").replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
  async function moveTo(r, node) {
    if (!confirm(`Move ${r.name} to node ${node}? It is defined there with the same files, then removed here.`)) return;
    try {
      // vm_delete removes the VM's folder: refuse when a disk/kernel/initrd lives in it, as the node could not reach it anyway
      const dir = normPath(await rhyper("vm_open_folder", { name: r.name, open: false }));
      const files = [r.cfg.disk, r.cfg.kernel, r.cfg.initrd, ...(r.cfg.drives || []).map((d) => d.path)].filter(Boolean);
      if (files.some((f) => { const nf = normPath(f); return nf === dir || nf.startsWith(dir + "\\"); })) throw new Error(`${r.name} keeps a file in its own folder; clone it to the node or use shared storage`);
      if (r.checkpoints) throw new Error(`${r.name} has checkpoints in its folder, which a move would delete; delete them first or clone instead`);
      // a move keeps the VM's identity (a clone must not): its fixed MAC and its port forwards go along
      await task(`Move ${r.name} to node ${node}`, (async () => {
        await rhyper("vm_create", { ...fullArgs(r), ...(r.cfg.mac ? { mac: r.cfg.mac } : {}), ...(r.cfg.port_forwards?.length ? { port_forwards: r.cfg.port_forwards } : {}), name: r.name, node });
        await rhyper("vm_delete", { name: r.name });
      })());
      selected = vmId(r.name, node);
      say(`Moved ${r.name} to node ${node}`, "success");
    } catch (e) { fail(e); }
    await refresh();
  }
  async function copyIp(r) {
    try {
      const ip = JSON.parse(await rhyper("vm_guest_info", vmArgs(r))).ipv4;
      if (!ip) throw new Error(`${r.name} reports no IPv4 address`);
      await copyText(ip);
      say(`Copied ${ip}`, "success");
    } catch (e) { fail(e); }
  }

  let repBusy = false;
  function vmMenuItems(r) {
    const a = (act) => !enabled(act);
    const online = nodes.filter((n) => n.online && n.name !== r.node);
    const writable = !!r.cfg.disk || (r.cfg.drives || []).some((d) => !d.dvd && !d.read_only);
    return [
      { label: "Connect console", key: "", disabled: a("console"), run: () => run("console") },
      { label: "Start", disabled: a("start"), run: () => run("start") },
      { label: "Shut down", disabled: a("shutdown"), run: () => run("shutdown") },
      { label: "Turn off", disabled: a("stop"), run: () => run("stop") },
      r.paused ? { label: "Resume", disabled: a("resume"), run: () => run("resume") } : { label: "Pause", disabled: a("pause"), run: () => run("pause") },
      "-",
      { label: "Checkpoint", disabled: a("checkpoint"), run: () => run("checkpoint") },
      {
        label: "Revert to", disabled: !r.cfg.disk || !r.checkpoints,
        sub: async () => {
          let list = [];
          try { list = JSON.parse(await rhyper("vm_checkpoint", { ...vmArgs(r), op: "list" })); } catch (e) { return [{ note: String(e) }]; }
          return list.slice().reverse().map((c) => ({
            label: `${c.name}${c.created ? " · " + new Date(c.created * 1000).toLocaleDateString() : ""}`,
            run: async () => {
              if (!confirm(`Apply checkpoint ${c.name} to ${r.name}? The disk's current contents are replaced; a running VM is turned off and started again.`)) return;
              try { await rhyper("vm_checkpoint", { ...vmArgs(r), op: "restore", checkpoint: c.name }); say(`Reverted ${r.name} to ${c.name}`, "success"); } catch (e) { fail(e); }
              await refresh();
            },
          }));
        },
      },
      {
        label: "Replication", disabled: !r.cfg.disk,
        sub: async () => {
          // one replication action at a time: a second failover queued behind the first would fail after it
          const rep = async (tool, args, done) => {
            if (repBusy) return;
            repBusy = true;
            try { const t = await rhyper(tool, { ...vmArgs(r), ...args }); say(done || t, "success"); } catch (e) { fail(e); } finally { repBusy = false; }
            await refresh();
          };
          if (repBusy) return [{ note: "A replication action is running…" }];
          if (r.replicaOf != null) return [
            { note: `Replica of ${r.replicaOf || "another node"}` },
            { label: "Fail over here (start the last copy)", run: () => confirm(`Start ${r.name} here from its last replicated copy? Make sure it no longer runs on ${r.replicaOf || "its source"}.`) && rep("vm_failover", { op: "unplanned" }) },
          ];
          if (r.replication) return [
            { note: `To ${r.replication.node} every ${r.replication.interval_min} min${r.replication.last_error ? " · last error: " + r.replication.last_error : r.replication.last_ok ? " · last sync " + new Date(r.replication.last_ok * 1000).toLocaleString() : ""}` },
            { label: "Replicate now", run: () => rep("vm_replicate", { op: "now" }) },
            { label: "Planned failover", run: () => confirm(`Shut down ${r.name}, sync it a last time and start it on ${r.replication.node}?`) && rep("vm_failover", { op: "planned" }) },
            { label: "Stop replicating", run: () => rep("vm_replicate", { op: "disable" }) },
          ];
          // a VM on another node replicates to a node that node knows, by the name it gave it there
          if (r.node) return [{ label: "Replicate to a node…", run: () => { const t = prompt(`Replicate ${r.name} to which node, by the name ${r.node} knows it under (node_add there)?`); if (t) rep("vm_replicate", { op: "enable", target: t.trim(), interval_min: 15 }); } }];
          const targets = nodes.filter((n) => n.online);
          return targets.length ? targets.map((n) => ({ label: `Replicate to ${n.name}`, run: () => rep("vm_replicate", { op: "enable", target: n.name, interval_min: 15 }) }))
            : [{ note: "Add another rhyper node first (Nodes)" }];
        },
      },
      {
        label: "Clone", disabled: r.running,
        sub: async () => [
          { label: "Clone (linked)", disabled: writable, run: () => cloneTo(r, true) },
          { label: "Clone (full copy)", run: () => cloneTo(r, false) },
          ...(online.length ? online.map((n) => ({ label: `Clone to node ${n.name}`, run: () => cloneTo(r, false, n.name) })) : [{ label: "Clone to node", disabled: true }]),
          ...(writable ? [{ note: "Linked clones need a VM without writable disks" }] : []),
          ...(online.length ? [{ note: "To a node: its files must be at the same paths there" }] : []),
        ],
      },
      {
        label: "Move to node", disabled: r.running || !!r.node || !online.length,
        sub: async () => [...online.map((n) => ({ label: n.name, run: () => moveTo(r, n.name) })), { note: "Its files must be at the same paths there" }],
      },
      { label: "Move to folder…", run: () => askFolder(r) },
      { label: "Edit tags…", run: () => editTags(r) },
      "-",
      { label: "Copy IP address", disabled: !r.running || r.paused || !r.agent, run: () => copyIp(r) },
      { label: "Add database…", disabled: !r.running || r.paused || !r.agent, run: () => UI.addDatabase?.(r) },
      { label: "Open folder", disabled: !!r.node, run: () => rhyper("vm_open_folder", { name: r.name }).then((p) => say(`Opened ${p}`), fail) },
      { label: "Settings…", disabled: a("settings"), run: () => run("settings") },
      "-",
      { label: "Delete", key: "Del", disabled: a("delete"), run: () => run("delete") },
    ];
  }
  M.menu = (r, x, y) => {
    if (r.kind !== "rhyper") return false;
    closeMenu(false);
    $("ctxmenu").hidden = true;
    const root = menuList(vmMenuItems(r));
    root.id = "vmmenu";
    root.setAttribute("aria-label", `Actions for ${r.name}`);
    document.body.append(root);
    root.style.left = Math.max(0, Math.min(x, innerWidth - root.offsetWidth - 4)) + "px";
    root.style.top = Math.max(0, Math.min(y, innerHeight - root.offsetHeight - 4)) + "px";
    menu = { root, rowId: r.id };
    root.addEventListener("click", (e) => { e.stopPropagation(); activate(e.target.closest("li[role=menuitem]")); });
    root.addEventListener("mouseover", (e) => {
      const li = e.target.closest("li[role=menuitem]");
      if (!li || li === document.activeElement || (li.contains(document.activeElement) && li !== document.activeElement)) return;
      li.focus();
      if (!li._item.sub) li.parentElement.querySelectorAll(":scope > li[aria-expanded=true]").forEach((x) => { x.setAttribute("aria-expanded", "false"); x.querySelector(":scope > ul")?.remove(); });
      else if (li.getAttribute("aria-expanded") !== "true") openSub(li);
    });
    root.addEventListener("keydown", (e) => {
      const li = e.target.closest("li[role=menuitem]");
      if (!li) return;
      const list = itemsOf(li.parentElement), i = list.indexOf(li);
      const move = (d) => list[(i + d + list.length) % list.length].focus();
      const parentLi = li.parentElement.parentElement.closest?.("li[role=menuitem]");
      if (e.key === "ArrowDown") move(1);
      else if (e.key === "ArrowUp") move(-1);
      else if (e.key === "Home") list[0].focus();
      else if (e.key === "End") list[list.length - 1].focus();
      else if (e.key === "Enter" || e.key === " " || (e.key === "ArrowRight" && li._item.sub)) activate(li);
      else if ((e.key === "ArrowLeft" || e.key === "Escape") && parentLi) { li.parentElement.remove(); parentLi.setAttribute("aria-expanded", "false"); parentLi.focus(); }
      else if (e.key === "Escape" || e.key === "Tab") closeMenu();
      else return;
      e.preventDefault();
      e.stopPropagation();
    });
    (itemsOf(root).find((li) => li.getAttribute("aria-disabled") !== "true") || itemsOf(root)[0])?.focus();
    return true;
  };
  document.addEventListener("mousedown", (e) => { if (menu && !menu.root.contains(e.target)) closeMenu(false); });
  addEventListener("blur", () => closeMenu(false));

  // ---------- command palette ----------
  const extra = []; // commands from other modules: arrays or functions returning arrays of { label, run, section?, hint?, keywords? }
  UI.addCommands = (cmds) => { extra.push(cmds); };
  const btnLabel = (b) => [...b.childNodes].filter((n) => n.nodeName !== "svg").map((n) => (n.nodeName === "BR" ? " " : n.textContent)).join("").replace(/- /g, "").replace(/\s+/g, " ").trim();
  const VM_ACTS = new Set(["start", "stop", "restart", "shutdown", "pause", "resume", "console", "terminal", "logs", "default", "settings", "checkpoint", "delete"]);
  let switchCache = [];
  function gather() {
    const r = current();
    const out = [];
    for (const b of document.querySelectorAll("#ribbon-home .rb")) {
      if (b.disabled || b.hidden) continue;
      const act = b.dataset.act, label = btnLabel(b);
      out.push({ section: "Commands", label: act && VM_ACTS.has(act) && r ? `${label}: ${r.name}` : label, run: () => b.click() });
    }
    const vm = rhyperSel();
    if (vm) out.push({ section: "Commands", label: `Move to folder…: ${vm.name}`, run: () => askFolder(vm) }, { section: "Commands", label: `Edit tags…: ${vm.name}`, run: () => editTags(vm) });
    for (const s of document.querySelectorAll(".section")) out.push({ section: "Commands", label: `Go to ${s.textContent}`, hint: "View", run: () => s.click() });
    for (const x of extra) for (const c of (typeof x === "function" ? x() : x) || []) out.push({ section: "Commands", ...c });
    for (const m of machines) {
      out.push({
        section: "Machines", label: m.name, hint: [m.state, m.os, m.nodeLabel].filter(Boolean).join(" · "),
        run: () => { if (view !== "machines") switchView("machines"); selected = m.id; render(); },
      });
    }
    for (const s of switchCache) out.push({ section: "Switches", label: s.name, hint: `${s.kind} switch`, run: () => { switchView("switches"); node = null; selected = s.name; render(); } });
    for (const b of document.querySelectorAll("#ribbon-view .rb")) {
      const p = b.getAttribute("aria-pressed");
      out.push({ section: "Settings", label: btnLabel(b), hint: p === null ? "" : p === "true" ? "On" : "Off", run: () => b.click() });
    }
    for (const o of groupSel.options) out.push({ section: "Settings", label: `Group machines by ${o.textContent.toLowerCase()}`, hint: opt.group === o.value ? "Current" : "", run: () => setGroup(o.value) });
    out.push({ section: "Settings", label: "Host information", run: () => switchView("host") });
    return out;
  }
  // subsequence match: higher for consecutive letters and word starts; -1 when q is not in s
  function fuzzy(q, s) {
    if (!q) return 0;
    const t = s.toLowerCase();
    let score = 0, j = 0, prev = -2;
    for (const ch of q) {
      const k = t.indexOf(ch, j);
      if (k < 0) return -1;
      score += (k === prev + 1 ? 5 : 1) + (k === 0 || " :-_·".includes(t[k - 1]) ? 3 : 0);
      prev = k;
      j = k + 1;
    }
    return score - t.length / 100;
  }
  const pal = el("div", { id: "palette", className: "palette", role: "dialog", ariaModal: "true", ariaLabel: "Command palette", hidden: true });
  const palInput = el("input", { type: "text", id: "pal-input", placeholder: "Search commands, machines, switches and settings", autocomplete: "off", spellcheck: false, role: "combobox", ariaLabel: "Search commands, machines, switches and settings", ariaExpanded: "true", ariaAutoComplete: "list" });
  palInput.setAttribute("aria-controls", "pal-list");
  const palList = el("ul", { id: "pal-list", role: "listbox", ariaLabel: "Results" });
  pal.append(el("div", { className: "pal-box" }, [palInput, palList]));
  document.body.append(pal);
  let palItems = [], palIndex = 0, palReturn = null;
  function palRender() {
    const q = palInput.value.trim().toLowerCase();
    const all = gather();
    palItems = [];
    const out = [];
    for (const sec of ["Commands", "Machines", "Switches", "Settings"]) {
      const hits = all.filter((c) => c.section === sec).map((c) => [fuzzy(q, `${c.label} ${c.keywords || ""}`), c]).filter(([s]) => s >= 0);
      if (q) hits.sort((a, b) => b[0] - a[0]);
      const shown = hits.slice(0, q ? 8 : 5);
      if (!shown.length) continue;
      out.push(el("li", { className: "pal-sec", role: "presentation", textContent: sec.toUpperCase() }));
      for (const [, c] of shown) {
        const i = palItems.push(c) - 1;
        const li = el("li", { role: "option", id: `pal-i-${i}`, className: "pal-it" }, [el("span", { textContent: c.label }), el("span", { className: "pal-hint", textContent: c.hint || "" })]);
        li.onmousemove = () => { if (palIndex !== i) { palIndex = i; palMark(); } };
        li.onclick = () => palRun(i);
        out.push(li);
      }
    }
    if (!palItems.length) out.push(el("li", { className: "pal-none", role: "presentation", textContent: "No matches" }));
    palList.replaceChildren(...out);
    palIndex = Math.min(palIndex, Math.max(0, palItems.length - 1));
    palMark();
  }
  function palMark() {
    palList.querySelectorAll("[role=option]").forEach((li) => li.setAttribute("aria-selected", li.id === `pal-i-${palIndex}`));
    const cur = $(`pal-i-${palIndex}`);
    if (cur) { palInput.setAttribute("aria-activedescendant", cur.id); cur.scrollIntoView({ block: "nearest" }); } else palInput.removeAttribute("aria-activedescendant");
  }
  function palClose(restore = true) {
    pal.hidden = true;
    if (restore) palReturn?.focus?.();
  }
  function palRun(i) {
    const c = palItems[i];
    if (!c) return;
    palClose(false);
    Promise.resolve().then(c.run).catch(fail);
  }
  UI.openPalette = (query = "") => {
    closeMenu(false);
    palReturn = document.activeElement;
    pal.hidden = false;
    palInput.value = query;
    palIndex = 0;
    palRender();
    palInput.focus();
    rhyper("switch_list").then((t) => { switchCache = JSON.parse(t).switches.map((x) => x.switch); if (!pal.hidden) palRender(); }).catch(() => {});
  };
  palInput.addEventListener("input", () => { palIndex = 0; palRender(); });
  palInput.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") palIndex = (palIndex + 1) % Math.max(1, palItems.length);
    else if (e.key === "ArrowUp") palIndex = (palIndex - 1 + palItems.length) % Math.max(1, palItems.length);
    else if (e.key === "Home" && e.ctrlKey) palIndex = 0;
    else if (e.key === "End" && e.ctrlKey) palIndex = palItems.length - 1;
    else if (e.key === "Enter") return palRun(palIndex);
    else if (e.key === "Escape") { e.stopPropagation(); return palClose(); }
    else if (e.key === "Tab") { e.preventDefault(); return; } // focus stays in the dialog
    else return;
    e.preventDefault();
    palMark();
  });
  pal.addEventListener("mousedown", (e) => { if (e.target === pal) palClose(); });
  document.addEventListener("keydown", (e) => {
    // Ctrl+K inside a terminal or the VM console belongs to the guest
    if (e.ctrlKey && !e.altKey && e.key.toLowerCase() === "k" && !e.target.closest?.("#term, #vnc") && !document.querySelector("dialog[open]")) {
      e.preventDefault();
      pal.hidden ? UI.openPalette() : palClose();
    }
  }, true);

  render();
})();

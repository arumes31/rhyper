// Dashboard, Storage, Console wall and the Network map (Virtual switches > Network map).
// Classic script after app.js: it shares app.js's globals (VIEWS, rhyper, render, openConsole, consoles, ...)
// and registers each view as a VIEWS entry with a `panel` that app.js's render() draws into #view-root.
(() => {
  const RU = (window.rhyperUI = window.rhyperUI || {});
  const GB = 1073741824;
  const fmtB = (b) => (b == null ? "?" : b >= GB ? `${(b / GB).toFixed(b >= 100 * GB ? 0 : 1)} GB` : `${Math.round(b / 1048576)} MB`);
  const h = (tag, props = {}, kids = []) => el(tag, props, kids); // app.js el(): text via textContent, never HTML
  const vmList = () => rhyper("vm_list").then(JSON.parse);

  // ---- recent tasks: every ribbon/menu action and every action started here ----
  const tasks = [];
  const logTask = (text, p) => {
    const t = { text, state: "running", at: Date.now() };
    tasks.unshift(t);
    tasks.length = Math.min(tasks.length, 20);
    return Promise.resolve(p).then((v) => { t.state = "done"; return v; }, (e) => { t.state = "failed"; t.error = String(e); throw e; });
  };
  const runOrig = run;
  run = (act) => { const r = current(); return logTask(`${act[0].toUpperCase() + act.slice(1)} ${r?.name ?? ""}`.trim(), runOrig(act)); };

  // ---- host CPU sampler: one timer while the app is open; the first sample is a since-boot average ----
  const cpu = []; // { t, v }
  let health = null, first = true;
  async function sample() {
    try {
      health = JSON.parse(await rhyper("host_health"));
      if (!first) cpu.push({ t: Date.now(), v: health.cpu_percent });
      first = false;
      while (cpu.length && cpu[0].t < Date.now() - 3600e3) cpu.shift();
    } catch { /* daemon not up yet */ }
  }
  sample();
  setInterval(sample, 10000);

  // ---- Dashboard ----
  let dash = null;
  VIEWS.dashboard = {
    icon: "host",
    tree: [{ label: "This computer", icon: "host", filter: null }],
    columns: [],
    async load() {
      const [vms, settings, wsl, nl, stor] = await Promise.all([
        vmList(), rhyper("host_settings").then(JSON.parse).catch(() => ({})), rhyper("wsl_list").then(JSON.parse).catch(() => []),
        rhyper("node_list").then(JSON.parse).catch(() => []), rhyper("host_storage").then(JSON.parse).catch(() => ({ locations: [] })),
      ]);
      if (!health) await sample();
      dash = { vms, settings, wsl, nodes: nl, stor };
      return vms.map(({ vm }) => ({ id: vm.name, name: vm.name }));
    },
    panel: (root) => dash && drawDash(root),
    enabled: () => false,
    status: () => "Dashboard",
  };

  function tile(title, cls, kids) { return h("section", { className: "tile " + cls, ariaLabel: title }, [h("h3", { className: "tt", textContent: title }), ...kids]); }
  const big = (v, sub) => [h("span", { className: "big", textContent: v }), h("span", { className: "sub", textContent: sub })];
  function drawDash(root) {
    const { vms, wsl, nodes: nl, stor } = dash;
    const running = vms.filter((v) => v.running);
    const total = health?.memory_total_bytes, committed = running.reduce((s, v) => s + v.vm.memory_mb * 1048576, 0);
    const free = stor.locations.filter((l) => l.free_bytes != null).sort((a, b) => a.free_bytes - b.free_bytes)[0];
    const alerts = [
      health?.warning, health && !health.whp_available && "Windows Hypervisor Platform is not available",
      health && !health.openvmm_exists && "OpenVMM binary not found",
      total && committed > total * 0.9 && `Memory ${Math.round((committed / total) * 100)}% committed`,
      ...stor.locations.filter((l) => l.total_bytes && l.free_bytes < l.total_bytes * 0.1).map((l) => `${l.path}: ${fmtB(l.free_bytes)} free`),
      ...nl.filter((n) => !n.online).map((n) => `Node ${n.name} is offline`),
    ].filter(Boolean);
    const last = cpu.at(-1)?.v ?? health?.cpu_percent;
    // CPU chart: one bar per minute of the last hour (average of that minute's samples)
    const now = Date.now(), bars = [];
    for (let m = 59; m >= 0; m--) {
      const s = cpu.filter((x) => x.t > now - (m + 1) * 60e3 && x.t <= now - m * 60e3);
      bars.push(s.length ? s.reduce((a, x) => a + x.v, 0) / s.length : null);
    }
    const chart = h("div", { className: "chart", role: "img", ariaLabel: `Host CPU per minute, last hour; now ${last ?? "?"}%` },
      bars.map((v, i) => { const b = h("i", { title: v == null ? "no sample" : `${60 - i} min ago: ${v.toFixed(1)}%` }); b.style.height = `${Math.max(v ?? 0, v == null ? 0 : 1)}%`; if (v == null) b.className = "none"; return b; }));
    const top = [...running].sort((a, b) => (b.memory_bytes ?? 0) - (a.memory_bytes ?? 0)).slice(0, 5);
    const topMax = Math.max(1, ...top.map((v) => v.memory_bytes ?? 0));
    const docker = wsl.find((d) => d.name === "docker-desktop");
    const distros = wsl.filter((d) => !d.name.startsWith("docker-desktop"));
    root.replaceChildren(h("div", { className: "dash" }, [
      tile("MACHINES", "", big(String(vms.length + wsl.length), `${vms.length} rhyper · ${wsl.length} WSL`)),
      tile("RUNNING", "", big(String(running.length), `of ${vms.length} rhyper VMs`)),
      tile("HOST CPU", "", big(last == null ? "…" : `${Math.round(last)}%`, "busy, whole host")),
      tile("MEMORY", "", big(fmtB(committed), `committed of ${fmtB(total)}${total ? ` · ${fmtB(total - health.memory_avail_bytes)} in use` : ""}`)),
      tile("CPU, LAST HOUR", "w2 h2", [chart, h("span", { className: "sub", textContent: cpu.length ? `${cpu.length} sample${cpu.length === 1 ? "" : "s"} (every 10 s) while rhyper is open` : "Sampling every 10 s…" })]),
      tile("ALERTS", alerts.length ? "warn" : "", alerts.length ? alerts.map((a) => h("div", { className: "line", textContent: `⚠ ${a}` })) : [h("div", { className: "line ok", textContent: "No alerts" })]),
      tile("WSL / DOCKER", "", [
        ...distros.slice(0, 4).map((d) => h("div", { className: "line" }, [h("span", { className: "dot" + (d.running ? " on" : "") }), `${d.name} · ${d.running ? "running" : "stopped"}`])),
        h("div", { className: "line" }, [h("span", { className: "dot" + (docker?.running ? " on" : "") }), `Docker Desktop · ${docker ? (docker.running ? "running" : "stopped") : "not installed"}`]),
      ]),
      tile("TOP CONSUMERS (MEMORY)", "w2", top.length ? top.map((v) => h("div", { className: "line row" }, [
        h("span", { className: "nm", textContent: v.vm.name }), meter((v.memory_bytes ?? 0) / topMax), h("span", { className: "val", textContent: fmtB(v.memory_bytes) })]))
        : [h("div", { className: "line sub", textContent: "No VM is running" })]),
      tile("RECENT TASKS", "w2", tasks.length ? tasks.slice(0, 5).map((t) => h("div", { className: "line " + t.state, title: t.error ?? "", textContent: `${t.text} · ${t.state}` }))
        : [h("div", { className: "line sub", textContent: "Nothing yet in this session" })]),
      tile("STORAGE", "", free ? big(fmtB(free.free_bytes), `free on ${free.path.slice(0, 3)} (${free.location})`) : big("?", "no location")),
      tile("NODES", "", [h("div", { className: "line", textContent: `This computer · rhyperd ${health?.version ?? "?"}` }),
        ...nl.map((n) => h("div", { className: "line" }, [h("span", { className: "dot" + (n.online ? " on" : "") }), `${n.name} · ${n.online ? "online" : "offline"}`]))]),
    ]));
  }
  function meter(f, danger) {
    const m = h("span", { className: "meter" + (danger ? " danger" : "") }, [h("span")]);
    m.firstChild.style.width = `${Math.min(100, Math.max(0, f * 100)).toFixed(1)}%`;
    return m;
  }

  // ---- Storage ----
  const stor = { rows: [], locs: [], t: 0, sel: null, busy: false, msg: "" };
  const base = (p) => p.split(/[\\/]/).pop();
  VIEWS.storage = {
    icon: "disk",
    tree: [{ label: "Disks", icon: "disk", filter: null }, { label: "Orphans", icon: "disk", filter: (r) => r.orphan, indent: true }],
    columns: [],
    async load() {
      if (Date.now() - stor.t < 60000) return stor.rows; // disk_info runs qemu-img per disk: rescan on open, Rescan or after a minute
      const [vms, orphans, st] = await Promise.all([vmList(), rhyper("disk_orphans").then(JSON.parse).catch(() => []), rhyper("host_storage").then(JSON.parse)]);
      const disks = new Map();
      for (const { vm, running } of vms) {
        for (const p of [vm.disk, ...(vm.drives || []).filter((d) => !d.dvd).map((d) => d.path)].filter(Boolean)) {
          const d = disks.get(p) || { path: p, users: [], running: false };
          d.users.push(vm.name); d.running ||= running;
          disks.set(p, d);
        }
      }
      for (const p of orphans) disks.set(p, { path: p, users: [], orphan: true });
      const info = (p) => rhyper("disk_info", { path: p }).then(JSON.parse).catch((e) => ({ error: String(e) }));
      stor.rows = await Promise.all([...disks.values()].map(async (d) => {
        const i = await info(d.path);
        const chain = [];
        for (let c = i, n = 0; c?.["backing-filename"] && n < 8; n++) { const p = c["full-backing-filename"] || c["backing-filename"]; c = await info(p); chain.push({ path: p, ...c }); }
        return { ...d, id: d.path, name: base(d.path), info: i, chain };
      }));
      stor.locs = st.locations;
      stor.t = Date.now();
      return stor.rows;
    },
    panel: drawStorage,
    enabled: () => false,
    status: (rows) => `${rows.length} disks, ${rows.filter((r) => r.orphan).length} orphans`,
  };
  const fmtName = (i) => i.error ? "unreadable" : i["backing-filename"] ? `Differencing (${i.format})` : { vpc: "VHD", vhdx: "VHDX", qcow2: "QCOW2", raw: "Raw", vmdk: "VMDK", vdi: "VDI", parallels: "Parallels" }[i.format] || i.format;
  function drawStorage(root, rows) {
    const list = rows.filter((r) => !currentNode()?.filter || currentNode().filter(r));
    const sel = rows.find((r) => r.id === stor.sel);
    const locs = h("div", { className: "locs" }, stor.locs.map((l) => {
      const used = l.total_bytes ? 1 - l.free_bytes / l.total_bytes : 0;
      return tile(l.location === "home" ? "RHYPER HOME" : l.location.toUpperCase(), "loc", [
        h("span", { className: "path", textContent: l.path, title: l.path }),
        h("span", { className: "big", textContent: l.total_bytes ? `${Math.round(used * 100)}% used` : "?" }), meter(used, used > 0.85),
        h("span", { className: "sub", textContent: `${fmtB(l.free_bytes)} free of ${fmtB(l.total_bytes)}` })]);
    }));
    const head = h("tr", {}, ["DISK", "FORMAT", "SIZE", "ALLOCATED", "USED BY", "STATE"].map((t) => h("th", { textContent: t, scope: "col" })));
    const body = list.map((r) => {
      const i = r.info, size = i["virtual-size"], alloc = i["actual-size"];
      const tr = h("tr", { className: r.id === stor.sel ? "sel" : "", tabIndex: 0, title: r.path }, [
        h("td", { innerHTML: svg("disk") }), h("td", { textContent: fmtName(i) }), h("td", { textContent: fmtB(size) }),
        h("td", {}, [meter(size ? alloc / size : 0), ` ${fmtB(alloc)}`]), h("td", { textContent: r.users.join(", ") }),
        h("td", { className: r.orphan ? "orphan" : "", textContent: r.orphan ? "Orphan" : r.running ? "In use" : "Idle" }),
      ]);
      tr.cells[0].append(r.name);
      tr.dataset.id = r.id;
      tr.onclick = () => { stor.sel = r.id; stor.msg = ""; render(); };
      tr.onkeydown = (e) => { if (e.key === "Enter") tr.onclick(); };
      return tr;
    });
    const table = h("table", { className: "grid disks" }, [h("thead", {}, [head]), h("tbody", {}, body.length ? body : [h("tr", { className: "empty" }, [h("td", { colSpan: 6, textContent: "No disks." })])])]);
    const rescan = h("button", { className: "btn", textContent: "Rescan" });
    rescan.onclick = () => { stor.t = 0; refresh(); };
    const kids = [locs, h("div", { className: "bar" }, [h("h2", { textContent: "Virtual disks" }), rescan]), table];
    if (sel) kids.push(diskDetail(sel));
    root.replaceChildren(h("div", { className: "stor" }, kids));
  }
  function diskDetail(r) {
    const chain = h("div", { className: "chain", role: "list", ariaLabel: "Disk chain, base first" },
      [...r.chain].reverse().concat([{ path: r.path, ...r.info, current: true }]).flatMap((c, i) => [
        ...(i ? [h("span", { className: "arrow", ariaHidden: "true", textContent: "→" })] : []),
        h("div", { className: "link" + (c.current ? " cur" : ""), role: "listitem", title: c.path, textContent: `${base(c.path)}  ${fmtB(c["virtual-size"])}${c.current ? (r.running ? " (running)" : " (current)") : ""}` })]));
    const act = async (label, tool, args) => {
      stor.busy = true; stor.msg = `${label}…`; render();
      try { const t = await logTask(`${label} ${r.name}`, rhyper(tool, args)); stor.msg = typeof t === "string" && t.startsWith("{") ? `${label}: ${summarize(JSON.parse(t))}` : `${label}: ${t}`; }
      catch (e) { stor.msg = `${label} failed: ${e}`; }
      stor.busy = false; stor.t = 0; await refresh();
    };
    const b = (text, fn) => { const x = h("button", { className: "btn", textContent: text, disabled: stor.busy || (r.running && text !== "Check") }); x.onclick = fn; return x; };
    const size = h("input", { type: "number", min: 1, value: Math.ceil((r.info["virtual-size"] ?? 0) / GB) || 1, id: "disk-size" });
    const fmt = h("select", { id: "disk-fmt" }, ["qcow2", "vhdx", "vhd", "vmdk", "vdi", "raw"].map((f) => h("option", { value: f, textContent: f })));
    const ext = { raw: "img" };
    return h("section", { className: "diskdet", ariaLabel: `Disk ${r.name}` }, [
      h("h2", { textContent: `Disk chain: ${r.name}` }), chain,
      h("div", { className: "acts" }, [
        b("Compact", () => act("Compact", "disk_compact", { path: r.path })),
        b("Check", () => act("Check", "disk_check", { path: r.path })),
        h("label", { htmlFor: "disk-size", textContent: "Size (GB)" }), size,
        b("Resize", () => { const gb = +size.value; if (gb > 0 && confirm(`Resize ${r.name} to ${gb} GB?${gb * GB < (r.info["virtual-size"] ?? 0) ? " Shrinking cuts data off the end." : ""}`)) act("Resize", "disk_resize", { path: r.path, size_gb: gb, shrink: gb * GB < (r.info["virtual-size"] ?? 0) }); }),
        h("label", { htmlFor: "disk-fmt", textContent: "Format" }), fmt,
        b("Convert", () => { const dest = r.path.replace(/\.[^.\\/]+$/, "") + `-converted.${ext[fmt.value] || fmt.value}`; if (confirm(`Convert ${r.name} to ${fmt.value} as ${dest}?`)) act("Convert", "disk_convert", { source: r.path, dest, format: fmt.value }); }),
      ]),
      h("p", { className: "msg", role: "status", textContent: stor.msg || (r.running ? "A running VM uses this disk: stop it to compact, resize or convert." : "") }),
    ]);
  }
  const summarize = (o) => Object.entries(o).filter(([, v]) => typeof v !== "object").map(([k, v]) => `${k} ${v}`).join(", ") || "done";

  // ---- Console wall: live view-only noVNC thumbnails; the serial log's tail when a VM has no VNC port ----
  const wall = new Map(); // name -> { el, rfb?, pre?, url? }
  VIEWS.wall = {
    icon: "console",
    tree: [{ label: "Running machines", icon: "vm", filter: null }],
    columns: [],
    async load() {
      const l = (await vmList()).filter((v) => v.running);
      await Promise.all(l.filter((v) => v.vm.vnc_port == null).map((v) =>
        rhyper("vm_serial", { name: v.vm.name, lines: 14 }).then((t) => { v.serial = t; }).catch((e) => { v.serial = String(e); })));
      return l.map((v) => ({ id: vmId(v.vm.name), name: v.vm.name, vnc: v.vm.vnc_port != null, serial: v.serial, mem: v.memory_bytes, paused: v.paused }));
    },
    panel: drawWall,
    enabled: () => false,
    status: (rows) => `${rows.length} running machines · ${rows.filter((r) => r.vnc).length} with a display`,
  };
  function stopTile(name) { const t = wall.get(name); t?.rfb?.disconnect(); wall.delete(name); t?.el.remove(); }
  function drawWall(root, rows) {
    let grid = root.querySelector(".wall");
    if (!grid) {
      root.replaceChildren(h("div", { className: "wallhead" }, [h("h2", { textContent: "Console wall" }), h("span", { className: "sub", textContent: "Live, view-only. Click a machine to open its console." })]),
        grid = h("div", { className: "wall", role: "list" }));
    }
    for (const name of [...wall.keys()]) if (!rows.some((r) => r.name === name && (r.vnc === !!wall.get(name).vnc))) stopTile(name);
    for (const r of rows) {
      let t = wall.get(r.name);
      const docked = consoles.has(r.id);
      if (t && t.docked !== docked) { stopTile(r.name); t = null; }
      if (!t) {
        t = { vnc: r.vnc, docked };
        const screen = h("div", { className: "scr" });
        t.el = h("button", { className: "wtile", role: "listitem", ariaLabel: `${r.name}: open console` }, [
          h("div", { className: "wh" }, [h("span", { className: "dot on" }), h("b", { textContent: r.name }), h("span", { className: "mem" })]), screen]);
        t.el.dataset.name = r.name;
        t.el.onclick = () => (r.vnc ? openConsole({ id: r.id, name: r.name }) : (switchView("machines"), select(r.id), runOrig("logs")));
        if (docked) screen.append(h("p", { className: "note", textContent: "Open in the console dock" }));
        else if (r.vnc) {
          // a guest reboot drops the VNC connection: reconnect while the tile is on the wall
          const connect = (first) => invoke("vnc_open", { name: r.name }).then((url) => {
            if (wall.get(r.name) !== t) return;
            screen.querySelector(".note")?.remove();
            t.rfb = new RFB(screen, url);
            Object.assign(t.rfb, { viewOnly: true, scaleViewport: true, focusOnClick: false });
            t.rfb.addEventListener("disconnect", () => { if (wall.get(r.name) === t) setTimeout(connect, 2000); });
          }).catch((e) => {
            if (wall.get(r.name) !== t) return;
            if (first) screen.append(h("p", { className: "note", textContent: String(e) }));
            else setTimeout(connect, 2000);
          });
          connect(true);
        }
        else screen.append(t.pre = h("pre", { className: "serial" }));
        wall.set(r.name, t);
      }
      if (t.pre) t.pre.textContent = r.serial?.trim() ? r.serial : "No serial output yet.";
      t.el.querySelector(".mem").textContent = r.paused ? "Paused" : r.mem ? fmtB(r.mem) : "";
      grid.append(t.el); // keeps name order; moving a node keeps its canvas and connection
    }
    if (!rows.length) grid.replaceChildren(h("p", { className: "sub", textContent: "No machine is running." }));
    else grid.querySelector(":scope > p")?.remove();
  }
  RU.consoleOpening = (id) => { const t = [...wall.entries()].find(([n]) => vmId(n) === id); if (t) stopTile(t[0]); };
  RU.consoleClosed = () => { if (view === "wall") refresh(); };

  // leaving a panel view: let go of live connections
  const switchOrig = switchView;
  switchView = (v) => {
    if (view === "wall" && v !== "wall") { for (const n of [...wall.keys()]) stopTile(n); document.querySelector("#view-root .wall")?.remove(); }
    if (v === "storage") stor.t = 0;
    switchOrig(v);
  };

  // ---- Network map (Virtual switches > Network map) ----
  const map = { vms: [], view: { x: 0, y: 0, k: 1 }, key: "", drag: null, sel: "", fitted: false, msg: "" };
  const NAT = "\u0000nat", NONE = "\u0000none";
  const swLoad = VIEWS.switches.load;
  VIEWS.switches.load = async () => {
    const [r, l] = await Promise.all([swLoad(), vmList().catch(() => [])]);
    map.vms = l;
    return r;
  };
  VIEWS.switches.tree.push({ label: "Network map", icon: "net", filter: null, panel: drawMap });

  function layout(switches) {
    const groups = switches.map((s) => ({ key: s.name, label: s.name, kind: s.kind, sub: [s.kind, s.subnet].filter(Boolean).join(" · "), up: s.kind === "nat" ? "Internet (NAT)" : s.kind === "external" ? `${s.adapter || "adapter"} (bridged)` : "" }));
    if (map.vms.some((v) => v.vm.network)) groups.push({ key: NAT, label: "Built-in NAT", kind: "builtin", sub: "user-mode NAT per VM", up: "Internet (NAT)" });
    if (map.vms.some((v) => !v.vm.network && !v.vm.switch)) groups.push({ key: NONE, label: "Not connected", kind: "none", sub: "no network adapter" });
    const nodes = [], links = [];
    groups.forEach((g, i) => {
      const x = 40 + i * 300;
      g.x = x; g.y = 220; g.w = 240; g.h = 54;
      nodes.push({ t: "sw", ...g });
      if (g.up) { nodes.push({ t: "up", key: "up:" + g.key, label: g.up, x: x + 30, y: 60, w: 180, h: 40 }); links.push({ x1: x + 120, y1: 100, x2: x + 120, y2: 220, up: true }); }
      const members = map.vms.filter((v) => (g.key === NAT ? v.vm.network : g.key === NONE ? !v.vm.network && !v.vm.switch : v.vm.switch === g.key));
      members.forEach((v, j) => {
        const n = { t: "vm", key: `${g.key}/${v.vm.name}`, name: v.vm.name, sw: g.key, running: v.running, label: v.vm.name, sub: v.vm.mac || (v.running ? "running" : "stopped"), x: x + 20, y: 330 + j * 62, w: 200, h: 46 };
        nodes.push(n);
        if (g.key !== NONE) links.push({ x1: x + 10, y1: 274, y2: n.y + 23, vm: true, bx: x + 20 });
      });
    });
    return { nodes, links };
  }
  const S = (tag, attrs = {}, kids = []) => { const e = document.createElementNS("http://www.w3.org/2000/svg", tag); for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v); e.append(...kids); return e; };
  function drawNodes(g, { nodes, links }, mini) {
    g.replaceChildren(
      ...links.map((l) => S("path", { class: l.up ? "lk up" : "lk", d: l.vm ? `M${l.x1} ${l.y1}V${l.y2}H${l.bx}` : `M${l.x1} ${l.y1}V${l.y2}` })),
      ...nodes.map((n) => {
        const grp = S("g", { class: `nd ${n.t} ${n.kind || ""}${n.running ? " on" : ""}${n.t === "vm" && map.sel === n.name ? " sel" : ""}`, transform: `translate(${n.x} ${n.y})` }, [
          S("rect", { width: n.w, height: n.h, rx: 6 }),
          ...(mini ? [] : [S("text", { x: 12, y: n.sub ? 20 : 25, class: "l" }, [n.label]), ...(n.sub ? [S("text", { x: 12, y: 37, class: "s" }, [n.sub])] : [])]),
          ...(!mini && n.t === "vm" ? [S("circle", { cx: n.w - 14, cy: 14, r: 4, class: "st" })] : []),
        ]);
        if (!mini) {
          if (n.t === "sw" && n.kind !== "none") grp.dataset.sw = n.key;
          if (n.t === "vm") {
            grp.dataset.vm = n.name;
            grp.setAttribute("tabindex", 0);
            grp.setAttribute("role", "button");
            grp.setAttribute("aria-label", `${n.name}, ${n.running ? "running" : "stopped"}, on ${n.sw === NAT ? "built-in NAT" : n.sw === NONE ? "no network" : n.sw}. Enter selects it for Move.`);
            grp.addEventListener("keydown", (e) => { if (e.key === "Enter") pickVm(n.name); });
          }
          grp.append(S("title", {}, [n.t === "vm" && n.running ? `${n.name}: stop it to move it to another switch` : n.label]));
        }
        return grp;
      }));
  }
  function pickVm(name) { map.sel = name; map.key = ""; render(); document.getElementById("map-move")?.focus(); }
  function applyView(root) {
    const { x, y, k } = map.view, svgEl = root.querySelector(".mapsvg"), mini = root.querySelector(".minimap svg");
    root.querySelector(".world").setAttribute("transform", `translate(${x} ${y}) scale(${k})`);
    const r = svgEl.getBoundingClientRect(), b = map.bounds;
    const v = { x: -x / k, y: -y / k, w: r.width / k, h: r.height / k };
    const ux = Math.min(b.x, v.x), uy = Math.min(b.y, v.y); // content and viewport together, so the frame is always whole
    map.mini = { x: ux, y: uy, w: Math.max(b.x + b.w, v.x + v.w) - ux, h: Math.max(b.y + b.h, v.y + v.h) - uy };
    mini.setAttribute("viewBox", `${map.mini.x} ${map.mini.y} ${map.mini.w} ${map.mini.h}`);
    const vp = mini.querySelector(".vp");
    vp.setAttribute("x", v.x); vp.setAttribute("y", v.y); vp.setAttribute("width", v.w); vp.setAttribute("height", v.h);
    root.querySelector(".zoomlbl").textContent = `${Math.round(k * 100)}%`;
  }
  function fit(root) {
    const r = root.querySelector(".mapsvg").getBoundingClientRect(), b = map.bounds;
    if (!r.width) return;
    const k = Math.min(1.4, Math.max(0.2, Math.min(r.width / b.w, r.height / b.h) * 0.92));
    map.view = { k, x: (r.width - b.w * k) / 2 - b.x * k, y: (r.height - b.h * k) / 2 - b.y * k };
    applyView(root);
  }
  async function move(name, target) {
    const v = map.vms.find((x) => x.vm.name === name);
    if (!v) return;
    const from = v.vm.switch || (v.vm.network ? NAT : NONE);
    if (from === target) return;
    const label = (k) => (k === NAT ? "the built-in NAT" : k === NONE ? "no network" : `switch ${k}`);
    if (v.running) { map.msg = `${name} is running: stop it before moving it to ${label(target)}.`; map.key = ""; return render(); }
    if (!confirm(`Move ${name} from ${label(from)} to ${label(target)}?`)) return;
    try {
      await logTask(`Move ${name} to ${label(target)}`, rhyper("vm_configure", { name, ...(target === NAT ? { network: true, switch: "" } : { network: false, switch: target }) }));
      map.msg = `${name} moved to ${label(target)}.`;
    } catch (e) { map.msg = `Move failed: ${e}`; }
    map.key = "";
    await refresh();
  }
  function drawMap(root, rows) {
    const lay = layout(rows);
    const key = JSON.stringify([lay, map.sel, map.msg]);
    if (map.drag || (key === map.key && root.querySelector(".netmap"))) return; // unchanged: keep focus, pan and zoom
    map.key = key;
    const xs = lay.nodes.map((n) => [n.x, n.y, n.x + n.w, n.y + n.h]);
    map.bounds = xs.length ? { x: Math.min(...xs.map((a) => a[0])) - 40, y: Math.min(...xs.map((a) => a[1])) - 40 } : { x: 0, y: 0 };
    map.bounds.w = Math.max(400, Math.max(0, ...xs.map((a) => a[2])) + 40 - map.bounds.x);
    map.bounds.h = Math.max(300, Math.max(0, ...xs.map((a) => a[3])) + 40 - map.bounds.y);
    let wrap = root.querySelector(".netmap");
    if (!wrap) {
      const zoom = (f) => () => { const r = wrap.querySelector(".mapsvg").getBoundingClientRect(); zoomAt(wrap, f, r.width / 2, r.height / 2); };
      const ib = (icon, title, fn, txt) => { const b = h("button", { className: "icon-btn", title, ariaLabel: title }); b.textContent = txt; b.onclick = fn; return b; };
      wrap = h("div", { className: "netmap" }, [
        h("div", { className: "maptools" }, [
          ib("", "Zoom out", zoom(1 / 1.25), "−"), h("span", { className: "zoomlbl" }), ib("", "Zoom in", zoom(1.25), "+"),
          (() => { const b = h("button", { className: "btn", textContent: "Fit" }); b.onclick = () => fit(wrap); return b; })(),
          h("label", { htmlFor: "map-vm", textContent: "Move" }), h("select", { id: "map-vm" }),
          h("label", { htmlFor: "map-sw", textContent: "to" }), h("select", { id: "map-sw" }),
          (() => { const b = h("button", { className: "btn", id: "map-move", textContent: "Move" }); b.onclick = () => move(wrap.querySelector("#map-vm").value, wrap.querySelector("#map-sw").value); return b; })(),
          h("span", { className: "msg", role: "status" }),
        ]),
        S("svg", { class: "mapsvg", role: "group", "aria-label": "Network map: drag a stopped VM onto a switch to move it" }, [S("g", { class: "world" })]),
        h("div", { className: "legend" }, [h("span", { className: "k vm", textContent: "VM link" }), h("span", { className: "k up", textContent: "Uplink (NAT / external)" }),
          h("span", { className: "k on", textContent: "Running" }), h("span", { className: "k off", textContent: "Stopped" }), h("span", { className: "hint", textContent: "Drag a stopped VM onto a switch to move it" })]),
        h("div", { className: "minimap", ariaHidden: "true" }, [S("svg", { preserveAspectRatio: "xMidYMid meet" }, [S("g", { class: "mworld" }), S("rect", { class: "vp" })])]),
      ]);
      root.replaceChildren(wrap);
      wireMap(wrap);
    }
    drawNodes(wrap.querySelector(".world"), lay, false);
    drawNodes(wrap.querySelector(".mworld"), lay, true);
    const vmSel = wrap.querySelector("#map-vm"), swSel = wrap.querySelector("#map-sw");
    vmSel.replaceChildren(...map.vms.map((v) => h("option", { value: v.vm.name, textContent: v.vm.name + (v.running ? " (running)" : "") })));
    if (map.sel) vmSel.value = map.sel;
    vmSel.onchange = () => { map.sel = vmSel.value; map.key = ""; render(); };
    swSel.replaceChildren(...rows.map((s) => h("option", { value: s.name, textContent: s.name })), h("option", { value: NAT, textContent: "Built-in NAT" }));
    wrap.querySelector(".msg").textContent = map.msg;
    if (!map.fitted) { map.fitted = true; requestAnimationFrame(() => fit(wrap)); } else applyView(wrap);
  }
  function zoomAt(wrap, f, cx, cy) {
    const v = map.view, k = Math.min(3, Math.max(0.2, v.k * f));
    map.view = { k, x: cx - ((cx - v.x) * k) / v.k, y: cy - ((cy - v.y) * k) / v.k };
    applyView(wrap);
  }
  function wireMap(wrap) {
    const svgEl = wrap.querySelector(".mapsvg");
    svgEl.addEventListener("wheel", (e) => { e.preventDefault(); const r = svgEl.getBoundingClientRect(); zoomAt(wrap, e.deltaY < 0 ? 1.15 : 1 / 1.15, e.clientX - r.left, e.clientY - r.top); }, { passive: false });
    svgEl.addEventListener("pointerdown", (e) => {
      const vmG = e.target.closest("[data-vm]");
      svgEl.setPointerCapture(e.pointerId);
      map.drag = { x: e.clientX, y: e.clientY, vx: map.view.x, vy: map.view.y, vm: vmG?.dataset.vm, g: vmG, moved: false };
    });
    svgEl.addEventListener("pointermove", (e) => {
      const d = map.drag;
      if (!d) return;
      const dx = e.clientX - d.x, dy = e.clientY - d.y;
      if (Math.abs(dx) + Math.abs(dy) > 4) d.moved = true;
      if (d.vm) {
        d.g.style.transform = `translate(${dx / map.view.k}px, ${dy / map.view.k}px)`;
        d.g.classList.add("dragging");
        wrap.querySelectorAll("[data-sw]").forEach((s) => s.classList.toggle("drop", s === hitSwitch(e)));
      } else { map.view.x = d.vx + dx; map.view.y = d.vy + dy; applyView(wrap); }
    });
    const end = (e) => {
      const d = map.drag;
      if (!d) return;
      map.drag = null;
      wrap.querySelectorAll(".drop").forEach((s) => s.classList.remove("drop"));
      if (d.g) { d.g.style.transform = ""; d.g.classList.remove("dragging"); }
      if (d.vm && !d.moved) return pickVm(d.vm);
      const sw = d.vm && e.type === "pointerup" && hitSwitch(e);
      if (sw) move(d.vm, sw.dataset.sw); else if (d.vm) { map.key = ""; render(); }
    };
    svgEl.addEventListener("pointerup", end);
    svgEl.addEventListener("pointercancel", end);
    const mini = wrap.querySelector(".minimap svg");
    mini.addEventListener("pointerdown", (e) => { // click the minimap to center the view there
      const r = mini.getBoundingClientRect(), b = map.mini, s = Math.min(r.width / b.w, r.height / b.h);
      const wx = b.x + (e.clientX - r.left - (r.width - b.w * s) / 2) / s, wy = b.y + (e.clientY - r.top - (r.height - b.h * s) / 2) / s;
      const m = svgEl.getBoundingClientRect();
      map.view.x = m.width / 2 - wx * map.view.k; map.view.y = m.height / 2 - wy * map.view.k;
      applyView(wrap);
    });
  }
  // the switch under the pointer (the dragged node itself is ignored: it has pointer-events off while dragging)
  const hitSwitch = (e) => document.elementsFromPoint(e.clientX, e.clientY).map((x) => x.closest?.("[data-sw]")).find(Boolean) || null;

  RU.addCommands?.([
    { id: "view.dashboard", label: "Open dashboard", run: () => switchView("dashboard") },
    { id: "view.storage", label: "Open storage", run: () => switchView("storage") },
    { id: "view.wall", label: "Open console wall", run: () => switchView("wall") },
    { id: "view.netmap", label: "Open network map", run: () => { switchView("switches"); node = "Network map"; render(); } },
  ]);
  RU.views = { tasks, cpu, map, stor, wall, logTask };
})();

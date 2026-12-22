// App shell: theme/accent/density, title-bar quick access toolbar and search, icon rail, breadcrumbs, health banner,
// status bar with task progress, task panel, notification center, toasts and the first-run tour.
// Runs after app.js and uses its globals ($, el, run, enabled, current, view, rows, select, switchView, currentNode, rhyper).
(() => {
  const UI = (window.rhyperUI = window.rhyperUI || {});
  const store = {
    get: (k, d) => { try { return localStorage.getItem("rhyper." + k) ?? d; } catch { return d; } },
    set: (k, v) => { try { localStorage.setItem("rhyper." + k, v); } catch {} },
  };
  const root = document.documentElement;
  const ACCENTS = { Graphite: "#2F3B4A", Blue: "#0B559E", Teal: "#0F6E66", Purple: "#5B3A9A" };
  const DENSITY = { Compact: "compact", Normal: "", Comfortable: "comfy" };
  const icon = (n) => `<svg aria-hidden="true"><use href="#i-${n}"/></svg>`;
  const btn = (cls, html, props = {}) => { const b = el("button", { type: "button", className: cls, ...props }); b.innerHTML = html; return b; };
  // an icon-only button: tooltip and accessible name
  const iconBtn = (cls, ic, label) => { const b = btn(cls, icon(ic), { title: label }); b.setAttribute("aria-label", label); return b; };

  document.querySelector(".sprite").insertAdjacentHTML("beforeend", `
    <symbol id="i-search" viewBox="0 0 24 24"><circle cx="11" cy="11" r="6.5"/><path d="M16 16l5 5"/></symbol>
    <symbol id="i-bell" viewBox="0 0 24 24"><path d="M6 17V11a6 6 0 0 1 12 0v6l2 2H4zM10 21h4"/></symbol>
    <symbol id="i-star" viewBox="0 0 24 24"><path d="M12 3l2.6 5.6 6 .7-4.5 4.1 1.2 6-5.3-3-5.3 3 1.2-6L3.4 9.3l6-.7z"/></symbol>
    <symbol id="i-sun" viewBox="0 0 24 24"><circle cx="12" cy="12" r="4"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1 7 17M17 7l2.1-2.1"/></symbol>
    <symbol id="i-moon" viewBox="0 0 24 24"><path d="M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z"/></symbol>
    <symbol id="i-dense" viewBox="0 0 24 24"><path d="M4 6h16M4 10h16M4 14h16M4 18h16"/></symbol>
    <symbol id="i-normal" viewBox="0 0 24 24"><path d="M4 6h16M4 12h16M4 18h16"/></symbol>
    <symbol id="i-comfy" viewBox="0 0 24 24"><path d="M4 7h16M4 17h16"/></symbol>
    <symbol id="i-rail" viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="16" rx="1.5"/><path d="M8 4v16M5.5 8h.01M5.5 12h.01M5.5 16h.01"/></symbol>
    <symbol id="i-tasks" viewBox="0 0 24 24"><path d="M9 6h11M9 12h11M9 18h11M4 6l1 1 2-2M4 12l1 1 2-2M4 18l1 1 2-2"/></symbol>
    <symbol id="i-tour" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M9.5 9a2.5 2.5 0 1 1 3.5 2.3c-.6.3-1 .9-1 1.6v.6M12 17h.01"/></symbol>`);

  // ---------- theme, accent, density ----------
  const prefs = { theme: store.get("theme", "light"), accent: store.get("accent", "Graphite"), density: store.get("density", "Normal"),
    rail: store.get("rail", "0") === "1", tasks: store.get("tasks", "0") === "1" };
  if (!ACCENTS[prefs.accent]) prefs.accent = "Graphite";
  if (!(prefs.density in DENSITY)) prefs.density = "Normal";
  function applyPrefs() {
    root.classList.toggle("dark", prefs.theme === "dark");
    root.classList.remove("compact", "comfy");
    if (DENSITY[prefs.density]) root.classList.add(DENSITY[prefs.density]);
    root.style.setProperty("--hd", ACCENTS[prefs.accent]);
    root.classList.toggle("rail-on", prefs.rail);
    root.classList.toggle("tasks-on", prefs.tasks);
    document.querySelectorAll("[data-pref]").forEach((b) => {
      const [k, v] = b.dataset.pref.split(":");
      b.setAttribute("aria-pressed", v === undefined ? !!prefs[k] : prefs[k] === v);
    });
  }
  function setPref(k, v) {
    prefs[k] = v;
    store.set(k, typeof v === "boolean" ? (v ? "1" : "0") : v);
    applyPrefs();
  }
  UI.setTheme = (t) => setPref("theme", t === "dark" ? "dark" : "light");
  UI.setAccent = (a) => ACCENTS[a] && setPref("accent", a);
  UI.setDensity = (d) => d in DENSITY && setPref("density", d);

  const group = (label, buttons) => el("div", { className: "group" }, [el("div", { className: "buttons" }, buttons), el("div", { className: "glabel", textContent: label })]);
  const prefBtn = (pref, ic, text, onclick) => {
    const b = btn("rb toggle", (ic.startsWith("<") ? ic : icon(ic)) + text);
    b.dataset.pref = pref;
    b.onclick = onclick;
    return b;
  };
  $("ribbon-view").append(
    group("Theme", [prefBtn("theme:light", "sun", "Light", () => UI.setTheme("light")), prefBtn("theme:dark", "moon", "Dark", () => UI.setTheme("dark"))]),
    group("Accent", Object.entries(ACCENTS).map(([n, c]) => {
      const b = prefBtn(`accent:${n}`, '<span class="sw"></span>', n, () => UI.setAccent(n));
      b.querySelector(".sw").style.background = c;
      return b;
    })),
    group("Density", Object.keys(DENSITY).map((n) => prefBtn(`density:${n}`, { Compact: "dense", Normal: "normal", Comfortable: "comfy" }[n], n, () => UI.setDensity(n)))),
    group("Shell", [
      prefBtn("rail", "rail", "Nav rail", () => setPref("rail", !prefs.rail)),
      prefBtn("tasks", "tasks", "Task panel", () => setPref("tasks", !prefs.tasks)),
      Object.assign(btn("rb", icon("tour") + "Tour"), { id: "tour-start", onclick: () => startTour() }),
    ]),
  );

  // ---------- title bar: ribbon tabs, quick access toolbar, search ----------
  const bar = document.querySelector(".titlebar");
  bar.querySelector(".logo").after(document.querySelector(".tabs"));
  const qat = el("div", { className: "qat", id: "qat", role: "toolbar" });
  qat.setAttribute("aria-label", "Quick access");
  for (const [act, ic, label] of [["start", "start", "Start"], ["stop", "stop", "Stop"], ["restart", "restart", "Restart"], ["checkpoint", "checkpoint", "Checkpoint"]]) {
    const b = iconBtn("", ic, `${label} selected machine`);
    b.dataset.qat = act;
    b.onclick = () => run(act);
    qat.append(b);
  }
  const favBtn = btn("", icon("star") + "Favorites", { id: "qat-fav" });
  favBtn.setAttribute("aria-haspopup", "menu");
  favBtn.onclick = (e) => { e.stopPropagation(); toggleFavMenu(); };
  qat.append(el("span", { className: "sep" }), favBtn);
  document.querySelector(".tabs").after(qat);

  const gsearch = btn("gsearch", `${icon("search")}<span>Search machines, switches, disks, commands…</span><kbd>Ctrl+K</kbd>`, { id: "gsearch" });
  gsearch.setAttribute("aria-label", "Search and commands (Ctrl+K)");
  bar.classList.add("has-search");
  bar.querySelector(".winctl").before(gsearch);
  UI.search = () => {
    if (typeof UI.openPalette === "function") return UI.openPalette();
    $("search").focus();
    $("search").select();
  };
  gsearch.onclick = UI.search;
  // window listener: a palette bound on document that calls preventDefault wins
  window.addEventListener("keydown", (e) => {
    // not over a dialog (the palette would open behind it), and not in a terminal or VM console (the guest's key)
    if (e.defaultPrevented || !e.ctrlKey || e.altKey || e.key.toLowerCase() !== "k" || document.querySelector("dialog[open]") || e.target.closest?.("#term, #vnc")) return;
    e.preventDefault();
    UI.search();
  });

  // Favorites: starred machines (row ids) in localStorage, a jump list in the QAT
  const favs = () => { try { return JSON.parse(store.get("favorites", "[]")); } catch { return []; } };
  function toggleFavMenu() {
    const old = document.querySelector(".fav-menu");
    if (old) return closeFavMenu();
    const r = view === "machines" ? current() : null;
    const list = favs();
    const m = el("div", { className: "fav-menu", role: "menu" });
    const item = (text, fn) => { const b = el("button", { type: "button", textContent: text }); b.setAttribute("role", "menuitem"); b.onclick = () => { closeFavMenu(); fn(); }; return b; };
    if (r) {
      const on = list.some((f) => f.id === r.id);
      m.append(item(on ? `Remove ${r.name} from favorites` : `Add ${r.name} to favorites`, () => {
        store.set("favorites", JSON.stringify(on ? list.filter((f) => f.id !== r.id) : [...list, { id: r.id, name: r.name }]));
        UI.notify("info", on ? `${r.name} removed from favorites` : `${r.name} added to favorites`);
      }), el("hr"));
    }
    if (!list.length) m.append(el("div", { className: "none", textContent: r ? "No favorites yet." : "No favorites yet. Select a machine to add it." }));
    for (const f of list) m.append(item(f.name, () => { switchView("machines"); select(f.id); }));
    const rc = favBtn.getBoundingClientRect();
    m.style.left = rc.left + "px";
    m.style.top = rc.bottom + 4 + "px";
    document.body.append(m);
    favBtn.setAttribute("aria-expanded", "true");
    m.querySelector("button")?.focus();
  }
  function closeFavMenu() { document.querySelector(".fav-menu")?.remove(); favBtn.setAttribute("aria-expanded", "false"); }
  document.addEventListener("click", (e) => { if (!e.target.closest(".fav-menu")) closeFavMenu(); });
  document.addEventListener("keydown", (e) => { if (e.key === "Escape") { closeFavMenu(); closeNc(); } });

  // ---------- icon rail (built from the section buttons, so views added later appear) ----------
  const SECTION_ICON = { machines: "vm", networks: "net", switches: "switch", docker: "container", host: "host", storage: "disk", databases: "disk", dashboard: "host", wall: "console" };
  const rail = el("nav", { className: "rail", id: "rail" });
  rail.setAttribute("aria-label", "Sections");
  for (const s of document.querySelectorAll(".section[data-view]")) {
    const b = iconBtn("", SECTION_ICON[s.dataset.view] || "vm", s.textContent.trim());
    b.dataset.view = s.dataset.view;
    b.onclick = () => s.click();
    rail.append(b);
  }
  document.querySelector(".body").prepend(rail);

  // ---------- breadcrumbs and health banner above the content ----------
  const crumbs = el("nav", { className: "crumbs", id: "crumbs" });
  crumbs.setAttribute("aria-label", "Breadcrumb");
  const banner = el("div", { className: "banner", id: "banner", hidden: true, role: "status" });
  document.querySelector(".content").prepend(banner, crumbs);

  UI.onRender = () => {
    document.querySelectorAll("[data-qat]").forEach((b) => { b.disabled = !enabled(b.dataset.qat); });
    rail.querySelectorAll("button").forEach((b) => { if (b.dataset.view === view) b.setAttribute("aria-current", "page"); else b.removeAttribute("aria-current"); });
    const parts = ["This computer", document.querySelector(".section.active")?.textContent.trim(), currentNode()?.label, current()?.name].filter(Boolean);
    // consecutive duplicates ("This computer" section > "This computer" node) read once
    const uniq = parts.filter((p, i) => p !== parts[i - 1]);
    crumbs.replaceChildren(...uniq.flatMap((p, i) => [i ? el("span", { className: "sep", textContent: "›" }) : "", i === uniq.length - 1 ? el("b", { textContent: p }) : p]));
  };

  // ---------- status bar: app.js owns #status; tasks, daemon state and the bell sit beside it ----------
  const sb = el("footer", { className: "statusbar", id: "statusbar" });
  const status = $("status");
  status.replaceWith(sb);
  const stTask = el("span", { className: "st-task", id: "st-task", hidden: true });
  const stDaemon = el("span", { className: "st-daemon", id: "st-daemon", textContent: "daemon…" });
  const bell = btn("bell", icon("bell") + '<span class="n" hidden></span>', { id: "bell", title: "Notifications" });
  bell.setAttribute("aria-label", "Notifications");
  bell.setAttribute("aria-expanded", "false");
  sb.append(status, stTask, el("span", { className: "st-right" }, [stDaemon, bell]));

  // ---------- task registry and panel ----------
  const tasks = [];
  let tid = 0;
  const panel = el("section", { className: "tasks", id: "tasks" });
  panel.setAttribute("aria-label", "Tasks");
  document.querySelector(".body").after(panel);
  const pbar = (t) => { const b = el("span", { className: "pbar " + (t.state === "running" ? "indet" : t.state === "done" ? "done" : "failed") }, [el("i")]); b.setAttribute("role", "progressbar"); b.setAttribute("aria-label", t.label); return b; };
  function drawTasks() {
    const running = tasks.filter((t) => t.state === "running");
    const head = el("div", { className: "th" }, ["Tasks", el("span", { textContent: `${running.length} running · ${tasks.length - running.length} finished` })]);
    panel.replaceChildren(head, ...(tasks.length ? tasks.map((t) => {
      const row = el("div", { className: "tr" }, [el("span", { className: "lbl", textContent: t.label, title: t.label }), pbar(t),
        el("span", { className: "state", textContent: { running: "Running…", done: "Done", failed: "Failed", cancelled: "Cancelled" }[t.state], title: t.error || "" })]);
      if (t.state === "running" && t.cancel) row.append(Object.assign(el("button", { type: "button", textContent: "Cancel" }), { onclick: () => cancelTask(t) }));
      return row;
    }) : [el("div", { className: "none", textContent: "No tasks started in this session." })]));
    stTask.hidden = !running.length;
    if (running.length) {
      const t = running[0];
      const more = running.length > 1 ? el("button", { type: "button", textContent: `${running.length - 1} more`, onclick: () => setPref("tasks", true) }) : "";
      stTask.replaceChildren(t.label, pbar(t), more);
    }
  }
  function cancelTask(t) {
    if (t.state !== "running") return;
    t.cancelled = true;
    t.state = "cancelled";
    drawTasks();
    t.cancel();
  }
  // Every action this UI starts goes through here: progress while running, a notification when it ends.
  // opts.cancel: aborts it (only for what can really be aborted); opts.quiet: no success notification.
  UI.task = (label, promise, opts = {}) => {
    const t = { id: ++tid, label, state: "running", cancel: opts.cancel };
    tasks.unshift(t);
    if (tasks.length > 50) tasks.pop();
    drawTasks();
    return Promise.resolve(promise).then((v) => {
      if (t.cancelled) return v;
      t.state = "done";
      drawTasks();
      if (!opts.quiet) UI.notify("success", `${label}: done`);
      return v;
    }, (e) => {
      t.state = t.cancelled ? "cancelled" : "failed";
      t.error = String(e);
      drawTasks();
      if (!t.cancelled) UI.notify("error", `${label} failed: ${e}`);
      throw e;
    });
  };
  UI.tasks = () => tasks.map(({ id, label, state }) => ({ id, label, state }));

  // An action that has not committed yet: resolves true when the window passes, false on Undo
  // (toast button or Cancel in the task panel). Reloading the page drops it uncommitted.
  UI.undoWindow = (label, ms = 5000) => new Promise((resolve) => {
    let finish;
    const p = new Promise((ok, no) => { finish = (commit) => (commit ? ok() : no(new Error("undone"))); });
    const timer = setTimeout(() => finish(true), ms);
    UI.task(`${label} (undo window)`, p, { quiet: true, cancel: () => { clearTimeout(timer); finish(false); } }).then(
      () => { t.remove(); resolve(true); },
      () => { t.remove(); UI.notify("info", `${label}: undone`); resolve(false); });
    const entry = tasks[0];
    const t = toast("warn", `${label} in ${ms / 1000} s`, { label: "Undo", fn: () => cancelTask(entry) }, ms);
    t.dataset.keep = "1";
  });

  // ---------- notifications: center + toasts ----------
  const notes = [];
  let unread = 0;
  const ICON = { success: "✓", error: "✕", warn: "⚠", info: "ℹ" };
  const nc = el("aside", { className: "nc", id: "nc" });
  nc.setAttribute("aria-label", "Notifications");
  const ncList = el("ul");
  const clearAll = el("button", { type: "button", textContent: "Clear all", onclick: () => { notes.length = 0; drawNc(); } });
  nc.append(el("h2", {}, ["Notifications", clearAll]), ncList);
  const toasts = el("div", { className: "toasts", id: "toasts" });
  toasts.setAttribute("aria-live", "polite");
  document.body.append(nc, toasts);
  const ago = (t) => { const s = Math.round((Date.now() - t) / 1000); return s < 60 ? "just now" : s < 3600 ? `${Math.floor(s / 60)} min ago` : `${Math.floor(s / 3600)} h ago`; };
  function drawNc() {
    ncList.replaceChildren(...(notes.length ? notes.map((n) => el("li", { className: "lv-" + n.level }, [
      el("span", { className: "ic", textContent: ICON[n.level] }), el("div", {}, [n.text, el("div", { className: "w", textContent: ago(n.time) })])]))
      : [el("li", { className: "none", textContent: "No notifications." })]));
    const badge = bell.querySelector(".n");
    badge.hidden = !unread;
    badge.textContent = unread;
    bell.title = unread ? `Notifications (${unread} unread)` : "Notifications";
  }
  function toast(level, text, action, ms) {
    const ac = el("div", { className: "ac" });
    const t = el("div", { className: "toast lv-" + level, role: level === "error" ? "alert" : "status" }, [
      el("b", { textContent: { success: "Done", error: "Failed", warn: "Pending", info: "Info" }[level] }), text, ac]);
    if (action) ac.append(el("button", { type: "button", textContent: action.label, onclick: () => { t.remove(); action.fn(); } }));
    ac.append(el("button", { type: "button", className: "dismiss", textContent: "Dismiss", onclick: () => t.remove() }));
    toasts.append(t);
    while (toasts.children.length > 4) {
      const old = [...toasts.children].find((x) => !x.dataset.keep);
      if (!old) break;
      old.remove();
    }
    setTimeout(() => t.remove(), ms ?? (level === "error" ? 10000 : action ? 8000 : 5000));
    return t;
  }
  // level: success | error | warn | info; action: { label, fn } shown on the toast
  UI.notify = (level, text, action) => {
    if (!ICON[level]) level = "info";
    notes.unshift({ level, text: String(text), time: Date.now() });
    if (notes.length > 100) notes.pop();
    if (!nc.classList.contains("open")) unread++;
    drawNc();
    toast(level, String(text), action);
  };
  UI.notifications = () => notes.map((n) => ({ ...n }));
  function closeNc() { nc.classList.remove("open"); bell.setAttribute("aria-expanded", "false"); }
  bell.onclick = (e) => {
    e.stopPropagation();
    if (nc.classList.toggle("open")) { unread = 0; bell.setAttribute("aria-expanded", "true"); drawNc(); clearAll.focus(); } else closeNc();
  };
  document.addEventListener("click", (e) => { if (nc.classList.contains("open") && !e.target.closest(".nc")) closeNc(); });
  setInterval(() => nc.classList.contains("open") && drawNc(), 30000);

  // ---------- health banner: real conditions only ----------
  const DAY = 86400;
  let cpOld = [];   // names of VMs with checkpoints older than 30 days
  let memPct = null;
  function applyHealth(h, err) {
    if (err || !h) {
      stDaemon.textContent = "daemon offline";
      stDaemon.classList.add("off");
      memPct = null;
    } else {
      stDaemon.textContent = "daemon connected";
      stDaemon.classList.remove("off");
      const m = h.memory;
      memPct = m?.commit_limit_mb ? Math.round((m.committed_mb / m.commit_limit_mb) * 100) : null;
    }
    drawBanner();
  }
  UI.onHealth = applyHealth;
  async function checkHealth() {
    if (UI.sampleHealth) return UI.sampleHealth();
    try { applyHealth(JSON.parse(await rhyper("host_health")), null); } catch (e) { applyHealth(null, e); }
  }
  async function checkCheckpoints() {
    if (document.hidden) return;
    try {
      const vms = JSON.parse(await rhyper("vm_list")).filter((x) => x.vm.disk && x.checkpoints > 0);
      const old = Date.now() / 1000 - 30 * DAY;
      const res = await Promise.all(vms.map((x) => rhyper("vm_checkpoint", { name: x.vm.name, op: "list" })
        .then((l) => JSON.parse(l).filter((c) => c.created && c.created < old).length ? x.vm.name : null, () => null)));
      cpOld = res.filter(Boolean);
    } catch { cpOld = []; }
    drawBanner();
  }
  UI.healthText = () => [
    memPct != null && memPct > 85 ? `Host memory ${memPct}% committed.` : "",
    cpOld.length ? `${cpOld.length === 1 ? cpOld[0] + " has" : cpOld.length + " machines have"} checkpoints older than 30 days.` : "",
  ].filter(Boolean);
  function drawBanner() {
    const msgs = UI.healthText();
    const key = msgs.join(" ");
    banner.hidden = !msgs.length || sessionStorage.getItem("rhyper.bannerDismissed") === key;
    if (banner.hidden) return;
    const x = iconBtn("x", "close", "Dismiss");
    x.onclick = () => { sessionStorage.setItem("rhyper.bannerDismissed", key); banner.hidden = true; };
    banner.replaceChildren(el("b", { textContent: "⚠ " + msgs[0] }), msgs.slice(1).join(" "), x);
  }
  UI.checkHealth = () => Promise.all([checkHealth(), checkCheckpoints()]);
  setTimeout(UI.checkHealth, 1500);
  setInterval(checkCheckpoints, 10 * 60000);

  // ---------- guided tour (first run, 5 steps, skippable) ----------
  const STEPS = [
    [".rb[data-act=new]", "Create your first VM", "New VM installs from an ISO or uses an existing VHD, VHDX, VMDK or QCOW2 disk."],
    ["#qat", "Quick access", "Start, stop, restart or checkpoint the selected machine from the title bar, and jump to favorites."],
    ["#gsearch", "Search and commands", "Find machines, switches and disks, or run a command. Shortcut: Ctrl+K."],
    [".pane", "Inventory", "Filter machines by type or node. VIEW switches to an icon rail, a task panel, dark theme and density."],
    ["#statusbar", "Tasks and notifications", "Long tasks show progress here; the bell keeps every success and failure, with Undo where it applies."],
  ];
  let tourEl = null;
  function startTour(i = 0) {
    endTour();
    store.set("tourDone", "1");
    const [sel, title, text] = STEPS[i];
    const target = document.querySelector(sel);
    const rc = target?.offsetParent ? target.getBoundingClientRect() : null;
    const ring = el("div", { className: "tourring" });
    if (rc) Object.assign(ring.style, { left: rc.left - 4 + "px", top: rc.top - 4 + "px", width: rc.width + 8 + "px", height: rc.height + 8 + "px" });
    const next = el("button", { type: "button", className: "next", textContent: i === STEPS.length - 1 ? "Done" : "Next" });
    next.onclick = () => (i === STEPS.length - 1 ? endTour() : startTour(i + 1));
    const skip = el("button", { type: "button", className: "skip", textContent: "Skip tour", onclick: endTour });
    const box = el("div", { className: "tour", id: "tour", role: "dialog" }, [el("h2", { id: "tour-title", textContent: title }), el("p", { textContent: `${text} Step ${i + 1} of ${STEPS.length}.` }), el("div", { className: "row" }, [skip, next])]);
    box.setAttribute("aria-labelledby", "tour-title");
    box.dataset.step = i + 1;
    document.body.append(rc ? ring : "", box);
    const x = rc ? Math.min(Math.max(8, rc.left), innerWidth - 350) : innerWidth / 2 - 170;
    const y = rc ? (rc.bottom + 190 < innerHeight ? rc.bottom + 12 : Math.max(8, rc.top - 190)) : innerHeight / 3;
    Object.assign(box.style, { left: x + "px", top: y + "px" });
    tourEl = [ring, box];
    next.focus();
  }
  function endTour() { tourEl?.forEach((e) => e.remove()); tourEl = null; }
  UI.startTour = startTour;
  document.addEventListener("keydown", (e) => { if (e.key === "Escape" && tourEl) endTour(); });

  applyPrefs();
  drawTasks();
  drawNc();
  UI.onRender();
  if (store.get("tourDone") !== "1") setTimeout(() => startTour(), 800);
})();

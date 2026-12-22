// Databases view: every database server rhyper found in running VMs (this computer and its nodes), per-server
// actions (service, databases, users, backups, query, logs, config, upgrade, access) and the New database and
// Import flows with a target picker (an existing server, a new server on a running VM, or a new VM).
// Classic script after app.js: uses its globals (VIEWS, rhyper, render, refresh, el, nodes, task).
(() => {
  const h = (tag, props = {}, kids = []) => el(tag, props, kids);
  const ENGINES = { postgresql: "PostgreSQL", mariadb: "MariaDB", redis: "Redis", mssql: "SQL Server" };
  const PORTS = { postgresql: 5432, mariadb: 3306, redis: 6379, mssql: 1433 };
  const st = { rows: [], fails: [], t: 0, sel: null, busy: false, out: "", sub: null, rescan: false };
  const at = (r) => (r.node ? { name: r.vm, node: r.node } : { name: r.vm });
  const db = (r, action, args = {}) => rhyper("vm_database", { ...at(r), engine: r.engine, port: r.port, action, ...args });

  async function scan(rescan) {
    const fails = []; // { node, error } per host whose scan was refused: its servers are unknown, not none
    const nl = await rhyper("node_list").then(JSON.parse).catch(() => []);
    nodes = nl;
    const one = (node) => rhyper("vm_databases", node ? { node, rescan } : { rescan }).then(JSON.parse).then((l) => l.map((d) => ({ ...d, node }))).catch((e) => { fails.push({ node, error: String(e) }); return []; });
    const all = (await Promise.all([one(undefined), ...nl.filter((n) => n.online).map((n) => one(n.name))])).flat();
    st.fails = fails;
    return all.map((d) => ({ ...d, id: `${d.node || ""}/${d.vm}/${d.engine}/${d.port}`, name: `${d.vm} ${d.engine}` }));
  }

  VIEWS.databases = {
    icon: "disk",
    tree: () => [{ label: "All database servers", icon: "disk", filter: null }, { label: "This computer", icon: "host", filter: (r) => !r.node, indent: true },
      ...nodes.map((n) => ({ label: `Node ${n.name}`, icon: "host", filter: (r) => r.node === n.name, indent: true }))],
    columns: [],
    async load() {
      if (Date.now() - st.t < 20000 && !st.rescan) return st.rows;
      st.rows = await scan(st.rescan);
      st.rescan = false;
      st.t = Date.now();
      return st.rows;
    },
    panel: draw,
    enabled: () => false,
    status: (rows) => `${rows.length} database servers, ${rows.filter((r) => r.healthy).length} running${st.fails.length ? "; scan failed, list incomplete" : ""}`,
  };

  // ---------- a small form dialog: fields -> values (null when cancelled) ----------
  function ask(title, fields, ok = "OK") {
    return new Promise((resolve) => {
      const dlg = h("dialog", { className: "dbdlg" });
      dlg.setAttribute("aria-label", title);
      const form = h("form", { method: "dialog" });
      const err = h("p", { className: "error", hidden: true });
      const inputs = fields.map((f) => {
        let input;
        if (f.type === "select") {
          input = h("select", { name: f.name }, f.options.map((o) => o.group
            ? h("optgroup", { label: o.group }, o.items.map((i) => h("option", { value: i.value, textContent: i.label })))
            : h("option", { value: o.value ?? o, textContent: o.label ?? o })));
          if (f.value != null) input.value = f.value;
        } else if (f.type === "textarea") input = h("textarea", { name: f.name, rows: 5, value: f.value ?? "" });
        else input = h("input", { name: f.name, type: f.type || "text", value: f.value ?? "", placeholder: f.placeholder || "", required: !!f.required, autocomplete: "off" });
        let l;
        if (f.type === "checkbox") { input.checked = !!f.value; l = h("label", { className: "inline" }, [input, ` ${f.label}`]); } else l = h("label", {}, [`${f.label} `, input]);
        l.dataset.f = f.name;
        if (f.onchange) input.addEventListener("change", () => f.onchange(form));
        return l;
      });
      const cancel = h("button", { type: "button", textContent: "Cancel" });
      const okb = h("button", { type: "submit", className: "primary", textContent: ok });
      form.append(h("h2", { textContent: title }), ...inputs, err, h("div", { className: "buttons-row" }, [cancel, okb]));
      dlg.append(form);
      document.body.append(dlg);
      const done = (v) => { dlg.close(); dlg.remove(); resolve(v); };
      cancel.onclick = () => done(null);
      dlg.addEventListener("cancel", () => done(null));
      form.onsubmit = (e) => {
        e.preventDefault();
        const v = {};
        for (const f of fields) { const i = form.elements[f.name]; if (i) v[f.name] = f.type === "checkbox" ? i.checked : i.value.trim(); }
        const bad = fields.find((f) => f.check && !f.hidden?.(v) && f.check(v[f.name], v));
        if (bad) { err.textContent = bad.check(v[bad.name], v); err.hidden = false; return; }
        done(v);
      };
      for (const f of fields) if (f.onchange) f.onchange(form);
      dlg.showModal();
    });
  }
  const pw = (v) => (!v || /^[\x21-\x7e]{8,128}$/.test(v) && !/['"\\`$]/.test(v) ? "" : "Password: 8-128 characters without spaces, quotes, \\, ` or $");

  // ---------- target picker: an existing server, a new server on a running VM, or a new VM ----------
  async function vmsByNode() {
    const nl = nodes.filter((n) => n.online);
    const lists = await Promise.all([undefined, ...nl.map((n) => n.name)].map((node) =>
      rhyper("vm_list", node ? { node } : {}).then(JSON.parse).then((l) => l.filter((x) => x.running && x.vm.agent).map((x) => ({ vm: x.vm.name, node }))).catch(() => [])));
    return lists.flat();
  }
  async function targetOptions(engine) {
    const servers = st.rows.filter((r) => !engine || r.engine === engine);
    const groups = new Map();
    for (const r of servers) {
      const g = `${r.node ? "Node " + r.node : "This computer"} › ${r.vm}`;
      if (!groups.has(g)) groups.set(g, []);
      groups.get(g).push({ value: "s:" + r.id, label: `${ENGINES[r.engine]} ${r.version} :${r.port}` });
    }
    const vms = await vmsByNode();
    return [
      ...[...groups].map(([group, items]) => ({ group, items })),
      { group: "New server", items: [...vms.map((v) => ({ value: `v:${v.node || ""}/${v.vm}`, label: `Install on ${v.vm}${v.node ? " (" + v.node + ")" : ""}` })), { value: "new", label: "On a new Ubuntu 24.04 VM…" }] },
    ];
  }
  /// Makes sure the target server exists (installing it, or creating a VM first) and returns its row-like target.
  async function resolveTarget(v) {
    if (v.target.startsWith("s:")) {
      const found = st.rows.find((r) => "s:" + r.id === v.target);
      if (!found) throw new Error("Selected server is no longer available");
      return found;
    }
    let vm, node;
    if (v.target === "new") {
      const n = await ask("New VM for the database", [
        { name: "name", label: "VM name", required: true, check: (x) => (/^[A-Za-z0-9_-]{1,64}$/.test(x) ? "" : "1-64 letters, digits, - or _") },
        { name: "image", label: "Ubuntu 24.04 cloud image (.img) on the host", required: true, placeholder: "C:\\images\\noble-server-cloudimg-amd64.img" },
        { name: "memory_mb", label: "Memory (MB)", type: "number", value: v.engine === "mssql" ? 4096 : 2048 },
        { name: "vm_password", label: "Password of the VM's user rhyper", type: "password", required: true, check: pw },
      ], "Create VM");
      if (!n) throw new Error("cancelled");
      const fw = v.host_port ? [`tcp::${v.host_port}-:${v.port || PORTS[v.engine]}`] : [];
      await rhyper("vm_install_linux", { name: n.name, image: n.image, memory_mb: +n.memory_mb, password: n.vm_password, network: true, port_forwards: fw });
      let ready = false;
      for (let i = 0; i < 180; i++) {
        const s = JSON.parse(await rhyper("vm_install_status", { name: n.name }));
        if (String(s.phase).startsWith("ready")) { ready = true; break; }
        if (s.phase === "failed" || s.phase === "stopped") throw new Error(`VM ${n.name}: ${s.phase}`);
        await new Promise((r) => setTimeout(r, 5000));
      }
      if (!ready) throw new Error(`VM ${n.name} did not finish installing within 15 minutes`);
      vm = n.name;
    } else [node, vm] = v.target.slice(2).split("/");
    const r = { vm, node: node || undefined, engine: v.engine, port: v.port ? +v.port : PORTS[v.engine] };
    const args = { user: v.user || undefined, password: v.password, version: v.version || undefined, accept_eula: v.accept_eula, edition: v.edition || undefined, timeout_s: 3600 };
    await db(r, "install", args);
    return r;
  }
  const engineFields = (engine) => [
    { name: "engine", label: "Engine (for a new server)", type: "select", value: engine || "postgresql", options: Object.entries(ENGINES).map(([value, label]) => ({ value, label })),
      onchange: (f) => { const m = f.elements.engine.value === "mssql"; f.querySelector("[data-f=accept_eula]").hidden = !m; f.querySelector("[data-f=edition]").hidden = !m; } },
    { name: "version", label: "Version (empty: the default)", placeholder: "e.g. 17, 11.4, 2025" },
    { name: "edition", label: "SQL Server edition", type: "select", options: [{ value: "developer", label: "Developer (free, development and test only)" }, { value: "express", label: "Express (free, limited)" }] },
    { name: "accept_eula", label: "I accept the Microsoft SQL Server licence terms", type: "checkbox",
      hidden: (all) => all.target?.startsWith("s:") || all.engine !== "mssql",
      check: (x, all) => (!all.target?.startsWith("s:") && all.engine === "mssql" && !x ? "SQL Server needs the licence terms accepted" : "") },
    { name: "port", label: "Port in the VM (empty: default)", type: "number" },
    { name: "host_port", label: "Host port to forward (new VM; existing VMs: Config while stopped)", type: "number" },
  ];
  async function newDatabase(vm) {
    if (!st.t) st.rows = await scan(false).catch(() => []);
    const opts = await targetOptions();
    const v = await ask("New database", [
      { name: "target", label: "Server", type: "select", options: opts, value: vm ? `v:${vm.node || ""}/${vm.name}` : undefined },
      ...engineFields(),
      { name: "database", label: "Database name", required: true, check: (x) => (/^[A-Za-z_][A-Za-z0-9_]{0,62}$/.test(x) ? "" : "Database: letters, digits and _") },
      { name: "user", label: "User (owner; for a new server its admin)" },
      { name: "password", label: "Password", type: "password", check: (x, all) => (!all.target.startsWith("s:") && !x ? "A new server needs a password" : pw(x)) },
    ], "Create");
    if (!v) return;
    if (!v.target.startsWith("s:") && v.engine === "mssql" && !v.accept_eula) { st.out = "SQL Server needs the licence terms accepted."; render(); return; }
    await run(`New database ${v.database}`, async () => {
      const r = await resolveTarget(v);
      const out = [];
      if (v.user && v.password && v.target.startsWith("s:")) out.push(await db(r, "create_user", { user: v.user, password: v.password }));
      out.push(await db(r, "create_database", { database: v.database, user: v.user || undefined }));
      if (v.user && r.engine !== "redis") out.push(await db(r, "grant", { database: v.database, user: v.user, privileges: "all" }));
      return out.join("\n");
    });
  }
  async function importDialog(src, sourceDb) {
    const opts = await targetOptions(src?.engine);
    const v = await ask(src ? `Copy a database from ${src.vm}` : "Import a database", [
      { name: "target", label: "Into server", type: "select", options: opts },
      ...(src ? [{ name: "source_db", label: `Database on ${src.vm}`, required: true, value: sourceDb || "" }] : [...engineFields(), { name: "source", label: "Host file path or http(s) URL", required: true, placeholder: "C:\\dumps\\shop.sql.gz or https://…" }]),
      { name: "database", label: "Target database name", required: true, check: (x) => (/^[A-Za-z_][A-Za-z0-9_]{0,62}$/.test(x) ? "" : "Database: letters, digits and _") },
      { name: "user", label: "Owner user (optional)" },
      { name: "password", label: "Admin password (new server only)", type: "password", check: (x, all) => (!all.target.startsWith("s:") && !x ? "A new server needs a password" : pw(x)) },
      { name: "replace", label: "Replace the database if it exists", type: "checkbox" },
    ], src ? "Copy" : "Import");
    if (!v) return;
    if (v.replace && !confirm(`Replace database ${v.database} if it exists? Its current contents are lost.`)) return;
    if (src) v.engine = src.engine;
    await run(`${src ? "Copy" : "Import"} into ${v.database}`, async () => {
      const r = await resolveTarget({ ...v, user: undefined });
      const common = { database: v.database, user: v.user || undefined, replace: v.replace || undefined, confirm: v.replace || undefined };
      if (src) {
        if (r.node !== src.node) throw new Error("copy works between VMs on the same host; download the backup and import it on the node");
        await db(src, "copy", { database: v.source_db, target_vm: r.vm, target_database: v.database, user: v.user || undefined, replace: v.replace || undefined, confirm: v.replace || undefined });
      } else {
        const s = /^https?:\/\//i.test(v.source) ? { url: v.source } : { host_path: v.source };
        await db(r, "import", { ...common, ...s });
      }
      for (let i = 0; i < 600; i++) {
        await new Promise((res) => setTimeout(res, 3000));
        const j = JSON.parse(await db(r, "import_status"));
        if (j.state === "done") return `${j.format || ""} imported into ${v.database}: ${(j.verify || []).join("; ")}`;
        if (j.state === "failed") throw new Error(j.error || "import failed");
      }
      throw new Error(`import into ${v.database} timed out after 30 minutes`);
    });
  }

  // VM context menu (Machines): Add database… on a running VM with the agent
  (window.rhyperUI = window.rhyperUI || {}).addDatabase = (vm) => newDatabase(vm);

  // ---------- running an action: busy state, output, refresh ----------
  async function run(label, fn) {
    st.busy = true; st.out = `${label}…`; render(true);
    try {
      const t = await task(label, fn());
      st.out = pretty(t);
    } catch (e) { st.out = `${label} failed: ${pretty(String(e))}`; }
    st.busy = false; st.t = 0; await refresh(true);
  }
  function pretty(t) {
    try {
      const j = JSON.parse(t);
      const access = j.access ? j.access.join("\n") + "\n" : "";
      return access + (j.output ?? JSON.stringify(j, null, 2));
    } catch { return String(t); }
  }

  // ---------- the view ----------
  function draw(root, rows) {
    const list = rows.filter((r) => !currentNode()?.filter || currentNode().filter(r));
    const fails = st.fails.filter((f) => !currentNode()?.filter || currentNode().filter(f));
    const sel = rows.find((r) => r.id === st.sel);
    const head = h("tr", {}, ["SERVER", "NODE", "VM", "VERSION", "PORT", "STATE", "SIZE", "HOST FORWARD"].map((t) => h("th", { textContent: t, scope: "col" })));
    const body = list.map((r) => {
      const tr = h("tr", { className: r.id === st.sel ? "sel" : "", tabIndex: 0 }, [
        h("td", { textContent: ENGINES[r.engine] || r.engine }), h("td", { textContent: r.node || "This computer" }), h("td", { textContent: r.vm }),
        h("td", { textContent: r.version }), h("td", { textContent: r.port }), h("td", { className: r.healthy ? "" : "orphan", textContent: r.healthy ? "Running" : r.state || "Stopped" }),
        h("td", { textContent: fmtB(r.size_bytes, "", 1) }), h("td", { textContent: r.host_forward || "" }),
      ]);
      tr.dataset.id = r.id;
      tr.onclick = () => { st.sel = r.id; st.sub = null; st.out = ""; render(); };
      tr.onkeydown = (e) => { if (e.key === "Enter") tr.onclick(); };
      return tr;
    });
    const table = h("table", { className: "grid dbs" }, [h("thead", {}, [head]), h("tbody", {}, body.length ? body : [h("tr", { className: "empty" }, [h("td", { colSpan: 8, textContent: fails.length ? "Unknown: the scan failed." : "No database servers found in running VMs with the guest agent." })])])]);
    const b = (text, fn) => { const x = h("button", { className: "btn", textContent: text, disabled: st.busy }); x.onclick = fn; return x; };
    const bar = h("div", { className: "bar" }, [h("h2", { textContent: "Database servers" }), h("div", { className: "acts" }, [
      b("New database…", () => newDatabase()), b("Import…", () => importDialog()), b("Rescan", () => { st.rescan = true; st.t = 0; refresh(); })])]);
    const kids = [bar, table];
    if (fails.length) kids.splice(1, 0, h("p", { className: "error", textContent: `Scan failed, database servers unknown. ${fails.map((f) => `${f.node ? "Node " + f.node : "This computer"}: ${f.error}`).join("; ")}` }));
    if (sel) kids.push(detail(sel));
    else if (st.out) kids.push(h("pre", { className: "dbout", textContent: st.out }));
    root.replaceChildren(h("div", { className: "stor dbview" }, kids));
  }

  function detail(r) {
    const b = (text, fn) => { const x = h("button", { className: "btn", textContent: text, disabled: st.busy }); x.onclick = fn; return x; };
    const act = (label, action, args) => run(`${label} ${ENGINES[r.engine]} on ${r.vm}`, () => db(r, action, args));
    const show = async (what) => {
      st.busy = true; render(true);
      let sub = null, out = "";
      try { sub = { what, data: JSON.parse(await db(r, what)) }; } catch (e) { out = pretty(String(e)); }
      st.busy = false;
      // another server was picked meanwhile: this list is not its list, and Drop or Restore under it would hit the wrong one
      if (st.sel === r.id) { st.sub = sub; st.out = out; }
      render(true);
    };
    const sub = [];
    if (st.sub?.what === "databases") {
      sub.push(h("table", { className: "grid" }, [h("thead", {}, [h("tr", {}, ["DATABASE", "SIZE", "OWNER", ""].map((t) => h("th", { textContent: t })))]),
        h("tbody", {}, (st.sub.data.databases || []).map((d) => h("tr", {}, [h("td", { textContent: d.name }), h("td", { textContent: fmtB(d.size_bytes, "", 1) }), h("td", { textContent: d.owner }),
          h("td", {}, [b("Backup", () => act("Backup", "backup", { database: d.name })), b("Copy to…", () => importDialog(r, d.name)),
            b("Drop", () => confirm(`Drop database ${d.name} on ${r.vm}? Its data is deleted.`) && act("Drop", "drop_database", { database: d.name, confirm: true }))])])))]));
    }
    if (st.sub?.what === "users") {
      sub.push(h("table", { className: "grid" }, [h("thead", {}, [h("tr", {}, ["USER", "ATTRIBUTES", ""].map((t) => h("th", { textContent: t })))]),
        h("tbody", {}, (st.sub.data.users || []).map((u) => h("tr", {}, [h("td", { textContent: u.name }), h("td", { textContent: u.attributes }),
          h("td", {}, [
            b("Set password…", async () => { const v = await ask(`Password of ${u.name}`, [{ name: "password", label: "New password", type: "password", required: true, check: pw }]); if (v) act("Set password", "set_password", { user: u.name, password: v.password }); }),
            b("Grant…", async () => { const v = await ask(`Grant ${u.name}`, [{ name: "database", label: "Database", required: true }, { name: "privileges", label: "Privileges", type: "select", options: ["read", "write", "all"], value: "all" }]); if (v) act("Grant", "grant", { user: u.name, ...v }); }),
            b("Revoke…", async () => { const v = await ask(`Revoke ${u.name}`, [{ name: "database", label: "Database", required: true }]); if (v) act("Revoke", "revoke", { user: u.name, ...v }); }),
            b("Drop", () => confirm(`Drop user ${u.name}?`) && act("Drop user", "drop_user", { user: u.name, confirm: true }))])])))]));
    }
    if (st.sub?.what === "backups") {
      sub.push(h("table", { className: "grid" }, [h("thead", {}, [h("tr", {}, ["FILE", "SIZE", "TIME", ""].map((t) => h("th", { textContent: t })))]),
        h("tbody", {}, (st.sub.data.backups || []).map((f) => h("tr", {}, [h("td", { textContent: f.file }), h("td", { textContent: fmtB(f.size_bytes, "", 1) }), h("td", { textContent: new Date(f.modified * 1000).toLocaleString() }),
          h("td", {}, [
            b("Restore…", async () => { const v = await ask(`Restore ${f.file}`, [{ name: "database", label: "Into database", required: r.engine !== "redis" }]); if (v && confirm(`Restore ${f.file} into ${v.database || "Redis"}? Current contents are replaced.`)) act("Restore", "restore", { file: f.file, database: v.database || undefined, confirm: true }); }),
            b("Download…", async () => { const v = await ask(`Download ${f.file}`, [{ name: "host_path", label: "Save to (host path)", required: true, value: `C:\\Users\\Public\\${f.file}` }]); if (v) act("Download", "download", { file: f.file, host_path: v.host_path }); })])])))]));
    }
    const query = h("textarea", { className: "dbq", rows: 3, placeholder: r.engine === "redis" ? "Redis commands, one per line (e.g. DBSIZE)" : "SQL, e.g. SELECT 1" });
    query.setAttribute("aria-label", "Query");
    const write = h("input", { type: "checkbox", id: "db-write" });
    return h("section", { className: "diskdet dbdet", ariaLabel: `${ENGINES[r.engine]} on ${r.vm}` }, [
      h("h2", { textContent: `${ENGINES[r.engine]} ${r.version} on ${r.vm}${r.node ? " (node " + r.node + ")" : ""}, port ${r.port}` }),
      h("div", { className: "acts" }, [
        b("Start", () => act("Start", "service", { op: "start" })), b("Stop", () => act("Stop", "service", { op: "stop" })), b("Restart", () => act("Restart", "service", { op: "restart" })),
        b("Health", () => act("Health", "health")), b("Databases", () => show("databases")), b("Users", () => show("users")), b("Backups", () => show("backups")), b("Logs", () => act("Logs", "logs", { lines: 200 })),
        b("New user…", async () => { const v = await ask("New user", [{ name: "user", label: "User", required: true }, { name: "password", label: "Password", type: "password", required: true, check: pw }]); if (v) act("New user", "create_user", v); }),
        b("Config…", async () => {
          const v = await ask("Server configuration", [{ name: "port", label: "Port (empty: unchanged)", type: "number" }, { name: "listen", label: "Listen on", type: "select", options: [{ value: "", label: "unchanged" }, { value: "all", label: "all interfaces" }, { value: "localhost", label: "localhost only" }] }, { name: "memory_mb", label: "Memory hint (MB, empty: unchanged)", type: "number" }]);
          if (v) act("Config", "config", { port: v.port ? +v.port : undefined, listen: v.listen || undefined, memory_mb: v.memory_mb ? +v.memory_mb : undefined });
        }),
        b("Host forward…", async () => {
          const v = await ask("Host port forward (the VM must be stopped)", [{ name: "host_port", label: "Host port", type: "number", required: true }, { name: "forward", label: "Action", type: "select", options: ["add", "remove"] }]);
          if (v) act("Host forward", "config", { host_port: +v.host_port, forward: v.forward });
        }),
        b("Upgrade", () => confirm(`Upgrade ${ENGINES[r.engine]} on ${r.vm} within its major version? The service restarts.`) && act("Upgrade", "upgrade")),
        b("Uninstall", () => confirm(`Uninstall ${ENGINES[r.engine]} from ${r.vm}? The packages are removed; data folders stay.`) && act("Uninstall", "uninstall", { confirm: true })),
        b("Remove rhyper access", () => confirm("Remove the admin access rhyper set up on this server?") && act("Remove access", "access", { op: "revoke" })),
      ]),
      ...sub,
      h("div", { className: "acts" }, [query, h("label", { htmlFor: "db-write" }, [write, " allow writes"]), b("Run", () => act("Query", "query", { sql: query.value, write: write.checked || undefined }))]),
      h("pre", { className: "dbout", role: "status", textContent: st.out }),
    ]);
  }
})();

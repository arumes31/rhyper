// New VM wizard and VM Settings dialog. Uses app.js globals: $, el, rhyper, refresh, nodes, rows, selected,
// currentNode, vmArgs, vmId, openConsole, openCheckpoints.
(() => {
  const UI = (window.rhyperUI = window.rhyperUI || {});
  const FW_OPTS = `<option value="">UEFI (Generation 2)</option><option value="bios">BIOS (Generation 1)</option>`;
  const TPL_OPTS = `<option value="">Default</option><option value="windows">Microsoft Windows</option><option value="uefi-ca">Microsoft UEFI CA</option>`;
  const fld = (label, input, cls = "") => `<label class="rx-fld ${cls}"><span>${label}</span>${input}</label>`;
  const chk = (name, label) => `<label class="rx-chk"><input type="checkbox" name="${name}"> ${label}</label>`;

  document.body.insertAdjacentHTML("beforeend", `
  <dialog id="newvm" class="rx-dlg" aria-labelledby="newvm-title">
    <form id="newvm-form" method="dialog" novalidate>
      <h2 class="rx-dt" id="newvm-title">New virtual machine</h2>
      <div class="rx-db">
        <ol class="rx-steps" id="newvm-steps" aria-label="Steps"></ol>
        <div class="rx-fm">
          <section data-step="Name and location">
            ${fld("Name", `<input name="name" required pattern="[A-Za-z0-9_\\-]{1,64}" title="1-64 letters, digits, - or _" autocomplete="off">`, "full")}
            ${fld("Create on", `<select name="node"></select>`, "full")}
          </section>
          <section data-step="Install media">
            <fieldset class="rx-chips full"><legend>Install from</legend>
              <label><input type="radio" name="boot" value="iso" checked> ISO image</label>
              <label><input type="radio" name="boot" value="disk"> Existing disk</label>
              <label><input type="radio" name="boot" value="kernel"> Linux kernel</label>
              <label><input type="radio" name="boot" value="template"> Template</label>
            </fieldset>
            <div class="rx-grid full" data-boot="iso">
              ${fld("ISO image", `<input name="iso" required placeholder="C:\\path\\installer.iso">`, "full")}
              ${fld("Detected", `<output id="newvm-os">Type or pick an ISO</output>`)}
              ${fld("Recommended", `<output id="newvm-rec">-</output>`)}
              <div class="rx-fld full"><span id="newvm-lib-label">ISO library (recently used)</span><div class="rx-lib" id="newvm-lib" role="group" aria-labelledby="newvm-lib-label"></div></div>
            </div>
            <div class="rx-grid full" data-boot="disk">
              ${fld("Disk", `<input name="disk" required placeholder="C:\\path\\disk.vmdk">`, "full")}
              <p class="rx-hint full">VHD, VHDX, VMDK, QCOW2, VDI, Parallels or raw. Anything but raw or fixed VHD is converted into the VM's folder; the original stays as it is.</p>
            </div>
            <div class="rx-grid full" data-boot="kernel">
              ${fld("Kernel", `<input name="kernel" required placeholder="C:\\path\\vmlinux">`, "full")}
              ${fld("Initrd (optional)", `<input name="initrd" placeholder="C:\\path\\initrd">`, "full")}
              ${fld("Kernel command line (optional)", `<input name="cmdline">`, "full")}
              ${chk("agent", "Install the rhyper guest agent (needs an initrd; lets MCP run commands in the VM)")}
            </div>
            <div class="rx-grid full" data-boot="template">
              ${fld("Source VM (stopped, with a disk)", `<select name="template" required></select>`, "full")}
              <p class="rx-hint full">Its disk is copied into the new VM's folder as a fixed VHD; firmware, processors and memory are taken from it.</p>
            </div>
          </section>
          <section data-step="Firmware">
            <div class="rx-grid full" data-boot="iso disk template">
              ${fld("Firmware", `<select name="firmware">${FW_OPTS}</select>`)}
              ${fld("Secure Boot template", `<select name="secure_boot_template">${TPL_OPTS}</select>`)}
              ${chk("secure_boot", "Secure Boot")}
              ${chk("tpm", "TPM")}
              <p class="rx-hint full" id="newvm-fw-hint">Use UEFI for Secure Boot, TPM and Windows 11; BIOS for older systems. UEFI boot screens show in the console.</p>
            </div>
            <p class="rx-hint full" data-boot="kernel">Linux direct boot starts the kernel without firmware.</p>
          </section>
          <section data-step="CPU and memory">
            ${fld("Processors", `<input name="cpus" type="number" min="1" max="64" value="2" required>`)}
            ${fld("Memory (MB)", `<input name="memory_mb" type="number" min="128" step="128" value="2048" required>`)}
          </section>
          <section data-step="Disk">
            <div class="rx-grid full" data-boot="iso">
              ${fld("New disk size (GB)", `<input name="disk_size_gb" type="number" min="1" max="65536" value="32" required>`)}
              <p class="rx-hint full">A new fixed VHD in the VM's folder; the ISO is attached as a read-only DVD drive.</p>
            </div>
            <p class="rx-hint full" data-boot="disk">The VM boots from the existing disk.</p>
            <p class="rx-hint full" data-boot="template">The VM boots from a copy of the source VM's disk.</p>
            <p class="rx-hint full" data-boot="kernel">Linux direct boot needs no disk; add drives later in Settings.</p>
          </section>
          <section data-step="Network">
            ${chk("network", "Network adapter on NAT (internet access)")}
            ${fld("Virtual switch", `<select name="switch"><option value="">None</option></select>`, "full")}
            <div class="full" data-boot="iso disk template">${chk("vnc", "Graphical console (VNC)")}</div>
          </section>
          <section data-step="Summary">
            <dl class="rx-sum full" id="newvm-sum"></dl>
            ${chk("start", "Start after creation")}
            <div data-boot="iso disk template">${chk("console", "Open the console after start")}</div>
          </section>
        </div>
      </div>
      <p class="error rx-err" id="newvm-error" role="alert" hidden></p>
      <div class="rx-df">
        <button type="button" id="newvm-cancel">Cancel</button>
        <button type="button" id="newvm-back">Back</button>
        <button type="submit" class="primary" id="newvm-next">Next</button>
        <button type="submit" class="primary" id="newvm-create" hidden>Create</button>
      </div>
    </form>
  </dialog>
  <dialog id="vmset" class="rx-dlg" aria-labelledby="vmset-title">
    <form id="vmset-form" method="dialog" novalidate>
      <h2 class="rx-dt" id="vmset-title">Settings</h2>
      <div class="rx-db">
        <nav class="rx-steps rx-tree" id="vmset-tree" aria-label="Settings sections"></nav>
        <div class="rx-fm">
          <section data-sec="firmware" data-title="Firmware">
            <div class="rx-grid full" data-fw>
              ${fld("Firmware", `<select name="firmware">${FW_OPTS}</select>`)}
              ${fld("BIOS boot order", `<input name="boot_order" placeholder="optical,hdd,net,floppy">`)}
            </div>
            <p class="rx-hint full" data-kernel>Linux direct boot: <code id="vmset-kernel"></code></p>
          </section>
          <section data-sec="security" data-title="Security">
            <div class="rx-grid full" data-fw>
              ${chk("secure_boot", "Secure Boot")}
              ${fld("Secure Boot template", `<select name="secure_boot_template">${TPL_OPTS}</select>`)}
              ${chk("tpm", "TPM")}
            </div>
            <p class="rx-hint full" data-kernel>Linux direct boot has no Secure Boot or TPM.</p>
          </section>
          <section data-sec="memory" data-title="Memory">
            ${fld("Memory (MB)", `<input name="memory_mb" type="number" min="128" step="2" required>`)}
            ${fld("Maximum memory (MB)", `<input name="max_memory_mb" type="number" min="0" step="2" placeholder="off">`)}
            <p class="rx-hint full">With a maximum, memory can be raised while the VM runs, up to it (hot-add). The host reserves the whole maximum at start. The guest needs a virtio-mem driver: Linux 5.8 or later, Windows the virtio-win viomem driver. Not with nested virtualization.</p>
          </section>
          <section data-sec="processor" data-title="Processor">
            ${fld("Processors", `<input name="cpus" type="number" min="1" max="64" required>`)}
            ${chk("nested_virt", "Nested virtualization")}
          </section>
          <section data-sec="drives" data-title="SCSI controller">
            <p class="rx-hint full">Boot disk: <code id="vmset-disk"></code></p>
            <ul id="vmset-drives" class="rx-list full"></ul>
            <div class="full"><button type="button" id="vmset-add-drive">Add drive</button></div>
          </section>
          <section data-sec="network" data-title="Network adapter">
            ${chk("network", "Connected to NAT")}
            ${fld("Virtual switch", `<select name="switch"><option value="">None</option></select>`)}
            ${fld("MAC address (empty = dynamic)", `<input name="mac" placeholder="00-15-5D-01-02-03">`)}
            <span class="rx-sub full">Port forwards from this computer into the VM (NAT only)</span>
            <ul id="vmset-fwd" class="rx-list full"></ul>
            <div class="full"><button type="button" id="vmset-add-fwd">Add port forward</button></div>
          </section>
          <section data-sec="console" data-title="Console">
            ${fld("Graphical console VNC port (empty = none)", `<input name="vnc_port" type="number" min="1024" max="65535">`)}
            ${fld("Display resolution", `<select name="display_resolution"><option value="">Default</option>${["1024x768", "1280x720", "1280x1024", "1600x900", "1920x1080"].map((r) => `<option>${r}</option>`).join("")}</select>`)}
            <p class="rx-hint full">UEFI VMs: the guest's Hyper-V video driver is offered only this resolution. The firmware's own screens stay 1024x768.</p>
          </section>
          <section data-sec="name" data-title="Name">
            ${fld("Name", `<input id="vmset-name" readonly>`)}
            <p class="rx-hint full">VMs cannot be renamed yet.</p>
          </section>
          <section data-sec="notes" data-title="Notes">
            ${fld("Notes", `<textarea name="notes" rows="6"></textarea>`, "full")}
          </section>
          <section data-sec="integration" data-title="Integration services">
            <p class="full" id="vmset-agent"></p>
          </section>
          <section data-sec="checkpoints" data-title="Checkpoints">
            <p class="rx-hint full" id="vmset-cp-hint"></p>
            <div class="full"><button type="button" id="vmset-cp">Open checkpoints</button></div>
          </section>
          <section data-sec="auto" data-title="Automatic start and stop">
            ${chk("auto_start", "Start automatically with rhyper")}
            ${fld("Start order", `<input name="start_order" type="number" min="0">`)}
            ${fld("Start delay (seconds)", `<input name="auto_start_delay_s" type="number" min="0" max="3600">`)}
            ${fld("When rhyper stops", `<select name="auto_stop_action"><option value="">Turn off</option><option value="shut_down">Shut down (guest agent)</option></select>`)}
            ${fld("When the guest reboots", `<select name="on_guest_reset"><option value="">Restart it</option><option value="halt">Halt for inspection</option></select>`)}
          </section>
        </div>
      </div>
      <p class="rx-warn" id="vmset-running" hidden>● The VM is running: changes can be applied only after it is stopped.</p>
      <p class="error rx-err" id="vmset-error" role="alert" hidden></p>
      <div class="rx-df">
        <button type="button" id="vmset-revert">Revert</button>
        <button type="button" id="vmset-apply">Apply</button>
        <button type="submit" class="primary" id="vmset-save">OK</button>
        <button type="button" id="vmset-cancel">Cancel</button>
      </div>
    </form>
  </dialog>`);

  const err = (id, e) => { $(id).textContent = e ? String(e) : ""; $(id).hidden = !e; };
  // the fields of a container that are shown and invalid; reportValidity on the first
  const invalid = (box) => [...box.querySelectorAll("input,select,textarea")].find((i) => !i.closest("[hidden]") && !i.checkValidity());

  // ---------- New VM wizard ----------
  const nf = $("newvm-form"), secs = [...nf.querySelectorAll("section[data-step]")];
  let step = 0;
  $("newvm-steps").replaceChildren(...secs.map((s, i) => el("li", {}, [el("button", { type: "button", textContent: `${i + 1}  ${s.dataset.step}`, onclick: () => goTo(i) })])));

  // OS from the ISO file name, and what it needs
  function detectOs(path) {
    const f = path.split(/[\\/]/).pop().toLowerCase();
    if (!f) return null;
    const ver = (re) => (re.exec(f) || [])[1] || "";
    if (/(^|[^a-z])win/.test(f)) {
      const name = /server/.test(f) ? `Windows Server ${ver(/(20\d\d)/)}` : `Windows ${ver(/win(?:dows)?[^0-9]*(1[01])/)}`;
      return { name: `${name.trim()} (Windows)`, cpus: 4, memory_mb: 8192, disk_size_gb: 64, firmware: "", secure_boot: true, secure_boot_template: "windows", tpm: true };
    }
    const distro = ["ubuntu", "debian", "fedora", "alpine", "centos", "rocky", "alma", "opensuse", "arch", "mint", "kali", "nixos"].find((d) => f.includes(d));
    if (distro) {
      const name = `${distro[0].toUpperCase()}${distro.slice(1)}${/server/.test(f) ? " Server" : ""} ${ver(new RegExp(`${distro}[^0-9]*(\\d+(?:\\.\\d+)*)`))}`;
      return { name: `${name.trim()} (Linux)`, cpus: 2, memory_mb: 4096, disk_size_gb: 32, firmware: "", secure_boot: false, secure_boot_template: "", tpm: false };
    }
    return { name: "Unknown operating system", cpus: 2, memory_mb: 2048, disk_size_gb: 32 };
  }
  function onIso() {
    const os = detectOs(nf.iso.value.trim());
    $("newvm-os").textContent = os ? os.name : "Type or pick an ISO";
    $("newvm-rec").textContent = os ? `${os.cpus} CPUs · ${os.memory_mb} MB · ${os.disk_size_gb} GB${os.tpm ? " · UEFI, Secure Boot, TPM" : ""}` : "-";
    renderLib();
    if (!os) return;
    for (const k of ["cpus", "memory_mb", "disk_size_gb", "firmware", "secure_boot_template"]) if (k in os) nf[k].value = os[k];
    for (const k of ["secure_boot", "tpm"]) if (k in os) nf[k].checked = os[k];
    syncFw();
  }
  const LIB = "rhyper.isoLibrary";
  const lib = () => { try { return (JSON.parse(localStorage.getItem(LIB)) || []).filter((x) => typeof x === "string" && x.trim()); } catch { return []; } };
  const remember = (p) => localStorage.setItem(LIB, JSON.stringify([p, ...lib().filter((x) => x !== p)].slice(0, 9)));
  function renderLib() {
    const l = lib(), cur = nf.iso.value.trim();
    $("newvm-lib").replaceChildren(...(l.length ? l.map((p) => el("button", {
      type: "button", className: p === cur ? "on" : "", onclick: () => { nf.iso.value = p; onIso(); },
    }, [el("b", { textContent: detectOs(p)?.name || p }), el("small", { textContent: p })])) : [el("p", { className: "rx-hint", textContent: "ISOs you install from are listed here." })]));
  }
  let templates = [];
  async function loadTemplates() {
    const node = nf.node.value;
    nf.template.replaceChildren(el("option", { value: "", textContent: "Loading…" }));
    try { templates = JSON.parse(await rhyper("vm_list", node ? { node } : {})).filter((x) => !x.running && x.vm.disk).map((x) => x.vm); } catch { templates = []; }
    if (nf.node.value !== node) return;
    nf.template.replaceChildren(el("option", { value: "", textContent: templates.length ? "Choose a VM" : "No stopped VM with a disk" }), ...templates.map((t) => el("option", { value: t.name, textContent: t.name })));
  }
  async function loadSwitches(sel, node, keep) {
    const tok = (sel._swTok = (sel._swTok || 0) + 1);
    let sw = [];
    try { sw = JSON.parse(await rhyper("switch_list", node ? { node } : {})).switches.map((x) => x.switch.name); } catch { /* daemon or node down: None only */ }
    if (sel._swTok !== tok) return;
    if (keep && !sw.includes(keep)) sw.push(keep); // keep a switch that is gone, so saving does not drop it
    const v = sel.value;
    sel.replaceChildren(el("option", { value: "", textContent: "None" }), ...sw.map((n) => el("option", { value: n, textContent: n })));
    sel.value = v;
  }
  function syncFw() {
    const bios = nf.firmware.value === "bios";
    if (bios) { nf.secure_boot.checked = false; nf.tpm.checked = false; }
    for (const k of ["secure_boot", "tpm", "secure_boot_template"]) nf[k].disabled = bios;
  }
  function syncBoot() {
    const mode = nf.boot.value;
    nf.querySelectorAll("[data-boot]").forEach((d) => { d.hidden = !d.dataset.boot.split(" ").includes(mode); });
    nf.network.checked = mode !== "kernel";
    if (mode === "template") loadTemplates();
  }
  function goTo(i) {
    for (let j = step; j < i; j++) if (!validStep(j)) return; // forward only through valid steps
    step = Math.max(0, Math.min(i, secs.length - 1));
    secs.forEach((s, j) => { s.hidden = j !== step; });
    $("newvm-steps").querySelectorAll("li").forEach((li, j) => {
      li.className = j === step ? "on" : j < step ? "done" : "";
      li.firstChild.textContent = `${j < step ? "✓" : j + 1}  ${secs[j].dataset.step}`;
      if (j === step) li.firstChild.setAttribute("aria-current", "step"); else li.firstChild.removeAttribute("aria-current");
    });
    const last = step === secs.length - 1;
    $("newvm-back").disabled = step === 0;
    $("newvm-next").hidden = last;
    $("newvm-create").hidden = !last;
    if (last) renderSummary();
    secs[step].querySelector("input:not([type=radio]):not([disabled]),select")?.focus();
  }
  function validStep(j) {
    const bad = invalid(secs[j]);
    if (!bad) return true;
    step = j; goTo(j);
    bad.reportValidity();
    return false;
  }
  function args() {
    const f = Object.fromEntries(new FormData(nf));
    const a = { name: f.name.trim(), cpus: +f.cpus, memory_mb: +f.memory_mb };
    if (f.node) a.node = f.node;
    if (f.boot === "kernel") {
      a.kernel = f.kernel.trim();
      if (f.initrd.trim()) a.initrd = f.initrd.trim();
      if (f.cmdline.trim()) a.cmdline = f.cmdline.trim();
      if (f.agent) a.agent = true;
    } else {
      if (f.firmware) a.firmware = f.firmware;
      else if (f.secure_boot) Object.assign(a, { secure_boot: true, ...(f.secure_boot_template && { secure_boot_template: f.secure_boot_template }) });
      if (f.tpm && !f.firmware) a.tpm = true;
      if (f.boot === "iso") {
        Object.assign(a, { disk_size_gb: +f.disk_size_gb, drives: [{ path: f.iso.trim(), dvd: true, read_only: true }] });
        if (f.firmware === "bios") a.boot_order = ["optical", "hdd"];
      } else if (f.boot === "disk") a.disk = f.disk.trim();
      else a.template = f.template;
      if (f.vnc) a.vnc_port = 20000 + Math.floor(Math.random() * 10000); // a graphical console, e.g. to follow the installer
    }
    if (f.network) a.network = true;
    if (f.switch) a.switch = f.switch;
    return a;
  }
  function renderSummary() {
    const a = args(), mode = nf.boot.value;
    const media = { iso: a.drives?.[0].path, disk: a.disk, kernel: a.kernel, template: a.template && `copy of ${a.template}` }[mode];
    const items = [["Name", a.name], ["Create on", a.node ? `Node ${a.node}` : "This computer"], ["Install from", `${nf.querySelector(`input[name=boot][value=${mode}]`).parentElement.textContent.trim()}: ${media}`],
      ["Firmware", mode === "kernel" ? "Linux direct boot" : `${a.firmware === "bios" ? "BIOS" : "UEFI"}${a.secure_boot ? ", Secure Boot" : ""}${a.tpm ? ", TPM" : ""}`],
      ["CPU and memory", `${a.cpus} CPUs, ${a.memory_mb} MB`], ["Disk", mode === "iso" ? `new ${a.disk_size_gb} GB fixed VHD` : mode === "kernel" ? "none" : media],
      ["Network", [a.network && "NAT", a.switch && `switch ${a.switch}`].filter(Boolean).join(", ") || "none"], ["Console", a.vnc_port ? "VNC" : "serial only"]];
    $("newvm-sum").replaceChildren(...items.flatMap(([k, v]) => [el("dt", { textContent: k }), el("dd", { textContent: v })]));
  }

  async function openNewVm() {
    nf.reset();
    err("newvm-error");
    const sel = nf.node, cur = typeof currentNode === "function" ? currentNode().nodeName : null;
    sel.replaceChildren(el("option", { value: "", textContent: "This computer" }),
      ...nodes.filter((n) => n.online).map((n) => el("option", { value: n.name, textContent: `Node ${n.name}` })));
    sel.value = cur && nodes.find((n) => n.name === cur)?.online ? cur : "";
    for (const k of ["start", "console", "vnc"]) nf[k].checked = true;
    syncBoot(); syncFw(); onIso();
    step = 0; goTo(0);
    $("newvm").showModal();
    loadSwitches(nf.switch, sel.value);
  }
  nf.addEventListener("change", (e) => {
    const n = e.target.name;
    if (n === "boot") syncBoot();
    if (n === "firmware") syncFw();
    if (n === "iso") onIso();
    if (n === "node") { loadSwitches(nf.switch, nf.node.value); if (nf.boot.value === "template") loadTemplates(); }
    if (n === "template") {
      const t = templates.find((x) => x.name === nf.template.value);
      if (t) {
        nf.cpus.value = t.cpus; nf.memory_mb.value = t.memory_mb;
        nf.firmware.value = t.firmware === "bios" ? "bios" : ""; nf.secure_boot.checked = !!t.secure_boot; nf.tpm.checked = !!t.tpm;
        nf.secure_boot_template.value = t.secure_boot_template || ""; syncFw();
      }
    }
  });
  nf.iso.addEventListener("input", () => { const os = detectOs(nf.iso.value.trim()); $("newvm-os").textContent = os ? os.name : "Type or pick an ISO"; });
  $("newvm-cancel").addEventListener("click", () => $("newvm").close());
  $("newvm-back").addEventListener("click", () => goTo(step - 1));
  nf.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (e.submitter?.id !== "newvm-create" && step < secs.length - 1) return goTo(step + 1);
    for (let j = 0; j < secs.length; j++) if (!validStep(j)) return;
    if (step !== secs.length - 1) goTo(secs.length - 1);
    const a = args(), start = nf.start.checked, cons = nf.console.checked;
    err("newvm-error");
    $("newvm-create").disabled = true;
    try {
      await rhyper("vm_create", a);
    } catch (x) {
      return err("newvm-error", x);
    } finally {
      $("newvm-create").disabled = false;
    }
    // created: a failed start is reported like any other action, the wizard is done
    if (a.drives) remember(a.drives[0].path);
    $("newvm").close();
    selected = vmId(a.name, a.node);
    try {
      if (start) await rhyper("vm_start", vmArgs(a));
      UI.notify?.("success", `Created ${a.name}${start ? " and started it" : ""}`);
    } catch (x) {
      showError(`Created ${a.name}, but it did not start: ${x}`);
    }
    await refresh();
    if (start && cons && a.vnc_port && !a.node) { const r = rows.find((x) => x.id === selected); if (r?.running) openConsole(r); }
  });

  // ---------- Settings (Hyper-V style hardware tree) ----------
  const sf = $("vmset-form"), panels = [...sf.querySelectorAll("section[data-sec]")];
  let setVm = null, orig = null, sec = "firmware";
  const TREE = [["Hardware"], ["firmware", 1], ["security", 1], ["memory", 1], ["processor", 1], ["drives", 1], ["network", 1], ["console", 1],
    ["Management"], ["name", 1], ["notes", 1], ["integration", 1], ["checkpoints", 1], ["auto", 1]];
  const panel = (k) => panels.find((p) => p.dataset.sec === k);

  function driveRow(d = { path: "", dvd: false, read_only: false }) {
    const path = el("input", { type: "text", value: d.path, placeholder: "C:\\path\\disk.vhd or .iso", required: true, ariaLabel: "Drive file" });
    path.dataset.k = "path";
    const dvd = el("input", { type: "checkbox", checked: d.dvd }); dvd.dataset.k = "dvd";
    const ro = el("input", { type: "checkbox", checked: d.read_only }); ro.dataset.k = "read_only";
    const rm = el("button", { type: "button", textContent: "Remove" });
    const li = el("li", {}, [path, el("label", { className: "rx-chk" }, [dvd, " DVD"]), el("label", { className: "rx-chk" }, [ro, " Read-only"]), rm]);
    li.dataset.bus = d.bus || ""; // keep NVMe drives NVMe
    rm.onclick = () => { li.remove(); renderTree(); marks(); };
    dvd.onchange = () => { ro.disabled = dvd.checked; }; // a DVD is always read-only
    dvd.onchange();
    path.addEventListener("change", renderTree);
    return li;
  }
  // Port forward "proto:[host_addr]:host_port-[guest_addr]:guest_port" (OpenVMM's hostfwd) as an editable row
  function fwdRow(text = "tcp::-:") {
    const m = /^(tcp|udp):(.*):(\d*)-(.*):(\d*)$/.exec(text) || [, "tcp", "", "", "", ""];
    const proto = el("select", { ariaLabel: "Protocol" }, ["tcp", "udp"].map((p) => el("option", { value: p, textContent: p.toUpperCase() })));
    proto.value = m[1]; proto.dataset.k = "proto";
    const addr = el("input", { type: "text", value: m[2], placeholder: "any address", ariaLabel: "Host address" }); addr.dataset.k = "addr";
    const host = el("input", { type: "number", min: 1, max: 65535, value: m[3], required: true, placeholder: "2222", ariaLabel: "Host port" }); host.dataset.k = "host";
    const guest = el("input", { type: "number", min: 1, max: 65535, value: m[5], required: true, placeholder: "22", ariaLabel: "Guest port" }); guest.dataset.k = "guest";
    const rm = el("button", { type: "button", textContent: "Remove" });
    const li = el("li", {}, [proto, addr, el("span", { textContent: "port" }), host, el("span", { textContent: "to guest port" }), guest, rm]);
    li.dataset.guestAddr = m[4];
    rm.onclick = () => { li.remove(); marks(); };
    return li;
  }
  const fwdText = (li) => { const v = (k) => li.querySelector(`[data-k=${k}]`).value.trim(); return `${v("proto")}:${v("addr")}:${v("host")}-${li.dataset.guestAddr}:${v("guest")}`; };
  const drvName = (p) => base(p) || "(new drive)";

  // every vm_configure field the form edits, as it would be sent
  function values() {
    const list = (s) => s.split(",").map((x) => x.trim()).filter(Boolean);
    const num = (v) => (v === "" ? null : +v);
    const a = {
      cpus: +sf.cpus.value, memory_mb: +sf.memory_mb.value, max_memory_mb: +sf.max_memory_mb.value || 0, nested_virt: sf.nested_virt.checked, network: sf.network.checked, switch: sf.switch.value,
      auto_start: sf.auto_start.checked, mac: sf.mac.value.trim(), port_forwards: [...$("vmset-fwd").children].map(fwdText), notes: sf.notes.value,
      on_guest_reset: sf.on_guest_reset.value, vnc_port: num(sf.vnc_port.value), display_resolution: sf.display_resolution.value, start_order: +sf.start_order.value || 0,
      auto_start_delay_s: +sf.auto_start_delay_s.value || 0, auto_stop_action: sf.auto_stop_action.value,
      drives: [...$("vmset-drives").children].map((li) => ({
        path: li.querySelector("[data-k=path]").value.trim(), dvd: li.querySelector("[data-k=dvd]").checked, read_only: li.querySelector("[data-k=read_only]").checked,
        ...(li.dataset.bus && { bus: li.dataset.bus }),
      })),
    };
    if (!setVm.cfg.kernel) Object.assign(a, {
      firmware: sf.firmware.value, secure_boot: sf.secure_boot.checked, secure_boot_template: sf.secure_boot_template.value, tpm: sf.tpm.checked, boot_order: list(sf.boot_order.value),
    });
    return a;
  }
  const changed = () => { const v = values(); return Object.keys(v).filter((k) => JSON.stringify(v[k]) !== JSON.stringify(orig[k])); };
  // which keys each section edits, to mark the tree
  const SEC_KEYS = { firmware: ["firmware", "boot_order"], security: ["secure_boot", "secure_boot_template", "tpm"], memory: ["memory_mb", "max_memory_mb"], processor: ["cpus", "nested_virt"],
    drives: ["drives"], network: ["network", "switch", "mac", "port_forwards"], console: ["vnc_port", "display_resolution"], notes: ["notes"], auto: ["auto_start", "start_order", "auto_start_delay_s", "auto_stop_action", "on_guest_reset"] };
  function marks() {
    if (!orig) return;
    const ch = new Set(changed());
    for (const i of sf.querySelectorAll("[name]")) {
      i.closest(".rx-fld,.rx-chk")?.classList.toggle("rx-changed", ch.has(i.name));
    }
    for (const id of ["vmset-drives", "vmset-fwd"]) $(id).classList.toggle("rx-changed", ch.has(id === "vmset-drives" ? "drives" : "port_forwards"));
    $("vmset-tree").querySelectorAll("button[data-sec]").forEach((b) => b.classList.toggle("rx-changed", (SEC_KEYS[b.dataset.sec] || []).some((k) => ch.has(k))));
    $("vmset-revert").disabled = !ch.size;
    $("vmset-save").disabled = setVm.running && !hotAdd(ch);   // OK with no changes just closes
    $("vmset-apply").disabled = !ch.size || $("vmset-save").disabled;
  }
  // a VM that started with a maximum memory changes its memory while it runs, and nothing else
  const hotAdd = (ch) => setVm.cfg.max_memory_mb > 0 && ch.size === 1 && ch.has("memory_mb");
  function renderTree() {
    const drives = [...$("vmset-drives").children];
    const items = TREE.flatMap(([k, lvl]) => {
      if (!lvl) return [el("div", { className: "rx-grp", textContent: k })];
      const b = el("button", { type: "button", textContent: panel(k).dataset.title, className: k === sec ? "on" : "", onclick: () => show(k) });
      b.dataset.sec = k; b.style.paddingLeft = "18px";
      if (k === sec) b.setAttribute("aria-current", "true");
      if (k !== "drives") return [b];
      return [b, ...drives.map((li, i) => {
        const dvd = li.querySelector("[data-k=dvd]").checked;
        const d = el("button", { type: "button", textContent: `${dvd ? "DVD drive" : "Hard drive"}: ${drvName(li.querySelector("[data-k=path]").value)}`, onclick: () => show("drives", i) });
        d.style.paddingLeft = "30px";
        return d;
      })];
    });
    $("vmset-tree").replaceChildren(...items);
    marks();
  }
  function show(k, drive) {
    sec = k;
    panels.forEach((p) => { p.hidden = p.dataset.sec !== k; });
    renderTree();
    const li = drive != null ? $("vmset-drives").children[drive] : null;
    (li?.querySelector("input") || panel(k).querySelector("input:not([readonly]),select,textarea,button"))?.focus();
  }
  function syncSetFw() {
    const bios = sf.firmware.value === "bios";
    if (bios) { sf.secure_boot.checked = false; sf.tpm.checked = false; }
    for (const k of ["secure_boot", "tpm", "secure_boot_template"]) sf[k].disabled = bios;
  }
  function fill() {
    const v = setVm, c = v.cfg;
    sf.reset();
    sf.cpus.value = c.cpus; sf.memory_mb.value = c.memory_mb; sf.max_memory_mb.value = c.max_memory_mb || "";
    for (const k of ["nested_virt", "secure_boot", "tpm", "network", "auto_start"]) sf[k].checked = !!c[k];
    for (const k of ["firmware", "secure_boot_template", "mac", "on_guest_reset", "notes", "auto_stop_action", "display_resolution"]) sf[k].value = c[k] ?? "";
    syncSetFw();
    sf.boot_order.value = (c.boot_order || []).join(",");
    sf.vnc_port.value = c.vnc_port ?? "";
    sf.start_order.value = c.start_order ?? 0; sf.auto_start_delay_s.value = c.auto_start_delay_s ?? 0;
    if (c.on_guest_reset === "reset") sf.on_guest_reset.value = "";
    if (c.auto_stop_action === "turn_off") sf.auto_stop_action.value = "";
    $("vmset-fwd").replaceChildren(...(c.port_forwards || []).map(fwdRow));
    $("vmset-drives").replaceChildren(...(c.drives || []).map(driveRow));
    if (sf.switch.querySelector(`option[value="${CSS.escape(c.switch || "")}"]`) == null) sf.switch.append(el("option", { value: c.switch, textContent: c.switch }));
    sf.switch.value = c.switch ?? "";
    sf.querySelectorAll("[data-fw]").forEach((d) => { d.hidden = !!c.kernel; }); // Linux direct boot has no firmware
    sf.querySelectorAll("[data-kernel]").forEach((d) => { d.hidden = !c.kernel; });
    $("vmset-kernel").textContent = [c.kernel, c.initrd, c.cmdline].filter(Boolean).join("  ");
    $("vmset-disk").textContent = c.disk || "none";
    $("vmset-name").value = v.name;
    $("vmset-agent").textContent = c.agent ? "Guest agent: installed. MCP can run commands, shut down cleanly and read guest information." : "Guest agent: not installed (only Linux VMs created with the agent option have it).";
    $("vmset-cp-hint").textContent = !c.disk ? "Checkpoints need a disk." : v.running ? "Checkpoints save and restore the VM's disk. A running VM pauses while one is taken, and restarts to apply one." : "Checkpoints save and restore the VM's disk.";
    $("vmset-cp").disabled = !c.disk || typeof openCheckpoints !== "function";
    orig = values();
    show(sec);
  }
  async function openSettings(v) {
    setVm = v; orig = null; sec = v.cfg.kernel ? "memory" : "firmware";
    err("vmset-error");
    $("vmset-title").textContent = `Settings: ${v.name}`;
    $("vmset-running").hidden = !v.running;
    $("vmset-running").textContent = `● The VM is running: changes can be applied only after it is stopped${v.cfg.max_memory_mb > 0 ? ", except its memory (up to its maximum)" : ""}.`;
    sf.switch.replaceChildren(el("option", { value: "", textContent: "None" }));
    fill();
    $("vmset").showModal();
    await loadSwitches(sf.switch, v.node, v.cfg.switch || "");
    if (setVm === v) marks();
  }
  async function apply() {
    const bad = invalid(sf);
    if (bad) { show(bad.closest("section").dataset.sec); bad.reportValidity(); return false; }
    const keys = changed();
    if (!keys.length) return true;
    const v = values(), a = { ...vmArgs(setVm) };
    for (const k of keys) a[k] = v[k];
    err("vmset-error");
    $("vmset-save").disabled = $("vmset-apply").disabled = true;
    try {
      const r = JSON.parse(await rhyper("vm_configure", a));
      setVm.cfg = { ...setVm.cfg, ...r };
      fill();
      UI.notify?.("success", `Saved settings of ${setVm.name}`);
      refresh();
      return true;
    } catch (x) {
      err("vmset-error", x);
      return false;
    } finally {
      marks();
    }
  }
  sf.addEventListener("input", marks);
  sf.addEventListener("change", (e) => { if (e.target.dataset.k === "dvd") renderTree(); if (e.target.name === "firmware") syncSetFw(); marks(); });
  $("vmset-add-drive").addEventListener("click", () => { $("vmset-drives").append(driveRow()); renderTree(); });
  $("vmset-add-fwd").addEventListener("click", () => { $("vmset-fwd").append(fwdRow()); marks(); });
  $("vmset-revert").addEventListener("click", () => { err("vmset-error"); fill(); });
  $("vmset-apply").addEventListener("click", apply);
  $("vmset-cancel").addEventListener("click", () => $("vmset").close());
  $("vmset-cp").addEventListener("click", () => { const v = setVm; $("vmset").close(); openCheckpoints(v); });
  sf.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (await apply()) $("vmset").close();
  });

  Object.assign(UI, { openNewVm, openSettings });
  UI.addCommands?.([{ id: "new-vm", label: "New virtual machine…", run: openNewVm }]);
})();

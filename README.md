# rhyper

Local VM manager for Windows that replaces the Hyper-V *role* while keeping the
Windows hypervisor, so WSL2 and Docker Desktop (WSL2 backend) keep working.

## Architecture

- `rhyperd`: Rust Windows service; VMs run on OpenVMM over the Windows Hypervisor
  Platform (WHP). Remote API (TLS 1.3, pinned server certificate plus a bearer token) + MCP server, audit log.
- Docker: Docker Desktop stays on WSL2. rhyper adds Docker host VMs reachable
  through `docker context use rhyper` (Docker Desktop backends cannot be swapped).
- Desktop UI: Tauri, assets hosted locally.

## Install

From an elevated PowerShell in the repo: `scripts\install.ps1`. Run it again after building a new version.
It builds the release installer (`target-int\release\bundle\nsis\rhyper_<version>_x64-setup.exe`) and installs
it silently into `C:\Program Files\rhyper`: a Start menu entry, an Apps & features entry with an uninstaller, and
the Windows service `rhyper` (LocalSystem, delayed automatic start), so rhyperd runs from boot without a login
and starts the VMs marked `auto_start`. The installer contains the app, `rhyperd.exe`, `openvmm.exe`, the guest
agent and the UEFI firmware from your local OpenVMM `.packages` (not in git). Upgrades keep VMs running and never
touch the store (`RHYPER_HOME`) or settings; see `CONTRIBUTING.md`.

Security (details and threat model: [docs/SECURITY.md](docs/SECURITY.md)): the local API listens on 127.0.0.1; its
endpoint file (port and token) lives in `%ProgramData%\rhyper\runtime`, readable only by SYSTEM, Administrators and
the installing user. The client token is sealed with machine-scope DPAPI, so the user's app can read it; the daemon's
own secrets (TLS key, remote token, node list with other nodes' tokens, VM agent keys) are sealed for the daemon's
account only (LocalSystem for the service). `--listen` opens a second, remote port: see below.

## Host migration (done 2026-12-12)

| Feature | State |
|---|---|
| `Microsoft-Hyper-V-All` | disabled (Hyper-V role removed) |
| `VirtualMachinePlatform` | enabled (WSL2) |
| `HypervisorPlatform` | enabled (WHP for rhyper) |

Lost with the Hyper-V role: `NATSwitch` / NetNat `HyperV-NAT` (10.98.98.0/24).
rhyper must provide NAT networking itself. Roll back with
`Enable-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V-All`.

Note: this host is itself a VM; nested virtualization on the outer host is required.

## Roadmap

1. ~~Spike: build OpenVMM, boot Linux on WHP next to WSL.~~ Passed 2026-12-12: OpenVMM
   (commit 962422c) booted Linux 6.18 (2 vCPU, 1 GB) to a shell in ~1.6 s in this
   nested VM, with WSL and Docker Desktop running.
2. `rhyperd`: lifecycle, disks, NAT, gRPC/MCP.
3. Docker host VM template + docker context.
4. Tauri desktop UI.

## What works today

- **Desktop app** (`ui/`, Tauri 2): own title bar (no Windows frame, no console window), ribbon
  with HOME/VIEW tabs, inventory tree, searchable/sortable grid, context menu, status bar.
  - **Machines**: WSL distros with state, version, default; start, stop, restart, set default,
    inline terminal, shut down WSL. Every WSL distro is protected: rhyper never deletes one.
    rhyper VMs (OpenVMM): New VM wizard (name and node, install from an ISO, an existing disk, a Linux kernel
    or a template VM; OS detection from the ISO name with recommended firmware and sizes; recently used ISOs;
    firmware, CPU and memory, disk, network, summary), Hyper-V style Settings (hardware tree, changed fields
    marked, Revert/Apply/OK), start,
    turn off, restart, delete, serial console docked in the app. Graphical console for running local
    VMs with a VNC port: noVNC 1.7.0 (vendored in ui/src/vendor/novnc) over a one-shot WebSocket-to-TCP
    bridge on 127.0.0.1, with Ctrl+Alt+Del, screenshot to PNG (Pictures\rhyper), scale to fit and fullscreen. Actions never interleave.
  - **Docker**: containers grouped by compose stack (tree + grid), CPU and memory, start/stop/restart,
    logs and an interactive shell (`docker exec`) docked inside the app.
  - **Networks**: adapters (state, IPv4, MAC, speed) and NAT networks.
  - **Host**: computer, OS, CPU, memory, hypervisor, WSL and Docker versions.
  - **Clipboard** in logs and terminals: select + Ctrl+C, Ctrl+Shift+C, Ctrl+V / Ctrl+Shift+V
    (bracketed paste), right-click copy/paste, "Copy all"; Ctrl+C without a selection interrupts.
  - **VIEW tab**: toggle inventory pane, status bar, auto refresh.
- **rhyperd** (`rhyperd/`): `rhyperd serve` is the daemon that owns every VM (127.0.0.1, per-user
  token in `%LOCALAPPDATA%\rhyper\daemon.json`). `rhyperd mcp` is the MCP server (stdio) for Claude
  and other clients: `vm_list`, `vm_create`, `vm_start`, `vm_stop`, `vm_delete`, `vm_serial`; it
  relays to the daemon and starts it if needed, so VMs outlive any client. The desktop app uses the
  same daemon. VMs stop when the daemon stops (until rhyperd uses OpenVMM's RPC control).
- **Guest agent** (`agent/`): a static Linux binary and a Windows service from the same crate. It
  listens on the VM's second serial port (OpenVMM `--com2`, on a 127.0.0.1 port; COM1 stays the
  console) and runs only commands signed with the VM's Ed25519 key (`<vm dir>\agent.key`,
  DPAPI-protected; only the public half goes into the guest), with a strictly increasing counter
  against replay. VMs created before per-VM keys keep using the per-user host key
  (`%LOCALAPPDATA%\rhyper\host_key`). MCP `vm_exec` runs a command in the guest (`/bin/sh` on Linux,
  PowerShell or `cmd` on Windows) and returns exit code, stdout and stderr.
  - Linux direct boot: `vm_create` with `agent: true` appends the agent, the public key and a
    `/dev/null` node to the VM's initrd and boots `rdinit=/rhyper/init`, which starts the agent and
    then the distro's own init.
  - Disk-installed Windows and Linux guests: `vm_agent_install` with method `media` attaches an ISO
    (agent, `agent.pub`, `install.ps1` or `install.sh` + `rhyper-agent.service`) as a read-only DVD,
    or with method `ssh` copies and installs it through the VM's port forward to guest port 22. The
    Windows agent runs as the service "rhyper Guest Agent" (`rhyper-agent`, automatic, LocalSystem)
    and reads `C:\ProgramData\rhyper\agent.pub`; the Linux one as `rhyper-agent.service` with
    `/etc/rhyper/agent.pub`. Both key folders are writable by administrators/root only.
  - Windows guests can also run `vm_exec` with `user` and `password` over SSH (OpenSSH Server in the
    guest, reached through a `port_forwards` entry to guest port 22; the password is used for that call
    only, passed to the host's `ssh.exe` through `SSH_ASKPASS`, never stored).
  Build: see `CONTRIBUTING.md`.
- **Linux from cloud images**: `vm_install_linux` copies and resizes a cloud image, seeds cloud-init
  (hostname, user, hashed password or SSH key, static IP or DHCP) and installs the guest agent on first
  boot; `vm_install_status` reports progress. `vm_linux_apps` installs Docker, Portainer server/agent,
  Nginx Proxy Manager, watchtower and common tools through the agent. The `docker_lab` e2e builds a
  three-VM Docker lab with them: see [docs/LINUX-LAB.md](docs/LINUX-LAB.md).
- **Linux from installer ISOs**: `vm_install_linux` with `iso` installs Ubuntu Server/Desktop
  (autoinstall), Debian and Kali (preseed), Alpine (answer file), Fedora and Rocky (kickstart) unattended,
  typing boot keys over VNC where needed, and boots the result from its disk with the agent: see
  [docs/LINUX-ISO.md](docs/LINUX-ISO.md).
- **Windows Server roles**: `vm_windows_role` configures a static network, AD DS (new forest or extra DC),
  domain join, OUs/users/groups, DHCP (scope, authorized in AD), an Enterprise Root CA or any server features
  through the guest agent, idempotently, rebooting and resuming as needed; passwords are per call, never
  stored, and redacted from its output. `scripts/windows_lab.py` builds an eight-VM lab with it (two DCs, DHCP,
  DFS namespace and replication, an IIS farm with shared configuration, the Centralized Certificate Store and
  NLB, AD CS, a Server 2019 member, Windows 11): see [docs/WINDOWS-LAB.md](docs/WINDOWS-LAB.md).
- **Screen control over MCP** (VMs with a `vnc_port`): `vm_screenshot` (PNG image content, downscaled
  to `max_width`, default 1280), `vm_type`, `vm_keys` (combos like `ctrl+alt+del`, `win+r`, `alt+f4`),
  `vm_mouse` (move, click, double, right, drag in screenshot pixels) and `vm_wait_screen` (until the
  screen changes or settles). They connect to OpenVMM's VNC server as a shared client, so the app's
  console stays connected. The mouse is Hyper-V's absolute synthetic mouse: it works in Windows and
  Linux desktops, not in UEFI/BIOS screens or text consoles (OpenVMM has no PS/2 mouse).
- **Disks**: `disk_create`, `disk_convert`, `disk_info` (needs `qemu-img`: `choco install qemu-img`,
  or `RHYPER_QEMU_IMG`). OpenVMM reads raw and fixed VHD; `vm_create` converts any other disk into the
  VM's folder. A Linux direct-boot VM can also get a disk (VMBus SCSI, with `--hv`).
- **Shutdown and checkpoints**: `vm_shutdown` powers the guest off through the agent; rhyperd ends
  OpenVMM when a guest halts. `vm_checkpoint` saves and applies the disk of a stopped VM, and
  renames checkpoints and keeps notes and the creation time with each.
- **Nodes**: `rhyperd serve --listen 0.0.0.0:7443` also accepts other rhyper hosts over TLS (self-signed
  certificate, pinned by SHA-256 fingerprint, plus a remote token; both from MCP `node_info` on that
  host). `node_add`, `node_list`, `node_remove` manage nodes; every `vm_*` tool takes `node` to act on
  one. Remote connections get VM tools only: no node tools, no forwarding, no shutdown; their file paths must be
  inside the node's store, VM and disk folders or the folders in its `remote_roots` host setting (no UNC paths), and
  `ssh_port` must be one of the VM's own port forwards. TLS 1.3 only; failed logins are logged and delayed. In the app:
  Add node / Remove node, a tree entry per node, a NODE column, and New VM "Create on".

### Tests

```powershell
cd rhyperd; cargo test          # MCP end-to-end: create, boot Linux to a shell, VM survives the
                                # MCP client, wrong token rejected, stop, delete; guest agent exec;
                                # a second daemon as TLS node (impostor cert and wrong token refused)
cd agent; cargo test            # (in rust:1-alpine, and with --target x86_64-pc-windows-msvc)
                                # signature, tamper and replay checks; PowerShell/cmd exec, info
cd ui/src-tauri; cargo test     # parsers, UTF-8 terminal stream splitting
```

UI suites (drive the real app): see `ui/tests/README.md`.

## More features (from the backlog)

See `docs/BACKLOG.md` for 500 planned improvements, `docs/MCP.md` for every MCP tool and
`docs/TROUBLESHOOTING.md` for common problems.

- **App shell:** Light Graphite by default; the VIEW tab picks Light or Dark theme, an accent (Graphite, Blue,
  Teal, Purple), a density (Compact, Normal, Comfortable), an icon navigation rail and a task panel, all saved.
  The title bar has the ribbon tabs, a quick access toolbar (Start, Stop, Restart, Checkpoint of the selected
  machine, and starred Favorites) and a search box (Ctrl+K). Breadcrumbs sit above the grid, and a health banner
  warns when host memory is over 85% committed (`host_health` now reports `memory`) or checkpoints are older than
  30 days. Every action shows progress in the status bar and ends in a toast and the notification center (the bell).
  Delete waits 5 s with **Undo**. **Compact disk** runs `disk_compact`. A 5-step tour runs once on first start
  (VIEW > Tour replays it).
- **Disks:** differencing disks (`disk_create` with `parent`, qcow2 only; `disk_merge`). OpenVMM can't
  read the chain, so a VM given a child disk boots from a flattened fixed-VHD copy. In the app:
  **New disk** and **Convert disk**, with **Inspect source**. `disk_compact` (rewrite in place),
  `disk_resize` (grow; shrink only with `shrink: true`; grow the guest partition yourself),
  `disk_check` (`qemu-img check`), `disk_orphans` (disks in the store no VM uses) and
  `disk_create` `allocation: fixed|dynamic`. Compact, resize and merge refuse a disk a running VM
  uses. A drive with `bus: nvme` attaches as an NVMe disk (UEFI and Linux VMs).
- **Switches:** `switch_rename` (the VMs on the switch must be stopped). In the app: a **Virtual
  switches** section with New switch and Delete, and a switch select in VM **Settings**.
- **Switch DHCP:** `nat` and `internal` switches get a DHCP server in `rhyperd` (`.100`-`.199`, gateway
  and DNS at `.1`, a static MAC keeps its address). `vm_list` returns each running VM's IPv4 `ips`, from
  the agent or the leases. Duplicate static MACs and port forwards to busy host ports are refused.
- **VM identity:** `smbios_manufacturer`, `smbios_product`, `smbios_serial` and `smbios_uuid` (a GUID or
  `random`); BIOS VMs take only serial and UUID. `vm_guest_info` returns the guest's OS, kernel,
  hostname, uptime and memory (`mem_total_mb`, `mem_available_mb`) through the agent.
- **Machines view:**
  - **Ctrl+K** opens a command palette. It fuzzy-searches the ribbon actions for the selected VM,
    the views, machines, virtual switches and the VIEW settings. Other modules add entries with
    `window.rhyperUI.addCommands([...])`.
  - **Right-click** a VM, or press **Menu** or **Shift+F10**, for its context menu: Connect console,
    power actions, Checkpoint, **Revert to** (a checkpoint), **Clone** (linked, full copy, or to a
    node), **Move to node**, folder, tags, **Copy IP address**, **Open folder**, Settings and Delete.
  - **Filter chips:** All, Running, Off, Windows, Linux and Has checkpoints. rhyperd has no guest
    OS field, so the OS is guessed from tags, boot mode, the Secure Boot template and the name.
  - VIEW has **Group by** (state, node, tag or folder), with collapsible group headers, and
    **Zebra rows**.
  - The grid adds a **CPU (5 MIN)** sparkline column and a **TAGS** column.
  - The inventory lists nodes with health dots, a folder tree and tags. Drag a VM onto a folder to
    move it there.
  - The details pane shows checkpoints as a timeline.
- **Machines over MCP:**
  - `vm_list` adds `cpu_percent` (the OpenVMM process's CPU time since the last call, per virtual
    processor) and `checkpoints` (a count).
  - Settings take `tags` and `folder`, and `vm_configure` changes both while the VM runs.
  - `vm_clone` copies a stopped VM. A full copy duplicates its writable disks. A linked clone works
    only without writable disks, because OpenVMM can't boot differencing disks.
  - `vm_open_folder` opens the VM's folder in Explorer. It is local only.
  - `vm_guest_info` also returns `ipv4`.
  - Cloning or moving to a node defines the VM there with the same file paths, so it needs shared
    storage.
- **Host memory and paths:** `host_settings` reads and sets `reserve_mb` (RAM kept for the host,
  default 2048), `vm_dir` (folder for new VMs; default `RHYPER_HOME`) and `disk_dir` (folder for
  relative `disk_create` paths), stored in `host_settings.json` in the runtime folder. `vm_start`
  refuses when the VM's memory plus the reserve exceeds the host's free RAM (`force: true` overrides);
  WSL's current use is already out of the free RAM, so `.wslconfig`'s maximum is not counted. With `nested_virt`,
  `vm_start` warns when WHP refuses nested virtualization on this host.
- **Dashboard, Storage, Console wall, Network map:** **Dashboard** shows machines, running VMs,
  host CPU (sampled every 10 s while the app is open, charted for the last hour), memory committed
  vs total, alerts, WSL/Docker state, storage free, top consumers (by memory) and this session's
  recent tasks. **Storage** shows free space per location (`host_storage`: the drives of
  `RHYPER_HOME`, `vm_dir` and `disk_dir`), every VM disk and orphan with format, size and
  allocation, the chain of a differencing disk, and Compact, Check, Resize and Convert.
  **Console wall** shows live, view-only VNC thumbnails of running VMs (the serial log's tail
  without a VNC port); click one to open it in the console dock, which holds one tab per VM.
  **Virtual switches > Network map** draws switches, their VMs and NAT/external uplinks, with pan,
  zoom and a minimap; drag a stopped VM onto a switch (or use Move) to reattach it.
- **Host:** `host_health` (version, uptime, host CPU % and memory, VM counts, WHP, OpenVMM, warning when the Hyper-V role is
  on) and `host_diagnostics` (a support zip with secrets left out or redacted). The daemon logs to
  `daemon.log` in its runtime folder; logs rotate at 10 MB and keep 3 old files. VM events go to the
  Windows Application log under source "rhyper" (registered by the installer). Tokens and keys at rest are protected
  with DPAPI.
- **Unattended Windows:** `vm_install_windows` creates and starts a Windows 11 VM (UEFI, Secure Boot
  with the windows template, TPM, NAT, VNC) that installs from an ISO with a generated
  `autounattend.xml`: GPT layout, edition picked from the ISO's `install.wim`, local admin and
  `users`, optional domain join (needs a reachable domain controller). `C:\rhyper\setup.ps1` then
  enables OpenSSH Server (port 22, optional `ssh_port_forward`), installs winget `apps`, runs
  `tailscale up` with `tailscale_authkey`, runs Windows Update until none are left (resuming after
  reboots), prints `RHYPER-SETUP-DONE` or `RHYPER-SETUP-FAILED: <reason>` on COM1 and shuts down.
  `vm_install_status` reports the phase from the serial log. `apps` take catalog names
  (`windows_catalog`: 7zip, vscode, vcredist-all, docker-desktop, claude-cli, codex-cli, ...) or
  winget ids; without winget (Server 2019/2022 when the bootstrap fails) ids install from their
  winget-pkgs manifest; FortiClient VPN (not in winget) comes from Fortinet's signed
  installer, claude-cli and codex-cli from their official install scripts. `features` (telnet, hyper-v, wsl, iis, containers, netfx3, sandbox, or raw
  names) are enabled first, with `Enable-WindowsOptionalFeature` on clients and
  `Install-WindowsFeature` on Server. `nested_virt` is off unless given: OpenVMM on WHP cannot combine
  nested virtualization with VMBus (the network and disks), so Hyper-V, WSL 2, Sandbox and Docker Desktop
  install but do not run (see docs/WINDOWS-LAB.md). `vm_install_apps` runs the same installer on a running VM over SSH. Server ISOs
  default to Standard (Desktop Experience); `tpm: false` for Server 2019. The guest agent is installed from the answer media, so `vm_exec`
  and `vm_guest_info` work once setup reaches its SSH phase. Measured on this host: Server
  2019/2022/2025 eval ISOs install in 7-35 min and finish all updates in 84-105 min. Security: the answer media (an ISO
  built with Windows' IMAPI2FS) holds the passwords and Tailscale key, so it stays in
  `<vm>\install\` with an ACL for the current user only, and is deleted once setup is done
  (`vm_install_status`) or with the VM; passwords are never written to `vm.json` or logs. Inside the
  guest, autologon (and its stored password) is turned off when setup ends.
- **WSL over MCP:** `wsl_list`, `wsl_action` (start, stop, set_default, shutdown), `wsl_online`,
  `wsl_install`. Distros are never deleted, and Docker Desktop's distros are never stopped.
  Local only.
- **Nodes:** calls retry an unreachable node (0.5, 1, 2 s); `node_list` shows `online` and `latency_ms`.
- **VM settings:** `smt` (auto, force, off), `vps_per_socket`, `guest_watchdog` with `on_guest_watchdog`,
  `on_guest_crash` and `crash_dump_path` (.vmrs dump), `on_guest_shutdown`, `hibernation` (UEFI or BIOS),
  `virtio_rng`, and for UEFI `disable_frontpage` and `uefi_console`. Auto-start VMs start by `start_order`,
  each after `auto_start_delay_s`. `auto_stop_action` is `turn_off` or `shut_down` (through the agent, turned
  off after 30 s) when the daemon stops; save is not possible yet, as OpenVMM cannot save state to disk.
- **VM details pane:** below the grid, for the selected rhyper VM: **Summary** (state, firmware, CPUs,
  memory, memory usage, uptime, notes, and guest OS, kernel, host name and uptime when the agent runs),
  **Networking** (switch, NAT, MAC, port forwards) and **Checkpoints** (apply, rename, notes, delete,
  with creation time). The grid has a **MEMORY USAGE** column: the OpenVMM process working set, also
  in `vm_list` as `memory_bytes` with `uptime_s`. VM **Settings** edit port forwards row by row and
  each drive's read-only flag. No subtree delete: checkpoints have no parents.
- **App:** logo #547 as app, title-bar and tray icon; the tray menu has Show and Quit.

## Hyper-V Manager feature parity

Target: every Hyper-V Manager function, in the console UI and the API/MCP.
Status: `[x]` done, `[ ]` open. All VM actions need `rhyperd` + OpenVMM first.

**Console**
- [x] Inventory tree, searchable/sortable machine grid, ribbon, context menu, status bar
- [x] WSL distros: list (state, version, default), start, stop, restart, terminal,
      set default, delete (refused for Docker Desktop's distros), shut down WSL
- [x] VM details pane (summary, memory, networking, checkpoints)
- [x] VM console (video + keyboard/mouse over VNC): Ctrl+Alt+Del, screenshot, scale to fit, fullscreen
- [ ] Enhanced session: clipboard, resolution
- [x] Connect to remote rhyper hosts (nodes over pinned TLS)

**VM lifecycle**
- [x] New VM wizard: firmware (Linux direct / UEFI / BIOS), CPUs, memory, existing disk, networking, new disk, ISO install, clone from a template VM (`vm_create` `template`)
- [x] Start, Turn off, Restart
- [x] Shut down (guest, through the agent)
- [x] Pause/Resume
- [ ] Save state
- [ ] Rename, Delete, Export, Import (copy/register/restore), Move storage
- [x] Checkpoints of stopped VMs: create, apply, delete, list, rename, notes with timestamp
- [ ] Live checkpoints with memory state, checkpoint tree and subtree delete (checkpoints are flat full copies today)

**VM settings**
- [x] Firmware (UEFI / BIOS Gen1), boot order, Secure Boot + template, TPM
- [x] Processor count and startup memory (editable while stopped)
- [ ] Processor compatibility, NUMA; dynamic memory (not in OpenVMM)
- [x] Extra hard disks and DVD drives (ISO), read-only disks, on SCSI (UEFI/Linux) or IDE (BIOS)
- [ ] Physical disk passthrough
- [x] Network adapter on a virtual switch or per-VM NAT with port forwards; static/dynamic MAC
- [ ] VLAN, bandwidth, multiple adapters
- [x] Automatic start with the daemon, guest reset action, notes, VNC console port
- [ ] COM ports / named pipes, integration services
- [x] Nested virtualization
- [ ] GPU partitioning

**Disks**
- [x] New disk, inspect, convert: raw, VHD, VHDX, VMDK, QCOW2, VDI, Parallels (via qemu-img); foreign disks auto-converted at VM creation
- [ ] Differencing disks, compact, expand, merge

**Networking (Virtual Switch Manager)**
- [x] Private, internal, NAT and external switches (`switch_create`/`switch_list`/`switch_delete`)
      as HNS networks on Windows' vmswitch; VMs attach with the `switch` setting. NAT = internal
      switch + WinNAT; external = HNS Transparent on a physical adapter. Recreated after reboot.
      Limit for now: one internal or nat switch per host, across all rhyper stores (HNS layers them on one vmswitch).
- [ ] Switch manager in the UI, DHCP on NAT switches, VLAN

**Host settings**
- [ ] Default VM/disk paths, NUMA spanning, live migration, storage migration,
      enhanced session policy, replication (Replica), keyboard / mouse release key

## License

Apache License 2.0, see [LICENSE](LICENSE). Bundled noVNC (MPL-2.0, BSD) and xterm.js (MIT) keep their own licenses in `ui/src/vendor`.

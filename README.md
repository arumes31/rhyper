# rhyper

Local VM manager for Windows that replaces the Hyper-V *role* while keeping the
Windows hypervisor, so WSL2 and Docker Desktop (WSL2 backend) keep working.

## Architecture

- `rhyperd`: Rust Windows service; VMs run on OpenVMM over the Windows Hypervisor
  Platform (WHP). Remote API (mTLS) + MCP server, audit log.
- Docker: Docker Desktop stays on WSL2. rhyper adds Docker host VMs reachable
  through `docker context use rhyper` (Docker Desktop backends cannot be swapped).
- Desktop UI: Tauri, assets hosted locally.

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
    rhyper VMs (OpenVMM): New VM dialog (Linux kernel or UEFI disk boot, CPUs, memory), start,
    turn off, restart, delete, serial console docked in the app. Actions never interleave.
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

### Tests

```powershell
cd rhyperd; cargo test          # MCP end-to-end: create, boot Linux to a shell, VM survives the
                                # MCP client, wrong token rejected, stop, delete
cd ui/src-tauri; cargo test     # parsers, UTF-8 terminal stream splitting
```

UI suites (drive the real app): see `ui/tests/README.md`.

## Hyper-V Manager feature parity

Target: every Hyper-V Manager function, in the console UI and the API/MCP.
Status: `[x]` done, `[ ]` open. All VM actions need `rhyperd` + OpenVMM first.

**Console**
- [x] Inventory tree, searchable/sortable machine grid, ribbon, context menu, status bar
- [x] WSL distros: list (state, version, default), start, stop, restart, terminal,
      set default, delete (refused for Docker Desktop's distros), shut down WSL
- [ ] VM details pane (summary, memory, networking, checkpoints tree)
- [ ] VM console window (video + keyboard/mouse, enhanced session: clipboard, resolution)
- [ ] Connect to remote rhyper hosts

**VM lifecycle**
- [x] New VM dialog: firmware (Linux direct / UEFI), CPUs, memory, existing disk
- [ ] New VM: networking, new disk, ISO install
- [x] Start, Turn off, Restart
- [ ] Shut down (guest), Save, Pause/Resume
- [ ] Rename, Delete, Export, Import (copy/register/restore), Move storage
- [ ] Checkpoints: create, apply, revert, rename, delete (subtree), standard + production

**VM settings**
- [ ] Firmware: boot order, Secure Boot + template, TPM
- [ ] Processor: count, compatibility, NUMA; memory: startup, dynamic min/max/buffer/weight
- [ ] SCSI/IDE controllers, hard disks, DVD drives (ISO), physical disk passthrough
- [ ] Network adapters: switch, VLAN, static/dynamic MAC, bandwidth, advanced
- [ ] COM ports / named pipes, integration services, automatic start/stop actions
- [ ] Nested virtualization, GPU partitioning

**Disks**
- [ ] New/inspect/edit VHDX (fixed, dynamic, differencing), compact, convert, expand, merge

**Networking (Virtual Switch Manager)**
- [ ] External, internal, private switches; NAT with port forwarding; VLAN

**Host settings**
- [ ] Default VM/disk paths, NUMA spanning, live migration, storage migration,
      enhanced session policy, replication (Replica), keyboard / mouse release key

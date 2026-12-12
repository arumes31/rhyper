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
- [ ] New VM wizard (generation/firmware, memory, network, new/existing/no disk, ISO install)
- [ ] Start, Turn off, Shut down (guest), Save, Pause/Resume, Reset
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

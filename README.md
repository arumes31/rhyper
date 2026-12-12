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

1. Spike: build OpenVMM, boot a Linux VHDX on WHP next to WSL.
2. `rhyperd`: lifecycle, disks, NAT, gRPC/MCP.
3. Docker host VM template + docker context.
4. Tauri desktop UI.

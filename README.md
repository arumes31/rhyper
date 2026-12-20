<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/banner-dark.svg">
  <img alt="rhyper: Hyper-V replacement for Windows 11, built on OpenVMM" src=".github/assets/banner-light.svg" width="100%">
</picture>

**Run VMs on Windows 11 without the Hyper-V role, while WSL 2 and Docker Desktop keep working.**

[![License][license-badge]][license]
[![Stars][stars-badge]][stars]
[![Last commit][commit-badge]][commits]
[![Top language][lang-badge]][repo]
[![Platform][platform-badge]][repo]

</div>

rhyper is a local VM manager that replaces the Hyper-V *role* but keeps the Windows hypervisor. VMs run on
[OpenVMM](https://github.com/microsoft/openvmm) over the Windows Hypervisor Platform (WHP), owned by the
`rhyperd` Windows service and driven from a desktop app or over MCP.

### A first VM, from creation to console

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/first-vm-dark.svg">
  <img alt="Workflow: install rhyper, start its service, create a VM, then run it on OpenVMM" src=".github/assets/first-vm-light.svg" width="100%">
</picture>

1. In the desktop app, choose **New VM** and supply a name, resources and installer media.
2. Start the new VM and open its console; the service keeps the VM lifecycle separate from the desktop app.
3. Before testing an unattended install, check host setup and ISO requirements in the [Windows lab guide](docs/WINDOWS-LAB.md) or [Linux installer ISO guide](docs/LINUX-ISO.md).

This is a workflow illustration, not a recording of an installation.

<details>
<summary><b>Table of contents</b></summary>

- [Features](#features)
- [How it works](#how-it-works)
- [Quick start](#quick-start)
- [Installation](#installation)
- [Configuration](#configuration)
- [Documentation](#documentation)
- [Contributing](#contributing)
- [Community and support](#community-and-support)
- [Star history](#star-history)
- [License](#license)

</details>

## Features

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/features-dark.svg">
  <img alt="Feature overview" src=".github/assets/features-light.svg" width="100%">
</picture>

- **OpenVMM on WHP**: the Hyper-V role can stay off; `VirtualMachinePlatform` and `HypervisorPlatform` stay on,
  so WSL 2 and Docker Desktop (WSL 2 backend) keep running next to rhyper VMs.
- **rhyperd**: a Windows service (LocalSystem, starts at boot) that owns every VM, starts `auto_start` VMs,
  keeps an audit log and serves MCP tools (`rhyperd mcp`) for Claude and other clients.
- **Desktop app**: Tauri 2 with a Veeam-style ribbon console, Light Graphite theme by default (Light/Dark,
  four accents, three densities), machine grid, dashboard, storage view, network map, VNC and serial consoles.
- **Unattended installs**: Windows 11 and Server 2019/2022/2025 from an ISO with a generated
  `autounattend.xml`; Ubuntu, Debian, Kali, Alpine, Fedora and Rocky from installer ISOs or cloud images.
- **Guest agents** for Linux and Windows: they run only commands signed with the VM's own Ed25519 key, with
  replay protection; `vm_exec`, `vm_guest_info`, guest shutdown and Windows Server roles build on them.
- **Networking and nodes**: private, internal, NAT and external virtual switches with DHCP; other rhyper
  hosts as nodes over TLS 1.3 with a pinned certificate and a token.
- **Disks and checkpoints**: raw, VHD, VHDX, VMDK, QCOW2 and more through `qemu-img`, differencing disks,
  compact/resize/merge, checkpoints of stopped or running VMs, stored as deduplicated 1 MiB chunks so each keeps only what changed (live: the VM pauses while its disk is read, after a best-effort guest flush through the agent). Replication of a VM to another node every N minutes (only changed chunks cross the TLS node link), with planned and unplanned failover (`vm_replicate`, `vm_failover`).
- **Databases in VMs**: PostgreSQL, MariaDB, Redis and SQL Server installed from the vendors' repositories,
  detected when installed by hand, and managed (service, databases, users, backups, imports, queries, logs) from
  the Databases view and the `vm_database` tool, on this host and on nodes. See [docs/DATABASES.md](docs/DATABASES.md).
- **WSL and Docker views**: manage WSL distros (never deleted) and Docker containers by compose stack.
- **Nested virtualization (Linux guests)**: `nested_virt` gives a Linux VM `/dev/kvm` (Docker, KVM) with a VGA
  console on VNC; needs the OpenVMM patch in `scripts/openvmm-nested.patch`. `vm_docker_link` points a Windows
  VM's docker CLI at such a VM.
- **Memory hot-add**: a VM with `max_memory_mb` takes more (or less) memory while it runs, without a restart
  (virtio-mem; Linux 5.8+ guests, Windows guests with virtio-win's viomem driver).
- **Display resolution**: `display_resolution` (up to 1920x1080) is the only mode the guest's Hyper-V video driver is
  offered, so Windows, Windows Setup and Linux come up at it (UEFI VMs); the firmware's own screens stay 1024x768.

The full list, the Hyper-V Manager parity checklist and the host migration notes are in
[docs/FEATURES.md](docs/FEATURES.md).

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/how-it-works-dark.svg">
  <img alt="Install, rhyperd service, create a VM, run it on OpenVMM over WHP" src=".github/assets/how-it-works-light.svg" width="100%">
</picture>

1. `scripts/install.ps1` builds the installer and installs rhyper into `C:\Program Files\rhyper`.
2. The `rhyper` service runs `rhyperd` from boot and owns every VM; the app and MCP clients talk to it.
3. Create a VM in the New VM wizard, with `vm_create` / `vm_install_windows` / `vm_install_linux` over MCP,
   or on another node.
4. Each VM is an OpenVMM process on WHP, with a VNC console, serial console, NAT or a switch, and the agent.

## Quick start

Requirements: Windows 11 with `HypervisorPlatform` enabled, the MSVC Rust toolchain and a local OpenVMM build
(see [CONTRIBUTING.md](CONTRIBUTING.md#dev-setup-windows)). From an elevated PowerShell:

```powershell
git clone https://github.com/arumes31/rhyper; cd rhyper
Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform
# If Windows asks for a restart, restart, open an elevated shell and cd back into rhyper.
powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1
```

Then open **rhyper** from the Start menu, or register `rhyperd mcp` as an MCP server in your client.

## Installation

<details>
<summary><b>Installer script (recommended)</b></summary>

From an elevated PowerShell in the repo: `powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1`. Run it again after building a new version.
It builds the release installer (`target-int\release\bundle\nsis\rhyper_<version>_x64-setup.exe`) and installs
it silently into `C:\Program Files\rhyper`: a Start menu entry, an Apps & features entry with an uninstaller, and
the Windows service `rhyper` (LocalSystem, delayed automatic start), so rhyperd runs from boot without a login
and starts the VMs marked `auto_start`. The installer contains the app, `rhyperd.exe`, `openvmm.exe`, the guest
agent and the UEFI firmware from your local OpenVMM `.packages` (not in git). Upgrades keep VMs running and never
touch the store (`RHYPER_HOME`) or settings.

</details>

<details>
<summary><b>Build from source</b></summary>

See [CONTRIBUTING.md](CONTRIBUTING.md): Rust (pinned in `rust-toolchain.toml`), OpenVMM built with
`cargo build --features tpm`, the guest agent (Linux build in Docker, Windows build with
`--target x86_64-pc-windows-msvc`), and optionally `qemu-img` (`choco install qemu-img`) for the disk tools.

```powershell
cd rhyperd; cargo test          # MCP end-to-end, guest agent exec, TLS nodes
cd agent; cargo test            # signature, tamper and replay checks
cd ui/src-tauri; cargo test     # parsers, terminal stream splitting
```

UI suites that drive the real app: [ui/tests/README.md](ui/tests/README.md).

</details>

**Security** (details and threat model: [docs/SECURITY.md](docs/SECURITY.md)): the local API listens on
127.0.0.1; its endpoint file (port and token) lives in `%ProgramData%\rhyper\runtime`, readable only by SYSTEM,
Administrators and the installing user. The client token is sealed with machine-scope DPAPI, so the user's app
can read it; the daemon's own secrets (TLS key, remote token, node list with other nodes' tokens, VM agent keys)
are sealed for the daemon's account only. `rhyperd serve --listen 0.0.0.0:7443` opens a second, remote port for
other nodes: remote clients get VM tools only, and their file paths must be inside the node's store, VM and
disk folders or the folders in its `remote_roots` host setting (no UNC paths).

## Configuration

Most settings live in the app or in `host_settings` (MCP). Environment variables override paths, mainly for
development and tests:

| Variable | Default | Required | Description |
|---|---|---|---|
| `RHYPER_HOME` | `%ProgramData%\rhyper\vms` | No | VM store (VM folders, disks, checkpoints) |
| `RHYPER_RUNTIME` | `%ProgramData%\rhyper\runtime` if installed, else `%LOCALAPPDATA%\rhyper` | No | Daemon runtime folder: endpoint file, logs, `host_settings.json` |
| `RHYPER_OPENVMM` | `openvmm.exe` beside `rhyperd.exe`, else the dev build | No | Path to `openvmm.exe` |
| `RHYPER_AGENT` | `rhyper-agent` beside `rhyperd.exe`, else the dev build | No | Linux guest agent binary |
| `RHYPER_AGENT_WINDOWS` | `rhyper-agent.exe` beside rhyperd.exe (installed), else `agent/target/x86_64-pc-windows-msvc/release/rhyper-agent.exe` | No | Windows guest agent binary |
| `RHYPER_QEMU_IMG` | `qemu-img` on `PATH` | For disk tools | Path to `qemu-img` |
| `RHYPER_LISTEN` | unset (local only) | No | Remote TLS listen address, same as `--listen` (e.g. `0.0.0.0:7443`) |
| `RHYPER_DEVTOOLS_PORT` | unset | No | Debug builds of the app: WebView DevTools port for the UI tests |
| `RHYPER_WEBVIEW_DATA` | unset | No | App: separate WebView data folder (UI tests) |

The lab scripts (`scripts/windows_lab.py`, the Docker lab e2e) read their own `RHYPER_LAB_*` variables; see
[docs/WINDOWS-LAB.md](docs/WINDOWS-LAB.md) and [docs/LINUX-LAB.md](docs/LINUX-LAB.md).

## Documentation

| Document | Contents |
|---|---|
| [docs/FEATURES.md](docs/FEATURES.md) | Every feature in detail, Hyper-V parity checklist, host migration |
| [docs/MCP.md](docs/MCP.md) | Every MCP tool |
| [docs/SECURITY.md](docs/SECURITY.md) | Security model and threat model |
| [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) | Common problems |
| [docs/LINUX-ISO.md](docs/LINUX-ISO.md) | Unattended Linux installs from installer ISOs |
| [docs/DATABASES.md](docs/DATABASES.md) | Databases in VMs: engines, licences, security defaults, examples |
| [docs/LINUX-LAB.md](docs/LINUX-LAB.md) | Three-VM Docker lab |
| [docs/WINDOWS-LAB.md](docs/WINDOWS-LAB.md) | Eight-VM Windows Server lab |
| [docs/BACKLOG.md](docs/BACKLOG.md) | Planned improvements |
| [CHANGELOG.md](CHANGELOG.md) | Changes |

## Contributing

Contributions are welcome: read [CONTRIBUTING.md](CONTRIBUTING.md) for the dev setup, build and test steps,
and the [Code of Conduct](CODE_OF_CONDUCT.md). Looking for a start? Try a
[good first issue](https://github.com/arumes31/rhyper/labels/good%20first%20issue).

<a href="https://github.com/arumes31/rhyper/graphs/contributors">
  <img alt="Contributors" src="https://contrib.rocks/image?repo=arumes31/rhyper">
</a>

## Community and support

- **Bugs and feature requests**: [GitHub Issues](https://github.com/arumes31/rhyper/issues)
- **Questions and ideas**: [GitHub Discussions](https://github.com/arumes31/rhyper/discussions)
- **Security issues**: report privately, see [SECURITY.md](SECURITY.md)

## Star history

<a href="https://star-history.com/#arumes31/rhyper&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=arumes31/rhyper&type=Date&theme=dark">
    <img alt="Star history chart" src="https://api.star-history.com/svg?repos=arumes31/rhyper&type=Date" width="600">
  </picture>
</a>

## License

Apache License 2.0, see [LICENSE](LICENSE). Bundled noVNC (MPL-2.0, BSD) and xterm.js (MIT) keep their own
licenses in `ui/src/vendor`.

[license-badge]: https://img.shields.io/github/license/arumes31/rhyper?style=flat-square&labelColor=black&color=A3142D
[license]: LICENSE
[stars-badge]: https://img.shields.io/github/stars/arumes31/rhyper?style=flat-square&labelColor=black&color=A3142D
[stars]: https://github.com/arumes31/rhyper/stargazers
[commit-badge]: https://img.shields.io/github/last-commit/arumes31/rhyper?style=flat-square&labelColor=black&color=A3142D
[commits]: https://github.com/arumes31/rhyper/commits
[lang-badge]: https://img.shields.io/github/languages/top/arumes31/rhyper?style=flat-square&labelColor=black&color=A3142D
[platform-badge]: https://img.shields.io/badge/platform-Windows%2011-A3142D?style=flat-square&labelColor=black
[repo]: https://github.com/arumes31/rhyper

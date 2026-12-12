# Changelog

From `git log`; newest first. No releases are tagged yet.

## 2026-12-12

- Windows installer (`scripts/install.ps1`): per-machine install, Start menu and Apps entries, the `rhyper` service from boot; VMs survive daemon restarts and upgrades
- Backlog: 500 improvements compared with Hyper-V, Proxmox VE and ESXi/vCenter
- VM settings (firmware, Secure Boot, TPM, drives, MAC, VNC, boot order, auto start), pause/resume, virtual switches over HNS
- Guest shutdown, disk formats via qemu-img with auto-convert, checkpoints, start-failure reporting
- Guest agent with signed exec over serial; rhyper nodes over pinned TLS with MCP and UI support
- rhyper VMs in the desktop app; daemon tracks VMs by process handle; block interleaved actions
- rhyperd daemon owns VMs; rhyperd mcp relays to it with a per-user token
- Inline terminal and logs with clipboard, compose stacks, container CPU/memory, UI test suites
- Working VIEW ribbon, Docker/Networks/Host views, debug-only DevTools port for UI tests
- Add rhyperd with MCP server: create, start, stop, delete VMs on OpenVMM; custom title bar
- Protect every WSL distro from deletion
- Manage WSL distros from the console; record passed OpenVMM boot spike
- Stop tracking generated Tauri schemas
- Rebuild desktop UI in ribbon console layout; add Hyper-V parity checklist
- Pin the MSVC Rust toolchain
- Add Tauri desktop UI skeleton listing WSL distros as protected machines
- Add README with architecture and host migration notes
- Initial commit

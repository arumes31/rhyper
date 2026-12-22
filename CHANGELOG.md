# Changelog

All notable changes to this project are documented in this file. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); no releases are tagged yet, so older entries are
grouped by date from `git log`, newest first.

## [Unreleased]

### Changed

- New logo, a red knot of three dragons: app, installer and tray icons, the firmware boot logo, and the README
  graphics, whose accents turn red (the app's own colors stay gray).
- UEFI VMs boot with the rhyper logo instead of Project Mu's light bulb, and the firmware's own screens (Boot
  Summary, settings) say rhyper: the installer patches its copy of the firmware.

### Fixed

- Deep audit hardening across `rhyperd`, `agent`, `ui/src-tauri`, the desktop UI, installers, database libraries, scripts, and CI:
  - Security: stricter `remote_path_ok` prefix/symlink checks, `local_only` tool enforcement when `node` is set, `ssh::tcp_loopback_forward` validation for `ssh_port`, `replica_receive` config/path/key validation and fail-closed `replica.json` handling, `qemu-img` `--` separator and forced raw probing on VM disks, `agent_media::build_iso` private staging ACLs before writing secrets, `winrole` LDAP/DN escaping and secret redaction, `windows.rs` anchored Authenticode checks and Tailscale `--authkey=file:`, `postgresql.sh`/`mariadb.sh`/`redis.sh` client-command and `COPY PROGRAM` import guards with staged reads, `mssql.ps1` TLS 1.2 + anchored Microsoft signature check, `windows_lab.py` installer signature checks and `C:\rhyper` ACLs, `agent/install/install.ps1` reparse-point check and `$LASTEXITCODE` verification, `service.ps1` reparse-point/owner/DACL enforcement before migration, and pinned GitHub Actions commit SHAs with CodeQL `python` and `cargo-deny` `yanked = "deny"`.
  - Reliability & data safety: atomic writes on `daemon.json`, `tls_cert.der`, `replica` JSONs, and secret migrations (`*.key`); `service.rs` deferred `SERVICE_RUNNING`, `STOPPING` guard, and `STOP_PENDING` checkpoint heartbeat; `agent` 8 MiB streaming reply cap, EINTR handling, counter-recovery `"last"` hint, Unix `O_NOCTTY`/`CLOCAL` reopen loop, and Windows `stdin_command` `$ErrorView = 'CategoryView'` (no `$s` leak, no native stderr termination under `Stop`) + UTF-8 output + clean service stop + log rotation; `database.rs` scan/import cleanup on VM delete and `Drop` reset; `vm.rs` BIOS IDE/virtio-root checks, bounded tail reads, and lock-free `shutdown`; `switch.rs`/`dhcp.rs` rollback and unicast/ciaddr ACK fixes; `db/*.sh` atomic `.part` backups, `svc` error propagation, MariaDB repo SHA-256 verification and `$MYU` dumps, Redis ACL temp-file migration and `BGSAVE` status polling.
  - Desktop UI & Tauri: `ui/src-tauri` reuses `rhyperd::wsl`/`rhyperd::system32`, updates `TOOLS` (`+vm_replicate`, `+vm_failover`, `-node_info`, `-host_settings`), fixes `split_utf8`, adds 32 MiB screenshot cap, moves blocking PTY/clipboard/file I/O off Tokio workers, and releases the daemon mutex before `ping`; `app.js`/`views.js`/`machines.js`/`databases.js`/`dialogs.js`/`shell.js` fix Undo/busy race, stale checkpoint/guest-info races, shared `host_health` poller, WSL `state === "Running"` check, console wall DOM reordering, CSP inline style removal, Dark theme inheritance in `dialogs.css`, NSIS `hooks.nsh` quoting and `STOPPED` polling, and dead CSS cleanup.
  - Tests & scripts: added `db_shell_guards`, `security_guards_and_routing`, `protocol_guards_and_recovery`, `receive_validates_config_seals_key_and_fails_closed`, `checkpoint_crud_shutdown_and_bios_rules`, `tool_allowlist_and_names` JS-vs-`TOOLS` check, `screenshot_and_action_guards`, `firmware-logo` synthetic fixture tests, shared `ui/tests/cdp.mjs`, and `install.ps1`/`service.ps1`/`windows_lab.py`/`logo-assets.py`/`gen.py` robustness fixes.
- Security: a VM's plain image files are always handed to `qemu-img` as raw, never format-probed (`.vhd` and `.vhdx` files still are: their guest cannot write the container's header), and remote clients' paths are checked through
  a disk's whole parent chain (a guest could make the host read or overwrite any file); remote connections no
  longer use up the local login queue; the SSH agent install stages its files in the VM's folder.
- Nodes: a reply is matched to its request and a broken connection is dropped (answers could shift by one after a
  timeout); long tools on a node are no longer cut off at 2 minutes; the app no longer runs a failed tool twice.
- Data safety: a failed create never deletes a folder that existed before; VM names go by their exact case;
  `vm_dir` cannot change while it holds VMs; state files are written through a rename; disk tools and the ISO
  install watcher hold the VM's lock; a paused VM stays known as paused across a daemon restart.
- Console: reconnects after a guest reboot, says why it is black, and asks less often while the VM is off.
- App: no stale database list under another server, typed text survives the automatic refresh, slow loads are
  not thrown away, Move to node keeps port forwards and the MAC.

### Added

- Display resolution: `display_resolution` (vm_create, vm_configure, Settings > Console: 1024x768, 1280x720,
  1280x1024, 1600x900 or 1920x1080) is the only mode the guest's Hyper-V video driver is offered, so Windows
  (also one installed at another size), Windows Setup and Linux come up at it and VNC follows. The UEFI firmware's
  own screens (boot logo, PXE) stay 1024x768: the firmware has that one mode built in. UEFI VMs only (on BIOS
  the VGA display keeps 1024x768).

- Memory hot-add: `max_memory_mb` (vm_create, vm_configure, Settings → Memory) lets `memory_mb` grow and shrink
  while the VM runs, through a virtio-mem device. The host commits the whole maximum at start; the guest needs a
  virtio-mem driver: Linux 5.8+, or Windows with virtio-win's viomem (0.1.302 tested on Windows 11; the OpenVMM patch
  works around its missing MSI-X support; a Windows VM that kept running through the upgrade grows after a stop and start).
  Windows gives memory back only partly when it shrinks. Not with `nested_virt`.
- OpenVMM moves to commit 79a7c94 (virtio-mem); `scripts/openvmm-nested.patch` is rebased onto it and lets
  dynamic RAM run on Windows hosts, and `scripts/install.ps1` moves an older `openvmm-nested` tree to it.
- Databases in VMs: `vm_database` (install, detect, access, service, databases, users, grants, backups, import
  and copy, query, logs, config and host port forwards, upgrade, uninstall) and `vm_databases` for PostgreSQL,
  MariaDB, Redis and SQL Server; a Databases view with New database and Import flows, and Add database… on a VM.
- rhyper 0.1.0 state: `rhyperd` Windows service with MCP tools, Tauri desktop app (Light Graphite theme),
  Linux and Windows guest agents with signed exec, unattended Windows 11 / Server 2019/2022/2025 and Linux
  (Ubuntu, Debian, Kali, Alpine, Fedora, Rocky) installs, virtual switches with DHCP, nodes over pinned TLS,
  disks and checkpoints, `scripts/install.ps1` installer; WSL 2 and Docker Desktop keep working.
- README landing page with animated light/dark visuals, issue and PR templates, Dependabot, Code of Conduct,
  security policy, `.editorconfig`; the detailed feature list moved to `docs/FEATURES.md`.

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

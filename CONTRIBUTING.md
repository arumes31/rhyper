# Contributing

## Dev setup (Windows)

- **Rust**: the MSVC toolchain pinned in `rust-toolchain.toml` (rustup picks it up).
- **Windows features**: `HypervisorPlatform` (WHP) on; see `docs/TROUBLESHOOTING.md`.
- **OpenVMM**: clone and build it at `D:\BUILD\openvmm`, with TPM support:
  `cargo build --features tpm` (needs Perl, LLVM and NASM). rhyperd uses
  `D:\BUILD\openvmm\target\debug\openvmm.exe` unless `RHYPER_OPENVMM` points elsewhere.
  `cargo xflowey restore-packages` in the OpenVMM tree fetches the test kernel the e2e and UI tests boot.
  Memory hot-add (`max_memory_mb`) needs an OpenVMM with virtio-mem on Windows hosts: the patched tree
  `scripts/install.ps1` builds (`D:\BUILD\openvmm-nested`, at the commit pinned there). Point `RHYPER_OPENVMM` at its
  `openvmm.exe` to run `memory_hot_add_over_mcp`; the test skips on an OpenVMM without `--virtio-mem`.
- **UEFI firmware for the console**: the mu_msvm package OpenVMM pins (v26.0.62) uses the Patina DXE core,
  which leaves Generation 2 VMs black in the VNC console until the OS loads its own video driver
  (no firmware screens, GRUB menu or "Press any key to boot from CD"). Install the C-core build of the
  same release, which rhyperd prefers when present:
  `gh release download v26.0.62 -R microsoft/mu_msvm -p firmware-RELEASE-X64-CLANGPDB-legacy.tar.gz`,
  extract it, and copy `FV\MSVM.fd` to `D:\BUILD\openvmm\.packages\mu_msvm-legacy\MSVM.fd`. Do not commit it.
- **Node.js** for the UI suites: `C:\Program Files\nodejs` (call `node.exe` by full path if it is not on `PATH`).
- **Guest agent**: a static Linux binary, built in Docker:
  `docker run --rm -v "<repo>/agent:/src" -w /src rust:1-alpine sh -c "apk add musl-dev && cargo build --release"`.
  The Windows agent, natively (keep the target explicit so it does not share `target/release` with the
  Linux build, and do not change the rustup default):
  `cd agent; cargo build --release --target x86_64-pc-windows-msvc`
  (`target\x86_64-pc-windows-msvc\release\rhyper-agent.exe`, or set `RHYPER_AGENT_WINDOWS`).
  The installers it ships with are in `agent/install/`.
- **qemu-img** for disk tools: `choco install qemu-img` (or `RHYPER_QEMU_IMG`).

## Installing a build

After building a new version, run `scripts/install.ps1` (elevated PowerShell). It builds the release installer
into `target-int\` (a separate target dir: a running dev build locks `target\debug`) and installs it silently over
the existing install in `C:\Program Files\rhyper`:

- **What it bundles**: `rhyperd.exe` (release), `openvmm.exe` (release build of the patched OpenVMM tree, or its debug
  build with `-DebugOpenVmm`; built on every run), the guest agent and `scripts/service.ps1`, plus the UEFI firmware from the
  local OpenVMM `.packages` folder (`hyperv.uefi.mscoreuefi.x64.RELEASE` and, when present, `mu_msvm-legacy`).
  Microsoft firmware is never committed: it is picked up from `.packages` at build time only. The bundled copies get
  rhyper's boot logo and name in place of Project Mu's (`scripts/firmware-logo.ps1`; the bitmaps beside it are
  rendered from `ui/src/logo.svg` at 200x200, 24-bit, and 50x50, 8-bit on `#e6e6e6`, and must keep those sizes).
  `python scripts/logo-assets.py` renders them and the app icons (`icon.png`, `icon.ico`, `tray.png`) from that logo.
  Dev runs from the OpenVMM tree boot the original firmware.
- **Paths**: the env overrides first (`RHYPERD_EXE`, `RHYPER_OPENVMM`, `RHYPER_AGENT`), then beside the running exe
  (`rhyperd.exe`, `openvmm.exe`, `rhyper-agent`; UEFI firmware in `.packages\...` beside `openvmm.exe`), then the
  dev-tree paths, so tests and dev runs are unchanged.
- **Version**: the Apps & features entry shows `<version>-b<yyyyMMddHHmm>`, the build time.
- **Service**: the installer's hooks (`ui/src-tauri/windows/hooks.nsh`) stop the `rhyper` service, set the old
  `rhyperd.exe`/`openvmm.exe` aside (running VMs keep using theirs), copy the new files and run `service.ps1`,
  which registers and starts the service. VMs keep running: the new daemon adopts them (pid, console, agent,
  halt watcher). The service is not started while a dev `rhyperd.exe` runs; stop it, then `Start-Service rhyper`.
- **Runtime folder**: with the service installed, `%ProgramData%\rhyper\runtime` replaces
  `%LOCALAPPDATA%\rhyper`, also for dev builds. Set `RHYPER_RUNTIME` (and `RHYPER_HOME`) to run a separate dev daemon.
- **VMs outlive their daemon**: a test that kills its daemon by pid must also end its VMs' `openvmm.exe`
  processes (see `DaemonGuard` in `rhyperd/tests/mcp_e2e.rs`).
- **LocalSystem limits**: the service sees no per-user WSL distros (`wsl_list`), cannot open Explorer windows on
  your desktop: `rhyperd mcp` and the desktop app run the `wsl_*` tools and open `vm_open_folder`'s folder
  themselves, as the calling user (`mcp::as_user`).
- **Uninstall** (Apps & features) removes the service and the program files; never `RHYPER_HOME`, the VMs or
  `%ProgramData%\rhyper`.

## Tests

```powershell
cd rhyperd; cargo test --lib    # fast unit tests, incl. MCP schema checks and docs/MCP.md freshness
cd rhyperd; cargo test          # plus the MCP end-to-end suite (tests/mcp_e2e.rs): boots real VMs
cd agent; cargo test            # in rust:1-alpine
cd agent; cargo test --target x86_64-pc-windows-msvc   # Windows agent, on the host
cd ui/src-tauri; cargo test
scripts\install.tests.ps1      # install.ps1 logic on throwaway git repositories; builds and installs nothing
```

UI suites drive the real app against a throwaway store and daemon: see `ui/tests/README.md`.

After changing an MCP tool, regenerate the reference:
`cd rhyperd; $env:RHYPER_UPDATE_DOCS=1; cargo test --lib mcp_reference`, and commit `docs/MCP.md`.

## Rules

- Never commit to `main`: work on a branch and open a pull request.
- No AI attribution in commits or pull requests (no `Co-authored-by` for AI tools, no "Generated with" lines).
- Host JS, CSS, fonts and other assets locally in the app; no external CDNs.
- Update the README when a change is significant.

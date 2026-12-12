# Contributing

## Dev setup (Windows)

- **Rust**: the MSVC toolchain pinned in `rust-toolchain.toml` (rustup picks it up).
- **Windows features**: `HypervisorPlatform` (WHP) on; see `docs/TROUBLESHOOTING.md`.
- **OpenVMM**: clone and build it at `D:\BUILD\openvmm`, with TPM support:
  `cargo build --features tpm` (needs Perl, LLVM and NASM). rhyperd uses
  `D:\BUILD\openvmm\target\debug\openvmm.exe` unless `RHYPER_OPENVMM` points elsewhere.
  `cargo xflowey restore-packages` in the OpenVMM tree fetches the test kernel the e2e and UI tests boot.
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

## Tests

```powershell
cd rhyperd; cargo test --lib    # fast unit tests, incl. MCP schema checks and docs/MCP.md freshness
cd rhyperd; cargo test          # plus the MCP end-to-end suite (tests/mcp_e2e.rs): boots real VMs
cd agent; cargo test            # in rust:1-alpine
cd agent; cargo test --target x86_64-pc-windows-msvc   # Windows agent, on the host
cd ui/src-tauri; cargo test
```

UI suites drive the real app against a throwaway store and daemon: see `ui/tests/README.md`.

After changing an MCP tool, regenerate the reference:
`cd rhyperd; $env:RHYPER_UPDATE_DOCS=1; cargo test --lib mcp_reference`, and commit `docs/MCP.md`.

## Rules

- Never commit to `main`: work on a branch and open a pull request.
- No AI attribution in commits or pull requests (no `Co-authored-by` for AI tools, no "Generated with" lines).
- Host JS, CSS, fonts and other assets locally in the app; no external CDNs.
- Update the README when a change is significant.

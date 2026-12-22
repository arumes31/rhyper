# UI tests

They drive the running app over the WebView2 DevTools protocol (debug builds only).
Run the app against a throwaway VM store and daemon so tests never touch real VMs:

```powershell
cd ui/src-tauri; cargo build; cd ../../rhyperd; cargo build; cd ../ui/src-tauri
$t = "$env:TEMP\rhyper-uitest"
$env:RHYPER_HOME = "$t\vms"; $env:RHYPER_RUNTIME = "$t\run"; $env:RHYPER_DEVTOOLS_PORT = '9333'
$env:RHYPERD_EXE = "D:\path\to\rhyperd.exe"  # optional: another daemon build (default ../../rhyperd/target/debug)
$env:RHYPER_WEBVIEW_DATA = "$t\webview"   # debug builds: own WebView2 profile, so several app instances can run
Start-Process .\target\debug\rhyper-ui.exe
node ../tests/uitest-nodes.mjs   # nodes: starts its own TLS node daemon; Add node, VM on the node, Remove
node ../tests/uitest-vms.mjs     # rhyper VMs: New VM dialog, serial console, power actions, delete
node ../tests/uitest-views.mjs   # views, ribbon, stacks, CPU/memory, logs, container shell, clipboard
node ../tests/uitest.mjs         # WSL actions on a throwaway distro "rhyper-test"
node ../tests/uitest-dashviews.mjs # Dashboard, Network map (drag to reattach), Storage, Console wall, console tabs
node ../tests/uitest-console.mjs # graphical console: UEFI VM with a VNC port, screenshot, scale, fullscreen, Ctrl+Alt+Del
node ../tests/uitest-dialogs.mjs # New VM wizard (ISO, disk, kernel, template) and every Settings section; RHYPER_ISO, SHOT_DIR, RHYPER_RUNTIME
node ../tests/uitest-shell.mjs   # app shell: theme, QAT, search, rail, banner, tasks, notifications, Undo, tour (fresh profile)
node ../tests/uitest-databases.mjs # Databases view, New database target picker, Import dialog; DB_VM: a running VM with PostgreSQL (store of the mcp_e2e databases test)
```

- `uitest-vms.mjs` boots OpenVMM's test kernel (`cargo xflowey restore-packages` in the OpenVMM tree).
- `cdp.mjs` is the shared WebView2 CDP connection and ephemeral-port helper imported by every `uitest*.mjs` script.
- `uitest.mjs` needs a distro named `rhyper-test` (e.g. `wsl --import rhyper-test <dir> alpine-minirootfs.tar.gz`);
  it starts/stops it and switches the default distro to it and back to `Ubuntu`.
- Debug builds take `RHYPER_WEBVIEW_DATA` (a WebView2 profile folder), so a test instance runs beside
  another one without WebView2 error 0x8007139F.
- Suites save and restore the clipboard. Stop the test daemon afterwards (pid in `$t\run\daemon.json`), and the test store's `openvmm.exe` processes: VMs outlive their daemon.

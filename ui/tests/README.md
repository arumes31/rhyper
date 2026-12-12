# UI tests

They drive the running app over the WebView2 DevTools protocol (debug builds only).

```powershell
cd ui/src-tauri; cargo build
$env:RHYPER_DEVTOOLS_PORT = '9333'; Start-Process .\target\debug\rhyper-ui.exe
node ../tests/uitest-views.mjs   # read-only: views, ribbon, stacks, logs, container shell, clipboard
node ../tests/uitest.mjs         # WSL actions on a throwaway distro "rhyper-test"
```

`uitest.mjs` needs a distro named `rhyper-test` (e.g. `wsl --import rhyper-test <dir> alpine-minirootfs.tar.gz`).
It starts/stops it and switches the default distro to it and back to `Ubuntu`. Both save and restore the clipboard.

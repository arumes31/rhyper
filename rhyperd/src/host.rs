//! Host tools (local only): health, diagnostics bundle; and the daemon log and Windows Event Log.

use crate::daemon::runtime_dir;
use crate::vm::Store;
use serde_json::{json, Value};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

pub static STARTED: OnceLock<Instant> = OnceLock::new();

const ROTATE_AT: u64 = 10 * 1024 * 1024;
const KEEP: u32 = 3;

/// Renames `path` to `path.1` (and older ones up to `.3`) once it passes 10 MB.
pub fn rotate(path: &Path) {
    if std::fs::metadata(path).map(|m| m.len() < ROTATE_AT).unwrap_or(true) { return; }
    let old = |i: u32| PathBuf::from(format!("{}.{i}", path.display()));
    let _ = std::fs::remove_file(old(KEEP));
    for i in (1..KEEP).rev() { let _ = std::fs::rename(old(i), old(i + 1)); }
    let _ = std::fs::rename(path, old(1));
}

fn daemon_log() -> PathBuf { runtime_dir().join("daemon.log") }

/// A line in the daemon log and an event under source "rhyper" in the Application log.
pub fn event(error: bool, msg: &str) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    rotate(&daemon_log());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(daemon_log()) {
        let _ = writeln!(f, "{secs} {} {msg}", if error { "ERROR" } else { "INFO" });
    }
    // An unregistered source still logs (Event Viewer shows a generic "description not found" text around msg);
    // registering it needs admin rights, so it is left to an installer.
    use windows_sys::Win32::System::EventLog::*;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (src, text) = (wide("rhyper"), wide(msg));
    unsafe {
        let h = RegisterEventSourceW(std::ptr::null(), src.as_ptr());
        if h.is_null() { return; }
        let strings = [text.as_ptr()];
        ReportEventW(h, if error { EVENTLOG_ERROR_TYPE } else { EVENTLOG_INFORMATION_TYPE }, 0, if error { 3 } else { 1 }, std::ptr::null_mut(), 1, 0, strings.as_ptr(), std::ptr::null());
        DeregisterEventSource(h);
    }
}

fn system32(file: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("System32").join(file)
}

fn health(store: &Store) -> Value {
    let vms = store.list();
    let running = vms.iter().filter(|(_, r)| *r).count();
    // shortcut: WHP is taken as available when its DLL is present (the optional feature installs it); call WHvGetCapability for certainty.
    let whp = system32("WinHvPlatform.dll").is_file();
    // the Hyper-V management service exists only while the Hyper-V role is installed
    let hyperv = std::process::Command::new("sc.exe").args(["query", "vmms"]).creation_flags(0x0800_0000).output().map(|o| o.status.success()).unwrap_or(false);
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_s": STARTED.get().map(|t| t.elapsed().as_secs()).unwrap_or(0),
        "vms_running": running,
        "vms_stopped": vms.len() - running,
        "whp_available": whp,
        "hyperv_enabled": hyperv,
        "warning": hyperv.then_some("The Hyper-V role (Microsoft-Hyper-V-Hypervisor, vmms) is enabled: Hyper-V and rhyper VMs share the hypervisor; Hyper-V's own VMs and settings are managed separately."),
        "openvmm": store.openvmm.display().to_string(),
        "openvmm_exists": store.openvmm.is_file(),
    })
}

/// Copies `src` into `dir` if it exists.
fn put(dir: &Path, name: &str, src: &Path) {
    if src.is_file() { let _ = std::fs::copy(src, dir.join(name)); }
}

/// Zips the daemon log, VM configs, switches and nodes (tokens redacted) into the runtime dir.
// Secrets (tokens, TLS key, host key, daemon.json) are never copied; nodes.json is rewritten without tokens.
fn diagnostics(store: &Store) -> Result<String, String> {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let stage = runtime_dir().join(format!("diagnostics-{secs}"));
    let zip = runtime_dir().join(format!("diagnostics-{secs}.zip"));
    std::fs::create_dir_all(stage.join("vms")).map_err(|e| e.to_string())?;
    let log = daemon_log();
    put(&stage, "daemon.log", &log);
    for i in 1..=KEEP { put(&stage, &format!("daemon.log.{i}"), Path::new(&format!("{}.{i}", log.display()))); }
    put(&stage, "switches.json", &runtime_dir().join("switches.json"));
    let nodes: Vec<Value> = crate::node::list().into_iter().map(|n| json!({ "name": n.name, "address": n.address, "fingerprint": n.fingerprint, "token": "<redacted>" })).collect();
    std::fs::write(stage.join("nodes.json"), serde_json::to_string_pretty(&nodes).unwrap()).map_err(|e| e.to_string())?;
    for (vm, _) in store.list() {
        std::fs::write(stage.join("vms").join(format!("{}.json", vm.name)), serde_json::to_string_pretty(&vm).unwrap()).map_err(|e| e.to_string())?;
    }
    std::fs::write(stage.join("health.json"), serde_json::to_string_pretty(&health(store)).unwrap()).map_err(|e| e.to_string())?;
    // no zip crate in the tree: PowerShell's Compress-Archive; paths are passed in the environment, not spliced into the script
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", "Compress-Archive -Path (Join-Path $env:RHYPER_DIAG_SRC '*') -DestinationPath $env:RHYPER_DIAG_ZIP -Force"])
        .env("RHYPER_DIAG_SRC", &stage).env("RHYPER_DIAG_ZIP", &zip)
        .creation_flags(0x0800_0000)
        .output().map_err(|e| format!("powershell: {e}"))?;
    let _ = std::fs::remove_dir_all(&stage);
    if !out.status.success() { return Err(format!("Compress-Archive failed: {}", String::from_utf8_lossy(&out.stderr).trim())); }
    Ok(zip.display().to_string())
}

/// Host tools, handled by the local daemon only.
pub fn call(store: &Store, tool: &str) -> Option<Result<String, String>> {
    Some(match tool {
        "host_health" => Ok(serde_json::to_string_pretty(&health(store)).unwrap()),
        "host_diagnostics" => diagnostics(store),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn rotate_keeps_three() {
        let d = std::env::temp_dir().join(format!("rhyper-rotate-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("x.log");
        for i in 0..5 {
            std::fs::write(&f, vec![b'0' + i; super::ROTATE_AT as usize]).unwrap();
            super::rotate(&f);
        }
        assert!(!f.exists());
        let first = |n: u32| std::fs::read(d.join(format!("x.log.{n}"))).unwrap()[0];
        assert_eq!((first(1), first(2), first(3)), (b'4', b'3', b'2'));
        assert!(!d.join("x.log.4").exists());
        std::fs::write(&f, b"small").unwrap();
        super::rotate(&f);
        assert!(f.exists());
        let _ = std::fs::remove_dir_all(d);
    }
}

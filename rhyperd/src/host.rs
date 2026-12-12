//! Host tools (local only): health, diagnostics bundle; and the daemon log and Windows Event Log.

use crate::daemon::runtime_dir;
use crate::vm::Store;
use serde_json::{json, Value};
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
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
    use windows_sys::Win32::System::SystemInformation::*;
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    unsafe { GlobalMemoryStatusEx(&mut m) };
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "cpu_percent": cpu_percent(),
        "memory_total_bytes": m.ullTotalPhys,
        "memory_avail_bytes": m.ullAvailPhys,
        "uptime_s": STARTED.get().map(|t| t.elapsed().as_secs()).unwrap_or(0),
        "vms_running": running,
        "vms_stopped": vms.len() - running,
        "whp_available": whp,
        "hyperv_enabled": hyperv,
        "warning": hyperv.then_some("The Hyper-V role (Microsoft-Hyper-V-Hypervisor, vmms) is enabled: Hyper-V and rhyper VMs share the hypervisor; Hyper-V's own VMs and settings are managed separately."),
        "openvmm": store.openvmm.display().to_string(),
        "openvmm_exists": store.openvmm.is_file(),
        "memory": memory(),
    })
}

/// Whole-host CPU busy % since the previous call (first call: since boot), from GetSystemTimes.
fn cpu_percent() -> f64 {
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::FILETIME;
    static LAST: Mutex<(u64, u64)> = Mutex::new((0, 0));
    let (mut idle, mut kernel, mut user): (FILETIME, FILETIME, FILETIME) = unsafe { std::mem::zeroed() };
    if unsafe { windows_sys::Win32::System::Threading::GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 { return 0.0; }
    let ft = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    let (i, t) = (ft(idle), ft(kernel) + ft(user)); // kernel time includes idle time
    let mut last = LAST.lock().unwrap();
    let (di, dt) = (i - last.0, t - last.1);
    *last = (i, t);
    if dt == 0 { 0.0 } else { ((dt - di.min(dt)) as f64 * 100.0 / dt as f64 * 10.0).round() / 10.0 }
}

/// Total and free bytes of the volume holding `dir`.
fn disk_space(dir: &Path) -> Option<(u64, u64)> {
    let dir = dir.ancestors().find(|p| p.is_dir())?; // a folder not created yet: its drive
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let (mut free, mut total) = (0u64, 0u64);
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) };
    (ok != 0).then_some((total, free))
}

/// host_storage: total and free space of the drives holding the VM store, vm_dir and disk_dir.
fn storage(store: &Store) -> Value {
    let s = settings();
    let locations: Vec<Value> = [("home", store.root.display().to_string()), ("vm_dir", s.vm_dir), ("disk_dir", s.disk_dir)].into_iter()
        .filter(|(_, p)| !p.is_empty())
        .map(|(k, p)| { let sp = disk_space(Path::new(&p)); json!({ "location": k, "path": p, "total_bytes": sp.map(|x| x.0), "free_bytes": sp.map(|x| x.1) }) })
        .collect();
    json!({ "locations": locations })
}

/// Host settings (host_settings tool), in the runtime dir.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct HostSettings {
    /// RAM kept for the host when starting VMs (MB).
    pub reserve_mb: u64,
    /// Folder for new VMs; empty: RHYPER_HOME.
    pub vm_dir: String,
    /// Folder for disk_create paths that are not absolute; empty: none.
    pub disk_dir: String,
}
impl Default for HostSettings { fn default() -> Self { HostSettings { reserve_mb: 2048, vm_dir: String::new(), disk_dir: String::new() } } }

fn settings_file() -> PathBuf { runtime_dir().join("host_settings.json") }

pub fn settings() -> HostSettings {
    std::fs::read_to_string(settings_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn set_settings(a: &Value) -> Result<String, String> {
    let mut v = serde_json::to_value(settings()).unwrap();
    for (k, val) in v.as_object_mut().unwrap().iter_mut() { if let Some(x) = a.get(k) { *val = x.clone(); } }
    let s: HostSettings = serde_json::from_value(v).map_err(|e| format!("invalid host settings: {e}"))?;
    if s.reserve_mb > 1_048_576 { return Err("reserve_mb must be 0-1048576".into()); }
    for d in [&s.vm_dir, &s.disk_dir] {
        if d.is_empty() { continue; }
        if !Path::new(d).is_absolute() { return Err(format!("{d}: give an absolute path")); }
        std::fs::create_dir_all(d).map_err(|e| format!("{d}: {e}"))?;
    }
    std::fs::create_dir_all(runtime_dir()).map_err(|e| e.to_string())?;
    std::fs::write(settings_file(), serde_json::to_string_pretty(&s).unwrap()).map_err(|e| e.to_string())?;
    Ok(serde_json::to_string_pretty(&s).unwrap())
}

/// Host physical memory and commit charge in MB (null if Windows cannot say).
fn memory() -> Value {
    use windows_sys::Win32::System::SystemInformation::*;
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 { return Value::Null; }
    let mb = |b: u64| b / (1024 * 1024);
    json!({ "total_mb": mb(m.ullTotalPhys), "available_mb": mb(m.ullAvailPhys), "commit_limit_mb": mb(m.ullTotalPageFile), "committed_mb": mb(m.ullTotalPageFile - m.ullAvailPageFile) })
}

/// Available physical memory of the host, in MB.
pub fn avail_mb() -> u64 {
    use windows_sys::Win32::System::SystemInformation::*;
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 { return u64::MAX / 2; } // unknown: do not block starts
    m.ullAvailPhys / (1024 * 1024)
}

/// `[wsl2] memory=` from a .wslconfig, in MB ("8GB", "4096MB", plain bytes).
pub fn wslconfig_memory_mb(s: &str) -> Option<u64> {
    let mut wsl2 = false;
    for l in s.lines().map(str::trim) {
        if l.starts_with('[') { wsl2 = l.eq_ignore_ascii_case("[wsl2]"); continue; }
        let Some((k, v)) = l.split_once('=') else { continue };
        if !wsl2 || !k.trim().eq_ignore_ascii_case("memory") { continue; }
        let v = v.split('#').next().unwrap().trim().to_ascii_uppercase();
        let num = |suf: &str| v.strip_suffix(suf).and_then(|n| n.trim().parse::<f64>().ok());
        return num("GB").or(num("G")).map(|n| n * 1024.0).or(num("MB").or(num("M"))).or(num("KB").map(|n| n / 1024.0))
            .or(v.parse::<f64>().ok().map(|n| n / 1048576.0)).map(|n| n as u64);
    }
    None
}

/// The host reserve plus WSL's configured memory while WSL runs.
// shortcut: counts .wslconfig's limit, not WSL's actual use; read vmmemWSL's working set if that proves too strict.
pub fn reserve_mb() -> u64 {
    // RHYPER_WSL_RESERVE_MB replaces the WSL term (tests: 0, so a running distro does not block their VMs)
    let fixed = std::env::var("RHYPER_WSL_RESERVE_MB").ok().and_then(|v| v.parse().ok());
    let wsl = fixed.or_else(|| std::env::var_os("USERPROFILE").and_then(|h| std::fs::read_to_string(PathBuf::from(h).join(".wslconfig")).ok())
        .and_then(|s| wslconfig_memory_mb(&s))
        .filter(|_| crate::wsl::running())).unwrap_or(0);
    settings().reserve_mb + wsl
}

/// Whether WHP lets a partition enable nested virtualization; None: WHP not available.
pub fn nested_supported() -> Option<bool> {
    use windows_sys::Win32::System::Hypervisor::*;
    use windows_sys::Win32::System::LibraryLoader::*;
    // loaded at run time, so rhyperd still starts on hosts without WHP
    unsafe {
        let lib = LoadLibraryW("WinHvPlatform.dll\0".encode_utf16().collect::<Vec<_>>().as_ptr());
        if lib.is_null() { return None; }
        let create: unsafe extern "system" fn(*mut WHV_PARTITION_HANDLE) -> i32 = std::mem::transmute(GetProcAddress(lib, c"WHvCreatePartition".as_ptr().cast())?);
        let set: unsafe extern "system" fn(WHV_PARTITION_HANDLE, WHV_PARTITION_PROPERTY_CODE, *const core::ffi::c_void, u32) -> i32 = std::mem::transmute(GetProcAddress(lib, c"WHvSetPartitionProperty".as_ptr().cast())?);
        let delete: unsafe extern "system" fn(WHV_PARTITION_HANDLE) -> i32 = std::mem::transmute(GetProcAddress(lib, c"WHvDeletePartition".as_ptr().cast())?);
        let mut h: WHV_PARTITION_HANDLE = 0;
        if create(&mut h) < 0 { return None; }
        let on: i32 = 1;
        let ok = set(h, WHvPartitionPropertyCodeNestedVirtualization, (&on as *const i32).cast(), 4) >= 0;
        delete(h);
        Some(ok)
    }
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
pub fn call(store: &Store, tool: &str, a: &Value) -> Option<Result<String, String>> {
    Some(match tool {
        "host_settings" => set_settings(a),
        "host_health" => Ok(serde_json::to_string_pretty(&health(store)).unwrap()),
        "host_diagnostics" => diagnostics(store),
        "host_storage" => Ok(serde_json::to_string_pretty(&storage(store)).unwrap()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn wslconfig() {
        let m = super::wslconfig_memory_mb;
        assert_eq!(m("[wsl2]\nmemory=8GB\n"), Some(8192));
        assert_eq!(m("[user]\nmemory=8GB\n[wsl2]\nprocessors=2\nmemory = 4096MB # comment\n"), Some(4096));
        assert_eq!(m("[wsl2]\nswap=8GB\n"), None);
        assert_eq!(m("[experimental]\nmemory=2GB\n"), None);
    }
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

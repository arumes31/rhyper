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
    static LOG: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // one record per line: a message with line breaks (an error text from a client) cannot forge log lines
    let msg = &msg.replace('\r', "\\r").replace('\n', "\\n");
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    {
        let _g = crate::vm::lock(&LOG);
        rotate(&daemon_log());
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(daemon_log()) {
            let _ = writeln!(f, "{secs} {} {msg}", if error { "ERROR" } else { "INFO" });
        }
    }
    // An unregistered source still logs (Event Viewer shows a generic "description not found" text around msg);
    // registering it needs admin rights, so it is left to an installer.
    use windows_sys::Win32::System::EventLog::*;
    let (src, text) = (crate::wide("rhyper"), crate::wide(msg));
    unsafe {
        let h = RegisterEventSourceW(std::ptr::null(), src.as_ptr());
        if h.is_null() { return; }
        let strings = [text.as_ptr()];
        ReportEventW(h, if error { EVENTLOG_ERROR_TYPE } else { EVENTLOG_INFORMATION_TYPE }, 0, if error { 3 } else { 1 }, std::ptr::null_mut(), 1, 0, strings.as_ptr(), std::ptr::null());
        DeregisterEventSource(h);
    }
}

use crate::system32;

fn memory_status() -> Option<windows_sys::Win32::System::SystemInformation::MEMORYSTATUSEX> {
    use windows_sys::Win32::System::SystemInformation::*;
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some(m)
}

fn health(store: &Store) -> Value {
    let vms = store.list();
    let running = vms.iter().filter(|(_, r)| *r).count();
    // shortcut: WHP is taken as available when its DLL is present (the optional feature installs it); call WHvGetCapability for certainty.
    let whp = system32("WinHvPlatform.dll").is_file();
    // the Hyper-V management service exists only while the Hyper-V role is installed
    let hyperv = service_exists("vmms");
    let mem = memory_status();
    let mb = |b: u64| b / (1024 * 1024);
    let mem_json = mem.map(|m| json!({
        "total_mb": mb(m.ullTotalPhys),
        "available_mb": mb(m.ullAvailPhys),
        "commit_limit_mb": mb(m.ullTotalPageFile),
        "committed_mb": mb(m.ullTotalPageFile.saturating_sub(m.ullAvailPageFile)),
    })).unwrap_or(Value::Null);
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "cpu_percent": cpu_percent(),
        "memory_total_bytes": mem.map(|m| m.ullTotalPhys).unwrap_or(0),
        "memory_avail_bytes": mem.map(|m| m.ullAvailPhys).unwrap_or(0),
        "uptime_s": STARTED.get().map(|t| t.elapsed().as_secs()).unwrap_or(0),
        "vms_running": running,
        "vms_stopped": vms.len() - running,
        "whp_available": whp,
        "hyperv_enabled": hyperv,
        "warning": hyperv.then_some("The Hyper-V role (Microsoft-Hyper-V-Hypervisor, vmms) is enabled: Hyper-V and rhyper VMs share the hypervisor; Hyper-V's own VMs and settings are managed separately."),
        "openvmm": store.openvmm.display().to_string(),
        "openvmm_exists": store.openvmm.is_file(),
        "memory": mem_json,
    })
}

/// Whether a Windows service is installed (asked of the service control manager, no process spawned).
fn service_exists(name: &str) -> bool {
    use windows_sys::Win32::System::Services::*;
    let n = crate::wide(name);
    // SAFETY: plain SCM calls; every handle opened here is closed before returning
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() { return false; }
        let svc = OpenServiceW(scm, n.as_ptr(), SERVICE_QUERY_STATUS);
        let found = !svc.is_null();
        if found { CloseServiceHandle(svc); }
        CloseServiceHandle(scm);
        found
    }
}

/// Whole-host CPU busy % since the previous call (first call: since boot), from GetSystemTimes.
fn cpu_percent() -> f64 {
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::FILETIME;
    static LAST: Mutex<(u64, u64)> = Mutex::new((0, 0));
    let mut last = crate::vm::lock(&LAST);
    let (mut idle, mut kernel, mut user): (FILETIME, FILETIME, FILETIME) = unsafe { std::mem::zeroed() };
    if unsafe { windows_sys::Win32::System::Threading::GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 { return 0.0; }
    let ft = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    let (i, t) = (ft(idle), ft(kernel).saturating_add(ft(user))); // kernel time includes idle time
    let (di, dt) = (i.saturating_sub(last.0), t.saturating_sub(last.1));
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
    /// More folders whose files remote nodes' clients may use (ISOs, images); the VM store, vm_dir and disk_dir always count.
    pub remote_roots: Vec<String>,
}
impl Default for HostSettings { fn default() -> Self { HostSettings { reserve_mb: 2048, vm_dir: String::new(), disk_dir: String::new(), remote_roots: Vec::new() } } }

fn settings_file() -> PathBuf { runtime_dir().join("host_settings.json") }

fn load_settings() -> Result<HostSettings, String> {
    match std::fs::read_to_string(settings_file()) {
        Ok(s) => serde_json::from_str(&s).map_err(|e| format!("host_settings.json: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HostSettings::default()),
        Err(e) => Err(format!("host_settings.json: {e}")),
    }
}

pub fn settings() -> HostSettings {
    load_settings().unwrap_or_default()
}

fn is_local_abs_disk(p: &Path) -> bool {
    use std::path::{Component, Prefix};
    p.is_absolute() && matches!(p.components().next(), Some(Component::Prefix(pre)) if matches!(pre.kind(), Prefix::Disk(_)))
}

fn set_settings(store: &Store, a: &Value) -> Result<String, String> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = crate::vm::lock(&LOCK);
    let cur = load_settings()?;
    let old = cur.vm_dir.clone();
    let mut v = serde_json::to_value(cur).unwrap();
    for (k, val) in v.as_object_mut().unwrap().iter_mut() { if let Some(x) = a.get(k) { *val = x.clone(); } }
    let s: HostSettings = serde_json::from_value(v).map_err(|e| format!("invalid host settings: {e}"))?;
    if s.reserve_mb > 1_048_576 { return Err("reserve_mb must be 0-1048576".into()); }
    for d in s.remote_roots.iter() {
        let p = Path::new(d);
        if !is_local_abs_disk(p) || !p.is_dir() { return Err(format!("remote_roots: {d} must be an existing local folder")); }
    }
    // the daemon finds VMs in RHYPER_HOME and the current vm_dir only: VMs left in the old folder would vanish
    // from every tool, running ones included
    // RHYPER_HOME is searched whatever vm_dir says; a folder that is gone (or whose drive is away) is not
    // checked, or vm_dir could never be changed again; one that is there but cannot be read may hold VMs
    // shortcut: a vm_create that runs at this very moment can still land in the old folder; a store-wide lock if that ever happens
    if !old.is_empty() && Path::new(&old) != Path::new(&s.vm_dir) && Path::new(&old) != store.root && Path::new(&old).exists() {
        let left: Vec<String> = std::fs::read_dir(&old).map_err(|e| format!("vm_dir {old} cannot be checked for VMs: {e}"))?.flatten().filter(|e| e.path().join("vm.json").is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        if !left.is_empty() { return Err(format!("vm_dir {old} still holds VMs ({}): delete them or move their folders to the VM store first", left.join(", "))); }
    }
    for d in [&s.vm_dir, &s.disk_dir] {
        if d.is_empty() { continue; }
        if !is_local_abs_disk(Path::new(d)) { return Err(format!("{d}: give an absolute local path")); }
        std::fs::create_dir_all(d).map_err(|e| format!("{d}: {e}"))?;
    }
    std::fs::create_dir_all(runtime_dir()).map_err(|e| e.to_string())?;
    crate::write_atomic(&settings_file(), serde_json::to_string_pretty(&s).unwrap().as_bytes()).map_err(|e| e.to_string())?;
    Ok(serde_json::to_string_pretty(&s).unwrap())
}

/// Available physical memory of the host, in MB.
pub fn avail_mb() -> u64 {
    memory_status().map(|m| m.ullAvailPhys / (1024 * 1024)).unwrap_or(u64::MAX / 2) // unknown: do not block starts
}

/// The host reserve (host_settings reserve_mb). WSL's memory is not added: what its VM uses now is already
/// missing from the host's available memory, and its configured maximum (.wslconfig) is no real demand.
pub fn reserve_mb() -> u64 {
    settings().reserve_mb
}

/// Whether WHP lets a partition enable nested virtualization; None: WHP not available.
pub fn nested_supported() -> Option<bool> {
    use windows_sys::Win32::System::Hypervisor::*;
    use windows_sys::Win32::System::LibraryLoader::*;
    type Create = unsafe extern "system" fn(*mut WHV_PARTITION_HANDLE) -> i32;
    type Set = unsafe extern "system" fn(WHV_PARTITION_HANDLE, WHV_PARTITION_PROPERTY_CODE, *const core::ffi::c_void, u32) -> i32;
    type Delete = unsafe extern "system" fn(WHV_PARTITION_HANDLE) -> i32;
    // loaded at run time (from System32 only), so rhyperd still starts on hosts without WHP
    let name: Vec<u16> = "WinHvPlatform.dll\0".encode_utf16().collect();
    // SAFETY: the library stays loaded until FreeLibrary below, after the last call through its functions; each
    // function pointer is cast to the signature WinHvPlatform.h declares for that export
    unsafe {
        let lib = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if lib.is_null() { return None; }
        let r = (|| {
            let create: Create = std::mem::transmute::<_, Create>(GetProcAddress(lib, c"WHvCreatePartition".as_ptr().cast())?);
            let set: Set = std::mem::transmute::<_, Set>(GetProcAddress(lib, c"WHvSetPartitionProperty".as_ptr().cast())?);
            let delete: Delete = std::mem::transmute::<_, Delete>(GetProcAddress(lib, c"WHvDeletePartition".as_ptr().cast())?);
            let mut h: WHV_PARTITION_HANDLE = 0;
            if create(&mut h) < 0 { return None; }
            let on: i32 = 1;
            let ok = set(h, WHvPartitionPropertyCodeNestedVirtualization, (&on as *const i32).cast(), 4) >= 0;
            delete(h);
            Some(ok)
        })();
        windows_sys::Win32::Foundation::FreeLibrary(lib);
        r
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
    // pid and a counter keep two calls in the same second apart
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let tag = format!("{secs}-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let stage = runtime_dir().join(format!("diagnostics-{tag}"));
    let zip = runtime_dir().join(format!("diagnostics-{tag}.zip"));
    std::fs::create_dir_all(stage.join("vms")).map_err(|e| e.to_string())?;
    struct Clean<'a>(&'a Path);
    impl Drop for Clean<'_> { fn drop(&mut self) { let _ = std::fs::remove_dir_all(self.0); } }
    let _clean = Clean(&stage);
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
    // no zip crate in the tree: PowerShell's Compress-Archive; paths are passed in the environment and -LiteralPath avoids wildcard issues
    let out = std::process::Command::new(crate::system32("WindowsPowerShell\\v1.0\\powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-Command", "Get-ChildItem -LiteralPath $env:RHYPER_DIAG_SRC | Compress-Archive -DestinationPath $env:RHYPER_DIAG_ZIP -Force"])
        .env("RHYPER_DIAG_SRC", &stage).env("RHYPER_DIAG_ZIP", &zip)
        .creation_flags(crate::CREATE_NO_WINDOW)
        .output().map_err(|e| format!("powershell: {e}"))?;
    if !out.status.success() { return Err(format!("Compress-Archive failed: {}", String::from_utf8_lossy(&out.stderr).trim())); }
    Ok(zip.display().to_string())
}

/// Host tools, handled by the local daemon only.
pub fn call(store: &Store, tool: &str, a: &Value) -> Option<Result<String, String>> {
    Some(match tool {
        "host_settings" => set_settings(store, a),
        "host_health" => Ok(serde_json::to_string_pretty(&health(store)).unwrap()),
        "host_diagnostics" => diagnostics(store),
        "host_storage" => Ok(serde_json::to_string_pretty(&storage(store)).unwrap()),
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

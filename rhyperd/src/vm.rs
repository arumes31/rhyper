//! VM definitions on disk and their OpenVMM processes.

use serde::{Deserialize, Serialize};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::collections::HashMap;
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};

/// Locks a static map, also after a panic in another thread poisoned it (the maps stay consistent: every
/// update is a single insert or remove).
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

/// One lock per VM name, held by every operation that changes a VM (create, start, stop, configure, checkpoint,
/// clone, delete, installs), so two clients cannot, say, start the same VM twice or delete it while it boots.
static OPS: Mutex<Option<HashMap<String, Arc<Mutex<()>>>>> = Mutex::new(None);

/// The operation lock of VM `name`; hold `.lock()` on it for the operation.
pub fn op_lock(name: &str) -> Arc<Mutex<()>> {
    lock(&OPS).get_or_insert_with(HashMap::new).entry(name.to_string()).or_default().clone()
}


/// Every running VM's OpenVMM process, by name: started by this daemon or adopted from an earlier one.
static VMS: Mutex<Option<HashMap<String, Proc>>> = Mutex::new(None);

/// An OpenVMM process. OpenVMM stops the VM when its console input (stdin) closes, so it also inherits a
/// write end of its own stdin pipe: the VM outlives the daemon, and a restarted daemon duplicates that
/// handle out of the process to drive the console again (pause/resume).
pub(crate) struct Proc {
    h: std::os::windows::io::OwnedHandle,
    pid: u32,
    stdin: Option<fs::File>,
}

impl Proc {
    fn raw(&self) -> windows_sys::Win32::Foundation::HANDLE {
        use std::os::windows::io::AsRawHandle;
        self.h.as_raw_handle() as _
    }
    fn alive(&self) -> bool {
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        unsafe { WaitForSingleObject(self.raw(), 0) == windows_sys::Win32::Foundation::WAIT_TIMEOUT }
    }
    fn kill(&self) {
        use windows_sys::Win32::System::Threading::{TerminateProcess, WaitForSingleObject};
        unsafe { TerminateProcess(self.raw(), 1); WaitForSingleObject(self.raw(), 10_000); }
    }
    /// Creation time (FILETIME ticks): with the pid it identifies the process across pid reuse.
    fn created(&self) -> Option<u64> {
        use windows_sys::Win32::Foundation::FILETIME;
        let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut c, mut a, mut b, mut d) = (z, z, z, z);
        if unsafe { windows_sys::Win32::System::Threading::GetProcessTimes(self.raw(), &mut c, &mut a, &mut b, &mut d) } == 0 { return None; }
        Some((c.dwHighDateTime as u64) << 32 | c.dwLowDateTime as u64)
    }
    /// Re-opens a VM's OpenVMM process after a daemon restart; None when it is gone (or the pid was reused).
    fn adopt(run: &RunState, pid: u32) -> Option<Proc> {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS};
        use windows_sys::Win32::System::Threading::*;
        if run.created == 0 { return None; }
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_DUP_HANDLE | PROCESS_VM_READ | PROCESS_QUERY_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid) };
        if h.is_null() { return None; }
        let mut p = Proc { h: unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(h as _) }, pid, stdin: None };
        if !p.alive() || p.created() != Some(run.created) { return None; }
        let mut dup = std::ptr::null_mut();
        if unsafe { DuplicateHandle(h, run.stdin_handle as _, GetCurrentProcess(), &mut dup, 0, 0, DUPLICATE_SAME_ACCESS) } != 0 {
            p.stdin = Some(unsafe { fs::File::from_raw_handle(dup as _) });
        }
        Some(p)
    }
}

/// What a restarted daemon needs to adopt a running VM (kept in vm.json beside its pid).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct RunState {
    /// OpenVMM's creation time (FILETIME ticks).
    pub created: u64,
    /// OpenVMM's own handle value of its inherited stdin write end.
    pub stdin_handle: u64,
    /// The guest agent's serial port (agent VMs).
    #[serde(default)]
    pub agent_port: Option<u16>,
    /// Paused through vm_pause: a restarted daemon must know, or vm_resume refuses a frozen VM.
    #[serde(default)]
    pub paused: bool,
    /// Memory hot-add: the RAM the VM booted with (MB) and its ceiling. memory_mb above boot_mb is hot-added.
    #[serde(default)]
    pub boot_mb: u32,
    #[serde(default)]
    pub max_memory_mb: u32,
}
/// OpenVMM's inspect name of the hot-add device on the root port `rc0:mem0` (start_once).
const VIRTIO_MEM: &str = "pcie:mem0-virtio";

/// VM memory in MB, and with hot-add (max > 0) its ceiling: virtio-mem plugs 2 MB blocks above the boot RAM.
pub(crate) fn memory_ok(memory_mb: u32, max: u32) -> Result<(), String> {
    if !(128..=1_048_576).contains(&memory_mb) { return Err("memory_mb must be 128-1048576".into()); }
    if max == 0 { return Ok(()); }
    if max < memory_mb || max > 1_048_576 { return Err(format!("max_memory_mb must be at least memory_mb ({memory_mb}) and at most 1048576")); }
    if !memory_mb.is_multiple_of(2) || !max.is_multiple_of(2) { return Err("with max_memory_mb, memory_mb and max_memory_mb must be even (2 MB blocks)".into()); }
    Ok(())
}

/// Agent serial port and open connection of each running VM that has the agent.
static AGENTS: Mutex<Option<HashMap<String, (u16, Option<crate::agent::AgentConn>)>>> = Mutex::new(None);

/// Newest copy of a Windows component file in the component store (WinSxS), by folder version.
// shortcut: relies on Windows keeping Hyper-V's payload after the role is removed; ship the ROMs with an installer if that changes.
fn winsxs(prefix: &str, file: &str) -> Option<String> {
    // cached: WinSxS holds thousands of folders, and these files change only with Windows updates
    static CACHE: Mutex<Option<HashMap<String, Option<String>>>> = Mutex::new(None);
    let key = format!("{prefix}|{file}");
    if let Some(v) = lock(&CACHE).as_ref().and_then(|c| c.get(&key)) { return v.clone(); }
    let v = winsxs_scan(prefix, file);
    lock(&CACHE).get_or_insert_with(HashMap::new).insert(key, v.clone());
    v
}

fn winsxs_scan(prefix: &str, file: &str) -> Option<String> {
    let dir = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("WinSxS");
    let ver = |n: &str| n.split('_').nth(3).map(|v| v.split('.').map(|x| x.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>()).unwrap_or_default();
    fs::read_dir(dir).ok()?.flatten()
        .filter_map(|e| { let n = e.file_name().into_string().ok()?; (n.starts_with(prefix) && e.path().join(file).is_file()).then_some(n) })
        .max_by_key(|n| ver(n))
        .map(|n| PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("WinSxS").join(n).join(file).display().to_string())
}

/// VMs paused through OpenVMM's console (its REPL).
/// name -> (last refresh, IPs, refresh running)
static IPS: Mutex<Option<HashMap<String, (Option<std::time::Instant>, Vec<String>, bool)>>> = Mutex::new(None);
static AGENT_CALLS: std::sync::LazyLock<Mutex<HashMap<String, std::sync::Arc<Mutex<()>>>>> = std::sync::LazyLock::new(Default::default);
static PAUSED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Marker file in a VM's folder while a live checkpoint has the VM paused, so a restarted daemon resumes it; holds
/// the path of the file being written (empty once it is complete). vm_pause's own pause is kept in vm.json.
const CHECKPOINTING: &str = "checkpointing";
/// A checkpoint's name from its file name: `<cp>.chunks`, or `<cp>.disk` (older full copies).
fn cp_name(file: &str) -> Option<&str> { file.strip_suffix(".chunks").or_else(|| file.strip_suffix(".disk")) }


/// Folders new_dir made for VMs that create() has not seen yet: create() fills only these, or one it makes itself.
static NEW_DIRS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub fn paused(name: &str) -> bool { lock(&PAUSED).iter().any(|n| n == name) }

/// OpenVMM keeps running after its guest powers off; end it then, so the VM reads as stopped.
/// The log is tailed from where the last look ended, and nothing slow runs under the VMS lock.
fn watch_for_halt(store: &Store, name: String, log: PathBuf, pid: u32) {
    let store = Store { root: store.root.clone(), openvmm: store.openvmm.clone() };
    std::thread::spawn(move || {
        let (mut pos, mut tail) = (0u64, String::new());
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            let dead = {
                let mut g = lock(&VMS);
                let map = g.get_or_insert_with(HashMap::new);
                let Some(child) = map.get(&name) else { return };
                if child.pid != pid { return; } // restarted
                !child.alive()
            };
            if dead {
                let op = op_lock(&name);
                let _og = lock(&op);
                let removed = {
                    let mut g = lock(&VMS);
                    let map = g.get_or_insert_with(HashMap::new);
                    if map.get(&name).is_some_and(|c| c.pid == pid && !c.alive()) { map.remove(&name).is_some() } else { false }
                };
                if removed { store.stopped_if(&name, Some(pid)); }
                return;
            }
            if let Ok(mut f) = fs::File::open(&log) {
                use std::io::{Read, Seek, SeekFrom};
                let len = f.metadata().map(|m| m.len()).unwrap_or(0);
                if len < pos { pos = 0; tail.clear(); } // rotated
                let mut b = Vec::new();
                if f.seek(SeekFrom::Start(pos)).is_ok() && f.take(4 << 20).read_to_end(&mut b).is_ok() {
                    pos += b.len() as u64;
                    tail.push_str(&String::from_utf8_lossy(&b));
                }
            }
            let complete = tail.rfind('\n').map(|i| i + 1).unwrap_or(0);
            let lines: String = tail.drain(..complete).collect();
            if !halted(&lines) { continue; }
            let op = op_lock(&name);
            let _og = lock(&op);
            let child = {
                let mut g = lock(&VMS);
                let map = g.get_or_insert_with(HashMap::new);
                if map.get(&name).is_none_or(|c| c.pid != pid) { return; }
                map.remove(&name)
            };
            if let Some(c) = child { c.kill(); }
            crate::host::event(false, &format!("VM {name}: guest powered off"));
            store.stopped_if(&name, Some(pid));
            return;
        }
    });
}

/// The guest stays halted: OpenVMM's vm_controller logs "guest halted" on every halt event, reboots included,
/// and its REPL logs "guest halted" again only when the VM stays stopped (halt action, or a reset that failed).
fn halted(log: &str) -> bool {
    log.lines().any(|l| l.contains("guest halted") && !l.contains("vm_controller"))
}

/// Running VMs' names (one VMS lock for a whole listing); exited processes are dropped.
fn running_set() -> std::collections::HashSet<String> {
    let mut g = lock(&VMS);
    let map = g.get_or_insert_with(HashMap::new);
    map.retain(|_, p| p.alive());
    map.keys().cloned().collect()
}

/// True while the OpenVMM process this daemon started for `name` has not exited.
pub fn running(name: &str) -> bool {
    let mut g = lock(&VMS);
    let map = g.get_or_insert_with(HashMap::new);
    match map.get(name).map(Proc::alive) {
        Some(true) => true,
        Some(_) => { map.remove(name); false }
        None => false,
    }
}

/// Last CPU-time sample of each running VM's OpenVMM process: (pid, CPU time in 100 ns, when, last percentage).
// per VM: the processes counted (OpenVMM pid, then its workers'), their CPU time, when, and the last percentage
static CPU: Mutex<Option<HashMap<String, (Vec<u32>, u64, std::time::Instant, Option<f64>)>>> = Mutex::new(None);

/// Working set (bytes), uptime (seconds) and CPU % of a running VM: its OpenVMM process and that process's
/// children (the `vm` worker holds the guest's RAM and runs its processors; `vnc` and `tpm` are small).
/// CPU % is their CPU time since the previous call, per virtual processor (100 = all `cpus` busy);
/// None on the first sample of a VM start.
pub fn process_stats(name: &str, cpus: u32) -> Option<(u64, u64, Option<f64>)> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let ft = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    // (working set, kernel + user time, creation time) of one process
    let one = |h| -> Option<(u64, u64, u64)> {
        let mut pmc: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        // SAFETY: h is a live process handle
        if unsafe { K32GetProcessMemoryInfo(h, &mut pmc, pmc.cb) } == 0 { return None; }
        let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut a, mut kernel, mut user) = (z, z, z, z);
        if unsafe { GetProcessTimes(h, &mut created, &mut a, &mut kernel, &mut user) } == 0 { return Some((pmc.WorkingSetSize as u64, 0, 0)); }
        Some((pmc.WorkingSetSize as u64, ft(kernel) + ft(user), ft(created)))
    };
    let g = lock(&VMS);
    let child = g.as_ref()?.get(name)?;
    let pid = child.pid;
    let (mut ws, mut cpu, created) = one(child.raw())?;
    drop(g);
    let mut members = vec![pid];
    for c in child_pids(pid) {
        // SAFETY: plain query handle, closed below
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, c) };
        if h.is_null() { continue; }
        // a reused pid of a process older than ours is not our child
        if let Some((w, t, born)) = one(h) { if born >= created { ws += w; cpu += t; members.push(c); } }
        unsafe { CloseHandle(h) };
    }
    // FILETIME: 100 ns ticks since 1601
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let up = if created == 0 { 0 } else { now.saturating_sub((created / 10_000_000).saturating_sub(11_644_473_600)) };
    let t = std::time::Instant::now();
    let mut samples = lock(&CPU);
    let map = samples.get_or_insert_with(HashMap::new);
    members[1..].sort_unstable();
    // another set of processes than last time (a worker came or went, or one could not be read): its CPU time is no baseline
    let pct = match map.get(name).filter(|e| e.0 == members) {
        // several clients poll vm_list: very close calls reuse the last value instead of a noisy short interval
        Some(&(_, _, at, last)) if t.duration_since(at).as_millis() < 500 => return Some((ws, up, last)),
        Some(&(_, c, at, _)) => {
            let wall = t.duration_since(at).as_nanos() as f64 / 100.0 * cpus.max(1) as f64;
            Some((cpu.saturating_sub(c) as f64 / wall * 100.0).clamp(0.0, 100.0))
        }
        _ => None,
    };
    map.insert(name.to_string(), (members, cpu, t, pct));
    Some((ws, up, pct.map(|p| (p * 10.0).round() / 10.0)))
}

/// Process ids whose parent is `pid`. One snapshot of all processes serves every VM for a second:
/// vm_list asks for each VM, and several clients poll it.
fn child_pids(pid: u32) -> Vec<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    static SNAP: Mutex<Option<(std::time::Instant, HashMap<u32, Vec<u32>>)>> = Mutex::new(None);
    let mut g = lock(&SNAP);
    if g.as_ref().is_none_or(|(at, _)| at.elapsed().as_millis() >= 1000) {
        let mut m: HashMap<u32, Vec<u32>> = HashMap::new();
        // SAFETY: snapshot handle checked and closed; the entry is sized as the API requires
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE { return vec![]; }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut e) != 0;
            while ok {
                if e.th32ParentProcessID != e.th32ProcessID { m.entry(e.th32ParentProcessID).or_default().push(e.th32ProcessID); }
                ok = Process32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
        }
        *g = Some((std::time::Instant::now(), m));
    }
    g.as_ref().and_then(|(_, m)| m.get(&pid).cloned()).unwrap_or_default()
}

use crate::CREATE_NO_WINDOW;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[derive(Default)]
pub struct VmConfig {
    pub name: String,
    pub cpus: u32,
    pub memory_mb: u32,
    /// Linux direct boot.
    pub kernel: Option<String>,
    pub initrd: Option<String>,
    #[serde(default)]
    pub cmdline: String,
    /// UEFI boot from a VHD/VHDX.
    pub disk: Option<String>,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunState>,
    /// The rhyper guest agent: injected into the initrd for Linux direct boot; for firmware-booted
    /// guests installed in the guest (vm_agent_install). Either way it talks on COM2.
    #[serde(default)]
    pub agent: bool,
    #[serde(flatten)]
    pub settings: Settings,
}

/// The Hyper-V-style settings OpenVMM can apply (see `vm_configure`).
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// "uefi" (Generation 2, default for disk boot) or "bios" (Generation 1, PC/AT).
    pub firmware: String,
    pub secure_boot: bool,
    /// "windows" or "uefi-ca" (Secure Boot template).
    pub secure_boot_template: String,
    pub tpm: bool,
    pub nested_virt: bool,
    /// nested_virt Linux: the boot disk also on virtio-blk. Linux's ata_piix ignores IDE disks under Hyper-V's BIOS
    /// (it expects storvsc over VMBus), so the BIOS boots from IDE and Linux mounts the same disk over virtio-blk.
    /// Windows has no inbox virtio-blk driver and stays on IDE.
    pub virtio_root: bool,
    /// More hard disks and DVD drives (ISO files).
    pub drives: Vec<Drive>,
    /// A network adapter on rhyper's NAT (user-mode, outbound plus port forwards).
    pub network: bool,
    /// A network adapter on this rhyper virtual switch (switch_create); empty: none.
    pub switch: String,
    /// Static MAC address of the VM's adapter (the switch one if set, else the NAT one); empty: dynamic.
    pub mac: String,
    /// Port forwards from the host into the guest, e.g. "tcp::2222-:22".
    pub port_forwards: Vec<String>,
    /// Graphical console over VNC on this port (127.0.0.1); none: no video device.
    pub vnc_port: Option<u16>,
    /// The only display resolution the guest's Hyper-V video driver is offered (one of DISPLAY_RESOLUTIONS); empty:
    /// OpenVMM's default (1024x768, 1280x1024 selectable in the guest). The UEFI firmware's own screens stay 1024x768.
    pub display_resolution: String,
    /// BIOS boot order, from optical, hdd, net, floppy.
    pub boot_order: Vec<String>,
    /// Start this VM when the rhyper daemon starts (automatic start action).
    pub auto_start: bool,
    /// "reset" (default) or "halt" when the guest asks to reboot.
    pub on_guest_reset: String,
    /// SMBIOS (DMI) system identity; empty: OpenVMM's default.
    pub smbios_manufacturer: String,
    pub smbios_product: String,
    pub smbios_serial: String,
    /// GUID like 12345678-9abc-def0-1234-56789abcdef0, or "random".
    pub smbios_uuid: String,
    pub notes: String,
    /// SMT (hyperthreading) topology: "auto" (default), "force" or "off".
    pub smt: String,
    /// Virtual processors per socket; none: OpenVMM's default (one socket).
    pub vps_per_socket: Option<u32>,
    /// Hyper-V guest watchdog device (ACPI WDAT), and "reset" (default) or "halt" when it fires.
    pub guest_watchdog: bool,
    pub on_guest_watchdog: String,
    /// "halt" (default) or "reset" when the guest triple-faults, and where to write a .vmrs dump first.
    pub on_guest_crash: String,
    pub crash_dump_path: String,
    /// "halt" (default: the VM turns off) or "reset" when the guest powers off.
    pub on_guest_shutdown: String,
    /// Let the guest hibernate (UEFI or BIOS firmware).
    pub hibernation: bool,
    /// virtio entropy device (/dev/hwrng).
    pub virtio_rng: bool,
    /// UEFI: power off instead of showing the boot manager frontpage when nothing boots.
    pub disable_frontpage: bool,
    /// UEFI: network boot (PXE over IPv4) from the switch adapter, then the disks and DVDs. NVRAM is not kept between
    /// starts, so every start tries the network first again: turn it off once the guest is installed.
    pub pxe: bool,
    /// UEFI console: "default", "com1", "com2" or "none".
    pub uefi_console: String,
    /// Auto-start VMs start in ascending start_order (then by name), each after its auto_start_delay_s.
    pub start_order: u32,
    pub auto_start_delay_s: u32,
    /// When the daemon stops: "turn_off" (default) or "shut_down" (through the guest agent, then turn off).
    pub auto_stop_action: String,
    /// Memory hot-add: memory_mb may grow up to this (MB) while the VM runs; 0: off. The host commits it all at
    /// start, and the guest needs a virtio-mem driver (Linux 5.8+, Windows: virtio-win's viomem).
    pub max_memory_mb: u32,
    /// Free labels for grouping and filtering in the UI, e.g. "prod", "web".
    pub tags: Vec<String>,
    /// Inventory folder, "/" between levels, e.g. "Production/Web"; empty: none.
    pub folder: String,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(default)]
pub struct Drive {
    pub path: String,
    pub dvd: bool,
    pub read_only: bool,
    /// "scsi" (default) or "nvme" (OpenVMM --nvme; UEFI and Linux VMs).
    pub bus: String,
}

/// Resolutions that fit OpenVMM's 8 MiB framebuffer at 32 bpp.
pub const DISPLAY_RESOLUTIONS: &[&str] = &["1024x768", "1280x720", "1280x1024", "1600x900", "1920x1080"];

impl Settings {
    /// Whether the boot disk is mirrored on virtio-blk (`/dev/vda` in the guest): nested BIOS VMs with virtio_root.
    pub fn virtio_root_disk(&self) -> bool { self.nested_virt && self.firmware == "bios" && self.virtio_root }

    pub fn validate(&self, linux: bool) -> Result<(), String> {
        self.validate_with(linux, true)
    }

    pub(crate) fn validate_with(&self, linux: bool, check_ports: bool) -> Result<(), String> {
        let one_of = |v: &str, ok: &[&str], what: &str| if v.is_empty() || ok.contains(&v) { Ok(()) } else { Err(format!("{what} must be one of {}", ok.join(", "))) };
        one_of(&self.firmware, &["uefi", "bios"], "firmware")?;
        if self.nested_virt {
            // OpenVMM on WHP has no VMBus with nested virtualization; only the BIOS chipset has a display (VGA) and
            // disks (IDE) without it
            if linux { return Err("nested_virt needs a disk-booted VM with firmware bios, not a direct kernel boot".into()); }
            if self.firmware != "bios" { return Err("nested_virt needs firmware bios: without VMBus only the BIOS chipset has a display (VGA) and IDE disks".into()); }
        }
        // virtio-mem sits on a PCIe root port, which the nested BIOS chipset lacks
        if self.max_memory_mb > 0 && self.nested_virt { return Err("max_memory_mb (memory hot-add) is not possible with nested_virt".into()); }
        if self.virtio_root && !self.virtio_root_disk() { return Err("virtio_root is for nested_virt VMs with firmware bios".into()); }
        one_of(&self.secure_boot_template, &["windows", "uefi-ca"], "secure_boot_template")?;
        one_of(&self.on_guest_reset, &["reset", "halt"], "on_guest_reset")?;
        one_of(&self.smt, &["auto", "force", "off"], "smt")?;
        one_of(&self.on_guest_watchdog, &["reset", "halt"], "on_guest_watchdog")?;
        one_of(&self.on_guest_crash, &["reset", "halt"], "on_guest_crash")?;
        one_of(&self.on_guest_shutdown, &["reset", "halt"], "on_guest_shutdown")?;
        one_of(&self.uefi_console, &["default", "com1", "com2", "none"], "uefi_console")?;
        if self.auto_stop_action == "save" { return Err("auto_stop_action save is not possible yet: OpenVMM cannot save a VM's state to disk; use turn_off or shut_down".into()); }
        one_of(&self.auto_stop_action, &["turn_off", "shut_down"], "auto_stop_action")?;
        if let Some(n) = self.vps_per_socket { if !(1..=64).contains(&n) { return Err("vps_per_socket must be 1-64".into()); } }
        if !self.on_guest_watchdog.is_empty() && !self.guest_watchdog { return Err("on_guest_watchdog needs guest_watchdog: true".into()); }
        if !self.crash_dump_path.is_empty() {
            let p = Path::new(&self.crash_dump_path);
            if !p.is_absolute() || !p.parent().is_some_and(Path::is_dir) || p.is_dir() { return Err("crash_dump_path must be a file path in an existing folder".into()); }
        }
        if self.auto_start_delay_s > 3600 { return Err("auto_start_delay_s must be 0-3600".into()); }
        if self.hibernation && linux { return Err("hibernation needs UEFI or BIOS firmware".into()); }
        if (self.disable_frontpage || !self.uefi_console.is_empty()) && (linux || self.firmware == "bios") { return Err("disable_frontpage and uefi_console need UEFI firmware".into()); }
        if self.pxe && (linux || self.firmware == "bios") { return Err("pxe needs UEFI firmware (BIOS VMs: boot_order with net)".into()); }
        // the per-VM NAT's DHCP names no boot server, and a PXE server elsewhere cannot see its broadcasts
        if self.pxe && self.switch.is_empty() { return Err("pxe needs a switch: network boot answers come from a PXE server on that switch".into()); }
        if linux && !self.firmware.is_empty() { return Err("firmware applies to disk-booted VMs, not Linux direct boot".into()); }
        if (self.secure_boot || !self.secure_boot_template.is_empty() || self.tpm) && (linux || self.firmware == "bios") {
            return Err("Secure Boot and TPM need UEFI firmware".into());
        }
        if !self.boot_order.is_empty() && self.firmware != "bios" { return Err("boot_order applies to BIOS firmware".into()); }
        let mut seen = Vec::new();
        for b in &self.boot_order {
            if b.is_empty() { return Err("boot_order entries cannot be empty".into()); }
            one_of(b, &["optical", "hdd", "net", "floppy"], "boot_order entries")?;
            if seen.contains(&b) { return Err(format!("boot_order lists {b} twice")); }
            seen.push(b);
        }
        for d in &self.drives {
            if !Path::new(&d.path).is_file() { return Err(format!("file not found: {}", d.path)); }
            no_comma(&d.path)?;
            one_of(&d.bus, &["scsi", "nvme"], "drive bus")?;
            if d.bus == "nvme" && (d.dvd || self.firmware == "bios") { return Err("bus nvme takes hard disks on UEFI or Linux VMs, not DVDs or BIOS".into()); }
        }
        if !self.mac.is_empty() {
            let ok = self.mac.split('-').count() == 6 && self.mac.split('-').all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()));
            if !ok { return Err("mac must look like 00-15-5D-01-02-03".into()); }
        }
        for f in &self.port_forwards {
            // proto:[host_addr]:host_port-[guest_addr]:guest_port, as OpenVMM's hostfwd
            let ok = (f.starts_with("tcp:") || f.starts_with("udp:")) && f.contains('-') && !f.contains(',') && f.chars().all(|c| c.is_ascii_alphanumeric() || ":.-[]".contains(c));
            if !ok { return Err(format!("port forward {f:?} must look like tcp::2222-:22")); }
        }
        for (k, v) in [("smbios_manufacturer", &self.smbios_manufacturer), ("smbios_product", &self.smbios_product), ("smbios_serial", &self.smbios_serial)] {
            // ',' and '=' would split OpenVMM's --smbios key=value list
            if v.len() > 64 || v.chars().any(|c| !(' '..='~').contains(&c) || ",=:\"".contains(c)) { return Err(format!("{k}: at most 64 printable ASCII characters, without , = : or \"")); }
        }
        if self.firmware == "bios" && (!self.smbios_manufacturer.is_empty() || !self.smbios_product.is_empty()) {
            return Err("BIOS firmware takes only smbios_serial and smbios_uuid".into());
        }
        let u = &self.smbios_uuid;
        let guid = u.len() == 36 && u.char_indices().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() });
        if !u.is_empty() && u != "random" && !guid { return Err("smbios_uuid must be a GUID like 12345678-9abc-def0-1234-56789abcdef0 or \"random\"".into()); }
        if self.tags.len() > 16 { return Err("at most 16 tags".into()); }
        for (i, t) in self.tags.iter().enumerate() {
            if t.is_empty() || t.len() > 32 || !t.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) { return Err(format!("tag {t:?}: 1-32 letters, digits, '-', '_' or '.'")); }
            if self.tags[..i].contains(t) { return Err(format!("tag {t} given twice")); }
        }
        let seg_ok = |p: &str| !p.is_empty() && p.trim() == p && p.chars().all(|c| c.is_ascii_alphanumeric() || " -_.".contains(c));
        if !self.folder.is_empty() && (self.folder.len() > 128 || !self.folder.split('/').all(seg_ok)) {
            return Err("folder: up to 128 characters, levels separated by '/', each of letters, digits, spaces, '-', '_' or '.'".into());
        }
        if !self.port_forwards.is_empty() && !self.network { return Err("port_forwards need network: true (rhyper NAT)".into()); }
        if check_ports { self.ports_free()?; }
        if !self.mac.is_empty() && !self.network && self.switch.is_empty() { return Err("mac needs a network adapter (network or switch)".into()); }
        if !self.switch.is_empty() { crate::switch::get(&self.switch)?; }
        if let Some(p) = self.vnc_port {
            if p < 1024 { return Err("vnc_port must be 1024-65535".into()); }
            if linux { return Err("the graphical console needs UEFI or BIOS firmware".into()); }
        }
        one_of(&self.display_resolution, DISPLAY_RESOLUTIONS, "display_resolution")?;
        if !self.display_resolution.is_empty() {
            if self.vnc_port.is_none() { return Err("display_resolution needs a graphical console (vnc_port)".into()); }
            // the BIOS chipset's VGA device keeps the framebuffer at 1024x768: a larger mode shows garbled
            if self.firmware == "bios" { return Err("display_resolution needs UEFI firmware (BIOS VMs keep the VGA display's 1024x768)".into()); }
        }
        Ok(())
    }
}

impl Settings {
    /// Refuses port forwards to host ports something already listens on (OpenVMM would fail later).
    pub fn ports_free(&self) -> Result<(), String> {
        for f in &self.port_forwards {
            let host = f.split('-').next().unwrap_or("");
            let (proto, rest) = host.split_once(':').unwrap_or(("", ""));
            let (addr, port) = rest.rsplit_once(':').unwrap_or(("", rest));
            let addr = addr.trim_matches(|c| c == '[' || c == ']');
            let Ok(port) = port.parse::<u16>() else { return Err(format!("port forward {f:?}: bad host port")) };
            // check the wildcard and loopback: on Windows either can hold the port
            let addrs = if addr.is_empty() { vec!["0.0.0.0", "127.0.0.1"] } else { vec![addr] };
            for a in addrs {
                let free = if proto == "udp" { std::net::UdpSocket::bind((a, port)).is_ok() } else { std::net::TcpListener::bind((a, port)).is_ok() };
                if !free { return Err(format!("port forward {f:?}: host port {proto} {port} is already in use")); }
            }
        }
        Ok(())
    }
}

pub struct Store {
    pub root: PathBuf,
    pub openvmm: PathBuf,
}

pub fn valid_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok { Ok(()) } else { Err(format!("invalid VM name {name:?}: use 1-64 letters, digits, '-' or '_'")) }
}

impl Store {
    /// RHYPER_HOME, then the host setting vm_dir (where new VMs go) when set.
    pub(crate) fn roots(&self) -> Vec<PathBuf> {
        let mut r = vec![self.root.clone()];
        let d = crate::host::settings().vm_dir;
        if !d.is_empty() && Path::new(&d) != self.root { r.push(d.into()); }
        r
    }
    fn dir(&self, name: &str) -> PathBuf {
        let roots = self.roots();
        roots.iter().map(|r| r.join(name)).find(|d| d.join("vm.json").is_file()).unwrap_or_else(|| roots.last().unwrap().join(name))
    }
    fn cfg_path(&self, name: &str) -> PathBuf { self.dir(name).join("vm.json") }
    /// The VM's folder (where a new VM goes if it does not exist yet).
    pub fn vm_dir(&self, name: &str) -> PathBuf { self.dir(name) }
    pub fn exists(&self, name: &str) -> bool { self.cfg_path(name).exists() }
    pub fn serial_log(&self, name: &str) -> PathBuf { self.dir(name).join("serial.log") }
    /// The NVRAM file with the network boot entry (`pxe`), written at each start. In rhyper's runtime folder, not the
    /// VM folder, so it can never overwrite a file the VM's settings point at.
    fn pxe_nvram(&self, name: &str) -> PathBuf { crate::daemon::runtime_dir().join("uefi-pxe").join(format!("{name}.json")) }
    fn agent_initrd(&self, name: &str) -> PathBuf { self.dir(name).join("initrd.rhyper") }
    /// Builds a direct-boot agent VM's initrd from its key again (a replica arrives with the key only).
    pub(crate) fn rebuild_agent_initrd(&self, vm: &VmConfig) -> Result<(), String> {
        let (Some(_), Some(initrd), true) = (&vm.kernel, &vm.initrd, vm.agent) else { return Ok(()) };
        let key = crate::agent::vm_key(&self.dir(&vm.name), false)?;
        crate::agent::build_initrd(Path::new(initrd), &self.agent_initrd(&vm.name), &key)
    }

    pub fn load(&self, name: &str) -> Result<VmConfig, String> {
        valid_name(name)?;
        let s = fs::read_to_string(self.cfg_path(name)).map_err(|_| format!("no VM named {name}"))?;
        let vm: VmConfig = serde_json::from_str(&s).map_err(|e| format!("{name}: corrupt vm.json: {e}"))?;
        // Windows opens Web\vm.json for "web" too, but the locks and the running state go by the exact name
        if vm.name != name { return Err(format!("no VM named {name} (there is {})", vm.name)); }
        Ok(vm)
    }

    /// Makes the folder of a new VM. Fails when it exists: a folder that was there before (an ISO library, a
    /// VM's leftovers) is not ours to fill, or to delete again when the create fails.
    pub fn new_dir(&self, name: &str) -> Result<PathBuf, String> {
        valid_name(name)?;
        let d = self.dir(name);
        if let Some(p) = d.parent() { fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?; }
        fs::create_dir(&d).map_err(|e| format!("cannot create the VM folder {}: {e}", d.display()))?;
        lock(&NEW_DIRS).push(d.clone());
        Ok(d)
    }

    /// True if a VM of this store uses the file as its disk or a drive.
    pub fn is_vm_disk(&self, path: &Path) -> bool {
        let c = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.disk_refs().iter().any(|(r, _, _)| *r == c)
    }

    /// Names of the VMs that use any of the files (sorted).
    pub fn vms_using(&self, paths: &[String]) -> Vec<String> {
        let canon: Vec<PathBuf> = paths.iter().map(|p| fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p))).collect();
        let mut v: Vec<String> = self.disk_refs().into_iter().filter(|(r, _, _)| canon.contains(r)).map(|(_, n, _)| n).collect();
        v.sort();
        v.dedup();
        v
    }

    /// Removes a pre-created dir from NEW_DIRS when a caller abandons creation before store.create().
    pub fn abandon_dir(&self, dir: &Path) {
        lock(&NEW_DIRS).retain(|d| d != dir);
    }

    pub fn save(&self, vm: &VmConfig) -> Result<(), String> {
        fs::create_dir_all(self.dir(&vm.name)).map_err(|e| e.to_string())?;
        let data = serde_json::to_string_pretty(vm).map_err(|e| e.to_string())?;
        crate::write_atomic(&self.cfg_path(&vm.name), data.as_bytes()).map_err(|e| e.to_string())
    }

    pub fn list(&self) -> Vec<(VmConfig, bool)> {
        let names: std::collections::BTreeSet<String> = self.roots().iter().filter_map(|r| fs::read_dir(r).ok())
            .flat_map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned())).collect();
        let run = running_set();
        let mut out: Vec<_> = names.iter()
            .filter_map(|n| self.load(n).ok())
            .map(|vm| { let r = run.contains(&vm.name); (vm, r) })
            .collect();
        out.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        out
    }

    pub fn create(&self, vm: VmConfig) -> Result<(), String> {
        valid_name(&vm.name)?;
        if self.cfg_path(&vm.name).exists() { return Err(format!("VM {} already exists", vm.name)); }
        if !(1..=64).contains(&vm.cpus) { return Err("cpus must be 1-64".into()); }
        memory_ok(vm.memory_mb, vm.settings.max_memory_mb)?;
        if vm.kernel.is_none() && vm.disk.is_none() {
            return Err("give kernel (Linux direct boot) or disk (UEFI boot); with both, the disk is attached to the Linux VM".into());
        }
        for f in [&vm.kernel, &vm.initrd, &vm.disk].into_iter().flatten() {
            if !Path::new(f).is_file() { return Err(format!("file not found: {f}")); }
        }
        if let Some(d) = &vm.disk { no_comma(d)?; }
        vm.settings.validate(vm.kernel.is_some())?;
        check_storage_rules(&vm.disk, &vm.settings)?;
        if vm.settings.auto_stop_action == "shut_down" && !vm.agent { return Err("auto_stop_action shut_down needs the guest agent (agent: true)".into()); }
        self.mac_unique(&vm.name, &vm.settings.mac)?;
        if vm.agent && vm.kernel.is_some() && vm.initrd.is_none() {
            return Err("agent with Linux direct boot needs an initrd".into());
        }
        if vm.agent && vm.settings.uefi_console == "com2" { return Err("the guest agent uses COM2: pick another uefi_console".into()); }
        let name = vm.name.clone();
        let original = vm.initrd.clone();
        let mut vm = vm;
        // VMDK, QCOW2, VDI, VHDX, dynamic VHD...: a fixed-VHD copy in the VM's folder; the original stays as it is
        let convert_from = match &vm.disk { Some(d) if !crate::disk::openvmm_native(d)? => Some(d.clone()), _ => None };
        // the folder may be the caller's (an installer put the disk there first): only one made here is removed here
        let dir = self.dir(&name);
        let prepared = { let mut g = lock(&NEW_DIRS); let n = g.len(); g.retain(|d| *d != dir); g.len() != n };
        // a caller that gave its folder up again leaves its note behind: no folder, nothing prepared
        let made = !(prepared && dir.is_dir());
        if made { self.new_dir(&name)?; lock(&NEW_DIRS).retain(|d| *d != dir); }
        let undo = || if made { let _ = fs::remove_dir_all(self.dir(&name)); };
        if let Some(src) = &convert_from {
            let dest = self.dir(&name).join("disk.vhd").display().to_string();
            if Path::new(&dest).exists() { return Err(format!("{dest} already exists")); }
            if let Err(e) = crate::disk::convert(src, &dest, "vhd") {
                undo();
                return Err(format!("converting {src}: {e}"));
            }
            vm.disk = Some(dest);
        }
        self.save(&VmConfig { pid: None, run: None, ..vm.clone() }).inspect_err(|_| undo())?;
        if vm.agent {
            let r = crate::agent::vm_key(&self.dir(&name), true).and_then(|key| match &vm.kernel {
                Some(_) => crate::agent::build_initrd(Path::new(original.as_deref().unwrap()), &self.agent_initrd(&name), &key),
                None => Ok(()),
            });
            if let Err(e) = r {
                // without its key and initrd the VM is unusable: take the definition back, and the folder if made here
                let _ = fs::remove_file(self.cfg_path(&name));
                undo();
                return Err(e);
            }
        }
        Ok(())
    }

    /// OpenVMM arguments for firmware, storage, network, console and the other settings.
    fn settings_args(&self, vm: &VmConfig) -> Result<Vec<String>, String> {
        let st = &vm.settings;
        let linux = vm.kernel.is_some();
        let bios = st.firmware == "bios";
        let nested = st.nested_virt;
        // OpenVMM on WHP has no VMBus with nested virtualization (the hypervisor refuses the hypercall exit HvPostMessage
        // needs), and only the Generation 1 chipset has a display (VGA) and disks (IDE) without it
        if nested && !bios { return Err("nested_virt needs firmware bios: without VMBus only the BIOS chipset has a display (VGA) and IDE disks".into()); }
        // saved settings are not validated again at start
        if nested && linux { return Err("nested_virt needs a disk-booted VM with firmware bios, not a direct kernel boot".into()); }
        let mut a: Vec<String> = Vec::new();
        let mut push = |x: &[&str]| a.extend(x.iter().map(|s| s.to_string()));
        // nested Linux mounts the boot disk over virtio-blk: IDE keeps it read-only for the BIOS and boot loader, so
        // the one file never has two writers
        let mirrored = st.virtio_root_disk();
        // two opens of one file: plain files share (raw), VHD/VHDX through the Windows VHD driver may not
        if mirrored && vm.disk.as_deref().is_some_and(|d| [".vhd", ".vhdx", ".vmdk"].iter().any(|e| d.to_ascii_lowercase().ends_with(e))) {
            return Err("virtio_root needs a raw disk image (like disk.img), not a VHD, VHDX or VMDK".into());
        }
        // every SCSI/IDE drive: (path, dvd, read_only); the boot disk first. NVMe drives go separately.
        let drives: Vec<(String, bool, bool)> = vm.disk.iter().map(|d| (d.clone(), false, mirrored))
            .chain(st.drives.iter().filter(|d| d.bus != "nvme").map(|d| (d.path.clone(), d.dvd, d.read_only))).collect();
        let nvme: Vec<String> = st.drives.iter().filter(|d| d.bus == "nvme").map(|d| format!("file:{}{}", d.path, if d.read_only { ",ro" } else { "" })).collect();
        let flags = |dvd: bool, ro: bool| format!("{}{}", if dvd { ",dvd" } else { "" }, if ro && !dvd { ",ro" } else { "" });
        if bios {
            // Hyper-V's BIOS and VGA ROMs: OpenVMM loads them from System32, which loses them with the Hyper-V role
            let bios = winsxs("amd64_hyperv-vmfirmware-pcat_", "vmfirmwarepcat.dll").ok_or("Generation 1 BIOS (vmfirmwarepcat.dll) not found in Windows")?;
            let vga = winsxs("amd64_hyperv-vmemulateddevices_", "vmemulateddevices.dll").ok_or("Generation 1 VGA BIOS (vmemulateddevices.dll) not found in Windows")?;
            push(&["--pcat", "--pcat-firmware", &bios, "--vga-firmware", &vga]);
            if nested {
                push(&["--no-vmbus"]);
                if mirrored { if let Some(d) = &vm.disk { push(&["--virtio-blk", &format!("file:{d}")]); } }
            }
            if !st.boot_order.is_empty() { push(&["--pcat-boot-order", &st.boot_order.join(",")]); }
            if drives.len() > 4 { return Err("BIOS VMs have 2 IDE channels: at most 4 drives".into()); }
            for (i, (p, dvd, ro)) in drives.iter().enumerate() {
                // IDE channel (p/s) and device (0/1), in order
                push(&["--ide", &format!("file:{p}{},{},{}", flags(*dvd, *ro), ["p", "p", "s", "s"][i], ["0", "1", "0", "1"][i])]);
            }
        } else {
            if !linux {
                // installed: .packages beside openvmm.exe; dev: the openvmm repo root (openvmm.exe is in target\<profile>)
                let dir = self.openvmm.parent().ok_or("cannot locate UEFI firmware")?;
                let root = if dir.join(".packages").is_dir() { dir } else { dir.parent().and_then(|p| p.parent()).ok_or("cannot locate UEFI firmware")? };
                // mu_msvm's Patina DXE core (default since v26.0.56) never binds ConOut to synthvid, so pre-OS screens stay
                // black; prefer the C-core "-legacy" build when installed (see CONTRIBUTING.md)
                let legacy = root.join(".packages/mu_msvm-legacy/MSVM.fd");
                let fw = if legacy.is_file() { legacy } else { root.join(".packages/hyperv.uefi.mscoreuefi.x64.RELEASE/MsvmX64/RELEASE_VS2022/FV/MSVM.fd") };
                let mut uefi = format!("firmware={}", fw.display());
                if st.disable_frontpage { uefi.push_str(",disable_frontpage"); }
                // the network entry first; when it fails, the default boot still tries the disks and DVDs
                if st.pxe { uefi.push_str(",default_boot_always_attempt"); }
                if !st.uefi_console.is_empty() { uefi.push_str(&format!(",console={}", st.uefi_console)); }
                push(&["--uefi", &uefi]);
                if st.secure_boot { push(&["--secure-boot"]); }
                if !st.secure_boot_template.is_empty() { push(&["--secure-boot-template", &st.secure_boot_template]); }
                if st.tpm { push(&["--tpm"]); }
                if st.pxe { push(&["--custom-uefi-json", &self.pxe_nvram(&vm.name).display().to_string()]); }
            }
            if !drives.is_empty() {
                push(&["--vmbus-scsi", "id=scsi0"]);
                for (p, dvd, ro) in &drives { push(&["--disk", &format!("file:{p}{},on=scsi0", flags(*dvd, *ro))]); }
            }
            for n in &nvme { push(&["--nvme", n]); }
        }
        let smbios: Vec<String> = [("manufacturer", &st.smbios_manufacturer), ("product", &st.smbios_product), ("serial", &st.smbios_serial), ("uuid", &st.smbios_uuid)]
            .iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!(",{k}={v}")).collect();
        if !smbios.is_empty() {
            if bios && smbios.iter().any(|x| x.starts_with(",manufacturer") || x.starts_with(",product")) { return Err("BIOS firmware takes only smbios_serial and smbios_uuid".into()); }
            push(&["--smbios", &format!("type=1{}", smbios.concat())]);
        }
        if !st.switch.is_empty() {
            let sw = crate::switch::get(&st.switch)?;
            let mac = if st.mac.is_empty() { String::new() } else { format!("mac={}:", st.mac) };
            // without VMBus the NIC is virtio-net on PCI (Windows: NetKVM from virtio-win)
            if nested { push(&["--virtio-net", &format!("{mac}dio:{}", sw.id)]); }
            else { push(&["--net", &format!("{mac}dio:{}", sw.id)]); }
        }
        if st.network {
            let mut net = String::new();
            if !st.mac.is_empty() && st.switch.is_empty() { net.push_str(&format!("mac={}:", st.mac)); }
            net.push_str("consomme");
            if !st.port_forwards.is_empty() {
                net.push(':');
                net.push_str(&st.port_forwards.iter().map(|f| format!("hostfwd={f}")).collect::<Vec<_>>().join(","));
            }
            if nested { push(&["--virtio-net", &net]); } else { push(&["--net", &net]); }
        }
        // VMBus devices on a Linux direct-boot VM need the Hyper-V enlightenments
        if linux && (!drives.is_empty() || !nvme.is_empty() || st.network || !st.switch.is_empty()) { push(&["--hv"]); }
        // --gfx adds the VMBus synthetic video, keyboard and mouse; without VMBus VNC shows the VGA framebuffer, with
        // virtio-input keyboard and tablet (Linux inbox, Windows vioinput from virtio-win) over the PS/2 keyboard
        if let Some(port) = st.vnc_port {
            if nested { push(&["--vnc", "--vnc-port", &port.to_string(), "--virtio-input"]); } else { push(&["--gfx", "--vnc-port", &port.to_string()]); }
            if !st.display_resolution.is_empty() { push(&["--video-resolution", &st.display_resolution]); }
        }
        if st.nested_virt { push(&["--nested-virt"]); }
        if st.on_guest_reset == "halt" { push(&["--guest-reset-action", "halt"]); }
        if !st.smt.is_empty() { push(&["--smt", &st.smt]); }
        if let Some(n) = st.vps_per_socket { push(&["--vps-per-socket", &n.to_string()]); }
        if st.guest_watchdog { push(&["--guest-watchdog"]); }
        if !st.on_guest_watchdog.is_empty() { push(&["--guest-watchdog-action", &st.on_guest_watchdog]); }
        if !st.on_guest_crash.is_empty() { push(&["--guest-crash-action", &st.on_guest_crash]); }
        if !st.crash_dump_path.is_empty() { push(&["--crash-dump-path", &st.crash_dump_path]); }
        if !st.on_guest_shutdown.is_empty() { push(&["--guest-shutdown-action", &st.on_guest_shutdown]); }
        if st.hibernation { push(&["--hibernation"]); }
        if st.virtio_rng { push(&["--virtio-rng"]); }
        Ok(a)
    }

    /// Refuses a static MAC another VM in this store already has.
    fn mac_unique(&self, name: &str, mac: &str) -> Result<(), String> {
        if mac.is_empty() { return Ok(()); }
        match self.list().into_iter().find(|(o, _)| o.name != name && o.settings.mac.eq_ignore_ascii_case(mac)) {
            Some((o, _)) => Err(format!("MAC {mac} is already used by VM {}", o.name)),
            None => Ok(()),
        }
    }

    /// The guest's IPv4 addresses: through the agent when it is connected, else from DHCP leases.
    /// Cached guest IPs, refreshed in the background so listing VMs never waits on guest agents.
    pub fn guest_ips(&self, vm: &VmConfig) -> Vec<String> {
        let mut g = lock(&IPS);
        let map = g.get_or_insert_with(HashMap::new);
        let e = map.entry(vm.name.clone()).or_insert((None, Vec::new(), false));
        if !e.2 && !paused(&vm.name) && e.0.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(30)) {
            e.2 = true;
            let (store, vm) = (Store { root: self.root.clone(), openvmm: self.openvmm.clone() }, vm.clone());
            std::thread::spawn(move || {
                let ips = store.guest_ips_now(&vm);
                lock(&IPS).get_or_insert_with(HashMap::new).insert(vm.name.clone(), (Some(std::time::Instant::now()), ips, false));
            });
        }
        e.1.clone()
    }

    fn guest_ips_now(&self, vm: &VmConfig) -> Vec<String> {
        let connected = vm.agent && lock(&AGENTS).get_or_insert_with(HashMap::new).get(&vm.name).is_some_and(|e| e.1.is_some());
        if connected {
            // Windows guests: the agent's info op; Linux agents refuse it at once
            if let Ok((0, out, _)) = self.agent_call(&vm.name, "info", "", "", std::time::Duration::from_secs(10)) {
                let ips: Vec<String> = serde_json::from_str::<serde_json::Value>(&out).ok().and_then(|v| v["ips"].as_array().cloned()).unwrap_or_default()
                    .iter().filter_map(|i| i.as_str().map(str::to_string)).collect();
                if !ips.is_empty() { return ips; }
            }
            if let Ok((0, out, _)) = self.exec(&vm.name, "ip -4 -o addr show scope global", std::time::Duration::from_secs(3)) {
                let ips: Vec<String> = out.split_whitespace().skip_while(|w| *w != "inet").filter_map(|w| w.split_once('/').map(|(ip, _)| ip.to_string())).collect();
                if !ips.is_empty() { return ips; }
            }
        }
        // shortcut: leases are keyed by MAC, so a dynamic-MAC VM without the agent shows none; record OpenVMM's MAC to lift
        if vm.settings.mac.is_empty() { return vec![]; }
        crate::dhcp::lease_of(&vm.settings.mac).into_iter().collect()
    }

    /// Changes a stopped VM's settings (Hyper-V's Settings dialog).
    /// Every disk file a VM refers to (boot disk and drives), with the VM's name and whether it runs.
    fn disk_refs(&self) -> Vec<(PathBuf, String, bool)> {
        let canon = |p: &str| fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p));
        self.list().into_iter().flat_map(|(vm, r)| {
            let paths: Vec<String> = vm.disk.iter().cloned().chain(vm.settings.drives.iter().map(|d| d.path.clone())).collect();
            paths.into_iter().map(move |p| (canon(&p), vm.name.clone(), r))
        }).collect()
    }

    /// Err if a running VM uses any of `paths`.
    pub fn refuse_if_in_use(&self, paths: &[&str]) -> Result<(), String> {
        let refs = self.disk_refs();
        for p in paths {
            let c = fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p));
            if let Some((_, vm, _)) = refs.iter().find(|(r, _, run)| *run && *r == c) { return Err(format!("VM {vm} is running and uses {p}; stop it first")); }
        }
        Ok(())
    }

    /// Disk files under the VM store that no VM refers to (checkpoints are left out).
    pub fn orphan_disks(&self) -> Vec<String> {
        let refs: std::collections::HashSet<PathBuf> = self.disk_refs().into_iter().map(|(p, _, _)| p).collect();
        let mut out = Vec::new();
        let mut todo = self.roots();
        while let Some(d) = todo.pop() {
            for e in fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() { if e.file_name() != "checkpoints" { todo.push(p); } continue; }
                let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
                let c = fs::canonicalize(&p).unwrap_or(p.clone());
                if ["img", "raw", "vhd", "vhdx", "vmdk", "qcow2", "vdi", "hdd", "hds"].contains(&ext.as_str()) && !refs.contains(&c) { out.push(p.display().to_string()); }
            }
        }
        out.sort();
        out
    }

    pub fn configure(&self, name: &str, settings: Settings, cpus: Option<u32>, memory_mb: Option<u32>) -> Result<(), String> {
        let mut vm = self.load(name)?;
        if running(name) {
            // tags and folder are inventory labels: they may change while the VM runs
            let rest = Settings { tags: vm.settings.tags.clone(), folder: vm.settings.folder.clone(), ..settings.clone() };
            let hot_add = vm.run.as_ref().is_some_and(|r| r.max_memory_mb > 0);
            if rest != vm.settings || cpus.is_some_and(|c| c != vm.cpus) || (memory_mb.is_some_and(|m| m != vm.memory_mb) && !hot_add) {
                return Err(format!("{name} is running; stop it first (only tags, folder and, with max_memory_mb, memory_mb change while it runs)"));
            }
        }
        // a running VM holds its own forwarded ports (and only its tags and folder change): do not test them
        let run = running(name);
        settings.validate_with(vm.kernel.is_some(), !run)?;
        check_storage_rules(&vm.disk, &settings)?;
        if settings.auto_stop_action == "shut_down" && !vm.agent { return Err("auto_stop_action shut_down needs the guest agent (agent: true)".into()); }
        if vm.agent && settings.uefi_console == "com2" { return Err("the guest agent uses COM2: pick another uefi_console".into()); }
        self.mac_unique(name, &settings.mac)?;
        if let Some(c) = cpus { if !(1..=64).contains(&c) { return Err("cpus must be 1-64".into()); } vm.cpus = c; }
        if run { return self.resize_memory(vm, memory_mb, settings); }
        memory_ok(memory_mb.unwrap_or(vm.memory_mb), settings.max_memory_mb)?;
        if let Some(m) = memory_mb { vm.memory_mb = m; }
        vm.settings = settings;
        self.save(&vm)
    }

    /// Memory hot-add on a running VM: asks its virtio-mem device for memory_mb minus the boot RAM; the guest plugs
    /// (or unplugs) it in 2 MB blocks. The device keeps the target across guest reboots.
    fn resize_memory(&self, mut vm: VmConfig, memory_mb: Option<u32>, settings: Settings) -> Result<(), String> {
        vm.settings = settings;
        // sent even when vm.json already has this size: a save that failed after an earlier resize left them apart.
        // Only VMs this code started get here (max_memory_mb in their run state), and those write openvmm.out
        let (Some(m), Some(r)) = (memory_mb, vm.run.as_ref().filter(|r| r.max_memory_mb > 0)) else { return self.save(&vm) };
        let (boot, max) = (r.boot_mb, r.max_memory_mb);
        if !(boot..=max).contains(&m) || !(m - boot).is_multiple_of(2) {
            return Err(format!("{} is running: memory_mb must be an even number of MB from its boot RAM {boot} to its max_memory_mb {max}", vm.name));
        }
        let bytes = (u64::from(m - boot) << 20).to_string();
        let out = self.dir(&vm.name).join("openvmm.out");
        let from = fs::metadata(&out).map(|x| x.len()).unwrap_or(0);
        self.send_console(&vm.name, &format!("inspect vm/{VIRTIO_MEM}/device/worker/requested_size -u {bytes}"))?;
        // OpenVMM's console prints the new value, or "error: ..." (it gives the device 1 s)
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let tail = read_tail_from(&out, from);
            if let Some(e) = tail.lines().find(|l| l.contains("error:")) { return Err(format!("{}: OpenVMM refused the new memory size: {}", vm.name, e.trim())); }
            if tail.lines().any(|l| l.split_whitespace().last() == Some(bytes.as_str())) { break; }
            if std::time::Instant::now() > end { return Err(format!("{}: OpenVMM did not confirm the new memory size within 5 s", vm.name)); }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        vm.memory_mb = m;
        self.save(&vm)
    }

    /// Takes over the VMs an earlier daemon started that still run (a daemon restart or upgrade);
    /// clears the pid of those that are gone. Returns the adopted VMs' names.
    pub fn adopt_running(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (mut vm, _) in self.list() {
            let Some(pid) = vm.pid else { continue };
            match vm.run.as_ref().and_then(|r| Proc::adopt(r, pid)) {
                Some(p) => {
                    if let Some(port) = vm.run.as_ref().and_then(|r| r.agent_port) {
                        lock(&AGENTS).get_or_insert_with(HashMap::new).insert(vm.name.clone(), (port, None));
                    }
                    if vm.run.as_ref().is_some_and(|r| r.paused) { lock(&PAUSED).push(vm.name.clone()); }
                    watch_for_halt(self, vm.name.clone(), self.dir(&vm.name).join("openvmm.log"), pid);
                    lock(&VMS).get_or_insert_with(HashMap::new).insert(vm.name.clone(), p);
                    self.recover_pause(&vm.name);
                    out.push(vm.name);
                }
                None => {
                    vm.pid = None;
                    vm.run = None;
                    if let Err(e) = self.save(&vm) { crate::host::event(true, &format!("VM {}: clearing its pid: {e}", vm.name)); }
                }
            }
        }
        out
    }

    /// An adopted VM caught in a live checkpoint by the earlier daemon's end is resumed and the unfinished copy deleted.
    fn recover_pause(&self, name: &str) {
        if !self.dir(name).join(CHECKPOINTING).exists() { return; }
        self.clear_partial(name);
        // paused or not (the earlier daemon may have ended before OpenVMM confirmed), it is resumed: a resume of a
        // running VM does nothing
        if !paused(name) { lock(&PAUSED).push(name.to_string()); }
        match self.pause(name, false) {
            Ok(()) => crate::host::event(false, &format!("VM {name}: resumed after a live checkpoint the previous daemon did not finish")),
            // still paused: the marker stays, so vm_resume (or the next daemon) can resume it
            Err(e) => crate::host::event(true, &format!("VM {name}: resuming after an unfinished live checkpoint: {e}")),
        }
    }

    /// Deletes the unfinished checkpoint copy the `checkpointing` marker names (only a file of this VM's
    /// checkpoints), and empties the marker once it is gone; a copy that could not be deleted stays named.
    fn clear_partial(&self, name: &str) {
        let dir = self.dir(name);
        let mark = dir.join(CHECKPOINTING);
        let Ok(partial) = fs::read_to_string(&mark) else { return };
        let p = Path::new(partial.trim());
        let ours = !partial.trim().is_empty() && p.parent() == Some(dir.join("checkpoints").as_path());
        if ours { let _ = fs::remove_file(p.with_extension("json")); let _ = fs::remove_file(p.with_extension("tmp")); }
        if !ours || fs::remove_file(p).is_ok() || !p.exists() { let _ = fs::write(&mark, ""); }
    }

    /// Writes a command to a VM's OpenVMM console.
    fn send_console(&self, name: &str, cmd: &str) -> Result<(), String> {
        use std::io::Write;
        let mut g = lock(&VMS);
        let stdin = g.as_mut().and_then(|m| m.get_mut(name)).and_then(|c| c.stdin.as_mut()).ok_or("VM console not available")?;
        writeln!(stdin, "{cmd}").and_then(|_| stdin.flush()).map_err(|e| e.to_string())
    }

    /// Stops every VM this daemon runs (daemon shutdown).
    pub fn stop_all(&self) {
        let names: Vec<String> = lock(&VMS).get_or_insert_with(HashMap::new).keys().cloned().collect();
        std::thread::scope(|sc| for n in names {
            sc.spawn(move || {
                let clean = self.load(&n).is_ok_and(|vm| vm.settings.auto_stop_action == "shut_down")
                    && self.shutdown(&n, std::time::Duration::from_secs(30)).is_ok();
                if !clean { if let Err(e) = self.stop(&n) { crate::host::event(true, &format!("VM {n}: stop at daemon shutdown: {e}")); } }
            });
        });
    }

    /// start() under the VM's operation lock (callers outside a tool call: auto start).
    pub fn start_locked(&self, name: &str, force: bool) -> Result<u32, String> {
        let l = op_lock(name);
        let _g = lock(&l);
        self.start(name, force)
    }

    /// Start a VM whose VNC port an installer picked with free_port: another process can take that port before the
    /// start, so pick once more on a vnc_port conflict. `picked` false: the caller chose the port; a conflict is an error.
    pub fn start_picked_vnc(&self, name: &str, force: bool, picked: bool) -> Result<u32, String> {
        let r = self.start(name, force);
        if !picked || !r.as_ref().is_err_and(|e| e.contains("vnc_port")) { return r; }
        let mut vm = self.load(name)?;
        vm.settings.vnc_port = Some(crate::agent::free_port()?);
        self.save(&vm)?;
        self.start(name, force)
    }

    /// `force`: start even when the VM's memory plus the host reserve exceeds the free host RAM.
    pub fn start(&self, name: &str, force: bool) -> Result<u32, String> {
        // a switch created moments ago may not take ports yet
        let mut tries = 0;
        loop {
            match self.start_once(name, force) {
                Err(e) if e.contains("failed to create switch port") && tries < 30 => { tries += 1; std::thread::sleep(std::time::Duration::from_millis(1000)); }
                r => return r,
            }
        }
    }

    fn start_once(&self, name: &str, force: bool) -> Result<u32, String> {
        let mut vm = self.load(name)?;
        if running(name) { return Err(format!("{name} is already running")); }
        // clear stale pause/agent state from any crashed prior instance before booting
        lock(&PAUSED).retain(|n| n != name);
        lock(&AGENTS).get_or_insert_with(HashMap::new).remove(name);
        if let Some(src) = crate::replica::replica_of(self, name) { return Err(format!("{name} is a replica of {src}: start it with vm_failover (op unplanned), or fail over from {src}")); }
        // another rhyperd on the same store may run it: a second OpenVMM on the same disk corrupts it
        if let (Some(pid), Some(run)) = (vm.pid, &vm.run) {
            if Proc::adopt(run, pid).is_some() { return Err(format!("{name} is running under another rhyperd (openvmm pid {pid})")); }
        }
        // hot-add: the next boot starts with memory_mb, and OpenVMM commits the host memory up to the maximum at start
        memory_ok(vm.memory_mb, vm.settings.max_memory_mb)?;
        // a VM grown to its maximum boots with all of it: no room to grow, so no virtio-mem device
        let max = if vm.settings.max_memory_mb > vm.memory_mb { vm.settings.max_memory_mb } else { 0 };
        let needs = vm.memory_mb.max(vm.settings.max_memory_mb);
        if !force {
            let (reserve, avail) = (crate::host::reserve_mb(), crate::host::avail_mb());
            if needs as u64 + reserve > avail {
                return Err(format!("not enough host memory: {name} needs {needs} MB plus a {reserve} MB host reserve, {avail} MB available; pass force: true to start anyway"));
            }
        }
        vm.settings.ports_free()?;
        if let Some(p) = vm.settings.vnc_port {
            // the screen tools connect to this port: it must be OpenVMM's, not something else's
            if std::net::TcpListener::bind(("127.0.0.1", p)).is_err() { return Err(format!("vnc_port {p} is already in use on 127.0.0.1")); }
        }
        let mut args: Vec<String> = vec!["-p".into(), vm.cpus.to_string()];
        if max > 0 {
            // the growth window above boot RAM is served by a virtio-mem device on its own PCIe root port
            args.extend(["--memory", &format!("size={}M,max={max}M", vm.memory_mb), "--pcie-root-complex", "rc0", "--pcie-root-port", "rc0:mem0",
                "--virtio-mem", "node=0,bus=pcie:mem0"].map(String::from));
        } else {
            args.extend(["-m".into(), format!("{}M", vm.memory_mb)]);
        }
        let mut agent_port = None;
        if let Some(k) = &vm.kernel {
            args.extend(["-k".into(), k.clone()]);
            let mut cmdline = format!("console=ttyS0 {}", vm.cmdline);
            // hot-added blocks stay offline otherwise (distros online them with a udev rule; a bare kernel has none)
            if max > 0 { cmdline.push_str(" memhp_default_state=online"); }
            if vm.agent {
                args.extend(["-r".into(), self.agent_initrd(name).display().to_string()]);
                cmdline.push_str(" rdinit=/rhyper/init");
            } else if let Some(i) = &vm.initrd {
                args.extend(["-r".into(), i.clone()]);
            }
            args.extend(["-c".into(), cmdline.trim().to_string()]);
        }
        // COM2 carries the agent channel (direct boot or firmware); COM1 stays the serial console
        if vm.agent {
            let port = crate::agent::free_port()?;
            args.extend(["--com2".into(), format!("listen=tcp:127.0.0.1:{port}")]);
            agent_port = Some(port);
        }
        args.extend(self.settings_args(&vm)?);
        if vm.settings.pxe {
            let (file, json) = (self.pxe_nvram(name), crate::pxe::nvram_json());
            // the entry is rewritten at every start: never over a file some VM uses as its disk or a drive
            if self.is_vm_disk(&file) { return Err(format!("{} is a VM disk or drive; the network boot entry cannot be written there", file.display())); }
            // and only over rhyper's own entry (JSON): a file made a drive after the check above keeps its bytes
            let old = fs::read(&file).ok();
            if old.as_ref().is_some_and(|b| serde_json::from_slice::<serde_json::Value>(b).is_err()) {
                return Err(format!("{} is not a network boot entry; move it away so rhyper can write one there", file.display()));
            }
            if old.as_deref() != Some(json.as_bytes()) {
                fs::create_dir_all(file.parent().unwrap_or(Path::new("."))).and_then(|_| fs::write(&file, &json))
                    .map_err(|e| format!("cannot write the network boot entry: {e}"))?;
            }
        }
        // shortcut: OpenVMM holds these open while the VM runs, so they rotate only at start; rotate live via OpenVMM if long runs fill disks.
        crate::host::rotate(&self.serial_log(name));
        crate::host::rotate(&self.dir(name).join("openvmm.log"));
        crate::host::rotate(&self.dir(name).join("openvmm.out"));
        args.extend(["--com1".into(), format!("file={}", self.serial_log(name).display())]);
        let (stdin_r, stdin_w) = std::io::pipe().map_err(|e| e.to_string())?;
        let child = Command::new(&self.openvmm)
            .args(&args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(stdin_r)
            // the console's replies (memory hot-add reads them); a file, not a pipe, so it outlives a daemon restart
            .stdout(fs::File::create(self.dir(name).join("openvmm.out")).map_err(|e| e.to_string())?)
            .stderr(fs::File::create(self.dir(name).join("openvmm.log")).map_err(|e| e.to_string())?)
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", self.openvmm.display()));
        let mut child = child?;
        // OpenVMM gets its own write end of its stdin, duplicated straight into it after the spawn (not inherited,
        // so no other process spawned at the same moment picks it up); its handle value is kept for adopt()
        let stdin_handle = {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS};
            let mut remote = std::ptr::null_mut();
            // SAFETY: both process handles and the pipe handle are valid for the call; the duplicate lives in OpenVMM
            let ok = unsafe { DuplicateHandle(windows_sys::Win32::System::Threading::GetCurrentProcess(), stdin_w.as_raw_handle() as _, child.as_raw_handle() as _, &mut remote, 0, 0, DUPLICATE_SAME_ACCESS) };
            if ok == 0 { let e = std::io::Error::last_os_error(); let _ = child.kill(); return Err(format!("giving OpenVMM its console handle: {e}")); }
            remote as u64
        };
        // a bad configuration makes OpenVMM exit at once: report its reason instead of "started"
        for _ in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                let log = fs::read_to_string(self.dir(name).join("openvmm.log")).unwrap_or_default();
                let tail: Vec<&str> = log.lines().filter(|l| !l.trim().is_empty()).collect();
                return Err(format!("OpenVMM exited at start: {}", tail[tail.len().saturating_sub(4)..].join(" | ")));
            }
        }
        let pid = child.id();
        let proc = { use std::os::windows::io::{FromRawHandle, IntoRawHandle}; Proc { h: unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(child.into_raw_handle()) }, pid, stdin: Some(fs::File::from(std::os::windows::io::OwnedHandle::from(stdin_w))) } };
        vm.run = Some(RunState { created: proc.created().unwrap_or(0), stdin_handle, agent_port, paused: false, boot_mb: vm.memory_mb, max_memory_mb: max });
        watch_for_halt(self, name.to_string(), self.dir(name).join("openvmm.log"), pid);
        lock(&VMS).get_or_insert_with(HashMap::new).insert(name.to_string(), proc);
        if let Some(port) = agent_port {
            lock(&AGENTS).get_or_insert_with(HashMap::new).insert(name.to_string(), (port, None));
        }
        vm.pid = Some(pid);
        self.save(&vm)?;
        if agent_port.is_some() {
            // take OpenVMM's single COM2 connection now, so no other local program connects to the agent channel first
            let (st, n) = (Store { root: self.root.clone(), openvmm: self.openvmm.clone() }, name.to_string());
            std::thread::spawn(move || { let _ = st.agent_call(&n, "ping", "", "", std::time::Duration::from_secs(5)); });
        }
        Ok(pid)
    }

    pub fn stop(&self, name: &str) -> Result<(), String> {
        let vm = self.load(name)?;
        let child = lock(&VMS).get_or_insert_with(HashMap::new).remove(name);
        let Some(child) = child else { return Err(format!("{name} is not running")) };
        let pid = child.pid;
        if !child.alive() {
            self.stopped_if(name, Some(pid));
            return Err(format!("{name} is not running"));
        }
        child.kill();
        let mut vm = vm;
        vm.pid = None;
        vm.run = None;
        self.save(&vm)?;
        self.stopped_if(name, Some(pid));
        Ok(())
    }

    /// Bookkeeping once a VM's OpenVMM is gone (stop, shutdown, guest power-off): forget its agent channel and
    /// pause state, clear its pid in vm.json, and delete vm_install_windows answer media once setup finished.
    /// Guards against wiping a newly restarted VM by checking `running(name)` and matching `expected_pid`.
    pub(crate) fn stopped_if(&self, name: &str, expected_pid: Option<u32>) {
        if running(name) { return; }
        if let Ok(mut vm) = self.load(name) {
            if let Some(exp) = expected_pid {
                if vm.pid.is_some_and(|cur| cur != exp) { return; }
            }
            lock(&AGENTS).get_or_insert_with(HashMap::new).remove(name);
            lock(&PAUSED).retain(|n| n != name);
            let _ = fs::remove_file(self.dir(name).join(CHECKPOINTING));
            let media = self.dir(name).join("install");
            let done = media.exists() && fs::read(self.serial_log(name)).is_ok_and(|b| b.windows(17).any(|w| w == b"RHYPER-SETUP-DONE"));
            let before = vm.settings.drives.len();
            if done { vm.settings.drives.retain(|d| !Path::new(&d.path).starts_with(&media)); }
            if vm.pid.is_some() || vm.run.is_some() || vm.settings.drives.len() != before {
                vm.pid = None;
                vm.run = None;
                if let Err(e) = self.save(&vm) { crate::host::event(true, &format!("VM {name}: saving its state after it stopped: {e}")); }
            }
            // the media holds the setup passwords
            if done && fs::remove_dir_all(&media).is_ok() { crate::host::event(false, &format!("VM {name}: deleted the install answer media")); }
        } else {
            lock(&AGENTS).get_or_insert_with(HashMap::new).remove(name);
            lock(&PAUSED).retain(|n| n != name);
        }
    }

/// Clean guest shutdown through the agent (Hyper-V "Shut down"), waiting for the VM to power off.
/// Note: callers (e.g. vm_failover) may already hold op_lock(name), so shutdown must not acquire it.
    pub fn shutdown(&self, name: &str, timeout: std::time::Duration) -> Result<(), String> {
        let vm = self.load(name)?;
        if !running(name) { return Err(format!("{name} is not running")); }
        if !vm.agent { return Err(format!("{name} has no guest agent (create it with agent: true)")); }
        let expected_pid = lock(&VMS).as_ref().and_then(|m| m.get(name)).map(|p| p.pid);
        // the reply may never come: the guest powers off underneath the agent
        // a Windows guest's PowerShell answers the Linux command with an error: shut it down its way
        let end = std::time::Instant::now() + timeout;
        // reached: some request got an answer from the guest. A lost reply after that means it is going down
        let reached = std::cell::Cell::new(false);
        let ask = || if let Ok((code, _, _)) = self.exec(name, "sync; poweroff -f >/dev/null 2>&1 || poweroff", std::time::Duration::from_secs(15)) {
            reached.set(true);
            if code != 0 { let _ = self.exec(name, "Stop-Computer -Force", std::time::Duration::from_secs(15)); }
        };
        ask();
        let mut again = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while running(name) {
            if std::time::Instant::now() > end { return Err(format!("{name} did not power off; use vm_stop to turn it off")); }
            // a guest still starting up refuses the request (Windows: not ready): ask again over the open connection.
            // Reconnecting (it may wait 90 s for the agent) only while no request has reached the guest, and only
            // when the timeout leaves room for it
            if std::time::Instant::now() > again {
                let room = end.saturating_duration_since(std::time::Instant::now()) > std::time::Duration::from_secs(105);
                if Self::agent_connected(name) || (!reached.get() && room) { ask(); }
                again = std::time::Instant::now() + std::time::Duration::from_secs(20);
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        self.stopped_if(name, expected_pid);
        Ok(())
    }

/// Checkpoints of a VM's disk (Hyper-V's standard checkpoints, without memory state).
    /// A running VM is checkpointed live (see live_copy) and restarted to restore one; rename and notes only touch metadata.
    // Stored as chunks (see chunks.rs): a checkpoint keeps only the 1 MiB chunks no other checkpoint has, so each
    // stays whole on its own (no parent chain, no merge). Older checkpoints are full copies (<cp>.disk) and still work.
    // shortcut: the VM pauses while its whole disk is read and no memory state is kept; OpenVMM change tracking and
    // save-state would shorten the pause and keep RAM.
    pub fn checkpoint(&self, name: &str, op: &str, cp: Option<&str>, new_name: Option<&str>, notes: Option<&str>) -> Result<String, String> {
        let vm = self.load(name)?;
        let dir = self.dir(name).join("checkpoints");
        // metadata beside each <cp>.disk: {"created": unix seconds, "notes": "..."}
        let meta = |cp: &str| -> serde_json::Value {
            fs::read_to_string(dir.join(format!("{cp}.json"))).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| serde_json::json!({}))
        };
        let write_meta = |cp: &str, m: &serde_json::Value| fs::write(dir.join(format!("{cp}.json")), m.to_string()).map_err(|e| e.to_string());
        let store = dir.join("chunks");
        // a checkpoint's file: chunk manifest, or an older full copy
        let find = |cp: &str| [".chunks", ".disk"].iter().map(|x| dir.join(format!("{cp}{x}"))).find(|p| p.exists());
        if op == "list" {
            let mut v: Vec<serde_json::Value> = fs::read_dir(&dir).map(|d| d.flatten().filter_map(|e| { let f = e.file_name().to_str()?.to_string(); cp_name(&f).map(str::to_string) }).map(|n| {
                let n = n.as_str();
                let m = meta(n);
                serde_json::json!({ "name": n, "created": m["created"].as_u64().unwrap_or(0), "notes": m["notes"].as_str().unwrap_or("") })
            }).collect()).unwrap_or_default();
            v.sort_by(|a, b| (a["created"].as_u64(), a["name"].as_str()).cmp(&(b["created"].as_u64(), b["name"].as_str())));
            return Ok(serde_json::to_string(&v).unwrap());
        }
        let cp = cp.ok_or("missing argument: checkpoint")?;
        valid_name(cp).map_err(|e| e.replace("VM name", "checkpoint name"))?;
        let found = find(cp);
        let file = found.clone().unwrap_or_else(|| dir.join(format!("{cp}.chunks")));
        if op == "rename" || op == "notes" {
            if found.is_none() { return Err(format!("no checkpoint {cp}")); }
            let mut m = meta(cp);
            if op == "notes" {
                let n = notes.ok_or("missing argument: notes")?;
                if n.len() > 4096 { return Err("notes: at most 4096 bytes".into()); }
                m["notes"] = n.into();
                write_meta(cp, &m)?;
                return Ok(format!("notes of checkpoint {cp} saved"));
            }
            let new = new_name.ok_or("missing argument: new_name")?;
            valid_name(new).map_err(|e| e.replace("VM name", "checkpoint name"))?;
            if find(new).is_some() { return Err(format!("checkpoint {new} already exists")); }
            let to = dir.join(format!("{new}.{}", file.extension().and_then(|x| x.to_str()).unwrap_or("chunks")));
            fs::rename(&file, &to).map_err(|e| e.to_string())?;
            let _ = fs::remove_file(dir.join(format!("{cp}.json")));
            write_meta(new, &m)?;
            return Ok(format!("renamed checkpoint {cp} to {new}"));
        }
        if notes.is_some_and(|n| n.len() > 4096) { return Err("notes: at most 4096 bytes".into()); }
        let disk = vm.disk.as_ref().ok_or(format!("{name} has no disk to checkpoint"))?;
        let live = running(name);
        match op {
            "create" => {
                if found.is_some() { return Err(format!("checkpoint {cp} already exists")); }
                fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let stored = std::cell::Cell::new(0u64);
                let save = || crate::chunks::save(Path::new(disk), &store, &file).map(|s| stored.set(s.new_bytes));
                let size = || format!("; {} MB of new data stored", stored.get().div_ceil(1 << 20));
                // the copy keeps the disk's mtime, so the time is stored explicitly
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                let meta = serde_json::json!({ "created": now, "notes": notes.unwrap_or(""), "live": live });
                if !live {
                    save().and_then(|_| write_meta(cp, &meta)).inspect_err(|_| { let _ = fs::remove_file(&file); })?;
                    return Ok(format!("checkpoint {cp} created{}", size()));
                }
                let resumed = self.live_copy(&vm, disk, &file, save, || write_meta(cp, &meta))?;
                Ok(format!("checkpoint {cp} created while running (the VM paused while its disk was read){}{resumed}", size()))
            }
            "restore" => {
                if found.is_none() { return Err(format!("no checkpoint {cp}")); }
                // a running VM is turned off first: what it holds in memory belongs to the disk being replaced
                if live { self.stop(name)?; }
                // refuse if another running VM also attaches this disk
                self.refuse_if_in_use(&[disk.as_str()])?;
                // copy to a temp file first, so a failed copy never leaves a half-written disk
                let tmp = PathBuf::from(format!("{disk}.restoring"));
                let built = if file.extension().is_some_and(|x| x == "disk") { fs::copy(&file, &tmp).map(|_| ()).map_err(|e| e.to_string()) }
                    else { crate::chunks::restore(&file, &store, &tmp) };
                let r = built.and_then(|_| {
                    // OpenVMM's vm worker may hold the disk a moment after the VM process ended
                    let mut tries = 0;
                    loop {
                        match fs::rename(&tmp, disk) {
                            Err(_) if tries < 40 => { tries += 1; std::thread::sleep(std::time::Duration::from_millis(250)); }
                            r => break r.map_err(|e| e.to_string()),
                        }
                    }
                });
                if r.is_err() { let _ = fs::remove_file(&tmp); }
                if !live { return r.map(|_| format!("restored {cp}")); }
                // started again either way: a failed restore leaves the VM on its old disk, running as before
                let started = self.start(name, false);
                match (r, started) {
                    (Ok(_), Ok(_)) => Ok(format!("restored {cp} and started {name} again")),
                    (Ok(_), Err(e)) => Err(format!("restored {cp}, but {name} did not start again: {e}")),
                    (Err(e), Ok(_)) => Err(format!("restore of {cp} failed: {e}; {name} runs on its old disk again")),
                    (Err(e), Err(s)) => Err(format!("restore of {cp} failed: {e}; {name} is off, and starting it failed: {s}")),
                }
            }
            "delete" => {
                if found.is_none() { return Err(format!("no checkpoint {cp}")); }
                fs::remove_file(&file).map_err(|e| e.to_string())?;
                let _ = fs::remove_file(dir.join(format!("{cp}.json")));
                // the manifest went first: the chunks only it used are now free
                // every remaining manifest, or no sweep at all: a chunk is freed only when nothing can use it
                let left: Result<Vec<PathBuf>, String> = fs::read_dir(&dir).map_err(|e| e.to_string())
                    .and_then(|d| d.map(|e| e.map(|e| e.path()).map_err(|e| e.to_string())).collect::<Result<Vec<_>, _>>())
                    .map(|v| v.into_iter().filter(|p| p.extension().is_some_and(|x| x == "chunks")).collect());
                match left.and_then(|left| crate::chunks::sweep(&store, &left)) {
                    Ok(freed) => Ok(format!("checkpoint {cp} deleted; {} MB freed", freed.div_ceil(1 << 20))),
                    Err(e) => Ok(format!("checkpoint {cp} deleted; its chunks were kept, as another checkpoint could not be read: {e}")),
                }
            }
            _ => Err(format!("unknown checkpoint operation {op}")),
        }
    }

/// Copies a running VM's disk: the guest flushes its write caches (agent, best effort), the VM pauses for the
    /// copy and resumes after it. Crash-consistent, like pulling the power at that moment, minus the guest's cache.
    /// `saved` runs once the copy is good, before the resume; the result is a note for the reply.
    pub(crate) fn live_copy(&self, vm: &VmConfig, disk: &str, to: &Path, copy: impl FnOnce() -> Result<(), String>, saved: impl FnOnce() -> Result<(), String>) -> Result<String, String> {
        let t = std::time::Duration::from_secs(30);
        let was = paused(&vm.name);
        // a paused guest cannot answer: no flush then
        if !was && vm.agent && Self::agent_connected(&vm.name) {
            // a Windows guest's PowerShell has no sync: it flushes each volume its way
            if let Ok((code, _, _)) = self.exec(&vm.name, "sync", t) {
                if code != 0 { let _ = self.exec(&vm.name, "Get-Volume | Where-Object DriveLetter | ForEach-Object { Write-VolumeCache $_.DriveLetter }", t); }
            }
        }
        let mark = self.dir(&vm.name).join(CHECKPOINTING);
        if !was {
            fs::write(&mark, to.display().to_string()).map_err(|e| e.to_string())?;
            // returns once OpenVMM confirms: processors and in-flight disk I/O stopped
            if let Err(e) = self.pause(&vm.name, true) {
                if !paused(&vm.name) || self.pause(&vm.name, false).is_ok() { let _ = fs::remove_file(&mark); }
                return Err(e);
            }
        }
        let stamp = || fs::metadata(disk).ok().map(|m| (m.len(), m.modified().ok()));
        let before = stamp();
        let r = copy()
            // a write during the copy would make it neither the old disk nor the new one
            // a cheap second guard (NTFS may update the time lazily): a disk that visibly changed is no checkpoint
            .and_then(|_| if stamp() == before { Ok(()) } else { Err("the disk changed during the copy; try again".into()) })
            .and_then(|_| saved());
        if r.is_err() { let _ = fs::remove_file(to); }
        // the copy is complete (or gone): a daemon that ends before the resume must only resume, not delete it.
        // If the marker cannot say so, the copy goes, rather than a marker that names a kept checkpoint
        let mut r = r;
        if !was && fs::write(&mark, "").is_err() && fs::remove_file(&mark).is_err() && r.is_ok() {
            let _ = fs::remove_file(to);
            let _ = fs::remove_file(to.with_extension("json"));
            r = Err("the checkpoint's recovery marker could not be updated; the copy was discarded".into());
        }
        if was { return r.map(|_| String::new()); }
        let resumed = self.pause(&vm.name, false);
        if resumed.is_ok() { let _ = fs::remove_file(&mark); }
        match (r, resumed) {
            (r, Ok(())) => r.map(|_| String::new()),
            (Ok(()), Err(e)) => Ok(format!("; {} did not resume: {e}; resume it with vm_resume", vm.name)),
            (Err(c), Err(e)) => Err(format!("{c}; and {} did not resume: {e}", vm.name)),
        }
    }

    /// Pause (`true`) or resume a running VM through OpenVMM's REPL on its stdin.
    pub fn pause(&self, name: &str, pause: bool) -> Result<(), String> {
        self.load(name)?;
        if !running(name) { return Err(format!("{name} is not running")); }
        if paused(name) == pause { return Err(format!("{name} is {}", if pause { "already paused" } else { "not paused" })); }
        let log = self.dir(name).join("openvmm.log");
        let from = fs::metadata(&log).map(|m| m.len()).unwrap_or(0);
        self.send_console(name, if pause { "pause" } else { "resume" })?;
        {
            let mut p = lock(&PAUSED);
            if pause { p.push(name.to_string()) } else { p.retain(|n| n != name) }
        }
        // kept in vm.json too: the VM stays frozen across a daemon restart. "Paused" is written only once OpenVMM
        // confirmed it: a live checkpoint trusts that flag.
        let remember = || if let Ok(mut vm) = self.load(name) {
            if let Some(r) = vm.run.as_mut() { r.paused = pause; }
            if let Err(e) = self.save(&vm) { crate::host::event(true, &format!("VM {name}: saving its pause state: {e}")); }
        };
        if !pause {
            remember();
            // the resume an unfinished live checkpoint asked for is done; a copy it could not delete stays named
            self.clear_partial(name);
            let cp = self.dir(name).join(CHECKPOINTING);
            if fs::read_to_string(&cp).is_ok_and(|s| s.trim().is_empty()) { let _ = fs::remove_file(&cp); }
            return Ok(());
        }
        // the REPL answers at once and pauses in the background: OpenVMM logs when its processors and devices
        // (in-flight disk I/O included) have stopped, and only then is the VM paused
        let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let tail = read_tail_from(&log, from);
            if tail.contains("pause complete") || tail.contains("already paused") { remember(); return Ok(()); }
            if std::time::Instant::now() > end || !running(name) {
                // not paused as far as anyone knows: a live checkpoint must not take this VM for one whose disk rests
                lock(&PAUSED).retain(|n| n != name);
                let _ = self.send_console(name, "resume");
                return Err(format!("{name}: OpenVMM did not confirm the pause within 30 s"));
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    /// Number of checkpoints of a VM (vm_list).
    pub fn checkpoint_count(&self, name: &str) -> usize {
        fs::read_dir(self.dir(name).join("checkpoints")).map(|d| d.flatten().filter(|e| cp_name(&e.file_name().to_string_lossy()).is_some()).count()).unwrap_or(0)
    }

    /// Copies a stopped VM to `new_name`. Full: every writable disk is copied into the new VM's folder.
    /// Linked: the clone shares the source's files, so only VMs without writable disks (Linux direct boot) qualify.
    /// The clone gets no static MAC, no host port forwards and its own VNC port, so it can run beside the source.
    pub fn clone_vm(&self, name: &str, new_name: &str, linked: bool) -> Result<(), String> {
        let src = self.load(name)?;
        valid_name(new_name)?;
        if running(name) { return Err(format!("{name} is running; stop it first")); }
        if self.exists(new_name) { return Err(format!("VM {new_name} already exists")); }
        let writable = src.disk.is_some() || src.settings.drives.iter().any(|d| !d.dvd && !d.read_only);
        // shortcut: no linked clones of disks: OpenVMM cannot boot a differencing chain (disk_create flattens them)
        if linked && writable { return Err("a linked clone would share writable disks, and OpenVMM cannot boot differencing disks; make a full copy".into()); }
        let dir = self.new_dir(new_name)?;
        let mut vm = VmConfig { name: new_name.to_string(), pid: None, run: None, ..src.clone() };
        vm.settings.mac.clear();
        vm.settings.port_forwards.clear();
        let copy = |from: &str, to: &str| -> Result<String, String> {
            let ext = Path::new(from).extension().and_then(|x| x.to_str()).unwrap_or("img");
            let dest = dir.join(format!("{to}.{ext}"));
            fs::copy(from, &dest).map_err(|e| format!("copying {from}: {e}"))?;
            Ok(dest.display().to_string())
        };
        let r = (|| {
            if !linked {
                if let Some(d) = &src.disk { vm.disk = Some(copy(d, "disk")?); }
                for (i, d) in vm.settings.drives.iter_mut().enumerate() {
                    if !d.dvd && !d.read_only { d.path = copy(&d.path, &format!("drive{i}"))?; }
                }
            }
            if vm.settings.vnc_port.is_some() { vm.settings.vnc_port = Some(crate::agent::free_port()?); }
            // the clone's guest holds the source's agent public key: without the key pair its agent would refuse us
            let key = self.dir(name).join("agent.key");
            if key.exists() { fs::copy(&key, dir.join("agent.key")).map_err(|e| format!("copying the agent key: {e}"))?; }
            self.create(vm)
        })();
        if r.is_err() {
            self.abandon_dir(&dir);
            let _ = fs::remove_dir_all(&dir);
        }
        r
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        let vm = self.load(name)?;
        if running(&vm.name) { return Err(format!("{name} is running; stop it first")); }
        fs::remove_dir_all(self.dir(name)).map_err(|e| e.to_string())?;
        // per-VM state kept in memory goes with it
        lock(&IPS).get_or_insert_with(HashMap::new).remove(name);
        lock(&CPU).get_or_insert_with(HashMap::new).remove(name);
        lock(&PAUSED).retain(|n| n != name);
        lock(&AGENT_CALLS).remove(name);
        crate::linux::forget_job(name);
        crate::database::forget_vm(name);
        Ok(())
    }

    /// Runs a shell command in the guest through the agent. Returns (exit code, stdout, stderr).
    pub fn exec(&self, name: &str, sh: &str, timeout: std::time::Duration) -> Result<(i64, String, String), String> {
        self.agent_call(name, "exec", sh, "", timeout)
    }

    /// One agent op (exec, info) with an optional shell ("cmd" on Windows guests).
    pub fn agent_call(&self, name: &str, op: &str, sh: &str, shell: &str, timeout: std::time::Duration) -> Result<(i64, String, String), String> {
        let vm = self.load(name)?;
        if !vm.agent { return Err(format!("{name} has no guest agent (create it with agent: true)")); }
        if !running(name) { return Err(format!("{name} is not running")); }
        // one call per VM at a time: OpenVMM's COM2 listener takes a single connection
        let turn = lock(&AGENT_CALLS).entry(name.to_string()).or_default().clone();
        let _one = lock(&turn);
        // take the connection out so a long command does not block other VMs' calls
        let (port, conn) = {
            let mut g = lock(&AGENTS);
            let e = g.get_or_insert_with(HashMap::new).get_mut(name).ok_or(format!("{name}: agent port unknown"))?;
            (e.0, e.1.take())
        };
        let started = std::time::Instant::now();
        let mut conn = match conn {
            Some(c) => c,
            None => {
                let mut c = crate::agent::AgentConn::connect(port, crate::agent::vm_key(&self.dir(name), false)?)?;
                c.wait_ready(timeout.min(std::time::Duration::from_secs(90)))?;
                c
            }
        };
        let left = timeout.saturating_sub(started.elapsed()).max(std::time::Duration::from_secs(1));
        let r = conn.call(op, sh, shell, left);
        // a refused op still leaves a working connection (only put back if the VM was not restarted on a new port)
        if r.as_ref().is_ok() || r.as_ref().is_err_and(|e| e.starts_with("guest agent: ")) {
            if let Some(e) = lock(&AGENTS).get_or_insert_with(HashMap::new).get_mut(name) {
                if e.0 == port { e.1 = Some(conn); }
            }
        } // on error the connection is dropped and re-established next time
        r
    }

    /// Whether the VM's agent has answered on its current connection.
    pub fn agent_connected(name: &str) -> bool {
        lock(&AGENTS).get_or_insert_with(HashMap::new).get(name).is_some_and(|e| e.1.is_some())
    }

    /// Whether the running instance has the agent channel wired (it was started with agent: true).
    pub fn agent_wired(name: &str) -> bool {
        lock(&AGENTS).get_or_insert_with(HashMap::new).contains_key(name)
    }

    /// Last `lines` lines of the VM's serial console.
    pub fn serial(&self, name: &str, lines: usize) -> Result<String, String> {
        self.load(name)?;
        Ok(tail_lines(&self.serial_log(name), lines))
    }
}

/// The last `lines` lines of a file, reading only its end (serial logs grow to 10 MB).
pub(crate) fn tail_lines(path: &Path, lines: usize) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = fs::File::open(path) else { return String::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut want = (lines as u64).saturating_add(1).saturating_mul(256);
    loop {
        let from = len.saturating_sub(want);
        let mut b = Vec::new();
        if f.seek(SeekFrom::Start(from)).is_err() || (&mut f).take(len - from).read_to_end(&mut b).is_err() { return String::new(); }
        let s = String::from_utf8_lossy(&b);
        let all: Vec<&str> = s.lines().collect();
        // the first line read may be cut: only use it when the read started at the beginning
        if from == 0 || all.len() > lines { return all[all.len().saturating_sub(lines)..].join("\n"); }
        want = want.saturating_mul(4);
    }
}

/// Reads only newly appended bytes of `path` starting at `from` (bounded to 4 MiB).
fn read_tail_from(path: &Path, from: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = fs::File::open(path) else { return String::new() };
    let mut b = Vec::new();
    if f.seek(SeekFrom::Start(from)).is_err() || f.take(4 << 20).read_to_end(&mut b).is_err() { return String::new(); }
    String::from_utf8_lossy(&b).into_owned()
}

/// Checks BIOS IDE drive-count and virtio_root disk-format rules at create/configure time, not only at start.
fn check_storage_rules(disk: &Option<String>, st: &Settings) -> Result<(), String> {
    if st.firmware == "bios" {
        let ide_count = usize::from(disk.is_some()) + st.drives.iter().filter(|d| d.bus != "nvme").count();
        if ide_count > 4 { return Err("BIOS VMs have 2 IDE channels: at most 4 drives".into()); }
    }
    if st.virtio_root_disk() && disk.as_deref().is_some_and(|d| [".vhd", ".vhdx", ".vmdk"].iter().any(|e| d.to_ascii_lowercase().ends_with(e))) {
        return Err("virtio_root needs a raw disk image (like disk.img), not a VHD, VHDX or VMDK".into());
    }
    Ok(())
}

/// Disk paths go into OpenVMM's comma-separated `file:PATH,ro,...` options: a comma would add options.
fn no_comma(path: &str) -> Result<(), String> {
    if path.contains(',') { Err(format!("disk paths cannot contain a comma: {path}")) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_ceiling() {
        assert!(memory_ok(1024, 0).is_ok() && memory_ok(1025, 0).is_ok() && memory_ok(1024, 4096).is_ok());
        assert!(memory_ok(1024, 1024).is_ok(), "a VM grown to its maximum starts again");
        assert!(memory_ok(4096, 1024).is_err(), "max below memory_mb");
        assert!(memory_ok(1025, 4096).is_err() && memory_ok(1024, 4095).is_err(), "2 MB blocks");
        assert!(memory_ok(64, 0).is_err() && memory_ok(1024, 2_000_000).is_err());
        assert!(Settings { max_memory_mb: 4096, nested_virt: true, firmware: "bios".into(), ..Default::default() }.validate(false).is_err());
    }

    #[test]
    fn load_goes_by_the_exact_name_and_a_folder_that_exists_is_left_alone() {
        let root = std::env::temp_dir().join(format!("rhyper-names-{}", std::process::id()));
        let store = Store { root: root.clone(), openvmm: "openvmm.exe".into() };
        if store.roots().len() != 1 { return; } // this machine's vm_dir setting would take the new folders
        fs::create_dir_all(root.join("Web")).unwrap();
        store.save(&VmConfig { name: "Web".into(), ..Default::default() }).unwrap();
        assert!(store.load("Web").is_ok());
        assert!(store.load("web").unwrap_err().contains("no VM named web"), "another case is another name");
        // an ISO library that happens to sit where a new VM would go
        fs::create_dir_all(root.join("ISO")).unwrap();
        fs::write(root.join("ISO").join("a.iso"), b"x").unwrap();
        assert!(store.new_dir("ISO").is_err());
        let kernel = root.join("ISO").join("a.iso").display().to_string();
        let r = store.create(VmConfig { name: "ISO".into(), cpus: 1, memory_mb: 512, kernel: Some(kernel), ..Default::default() });
        assert!(r.is_err() && root.join("ISO").join("a.iso").is_file() && !root.join("ISO").join("vm.json").exists(), "{r:?}");
        // a folder new_dir made is create's to fill, and a failed create takes its own folder back
        let k2 = root.join("ISO").join("a.iso").display().to_string();
        store.new_dir("ok").unwrap();
        store.create(VmConfig { name: "ok".into(), cpus: 1, memory_mb: 512, kernel: Some(k2.clone()), ..Default::default() }).unwrap();
        assert!(store.create(VmConfig { name: "bad".into(), cpus: 1, memory_mb: 512, kernel: Some(k2), agent: true, initrd: Some(root.join("missing").display().to_string()), ..Default::default() }).is_err());
        assert!(!root.join("bad").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_drive_counts_as_a_vm_disk_so_the_pxe_entry_is_not_written_over_it() {
        let root = std::env::temp_dir().join(format!("rhyper-pxe-alias-{}", std::process::id()));
        let store = Store { root: root.clone(), openvmm: "openvmm.exe".into() };
        if store.roots().len() != 1 { return; } // this machine's vm_dir setting would list other folders
        fs::create_dir_all(root.join("a")).unwrap();
        let entry = root.join("b.json");
        fs::write(&entry, b"data").unwrap();
        let mut vm = VmConfig { name: "a".into(), ..Default::default() };
        vm.settings.drives.push(Drive { path: entry.display().to_string(), bus: "scsi".into(), ..Default::default() });
        store.save(&vm).unwrap();
        assert!(store.is_vm_disk(&entry) && !store.is_vm_disk(&root.join("other.json")));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn nested_runs_gen1_without_vmbus() {
        let store = Store { root: std::env::temp_dir(), openvmm: PathBuf::from(r"C:\x\openvmm.exe") };
        let mut st = Settings { nested_virt: true, virtio_root: true, network: true, vnc_port: Some(5999), ..Default::default() };
        st.drives.push(Drive { path: "seed.iso".into(), dvd: true, read_only: true, ..Default::default() });
        let vm = VmConfig { name: "n".into(), cpus: 1, memory_mb: 512, kernel: None, initrd: None, cmdline: String::new(),
            disk: Some("disk.img".into()), pid: None, run: None, agent: true, settings: st };
        assert!(store.settings_args(&vm).unwrap_err().contains("bios"), "UEFI is refused");
        assert!(vm.settings.validate(false).unwrap_err().contains("bios"), "refused when saved too");
        let bios = Settings { firmware: "bios".into(), drives: vec![], ..vm.settings.clone() };
        assert_eq!(bios.validate(false), Ok(()));
        assert!(bios.validate(true).unwrap_err().contains("direct kernel"));
        let plain = Settings { virtio_root: true, ..Default::default() };
        assert!(plain.validate(false).unwrap_err().contains("virtio_root"), "virtio_root needs nested bios");
        assert!(bios.virtio_root_disk() == bios.virtio_root && !plain.virtio_root_disk());
        let mut vm = vm;
        vm.settings.firmware = "bios".into();
        let k = VmConfig { kernel: Some("vmlinuz".into()), ..vm.clone() };
        assert!(store.settings_args(&k).unwrap_err().contains("direct kernel"), "refused at start too");
        let v = VmConfig { disk: Some(r"C:\vm\disk.VHDX".into()), ..vm.clone() };
        assert!(store.settings_args(&v).unwrap_err().contains("raw disk"));
        // the BIOS ROMs come from WinSxS: skip where Windows has none (CI images without Hyper-V files)
        let Ok(a) = store.settings_args(&vm) else { return };
        let a = a.join(" ");
        assert!(a.contains("--pcat ") && a.contains("--no-vmbus") && !a.contains("vmbus-scsi"), "{a}");
        assert!(a.contains("--ide file:disk.img,ro,p,0") && a.contains("--ide file:seed.iso,dvd,p,1") && a.contains("--virtio-blk file:disk.img"), "{a}");
        assert!(a.contains("--virtio-net consomme") && !a.contains("--net "), "{a}");
        assert!(a.contains("--vnc --vnc-port 5999 --virtio-input") && !a.contains("--gfx"), "{a}");
    }
    #[test]
    fn display_resolution_is_offered_through_the_video_device() {
        // dev layout: the firmware is looked up two levels above target\<profile>, and only named, not opened
        let store = Store { root: std::env::temp_dir(), openvmm: PathBuf::from(r"C:\x\target\debug\openvmm.exe") };
        let st = Settings { vnc_port: Some(5998), display_resolution: "1920x1080".into(), ..Default::default() };
        let vm = VmConfig { name: "r".into(), cpus: 1, memory_mb: 512, kernel: None, initrd: None, cmdline: String::new(),
            disk: Some("disk.vhd".into()), pid: None, run: None, agent: false, settings: st };
        let bad = |s: Settings| s.validate(false).unwrap_err();
        assert!(bad(Settings { display_resolution: "1920x1200".into(), ..vm.settings.clone() }).contains("display_resolution must be one of"));
        assert!(bad(Settings { vnc_port: None, ..vm.settings.clone() }).contains("vnc_port"));
        assert!(bad(Settings { firmware: "bios".into(), ..vm.settings.clone() }).contains("UEFI"));
        let a = store.settings_args(&vm).unwrap().join(" ");
        assert!(a.contains("--gfx --vnc-port 5998 --video-resolution 1920x1080"), "{a}");
    }
    #[test]
    fn tail_reads_the_end() {
        let f = std::env::temp_dir().join(format!("rhyper-tail-{}", std::process::id()));
        let text: String = (0..5000).map(|i| format!("line {i}\n")).collect();
        fs::write(&f, &text).unwrap();
        assert_eq!(tail_lines(&f, 2), "line 4998\nline 4999");
        assert_eq!(tail_lines(&f, 10_000).lines().count(), 5000);
        assert_eq!(tail_lines(&f, 0), "");
        assert_eq!(tail_lines(&f, usize::MAX).lines().count(), 5000, "a huge count must not wrap to zero and loop");
        let _ = fs::remove_file(f);
        assert_eq!(tail_lines(Path::new("does-not-exist"), 3), "");
    }
    #[test]
    fn reboot_is_not_halt() {
        let reboot = "INFO openvmm_entry::vm_controller:  guest halted reason=Reset\nINFO openvmm_entry::vm_controller:  resetting VM on guest power event\n";
        assert!(!halted(reboot));
        assert!(halted(&format!("{reboot}INFO openvmm_entry::vm_controller:  guest halted reason=PowerOff\nINFO openvmm_entry::repl:  guest halted reason=\"PowerOff\"\n")));
    }
    #[test]
    fn names() {
        assert!(valid_name("web-01_a").is_ok());
        for bad in ["", "../x", "a b", "a\\b", &"x".repeat(65)] { assert!(valid_name(bad).is_err(), "{bad}"); }
    }

    #[test]
    fn checkpoint_crud_shutdown_and_bios_rules() {
        let root = std::env::temp_dir().join(format!("rhyper-vm-state-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let store = Store { root: root.clone(), openvmm: "openvmm.exe".into() };
        if store.roots().len() != 1 { return; }
        let disk = root.join("d.raw");
        fs::create_dir_all(&root).unwrap();
        fs::write(&disk, vec![1u8; 4096]).unwrap();
        // shutdown fails cleanly on missing VM
        assert!(store.shutdown("missing", std::time::Duration::from_secs(5)).is_err());
        // empty boot_order and BIOS SMBIOS rules rejected upfront
        assert!(Settings { firmware: "bios".into(), boot_order: vec!["".into()], ..Default::default() }.validate(false).is_err());
        assert!(Settings { firmware: "bios".into(), smbios_manufacturer: "Acme".into(), ..Default::default() }.validate(false).is_err());
        let vm = VmConfig { name: "cpvm".into(), cpus: 1, memory_mb: 512, disk: Some(disk.display().to_string()), ..Default::default() };
        store.create(vm).unwrap();
        // checkpoint create enforces 4096-byte notes limit
        assert!(store.checkpoint("cpvm", "create", Some("c1"), None, Some(&"x".repeat(4097))).is_err());
        store.checkpoint("cpvm", "create", Some("c1"), None, Some("initial")).unwrap();
        fs::write(&disk, vec![2u8; 4096]).unwrap();
        store.checkpoint("cpvm", "rename", Some("c1"), Some("c2"), None).unwrap();
        store.checkpoint("cpvm", "restore", Some("c2"), None, None).unwrap();
        assert_eq!(fs::read(&disk).unwrap(), vec![1u8; 4096]);
        store.checkpoint("cpvm", "delete", Some("c2"), None, None).unwrap();
        assert_eq!(store.checkpoint_count("cpvm"), 0);
        // clear_partial only deletes files inside checkpoints/
        let cp_dir = store.dir("cpvm").join("checkpoints");
        fs::create_dir_all(&cp_dir).unwrap();
        let outside = root.join("keep.txt");
        fs::write(&outside, b"keep").unwrap();
        fs::write(store.dir("cpvm").join(CHECKPOINTING), outside.display().to_string()).unwrap();
        store.clear_partial("cpvm");
        assert!(outside.exists());
        let _ = fs::remove_dir_all(&root);
    }
}

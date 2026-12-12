//! VM definitions on disk and their OpenVMM processes.

use serde::{Deserialize, Serialize};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

/// Every VM this daemon started, by name. Holding the Child keeps OpenVMM's stdin open
/// (it stops the VM when its console input closes) and gives exact liveness.
// shortcut: VMs live as long as the daemon; switch to OpenVMM's --rpc control to survive daemon restarts.
static VMS: Mutex<Option<HashMap<String, Child>>> = Mutex::new(None);
/// Agent serial port and open connection of each running VM that has the agent.
static AGENTS: Mutex<Option<HashMap<String, (u16, Option<crate::agent::AgentConn>)>>> = Mutex::new(None);

/// OpenVMM keeps running after its guest powers off; end it then, so the VM reads as stopped.
fn watch_for_halt(name: String, log: PathBuf, pid: u32) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let mut g = VMS.lock().unwrap();
        let Some(child) = g.get_or_insert_with(HashMap::new).get_mut(&name) else { return };
        if child.id() != pid || !matches!(child.try_wait(), Ok(None)) { return } // stopped, or restarted
        if fs::read_to_string(&log).map(|l| l.contains("guest halted")).unwrap_or(false) {
            let _ = child.kill();
            let _ = child.wait();
            g.as_mut().unwrap().remove(&name);
            AGENTS.lock().unwrap().get_or_insert_with(HashMap::new).remove(&name);
            return;
        }
    });
}

/// True while the OpenVMM process this daemon started for `name` has not exited.
pub fn running(name: &str) -> bool {
    let mut g = VMS.lock().unwrap();
    let map = g.get_or_insert_with(HashMap::new);
    match map.get_mut(name).map(|c| c.try_wait()) {
        Some(Ok(None)) => true,
        Some(_) => { map.remove(name); false }
        None => false,
    }
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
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
    /// Inject the rhyper guest agent (Linux direct boot with an initrd).
    #[serde(default)]
    pub agent: bool,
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
    fn dir(&self, name: &str) -> PathBuf { self.root.join(name) }
    fn cfg_path(&self, name: &str) -> PathBuf { self.dir(name).join("vm.json") }
    pub fn serial_log(&self, name: &str) -> PathBuf { self.dir(name).join("serial.log") }
    fn agent_initrd(&self, name: &str) -> PathBuf { self.dir(name).join("initrd.rhyper") }

    pub fn load(&self, name: &str) -> Result<VmConfig, String> {
        valid_name(name)?;
        let s = fs::read_to_string(self.cfg_path(name)).map_err(|_| format!("no VM named {name}"))?;
        serde_json::from_str(&s).map_err(|e| format!("{name}: corrupt vm.json: {e}"))
    }

    fn save(&self, vm: &VmConfig) -> Result<(), String> {
        fs::create_dir_all(self.dir(&vm.name)).map_err(|e| e.to_string())?;
        fs::write(self.cfg_path(&vm.name), serde_json::to_string_pretty(vm).unwrap()).map_err(|e| e.to_string())
    }

    pub fn list(&self) -> Vec<(VmConfig, bool)> {
        let Ok(entries) = fs::read_dir(&self.root) else { return vec![] };
        let mut out: Vec<_> = entries
            .flatten()
            .filter_map(|e| self.load(&e.file_name().to_string_lossy()).ok())
            .map(|vm| { let r = running(&vm.name); (vm, r) })
            .collect();
        out.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        out
    }

    pub fn create(&self, vm: VmConfig) -> Result<(), String> {
        valid_name(&vm.name)?;
        if self.cfg_path(&vm.name).exists() { return Err(format!("VM {} already exists", vm.name)); }
        if !(1..=64).contains(&vm.cpus) { return Err("cpus must be 1-64".into()); }
        if !(128..=1_048_576).contains(&vm.memory_mb) { return Err("memory_mb must be 128-1048576".into()); }
        if vm.kernel.is_none() && vm.disk.is_none() {
            return Err("give kernel (Linux direct boot) or disk (UEFI boot); with both, the disk is attached to the Linux VM".into());
        }
        for f in [&vm.kernel, &vm.initrd, &vm.disk].into_iter().flatten() {
            if !Path::new(f).is_file() { return Err(format!("file not found: {f}")); }
        }
        if vm.agent && vm.initrd.is_none() {
            return Err("agent needs Linux direct boot with an initrd".into());
        }
        let name = vm.name.clone();
        let original = vm.initrd.clone();
        let mut vm = vm;
        // VMDK, QCOW2, VDI, VHDX, dynamic VHD...: a fixed-VHD copy in the VM's folder; the original stays as it is
        let convert_from = match &vm.disk { Some(d) if !crate::disk::openvmm_native(d)? => Some(d.clone()), _ => None };
        if let Some(src) = &convert_from {
            fs::create_dir_all(self.dir(&name)).map_err(|e| e.to_string())?;
            let dest = self.dir(&name).join("disk.vhd").display().to_string();
            if let Err(e) = crate::disk::convert(src, &dest, "vhd") {
                let _ = fs::remove_dir_all(self.dir(&name));
                return Err(format!("converting {src}: {e}"));
            }
            vm.disk = Some(dest);
        }
        self.save(&VmConfig { pid: None, ..vm.clone() })?;
        if vm.agent {
            if let Err(e) = crate::agent::build_initrd(Path::new(original.as_deref().unwrap()), &self.agent_initrd(&name)) {
                let _ = fs::remove_dir_all(self.dir(&name));
                return Err(e);
            }
        }
        Ok(())
    }

    pub fn start(&self, name: &str) -> Result<u32, String> {
        let mut vm = self.load(name)?;
        if running(name) { return Err(format!("{name} is already running")); }
        let mut args: Vec<String> = vec!["-p".into(), vm.cpus.to_string(), "-m".into(), format!("{}M", vm.memory_mb)];
        let mut agent_port = None;
        if let Some(k) = &vm.kernel {
            args.extend(["-k".into(), k.clone()]);
            let mut cmdline = format!("console=ttyS0 {}", vm.cmdline);
            if vm.agent {
                args.extend(["-r".into(), self.agent_initrd(name).display().to_string()]);
                cmdline.push_str(" rdinit=/rhyper/init");
                let port = crate::agent::free_port()?;
                args.extend(["--com2".into(), format!("listen=tcp:127.0.0.1:{port}")]);
                agent_port = Some(port);
            } else if let Some(i) = &vm.initrd {
                args.extend(["-r".into(), i.clone()]);
            }
            args.extend(["-c".into(), cmdline.trim().to_string()]);
        }
        if let (Some(d), Some(_)) = (&vm.disk, &vm.kernel) {
            // VMBus (for the SCSI controller) needs the Hyper-V enlightenments
            args.extend(["--hv".into(), "--vmbus-scsi".into(), "id=scsi0".into(), "--disk".into(), format!("file:{d},on=scsi0")]);
        } else if let Some(d) = &vm.disk {
            let fw = self.openvmm.parent().and_then(|p| p.parent()).and_then(|p| p.parent())
                .map(|r| r.join(".packages/hyperv.uefi.mscoreuefi.x64.RELEASE/MsvmX64/RELEASE_VS2022/FV/MSVM.fd"))
                .ok_or("cannot locate UEFI firmware")?;
            args.extend(["--uefi".into(), format!("firmware={}", fw.display()), "--vmbus-scsi".into(), "id=scsi0".into(), "--disk".into(), format!("file:{d},on=scsi0")]);
        }
        args.extend(["--com1".into(), format!("file={}", self.serial_log(name).display())]);
        let child = Command::new(&self.openvmm)
            .args(&args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(fs::File::create(self.dir(name).join("openvmm.log")).map_err(|e| e.to_string())?)
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", self.openvmm.display()))?;
        let mut child = child;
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
        watch_for_halt(name.to_string(), self.dir(name).join("openvmm.log"), pid);
        VMS.lock().unwrap().get_or_insert_with(HashMap::new).insert(name.to_string(), child);
        if let Some(port) = agent_port {
            AGENTS.lock().unwrap().get_or_insert_with(HashMap::new).insert(name.to_string(), (port, None));
        }
        vm.pid = Some(pid);
        self.save(&vm)?;
        Ok(pid)
    }

    pub fn stop(&self, name: &str) -> Result<(), String> {
        let mut vm = self.load(name)?;
        let child = VMS.lock().unwrap().get_or_insert_with(HashMap::new).remove(name);
        let Some(mut child) = child else { return Err(format!("{name} is not running")) };
        if child.try_wait().map_err(|e| e.to_string())?.is_some() { return Err(format!("{name} is not running")); }
        AGENTS.lock().unwrap().get_or_insert_with(HashMap::new).remove(name);
        child.kill().map_err(|e| e.to_string())?;
        child.wait().map_err(|e| e.to_string())?;
        vm.pid = None;
        self.save(&vm)
    }

/// Clean guest shutdown through the agent (Hyper-V "Shut down"), waiting for the VM to power off.
    pub fn shutdown(&self, name: &str, timeout: std::time::Duration) -> Result<(), String> {
        // the reply may never come: the guest powers off underneath the agent
        let _ = self.exec(name, "sync; poweroff -f >/dev/null 2>&1 || poweroff", std::time::Duration::from_secs(5));
        let end = std::time::Instant::now() + timeout;
        while running(name) {
            if std::time::Instant::now() > end { return Err(format!("{name} did not power off; use vm_stop to turn it off")); }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        AGENTS.lock().unwrap().get_or_insert_with(HashMap::new).remove(name);
        let mut vm = self.load(name)?;
        vm.pid = None;
        self.save(&vm)
    }

/// Checkpoints of a stopped VM's disk (Hyper-V's standard checkpoints, without memory state).
    // shortcut: full copies, and only while stopped; use differencing disks and OpenVMM save-state for live checkpoints.
    pub fn checkpoint(&self, name: &str, op: &str, cp: Option<&str>) -> Result<String, String> {
        let vm = self.load(name)?;
        let dir = self.dir(name).join("checkpoints");
        if op == "list" {
            let mut v: Vec<String> = fs::read_dir(&dir).map(|d| d.flatten().filter_map(|e| e.file_name().to_str()?.strip_suffix(".disk").map(str::to_string)).collect()).unwrap_or_default();
            v.sort();
            return Ok(serde_json::to_string(&v).unwrap());
        }
        let cp = cp.ok_or("missing argument: checkpoint")?;
        valid_name(cp)?;
        let disk = vm.disk.as_ref().ok_or(format!("{name} has no disk to checkpoint"))?;
        if running(name) { return Err(format!("{name} is running; stop it first")); }
        let file = dir.join(format!("{cp}.disk"));
        match op {
            "create" => {
                if file.exists() { return Err(format!("checkpoint {cp} already exists")); }
                fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                fs::copy(disk, &file).map_err(|e| e.to_string())?;
                Ok(format!("checkpoint {cp} created"))
            }
            "restore" => {
                if !file.exists() { return Err(format!("no checkpoint {cp}")); }
                // copy to a temp file first, so a failed copy never leaves a half-written disk
                let tmp = PathBuf::from(format!("{disk}.restoring"));
                fs::copy(&file, &tmp).map_err(|e| e.to_string())?;
                fs::rename(&tmp, disk).map_err(|e| e.to_string())?;
                Ok(format!("restored {cp}"))
            }
            "delete" => fs::remove_file(&file).map(|_| format!("checkpoint {cp} deleted")).map_err(|_| format!("no checkpoint {cp}")),
            _ => Err(format!("unknown checkpoint operation {op}")),
        }
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        let vm = self.load(name)?;
        if running(&vm.name) { return Err(format!("{name} is running; stop it first")); }
        fs::remove_dir_all(self.dir(name)).map_err(|e| e.to_string())
    }

    /// Runs a shell command in the guest through the agent. Returns (exit code, stdout, stderr).
    pub fn exec(&self, name: &str, sh: &str, timeout: std::time::Duration) -> Result<(i64, String, String), String> {
        let vm = self.load(name)?;
        if !vm.agent { return Err(format!("{name} has no guest agent (create it with agent: true)")); }
        if !running(name) { return Err(format!("{name} is not running")); }
        // take the connection out so a long command does not block other VMs' calls
        let (port, conn) = {
            let mut g = AGENTS.lock().unwrap();
            let e = g.get_or_insert_with(HashMap::new).get_mut(name).ok_or(format!("{name}: agent port unknown"))?;
            (e.0, e.1.take())
        };
        let mut conn = match conn {
            Some(c) => c,
            None => {
                let mut c = crate::agent::AgentConn::connect(port)?;
                c.wait_ready(std::time::Duration::from_secs(90))?;
                c
            }
        };
        let r = conn.exec(sh, timeout);
        if r.is_ok() {
            if let Some(e) = AGENTS.lock().unwrap().get_or_insert_with(HashMap::new).get_mut(name) { e.1 = Some(conn); }
        } // on error the connection is dropped and re-established next time
        r
    }

    /// Last `lines` lines of the VM's serial console.
    pub fn serial(&self, name: &str, lines: usize) -> Result<String, String> {
        self.load(name)?;
        let s = fs::read(self.serial_log(name)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let all: Vec<&str> = s.lines().collect();
        Ok(all[all.len().saturating_sub(lines)..].join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert!(valid_name("web-01_a").is_ok());
        for bad in ["", "../x", "a b", "a\\b", &"x".repeat(65)] { assert!(valid_name(bad).is_err(), "{bad}"); }
    }
}

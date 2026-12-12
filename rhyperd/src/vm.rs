//! VM definitions on disk and their OpenVMM processes.

use serde::{Deserialize, Serialize};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::Mutex;

/// OpenVMM stops its VM when its console input closes, so rhyperd holds every VM's stdin.
// shortcut: VMs live only as long as this rhyperd process; switch to OpenVMM's --rpc control when rhyperd runs as a service.
static HELD_STDIN: Mutex<Vec<(u32, ChildStdin)>> = Mutex::new(Vec::new());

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
            .map(|vm| { let r = running(vm.pid); (vm, r) })
            .collect();
        out.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        out
    }

    pub fn create(&self, vm: VmConfig) -> Result<(), String> {
        valid_name(&vm.name)?;
        if self.cfg_path(&vm.name).exists() { return Err(format!("VM {} already exists", vm.name)); }
        if !(1..=64).contains(&vm.cpus) { return Err("cpus must be 1-64".into()); }
        if !(128..=1_048_576).contains(&vm.memory_mb) { return Err("memory_mb must be 128-1048576".into()); }
        match (&vm.kernel, &vm.disk) {
            (Some(_), None) | (None, Some(_)) => {}
            _ => return Err("give either kernel (Linux direct boot) or disk (UEFI), not both or neither".into()),
        }
        for f in [&vm.kernel, &vm.initrd, &vm.disk].into_iter().flatten() {
            if !Path::new(f).is_file() { return Err(format!("file not found: {f}")); }
        }
        self.save(&VmConfig { pid: None, ..vm })
    }

    pub fn start(&self, name: &str) -> Result<u32, String> {
        let mut vm = self.load(name)?;
        if running(vm.pid) { return Err(format!("{name} is already running")); }
        let mut args: Vec<String> = vec!["-p".into(), vm.cpus.to_string(), "-m".into(), format!("{}M", vm.memory_mb)];
        if let Some(k) = &vm.kernel {
            args.extend(["-k".into(), k.clone()]);
            if let Some(i) = &vm.initrd { args.extend(["-r".into(), i.clone()]); }
            args.extend(["-c".into(), format!("console=ttyS0 {}", vm.cmdline).trim().to_string()]);
        }
        if let Some(d) = &vm.disk {
            let fw = self.openvmm.parent().and_then(|p| p.parent()).and_then(|p| p.parent())
                .map(|r| r.join(".packages/hyperv.uefi.mscoreuefi.x64.RELEASE/MsvmX64/RELEASE_VS2022/FV/MSVM.fd"))
                .ok_or("cannot locate UEFI firmware")?;
            args.extend(["--uefi".into(), format!("firmware={}", fw.display()), "--vmbus-scsi".into(), "id=scsi0".into(), "--disk".into(), format!("file:{d},on=scsi0")]);
        }
        args.extend(["--com1".into(), format!("file={}", self.serial_log(name).display())]);
        let mut child = Command::new(&self.openvmm)
            .args(&args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(fs::File::create(self.dir(name).join("openvmm.log")).map_err(|e| e.to_string())?)
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", self.openvmm.display()))?;
        HELD_STDIN.lock().unwrap().push((child.id(), child.stdin.take().unwrap()));
        vm.pid = Some(child.id());
        self.save(&vm)?;
        Ok(child.id())
    }

    pub fn stop(&self, name: &str) -> Result<(), String> {
        let mut vm = self.load(name)?;
        if !running(vm.pid) { return Err(format!("{name} is not running")); }
        let out = Command::new("taskkill").args(["/PID", &vm.pid.unwrap().to_string(), "/F"]).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| e.to_string())?;
        if !out.status.success() { return Err(String::from_utf8_lossy(&out.stderr).trim().to_string()); }
        HELD_STDIN.lock().unwrap().retain(|(pid, _)| Some(*pid) != vm.pid);
        vm.pid = None;
        self.save(&vm)
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        let vm = self.load(name)?;
        if running(vm.pid) { return Err(format!("{name} is running; stop it first")); }
        fs::remove_dir_all(self.dir(name)).map_err(|e| e.to_string())
    }

    /// Last `lines` lines of the VM's serial console.
    pub fn serial(&self, name: &str, lines: usize) -> Result<String, String> {
        self.load(name)?;
        let s = fs::read(self.serial_log(name)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let all: Vec<&str> = s.lines().collect();
        Ok(all[all.len().saturating_sub(lines)..].join("\n"))
    }
}

/// shortcut: liveness is "a process with this pid is openvmm.exe"; pid reuse by another openvmm is not detected. Upgrade to a job object held by rhyperd.
pub fn running(pid: Option<u32>) -> bool {
    let Some(pid) = pid else { return false };
    Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_ascii_lowercase().contains("\"openvmm.exe\""))
        .unwrap_or(false)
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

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
        match (&vm.kernel, &vm.disk) {
            (Some(_), None) | (None, Some(_)) => {}
            _ => return Err("give either kernel (Linux direct boot) or disk (UEFI), not both or neither".into()),
        }
        for f in [&vm.kernel, &vm.initrd, &vm.disk].into_iter().flatten() {
            if !Path::new(f).is_file() { return Err(format!("file not found: {f}")); }
        }
        if vm.agent && vm.initrd.is_none() {
            return Err("agent needs Linux direct boot with an initrd".into());
        }
        let name = vm.name.clone();
        let original = vm.initrd.clone();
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
        if let Some(d) = &vm.disk {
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
        let pid = child.id();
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

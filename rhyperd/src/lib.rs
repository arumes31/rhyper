//! rhyperd: manages OpenVMM VMs. One daemon (`rhyperd serve`) owns every VM;
//! `rhyperd mcp` and the desktop app talk to it.

pub mod agent;
pub mod agent_media;
pub mod daemon;
pub mod dhcp;
pub mod disk;
pub mod host;
pub mod linux;
pub mod linux_iso;
pub mod mcp;
pub mod node;
pub mod screen;
pub mod secret;
pub mod switch;
pub mod vm;
pub mod windows;
pub mod winrole;
pub mod service;
pub mod wsl;

use std::path::PathBuf;

/// `name` beside the running exe, where the installer puts rhyperd.exe, openvmm.exe and the guest agent.
pub fn beside_exe(name: &str) -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(|d| d.join(name)).filter(|p| p.is_file())
}

/// shortcut: paths come from env, then the install folder, then dev defaults; move to a config file when rhyperd runs as a service.
pub fn store_from_env() -> vm::Store {
    vm::Store {
        root: std::env::var_os("RHYPER_HOME").map(PathBuf::from).unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("ProgramData").unwrap_or("C:\\ProgramData".into())).join("rhyper").join("vms")
        }),
        openvmm: std::env::var_os("RHYPER_OPENVMM")
            .map(PathBuf::from)
            .or_else(|| beside_exe("openvmm.exe"))
            .unwrap_or_else(|| PathBuf::from(r"D:\BUILD\openvmm\target\debug\openvmm.exe")),
    }
}

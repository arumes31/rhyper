//! rhyperd: manages OpenVMM VMs. One daemon (`rhyperd serve`) owns every VM;
//! `rhyperd mcp` and the desktop app talk to it.

#![deny(unsafe_op_in_unsafe_fn)]
#![allow(clippy::type_complexity)] // tuple-heavy channel and cache types read fine in place
#![recursion_limit = "256"] // vm_database's schema is one large json! literal

pub mod agent;
pub mod agent_media;
pub mod chunks;
pub mod daemon;
pub mod database;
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
pub mod ssh;
pub mod wsl;

use std::path::PathBuf;

/// A Windows system program or DLL by full path (System32), never one found first on PATH or in the current folder.
pub fn system32(file: &str) -> PathBuf {
    windows_dir().join("System32").join(file)
}

/// %SystemRoot% (explorer.exe lives there).
pub fn windows_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into()))
}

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

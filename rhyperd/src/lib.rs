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
pub mod replica;
pub mod screen;
pub mod secret;
pub mod pxe;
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

/// Writes a file through a temporary one and a rename: a crash or power cut mid-write must not leave half a file,
/// which reads as "no switches" or "default settings".
pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}-{n}.tmp", std::process::id()));
    // synced before the rename: a rename alone can outlive a power cut that the data does not
    let r = std::fs::File::create(&tmp).and_then(|mut f| { std::io::Write::write_all(&mut f, data)?; f.sync_all() }).and_then(|_| std::fs::rename(&tmp, path));
    r.inspect_err(|_| { let _ = std::fs::remove_file(&tmp); })
}

/// `name` beside the running exe, where the installer puts rhyperd.exe, openvmm.exe and the guest agent.
pub fn beside_exe(name: &str) -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(|d| d.join(name)).filter(|p| p.is_file())
}

pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// NUL-terminated UTF-16 string for Win32 `*W` APIs.
pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Non-empty environment variable value (`RHYPER_HOME=""` counts as unset, never the current folder).
pub(crate) fn env_os(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

/// shortcut: paths come from env, then the install folder, then dev defaults; move to a config file when rhyperd runs as a service.
pub fn store_from_env() -> vm::Store {
    vm::Store {
        root: env_os("RHYPER_HOME").map(PathBuf::from).unwrap_or_else(|| {
            PathBuf::from(env_os("ProgramData").unwrap_or("C:\\ProgramData".into())).join("rhyper").join("vms")
        }),
        openvmm: env_os("RHYPER_OPENVMM")
            .map(PathBuf::from)
            .or_else(|| beside_exe("openvmm.exe"))
            .unwrap_or_else(|| PathBuf::from(r"D:\BUILD\openvmm\target\debug\openvmm.exe")),
    }
}

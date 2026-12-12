//! rhyperd: manages OpenVMM VMs. `rhyperd mcp` serves MCP over stdio.

mod mcp;
mod vm;

use std::path::PathBuf;

fn main() {
    // shortcut: paths come from env with dev defaults; move to a config file when rhyperd runs as a service.
    let store = vm::Store {
        root: std::env::var_os("RHYPER_HOME").map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("ProgramData").unwrap_or("C:\\ProgramData".into())).join("rhyper").join("vms")),
        openvmm: std::env::var_os("RHYPER_OPENVMM").map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"D:\BUILD\openvmm\target\debug\openvmm.exe")),
    };
    match std::env::args().nth(1).as_deref() {
        Some("mcp") => mcp::serve(&store),
        _ => {
            eprintln!("usage: rhyperd mcp");
            std::process::exit(2);
        }
    }
}

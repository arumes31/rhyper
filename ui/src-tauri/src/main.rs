#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::Serialize;
use std::os::windows::process::CommandExt;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Serialize)]
struct Vm {
    name: String,
    kind: &'static str,
    running: bool,
    protected: bool,
}

/// wsl.exe prints UTF-16LE; returns one name per line.
fn wsl_names(args: &[&str]) -> Result<Vec<String>, String> {
    let out = Command::new("wsl.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("wsl.exe: {e}"))?;
    let utf16: Vec<u16> = out.stdout.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Ok(parse_names(&String::from_utf16_lossy(&utf16)))
}

fn parse_names(s: &str) -> Vec<String> {
    s.lines().map(|l| l.trim_matches(|c: char| c.is_whitespace() || c == '\0').to_string()).filter(|l| !l.is_empty()).collect()
}

// shortcut: only WSL distros for now, rhyper VMs come from rhyperd once it exists.
#[tauri::command]
fn list_vms() -> Result<Vec<Vm>, String> {
    let running = wsl_names(&["-l", "-q", "--running"]).unwrap_or_default();
    Ok(wsl_names(&["-l", "-q"])?
        .into_iter()
        .map(|name| Vm { running: running.contains(&name), name, kind: "wsl", protected: true })
        .collect())
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![list_vms])
        .run(tauri::generate_context!())
        .expect("error while running rhyper");
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_wsl_list() {
        assert_eq!(super::parse_names("Ubuntu\r\n\0docker-desktop\r\n\r\n"), ["Ubuntu", "docker-desktop"]);
    }
}

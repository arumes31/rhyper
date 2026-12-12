#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::Serialize;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

#[derive(Serialize, Debug, PartialEq)]
struct Vm {
    name: String,
    kind: &'static str,
    running: bool,
    version: u8,
    default: bool,
    /// Owned by Docker Desktop: rhyper never deletes it.
    protected: bool,
}

/// Runs wsl.exe hidden; it prints UTF-16LE.
fn wsl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("wsl.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("wsl.exe: {e}"))?;
    let decode = |b: &[u8]| {
        let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&u).replace('\0', "")
    };
    if out.status.success() {
        Ok(decode(&out.stdout))
    } else {
        let msg = decode(&out.stdout) + &decode(&out.stderr);
        Err(msg.trim().to_string())
    }
}

/// Parses `wsl -l -v`: a header line, then `[*] NAME STATE VERSION` rows.
fn parse_list(s: &str) -> Vec<Vm> {
    s.lines()
        .skip(1)
        .filter_map(|line| {
            let line = line.trim();
            let (default, line) = match line.strip_prefix('*') {
                Some(rest) => (true, rest.trim_start()),
                None => (false, line),
            };
            let mut cols = line.split_whitespace();
            let (name, state, version) = (cols.next()?, cols.next()?, cols.next()?);
            Some(Vm {
                name: name.to_string(),
                kind: "wsl",
                running: state == "Running",
                version: version.parse().ok()?,
                default,
                protected: name.starts_with("docker-desktop"),
            })
        })
        .collect()
}

fn find(name: &str) -> Result<Vm, String> {
    parse_list(&wsl(&["-l", "-v"])?)
        .into_iter()
        .find(|v| v.name == name)
        .ok_or_else(|| format!("unknown WSL distribution: {name}"))
}

#[tauri::command]
async fn list_vms() -> Result<Vec<Vm>, String> {
    // wsl -l -v fails when no distro is installed; that is an empty list, not an error.
    Ok(wsl(&["-l", "-v"]).map(|s| parse_list(&s)).unwrap_or_default())
}

#[tauri::command]
async fn wsl_action(name: String, action: String) -> Result<(), String> {
    let vm = find(&name)?; // only act on names wsl itself reports
    match action.as_str() {
        "start" => {
            // shortcut: a hidden keep-alive process holds the distro up past WSL's idle timeout; replace with rhyperd-owned sessions.
            Command::new("wsl.exe")
                .args(["-d", &vm.name, "--exec", "sleep", "infinity"])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("wsl.exe: {e}"))?;
            Ok(())
        }
        "stop" => wsl(&["--terminate", &vm.name]).map(drop),
        "terminal" => Command::new("wsl.exe")
            .args(["-d", &vm.name, "--cd", "~"])
            .creation_flags(CREATE_NEW_CONSOLE)
            .spawn()
            .map(drop)
            .map_err(|e| format!("wsl.exe: {e}")),
        "default" => wsl(&["--set-default", &vm.name]).map(drop),
        "delete" if vm.protected => Err(format!("{} belongs to Docker Desktop and cannot be deleted here", vm.name)),
        "delete" => wsl(&["--unregister", &vm.name]).map(drop),
        _ => Err(format!("unknown action: {action}")),
    }
}

#[tauri::command]
async fn wsl_shutdown() -> Result<(), String> {
    wsl(&["--shutdown"]).map(drop)
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![list_vms, wsl_action, wsl_shutdown])
        .run(tauri::generate_context!())
        .expect("error while running rhyper");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wsl_list() {
        let out = "  NAME              STATE           VERSION\r\n* Ubuntu            Running         2\r\n  docker-desktop    Stopped         2\r\n  Legacy            Stopped         1\r\n";
        let vms = parse_list(out);
        assert_eq!(vms.len(), 3);
        assert!(vms[0].default && vms[0].running && !vms[0].protected);
        assert_eq!(vms[0].name, "Ubuntu");
        assert!(vms[1].protected && !vms[1].running && !vms[1].default);
        assert_eq!(vms[2].version, 1);
    }
}

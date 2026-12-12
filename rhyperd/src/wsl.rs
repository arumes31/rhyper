//! WSL distros: list, start, stop, set default, install. Never delete or unregister: WSL distros are protected.

use serde_json::{json, Value};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Runs wsl.exe hidden; it prints UTF-16LE.
fn wsl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("wsl.exe").args(args).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| format!("wsl.exe: {e}"))?;
    let decode = |b: &[u8]| {
        let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&u).replace('\0', "")
    };
    if out.status.success() { Ok(decode(&out.stdout)) } else { Err((decode(&out.stdout) + &decode(&out.stderr)).trim().to_string()) }
}

/// Parses `wsl -l -v`: a header line, then `[*] NAME STATE VERSION` rows.
pub fn parse_list(s: &str) -> Vec<Value> {
    s.lines().skip(1).filter_map(|line| {
        let line = line.trim();
        let (default, line) = match line.strip_prefix('*') { Some(r) => (true, r.trim_start()), None => (false, line) };
        let mut c = line.split_whitespace();
        let (name, state, version) = (c.next()?, c.next()?, c.next()?);
        Some(json!({ "name": name, "state": state, "version": version.parse::<u8>().ok()?, "default": default }))
    }).collect()
}

/// Parses `wsl --list --online`: names in the first column after the `NAME` header.
pub fn parse_online(s: &str) -> Vec<String> {
    s.lines().skip_while(|l| !l.starts_with("NAME")).skip(1).filter_map(|l| l.split_whitespace().next().map(str::to_string)).collect()
}

fn list() -> Vec<Value> {
    // wsl -l -v fails when no distro is installed; that is an empty list, not an error.
    wsl(&["-l", "-v"]).map(|s| parse_list(&s)).unwrap_or_default()
}

/// True while any WSL distro runs (`wsl -l --running` fails when none does).
pub fn running() -> bool { wsl(&["--list", "--running"]).is_ok() }

/// Docker Desktop's distros are kept running: stopping them breaks Docker.
fn docker(name: &str) -> bool { name.starts_with("docker-desktop") }

pub fn call(tool: &str, a: &Value) -> Option<Result<String, String>> {
    let name = a.get("name").and_then(Value::as_str);
    Some(match tool {
        "wsl_list" => Ok(serde_json::to_string_pretty(&list()).unwrap()),
        "wsl_online" => wsl(&["--list", "--online"]).map(|s| serde_json::to_string_pretty(&parse_online(&s)).unwrap()),
        "wsl_install" => (|| {
            let n = name.ok_or("missing argument: name")?;
            if !parse_online(&wsl(&["--list", "--online"])?).iter().any(|x| x == n) { return Err(format!("not an online WSL distribution: {n} (see wsl_online)")); }
            wsl(&["--install", "-d", n, "--no-launch"]).map(|_| format!("installed {n}"))
        })(),
        "wsl_action" => (|| {
            let action = a.get("action").and_then(Value::as_str).ok_or("missing argument: action")?;
            if action == "shutdown" {
                if list().iter().any(|d| docker(d["name"].as_str().unwrap_or(""))) {
                    return Err("refused: shutdown would stop Docker Desktop's WSL distros".into());
                }
                return wsl(&["--shutdown"]).map(|_| "WSL shut down".into());
            }
            let n = name.ok_or("missing argument: name")?;
            // only act on names wsl itself reports
            if !list().iter().any(|d| d["name"] == n) { return Err(format!("unknown WSL distribution: {n}")); }
            match action {
                "start" => {
                    // shortcut: a hidden keep-alive process holds the distro up past WSL's idle timeout, like the desktop app.
                    Command::new("wsl.exe").args(["-d", n, "--exec", "sleep", "infinity"]).creation_flags(CREATE_NO_WINDOW)
                        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("wsl.exe: {e}"))?;
                    Ok(format!("started {n}"))
                }
                "stop" if docker(n) => Err(format!("refused: {n} belongs to Docker Desktop")),
                "stop" => wsl(&["--terminate", n]).map(|_| format!("stopped {n}")),
                "set_default" => wsl(&["--set-default", n]).map(|_| format!("{n} is now the default")),
                _ => Err(format!("unknown action: {action} (WSL distros are never deleted)")),
            }
        })(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses() {
        let l = super::parse_list("  NAME    STATE    VERSION\r\n* Ubuntu  Running  2\r\n  docker-desktop  Stopped  2\r\n");
        assert_eq!((l.len(), l[0]["default"].as_bool(), l[1]["state"].as_str()), (2, Some(true), Some("Stopped")));
        let o = super::parse_online("text\r\nInstall using x.\r\n\r\nNAME   FRIENDLY NAME\r\nUbuntu  Ubuntu\r\nDebian  Debian GNU/Linux\r\n");
        assert_eq!(o, ["Ubuntu", "Debian"]);
    }
}

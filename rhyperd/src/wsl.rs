//! WSL distros: list, start, stop, set default, install. Never delete or unregister: WSL distros are protected.

use serde_json::{json, Value};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

use crate::CREATE_NO_WINDOW;

/// Decodes wsl.exe bytes: UTF-16LE when NUL bytes are present (default wsl.exe output), else UTF-8 (`WSL_UTF8=1` or stderr).
pub(crate) fn decode_output(b: &[u8]) -> String {
    if b.contains(&0) {
        let u: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let s = String::from_utf16_lossy(&u).replace('\0', "");
        s.strip_prefix('\u{feff}').unwrap_or(&s).to_string()
    } else {
        let s = String::from_utf8_lossy(b);
        s.strip_prefix('\u{feff}').unwrap_or(&s).to_string()
    }
}

/// Runs wsl.exe hidden.
pub fn run(args: &[&str]) -> Result<String, String> {
    let out = Command::new(crate::system32("wsl.exe")).args(args).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| format!("wsl.exe: {e}"))?;
    if out.status.success() { Ok(decode_output(&out.stdout)) } else { Err((decode_output(&out.stdout) + &decode_output(&out.stderr)).trim().to_string()) }
}

/// Parses `wsl -l -v`: a header line, then `[*] NAME STATE VERSION` rows (splitting from the right so names may contain spaces).
pub fn parse_list(s: &str) -> Vec<Value> {
    s.lines().skip(1).filter_map(|line| {
        let line = line.trim();
        let (default, line) = match line.strip_prefix('*') { Some(r) => (true, r.trim_start()), None => (false, line) };
        let (rest, ver) = line.rsplit_once(char::is_whitespace)?;
        let (name, state) = rest.trim_end().rsplit_once(char::is_whitespace)?;
        let name = name.trim_end();
        if name.is_empty() { return None; }
        Some(json!({ "name": name, "state": state, "version": ver.parse::<u8>().ok()?, "default": default }))
    }).collect()
}

/// Parses `wsl --list --online`: names in the first column after the `NAME` header.
pub fn parse_online(s: &str) -> Vec<String> {
    s.lines().skip_while(|l| !l.starts_with("NAME")).skip(1).filter_map(|l| l.split_whitespace().next().map(str::to_string)).collect()
}

/// Lists WSL distributions, returning Err when `wsl -l -v` fails unexpectedly (so shutdown doesn't skip the Docker Desktop guard).
pub fn list_checked() -> Result<Vec<Value>, String> {
    match run(&["-l", "-v"]) {
        Ok(s) => Ok(parse_list(&s)),
        Err(e) if e.to_ascii_lowercase().contains("no installed distributions") => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn list() -> Vec<Value> {
    list_checked().unwrap_or_default()
}

/// Docker Desktop's distros are kept running: stopping them breaks Docker.
fn docker(name: &str) -> bool { name.starts_with("docker-desktop") }

pub fn call(tool: &str, a: &Value) -> Option<Result<String, String>> {
    let name = a.get("name").and_then(Value::as_str);
    Some(match tool {
        "wsl_list" => Ok(serde_json::to_string_pretty(&list()).unwrap()),
        "wsl_online" => run(&["--list", "--online"]).map(|s| serde_json::to_string_pretty(&parse_online(&s)).unwrap()),
        "wsl_install" => (|| {
            let n = name.ok_or("missing argument: name")?;
            if !parse_online(&run(&["--list", "--online"])?).iter().any(|x| x == n) { return Err(format!("not an online WSL distribution: {n} (see wsl_online)")); }
            run(&["--install", "-d", n, "--no-launch"]).map(|_| format!("installed {n}"))
        })(),
        "wsl_action" => (|| {
            let action = a.get("action").and_then(Value::as_str).ok_or("missing argument: action")?;
            if action == "shutdown" {
                let distros = list_checked().map_err(|e| format!("refused: cannot list WSL distros to protect Docker Desktop ({e})"))?;
                if distros.iter().any(|d| docker(d["name"].as_str().unwrap_or(""))) {
                    return Err("refused: shutdown would stop Docker Desktop's WSL distros".into());
                }
                return run(&["--shutdown"]).map(|_| "WSL shut down".into());
            }
            let n = name.ok_or("missing argument: name")?;
            // only act on names wsl itself reports
            if !list().iter().any(|d| d["name"] == n) { return Err(format!("unknown WSL distribution: {n}")); }
            match action {
                "start" => {
                    // shortcut: a hidden keep-alive process holds the distro up past WSL's idle timeout, like the desktop app.
                    Command::new(crate::system32("wsl.exe")).args(["-d", n, "--exec", "sleep", "infinity"]).creation_flags(CREATE_NO_WINDOW)
                        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("wsl.exe: {e}"))?;
                    Ok(format!("started {n}"))
                }
                "stop" if docker(n) => Err(format!("refused: {n} belongs to Docker Desktop")),
                "stop" => run(&["--terminate", n]).map(|_| format!("stopped {n}")),
                "set_default" => run(&["--set-default", n]).map(|_| format!("{n} is now the default")),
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
        let l = super::parse_list("  NAME    STATE    VERSION\r\n* Ubuntu  Running  2\r\n  docker-desktop  Stopped  2\r\n  My Distro  Stopped  2\r\n");
        assert_eq!((l.len(), l[0]["default"].as_bool(), l[1]["state"].as_str(), l[2]["name"].as_str()), (3, Some(true), Some("Stopped"), Some("My Distro")));
        let o = super::parse_online("text\r\nInstall using x.\r\n\r\nNAME   FRIENDLY NAME\r\nUbuntu  Ubuntu\r\nDebian  Debian GNU/Linux\r\n");
        assert_eq!(o, ["Ubuntu", "Debian"]);
        let utf16: Vec<u8> = "\u{feff}Ubuntu".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(super::decode_output(&utf16), "Ubuntu");
        assert_eq!(super::decode_output(b"\xef\xbb\xbfUbuntu\r\n"), "Ubuntu\r\n");
    }
}

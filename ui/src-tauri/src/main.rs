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
    /// WSL distros are protected: rhyper never deletes them.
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
                protected: true,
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
        "delete" => Err(format!("{} is a protected WSL distribution and cannot be deleted here", vm.name)),
        _ => Err(format!("unknown action: {action}")),
    }
}

/// Runs a program hidden and returns stdout as UTF-8.
fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// `docker ps --format json` prints one JSON object per line.
fn parse_json_lines(s: &str) -> Vec<serde_json::Value> {
    s.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

#[tauri::command]
async fn docker_list() -> Result<Vec<serde_json::Value>, String> {
    run("docker", &["ps", "-a", "--no-trunc", "--format", "json"]).map(|s| parse_json_lines(&s))
}

#[tauri::command]
async fn docker_action(id: String, action: String) -> Result<(), String> {
    if !matches!(action.as_str(), "start" | "stop" | "restart") {
        return Err(format!("unknown action: {action}"));
    }
    // only act on ids docker itself reports
    let known = parse_json_lines(&run("docker", &["ps", "-a", "--no-trunc", "--format", "json"])?)
        .iter()
        .any(|c| c["ID"].as_str() == Some(id.as_str()));
    if !known {
        return Err(format!("unknown container: {id}"));
    }
    run("docker", &[action.as_str(), id.as_str()]).map(drop)
}

/// Fixed PowerShell scripts only; nothing from the UI is interpolated.
fn ps_json(script: &str) -> Result<serde_json::Value, String> {
    let out = run("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", script])?;
    serde_json::from_str(&out).map_err(|e| format!("bad JSON from PowerShell: {e}"))
}

#[tauri::command]
async fn networks() -> Result<serde_json::Value, String> {
    ps_json(r#"
$ip = Get-NetIPAddress -AddressFamily IPv4 -ErrorAction SilentlyContinue
@{
  adapters = @(Get-NetAdapter -IncludeHidden:$false | Sort-Object Name | ForEach-Object {
    $a = $_
    [pscustomobject]@{ Name = $a.Name; Description = $a.InterfaceDescription; Status = "$($a.Status)"; Mac = $a.MacAddress
      Speed = $a.LinkSpeed; IPv4 = (($ip | Where-Object InterfaceIndex -eq $a.ifIndex | ForEach-Object { "$($_.IPAddress)/$($_.PrefixLength)" }) -join ', ') } })
  nats = @(Get-NetNat -ErrorAction SilentlyContinue | ForEach-Object { [pscustomobject]@{ Name = $_.Name; Prefix = $_.InternalIPInterfaceAddressPrefix; Active = $_.Active } })
} | ConvertTo-Json -Depth 4 -Compress
"#)
}

#[tauri::command]
async fn host_info() -> Result<serde_json::Value, String> {
    let mut info = ps_json(r#"
$cs = Get-CimInstance Win32_ComputerSystem; $os = Get-CimInstance Win32_OperatingSystem; $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
[ordered]@{
  'Computer' = $cs.Name; 'Model' = $cs.Model
  'Operating system' = "$($os.Caption) $($os.Version)"
  'Processor' = $cpu.Name.Trim(); 'Cores / logical' = "$($cpu.NumberOfCores) / $($cs.NumberOfLogicalProcessors)"
  'Memory' = '{0:N1} GB free of {1:N1} GB' -f ($os.FreePhysicalMemory/1MB), ($cs.TotalPhysicalMemory/1GB)
  'Hypervisor running' = $cs.HypervisorPresent
  'Uptime' = ((Get-Date) - $os.LastBootUpTime).ToString('d\.hh\:mm')
} | ConvertTo-Json -Compress
"#)?;
    let first_line = |r: Result<String, String>| r.ok().and_then(|s| s.lines().next().map(|l| l.trim().to_string())).unwrap_or_else(|| "not available".into());
    let wsl_version = wsl(&["--version"]).map(|s| s.lines().next().unwrap_or("").trim().to_string()).unwrap_or_else(|_| "not available".into());
    info["WSL"] = wsl_version.into();
    info["Docker engine"] = first_line(run("docker", &["version", "--format", "{{.Server.Version}}"])).into();
    Ok(info)
}

#[tauri::command]
async fn wsl_shutdown() -> Result<(), String> {
    wsl(&["--shutdown"]).map(drop)
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let builder = tauri::WebviewWindowBuilder::from_config(app.handle(), &app.config().app.windows[0])?;
            // Debug builds only: RHYPER_DEVTOOLS_PORT opens a local CDP port for UI tests (Tauri ignores WebView2's env var).
            #[cfg(debug_assertions)]
            let builder = match std::env::var("RHYPER_DEVTOOLS_PORT") {
                Ok(port) if port.parse::<u16>().is_ok() => builder.additional_browser_args(&format!(
                    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --remote-debugging-port={port}"
                )),
                _ => builder,
            };
            builder.build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![list_vms, wsl_action, wsl_shutdown, docker_list, docker_action, networks, host_info])
        .run(tauri::generate_context!())
        .expect("error while running rhyper");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_docker_json_lines() {
        let rows = parse_json_lines("{\"ID\":\"abc\",\"State\":\"running\"}\n\n{\"ID\":\"def\"}\n");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["State"], "running");
    }

    #[test]
    fn parses_wsl_list() {
        let out = "  NAME              STATE           VERSION\r\n* Ubuntu            Running         2\r\n  docker-desktop    Stopped         2\r\n  Legacy            Stopped         1\r\n";
        let vms = parse_list(out);
        assert_eq!(vms.len(), 3);
        assert!(vms[0].default && vms[0].running);
        assert!(vms.iter().all(|v| v.protected));
        assert_eq!(vms[0].name, "Ubuntu");
        assert!(!vms[1].running && !vms[1].default);
        assert_eq!(vms[2].version, 1);
    }
}

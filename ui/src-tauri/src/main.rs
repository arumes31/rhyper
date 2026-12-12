// Always a GUI app: no console window, in debug builds too.
#![windows_subsystem = "windows"]

use serde::Serialize;
use std::os::windows::process::CommandExt;
use portable_pty::{native_pty_system, Child as PtyChild, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, State};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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

/// CPU and memory of running containers (one sample; takes about two seconds).
#[tauri::command]
async fn docker_stats() -> Result<Vec<serde_json::Value>, String> {
    run("docker", &["stats", "--no-stream", "--no-trunc", "--format", "json"]).map(|s| parse_json_lines(&s))
}

/// Only act on container ids docker itself reports.
fn known_container(id: &str) -> Result<(), String> {
    let known = parse_json_lines(&run("docker", &["ps", "-a", "--no-trunc", "--format", "json"])?)
        .iter()
        .any(|c| c["ID"].as_str() == Some(id));
    if known { Ok(()) } else { Err(format!("unknown container: {id}")) }
}

#[tauri::command]
async fn docker_action(id: String, action: String) -> Result<(), String> {
    known_container(&id)?;
    match action.as_str() {
        "start" | "stop" | "restart" => run("docker", &[action.as_str(), id.as_str()]).map(drop),
        _ => Err(format!("unknown action: {action}")),
    }
}

/// Last `tail` log lines; docker writes the container's stderr to its own stderr, so both are returned.
#[tauri::command]
async fn docker_logs(id: String, tail: u32) -> Result<String, String> {
    known_container(&id)?;
    let out = Command::new("docker")
        .args(["logs", "--timestamps", "--tail", &tail.min(10_000).to_string(), id.as_str()])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("docker: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    // shortcut: stdout and stderr are concatenated, not interleaved by time; sort by the --timestamps prefix if that matters.
    Ok(String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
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

struct Term {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn PtyChild + Send + Sync>,
}

#[derive(Default)]
struct Terms {
    next: AtomicU32,
    map: Mutex<HashMap<u32, Term>>,
}

/// Splits off a trailing incomplete UTF-8 sequence so characters are never cut between reads.
fn split_utf8(buf: &[u8]) -> (String, Vec<u8>) {
    match std::str::from_utf8(buf) {
        Ok(s) => (s.to_string(), vec![]),
        Err(e) if e.error_len().is_none() => {
            let (ok, rest) = buf.split_at(e.valid_up_to());
            (String::from_utf8_lossy(ok).into_owned(), rest.to_vec())
        }
        Err(_) => (String::from_utf8_lossy(buf).into_owned(), vec![]),
    }
}

/// Opens an interactive shell in a pseudo console: a WSL distro or a running container.
#[tauri::command]
async fn term_open(app: AppHandle, terms: State<'_, Terms>, kind: String, id: String, cols: u16, rows: u16) -> Result<u32, String> {
    let mut cmd = match kind.as_str() {
        "wsl" => {
            let vm = find(&id)?;
            let mut c = CommandBuilder::new("wsl.exe");
            c.args(["-d", vm.name.as_str(), "--cd", "~"]);
            c
        }
        "docker" => {
            known_container(&id)?;
            // "docker.exe": a bare "docker" resolves to Docker Desktop's extensionless shell script.
            let mut c = CommandBuilder::new("docker.exe");
            c.args(["exec", "-it", id.as_str(), "sh", "-c", "command -v bash >/dev/null && exec bash || exec sh"]);
            c
        }
        _ => return Err(format!("unknown terminal kind: {kind}")),
    };
    cmd.env("TERM", "xterm-256color");
    let size = PtySize { rows: rows.clamp(2, 500), cols: cols.clamp(2, 1000), pixel_width: 0, pixel_height: 0 };
    let pair = native_pty_system().openpty(size).map_err(|e| e.to_string())?;
    let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    let sid = terms.next.fetch_add(1, Ordering::Relaxed) + 1;
    terms.map.lock().unwrap().insert(sid, Term { master: pair.master, writer, child });
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        let mut carry = Vec::new();
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    carry.extend_from_slice(&buf[..n]);
                    let (text, rest) = split_utf8(&carry);
                    carry = rest;
                    if !text.is_empty() {
                        let _ = app.emit("term-data", (sid, text));
                    }
                }
            }
        }
        let _ = app.emit("term-exit", sid);
    });
    Ok(sid)
}

#[tauri::command]
async fn term_write(terms: State<'_, Terms>, sid: u32, data: String) -> Result<(), String> {
    let mut map = terms.map.lock().unwrap();
    let t = map.get_mut(&sid).ok_or("terminal closed")?;
    t.writer.write_all(data.as_bytes()).and_then(|_| t.writer.flush()).map_err(|e| e.to_string())
}

#[tauri::command]
async fn term_resize(terms: State<'_, Terms>, sid: u32, cols: u16, rows: u16) -> Result<(), String> {
    let map = terms.map.lock().unwrap();
    let t = map.get(&sid).ok_or("terminal closed")?;
    t.master
        .resize(PtySize { rows: rows.clamp(2, 500), cols: cols.clamp(2, 1000), pixel_width: 0, pixel_height: 0 })
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn term_close(terms: State<'_, Terms>, sid: u32) -> Result<(), String> {
    if let Some(mut t) = terms.map.lock().unwrap().remove(&sid) {
        let _ = t.child.kill();
    }
    Ok(())
}

/// Connection to the rhyperd daemon, which owns rhyper VMs (they outlive this app).
#[derive(Default)]
struct Daemon(Mutex<Option<rhyperd::daemon::Client>>);

fn rhyperd_exe() -> std::path::PathBuf {
    // installed: beside rhyper-ui.exe; otherwise the dev build next to this source tree
    std::env::var_os("RHYPERD_EXE").map(Into::into).or_else(|| rhyperd::beside_exe("rhyperd.exe")).unwrap_or_else(|| {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rhyperd/target/debug/rhyperd.exe")
    })
}

/// Calls an rhyperd MCP tool; reconnects (starting the daemon) once if the connection dropped.
#[tauri::command]
async fn rhyper_tool(daemon: State<'_, Daemon>, tool: String, args: serde_json::Value) -> Result<String, String> {
    const TOOLS: [&str; 32] = ["vm_list", "vm_guest_info", "vm_clone", "vm_open_folder", "vm_create", "vm_configure", "vm_start", "vm_stop", "vm_pause", "vm_resume", "vm_shutdown", "vm_checkpoint", "vm_delete", "vm_serial", "disk_create", "disk_convert", "disk_info", "node_list", "node_add", "node_remove", "node_info", "switch_create", "switch_list", "switch_delete", "host_health", "host_settings", "host_storage", "wsl_list", "disk_compact", "disk_resize", "disk_check", "disk_orphans"];
    if !TOOLS.contains(&tool.as_str()) {
        return Err(format!("unknown tool: {tool}"));
    }
    let call = |args: &serde_json::Value| -> Result<String, String> {
        let mut guard = daemon.0.lock().unwrap();
        for attempt in 0..2 {
            if guard.is_none() {
                *guard = Some(rhyperd::daemon::Client::connect_or_start(&rhyperd_exe())?);
            }
            match guard.as_mut().unwrap().tool(&tool, args.clone()) {
                Err(e) if attempt == 0 && e.contains("os error") => *guard = None, // dropped connection: retry
                r => return r,
            }
        }
        unreachable!()
    };
    // WSL and Explorer run in this app, as the user: the daemon may be a LocalSystem service
    rhyperd::mcp::as_user(&tool, &args, &call).unwrap_or_else(|| call(&args))
}

/// Graphical console: a one-shot WebSocket-to-TCP bridge from noVNC to a running local VM's VNC port.
/// Returns the ws:// URL; it accepts one connection within 30 s, on 127.0.0.1 with a random path token.
#[tauri::command]
async fn vnc_open(daemon: State<'_, Daemon>, name: String) -> Result<String, String> {
    use futures_util::{SinkExt, StreamExt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_tungstenite::tungstenite::{handshake::server::{ErrorResponse, Request, Response}, http::StatusCode, Message};
    let list: serde_json::Value = serde_json::from_str(&rhyper_tool(daemon, "vm_list".into(), serde_json::json!({})).await?).map_err(|e| e.to_string())?;
    let port = list.as_array().into_iter().flatten()
        .find(|v| v["vm"]["name"] == name.as_str() && v["running"] == true)
        .and_then(|v| v["vm"]["vnc_port"].as_u64())
        .ok_or_else(|| format!("{name} is not a running local VM with a VNC port"))? as u16;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let path = format!("/{}", vnc_token());
    let url = format!("ws://{addr}{path}");
    tauri::async_runtime::spawn(async move {
        let Ok(Ok((tcp, _))) = tokio::time::timeout(std::time::Duration::from_secs(30), listener.accept()).await else { return };
        drop(listener);
        let check = |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
            if req.uri().path() == path { return Ok(resp); }
            let mut e = ErrorResponse::new(None);
            *e.status_mut() = StatusCode::FORBIDDEN;
            Err(e)
        };
        let Ok(ws) = tokio_tungstenite::accept_hdr_async(tcp, check).await else { return };
        let Ok(vnc) = tokio::net::TcpStream::connect(("127.0.0.1", port)).await else { return };
        let (mut wtx, mut wrx) = ws.split();
        let (mut vr, mut vw) = vnc.into_split();
        let up = async {
            while let Some(Ok(m)) = wrx.next().await {
                match m {
                    Message::Binary(d) => if vw.write_all(&d).await.is_err() { break },
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        };
        let down = async {
            let mut buf = vec![0u8; 64 * 1024];
            while let Ok(n @ 1..) = vr.read(&mut buf).await {
                if wtx.send(Message::binary(buf[..n].to_vec())).await.is_err() { break; }
            }
            let _ = wtx.close().await;
        };
        futures_util::future::select(Box::pin(up), Box::pin(down)).await;
    });
    Ok(url)
}

/// shortcut: 128 bits from std's randomly keyed SipHash, enough for a localhost one-shot path; use a CSPRNG crate if it ever leaves 127.0.0.1.
fn vnc_token() -> String {
    use std::hash::BuildHasher;
    let s = std::collections::hash_map::RandomState::new();
    format!("{:016x}{:016x}", s.hash_one(1u8), s.hash_one(std::time::SystemTime::now()))
}

/// Saves a console screenshot (PNG bytes) to Pictures\rhyper and returns its path.
#[tauri::command]
async fn save_screenshot(name: String, png: Vec<u8>) -> Result<String, String> {
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") { return Err("not a PNG image".into()); }
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let dir = std::path::PathBuf::from(std::env::var_os("USERPROFILE").ok_or("USERPROFILE not set")?).join("Pictures").join("rhyper");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let path = dir.join(format!("{safe}-{secs}.png"));
    std::fs::write(&path, png).map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

/// Native clipboard: WebView2's navigator.clipboard.readText waits on a permission prompt.
#[tauri::command]
async fn clipboard_read() -> Result<String, String> {
    arboard::Clipboard::new().and_then(|mut c| c.get_text()).map_err(|e| e.to_string())
}

#[tauri::command]
async fn clipboard_write(text: String) -> Result<(), String> {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(text)).map_err(|e| e.to_string())
}

#[tauri::command]
async fn wsl_shutdown() -> Result<(), String> {
    wsl(&["--shutdown"]).map(drop)
}

/// Tray icon (logo #547): left click shows the window; menu with Show and Quit.
fn tray(app: &tauri::App) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use tauri::Manager;
    fn show(app: &tauri::AppHandle) {
        if let Some(w) = app.get_webview_window("main") { let _ = w.unminimize(); let _ = w.show(); let _ = w.set_focus(); }
    }
    let menu = Menu::with_items(app, &[&MenuItem::with_id(app, "show", "Show rhyper", true, None::<&str>)?, &MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?])?;
    let mut b = TrayIconBuilder::with_id("main").tooltip("rhyper").menu(&menu).show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id().as_ref() { "show" => show(app), "quit" => app.exit(0), _ => {} })
        .on_tray_icon_event(|t, e| if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e { show(t.app_handle()) });
    if let Some(i) = app.default_window_icon() { b = b.icon(i.clone()); }
    b.build(app)?;
    Ok(())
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
            // Debug builds only: a separate WebView2 profile, so a second instance does not clash with a running one.
            #[cfg(debug_assertions)]
            let builder = match std::env::var_os("RHYPER_WEBVIEW_DATA") {
                Some(dir) => builder.data_directory(dir.into()),
                None => builder,
            };
            builder.build()?;
            tray(app)?;
            Ok(())
        })
        .manage(Terms::default())
        .manage(Daemon::default())
        .invoke_handler(tauri::generate_handler![rhyper_tool, clipboard_read, clipboard_write, vnc_open, save_screenshot, term_open, term_write, term_resize, term_close, list_vms, wsl_action, wsl_shutdown, docker_list, docker_stats, docker_action, docker_logs, networks, host_info])
        .run(tauri::generate_context!())
        .expect("error while running rhyper");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_split_keeps_partial_chars() {
        let euro = "€".as_bytes(); // 3 bytes
        let (text, rest) = split_utf8(&[b'a', euro[0], euro[1]]);
        assert_eq!((text.as_str(), rest.as_slice()), ("a", &euro[..2]));
        let mut joined = rest;
        joined.push(euro[2]);
        assert_eq!(split_utf8(&joined), ("€".to_string(), vec![]));
        assert_eq!(split_utf8(&[0xff, b'x']).0, "\u{fffd}x"); // invalid bytes don't stall the stream
    }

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

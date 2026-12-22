// Always a GUI app: no console window, in debug builds too.
#![windows_subsystem = "windows"]

use serde::Serialize;
use std::os::windows::process::CommandExt;
use portable_pty::{native_pty_system, Child as PtyChild, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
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

fn map_wsl_row(d: &serde_json::Value) -> Option<Vm> {
    Some(Vm {
        name: d["name"].as_str()?.to_string(),
        kind: "wsl",
        running: d["state"].as_str() == Some("Running"),
        version: d["version"].as_u64()? as u8,
        default: d["default"].as_bool().unwrap_or(false),
        protected: true,
    })
}

fn wsl_vms() -> Result<Vec<Vm>, String> {
    Ok(rhyperd::wsl::list_checked()?.iter().filter_map(map_wsl_row).collect())
}

fn find(name: &str) -> Result<Vm, String> {
    wsl_vms()?
        .into_iter()
        .find(|v| v.name == name)
        .ok_or_else(|| format!("unknown WSL distribution: {name}"))
}

/// Runs blocking work (processes, the daemon connection) off the async runtime's worker threads.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn list_vms() -> Result<Vec<Vm>, String> {
    // wsl -l -v fails when no distro is installed; that is an empty list, not an error.
    blocking(|| Ok(wsl_vms().unwrap_or_default())).await
}

/// WSL actions go through rhyperd's WSL module, which keeps Docker Desktop's distros running and never deletes one.
fn wsl_tool(args: serde_json::Value) -> Result<(), String> {
    rhyperd::wsl::call("wsl_action", &args).unwrap_or_else(|| Err("WSL tools unavailable".into())).map(drop)
}

fn map_wsl_action(name: &str, action: &str) -> Result<String, String> {
    match action {
        "default" => Ok("set_default".to_string()),
        "delete" => Err(format!("{name} is a protected WSL distribution and cannot be deleted here")),
        a => Ok(a.to_string()),
    }
}

#[tauri::command]
async fn wsl_action(name: String, action: String) -> Result<(), String> {
    let action = map_wsl_action(&name, &action)?;
    blocking(move || wsl_tool(serde_json::json!({ "name": name, "action": action }))).await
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
    blocking(|| run("docker", &["ps", "-a", "--no-trunc", "--format", "json"]).map(|s| parse_json_lines(&s))).await
}

/// CPU and memory of running containers (one sample; takes about two seconds).
#[tauri::command]
async fn docker_stats() -> Result<Vec<serde_json::Value>, String> {
    blocking(|| run("docker", &["stats", "--no-stream", "--no-trunc", "--format", "json"]).map(|s| parse_json_lines(&s))).await
}

/// Only act on container ids docker itself reports.
fn known_container(id: &str) -> Result<(), String> {
    let known = parse_json_lines(&run("docker", &["ps", "-a", "--no-trunc", "--format", "json"])?)
        .iter()
        .any(|c| c["ID"].as_str() == Some(id));
    if known { Ok(()) } else { Err(format!("unknown container: {id}")) }
}

fn validate_docker_action(action: &str) -> Result<&str, String> {
    match action {
        "start" | "stop" | "restart" => Ok(action),
        _ => Err(format!("unknown action: {action}")),
    }
}

#[tauri::command]
async fn docker_action(id: String, action: String) -> Result<(), String> {
    let action = validate_docker_action(&action)?.to_string();
    blocking(move || {
        known_container(&id)?;
        run("docker", &[action.as_str(), id.as_str()]).map(drop)
    }).await
}

/// Last `tail` log lines; docker writes the container's stderr to its own stderr, so both are returned.
#[tauri::command]
async fn docker_logs(id: String, tail: u32) -> Result<String, String> {
    blocking(move || docker_logs_now(&id, tail)).await
}

fn docker_logs_now(id: &str, tail: u32) -> Result<String, String> {
    known_container(id)?;
    let out = Command::new("docker")
        .args(["logs", "--timestamps", "--tail", &tail.min(10_000).to_string(), id])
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
    let ps = rhyperd::system32(r"WindowsPowerShell\v1.0\powershell.exe");
    let out = run(ps.to_str().unwrap_or("powershell.exe"), &["-NoProfile", "-NonInteractive", "-Command", script])?;
    serde_json::from_str(&out).map_err(|e| format!("bad JSON from PowerShell: {e}"))
}

#[tauri::command]
async fn networks() -> Result<serde_json::Value, String> {
    blocking(|| ps_json(NETWORKS_PS)).await
}

const NETWORKS_PS: &str = r#"
$ip = Get-NetIPAddress -AddressFamily IPv4 -ErrorAction SilentlyContinue
@{
  adapters = @(Get-NetAdapter -IncludeHidden:$false | Sort-Object Name | ForEach-Object {
    $a = $_
    [pscustomobject]@{ Name = $a.Name; Description = $a.InterfaceDescription; Status = "$($a.Status)"; Mac = $a.MacAddress
      Speed = $a.LinkSpeed; IPv4 = (($ip | Where-Object InterfaceIndex -eq $a.ifIndex | ForEach-Object { "$($_.IPAddress)/$($_.PrefixLength)" }) -join ', ') } })
  nats = @(Get-NetNat -ErrorAction SilentlyContinue | ForEach-Object { [pscustomobject]@{ Name = $_.Name; Prefix = $_.InternalIPInterfaceAddressPrefix; Active = $_.Active } })
} | ConvertTo-Json -Depth 4 -Compress
"#;

#[tauri::command]
async fn host_info() -> Result<serde_json::Value, String> {
    blocking(host_info_now).await
}

fn host_info_now() -> Result<serde_json::Value, String> {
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
    let wsl_version = rhyperd::wsl::run(&["--version"]).map(|s| s.lines().next().unwrap_or("").trim().to_string()).unwrap_or_else(|_| "not available".into());
    info["WSL"] = wsl_version.into();
    info["Docker engine"] = first_line(run("docker", &["version", "--format", "{{.Server.Version}}"])).into();
    Ok(info)
}

struct Term {
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    child: Box<dyn PtyChild + Send + Sync>,
}

#[derive(Default)]
struct Terms {
    next: AtomicU32,
    map: Arc<Mutex<HashMap<u32, Term>>>,
}

/// Splits off a trailing incomplete UTF-8 sequence so characters are never cut between reads.
fn split_utf8(mut buf: &[u8]) -> (String, Vec<u8>) {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(buf) {
            Ok(s) => { out.push_str(s); return (out, vec![]); }
            Err(e) => {
                out.push_str(std::str::from_utf8(&buf[..e.valid_up_to()]).unwrap());
                match e.error_len() {
                    None => return (out, buf[e.valid_up_to()..].to_vec()),
                    Some(n) => { out.push('\u{fffd}'); buf = &buf[e.valid_up_to() + n..]; }
                }
            }
        }
    }
}

/// Opens an interactive shell in a pseudo console: a WSL distro or a running container.
#[tauri::command]
async fn term_open(app: AppHandle, terms: State<'_, Terms>, kind: String, id: String, cols: u16, rows: u16) -> Result<u32, String> {
    let sid = terms.next.fetch_add(1, Ordering::Relaxed) + 1;
    let map = terms.map.clone();
    blocking(move || {
        let mut cmd = match kind.as_str() {
            "wsl" => {
                let vm = find(&id)?;
                let mut c = CommandBuilder::new(rhyperd::system32("wsl.exe"));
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
        lock(&map).insert(sid, Term { master: Arc::new(Mutex::new(pair.master)), writer: Arc::new(Mutex::new(writer)), child });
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
            // the shell ended: drop its pseudo console even if the page never calls term_close
            use tauri::Manager;
            let gone = lock(&app.state::<Terms>().map).remove(&sid);
            drop(gone);
        });
        Ok(sid)
    }).await
}

#[tauri::command]
async fn term_write(terms: State<'_, Terms>, sid: u32, data: String) -> Result<(), String> {
    let writer = lock(&terms.map).get(&sid).map(|t| t.writer.clone()).ok_or("terminal closed")?;
    blocking(move || {
        let mut w = lock(&writer);
        w.write_all(data.as_bytes()).and_then(|_| w.flush()).map_err(|e| e.to_string())
    }).await
}

#[tauri::command]
async fn term_resize(terms: State<'_, Terms>, sid: u32, cols: u16, rows: u16) -> Result<(), String> {
    let master = lock(&terms.map).get(&sid).map(|t| t.master.clone()).ok_or("terminal closed")?;
    blocking(move || {
        lock(&master)
            .resize(PtySize { rows: rows.clamp(2, 500), cols: cols.clamp(2, 1000), pixel_width: 0, pixel_height: 0 })
            .map_err(|e| e.to_string())
    }).await
}

#[tauri::command]
async fn term_close(terms: State<'_, Terms>, sid: u32) -> Result<(), String> {
    let map = terms.map.clone();
    blocking(move || {
        let t = lock(&map).remove(&sid); // the lock is released before the kill
        if let Some(mut t) = t {
            let _ = t.child.kill();
        }
        Ok(())
    }).await
}

/// Locks a mutex, also after a panic in another thread poisoned it.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

/// An idle connection to the rhyperd daemon, which owns rhyper VMs (they outlive this app). A call takes it out
/// for its duration, so a slow call (a remote node, a disk conversion) does not hold up the others; those open
/// their own connection meanwhile.
#[derive(Default, Clone)]
struct Daemon(std::sync::Arc<Mutex<Option<rhyperd::daemon::Client>>>);

/// The rhyper_tool allowlist: what the webview may ask the daemon for.
const TOOLS: [&str; 36] = ["vm_database", "vm_databases", "vm_install_linux", "vm_install_status", "vm_list", "vm_guest_info", "vm_clone", "vm_open_folder", "vm_create", "vm_configure", "vm_start", "vm_stop", "vm_pause", "vm_resume", "vm_shutdown", "vm_checkpoint", "vm_delete", "vm_serial", "vm_replicate", "vm_failover", "disk_create", "disk_convert", "disk_info", "node_list", "node_add", "node_remove", "switch_create", "switch_list", "switch_delete", "host_health", "host_storage", "wsl_list", "disk_compact", "disk_resize", "disk_check", "disk_orphans"];

impl Daemon {
    /// Calls a tool; reconnects (starting the daemon) first when the kept connection is dead.
    fn call(&self, tool: &str, args: &serde_json::Value) -> Result<String, String> {
        use rhyperd::daemon::{Client, CONNECTION};
        // a kept connection may be dead (the daemon restarted): a ping finds out. The tool itself is sent once:
        // when its reply is lost nobody knows whether it ran, and sending it again could delete or write twice.
        let taken = lock(&self.0).take(); // lock released before ping
        let kept = taken.and_then(|mut c| {
            let dead = matches!(c.request("ping", serde_json::json!({})), Err(e) if e.starts_with(CONNECTION));
            (!dead).then_some(c)
        });
        let mut c = match kept { Some(c) => c, None => Client::connect_or_start(&rhyperd_exe())? };
        let r = c.tool(tool, args.clone());
        match r {
            Err(e) if e.starts_with(CONNECTION) => Err(format!("rhyperd stopped answering during {tool}; check whether it took effect ({e})")),
            r => { *lock(&self.0) = Some(c); r }
        }
    }
}

fn rhyperd_exe() -> std::path::PathBuf {
    // installed: beside rhyper-ui.exe; otherwise the dev build next to this source tree
    std::env::var_os("RHYPERD_EXE").map(Into::into).or_else(|| rhyperd::beside_exe("rhyperd.exe")).unwrap_or_else(|| {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rhyperd/target/debug/rhyperd.exe")
    })
}

/// Calls an rhyperd MCP tool; reconnects (starting the daemon) once if the connection dropped.
#[tauri::command]
async fn rhyper_tool(daemon: State<'_, Daemon>, tool: String, args: serde_json::Value) -> Result<String, String> {
    if !TOOLS.contains(&tool.as_str()) {
        return Err(format!("unknown tool: {tool}"));
    }
    let daemon = daemon.inner().clone();
    blocking(move || {
        let call = |args: &serde_json::Value| daemon.call(&tool, args);
        // WSL and Explorer run in this app, as the user: the daemon may be a LocalSystem service
        rhyperd::mcp::as_user(&tool, &args, call).unwrap_or_else(|| call(&args))
    }).await
}

/// Graphical console: a one-shot WebSocket-to-TCP bridge from noVNC to a running local VM's VNC port.
/// Returns the ws:// URL; it accepts one connection within 30 s, on 127.0.0.1 with a random path token.
#[tauri::command]
async fn vnc_open(daemon: State<'_, Daemon>, name: String) -> Result<String, String> {
    use futures_util::{SinkExt, StreamExt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_tungstenite::tungstenite::{handshake::server::{ErrorResponse, Request, Response}, Message};
    let list: serde_json::Value = serde_json::from_str(&rhyper_tool(daemon, "vm_list".into(), serde_json::json!({})).await?).map_err(|e| e.to_string())?;
    let port = list.as_array().into_iter().flatten()
        .find(|v| v["vm"]["name"] == name.as_str() && v["running"] == true)
        .and_then(|v| v["vm"]["vnc_port"].as_u64())
        .ok_or_else(|| format!("{name} is not a running local VM with a VNC port"))? as u16;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let path = format!("/{}", vnc_token()?);
    let url = format!("ws://{addr}{path}");
    tauri::async_runtime::spawn(async move {
        // the listener stays open until one client completes the handshake: a stray local connection (a port
        // scan, a wrong path, a web page on another origin) is refused without spending the one-shot bridge
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        let ws = loop {
            let Ok(Ok((tcp, _))) = tokio::time::timeout_at(deadline, listener.accept()).await else { return };
            let check = |req: &Request, resp: Response| -> Result<Response, ErrorResponse> { handshake_ok(req, &path).then_some(resp).ok_or_else(forbidden) };
            // a short handshake limit, so a silent local connection cannot hold the bridge until the deadline
            let hs = std::cmp::min(deadline, tokio::time::Instant::now() + std::time::Duration::from_secs(3));
            if let Ok(Ok(ws)) = tokio::time::timeout_at(hs, tokio_tungstenite::accept_hdr_async(tcp, check)).await { break ws; }
        };
        drop(listener);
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

/// 128 random bits (OS CSPRNG) for the one-shot path.
fn vnc_token() -> Result<String, String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(rhyperd::secret::hex(&b))
}

/// Origins of this app's own pages (release and debug builds).
const ORIGINS: [&str; 3] = ["tauri://localhost", "http://tauri.localhost", "https://tauri.localhost"];

/// The console's WebSocket handshake: the secret path, from one of the app's own pages.
fn handshake_ok(req: &tokio_tungstenite::tungstenite::handshake::server::Request, path: &str) -> bool {
    let origin = req.headers().get("origin").and_then(|o| o.to_str().ok()).unwrap_or("");
    req.uri().path() == path && ORIGINS.contains(&origin)
}

fn forbidden() -> tokio_tungstenite::tungstenite::handshake::server::ErrorResponse {
    let mut e = tokio_tungstenite::tungstenite::handshake::server::ErrorResponse::new(None);
    *e.status_mut() = tokio_tungstenite::tungstenite::http::StatusCode::FORBIDDEN;
    e
}

const MAX_SCREENSHOT: usize = 32 << 20;

fn save_screenshot_now(name: &str, png: Vec<u8>) -> Result<String, String> {
    if png.len() > MAX_SCREENSHOT { return Err("screenshot too large".into()); }
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") { return Err("not a PNG image".into()); }
    let safe = safe_name(name);
    let dir = std::path::PathBuf::from(std::env::var_os("USERPROFILE").ok_or("USERPROFILE not set")?).join("Pictures").join("rhyper");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let path = dir.join(format!("{safe}-{secs}.png"));
    std::fs::write(&path, png).map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

/// Saves a console screenshot (PNG bytes) to Pictures\rhyper and returns its path.
#[tauri::command]
async fn save_screenshot(name: String, png: Vec<u8>) -> Result<String, String> {
    blocking(move || save_screenshot_now(&name, png)).await
}

/// A file name part from a VM name: letters, digits, '-' and '_' only, so no path can be formed.
fn safe_name(name: &str) -> String {
    name.chars().take(64).map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// Native clipboard: WebView2's navigator.clipboard.readText waits on a permission prompt.
#[tauri::command]
async fn clipboard_read() -> Result<String, String> {
    blocking(|| arboard::Clipboard::new().and_then(|mut c| c.get_text()).map_err(|e| e.to_string())).await
}

#[tauri::command]
async fn clipboard_write(text: String) -> Result<(), String> {
    blocking(move || arboard::Clipboard::new().and_then(|mut c| c.set_text(text)).map_err(|e| e.to_string())).await
}

#[tauri::command]
async fn wsl_shutdown() -> Result<(), String> {
    blocking(|| wsl_tool(serde_json::json!({ "action": "shutdown" }))).await
}

/// Tray icon (the dragon knot logo): left click shows the window; menu with Show and Quit.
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
        assert_eq!(split_utf8(&[0xff, b'x']), ("\u{fffd}x".to_string(), vec![])); // invalid bytes don't stall the stream
        assert_eq!(split_utf8(&[0xff, b'a', 0xe2, 0x82]), ("\u{fffd}a".to_string(), vec![0xe2, 0x82]));
    }

    #[test]
    fn parses_docker_json_lines() {
        let rows = parse_json_lines("{\"ID\":\"abc\",\"State\":\"running\"}\n\n{\"ID\":\"def\"}\n");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["State"], "running");
    }

    #[test]
    fn tool_allowlist_and_names() {
        assert!(TOOLS.contains(&"vm_start") && TOOLS.contains(&"vm_replicate") && TOOLS.contains(&"vm_failover"));
        assert!(!TOOLS.iter().any(|t| t.starts_with("vm_exec") || *t == "host_diagnostics" || *t == "vm_install_windows" || *t == "node_info" || *t == "host_settings"));
        assert_eq!(safe_name("../..\\x:y"), "______x_y");
        assert_eq!(safe_name(&"a".repeat(100)).len(), 64);
        // every string literal passed to rhyper("...") in ui/src/*.js must be in TOOLS
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../src");
        for e in std::fs::read_dir(src_dir).unwrap().flatten() {
            if e.path().extension().and_then(|x| x.to_str()) != Some("js") { continue; }
            let text = std::fs::read_to_string(e.path()).unwrap();
            let mut rest = text.as_str();
            while let Some(i) = rest.find("rhyper(\"") {
                rest = &rest[i + 8..];
                if let Some(j) = rest.find('"') {
                    let name = &rest[..j];
                    if name.ends_with('_') { continue; } // dynamic prefix like "vm_"
                    assert!(TOOLS.contains(&name), "UI calls {name} in {}, missing from TOOLS", e.path().display());
                }
            }
        }
    }

    #[test]
    fn screenshot_and_action_guards() {
        assert!(save_screenshot_now("vm", b"not png".to_vec()).unwrap_err().contains("PNG"));
        assert!(save_screenshot_now("vm", vec![0; MAX_SCREENSHOT + 1]).unwrap_err().contains("too large"));
        assert!(map_wsl_action("Ubuntu", "delete").unwrap_err().contains("protected"));
        assert_eq!(map_wsl_action("Ubuntu", "default").unwrap(), "set_default");
        assert_eq!(map_wsl_action("Ubuntu", "start").unwrap(), "start");
        assert!(validate_docker_action("rm").is_err());
        assert_eq!(validate_docker_action("restart").unwrap(), "restart");
    }

    #[test]
    fn console_handshake_needs_path_and_origin() {
        use tokio_tungstenite::tungstenite::handshake::server::Request;
        let req = |path: &str, origin: Option<&str>| {
            let mut b = Request::builder().uri(path);
            if let Some(o) = origin { b = b.header("origin", o); }
            b.body(()).unwrap()
        };
        assert!(handshake_ok(&req("/abc", Some("http://tauri.localhost")), "/abc"));
        assert!(handshake_ok(&req("/abc", Some("tauri://localhost")), "/abc"));
        assert!(!handshake_ok(&req("/abd", Some("http://tauri.localhost")), "/abc"), "wrong path");
        assert!(!handshake_ok(&req("/abc", Some("http://evil.example")), "/abc"), "other origin");
        assert!(!handshake_ok(&req("/abc", None), "/abc"), "no origin");
        assert_eq!(vnc_token().unwrap().len(), 32);
    }

    #[test]
    fn parses_wsl_list() {
        let out = "  NAME              STATE           VERSION\r\n* Ubuntu            Running         2\r\n  docker-desktop    Stopped         2\r\n  Legacy            Stopped         1\r\n";
        let vms: Vec<Vm> = rhyperd::wsl::parse_list(out).iter().filter_map(map_wsl_row).collect();
        assert_eq!(vms.len(), 3);
        assert!(vms[0].default && vms[0].running);
        assert!(vms.iter().all(|v| v.protected));
        assert_eq!(vms[0].name, "Ubuntu");
        assert!(!vms[1].running && !vms[1].default);
        assert_eq!(vms[2].version, 1);
    }
}

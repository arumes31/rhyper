//! The daemon: newline-delimited JSON-RPC (the MCP message set) on 127.0.0.1.
//! A client's first line must be the token from the per-user endpoint file.

use crate::{mcp, vm::Store, CREATE_NO_WINDOW};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DETACHED_PROCESS: u32 = 0x0000_0008;

/// The service's runtime folder (ProgramData\rhyper\runtime, ACL'd to SYSTEM, Administrators and the installing user).
pub fn machine_runtime() -> PathBuf {
    PathBuf::from(crate::env_os("ProgramData").unwrap_or("C:\\ProgramData".into())).join("rhyper").join("runtime")
}

/// RHYPER_RUNTIME (tests, a separate dev daemon); else the service's folder once installed; else per user
/// (LOCALAPPDATA is private to the user).
pub(crate) fn runtime_dir() -> PathBuf {
    crate::env_os("RHYPER_RUNTIME").map(PathBuf::from).unwrap_or_else(|| {
        let m = machine_runtime();
        if m.is_dir() { return m; }
        PathBuf::from(crate::env_os("LOCALAPPDATA").unwrap_or(".".into())).join("rhyper")
    })
}

/// The daemon runs as the service: secrets are sealed machine-wide (LocalSystem has no user profile to tie them to).
pub(crate) fn machine_scope() -> bool {
    let norm = |p: PathBuf| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase();
    crate::service::active() || norm(runtime_dir()) == norm(machine_runtime())
}

fn endpoint_file() -> PathBuf {
    runtime_dir().join("daemon.json")
}

fn new_token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("OS random generator");
    crate::secret::hex(&b)
}

/// A byte stream a session or client runs over: local TCP or TLS.
pub trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

/// The --listen address this daemon serves remote nodes on (node_info).
pub static LISTEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Longest token line, request line and reply line (aligned with agent's 8 MiB/stream worst-case JSON).
const MAX_TOKEN: u64 = 512;
const MAX_REQUEST: u64 = 8 * 1024 * 1024;
pub(crate) const MAX_REPLY: u64 = 100 * 1024 * 1024;
/// Connections that have not authenticated yet, and all remote sessions: more are dropped at once.
const MAX_PENDING: usize = 64;
const MAX_REMOTE: usize = 256;
static PENDING: AtomicUsize = AtomicUsize::new(0);
/// Remote connections wait in their own queue: strangers on the --listen port must not use up the local one.
static PENDING_REMOTE: AtomicUsize = AtomicUsize::new(0);
static REMOTE: AtomicUsize = AtomicUsize::new(0);

/// Decrements a counter when dropped.
struct Slot(&'static AtomicUsize);
impl Slot {
    fn take(c: &'static AtomicUsize, max: usize) -> Option<Slot> {
        if c.fetch_add(1, Ordering::SeqCst) >= max { c.fetch_sub(1, Ordering::SeqCst); return None; }
        Some(Slot(c))
    }
}
impl Drop for Slot { fn drop(&mut self) { self.0.fetch_sub(1, Ordering::SeqCst); } }

/// One line of at most `max` bytes; Ok(false) at EOF. A longer line is an error, not a buffer that grows.
pub(crate) fn read_line_max(r: &mut impl BufRead, max: u64, line: &mut String) -> std::io::Result<bool> {
    line.clear();
    let n = r.take(max).read_line(line)?;
    if n == 0 { return Ok(false); }
    if !line.ends_with('\n') && n as u64 >= max { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "line too long")); }
    Ok(true)
}

/// Holds an exclusive lock file in the VM store for the daemon's lifetime: a second daemon on the same store
/// (another user, a dev build) would start VMs this one already runs.
fn lock_store(store: &Store) -> Result<std::fs::File, String> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::create_dir_all(&store.root).map_err(|e| format!("{}: {e}", store.root.display()))?;
    let p = store.root.join(".rhyperd.lock");
    std::fs::OpenOptions::new().create(true).truncate(false).write(true).share_mode(0).open(&p)
        .map_err(|e| format!("another rhyperd serves the VM store {} ({}: {e})", store.root.display(), p.display()))
}

fn fail(msg: &str) -> ! {
    eprintln!("rhyperd: {msg}");
    crate::host::event(true, msg);
    crate::service::stopped(2);
    std::process::exit(2)
}

/// `listen`: also accept remote rhyper clients over TLS on this address (e.g. 0.0.0.0:7443).
pub fn serve(store: Store, listen: Option<String>) -> ! {
    let _lock = lock_store(&store).unwrap_or_else(|e| fail(&e));
    let remote = listen.as_ref().map(|addr| TcpListener::bind(addr).unwrap_or_else(|e| fail(&format!("--listen {addr}: {e}"))));
    if let Some(l) = &listen { let _ = LISTEN.set(l.clone()); }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| fail(&format!("bind 127.0.0.1: {e}")));
    let token = new_token();
    std::fs::create_dir_all(runtime_dir()).unwrap_or_else(|e| fail(&format!("create {}: {e}", runtime_dir().display())));
    // the token is DPAPI-protected (hex); clients unprotect it: as the same user, or machine-wide for the service
    let sealed = crate::secret::hex(&crate::secret::protect_token(token.as_bytes()).unwrap_or_else(|e| fail(&format!("protect token: {e}"))));
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    let ep = json!({ "port": port, "token": sealed, "pid": std::process::id() });
    crate::write_atomic(&endpoint_file(), ep.to_string().as_bytes()).unwrap_or_else(|e| fail(&format!("write endpoint file: {e}")));
    crate::service::running();
    let store = Arc::new(store);
    let st = store.clone();
    let _ = crate::disk::VM_DISK.set(Box::new(move |p| st.is_vm_disk(p)));
    crate::host::STARTED.get_or_init(Instant::now);
    crate::host::event(false, &format!("rhyperd {} started (pid {})", env!("CARGO_PKG_VERSION"), std::process::id()));
    crate::switch::ensure_all(); // HNS networks do not survive a reboot
    // VMs keep running across a daemon restart or upgrade: take them over first
    for n in store.adopt_running() { crate::host::event(false, &format!("VM {n}: adopted (still running)")); }
    crate::replica::scheduler(store.clone());
    // automatic start action, by start order, each after its delay; in the background so clients connect meanwhile
    let mut auto: Vec<_> = store.list().into_iter().filter(|(vm, running)| vm.settings.auto_start && !running).map(|(vm, _)| vm).collect();
    auto.sort_by_key(|vm| vm.settings.start_order); // stable: equal orders stay by name
    let st = store.clone();
    std::thread::spawn(move || for vm in auto {
        std::thread::sleep(Duration::from_secs(vm.settings.auto_start_delay_s.into()));
        // re-check after sleeping: the user may have deleted, disabled or manually started the VM meanwhile
        let Ok(cur) = st.load(&vm.name) else { continue };
        if !cur.settings.auto_start || crate::vm::running(&vm.name) { continue; }
        match st.start_locked(&vm.name, false) {
            Ok(pid) => crate::host::event(false, &format!("VM {}: auto-started (openvmm pid {pid})", vm.name)),
            Err(e) => crate::host::event(true, &format!("VM {}: auto start failed: {e}", vm.name)),
        }
    });
    if let Some(remote) = remote {
        let (cfg, rtoken) = crate::node::server_config().unwrap_or_else(|e| fail(&format!("node identity: {e}")));
        let store = store.clone();
        std::thread::spawn(move || {
            for conn in remote.incoming().flatten() {
                let peer = conn.peer_addr().map(|a| a.to_string()).unwrap_or_default();
                let Some(total) = Slot::take(&REMOTE, MAX_REMOTE) else { continue };
                let Some(pending) = Slot::take(&PENDING_REMOTE, MAX_PENDING) else { continue };
                let (store, cfg, rtoken) = (store.clone(), cfg.clone(), rtoken.clone());
                std::thread::spawn(move || {
                    let _total = total;
                    let Ok(sock) = conn.try_clone() else { return };
                    let Ok(tls) = rustls::ServerConnection::new(cfg) else { return };
                    let _ = session(&store, &rtoken, Box::new(rustls::StreamOwned::new(tls, conn)), &sock, false, &peer, pending);
                });
            }
        });
    }
    for conn in listener.incoming().flatten() {
        let Some(pending) = Slot::take(&PENDING, MAX_PENDING) else { continue };
        let (store, token) = (store.clone(), token.clone());
        std::thread::spawn(move || {
            let Ok(sock) = conn.try_clone() else { return };
            let _ = session(&store, &token, Box::new(conn), &sock, true, "local", pending);
        });
    }
    unreachable!()
}

/// Read-only tools that are polled: not worth a log line each.
pub(crate) fn quiet(tool: &str) -> bool {
    matches!(tool, "vm_list" | "vm_serial" | "vm_screenshot" | "vm_guest_info" | "vm_install_status" | "switch_list" | "node_list" | "node_info" | "disk_info" | "disk_orphans" | "vm_checkpoint" | "wsl_list")
        || tool.starts_with("host_")
}

fn send(out: &mut dyn Stream, v: &Value) -> std::io::Result<()> {
    let mut b = serde_json::to_vec(v).unwrap_or_default();
    b.push(b'\n');
    out.write_all(&b)?;
    out.flush()
}

/// `local`: a client on this machine. Remote clients get the VM tools only: no shutdown, no node tools.
/// `sock` is the connection's socket, for timeouts; `pending` is released once the client authenticated.
fn session(store: &Store, token: &str, conn: Box<dyn Stream>, sock: &TcpStream, local: bool, peer: &str, pending: Slot) -> std::io::Result<()> {
    // the TLS handshake and the token must come promptly; cap writes so zero-window peers cannot wedge remote slots
    sock.set_read_timeout(Some(Duration::from_secs(if local { 10 } else { 30 }))).ok();
    if !local { sock.set_write_timeout(Some(Duration::from_secs(30))).ok(); }
    let mut r = BufReader::new(conn);
    let mut line = String::new();
    let authed = read_line_max(&mut r, MAX_TOKEN, &mut line).unwrap_or(false) && constant_time_eq(line.trim().as_bytes(), token.as_bytes());
    if !authed {
        if !local { crate::host::event(true, &format!("remote client {peer}: authentication failed")); }
        std::thread::sleep(Duration::from_secs(1)); // slows token guessing; the pending slot stays taken meanwhile
        return Ok(()); // wrong or missing token: drop the connection
    }
    drop(pending);
    // remote clients keep connections open between calls (node pools); an idle one is closed after 10 minutes
    sock.set_read_timeout(if local { None } else { Some(Duration::from_secs(600)) }).ok();
    loop {
        if !read_line_max(&mut r, MAX_REQUEST, &mut line)? { return Ok(()); }
        let out = r.get_mut();
        if line.trim().is_empty() { continue; }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => { send(out.as_mut(), &json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } }))?; continue; }
        };
        if req["method"] == "rhyper/shutdown" && local {
            store.stop_all(); // VMs belong to this daemon: none may outlive it unmanaged
            let _ = std::fs::remove_file(endpoint_file());
            send(out.as_mut(), &json!({ "jsonrpc": "2.0", "id": req["id"], "result": {} }))?;
            crate::service::stopped(0);
            std::process::exit(0);
        }
        let t = Instant::now();
        let reply = mcp::handle(store, &req, local);
        let tool = req["params"]["name"].as_str().unwrap_or("");
        if req["method"] == "tools/call" && (!local || !quiet(tool)) {
            let err = reply.as_ref().is_some_and(|r| r["result"]["isError"] == true);
            crate::host::event(err, &format!("{} {peer}: {tool} {} in {} ms", if local { "client" } else { "remote client" }, if err { "failed" } else { "ok" }, t.elapsed().as_millis()));
        }
        if let Some(reply) = reply { send(out.as_mut(), &reply)?; }
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

/// Starts every error of the connection itself (not of the tool that ran): the call may be sent again on a new
/// connection, and this connection must not be used again.
pub const CONNECTION: &str = "connection: ";

/// An authenticated connection to the daemon.
pub struct Client {
    stream: BufReader<Box<dyn Stream>>,
    id: u64,
}

impl Client {
    /// Authenticates over an open stream.
    pub fn over(mut s: Box<dyn Stream>, token: &str) -> std::io::Result<Client> {
        s.write_all(format!("{token}\n").as_bytes())?;
        s.flush()?;
        Ok(Client { stream: BufReader::new(s), id: 0 })
    }

    fn try_connect() -> Option<Client> {
        let ep: Value = serde_json::from_str(&std::fs::read_to_string(endpoint_file()).ok()?).ok()?;
        let addr = format!("127.0.0.1:{}", ep["port"].as_u64()?);
        let tcp = TcpStream::connect_timeout(&addr.parse().ok()?, Duration::from_millis(500)).ok()?;
        tcp.set_read_timeout(Some(Duration::from_secs(5))).ok();
        tcp.set_write_timeout(Some(Duration::from_secs(5))).ok();
        let probe = tcp.try_clone().ok()?;
        let hex = ep["token"].as_str()?;
        let sealed = crate::secret::unhex(hex)?;
        // a plain hex token: written by an older daemon that is still running
        let token = if sealed.starts_with(crate::secret::MAGIC) { String::from_utf8(crate::secret::unprotect(&sealed).ok()?.to_vec()).ok()? } else { hex.to_string() };
        let mut c = Client::over(Box::new(tcp), &token).ok()?;
        c.request("ping", json!({})).ok()?; // stale endpoint files point at dead ports
        probe.set_read_timeout(None).ok();
        probe.set_write_timeout(None).ok();
        Some(c)
    }

    /// Connects, starting the daemon (detached, outliving the caller) if none is running.
    pub fn connect_or_start(rhyperd_exe: &std::path::Path) -> Result<Client, String> {
        if let Some(c) = Self::try_connect() {
            return Ok(c);
        }
        if machine_scope() {
            // installed: the "rhyper" service owns the daemon; never start a second one
            let end = Instant::now() + Duration::from_secs(10);
            while Instant::now() < end {
                std::thread::sleep(Duration::from_millis(250));
                if let Some(c) = Self::try_connect() { return Ok(c); }
            }
            return Err("the rhyper service is not running (as admin: Start-Service rhyper)".into());
        }
        // The daemon outlives us: it must not inherit our stdio, or clients reading our stdout
        // (an MCP host, a test) never see it close.
        unsafe {
            use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
            use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
            for h in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                SetHandleInformation(GetStdHandle(h), HANDLE_FLAG_INHERIT, 0);
            }
        }
        Command::new(rhyperd_exe)
            .arg("serve")
            .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", rhyperd_exe.display()))?;
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            if let Some(c) = Self::try_connect() {
                return Ok(c);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err("rhyperd daemon did not start".into())
    }

    /// Sends a raw JSON-RPC line and returns the raw reply line (used by the stdio relay).
    pub fn raw(&mut self, line: &str) -> std::io::Result<Option<String>> {
        let w = self.stream.get_mut();
        w.write_all(format!("{line}\n").as_bytes())?;
        w.flush()?;
        let is_request = serde_json::from_str::<Value>(line).map(|v| v.get("id").is_some()).unwrap_or(true);
        if !is_request {
            return Ok(None); // notifications get no reply
        }
        let mut reply = String::new();
        if !read_line_max(&mut self.stream, MAX_REPLY, &mut reply)? {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "connection closed"));
        }
        Ok(Some(reply.trim_end().to_string()))
    }

    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.id += 1;
        let line = json!({ "jsonrpc": "2.0", "id": self.id, "method": method, "params": params }).to_string();
        let reply = self.raw(&line).map_err(|e| format!("{CONNECTION}{e}"))?.ok_or_else(|| format!("{CONNECTION}no reply"))?;
        let v: Value = serde_json::from_str(&reply).map_err(|e| format!("{CONNECTION}{e}"))?;
        // a reply to an earlier request (one that timed out here) would shift every later answer by one
        if v["id"] != self.id { return Err(format!("{CONNECTION}reply {} does not answer request {}", v["id"], self.id)); }
        match v.get("error") {
            Some(e) => Err(e["message"].as_str().unwrap_or("error").to_string()),
            None => Ok(v["result"].clone()),
        }
    }

    /// Calls an MCP tool; a tool error becomes Err with its message.
    pub fn tool(&mut self, name: &str, args: Value) -> Result<String, String> {
        let r = self.request("tools/call", json!({ "name": name, "arguments": args }))?;
        let mut text = r["content"][0]["text"].as_str().unwrap_or("").to_string();
        // keep a remote node's screenshot: mcp.rs makes image content of it again
        if let Some(png) = r["content"][1]["data"].as_str() { text = format!("{}{png}\n{text}", crate::screen::IMAGE); }
        if r["isError"].as_bool().unwrap_or(false) { Err(text) } else { Ok(text) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers every request with the same canned line.
    struct Canned(std::io::Cursor<Vec<u8>>);
    impl Read for Canned { fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> { self.0.read(b) } }
    impl Write for Canned { fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { Ok(b.len()) } fn flush(&mut self) -> std::io::Result<()> { Ok(()) } }

    #[test]
    fn a_reply_to_another_request_is_a_connection_error() {
        let replies = "{\"id\":1,\"result\":{}}\n{\"id\":1,\"result\":{\"content\":[{\"text\":\"stale\"}]}}\n{\"id\":3,\"result\":{\"content\":[{\"text\":\"no such VM\"}],\"isError\":true}}\n";
        let mut c = Client::over(Box::new(Canned(std::io::Cursor::new(replies.as_bytes().to_vec()))), "t").unwrap();
        assert!(c.request("ping", json!({})).is_ok());
        // the answer of an earlier call that timed out must not pass as this call's result
        assert!(c.tool("vm_list", json!({})).unwrap_err().starts_with(CONNECTION));
        // a tool's own error is not a connection error: the caller must not run the tool again
        assert_eq!(c.tool("vm_start", json!({})).unwrap_err(), "no such VM");
        // the connection closed
        assert!(c.request("ping", json!({})).unwrap_err().starts_with(CONNECTION));
    }
}

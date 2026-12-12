//! The daemon: newline-delimited JSON-RPC (the MCP message set) on 127.0.0.1.
//! A client's first line must be the token from the per-user endpoint file.

use crate::{mcp, vm::Store};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;

/// The service's runtime folder (ProgramData\rhyper\runtime, ACL'd to SYSTEM, Administrators and the installing user).
pub fn machine_runtime() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramData").unwrap_or("C:\\ProgramData".into())).join("rhyper").join("runtime")
}

/// RHYPER_RUNTIME (tests, a separate dev daemon); else the service's folder once installed; else per user
/// (LOCALAPPDATA is private to the user).
pub(crate) fn runtime_dir() -> PathBuf {
    std::env::var_os("RHYPER_RUNTIME").map(PathBuf::from).unwrap_or_else(|| {
        let m = machine_runtime();
        if m.is_dir() { return m; }
        PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or(".".into())).join("rhyper")
    })
}

/// The daemon runs as the service: secrets are sealed machine-wide (LocalSystem has no user profile to tie them to).
pub(crate) fn machine_scope() -> bool {
    crate::service::active() || runtime_dir() == machine_runtime()
}

fn endpoint_file() -> PathBuf {
    runtime_dir().join("daemon.json")
}

fn new_token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("OS random generator");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A byte stream a session or client runs over: local TCP or TLS.
pub trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

/// `listen`: also accept remote rhyper clients over TLS on this address (e.g. 0.0.0.0:7443).
pub fn serve(store: Store, listen: Option<String>) -> ! {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1");
    let token = new_token();
    std::fs::create_dir_all(runtime_dir()).expect("create runtime dir");
    // the token is DPAPI-protected (hex) for this user; clients of the same user unprotect it
    let sealed: String = crate::secret::protect(token.as_bytes()).expect("protect token").iter().map(|x| format!("{x:02x}")).collect();
    let ep = json!({ "port": listener.local_addr().unwrap().port(), "token": sealed, "pid": std::process::id() });
    std::fs::write(endpoint_file(), ep.to_string()).expect("write endpoint file");
    let store = Arc::new(store);
    crate::host::STARTED.get_or_init(Instant::now);
    crate::host::event(false, &format!("rhyperd {} started (pid {})", env!("CARGO_PKG_VERSION"), std::process::id()));
    crate::switch::ensure_all(); // HNS networks do not survive a reboot
    // VMs keep running across a daemon restart or upgrade: take them over first
    for n in store.adopt_running() { crate::host::event(false, &format!("VM {n}: adopted (still running)")); }
    // automatic start action, by start order, each after its delay; in the background so clients connect meanwhile
    let mut auto: Vec<_> = store.list().into_iter().filter(|(vm, running)| vm.settings.auto_start && !running).map(|(vm, _)| vm).collect();
    auto.sort_by_key(|vm| vm.settings.start_order); // stable: equal orders stay by name
    let st = store.clone();
    std::thread::spawn(move || for vm in auto {
        std::thread::sleep(Duration::from_secs(vm.settings.auto_start_delay_s.into()));
        match st.start(&vm.name, false) {
            Ok(pid) => crate::host::event(false, &format!("VM {}: auto-started (openvmm pid {pid})", vm.name)),
            Err(e) => crate::host::event(true, &format!("VM {}: auto start failed: {e}", vm.name)),
        }
    });
    if let Some(addr) = listen {
        let remote = TcpListener::bind(&addr).unwrap_or_else(|e| panic!("bind {addr}: {e}"));
        let (cfg, (_, _, rtoken)) = (crate::node::server_config(), crate::node::identity());
        let store = store.clone();
        std::thread::spawn(move || {
            for conn in remote.incoming().flatten() {
                let (store, cfg, rtoken) = (store.clone(), cfg.clone(), rtoken.clone());
                std::thread::spawn(move || {
                    conn.set_read_timeout(Some(Duration::from_secs(30))).ok(); // handshake and token must come promptly
                    let Ok(tls) = rustls::ServerConnection::new(cfg) else { return };
                    let _ = session(&store, &rtoken, Box::new(rustls::StreamOwned::new(tls, conn)), false);
                });
            }
        });
    }
    for conn in listener.incoming().flatten() {
        let (store, token) = (store.clone(), token.clone());
        std::thread::spawn(move || {
            let _ = session(&store, &token, Box::new(conn), true);
        });
    }
    unreachable!()
}

/// `local`: a client on this machine. Remote clients get the VM tools only: no shutdown, no node tools.
fn session(store: &Store, token: &str, conn: Box<dyn Stream>, local: bool) -> std::io::Result<()> {
    let mut r = BufReader::new(conn);
    let mut first = String::new();
    r.read_line(&mut first)?;
    if !constant_time_eq(first.trim().as_bytes(), token.as_bytes()) {
        return Ok(()); // wrong or missing token: drop the connection
    }
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let out = r.get_mut();
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                writeln!(out, "{}", json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } }))?;
                continue;
            }
        };
        if req["method"] == "rhyper/shutdown" && local {
            store.stop_all(); // VMs belong to this daemon: none may outlive it unmanaged
            let _ = std::fs::remove_file(endpoint_file());
            writeln!(out, "{}", json!({ "jsonrpc": "2.0", "id": req["id"], "result": {} }))?;
            std::process::exit(0);
        }
        if let Some(reply) = mcp::handle(store, &req, local) {
            writeln!(out, "{reply}")?;
            out.flush()?;
        }
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// An authenticated connection to the daemon.
pub struct Client {
    stream: BufReader<Box<dyn Stream>>,
    id: u64,
}

impl Client {
    /// Authenticates over an open stream.
    pub fn over(mut s: Box<dyn Stream>, token: &str) -> std::io::Result<Client> {
        writeln!(s, "{token}")?;
        s.flush()?;
        Ok(Client { stream: BufReader::new(s), id: 0 })
    }

    fn try_connect() -> Option<Client> {
        let ep: Value = serde_json::from_str(&std::fs::read_to_string(endpoint_file()).ok()?).ok()?;
        let addr = format!("127.0.0.1:{}", ep["port"].as_u64()?);
        let tcp = TcpStream::connect_timeout(&addr.parse().ok()?, Duration::from_millis(500)).ok()?;
        let hex = ep["token"].as_str()?;
        let sealed: Vec<u8> = (0..hex.len()).step_by(2).filter_map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect();
        // a plain hex token: written by an older daemon that is still running
        let token = if sealed.starts_with(crate::secret::MAGIC) { String::from_utf8(crate::secret::unprotect(&sealed).ok()?).ok()? } else { hex.to_string() };
        let mut c = Client::over(Box::new(tcp), &token).ok()?;
        c.request("ping", json!({})).ok()?; // stale endpoint files point at dead ports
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
        writeln!(w, "{line}")?;
        w.flush()?;
        let is_request = serde_json::from_str::<Value>(line).map(|v| v.get("id").is_some()).unwrap_or(true);
        if !is_request {
            return Ok(None); // notifications get no reply
        }
        let mut reply = String::new();
        if self.stream.read_line(&mut reply)? == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "connection closed"));
        }
        Ok(Some(reply.trim_end().to_string()))
    }

    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.id += 1;
        let line = json!({ "jsonrpc": "2.0", "id": self.id, "method": method, "params": params }).to_string();
        let reply = self.raw(&line).map_err(|e| e.to_string())?.ok_or("no reply")?;
        let v: Value = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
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

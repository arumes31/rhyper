//! The daemon: newline-delimited JSON-RPC (the MCP message set) on 127.0.0.1.
//! A client's first line must be the token from the per-user endpoint file.

use crate::{mcp, vm::Store};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;

/// Per-user directory (LOCALAPPDATA is private to the user), overridable for tests.
fn runtime_dir() -> PathBuf {
    std::env::var_os("RHYPER_RUNTIME").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or(".".into())).join("rhyper")
    })
}

fn endpoint_file() -> PathBuf {
    runtime_dir().join("daemon.json")
}

fn new_token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("OS random generator");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn serve(store: Store) -> ! {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1");
    let token = new_token();
    std::fs::create_dir_all(runtime_dir()).expect("create runtime dir");
    let ep = json!({ "port": listener.local_addr().unwrap().port(), "token": token, "pid": std::process::id() });
    std::fs::write(endpoint_file(), ep.to_string()).expect("write endpoint file");
    let store = Arc::new(store);
    for conn in listener.incoming().flatten() {
        let (store, token) = (store.clone(), token.clone());
        std::thread::spawn(move || {
            let _ = session(&store, &token, conn);
        });
    }
    unreachable!()
}

fn session(store: &Store, token: &str, conn: TcpStream) -> std::io::Result<()> {
    let mut out = conn.try_clone()?;
    let mut lines = BufReader::new(conn).lines();
    match lines.next() {
        Some(Ok(t)) if t.trim() == token => {}
        _ => return Ok(()), // wrong or missing token: drop the connection
    }
    for line in lines {
        let line = line?;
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
        if req["method"] == "rhyper/shutdown" {
            let _ = std::fs::remove_file(endpoint_file());
            writeln!(out, "{}", json!({ "jsonrpc": "2.0", "id": req["id"], "result": {} }))?;
            std::process::exit(0);
        }
        if let Some(r) = mcp::handle(store, &req) {
            writeln!(out, "{r}")?;
            out.flush()?;
        }
    }
    Ok(())
}

/// An authenticated connection to the daemon.
pub struct Client {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    id: u64,
}

impl Client {
    fn try_connect() -> Option<Client> {
        let ep: Value = serde_json::from_str(&std::fs::read_to_string(endpoint_file()).ok()?).ok()?;
        let addr = format!("127.0.0.1:{}", ep["port"].as_u64()?);
        let mut writer = TcpStream::connect_timeout(&addr.parse().ok()?, Duration::from_millis(500)).ok()?;
        writeln!(writer, "{}", ep["token"].as_str()?).ok()?;
        let reader = BufReader::new(writer.try_clone().ok()?);
        let mut c = Client { reader, writer, id: 0 };
        c.request("ping", json!({})).ok()?; // stale endpoint files point at dead ports
        Some(c)
    }

    /// Connects, starting the daemon (detached, outliving the caller) if none is running.
    pub fn connect_or_start(rhyperd_exe: &std::path::Path) -> Result<Client, String> {
        if let Some(c) = Self::try_connect() {
            return Ok(c);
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
        writeln!(self.writer, "{line}")?;
        let is_request = serde_json::from_str::<Value>(line).map(|v| v.get("id").is_some()).unwrap_or(true);
        if !is_request {
            return Ok(None); // notifications get no reply
        }
        let mut reply = String::new();
        self.reader.read_line(&mut reply)?;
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
        let text = r["content"][0]["text"].as_str().unwrap_or("").to_string();
        if r["isError"].as_bool().unwrap_or(false) { Err(text) } else { Ok(text) }
    }
}

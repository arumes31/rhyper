//! Sets up and runs a real VM through the MCP interface only.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

const PKG: &str = r"D:\BUILD\openvmm\.packages\underhill-deps-private\x64";

struct Mcp { child: Child, stdin: ChildStdin, stdout: BufReader<ChildStdout>, id: u64 }

impl Mcp {
    fn start(home: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rhyperd"))
            .arg("mcp").env("RHYPER_HOME", home.join("vms")).env("RHYPER_RUNTIME", home.join("run"))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Mcp { child, stdin, stdout, id: 0 }
    }
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        writeln!(self.stdin, "{}", json!({ "jsonrpc": "2.0", "id": self.id, "method": method, "params": params })).unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["id"], self.id);
        v
    }
    /// Returns (text, isError).
    fn tool(&mut self, name: &str, args: Value) -> (String, bool) {
        let r = self.rpc("tools/call", json!({ "name": name, "arguments": args }));
        (r["result"]["content"][0]["text"].as_str().unwrap().to_string(), r["result"]["isError"].as_bool().unwrap())
    }
}

impl Drop for Mcp { fn drop(&mut self) { let _ = self.child.kill(); } }

#[test]
fn create_boot_stop_delete_over_mcp() {
    if !Path::new(PKG).join("vmlinux").exists() { eprintln!("skipped: OpenVMM test kernel not restored"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-e2e-{}", std::process::id()));
    let mut m = Mcp::start(&home);

    let init = m.rpc("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } }));
    assert_eq!(init["result"]["serverInfo"]["name"], "rhyperd");
    writeln!(m.stdin, "{}", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).unwrap(); // no reply expected

    let tools = m.rpc("tools/list", json!({}));
    let names: Vec<_> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["vm_list", "vm_create", "vm_start", "vm_stop", "vm_delete", "vm_serial"]);
    assert_eq!(m.rpc("bogus/method", json!({}))["error"]["code"], -32601);

    // Validation at the trust boundary
    assert!(m.tool("vm_create", json!({ "name": "../evil", "kernel": format!(r"{PKG}\vmlinux") })).1);
    assert!(m.tool("vm_create", json!({ "name": "nofile", "kernel": r"C:\nope\vmlinux" })).1);
    assert!(m.tool("vm_create", json!({ "name": "neither" })).1);
    assert!(m.tool("vm_start", json!({ "name": "ghost" })).1);

    let (t, err) = m.tool("vm_create", json!({ "name": "e2e", "cpus": 2, "memory_mb": 512, "kernel": format!(r"{PKG}\vmlinux"), "initrd": format!(r"{PKG}\initrd") }));
    assert!(!err, "{t}");
    assert!(m.tool("vm_create", json!({ "name": "e2e", "kernel": format!(r"{PKG}\vmlinux") })).1, "duplicate must fail");

    let (t, err) = m.tool("vm_start", json!({ "name": "e2e" }));
    assert!(!err, "{t}");
    assert!(m.tool("vm_start", json!({ "name": "e2e" })).1, "double start must fail");

    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let (log, _) = m.tool("vm_serial", json!({ "name": "e2e", "lines": 5 }));
        if log.contains("~ #") { break; }
        assert!(Instant::now() < deadline, "guest did not reach a shell; serial tail:\n{log}");
        std::thread::sleep(Duration::from_millis(500));
    }
    let (log, _) = m.tool("vm_serial", json!({ "name": "e2e", "lines": 500 }));
    assert!(log.contains("Linux version"));

    // The VM belongs to the daemon: it survives the MCP process that started it.
    drop(m);
    std::thread::sleep(Duration::from_secs(2));
    let mut m = Mcp::start(&home);
    let (list, _) = m.tool("vm_list", json!({}));
    let list: Value = serde_json::from_str(&list).unwrap();
    assert_eq!(list[0]["vm"]["name"], "e2e");
    assert_eq!(list[0]["running"], true);
    assert_eq!(list[0]["vm"]["memory_mb"], 512);

    assert!(m.tool("vm_delete", json!({ "name": "e2e" })).1, "delete while running must fail");
    let (t, err) = m.tool("vm_stop", json!({ "name": "e2e" }));
    assert!(!err, "{t}");
    let (list, _) = m.tool("vm_list", json!({}));
    assert!(list.contains("\"running\": false"));
    let (t, err) = m.tool("vm_delete", json!({ "name": "e2e" }));
    assert!(!err, "{t}");
    assert_eq!(m.tool("vm_list", json!({})).0, "[]");
    assert!(!home.join("vms").join("e2e").exists());

    // Wrong token is rejected by the daemon
    let ep: Value = serde_json::from_str(&std::fs::read_to_string(home.join("run").join("daemon.json")).unwrap()).unwrap();
    let mut s = std::net::TcpStream::connect(("127.0.0.1", ep["port"].as_u64().unwrap() as u16)).unwrap();
    writeln!(s, "not-the-token").unwrap();
    writeln!(s, "{}", json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut buf = String::new();
    let n = BufReader::new(s).read_line(&mut buf).unwrap_or(0);
    assert_eq!(n, 0, "daemon answered without a valid token: {buf}");

    assert!(m.rpc("rhyper/shutdown", json!({}))["result"].is_object());
    drop(m);
    std::thread::sleep(Duration::from_millis(500));
    let _ = std::fs::remove_dir_all(&home);
}

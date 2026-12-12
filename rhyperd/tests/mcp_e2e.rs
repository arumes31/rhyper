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

/// Stops the test's daemon (and so its VMs) even when an assertion fails.
struct DaemonGuard(std::path::PathBuf);
impl Drop for DaemonGuard {
    fn drop(&mut self) {
        if let Ok(s) = std::fs::read_to_string(self.0.join("run").join("daemon.json")) {
            if let Some(pid) = serde_json::from_str::<Value>(&s).ok().and_then(|v| v["pid"].as_u64()) {
                let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).output();
            }
        }
        std::thread::sleep(Duration::from_millis(500));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn create_boot_stop_delete_over_mcp() {
    if !Path::new(PKG).join("vmlinux").exists() { eprintln!("skipped: OpenVMM test kernel not restored"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-e2e-{}", std::process::id()));
    let _guard = DaemonGuard(home.clone());
    // The relay's stdout reaches EOF when it exits, although the daemon it started (no daemon runs yet) lives on
    // (the daemon must not inherit the relay's stdio).
    {
        let mut r = Command::new(env!("CARGO_BIN_EXE_rhyperd"))
            .arg("mcp").env("RHYPER_HOME", home.join("vms")).env("RHYPER_RUNTIME", home.join("run"))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        drop(r.stdin.take()); // EOF on stdin: the relay exits
        let mut out = r.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || { let mut b = Vec::new(); let _ = std::io::Read::read_to_end(&mut out, &mut b); let _ = tx.send(()); });
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok(), "relay stdout never closed");
        let _ = r.wait();
    }

    let mut m = Mcp::start(&home);

    let init = m.rpc("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } }));
    assert_eq!(init["result"]["serverInfo"]["name"], "rhyperd");
    writeln!(m.stdin, "{}", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).unwrap(); // no reply expected

    let tools = m.rpc("tools/list", json!({}));
    let names: Vec<_> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["vm_list", "vm_create", "vm_start", "vm_stop", "vm_shutdown", "disk_create", "disk_convert", "disk_info", "vm_checkpoint", "vm_delete", "vm_exec", "vm_serial", "node_info", "node_add", "node_list", "node_remove"]);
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

#[test]
fn guest_agent_exec_over_mcp() {
    let agent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../agent/target/release/rhyper-agent");
    if !Path::new(PKG).join("vmlinux").exists() || !agent.exists() { eprintln!("skipped: test kernel or agent not built"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-agent-{}", std::process::id()));
    let _guard = DaemonGuard(home.clone());
    let mut m = Mcp::start(&home);
    let k = format!(r"{PKG}\vmlinux");
    let i = format!(r"{PKG}\initrd");

    assert!(m.tool("vm_create", json!({ "name": "noinitrd", "kernel": k, "agent": true })).1, "agent without initrd must fail");
    let (t, err) = m.tool("vm_create", json!({ "name": "ag", "memory_mb": 512, "kernel": k, "initrd": i, "agent": true }));
    assert!(!err, "{t}");
    assert!(home.join("vms").join("ag").join("initrd.rhyper").exists());
    assert!(!m.tool("vm_create", json!({ "name": "plain", "memory_mb": 512, "kernel": k, "initrd": i })).1);

    assert!(m.tool("vm_exec", json!({ "name": "ag", "command": "true" })).0.contains("not running"));
    assert!(!m.tool("vm_start", json!({ "name": "ag" })).1);

    let (t, err) = m.tool("vm_exec", json!({ "name": "ag", "command": "echo hi-$((1+1)); uname -s; cat /proc/cmdline; id -u" }));
    assert!(!err, "{t}\n--- serial:\n{}\n--- openvmm.log:\n{}", m.tool("vm_serial", json!({ "name": "ag", "lines": 400 })).0.lines().filter(|l| l.contains("ttyS") || l.contains("rhyper") || l.contains("serial")).collect::<Vec<_>>().join("\n"),
        std::fs::read_to_string(home.join("vms").join("ag").join("openvmm.log")).unwrap_or_default().lines().filter(|l| !l.contains("msr")).collect::<Vec<_>>().join("\n"));
    let r: Value = serde_json::from_str(&t).unwrap();
    let out = r["stdout"].as_str().unwrap();
    assert_eq!(r["exit_code"], 0, "{t}");
    assert!(out.contains("hi-2") && out.contains("Linux") && out.contains("rdinit=/rhyper/init"), "{out}");
    assert!(out.trim_end().ends_with('0'), "agent runs as root: {out}");

    let (t, _) = m.tool("vm_exec", json!({ "name": "ag", "command": "echo oops >&2; exit 7" }));
    let r: Value = serde_json::from_str(&t).unwrap();
    assert_eq!((r["exit_code"].as_i64(), r["stderr"].as_str()), (Some(7), Some("oops\n")));

    // the serial console still shows the normal boot: the agent hook hands over to the distro's init
    let (log, _) = m.tool("vm_serial", json!({ "name": "ag", "lines": 500 }));
    assert!(log.contains("Linux version"));

    // clean shutdown from inside the guest
    let (t, err) = m.tool("vm_shutdown", json!({ "name": "ag", "timeout_s": 30 }));
    assert!(!err, "{t}\n{}\n{}", m.tool("vm_serial", json!({ "name": "ag", "lines": 15 })).0,
        std::fs::read_to_string(home.join("vms").join("ag").join("openvmm.log")).unwrap_or_default().lines().filter(|l| !l.contains("msr") && !l.contains("device io")).collect::<Vec<_>>().join("\n"));
    let l: Value = serde_json::from_str(&m.tool("vm_list", json!({})).0).unwrap();
    assert_eq!(l.as_array().unwrap().iter().find(|v| v["vm"]["name"] == "ag").unwrap()["running"], false);
    assert!(m.tool("vm_exec", json!({ "name": "ag", "command": "true" })).0.contains("not running"));
    assert!(!m.tool("vm_start", json!({ "name": "ag" })).1, "starts again after shutdown");
    assert!(m.tool("vm_exec", json!({ "name": "ag", "command": "echo again" })).0.contains("again"), "agent reachable after restart");

    assert!(!m.tool("vm_start", json!({ "name": "plain" })).1);
    assert!(m.tool("vm_exec", json!({ "name": "plain", "command": "true" })).0.contains("no guest agent"));

    for n in ["ag", "plain"] {
        assert!(!m.tool("vm_stop", json!({ "name": n })).1);
        assert!(!m.tool("vm_delete", json!({ "name": n })).1);
    }
    assert!(m.rpc("rhyper/shutdown", json!({}))["result"].is_object());
    drop(m);
    std::thread::sleep(Duration::from_millis(500));
    let _ = std::fs::remove_dir_all(&home);
}

/// A second daemon on this machine, with its own store, plays the remote node (TLS on 127.0.0.1).
#[test]
fn manage_vms_on_another_node_over_tls() {
    if !Path::new(PKG).join("vmlinux").exists() { eprintln!("skipped: OpenVMM test kernel not restored"); return; }
    let local = std::env::temp_dir().join(format!("rhyperd-local-{}", std::process::id()));
    let remote = std::env::temp_dir().join(format!("rhyperd-node-{}", std::process::id()));
    let (_g1, _g2) = (DaemonGuard(local.clone()), DaemonGuard(remote.clone()));
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let addr = format!("127.0.0.1:{port}");
    Command::new(env!("CARGO_BIN_EXE_rhyperd")).args(["serve", "--listen", &addr])
        .env("RHYPER_HOME", remote.join("vms")).env("RHYPER_RUNTIME", remote.join("run"))
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while std::net::TcpStream::connect(&addr).is_err() { assert!(Instant::now() < end, "node did not listen"); std::thread::sleep(Duration::from_millis(100)); }

    // pairing data comes from the node itself
    let mut on_node = Mcp::start(&remote);
    let info: Value = serde_json::from_str(&on_node.tool("node_info", json!({})).0).unwrap();
    let (fp, token) = (info["fingerprint"].as_str().unwrap().to_string(), info["token"].as_str().unwrap().to_string());
    assert_eq!((fp.len(), info["listen"].as_str()), (64, Some(addr.as_str())));

    let mut m = Mcp::start(&local);
    let add = |m: &mut Mcp, fp: &str, token: &str| m.tool("node_add", json!({ "name": "n1", "address": addr, "fingerprint": fp, "token": token }));
    let (t, err) = add(&mut m, &"0".repeat(64), &token);
    assert!(err && t.contains("fingerprint"), "impostor certificate must be refused: {t}");
    let (t, err) = add(&mut m, &fp, "wrong-token");
    assert!(err, "wrong token must be refused: {t}");
    assert_eq!(m.tool("node_list", json!({})).0.trim(), "[]", "refused nodes are not saved");
    let (t, err) = add(&mut m, &fp.to_uppercase(), &token);
    assert!(!err, "{t}");
    assert!(add(&mut m, &fp, &token).1, "duplicate node name");
    let nodes: Value = serde_json::from_str(&m.tool("node_list", json!({})).0).unwrap();
    assert_eq!((nodes[0]["name"].as_str(), nodes[0]["online"].as_bool()), (Some("n1"), Some(true)));
    assert!(m.tool("vm_list", json!({ "node": "nope" })).0.contains("unknown node"));

    // a VM on the node: created, started and controlled from here; it lives in the node's store
    let n = |extra: Value| { let mut a = json!({ "node": "n1", "name": "rv" }); a.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone()); a };
    let (t, err) = m.tool("vm_create", n(json!({ "memory_mb": 512, "kernel": format!(r"{PKG}\vmlinux"), "initrd": format!(r"{PKG}\initrd"), "agent": true })));
    assert!(!err, "{t}");
    assert!(remote.join("vms").join("rv").join("vm.json").exists() && !local.join("vms").join("rv").exists());
    assert!(m.tool("vm_list", json!({})).0.trim() == "[]", "not on this machine");
    assert!(!m.tool("vm_start", n(json!({}))).1);
    let (t, err) = m.tool("vm_exec", n(json!({ "command": "echo from-node" })));
    assert!(!err && t.contains("from-node"), "{t}");
    assert!(m.tool("vm_serial", n(json!({ "lines": 400 }))).0.contains("Linux version"));
    let l: Value = serde_json::from_str(&m.tool("vm_list", json!({ "node": "n1" })).0).unwrap();
    assert_eq!(l[0]["running"], true);

    // a remote connection may run VM tools only: no node tools, no hopping on, no shutdown
    assert!(on_node.tool("node_list", json!({})).1 == false, "locally on the node itself node tools work");
    {
        let rnode = rhyperd::node::Node { name: "n1".into(), address: addr.clone(), fingerprint: fp.clone(), token: token.clone() };
        let mut c = rhyperd::node::connect(&rnode).unwrap();
        assert!(c.tool("node_list", json!({})).unwrap_err().contains("only available locally"));
        assert!(c.tool("vm_list", json!({ "node": "n1" })).unwrap_err().contains("not allowed"));
        assert!(c.request("rhyper/shutdown", json!({})).is_err() || std::net::TcpStream::connect(&addr).is_ok());
        assert!(std::net::TcpStream::connect(&addr).is_ok(), "remote shutdown must be ignored");
    }

    assert!(!m.tool("vm_stop", n(json!({}))).1);
    assert!(!m.tool("vm_delete", n(json!({}))).1);
    assert!(!remote.join("vms").join("rv").exists());
    assert!(!m.tool("node_remove", json!({ "name": "n1" })).1);
    assert_eq!(m.tool("node_list", json!({})).0.trim(), "[]");
}

/// Disks in other formats: a VMDK made from a raw image is converted at vm_create and its bytes reach the guest.
#[test]
fn foreign_disk_formats() {
    let agent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../agent/target/release/rhyper-agent");
    if !Path::new(PKG).join("vmlinux").exists() || !agent.exists() { eprintln!("skipped: test kernel or agent not built"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-disk-{}", std::process::id()));
    let _guard = DaemonGuard(home.clone());
    let d = home.join("disks");
    std::fs::create_dir_all(&d).unwrap();
    let p = |n: &str| d.join(n).display().to_string();
    let mut raw = vec![0u8; 1 << 20];
    raw[..16].copy_from_slice(b"RHYPERDISK-12345");
    std::fs::write(p("src.img"), &raw).unwrap();
    let mut m = Mcp::start(&home);

    // every format round-trips through convert and is recognised by info
    for (fmt, q) in [("vmdk", "vmdk"), ("qcow2", "qcow2"), ("vdi", "vdi"), ("vhdx", "vhdx"), ("parallels", "parallels"), ("vhd", "vpc")] {
        let out = p(&format!("disk.{fmt}"));
        let (t, err) = m.tool("disk_convert", json!({ "source": p("src.img"), "dest": out, "format": fmt }));
        assert!(!err, "{fmt}: {t}");
        let i: Value = serde_json::from_str(&m.tool("disk_info", json!({ "path": out })).0).unwrap();
        let size = i["virtual-size"].as_u64().unwrap();
        // VHD rounds up to a CHS geometry
        assert!(i["format"].as_str() == Some(q) && (size == 1 << 20 || (q == "vpc" && size > 1 << 20 && size < 2 << 20)), "{fmt}: {i}");
    }
    assert!(m.tool("disk_convert", json!({ "source": p("src.img"), "dest": p("disk.vmdk"), "format": "vmdk" })).0.contains("already exists"));
    assert!(m.tool("disk_convert", json!({ "source": p("src.img"), "dest": p("x.foo"), "format": "foo" })).0.contains("unknown format"));
    let (t, err) = m.tool("disk_create", json!({ "path": p("new.qcow2"), "size_gb": 4, "format": "qcow2" }));
    assert!(!err, "{t}");
    let i: Value = serde_json::from_str(&m.tool("disk_info", json!({ "path": p("new.qcow2") })).0).unwrap();
    assert_eq!(i["virtual-size"].as_u64(), Some(4 << 30));

    // a VM given the VMDK gets a fixed-VHD copy; the original is untouched; the guest reads the bytes
    let before = std::fs::read(p("disk.vmdk")).unwrap();
    let (t, err) = m.tool("vm_create", json!({ "name": "dv", "memory_mb": 512, "kernel": format!(r"{PKG}\vmlinux"), "initrd": format!(r"{PKG}\initrd"), "agent": true, "disk": p("disk.vmdk") }));
    assert!(!err, "{t}");
    let copy = home.join("vms").join("dv").join("disk.vhd");
    assert!(rhyperd::disk::openvmm_native(&copy.display().to_string()).unwrap(), "converted to a fixed VHD");
    assert_eq!(std::fs::read(p("disk.vmdk")).unwrap(), before, "original disk unchanged");
    let (t, err) = m.tool("vm_start", json!({ "name": "dv" }));
    assert!(!err, "{t}");
    let (t, err) = m.tool("vm_exec", json!({ "name": "dv", "command": "for i in $(seq 50); do [ -b /dev/sda ] && break; sleep 0.2; done; head -c 16 /dev/sda" }));
    assert!(!err && t.contains("RHYPERDISK-12345"), "{t}\n{}", m.tool("vm_serial", json!({ "name": "dv", "lines": 30 })).0);
    // checkpoint: refused while running; then save, change the disk in the guest, restore, see the old bytes
    let cp = |m: &mut Mcp, op: &str, c: &str| m.tool("vm_checkpoint", json!({ "name": "dv", "op": op, "checkpoint": c }));
    assert!(cp(&mut m, "create", "before").0.contains("running"));
    assert!(!m.tool("vm_stop", json!({ "name": "dv" })).1);
    assert!(!cp(&mut m, "create", "before").1);
    assert!(cp(&mut m, "create", "before").0.contains("already exists"));
    assert!(!m.tool("vm_start", json!({ "name": "dv" })).1);
    let (t, _) = m.tool("vm_exec", json!({ "name": "dv", "command": "for i in $(seq 50); do [ -b /dev/sda ] && break; sleep 0.2; done; printf CHANGED-AFTER-CP > /dev/sda; sync; head -c 16 /dev/sda" }));
    assert!(t.contains("CHANGED-AFTER-CP"), "{t}");
    assert!(!m.tool("vm_stop", json!({ "name": "dv" })).1);
    let (t, err) = cp(&mut m, "restore", "before");
    assert!(!err, "{t}");
    assert_eq!(&std::fs::read(&copy).unwrap()[..16], b"RHYPERDISK-12345", "restored disk has the checkpoint's bytes");
    assert_eq!(m.tool("vm_checkpoint", json!({ "name": "dv", "op": "list" })).0, r#"["before"]"#);
    assert!(cp(&mut m, "restore", "nope").0.contains("no checkpoint"));
    assert!(!cp(&mut m, "delete", "before").1);
    assert_eq!(m.tool("vm_checkpoint", json!({ "name": "dv", "op": "list" })).0, "[]");
    assert!(!m.tool("vm_delete", json!({ "name": "dv" })).1);
}

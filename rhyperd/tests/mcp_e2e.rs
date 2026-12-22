//! Sets up and runs a real VM through the MCP interface only.

#![allow(clippy::zombie_processes)] // test daemons and agents are ended by pid, not waited on

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

const PKG: &str = r"D:\BUILD\openvmm\.packages\underhill-deps-private\x64";

/// The guest agent binary: RHYPER_AGENT (as the daemon reads it), else the repo's build.
fn agent_path() -> std::path::PathBuf {
    std::env::var_os("RHYPER_AGENT").map(Into::into).unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../agent/target/release/rhyper-agent"))
}

struct Mcp { child: Child, stdin: ChildStdin, stdout: BufReader<ChildStdout>, id: u64 }

impl Mcp {
    fn start(home: &Path) -> Self { Self::start_in(&home.join("vms"), &home.join("run")) }
    fn start_in(vms: &Path, run: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rhyperd"))
            .arg("mcp").env("RHYPER_HOME", vms).env("RHYPER_RUNTIME", run)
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
struct DaemonGuard(std::path::PathBuf, std::path::PathBuf);
impl DaemonGuard {
    fn new(home: std::path::PathBuf) -> Self { Self(home.join("run"), home) }
    fn in_dirs(vms: std::path::PathBuf, run: std::path::PathBuf) -> Self { Self(run, vms) }
}
impl Drop for DaemonGuard {
    fn drop(&mut self) {
        if let Ok(s) = std::fs::read_to_string(self.0.join("daemon.json")) {
            if let Some(pid) = serde_json::from_str::<Value>(&s).ok().and_then(|v| v["pid"].as_u64()) {
                let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).output();
            }
        }
        // VMs outlive their daemon (it adopts them on restart): end this test's OpenVMM processes too
        let ps = "Get-CimInstance Win32_Process -Filter \"name='openvmm.exe'\" | Where-Object { $_.CommandLine -and $_.CommandLine.Contains($env:P) } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }";
        let _ = Command::new("powershell").args(["-NoProfile", "-Command", ps]).env("P", &self.1).output();
        std::thread::sleep(Duration::from_millis(500));
        let _ = std::fs::remove_dir_all(&self.1);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn create_boot_stop_delete_over_mcp() {
    if !Path::new(PKG).join("vmlinux").exists() { eprintln!("skipped: OpenVMM test kernel not restored"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-e2e-{}", std::process::id()));
    let _guard = DaemonGuard::new(home.clone());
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
    assert_eq!(names, ["vm_list", "vm_create", "vm_start", "vm_stop", "vm_shutdown", "disk_create", "disk_compact", "disk_resize", "disk_check", "disk_orphans", "disk_convert", "disk_info", "disk_merge", "vm_replicate", "vm_failover", "replica_receive", "vm_checkpoint", "vm_pause", "vm_resume", "vm_clone", "vm_configure", "switch_create", "switch_list", "switch_rename", "switch_delete", "vm_delete", "vm_exec", "vm_guest_info", "vm_agent_install", "vm_serial", "vm_install_windows", "vm_install_apps", "vm_docker_link", "windows_catalog", "vm_install_status", "vm_windows_role", "vm_screenshot", "vm_type", "vm_keys", "vm_mouse", "vm_wait_screen", "vm_install_linux", "vm_linux_apps", "vm_database", "vm_databases", "vm_open_folder", "node_info", "node_add", "node_list", "node_remove", "host_health", "host_settings", "host_diagnostics", "host_storage", "wsl_list", "wsl_action", "wsl_online", "wsl_install"]);
    assert_eq!(m.rpc("bogus/method", json!({}))["error"]["code"], -32601);

    // Validation at the trust boundary
    assert!(m.tool("vm_create", json!({ "name": "../evil", "kernel": format!(r"{PKG}\vmlinux") })).1);
    assert!(m.tool("vm_create", json!({ "name": "nofile", "kernel": r"C:\nope\vmlinux" })).1);
    assert!(m.tool("vm_create", json!({ "name": "neither" })).1);
    assert!(m.tool("vm_create", json!({ "name": "tm", "template": "nope" })).1, "template must exist");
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
    let ws = list[0]["memory_bytes"].as_u64().unwrap_or(0);
    assert!(ws > 1 << 20, "working set of the OpenVMM process: {ws}");
    assert!(list[0]["uptime_s"].as_u64().is_some());

    assert!(m.tool("vm_delete", json!({ "name": "e2e" })).1, "delete while running must fail");
    let (t, err) = m.tool("vm_stop", json!({ "name": "e2e" }));
    assert!(!err, "{t}");
    let (list, _) = m.tool("vm_list", json!({}));
    assert!(list.contains("\"running\": false"));
    assert!(list.contains("\"memory_bytes\": null"), "no memory for a stopped VM");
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
    let agent = agent_path();
    if !Path::new(PKG).join("vmlinux").exists() || !agent.exists() { eprintln!("skipped: test kernel or agent not built"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-agent-{}", std::process::id()));
    let _guard = DaemonGuard::new(home.clone());
    let mut m = Mcp::start(&home);
    let k = format!(r"{PKG}\vmlinux");
    let i = format!(r"{PKG}\initrd");

    assert!(m.tool("vm_create", json!({ "name": "noinitrd", "kernel": k, "agent": true })).1, "agent without initrd must fail");
    let (t, err) = m.tool("vm_create", json!({ "name": "ag", "memory_mb": 512, "kernel": k, "initrd": i, "agent": true }));
    assert!(!err, "{t}");
    assert!(home.join("vms").join("ag").join("initrd.rhyper").exists());
    assert!(home.join("vms").join("ag").join("agent.key").exists(), "per-VM agent key");
    // disk-booted VMs take the agent on COM2 (installed in the guest), so COM2 cannot be the UEFI console
    let (t, err) = m.tool("vm_create", json!({ "name": "fw", "disk_size_gb": 1, "agent": true }));
    assert!(!err && home.join("vms").join("fw").join("agent.key").exists(), "{t}");
    assert!(m.tool("vm_create", json!({ "name": "fw2", "disk_size_gb": 1, "agent": true, "uefi_console": "com2" })).0.contains("COM2"));
    assert!(m.tool("vm_agent_install", json!({ "name": "ag", "os": "linux", "method": "media" })).0.contains("vm_create agent: true"));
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
    let (t, err) = m.tool("vm_guest_info", json!({ "name": "ag" }));
    assert!(!err, "{t}");
    let g: Value = serde_json::from_str(&t).unwrap();
    assert!(!g["os"].as_str().unwrap().is_empty() && g["kernel"].as_str().unwrap().contains('.') && !g["hostname"].as_str().unwrap().is_empty() && g["uptime_s"].as_f64().unwrap() > 0.0, "{t}");
    let (total, avail) = (g["mem_total_mb"].as_u64().unwrap_or(0), g["mem_available_mb"].as_u64().unwrap_or(0));
    assert!(total > 300 && total <= 512 && avail > 0 && avail <= total, "{t}");
    assert!(g.get("ipv4").is_some_and(|v| v.is_null() || v.as_str().is_some_and(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok())), "{t}");

    let (t, _) = m.tool("vm_exec", json!({ "name": "ag", "command": "echo oops >&2; exit 7" }));
    let r: Value = serde_json::from_str(&t).unwrap();
    assert_eq!((r["exit_code"].as_i64(), r["stderr"].as_str()), (Some(7), Some("oops\n")));

    // the serial console still shows the normal boot: the agent hook hands over to the distro's init
    let (log, _) = m.tool("vm_serial", json!({ "name": "ag", "lines": 500 }));
    assert!(log.contains("Linux version"));

    // pause: the guest stops answering; resume: it answers again
    assert!(!m.tool("vm_pause", json!({ "name": "ag" })).1);
    assert!(m.tool("vm_pause", json!({ "name": "ag" })).0.contains("already paused"));
    let l: Value = serde_json::from_str(&m.tool("vm_list", json!({})).0).unwrap();
    assert_eq!(l.as_array().unwrap().iter().find(|v| v["vm"]["name"] == "ag").unwrap()["paused"], true);
    let (t, err) = m.tool("vm_exec", json!({ "name": "ag", "command": "echo frozen", "timeout_s": 3 }));
    assert!(err && t.contains("timeout"), "a paused guest must not answer: {t}");
    assert!(!m.tool("vm_resume", json!({ "name": "ag" })).1);
    let (t, err) = m.tool("vm_exec", json!({ "name": "ag", "command": "echo thawed" }));
    assert!(!err && t.contains("thawed"), "{t}");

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

/// Memory hot-add: a VM started with max_memory_mb grows (and shrinks) while it runs. Needs an OpenVMM with
/// virtio-mem (RHYPER_OPENVMM, else the dev build).
#[test]
fn memory_hot_add_over_mcp() {
    let agent = agent_path();
    let vmm = std::env::var("RHYPER_OPENVMM").unwrap_or_else(|_| r"D:\BUILD\openvmm\target\debug\openvmm.exe".into());
    let help = Command::new(&vmm).arg("--help").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    if !Path::new(PKG).join("vmlinux").exists() || !agent.exists() || !help.contains("--virtio-mem") { eprintln!("skipped: test kernel, agent or an OpenVMM with virtio-mem missing"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-hotadd-{}", std::process::id()));
    let _guard = DaemonGuard::new(home.clone());
    let mut m = Mcp::start(&home);
    let (k, i) = (format!(r"{PKG}\vmlinux"), format!(r"{PKG}\initrd"));
    assert!(m.tool("vm_create", json!({ "name": "odd", "memory_mb": 513, "max_memory_mb": 1536, "kernel": k })).0.contains("even"));
    let (t, err) = m.tool("vm_create", json!({ "name": "ha", "memory_mb": 512, "max_memory_mb": 1536, "kernel": k, "initrd": i, "agent": true }));
    assert!(!err, "{t}");
    let (t, err) = m.tool("vm_start", json!({ "name": "ha" }));
    // an OpenVMM without the nested patch has the flag but allows dynamic RAM only on Linux hosts
    if err && t.contains("RAM reclaim") { eprintln!("skipped: this OpenVMM has no dynamic RAM on Windows (scripts/openvmm-nested.patch)"); return; }
    assert!(!err, "{t}");
    let total = |m: &mut Mcp| serde_json::from_str::<Value>(&m.tool("vm_guest_info", json!({ "name": "ha" })).0).ok().and_then(|g| g["mem_total_mb"].as_u64());
    let boot = until("guest agent", 120, || total(&mut m));
    assert!(boot <= 512, "boots with memory_mb: {boot}");
    for (bad, why) in [(json!({ "memory_mb": 2048 }), "max_memory_mb"), (json!({ "memory_mb": 1025 }), "even"), (json!({ "memory_mb": 256 }), "boot RAM"), (json!({ "cpus": 3 }), "stop it first")] {
        let mut a = bad.clone(); a["name"] = json!("ha");
        let (t, err) = m.tool("vm_configure", a);
        assert!(err && t.contains(why), "{bad}: {t}");
    }
    let (t, err) = m.tool("vm_configure", json!({ "name": "ha", "memory_mb": 1536 }));
    assert!(!err, "{t}");
    let grown = until("hot-added memory in the guest", 60, || total(&mut m).filter(|&t| t > boot + 900));
    // lower again: the guest gives the blocks back
    assert!(!m.tool("vm_configure", json!({ "name": "ha", "memory_mb": 1024 })).1);
    until("guest unplugs", 60, || total(&mut m).filter(|&t| t < grown - 400));
    // grown to its maximum, it starts again with all of it
    assert!(!m.tool("vm_configure", json!({ "name": "ha", "memory_mb": 1536 })).1);
    assert!(!m.tool("vm_stop", json!({ "name": "ha" })).1);
    let (t, err) = m.tool("vm_start", json!({ "name": "ha" }));
    assert!(!err, "{t}");
    until("restart with the whole maximum", 120, || total(&mut m).filter(|&t| t > 1400));
    assert!(!m.tool("vm_stop", json!({ "name": "ha" })).1);
    assert!(!m.tool("vm_delete", json!({ "name": "ha" })).1);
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
    let (_g1, _g2) = (DaemonGuard::new(local.clone()), DaemonGuard::new(remote.clone()));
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
    assert!(nodes[0]["latency_ms"].is_u64(), "{nodes}");
    assert!(m.tool("vm_list", json!({ "node": "nope" })).0.contains("unknown node"));

    // a VM on the node: created, started and controlled from here; it lives in the node's store
    let n = |extra: Value| { let mut a = json!({ "node": "n1", "name": "rv" }); a.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone()); a };
    // remote clients' files must be in the node's store or a folder the node allows (host_settings remote_roots)
    let create = json!({ "memory_mb": 512, "kernel": format!(r"{PKG}\vmlinux"), "initrd": format!(r"{PKG}\initrd"), "agent": true });
    let (t, err) = m.tool("vm_create", n(create.clone()));
    assert!(err && t.contains("outside the folders"), "{t}");
    let (t, err) = m.tool("vm_create", n(json!({ "kernel": r"\\server\share\vmlinux" })));
    assert!(err && t.contains("UNC"), "{t}");
    assert!(on_node.tool("host_settings", json!({ "remote_roots": ["no-such-folder"] })).1);
    let (t, err) = on_node.tool("host_settings", json!({ "remote_roots": [PKG] }));
    assert!(!err, "{t}");
    let (t, err) = m.tool("vm_create", n(create));
    assert!(!err, "{t}");
    assert!(remote.join("vms").join("rv").join("vm.json").exists() && !local.join("vms").join("rv").exists());
    assert!(m.tool("vm_list", json!({})).0.trim() == "[]", "not on this machine");
    assert!(!m.tool("vm_start", n(json!({}))).1);
    let (t, err) = m.tool("vm_exec", n(json!({ "command": "echo from-node" })));
    assert!(!err && t.contains("from-node"), "{t}");
    assert!(m.tool("vm_serial", n(json!({ "lines": 400 }))).0.contains("Linux version"));
    // database tools route to the node like other VM tools: detection runs in the node's VM (none there)
    let (t, err) = m.tool("vm_databases", json!({ "node": "n1", "rescan": true }));
    assert!(!err && serde_json::from_str::<Value>(&t).unwrap().as_array().is_some(), "{t}");
    let (t, err) = m.tool("vm_database", n(json!({ "action": "detect" })));
    assert!(!err && t.contains("\"databases\""), "{t}");
    let (t, err) = m.tool("vm_database", n(json!({ "action": "download", "engine": "postgresql", "file": "x.dump", "host_path": r"C:\Windows\x.dump" })));
    assert!(err && t.contains("outside the folders"), "host paths on a node follow its remote_roots: {t}");
    // screen tools forward too (a direct-boot VM has no display)
    assert!(m.tool("vm_screenshot", n(json!({}))).0.contains("no vnc_port"));
    let l: Value = serde_json::from_str(&m.tool("vm_list", json!({ "node": "n1" })).0).unwrap();
    assert_eq!(l[0]["running"], true);

    // a remote connection may run VM tools only: no node tools, no hopping on, no shutdown
    assert!(!on_node.tool("node_list", json!({})).1, "locally on the node itself node tools work");
    {
        let rnode = rhyperd::node::Node { name: "n1".into(), address: addr.clone(), fingerprint: fp.clone(), token: token.clone() };
        let mut c = rhyperd::node::connect(&rnode).unwrap();
        assert!(c.tool("node_list", json!({})).unwrap_err().contains("only available locally"));
        assert!(c.tool("vm_list", json!({ "node": "n1" })).unwrap_err().contains("not allowed"));
        assert!(c.tool("wsl_list", json!({})).unwrap_err().contains("only available locally"), "WSL tools are not served remotely");
        assert!(c.request("rhyper/shutdown", json!({})).is_err(), "remote shutdown must be refused");
        assert!(std::net::TcpStream::connect(&addr).is_ok(), "remote shutdown must be ignored");
    }

    assert!(!m.tool("vm_stop", n(json!({}))).1);
    assert!(!m.tool("vm_delete", n(json!({}))).1);
    assert!(!remote.join("vms").join("rv").exists());
    assert!(!m.tool("node_remove", json!({ "name": "n1" })).1);
    assert_eq!(m.tool("node_list", json!({})).0.trim(), "[]");
}

/// A node that does not answer is listed offline, and calls to it fail after the retries.
#[test]
fn dead_node_is_offline() {
    let home = std::env::temp_dir().join(format!("rhyperd-dead-{}", std::process::id()));
    let _g = DaemonGuard::new(home.clone());
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port(); // closed again: nothing listens
    std::fs::create_dir_all(home.join("run")).unwrap();
    std::fs::write(home.join("run").join("nodes.json"), json!([{ "name": "dead", "address": format!("127.0.0.1:{port}"), "fingerprint": "0".repeat(64), "token": "t" }]).to_string()).unwrap();
    let mut m = Mcp::start(&home);
    let nodes: Value = serde_json::from_str(&m.tool("node_list", json!({})).0).unwrap();
    assert_eq!((nodes[0]["online"].as_bool(), nodes[0]["latency_ms"].is_null()), (Some(false), true), "{nodes}");
    let t = Instant::now();
    assert!(m.tool("vm_list", json!({ "node": "dead" })).1);
    assert!(t.elapsed() >= Duration::from_millis(3500), "retried with backoff");
}

/// WSL tools: list, refusals and starting the disposable rhyper-test distro. Nothing is installed, stopped or shut down.
#[test]
fn wsl_tools() {
    let home = std::env::temp_dir().join(format!("rhyperd-wsl-{}", std::process::id()));
    let _g = DaemonGuard::new(home.clone());
    let mut m = Mcp::start(&home);
    let (t, err) = m.tool("wsl_list", json!({}));
    let list: Value = serde_json::from_str(&t).unwrap();
    assert!(!err && list.as_array().unwrap().iter().any(|d| d["name"].is_string() && d["version"].is_u64()), "{t}");
    let has = |n: &str| list.as_array().unwrap().iter().any(|d| d["name"] == n);
    assert!(m.tool("wsl_action", json!({ "name": "no-such-distro", "action": "start" })).0.contains("unknown WSL distribution"));
    let first = list[0]["name"].as_str().unwrap();
    for action in ["delete", "unregister"] {
        let (t, err) = m.tool("wsl_action", json!({ "name": first, "action": action }));
        assert!(err && t.contains("never deleted"), "{t}");
    }
    assert!(m.tool("wsl_install", json!({ "name": "no-such-distro" })).0.contains("not an online WSL distribution"));
    assert!(m.tool("wsl_install", json!({})).1);
    assert!(m.tool("wsl_list", json!({ "node": "n1" })).0.contains("this machine only"), "never forwarded or run locally in a node's name");
    if has("docker-desktop") {
        let (t, err) = m.tool("wsl_action", json!({ "name": "docker-desktop", "action": "stop" }));
        assert!(err && t.contains("Docker Desktop"), "{t}");
    }
    if has("rhyper-test") {
        let (t, err) = m.tool("wsl_action", json!({ "name": "rhyper-test", "action": "start" }));
        assert!(!err, "{t}");
    }
}

/// Disks in other formats: a VMDK made from a raw image is converted at vm_create and its bytes reach the guest.
/// vm_create with disk_size_gb: a new fixed VHD in the VM's folder (install from an ISO on a DVD drive).
#[test]
fn new_vm_with_new_disk() {
    let home = std::env::temp_dir().join(format!("rhyperd-newdisk-{}", std::process::id()));
    let _guard = DaemonGuard::new(home.clone());
    let mut m = Mcp::start(&home);
    let iso = home.join("x.iso");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(&iso, vec![0u8; 1 << 20]).unwrap();
    let (t, err) = m.tool("vm_create", json!({ "name": "inst", "disk_size_gb": 1, "firmware": "bios", "drives": [{ "path": iso, "dvd": true, "read_only": true }] }));
    assert!(!err, "{t}");
    let l: Value = serde_json::from_str(&m.tool("vm_list", json!({})).0).unwrap();
    let disk = l[0]["vm"]["disk"].as_str().unwrap().to_string();
    assert!(disk.ends_with("disk.vhd") && Path::new(&disk).starts_with(&home), "{disk}");
    assert!(std::fs::metadata(&disk).unwrap().len() > 1 << 30 && rhyperd::disk::openvmm_native(&disk).unwrap(), "a fixed VHD of at least 1 GB, which OpenVMM boots");
    assert!(m.tool("vm_create", json!({ "name": "inst", "disk_size_gb": 1 })).0.contains("already exists"));
    assert!(m.tool("vm_create", json!({ "name": "both", "disk_size_gb": 1, "disk": disk })).1, "disk_size_gb with disk is refused");
    let (t, err) = m.tool("vm_create", json!({ "name": "bad", "disk_size_gb": 1, "cpus": 99 }));
    assert!(err, "{t}");
    assert!(!Path::new(&disk).parent().unwrap().parent().unwrap().join("bad").exists(), "a failed create removes the new disk");
    // template: a stopped VM's disk is cloned into the new VM's folder
    let (t, err) = m.tool("vm_create", json!({ "name": "clone", "template": "inst", "firmware": "bios" }));
    assert!(!err, "{t}");
    let l: Value = serde_json::from_str(&m.tool("vm_list", json!({})).0).unwrap();
    let cd = l.as_array().unwrap().iter().find(|x| x["vm"]["name"] == "clone").unwrap()["vm"]["disk"].as_str().unwrap().to_string();
    assert!(cd != disk && Path::new(&cd).is_file() && rhyperd::disk::openvmm_native(&cd).unwrap(), "{cd}");
    assert!(m.tool("vm_create", json!({ "name": "c2", "template": "inst", "disk_size_gb": 1 })).1, "template with disk_size_gb is refused");
    assert!(!m.tool("vm_delete", json!({ "name": "clone" })).1);
    let (t, err) = m.tool("vm_start", json!({ "name": "inst" }));
    assert!(!err, "{t}");
    assert!(!m.tool("vm_stop", json!({ "name": "inst" })).1);
    assert!(!m.tool("vm_delete", json!({ "name": "inst" })).1);
}

#[test]
fn foreign_disk_formats() {
    let agent = agent_path();
    if !Path::new(PKG).join("vmlinux").exists() || !agent.exists() { eprintln!("skipped: test kernel or agent not built"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-disk-{}", std::process::id()));
    let _guard = DaemonGuard::new(home.clone());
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

    // differencing disk: a qcow2 child on the raw image shows its parent, and merge writes back into it
    let (t, err) = m.tool("disk_create", json!({ "path": p("child.qcow2"), "parent": p("src.img") }));
    assert!(!err, "{t}");
    let i: Value = serde_json::from_str(&m.tool("disk_info", json!({ "path": p("child.qcow2") })).0).unwrap();
    assert!(i["backing-filename"].as_str().unwrap().ends_with("src.img") && i["virtual-size"].as_u64() == Some(1 << 20), "{i}");
    assert!(m.tool("disk_create", json!({ "path": p("child.vhdx"), "parent": p("src.img"), "format": "vhdx" })).0.contains("must be qcow2"));
    assert!(m.tool("disk_merge", json!({ "path": p("new.qcow2") })).0.contains("no parent"));
    let (t, err) = m.tool("disk_merge", json!({ "path": p("child.qcow2") }));
    assert!(!err, "{t}");
    assert_eq!(std::fs::read(p("src.img")).unwrap(), raw, "unchanged child merges to the same parent");

    // check, resize (grow; shrink only with shrink: true), compact
    let c: Value = serde_json::from_str(&m.tool("disk_check", json!({ "path": p("new.qcow2") })).0).unwrap();
    assert_eq!(c["check-errors"].as_u64(), Some(0), "{c}");
    let size = |m: &mut Mcp, f: &str| serde_json::from_str::<Value>(&m.tool("disk_info", json!({ "path": p(f) })).0).unwrap()["virtual-size"].as_u64().unwrap();
    assert!(!m.tool("disk_resize", json!({ "path": p("new.qcow2"), "size_gb": 6 })).1);
    assert_eq!(size(&mut m, "new.qcow2"), 6 << 30);
    assert!(m.tool("disk_resize", json!({ "path": p("new.qcow2"), "size_gb": 2 })).0.contains("shrink: true"));
    assert!(!m.tool("disk_resize", json!({ "path": p("new.qcow2"), "size_gb": 2, "shrink": true })).1);
    assert_eq!(size(&mut m, "new.qcow2"), 2 << 30);
    let (t, err) = m.tool("disk_compact", json!({ "path": p("disk.vhdx") }));
    assert!(!err, "{t}");
    assert_eq!(size(&mut m, "disk.vhdx"), 1 << 20);
    assert!(m.tool("disk_compact", json!({ "path": p("child.qcow2") })).0.contains("differencing"));
    // allocation: VHD dynamic is not OpenVMM-native; VHDX fixed takes its full size; parallels has no fixed
    assert!(!m.tool("disk_create", json!({ "path": p("dyn.vhd"), "size_gb": 1, "allocation": "dynamic" })).1);
    assert!(!rhyperd::disk::openvmm_native(&p("dyn.vhd")).unwrap(), "dynamic VHD");
    assert!(!m.tool("disk_create", json!({ "path": p("fix.vhdx"), "size_gb": 1, "format": "vhdx", "allocation": "fixed" })).1);
    assert!(std::fs::metadata(p("fix.vhdx")).unwrap().len() >= 1 << 30, "fixed VHDX is full size");
    assert!(m.tool("disk_create", json!({ "path": p("x.hdd"), "size_gb": 1, "format": "parallels", "allocation": "fixed" })).0.contains("no fixed"));

    // a VM given the VMDK gets a fixed-VHD copy; the original is untouched; the guest reads the bytes
    let before = std::fs::read(p("disk.vmdk")).unwrap();
    let (t, err) = m.tool("vm_create", json!({ "name": "dv", "memory_mb": 512, "kernel": format!(r"{PKG}\vmlinux"), "initrd": format!(r"{PKG}\initrd"), "agent": true, "disk": p("disk.vmdk") }));
    assert!(!err, "{t}");
    let copy = home.join("vms").join("dv").join("disk.vhd");
    assert!(rhyperd::disk::openvmm_native(&copy.display().to_string()).unwrap(), "converted to a fixed VHD");
    assert_eq!(std::fs::read(p("disk.vmdk")).unwrap(), before, "original disk unchanged");
    // orphans: a stray disk in the store is listed, the VM's disk is not
    let stray = home.join("vms").join("stray.qcow2").display().to_string();
    assert!(!m.tool("disk_create", json!({ "path": stray, "size_gb": 1, "format": "qcow2" })).1);
    let o = m.tool("disk_orphans", json!({})).0;
    assert!(o.contains("stray.qcow2") && !o.contains("disk.vhd"), "{o}");
    let cpath = copy.display().to_string();
    let vchild = p("vmchild.qcow2");
    assert!(!m.tool("disk_create", json!({ "path": vchild, "parent": cpath })).1);
    let (t, err) = m.tool("vm_start", json!({ "name": "dv" }));
    assert!(!err, "{t}");
    // disk tools refuse a disk a running VM uses
    assert!(m.tool("disk_compact", json!({ "path": cpath })).0.contains("running"));
    assert!(m.tool("disk_resize", json!({ "path": cpath, "size_gb": 2 })).0.contains("running"));
    assert!(m.tool("disk_merge", json!({ "path": vchild })).0.contains("running"), "parent in use");
    let (t, err) = m.tool("vm_exec", json!({ "name": "dv", "command": "for i in $(seq 50); do [ -b /dev/sda ] && break; sleep 0.2; done; head -c 16 /dev/sda" }));
    assert!(!err && t.contains("RHYPERDISK-12345"), "{t}\n{}", m.tool("vm_serial", json!({ "name": "dv", "lines": 30 })).0);
    // checkpoint, live: taken while running (the VM pauses for the copy and runs on), change the disk in the guest,
    // restore while running (the VM restarts), see the old bytes
    let cp = |m: &mut Mcp, op: &str, c: &str| m.tool("vm_checkpoint", json!({ "name": "dv", "op": op, "checkpoint": c }));
    let (t, err) = cp(&mut m, "create", "before");
    assert!(!err && t.contains("while running"), "{t}");
    assert!(cp(&mut m, "create", "before").0.contains("already exists"));
    let (t, _) = m.tool("vm_exec", json!({ "name": "dv", "command": "printf CHANGED-AFTER-CP > /dev/sda; sync; head -c 16 /dev/sda" }));
    assert!(t.contains("CHANGED-AFTER-CP"), "the VM runs on after a live checkpoint: {t}");
    let (t, err) = cp(&mut m, "restore", "before");
    assert!(!err && t.contains("started"), "{t}");
    let (t, err) = m.tool("vm_exec", json!({ "name": "dv", "command": "for i in $(seq 50); do [ -b /dev/sda ] && break; sleep 0.2; done; head -c 16 /dev/sda" }));
    assert!(!err && t.contains("RHYPERDISK-12345"), "restarted on the checkpoint's disk: {t}");
    assert!(!m.tool("vm_stop", json!({ "name": "dv" })).1);
    assert_eq!(&std::fs::read(&copy).unwrap()[..16], b"RHYPERDISK-12345", "restored disk has the checkpoint's bytes");
    // a stopped VM's checkpoint is a plain copy
    let (t, err) = cp(&mut m, "create", "cold");
    assert!(!err && !t.contains("while running"), "{t}");
    // chunk store: an unchanged disk adds nothing, one changed byte adds one chunk; a checkpoint stays whole when
    // another that shares its chunks is deleted
    assert!(t.contains("; 0 MB of new data"), "nothing changed since 'before': {t}");
    { use std::io::Write; let mut f = std::fs::OpenOptions::new().write(true).open(&copy).unwrap(); f.write_all(b"CHUNKED-CHANGE!!").unwrap(); }
    let (t, err) = cp(&mut m, "create", "warm");
    assert!(!err && t.contains("; 1 MB of new data"), "{t}");
    let (t, err) = cp(&mut m, "delete", "cold");
    assert!(!err && t.contains("0 MB freed"), "its chunks are still used: {t}");
    assert!(!cp(&mut m, "restore", "before").1);
    assert_eq!(&std::fs::read(&copy).unwrap()[..16], b"RHYPERDISK-12345");
    let (t, err) = cp(&mut m, "restore", "warm");
    assert!(!err, "{t}");
    assert_eq!(&std::fs::read(&copy).unwrap()[..16], b"CHUNKED-CHANGE!!");
    let (t, err) = cp(&mut m, "delete", "warm");
    assert!(!err && t.contains("1 MB freed"), "{t}");
    assert!(!cp(&mut m, "restore", "before").1);
    // an older full-copy checkpoint (<cp>.disk) still lists, restores and deletes
    let cps = home.join("vms").join("dv").join("checkpoints");
    std::fs::write(cps.join("old.disk"), b"OLD-FULL-COPY---").unwrap();
    assert!(m.tool("vm_checkpoint", json!({ "name": "dv", "op": "list" })).0.contains("\"old\""), "older checkpoint listed");
    assert!(cp(&mut m, "create", "old").0.contains("already exists"));
    assert!(!cp(&mut m, "restore", "old").1);
    assert_eq!(std::fs::read(&copy).unwrap(), b"OLD-FULL-COPY---");
    assert!(!cp(&mut m, "delete", "old").1);
    assert!(!cp(&mut m, "restore", "before").1);
    assert_eq!(&std::fs::read(&copy).unwrap()[..16], b"RHYPERDISK-12345");
    let list = |m: &mut Mcp| serde_json::from_str::<Value>(&m.tool("vm_checkpoint", json!({ "name": "dv", "op": "list" })).0).unwrap();
    let l = list(&mut m);
    assert_eq!(l[0]["name"], "before");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    assert!(now.abs_diff(l[0]["created"].as_u64().unwrap()) < 600, "created timestamp stored: {l}");
    assert!(cp(&mut m, "restore", "nope").0.contains("no checkpoint"));
    // rename and notes keep the timestamp; a taken name or a bad name is refused
    let (t, err) = m.tool("vm_checkpoint", json!({ "name": "dv", "op": "notes", "checkpoint": "before", "notes": "clean install" }));
    assert!(!err, "{t}");
    let (t, err) = m.tool("vm_checkpoint", json!({ "name": "dv", "op": "rename", "checkpoint": "before", "new_name": "base" }));
    assert!(!err, "{t}");
    let l2 = list(&mut m);
    assert_eq!((l2[0]["name"].as_str(), l2[0]["notes"].as_str(), &l2[0]["created"]), (Some("base"), Some("clean install"), &l[0]["created"]), "{l2}");
    assert_eq!(l2.as_array().unwrap().len(), 1);
    assert!(m.tool("vm_checkpoint", json!({ "name": "dv", "op": "rename", "checkpoint": "base", "new_name": "../x" })).1);
    assert!(m.tool("vm_checkpoint", json!({ "name": "dv", "op": "rename", "checkpoint": "nope", "new_name": "y" })).0.contains("no checkpoint"));
    assert!(!cp(&mut m, "delete", "base").1);
    assert_eq!(m.tool("vm_checkpoint", json!({ "name": "dv", "op": "list" })).0, "[]");
    assert!(!m.tool("vm_delete", json!({ "name": "dv" })).1);

    // NVMe: a data disk on bus nvme shows up as /dev/nvme0n1 with the image's bytes
    assert!(m.tool("vm_create", json!({ "name": "nb", "firmware": "bios", "disk": p("src.img"), "drives": [{ "path": p("src.img"), "bus": "nvme" }] })).0.contains("nvme"));
    let (t, err) = m.tool("vm_create", json!({ "name": "nv", "memory_mb": 512, "kernel": format!(r"{PKG}\vmlinux"), "initrd": format!(r"{PKG}\initrd"), "agent": true, "drives": [{ "path": p("src.img"), "bus": "nvme" }] }));
    assert!(!err, "{t}");
    assert!(!m.tool("vm_start", json!({ "name": "nv" })).1);
    let (t, err) = m.tool("vm_exec", json!({ "name": "nv", "command": "for i in $(seq 50); do [ -b /dev/nvme0n1 ] && break; sleep 0.2; done; head -c 16 /dev/nvme0n1" }));
    assert!(!err && t.contains("RHYPERDISK-12345"), "{t}\n{}", m.tool("vm_serial", json!({ "name": "nv", "lines": 40 })).0);
    assert!(!m.tool("vm_stop", json!({ "name": "nv" })).1);
    assert!(!m.tool("vm_delete", json!({ "name": "nv" })).1);
}

fn sig_file(path: &Path, sig: &[u8; 16]) {
    let mut raw = vec![0u8; 1 << 20];
    raw[..16].copy_from_slice(sig);
    std::fs::write(path, raw).unwrap();
}

/// Hyper-V-style settings: validation, OpenVMM mapping (checked in running guests), auto-start.
#[test]
fn vm_settings() {
    let agent = agent_path();
    if !Path::new(PKG).join("vmlinux").exists() || !agent.exists() { eprintln!("skipped: test kernel or agent not built"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-settings-{}", std::process::id()));
    let _guard = DaemonGuard::new(home.clone());
    let d = home.join("files");
    std::fs::create_dir_all(&d).unwrap();
    sig_file(&d.join("data.img"), b"DATADISK-0000001");
    sig_file(&d.join("cd.iso"), b"OPTICAL-00000001");
    let f = |n: &str| d.join(n).display().to_string();
    let mut m = Mcp::start(&home);
    let (k, i) = (format!(r"{PKG}\vmlinux"), format!(r"{PKG}\initrd"));

    // validation
    let bad = [
        json!({ "firmware": "efi" }), json!({ "secure_boot": true }), json!({ "vnc_port": 5999 }),
        json!({ "network": true, "mac": "zz" }), json!({ "port_forwards": ["tcp::1-:2"] }),
        json!({ "network": true, "port_forwards": ["tcp::1-:2,hostfwd=tcp::3-:4"] }), json!({ "boot_order": ["hdd"] }),
        json!({ "drives": [{ "path": "C:\\no\\such.iso", "dvd": true }] }), json!({ "on_guest_reset": "explode" }),
        json!({ "smbios_product": "a,uuid=random" }), json!({ "smbios_serial": "x:y" }), json!({ "smbios_uuid": "not-a-guid" }),
        json!({ "smt": "maybe" }), json!({ "vps_per_socket": 0 }), json!({ "on_guest_watchdog": "reset" }), json!({ "guest_watchdog": true, "on_guest_watchdog": "explode" }),
        json!({ "on_guest_crash": "explode" }), json!({ "on_guest_shutdown": "explode" }), json!({ "crash_dump_path": "C:\\no\\such\\dir\\crash.vmrs" }),
        json!({ "hibernation": true }), json!({ "disable_frontpage": true }), json!({ "uefi_console": "com1" }), json!({ "auto_start_delay_s": 99999 }),
        json!({ "auto_stop_action": "save" }), json!({ "auto_stop_action": "shut_down" }),
    ];
    for b in bad {
        let mut a = json!({ "name": "lv", "kernel": k, "initrd": i, "memory_mb": 512 });
        a.as_object_mut().unwrap().extend(b.as_object().unwrap().clone());
        let (t, err) = m.tool("vm_create", a.clone());
        assert!(err, "must be refused: {a} -> {t}");
    }
    assert!(m.tool("vm_create", json!({ "name": "lv", "kernel": k, "auto_stop_action": "save" })).0.contains("not possible yet"));

    // Linux VM: NAT network with a static MAC, a DVD and a data disk on SCSI
    let (t, err) = m.tool("vm_create", json!({ "name": "lv", "kernel": k, "initrd": i, "memory_mb": 512, "agent": true, "network": true, "mac": "00-15-5D-12-34-56",
        "drives": [{ "path": f("data.img") }, { "path": f("cd.iso"), "dvd": true }], "notes": "test VM",
        "smbios_manufacturer": "Contoso", "smbios_product": "Rhyper Test VM", "smbios_serial": "SN-12345", "smbios_uuid": "12345678-9abc-def0-1234-56789abcdef0",
        "smt": "off", "vps_per_socket": 2, "guest_watchdog": true, "on_guest_watchdog": "reset", "virtio_rng": true, "on_guest_crash": "halt",
        "crash_dump_path": f("crash.vmrs"), "on_guest_shutdown": "halt" }));
    assert!(!err, "{t}");
    // vm_configure: partial update keeps the rest; refused while running
    let (t, err) = m.tool("vm_configure", json!({ "name": "lv", "on_guest_reset": "halt", "cpus": 4 }));
    assert!(!err, "{t}");
    let st: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(st["cpus"], 4);
    assert_eq!((st["smt"].as_str(), st["vps_per_socket"].as_u64(), st["virtio_rng"].as_bool()), (Some("off"), Some(2), Some(true)), "{t}");
    assert!(m.tool("vm_configure", json!({ "name": "lv", "cpus": 99 })).1, "cpus validated");
    assert_eq!((st["on_guest_reset"].as_str(), st["network"].as_bool(), st["notes"].as_str(), st["drives"].as_array().unwrap().len()), (Some("halt"), Some(true), Some("test VM"), 2));
    let (t, err) = m.tool("vm_start", json!({ "name": "lv" }));
    assert!(!err, "{t}");
    assert!(m.tool("vm_configure", json!({ "name": "lv", "notes": "x" })).0.contains("running"));
    let cmd = "for i in $(seq 50); do [ -b /dev/sr0 ] && break; sleep 0.2; done; ls /sys/class/net; cat /sys/class/net/eth0/address; head -c 16 /dev/sda; echo; head -c 16 /dev/sr0; echo; ls /dev/sd* /dev/sr*; cd /sys/class/dmi/id && cat sys_vendor product_name product_serial product_uuid";
    let (t, err) = m.tool("vm_exec", json!({ "name": "lv", "command": cmd }));
    let out = serde_json::from_str::<Value>(&t).map(|v| v["stdout"].as_str().unwrap_or("").to_string()).unwrap_or(t.clone());
    assert!(!err && out.contains("eth0") && out.contains("00:15:5d:12:34:56"), "network adapter with the static MAC: {out}");
    assert!(out.contains("DATADISK-0000001") && out.contains("OPTICAL-00000001"), "data disk and DVD visible: {out}");
    assert!(out.contains("Contoso\nRhyper Test VM\nSN-12345\n12345678-9abc-def0-1234-56789abcdef0"), "SMBIOS identity: {out}");
    // compute and devices: 4 vCPUs on 2 sockets without SMT, virtio RNG
    let cmd = "nproc; grep -c '^processor' /proc/cpuinfo; echo sockets=$(grep '^physical id' /proc/cpuinfo | sort -u | wc -l); echo siblings=$(grep -m1 '^siblings' /proc/cpuinfo); echo cores=$(grep -m1 '^cpu cores' /proc/cpuinfo); ls /dev/hwrng; cat /sys/class/misc/hw_random/rng_current";
    let (t, err) = m.tool("vm_exec", json!({ "name": "lv", "command": cmd }));
    let out = serde_json::from_str::<Value>(&t).map(|v| v["stdout"].as_str().unwrap_or("").to_string()).unwrap_or(t.clone());
    assert!(!err && out.starts_with("4\n") && out.contains("sockets=2") && out.contains(": 2") && !out.contains(": 4"), "4 vCPUs, 2 per socket, no SMT: {out}");
    assert!(out.contains("/dev/hwrng") && out.contains("virtio"), "virtio RNG: {out}");
    // the watchdog device is attached, but Linux direct boot gets no WDAT table from OpenVMM: nothing to see in the guest
    assert!(!m.tool("vm_stop", json!({ "name": "lv" })).1);

    // UEFI (Generation 2) with Secure Boot, TPM and a VNC console, booting an empty disk: firmware runs
    let (t, err) = m.tool("disk_create", json!({ "path": f("uefi.vhd"), "size_gb": 1, "format": "vhd" }));
    assert!(!err, "{t}");
    let vnc = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let (t, err) = m.tool("vm_create", json!({ "name": "g2", "disk": f("uefi.vhd"), "memory_mb": 512, "secure_boot": true, "secure_boot_template": "uefi-ca", "tpm": true,
        "vnc_port": vnc, "drives": [{ "path": f("cd.iso"), "dvd": true }], "network": true, "port_forwards": ["tcp:127.0.0.1:0-:22"],
        "hibernation": true, "uefi_console": "com1" }));
    assert!(!err, "{t}");
    let (t, err) = m.tool("vm_start", json!({ "name": "g2" }));
    assert!(!err, "{t}");
    let mut banner = [0u8; 3];
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(mut c) = std::net::TcpStream::connect(("127.0.0.1", vnc)) {
            c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            if std::io::Read::read_exact(&mut c, &mut banner).is_ok() { break; }
        }
        assert!(Instant::now() < end, "VNC console never answered");
        std::thread::sleep(Duration::from_millis(300));
    }
    assert_eq!(&banner, b"RFB", "graphical console speaks VNC");
    std::thread::sleep(Duration::from_secs(2));
    let l: Value = serde_json::from_str(&m.tool("vm_list", json!({})).0).unwrap();
    assert_eq!(l.as_array().unwrap().iter().find(|v| v["vm"]["name"] == "g2").unwrap()["running"], true, "UEFI VM keeps running");
    assert!(!m.tool("vm_stop", json!({ "name": "g2" })).1);
    // without the frontpage, UEFI with nothing to boot powers the VM off
    assert!(!m.tool("vm_configure", json!({ "name": "g2", "disable_frontpage": true })).1);
    assert!(!m.tool("vm_start", json!({ "name": "g2" })).1);
    let end = Instant::now() + Duration::from_secs(60);
    while m.tool("vm_list", json!({})).0.contains("\"running\": true") { assert!(Instant::now() < end, "UEFI without frontpage kept running"); std::thread::sleep(Duration::from_millis(500)); }

    // BIOS (Generation 1) with a boot order and a DVD on IDE
    let (t, err) = m.tool("disk_create", json!({ "path": f("bios.vhd"), "size_gb": 1, "format": "vhd" }));
    assert!(!err, "{t}");
    let (t, err) = m.tool("vm_create", json!({ "name": "g1", "disk": f("bios.vhd"), "memory_mb": 512, "firmware": "bios", "boot_order": ["optical", "hdd"], "drives": [{ "path": f("cd.iso"), "dvd": true }], "hibernation": true }));
    assert!(!err, "{t}");
    assert!(m.tool("vm_configure", json!({ "name": "g1", "tpm": true })).1, "no TPM on BIOS");
    assert!(m.tool("vm_configure", json!({ "name": "g1", "uefi_console": "com1" })).1, "no UEFI console on BIOS");
    let (t, err) = m.tool("vm_start", json!({ "name": "g1" }));
    assert!(!err, "{t}");
    std::thread::sleep(Duration::from_secs(2));
    assert!(m.tool("vm_list", json!({})).0.contains("\"running\": true"), "BIOS VM keeps running");
    assert!(!m.tool("vm_stop", json!({ "name": "g1" })).1);

    // automatic start in start order with a delay: "ord" (order 1) at once, then "lv" (order 2) 6 s later.
    // Daemon shutdown stops its VMs (no orphans); lv shuts down cleanly through its agent.
    assert!(!m.tool("vm_create", json!({ "name": "ord", "kernel": k, "initrd": i, "memory_mb": 256, "auto_start": true, "start_order": 1 })).1);
    assert!(!m.tool("vm_configure", json!({ "name": "lv", "auto_start": true, "start_order": 2, "auto_start_delay_s": 6, "auto_stop_action": "shut_down" })).1);
    assert!(m.tool("vm_configure", json!({ "name": "ord", "auto_stop_action": "shut_down" })).0.contains("agent"), "shut_down needs the agent");
    assert!(m.rpc("rhyper/shutdown", json!({}))["result"].is_object());
    drop(m);
    std::thread::sleep(Duration::from_millis(800));
    let mut m = Mcp::start(&home);
    let running = |m: &mut Mcp, n: &str| { let l: Value = serde_json::from_str(&m.tool("vm_list", json!({})).0).unwrap(); l.as_array().unwrap().iter().find(|v| v["vm"]["name"] == n).unwrap()["running"].as_bool().unwrap() };
    let t0 = Instant::now();
    while !running(&mut m, "ord") { assert!(t0.elapsed() < Duration::from_secs(10), "ord never auto-started"); std::thread::sleep(Duration::from_millis(200)); }
    assert!(!running(&mut m, "lv"), "lv waits for its delay");
    while !running(&mut m, "lv") { assert!(t0.elapsed() < Duration::from_secs(30), "lv never auto-started"); std::thread::sleep(Duration::from_millis(200)); }
    assert!(t0.elapsed() >= Duration::from_secs(5), "lv started after its delay: {:?}", t0.elapsed());
    assert!(!running(&mut m, "g1") && !running(&mut m, "g2"), "only the auto-start VMs run");
    let log = std::fs::read_to_string(home.join("run").join("daemon.log")).unwrap_or_default();
    assert!(log.find("VM ord: auto-started").unwrap() < log.find("VM lv: auto-started").unwrap(), "start order: {log}");
    let (t, err) = m.tool("vm_exec", json!({ "name": "lv", "command": "echo up" }));
    assert!(!err && t.contains("up"), "lv agent up before the daemon stops: {t}");
    assert!(m.rpc("rhyper/shutdown", json!({}))["result"].is_object());
    std::thread::sleep(Duration::from_millis(800));
    for n in ["lv", "ord"] {
        let pid = serde_json::from_str::<Value>(&std::fs::read_to_string(home.join("vms").join(n).join("vm.json")).unwrap()).unwrap()["pid"].clone();
        assert!(pid.is_null(), "{n} stopped with the daemon");
    }
    let serial = std::fs::read_to_string(home.join("vms").join("lv").join("serial.log")).unwrap_or_default();
    assert!(serial.contains("Power down") || serial.contains("poweroff"), "lv shut down cleanly: {}", &serial[serial.len().saturating_sub(800)..]);
}

/// Removes the test's HNS networks even when an assertion fails.
struct SwitchGuard(std::sync::Mutex<Vec<String>>);
impl Drop for SwitchGuard {
    fn drop(&mut self) {
        for id in self.0.lock().unwrap().iter() { let _ = rhyperd::switch::hns_delete(id); }
        let _ = Command::new("powershell").args(["-NoProfile", "-Command", &format!("Remove-NetNat -Name 'rhyper-n{}' -Confirm:$false -ErrorAction SilentlyContinue", std::process::id() % 1000)]).output();
    }
}

/// Hyper-V-style virtual switches on HNS: private, internal and NAT, with real traffic between guests and host.
#[test]
fn virtual_switches() {
    let agent = agent_path();
    if !Path::new(PKG).join("vmlinux").exists() || !agent.exists() { eprintln!("skipped: test kernel or agent not built"); return; }
    // HNS allows one host-attached rhyper switch per host; another session's (e.g. rhyper-lab) must not be touched
    if let Some(n) = rhyperd::switch::host_attached_rhyper_switch() { eprintln!("skipped: internal/nat switch {n} from another session exists"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-switch-{}", std::process::id()));
    let sw = SwitchGuard(Default::default());
    let _guard = DaemonGuard::new(home.clone());
    let mut m = Mcp::start(&home);
    let tag = std::process::id() % 1000;
    let mk = |m: &mut Mcp, n: &str, kind: &str, subnet: Option<&str>| {
        let mut a = json!({ "name": n, "type": kind });
        if let Some(s) = subnet { a["subnet"] = json!(s); }
        let (t, err) = m.tool("switch_create", a);
        assert!(!err, "{t}");
        let v: Value = serde_json::from_str(&t).unwrap();
        sw.0.lock().unwrap().push(v["id"].as_str().unwrap().to_string());
        v
    };
    let (p, i, n) = (format!("p{tag}"), format!("i{tag}"), format!("n{tag}"));
    let pv = mk(&mut m, &p, "private", None);
    assert!(rhyperd::switch::hns_ids().unwrap().contains(&pv["id"].as_str().unwrap().to_string()), "HNS network exists");
    assert!(m.tool("switch_create", json!({ "name": p, "type": "private" })).0.contains("already exists"));
    assert!(m.tool("switch_create", json!({ "name": "x1", "type": "hub" })).1);
    assert!(m.tool("switch_create", json!({ "name": "x2", "type": "internal", "subnet": "10.0.0.5/24" })).1);
    assert!(m.tool("switch_create", json!({ "name": "x3", "type": "external", "adapter": "no such adapter" })).0.contains("no physical network adapter"));
    mk(&mut m, &i, "internal", Some("192.168.231.0/24"));
    assert!(m.tool("switch_create", json!({ "name": n, "type": "nat" })).0.contains("only one internal or nat"));
    {
        // the limit holds across rhyper stores: HNS is per host
        let home2 = std::env::temp_dir().join(format!("rhyperd-switch2-{}", std::process::id()));
        let _g2 = DaemonGuard::new(home2.clone());
        let mut m2 = Mcp::start(&home2);
        let (t, err) = m2.tool("switch_create", json!({ "name": n, "type": "nat" }));
        assert!(err && t.contains("already is one"), "{t}");
    }
    let l: Value = serde_json::from_str(&m.tool("switch_list", json!({})).0).unwrap();
    assert_eq!(l["switches"].as_array().unwrap().iter().filter(|s| s["active"] == true).count(), 2);

    let (k, ird) = (format!(r"{PKG}\vmlinux"), format!(r"{PKG}\initrd"));
    let vm = |m: &mut Mcp, name: &str, switch: &str, mac: &str| {
        let (t, err) = m.tool("vm_create", json!({ "name": name, "kernel": k, "initrd": ird, "memory_mb": 512, "agent": true, "switch": switch, "mac": mac }));
        assert!(!err, "{t}");
        let (t, err) = m.tool("vm_start", json!({ "name": name }));
        assert!(!err, "{name}: {t}");
    };
    assert!(m.tool("vm_create", json!({ "name": "bad", "kernel": k, "switch": "nope" })).0.contains("unknown switch"));
    vm(&mut m, "va", &p, "00-15-5D-77-00-02");
    let (t, err) = m.tool("vm_create", json!({ "name": "vdup", "kernel": k, "switch": p, "mac": "00-15-5d-77-00-02" }));
    assert!(err && t.contains("already used by VM va"), "duplicate MAC is refused: {t}");
    vm(&mut m, "vb", &p, "00-15-5D-77-00-03");
    vm(&mut m, "vi", &i, "00-15-5D-77-01-0A");
    let exec = |m: &mut Mcp, name: &str, cmd: &str| {
        let (t, err) = m.tool("vm_exec", json!({ "name": name, "command": cmd, "timeout_s": 60 }));
        let v: Value = serde_json::from_str(&t).unwrap_or(json!({ "stdout": t }));
        (err, format!("{}{}", v["stdout"].as_str().unwrap_or(""), v["stderr"].as_str().unwrap_or("")), v["exit_code"].as_i64().unwrap_or(-1))
    };
    let up = |ip: &str| format!("for i in $(seq 50); do [ -e /sys/class/net/eth0 ] && break; sleep 0.2; done; ip link set eth0 up; ip addr add {ip}/24 dev eth0; sleep 1; ");

    // private: VM to VM
    exec(&mut m, "vb", &up("10.77.0.3"));
    let (err, out, code) = exec(&mut m, "va", &format!("{}ping -c 3 -W 2 10.77.0.3", up("10.77.0.2")));
    assert!(!err && code == 0, "private switch: VMs reach each other: {out}");
    // internal: the host reaches the VM, not the private one
    exec(&mut m, "vi", &up("192.168.231.10"));
    let ping = Command::new("ping").args(["-n", "3", "-w", "2000", "192.168.231.10"]).output().unwrap();
    assert!(ping.status.success(), "internal switch: host reaches the VM: {}", String::from_utf8_lossy(&ping.stdout));
    let ping = Command::new("ping").args(["-n", "1", "-w", "1000", "10.77.0.3"]).output().unwrap();
    assert!(!String::from_utf8_lossy(&ping.stdout).contains("TTL="), "private switch is not reachable from the host");

    assert!(m.tool("switch_delete", json!({ "name": p })).0.contains("used by"));
    assert!(m.tool("switch_rename", json!({ "name": p, "new_name": "r1" })).0.contains("running VMs"));
    for v in ["va", "vb", "vi"] {
        assert!(!m.tool("vm_stop", json!({ "name": v })).1);
        assert!(!m.tool("vm_delete", json!({ "name": v })).1);
    }
    // rename: the stopped VMs follow the switch (va..vb are deleted above, so use a fresh one)
    let (t, err) = m.tool("vm_create", json!({ "name": "vr", "kernel": k, "switch": p }));
    assert!(!err, "{t}");
    assert!(m.tool("switch_rename", json!({ "name": p, "new_name": i })).0.contains("already exists"));
    let p = format!("r{tag}");
    let (t, err) = m.tool("switch_rename", json!({ "name": format!("p{tag}"), "new_name": p }));
    assert!(!err, "{t}");
    let l: Value = serde_json::from_str(&m.tool("vm_list", json!({})).0).unwrap();
    assert_eq!(l[0]["vm"]["switch"], json!(p));
    assert!(!m.tool("vm_delete", json!({ "name": "vr" })).1);
    for s in [&p, &i] {
        let (t, err) = m.tool("switch_delete", json!({ "name": s }));
        assert!(!err, "{t}");
    }
    assert!(!rhyperd::switch::hns_ids().unwrap().contains(&pv["id"].as_str().unwrap().to_string()), "HNS network removed");

    // nat: the VM reaches its gateway (the host) and through WinNAT the internet
    mk(&mut m, &n, "nat", Some("192.168.232.0/24"));
    vm(&mut m, "vn", &n, "00-15-5D-77-02-0B");
    // a lease from rhyperd's DHCP server (.100-.199, gateway .1), then the gateway and through WinNAT the internet
    let dhcp = "for i in $(seq 50); do [ -e /sys/class/net/eth0 ] && break; sleep 0.2; done; ip link set eth0 up; mkdir -p /tmp; \
        printf '#!/bin/sh\\n[ \"$1\" = bound ] && ip addr add $ip/24 dev $interface && ip route add default via 192.168.232.1\\nexit 0\\n' > /tmp/dh.sh; chmod +x /tmp/dh.sh; \
        udhcpc -i eth0 -n -q -t 10 -s /tmp/dh.sh && ping -c 2 -W 2 192.168.232.1 && ping -c 2 -W 3 1.1.1.1";
    // Tailscale's WFP filter drops the address-less DHCP request (docs/TROUBLESHOOTING.md): there the guest
    // takes a static address and the lease check is skipped
    let tailscale = std::process::Command::new("sc").args(["query", "Tailscale"]).output().is_ok_and(|o| o.status.success());
    let stat = "for i in $(seq 50); do [ -e /sys/class/net/eth0 ] && break; sleep 0.2; done; ip link set eth0 up; \
        ip addr add 192.168.232.2/24 dev eth0 && ip route add default via 192.168.232.1 && ping -c 2 -W 2 192.168.232.1 && ping -c 2 -W 3 1.1.1.1";
    if tailscale { eprintln!("Tailscale present: DHCP lease step skipped, static guest IP used"); }
    let (err, out, code) = exec(&mut m, "vn", if tailscale { stat } else { dhcp });
    assert!(!err && code == 0, "nat switch: address, gateway and internet: {out}");
    let l: Value = serde_json::from_str(&m.tool("vm_list", json!({})).0).unwrap();
    let ips = l[0]["ips"].as_array().unwrap();
    assert!(tailscale || ips.iter().any(|ip| ip.as_str().unwrap().strip_prefix("192.168.232.").and_then(|h| h.parse::<u8>().ok()).is_some_and(|h| (100..200).contains(&h))), "vm_list shows the leased IP: {l}");
    assert!(!m.tool("vm_stop", json!({ "name": "vn" })).1);
    assert!(!m.tool("vm_delete", json!({ "name": "vn" })).1);
    let (t, err) = m.tool("switch_delete", json!({ "name": n }));
    assert!(!err, "{t}");
}

#[test]
fn port_forward_conflicts() {
    if !Path::new(PKG).join("vmlinux").exists() { eprintln!("skipped: test kernel not built"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-ports-{}", std::process::id()));
    let _guard = DaemonGuard::new(home.clone());
    let mut m = Mcp::start(&home);
    let k = format!(r"{PKG}\vmlinux");
    let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = busy.local_addr().unwrap().port();
    let (t, err) = m.tool("vm_create", json!({ "name": "pf", "kernel": k, "network": true, "port_forwards": [format!("tcp::{port}-:22")] }));
    assert!(err && t.contains("already in use"), "create refuses a bound port: {t}");
    drop(busy);
    let (t, err) = m.tool("vm_create", json!({ "name": "pf", "kernel": k, "network": true, "port_forwards": [format!("tcp::{port}-:22")] }));
    assert!(!err, "{t}");
    let busy = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    let (t, err) = m.tool("vm_start", json!({ "name": "pf" }));
    assert!(err && t.contains("already in use"), "start refuses a bound port: {t}");
    let (t, err) = m.tool("vm_configure", json!({ "name": "pf", "network": true, "port_forwards": [format!("tcp::{port}-:22")] }));
    assert!(err && t.contains("already in use"), "configure refuses a bound port: {t}");
    drop(busy);
    assert!(!m.tool("vm_delete", json!({ "name": "pf" })).1);
}

#[test]
fn host_health_and_diagnostics() {
    let home = std::env::temp_dir().join(format!("rhyperd-host-{}", std::process::id()));
    let _guard = DaemonGuard::new(home.clone());
    let run = home.join("run");
    std::fs::create_dir_all(&run).unwrap();
    // a node registry with a token, and a legacy plaintext host key: both must stay out of the bundle
    std::fs::write(run.join("nodes.json"), r#"[{"name":"n1","address":"10.0.0.1:7443","fingerprint":"ab","token":"node-secret-token-123"}]"#).unwrap();
    std::fs::write(run.join("host_key"), [7u8; 32]).unwrap();
    let mut m = Mcp::start(&home);

    let (t, err) = m.tool("host_health", json!({}));
    assert!(!err, "{t}");
    let h: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(h["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!((h["vms_running"].as_u64(), h["vms_stopped"].as_u64()), (Some(0), Some(0)));
    assert!(h["cpu_percent"].as_f64().is_some_and(|c| (0.0..=100.0).contains(&c)) && h["memory_total_bytes"].as_u64() > Some(0), "{t}");
    for k in ["uptime_s", "whp_available", "hyperv_enabled", "openvmm", "openvmm_exists"] { assert!(!h[k].is_null(), "{k} missing: {t}"); }
    assert_eq!(h["warning"].is_string(), h["hyperv_enabled"] == true);

    let (t, err) = m.tool("host_storage", json!({}));
    assert!(!err, "{t}");
    let st: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(st["locations"][0]["location"], "home");
    assert!(st["locations"][0]["free_bytes"].as_u64() > Some(0), "{t}");

    // secrets on disk are DPAPI-protected, not plaintext
    let info: Value = serde_json::from_str(&m.tool("node_info", json!({})).0).unwrap();
    let token = info["token"].as_str().unwrap().to_string();
    assert!(!String::from_utf8_lossy(&std::fs::read(run.join("remote_token")).unwrap()).contains(&token));

    let (zip, err) = m.tool("host_diagnostics", json!({}));
    assert!(!err, "{zip}");
    assert!(zip.ends_with(".zip") && Path::new(&zip).starts_with(&run), "{zip}");
    let out = home.join("unzipped");
    let st = Command::new("powershell.exe").args(["-NoProfile", "-Command", "Expand-Archive -Path $env:Z -DestinationPath $env:D"]).env("Z", &zip).env("D", &out).status().unwrap();
    assert!(st.success());
    let mut all = String::new();
    for e in std::fs::read_dir(&out).unwrap().flatten() { all.push_str(&String::from_utf8_lossy(&std::fs::read(e.path()).unwrap_or_default())); }
    assert!(out.join("daemon.log").exists() && out.join("nodes.json").exists(), "{all}");
    assert!(all.contains("rhyperd") && all.contains("n1"), "{all}");
    for secret in [token.as_str(), "node-secret-token-123"] { assert!(!all.contains(secret), "secret {secret} in bundle"); }
    assert!(!out.join("host_key").exists() && !out.join("daemon.json").exists() && !out.join("tls_key.der").exists());
    assert!(m.rpc("rhyper/shutdown", json!({}))["result"].is_object());
}

#[test]
fn host_settings_memory_check_and_vm_dir() {
    if !Path::new(PKG).join("vmlinux").exists() { eprintln!("skipped: OpenVMM test kernel not restored"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-hostset-{}", std::process::id()));
    let _guard = DaemonGuard::new(home.clone());
    let mut m = Mcp::start(&home);

    let (t, err) = m.tool("host_settings", json!({}));
    assert!(!err, "{t}");
    let h: Value = serde_json::from_str(&t).unwrap();
    assert_eq!((h["reserve_mb"].as_u64(), h["vm_dir"].as_str(), h["disk_dir"].as_str()), (Some(2048), Some(""), Some("")), "{t}");
    assert!(m.tool("host_settings", json!({ "reserve_mb": -1 })).1);
    assert!(m.tool("host_settings", json!({ "vm_dir": "relative" })).1);

    // a reserve larger than any host's RAM: every start is refused unless forced
    let alt = home.join("alt");
    let (t, err) = m.tool("host_settings", json!({ "reserve_mb": 1_000_000, "vm_dir": alt.display().to_string(), "disk_dir": home.join("disks").display().to_string() }));
    assert!(!err, "{t}");
    let h: Value = serde_json::from_str(&m.tool("host_settings", json!({})).0).unwrap();
    assert_eq!((h["reserve_mb"].as_u64(), h["vm_dir"].as_str()), (Some(1_000_000), Some(alt.to_str().unwrap())));
    assert!(home.join("run").join("host_settings.json").is_file());

    let (t, err) = m.tool("disk_create", json!({ "path": "d.vhd", "size_gb": 1 }));
    assert!(!err, "{t}");
    assert!(home.join("disks").join("d.vhd").is_file(), "{t}");

    let (t, err) = m.tool("vm_create", json!({ "name": "big", "memory_mb": 512, "kernel": format!(r"{PKG}\vmlinux"), "initrd": format!(r"{PKG}\initrd") }));
    assert!(!err, "{t}");
    assert!(alt.join("big").join("vm.json").is_file() && !home.join("vms").join("big").exists());
    let list: Value = serde_json::from_str(&m.tool("vm_list", json!({})).0).unwrap();
    assert_eq!(list[0]["vm"]["name"], "big");

    let (t, err) = m.tool("vm_start", json!({ "name": "big" }));
    assert!(err && t.contains("not enough host memory") && t.contains("force"), "{t}");
    let (t, err) = m.tool("vm_start", json!({ "name": "big", "force": true }));
    assert!(!err, "{t}");
    let (t, err) = m.tool("vm_stop", json!({ "name": "big" }));
    assert!(!err, "{t}");
    assert!(!m.tool("vm_delete", json!({ "name": "big" })).1);
    assert!(!alt.join("big").exists());
    assert!(m.rpc("rhyper/shutdown", json!({}))["result"].is_object());
}

/// A Windows ISO: RHYPER_WIN_ISO, else Win11*.iso / *windows_11*.iso in Downloads.
fn windows_iso() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("RHYPER_WIN_ISO") { return Some(p.into()); }
    let dl = Path::new(&std::env::var_os("USERPROFILE")?).join("Downloads");
    std::fs::read_dir(dl).ok()?.flatten().map(|e| e.path()).find(|p| {
        let n = p.file_name().unwrap().to_string_lossy().to_lowercase();
        n.ends_with(".iso") && (n.starts_with("win11") || n.contains("windows_11"))
    })
}

/// vm_install_windows without starting: the answer media holds autounattend.xml and is readable by this user only.
#[test]
fn windows_install_media() {
    let Some(iso) = windows_iso() else { eprintln!("skipped: no Windows ISO"); return; };
    let home = std::env::temp_dir().join(format!("rhyperd-win-{}", std::process::id()));
    let _guard = DaemonGuard::new(home.clone());
    let mut m = Mcp::start(&home);
    let (t, err) = m.tool("vm_install_windows", json!({ "name": "w", "iso": iso, "admin_user": "admin", "admin_password": "Secr3t-pw!", "disk_size_gb": 1,
        "users": [{ "name": "bob", "password": "Bob-pw-1" }], "apps": ["Tailscale.Tailscale"], "ssh_port_forward": 2299, "start": false }));
    assert!(!err, "{t}");
    let l: Value = serde_json::from_str(&m.tool("vm_list", json!({})).0).unwrap();
    let vm = &l[0]["vm"];
    assert!(!vm.to_string().contains("Secr3t") && !vm.to_string().contains("Bob-pw"), "no secrets in the config");
    assert_eq!(vm["port_forwards"][0], "tcp::2299-:22");
    assert!(vm["agent"] == true && vm["secure_boot"] == true && vm["tpm"] == true && vm["secure_boot_template"] == "windows");
    let media = vm["drives"][1]["path"].as_str().unwrap().to_string();
    assert!(media.ends_with("answers.iso"), "{media}");
    let check = "$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value; $a = (Get-Acl $env:M).Access; \
        if ($a.Count -ne 1 -or $a[0].IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value -ne $sid) { throw 'acl' }; \
        $d = (Mount-DiskImage -ImagePath $env:M -PassThru -StorageType ISO | Get-Volume).DriveLetter; \
        try { $x = Get-Content \"${d}:\\autounattend.xml\" -Raw; if ($x -notmatch 'bob' -or -not (Test-Path \"${d}:\\rhyper-setup.ps1\") -or -not (Test-Path \"${d}:\\rhyper-agent\\rhyper-agent.exe\")) { throw 'content' } } finally { Dismount-DiskImage -ImagePath $env:M | Out-Null }";
    let o = Command::new("powershell.exe").args(["-NoProfile", "-Command", check]).env("M", &media).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!m.tool("vm_delete", json!({ "name": "w" })).1);
    assert!(!Path::new(&media).exists(), "the media goes with the VM");
}

/// A disk-installed (UEFI-booted) Linux guest: an Ubuntu cloud image (RHYPER_TEST_LINUX_DISK, e.g.
/// noble-server-cloudimg-amd64.img) with a cloud-init seed; vm_agent_install over SSH, then vm_exec over COM2.
#[test]
fn agent_install_in_disk_linux_guest() {
    let Ok(img) = std::env::var("RHYPER_TEST_LINUX_DISK") else { eprintln!("skipped: set RHYPER_TEST_LINUX_DISK"); return };
    if !agent_path().exists() { eprintln!("skipped: agent not built"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-diskagent-{}", std::process::id()));
    let _guard = DaemonGuard::new(home.clone());
    std::fs::create_dir_all(&home).unwrap();
    let seed = home.join("seed.iso");
    let user_data = "#cloud-config\npassword: rhyper-test\nchpasswd: { expire: false }\nssh_pwauth: true\n";
    rhyperd::agent_media::build_iso(&[("user-data".into(), user_data.into()), ("meta-data".into(), b"instance-id: rhyper-dl\n".to_vec())], &seed, "cidata", true).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut m = Mcp::start(&home);
    let (t, err) = m.tool("vm_create", json!({ "name": "dl", "cpus": 2, "memory_mb": 4096, "disk": img, "agent": true, "network": true,
        "port_forwards": [format!("tcp::{port}-:22")], "drives": [{ "path": seed, "dvd": true, "read_only": true }] }));
    assert!(!err, "{t}");
    assert!(home.join("vms").join("dl").join("agent.key").exists(), "per-VM key");
    let (t, err) = m.tool("vm_start", json!({ "name": "dl", "force": true }));
    assert!(!err, "{t}");
    // cloud-init sets the password on first boot; retry until SSH takes it
    let end = Instant::now() + Duration::from_secs(600);
    let (t, err) = loop {
        let r = m.tool("vm_agent_install", json!({ "name": "dl", "os": "linux", "method": "ssh", "ssh_user": "ubuntu", "ssh_password": "rhyper-test" }));
        if !r.1 || Instant::now() > end { break r; }
        std::thread::sleep(Duration::from_secs(10));
    };
    assert!(!err && t.contains("it answers"), "{t}\n{}", m.tool("vm_serial", json!({ "name": "dl", "lines": 40 })).0);
    assert!(!std::fs::read_to_string(home.join("vms").join("dl").join("vm.json")).unwrap().contains("rhyper-test"), "password not stored");
    let (t, err) = m.tool("vm_exec", json!({ "name": "dl", "command": "cat /proc/cmdline; id -u; systemctl is-active rhyper-agent" }));
    let r: Value = serde_json::from_str(&t).unwrap_or_else(|_| panic!("{t}"));
    let out = r["stdout"].as_str().unwrap();
    assert!(!err && !out.contains("rdinit=/rhyper/init") && out.contains("\n0\nactive"), "{out}");
    let (t, err) = m.tool("vm_guest_info", json!({ "name": "dl" }));
    assert!(!err && t.contains("Ubuntu"), "{t}");
    let l: Value = serde_json::from_str(&m.tool("vm_list", json!({})).0).unwrap();
    assert_eq!(l.as_array().unwrap().iter().find(|v| v["vm"]["name"] == "dl").unwrap()["agent_connected"], true);
    // the serial console stays on COM1
    assert!(m.tool("vm_serial", json!({ "name": "dl", "lines": 400 })).0.contains("Ubuntu"));
    assert!(!m.tool("vm_stop", json!({ "name": "dl" })).1);
}

#[test]
fn tags_folder_cpu_clone_open_folder() {
    if !Path::new(PKG).join("vmlinux").exists() { eprintln!("skipped: OpenVMM test kernel not restored"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-inv-{}", std::process::id()));
    let _guard = DaemonGuard::new(home.clone());
    let mut m = Mcp::start(&home);
    let (k, i) = (format!(r"{PKG}\vmlinux"), format!(r"{PKG}\initrd"));
    let disk = home.join("d.vhd").display().to_string();
    assert!(!m.tool("disk_create", json!({ "path": disk, "size_gb": 1 })).1);
    let (t, err) = m.tool("vm_create", json!({ "name": "inv", "memory_mb": 256, "kernel": k, "initrd": i, "disk": disk, "tags": ["prod", "web"], "folder": "Production/Web", "vnc_port": null }));
    assert!(!err, "{t}");
    let entry = |m: &mut Mcp, n: &str| { let l: Value = serde_json::from_str(&m.tool("vm_list", json!({})).0).unwrap(); l.as_array().unwrap().iter().find(|v| v["vm"]["name"] == n).cloned().unwrap() };
    let e = entry(&mut m, "inv");
    assert_eq!((e["vm"]["tags"].clone(), e["vm"]["folder"].as_str(), e["checkpoints"].as_u64()), (json!(["prod", "web"]), Some("Production/Web"), Some(0)), "{e}");
    for bad in [json!({ "tags": ["has space"] }), json!({ "tags": ["a", "a"] }), json!({ "folder": "/lead" }), json!({ "folder": "a//b" })] {
        let mut a = bad.clone(); a["name"] = json!("inv");
        assert!(m.tool("vm_configure", a).1, "{bad} accepted");
    }
    assert!(!m.tool("vm_checkpoint", json!({ "name": "inv", "op": "create", "checkpoint": "c1" })).1);
    assert_eq!(entry(&mut m, "inv")["checkpoints"], 1);

    // tags and folder change while the VM runs; nothing else does
    let (t, err) = m.tool("vm_start", json!({ "name": "inv", "force": true }));
    assert!(!err, "{t}");
    let (t, err) = m.tool("vm_configure", json!({ "name": "inv", "folder": "Archive", "tags": ["dev"] }));
    assert!(!err, "{t}");
    let (t, err) = m.tool("vm_configure", json!({ "name": "inv", "cpus": 3 }));
    assert!(err && t.contains("running"), "{t}");
    let e = entry(&mut m, "inv");
    assert_eq!((e["vm"]["folder"].as_str(), e["vm"]["tags"].clone()), (Some("Archive"), json!(["dev"])));
    assert!(e.get("cpu_percent").is_some(), "{e}");
    std::thread::sleep(Duration::from_secs(2));
    let p = entry(&mut m, "inv")["cpu_percent"].as_f64();
    assert!(p.is_some_and(|p| (0.0..=100.0).contains(&p)), "cpu_percent {p:?}");
    assert!(m.tool("vm_clone", json!({ "name": "inv", "new_name": "inv2" })).1, "clone while running must fail");
    assert!(!m.tool("vm_stop", json!({ "name": "inv" })).1);
    assert!(entry(&mut m, "inv")["cpu_percent"].is_null());

    // clones: full copies the disk; linked refuses writable disks; Linux direct boot without disks links
    assert!(m.tool("vm_clone", json!({ "name": "inv", "new_name": "inv", })).1);
    assert!(m.tool("vm_clone", json!({ "name": "inv", "new_name": "../x" })).1);
    let (t, err) = m.tool("vm_clone", json!({ "name": "inv", "new_name": "inv-l", "linked": true }));
    assert!(err && t.contains("full copy"), "{t}");
    assert!(!home.join("vms").join("inv-l").exists());
    let (t, err) = m.tool("vm_clone", json!({ "name": "inv", "new_name": "inv-f" }));
    assert!(!err, "{t}");
    let c = entry(&mut m, "inv-f");
    let cd = c["vm"]["disk"].as_str().unwrap().to_string();
    assert!(Path::new(&cd).starts_with(home.join("vms").join("inv-f")) && Path::new(&cd).is_file(), "{c}");
    assert_eq!((c["vm"]["folder"].as_str(), c["checkpoints"].as_u64()), (Some("Archive"), Some(0)));
    let (t, err) = m.tool("vm_create", json!({ "name": "lx", "memory_mb": 256, "kernel": k, "initrd": i }));
    assert!(!err, "{t}");
    let (t, err) = m.tool("vm_clone", json!({ "name": "lx", "new_name": "lx2", "linked": true }));
    assert!(!err, "{t}");
    assert_eq!(entry(&mut m, "lx2")["vm"]["kernel"].as_str(), Some(k.as_str()));
    let (t, err) = m.tool("vm_start", json!({ "name": "inv-f", "force": true }));
    assert!(!err, "the full clone boots: {t}");
    assert!(!m.tool("vm_stop", json!({ "name": "inv-f" })).1);

    // open folder: the VM's folder, local only
    let (t, err) = m.tool("vm_open_folder", json!({ "name": "inv-f", "open": false }));
    assert!(!err && Path::new(&t) == home.join("vms").join("inv-f"), "{t}");
    assert!(m.tool("vm_open_folder", json!({ "name": "ghost", "open": false })).1);
    let tools = m.rpc("tools/list", json!({}));
    let of = tools["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "vm_open_folder").unwrap().clone();
    assert!(of["inputSchema"]["properties"].get("node").is_none(), "not forwarded to nodes");
    assert!(m.rpc("rhyper/shutdown", json!({}))["result"].is_object());
}

/// vm_screenshot as decoded RGB pixels; saves the PNG under RHYPER_SHOTS when set.
fn screenshot(m: &mut Mcp, vm: &str, save: &str) -> (u32, u32, Vec<u8>) {
    use base64::Engine;
    let r = m.rpc("tools/call", json!({ "name": "vm_screenshot", "arguments": { "name": vm } }));
    let c = &r["result"]["content"];
    assert_eq!(r["result"]["isError"], false, "{r}");
    assert!(c[0]["text"].as_str().unwrap().starts_with("screen "), "{r}");
    assert_eq!((c[1]["type"].as_str(), c[1]["mimeType"].as_str()), (Some("image"), Some("image/png")));
    let png = base64::engine::general_purpose::STANDARD.decode(c[1]["data"].as_str().unwrap()).unwrap();
    if let Some(d) = std::env::var_os("RHYPER_SHOTS") { std::fs::write(Path::new(&d).join(format!("{save}.png")), &png).unwrap(); }
    let mut rd = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
    let mut buf = vec![0; rd.output_buffer_size().ok_or("png size").unwrap()];
    let info = rd.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

/// Waits up to `secs` for a screenshot with at least `min` non-black pixels.
fn until_drawn(m: &mut Mcp, vm: &str, min: usize, secs: u64) -> Vec<u8> {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        let (_, _, px) = screenshot(m, vm, "wait");
        let lit = px.chunks(3).filter(|p| p.iter().any(|&v| v > 16)).count();
        if lit >= min { return px; }
        assert!(Instant::now() < end, "screen stayed black ({lit} lit pixels)");
        std::thread::sleep(Duration::from_secs(1));
    }
}

const UBUNTU_ISO: &str = r"D:\ISO\ubuntu-26.04.1-live-server-amd64.iso";

#[test]
fn screen_keyboard_mouse_over_mcp() {
    let vmm = std::env::var("RHYPER_OPENVMM").unwrap_or_else(|_| r"D:\BUILD\openvmm\target\debug\openvmm.exe".into());
    if !Path::new(&vmm).exists() { eprintln!("skipped: openvmm not built"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-screen-{}", std::process::id()));
    let _guard = DaemonGuard::new(home.clone());
    std::fs::create_dir_all(&home).unwrap();
    let disk = |n: &str| home.join(n).display().to_string();
    let mut m = Mcp::start(&home);
    let port = || std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();

    // BIOS, blank disk: "no boot device" text
    assert!(!m.tool("disk_create", json!({ "path": disk("b.vhd"), "size_gb": 1, "format": "vhd" })).1);
    let vnc = port();
    let (t, err) = m.tool("vm_create", json!({ "name": "bs", "memory_mb": 256, "disk": disk("b.vhd"), "firmware": "bios", "vnc_port": vnc }));
    assert!(!err, "{t}");
    assert!(m.tool("vm_screenshot", json!({ "name": "bs" })).0.contains("not running"));
    assert!(m.tool("vm_keys", json!({ "name": "bs", "keys": ["hyper+q"] })).1, "unknown key");
    let (t, err) = m.tool("vm_start", json!({ "name": "bs" }));
    assert!(!err, "{t}");

    // another viewer (like the app's console) connected first stays connected
    let end = Instant::now() + Duration::from_secs(15);
    let mut viewer = loop {
        if let Ok(c) = std::net::TcpStream::connect(("127.0.0.1", vnc)) { break c; }
        assert!(Instant::now() < end, "VNC never answered");
        std::thread::sleep(Duration::from_millis(300));
    };
    {
        use std::io::{Read, Write};
        viewer.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut b = [0u8; 12];
        viewer.read_exact(&mut b).unwrap();
        viewer.write_all(b"RFB 003.008\n").unwrap();
        let mut n = [0u8; 1]; viewer.read_exact(&mut n).unwrap();
        let mut t = vec![0u8; n[0] as usize]; viewer.read_exact(&mut t).unwrap();
        viewer.write_all(&[1]).unwrap();
        let mut r = [0u8; 4]; viewer.read_exact(&mut r).unwrap();
        viewer.write_all(&[1]).unwrap();
        let mut si = [0u8; 24]; viewer.read_exact(&mut si).unwrap();
        let mut name = vec![0u8; u32::from_be_bytes([si[20], si[21], si[22], si[23]]) as usize]; viewer.read_exact(&mut name).unwrap();
        // DesktopSize (-223): OpenVMM drops viewers without it when the guest changes resolution, as BIOS does at boot
        viewer.write_all(&[2, 0, 0, 1, 0xff, 0xff, 0xff, 0x21]).unwrap();
    }

    let px = until_drawn(&mut m, "bs", 1500, 60);
    let (w, h, _) = screenshot(&mut m, "bs", "bios");
    assert!(w >= 640 && h >= 400 && px.len() == (w * h * 3) as usize, "{w}x{h}");
    let (t, err) = m.tool("vm_mouse", json!({ "name": "bs", "x": 10, "y": 10, "action": "double" }));
    assert!(!err, "{t}");
    assert!(m.tool("vm_mouse", json!({ "name": "bs", "x": 10, "y": 10, "action": "drag" })).1, "drag needs to_x/to_y");
    let (t, err) = m.tool("vm_type", json!({ "name": "bs", "text": "ok\n" }));
    assert!(!err, "{t}");
    assert!(m.tool("vm_type", json!({ "name": "bs", "text": "\u{263a}" })).1, "beyond Latin-1");
    let (t, err) = m.tool("vm_wait_screen", json!({ "name": "bs", "timeout_s": 2 }));
    assert!(!err && t.starts_with("screen ") && t.ends_with(')'), "{t}");
    {
        use std::io::{Read, Write};
        viewer.write_all(&[3, 0, 0, 0, 0, 0, 0, 16, 0, 16]).unwrap(); // non-incremental: the server must answer even when nothing changed
        let mut b = [0u8; 1];
        let r = viewer.read_exact(&mut b);
        assert!(r.is_ok(), "the first viewer was disconnected: {r:?}");
    }
    let (t, err) = m.tool("vm_keys", json!({ "name": "bs", "keys": ["ctrl+alt+del"] }));
    assert!(!err && t.contains("ctrl+alt+del"), "{t}");
    // the guest reboots and the VM keeps running (it is not mistaken for a power-off)
    std::thread::sleep(Duration::from_secs(3));
    let l: Value = serde_json::from_str(&m.tool("vm_list", json!({})).0).unwrap();
    assert_eq!(l[0]["running"], true, "{}", std::fs::read_to_string(home.join("vms").join("bs").join("openvmm.log")).unwrap_or_default());
    until_drawn(&mut m, "bs", 1500, 60);
    assert!(!m.tool("vm_stop", json!({ "name": "bs" })).1);

    // UEFI booting the Ubuntu server ISO: GRUB menu
    if !Path::new(UBUNTU_ISO).exists() { eprintln!("skipped GRUB part: {UBUNTU_ISO} missing"); return; }
    assert!(!m.tool("disk_create", json!({ "path": disk("u.vhd"), "size_gb": 4, "format": "vhd" })).1);
    let (t, err) = m.tool("vm_create", json!({ "name": "ub", "memory_mb": 2048, "disk": disk("u.vhd"), "vnc_port": port(), "drives": [{ "path": UBUNTU_ISO, "dvd": true }] }));
    assert!(!err, "{t}");
    let (t, err) = m.tool("vm_start", json!({ "name": "ub", "force": true })); // host memory checks are not under test
    assert!(!err, "{t}");
    until_drawn(&mut m, "ub", 5000, 120);
    std::thread::sleep(Duration::from_secs(5)); // GRUB draws its menu
    // the first key stops GRUB's countdown, so later screens only change by our keys
    assert!(!m.tool("vm_keys", json!({ "name": "ub", "keys": ["up"] })).1);
    std::thread::sleep(Duration::from_secs(1));
    let (_, _, a) = screenshot(&mut m, "ub", "grub-a");
    assert!(!m.tool("vm_keys", json!({ "name": "ub", "keys": ["down"] })).1);
    std::thread::sleep(Duration::from_secs(1));
    let (_, _, b) = screenshot(&mut m, "ub", "grub-b");
    assert!(a != b, "down did not move the GRUB selection");
    assert!(!m.tool("vm_keys", json!({ "name": "ub", "keys": ["up"] })).1);
    std::thread::sleep(Duration::from_secs(1));
    let (_, _, c) = screenshot(&mut m, "ub", "grub-c");
    assert!(a == c, "up did not move the selection back");
    assert!(!m.tool("vm_type", json!({ "name": "ub", "text": "e" })).1);
    std::thread::sleep(Duration::from_secs(1));
    let (_, _, e) = screenshot(&mut m, "ub", "grub-edit");
    assert!(e != c, "e did not open the GRUB editor");
    assert!(!m.tool("vm_keys", json!({ "name": "ub", "keys": ["shift+a", "shift+1", "z"] })).1);
    std::thread::sleep(Duration::from_secs(1));
    screenshot(&mut m, "ub", "grub-shift");
    let (t, _) = m.tool("vm_wait_screen", json!({ "name": "ub", "until_changed": false, "timeout_s": 20 }));
    assert!(t.ends_with("(settled)"), "{t}");
    let (t, _) = m.tool("vm_wait_screen", json!({ "name": "ub", "timeout_s": 3 }));
    assert!(t.ends_with("(timed out)"), "{t}");
    assert!(!m.tool("vm_keys", json!({ "name": "ub", "keys": ["esc", "down", "down", "enter"] })).1);
    std::thread::sleep(Duration::from_secs(8));
    screenshot(&mut m, "ub", "frontpage");
    assert!(!m.tool("vm_mouse", json!({ "name": "ub", "x": 448, "y": 505 })).1, "click Restart now");
    // UEFI has no pointer: OpenVMM's mouse is the VMBus synthetic one, which the firmware does not drive
    let (t, _) = m.tool("vm_wait_screen", json!({ "name": "ub", "timeout_s": 10 }));
    assert!(t.ends_with("(timed out)"), "the UEFI front page reacted to the mouse: update the docs ({t})");
    assert!(!m.tool("vm_stop", json!({ "name": "ub" })).1);
}

/// curl.exe on this host (-k: Portainer's certificate is self-signed). A body goes through stdin, so secrets stay off
/// the command line. Returns (HTTP status, body).
fn curl(args: &[&str], body: Option<&str>) -> (u16, String) {
    let mut c = Command::new("curl.exe");
    c.args(["-sk", "--max-time", "30", "-w", "\n%{http_code}"]).args(args).stdout(Stdio::piped()).stdin(Stdio::piped());
    if body.is_some() { c.args(["-H", "Content-Type: application/json", "--data-binary", "@-"]); }
    let mut ch = c.spawn().expect("curl.exe");
    if let Some(b) = body { ch.stdin.take().unwrap().write_all(b.as_bytes()).unwrap(); }
    let out = String::from_utf8_lossy(&ch.wait_with_output().unwrap().stdout).into_owned();
    let (b, code) = out.rsplit_once('\n').unwrap_or(("", "0"));
    (code.trim().parse().unwrap_or(0), b.to_string())
}

fn exec(m: &mut Mcp, vm: &str, cmd: &str) -> String {
    let (t, err) = m.tool("vm_exec", json!({ "name": vm, "command": cmd, "timeout_s": 300 }));
    let r: Value = serde_json::from_str(&t).unwrap_or_else(|_| panic!("{vm}: {t}"));
    assert!(!err && r["exit_code"] == 0, "{vm}: {cmd}: {t}");
    r["stdout"].as_str().unwrap().to_string()
}

fn until<T>(what: &str, secs: u64, mut f: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(v) = f() { return v; }
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_secs(10));
    }
}

/// The Docker lab, from scratch, over MCP only: lnx-docker1 (Portainer server, Nginx Proxy Manager), lnx-docker2 and
/// lnx-docker3 (Portainer agents), Docker and watchtower on all, on one nat switch with static IPs, then checked from
/// this host. Uses host ports 80, 81 and 9443 and the host's one nat switch, so it runs only when asked:
/// `cargo test --test mcp_e2e docker_lab -- --ignored --nocapture`.
/// RHYPER_LAB_IMAGE: the cloud image (default %TEMP%\rhyper-linux-guest\noble.img; skipped without it).
/// RHYPER_LAB_HOME, RHYPER_LAB_RUNTIME, RHYPER_LAB_VM_DIR: where the daemon keeps things (default: a temp folder).
/// RHYPER_LAB_FORCE=1 starts the VMs without rhyperd's host memory check. RHYPER_LAB_KEEP=1 leaves the daemon and the VMs running. RHYPER_LAB_PASSWORD: Portainer and NPM admin password
/// (default: random, printed once; give it when re-running against a kept lab).
#[test]
#[ignore]
fn docker_lab() {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let img = env("RHYPER_LAB_IMAGE").map(std::path::PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join(r"rhyper-linux-guest\noble.img"));
    if !img.exists() { eprintln!("skipped: no cloud image at {}", img.display()); return; }
    if !agent_path().exists() { eprintln!("skipped: agent not built"); return; }
    let tmp = std::env::temp_dir().join(format!("rhyperd-lab-{}", std::process::id()));
    let keep = env("RHYPER_LAB_KEEP").is_some();
    let home = env("RHYPER_LAB_HOME").map(Into::into).unwrap_or(tmp.join("vms"));
    let run = env("RHYPER_LAB_RUNTIME").map(Into::into).unwrap_or(tmp.join("run"));
    let _sw = (!keep).then(|| SwitchGuard(Default::default()));
    let _guard = (!keep).then(|| DaemonGuard::in_dirs(home.clone(), run.clone()));
    let mut m = Mcp::start_in(&home, &run);
    if let Some(d) = env("RHYPER_LAB_VM_DIR") { assert!(!m.tool("host_settings", json!({ "vm_dir": d })).1); }
    let password = env("RHYPER_LAB_PASSWORD").unwrap_or_else(|| {
        let mut b = [0u8; 12];
        getrandom::fill(&mut b).unwrap();
        let p = format!("Lab-{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>());
        println!("lab admin password (Portainer admin, NPM admin@example.com): {p}");
        p
    });
    let net = "192.168.123";
    // RHYPER_LAB_FORCE=1 skips rhyperd's host memory check
    let force = env("RHYPER_LAB_FORCE").is_some();
    let sw: Value = serde_json::from_str(&m.tool("switch_list", json!({})).0).unwrap();
    if !sw.to_string().contains("\"lab\"") {
        let (t, err) = m.tool("switch_create", json!({ "name": "lab", "type": "nat", "subnet": format!("{net}.0/24") }));
        assert!(!err, "{t}");
        if let (Some(g), Some(id)) = (&_sw, serde_json::from_str::<Value>(&t).ok().and_then(|v| v["id"].as_str().map(String::from))) {
            g.0.lock().unwrap().push(id);
        }
    }
    let vms = [("lnx-docker1", 11), ("lnx-docker2", 12), ("lnx-docker3", 13)];
    for (vm, host) in vms {
        let l = m.tool("vm_list", json!({})).0;
        if l.contains(&format!("\"name\": \"{vm}\"")) { // kept from an earlier run
            let _ = m.tool("vm_start", json!({ "name": vm, "force": force }));
            continue;
        }
        let mut a = json!({ "name": vm, "image": img, "memory_mb": 4096, "cpus": 2, "disk_gb": 30, "switch": "lab", "ip": format!("{net}.{host}/24"), "user": "lab", "force": force, "mtu": 1280 });
        if vm == "lnx-docker1" {
            a["network"] = json!(true);
            a["port_forwards"] = json!(["tcp::9443-:9443", "tcp::81-:81", "tcp::80-:80"]);
        }
        let (t, err) = m.tool("vm_install_linux", a);
        assert!(!err, "{t}");
        // one at a time, so each start sees the host's free memory after the last
        until(&format!("{vm} started"), 600, || {
            let s: Value = serde_json::from_str(&m.tool("vm_install_status", json!({ "name": vm })).0).unwrap();
            println!("{vm}: {s}");
            assert_ne!(s["phase"], "failed", "{s}");
            (s["phase"] != "installing").then_some(())
        });
    }
    for (vm, _) in vms {
        until(&format!("{vm} ready"), 900, || {
            let s: Value = serde_json::from_str(&m.tool("vm_install_status", json!({ "name": vm })).0).unwrap();
            println!("{vm}: {s}");
            assert!(s["phase"] != "failed" && s["phase"] != "stopped", "{s}");
            s["phase"].as_str().unwrap().starts_with("ready").then_some(())
        });
    }
    // the VMs install in parallel, each over its own MCP connection
    let apps = [("lnx-docker1", vec!["docker", "hello-world", "portainer-server", "nginx-proxy-manager", "watchtower", "git", "curl", "htop"]),
                ("lnx-docker2", vec!["docker", "hello-world", "portainer-agent", "watchtower"]),
                ("lnx-docker3", vec!["docker", "hello-world", "portainer-agent", "watchtower"])];
    let threads: Vec<_> = apps.into_iter().map(|(vm, list)| {
        let (home, run) = (home.clone(), run.clone());
        std::thread::spawn(move || {
            let mut m = Mcp::start_in(&home, &run);
            let (t, err) = m.tool("vm_linux_apps", json!({ "name": vm, "apps": list }));
            println!("{vm} apps: {t}");
            assert!(!err, "{vm}: {t}");
        })
    }).collect();
    for t in threads { t.join().unwrap(); }
    // a test service on docker2 for the proxy
    exec(&mut m, "lnx-docker2", "docker inspect whoami >/dev/null 2>&1 || docker run -d --name whoami --restart unless-stopped -p 8080:80 traefik/whoami");

    // Portainer: admin (Portainer shuts down if not initialized within minutes of its start), then environments
    let pj = |p: &str| json!({ "Username": "admin", "Password": p }).to_string();
    // recent Portainer releases want the setup token from their log for the first admin
    let st = format!("X-Setup-Token: {}", exec(&mut m, "lnx-docker1", "docker logs portainer 2>&1 | sed -n 's/^setup_token=//p' | tail -1").trim());
    let (code, b) = until("Portainer answers", 300, || { let r = curl(&["-X", "POST", "-H", &st, "https://127.0.0.1:9443/api/users/admin/init"], Some(&pj(&password))); (r.0 != 0).then_some(r) });
    println!("portainer admin init: {code} {b}");
    let (code, b) = curl(&["-X", "POST", "https://127.0.0.1:9443/api/auth"], Some(&pj(&password)));
    assert_eq!(code, 200, "Portainer auth: {b}");
    let jwt = serde_json::from_str::<Value>(&b).unwrap()["jwt"].as_str().unwrap().to_string();
    let bearer = format!("Authorization: Bearer {jwt}");
    let have = curl(&["-H", &bearer, "https://127.0.0.1:9443/api/endpoints"], None).1;
    for (vm, host) in vms {
        if have.contains(&format!("\"Name\":\"{vm}\"")) { continue; }
        let mut f = vec!["-H".to_string(), bearer.clone(), "-F".into(), format!("Name={vm}")];
        if vm == "lnx-docker1" {
            f.extend(["-F".into(), "EndpointCreationType=1".into()]);
        } else {
            for kv in ["EndpointCreationType=2".to_string(), format!("URL=tcp://{net}.{host}:9001"), "TLS=true".into(), "TLSSkipVerify=true".into(), "TLSSkipClientVerify=true".into()] { f.extend(["-F".into(), kv]); }
        }
        f.push("https://127.0.0.1:9443/api/endpoints".into());
        let (code, b) = curl(&f.iter().map(String::as_str).collect::<Vec<_>>(), None);
        assert_eq!(code, 200, "adding {vm} to Portainer: {b}");
    }
    let (_, b) = curl(&["-H", &bearer, "https://127.0.0.1:9443/api/endpoints"], None);
    let envs: Vec<String> = serde_json::from_str::<Value>(&b).unwrap().as_array().unwrap().iter().map(|e| format!("{} ({}, status {})", e["Name"].as_str().unwrap(), e["URL"].as_str().unwrap(), e["Status"])).collect();
    println!("PROOF Portainer environments: {envs:?}");
    assert_eq!(envs.len(), 3, "{envs:?}");

    // Nginx Proxy Manager: its admin UI, a token (default login, then the lab password), a proxy host to docker2
    let (code, _) = until("NPM admin UI", 300, || { let r = curl(&["http://127.0.0.1:81/"], None); (r.0 == 200).then_some(r) });
    println!("PROOF NPM admin UI http://127.0.0.1:81/ -> HTTP {code}");
    let tok = |secret: &str| { let (c, b) = curl(&["-X", "POST", "http://127.0.0.1:81/api/tokens"], Some(&json!({ "identity": "admin@example.com", "secret": secret }).to_string())); (c == 200).then(|| serde_json::from_str::<Value>(&b).unwrap()["token"].as_str().unwrap().to_string()) };
    // recent NPM releases start with a setup wizard: POST /api/users creates the first admin while no user exists
    // (not INITIAL_ADMIN_PASSWORD, which NPM writes to its log); older ones have admin@example.com / changeme
    until("NPM API", 300, || (curl(&["http://127.0.0.1:81/api/"], None).0 == 200).then_some(()));
    let (c, b) = curl(&["-X", "POST", "http://127.0.0.1:81/api/users"], Some(&json!({ "name": "Administrator", "nickname": "Admin", "email": "admin@example.com",
        "roles": ["admin"], "is_disabled": false, "auth": { "type": "password", "secret": password } }).to_string()));
    println!("NPM first admin: {c} {}", b.chars().take(120).collect::<String>());
    let token = tok(&password).or_else(|| tok("changeme")).expect("NPM login refused with the lab and the default password");
    let bearer = format!("Authorization: Bearer {token}");
    if tok(&password).is_none() {
        let (c, b) = curl(&["-X", "PUT", "-H", &bearer, "http://127.0.0.1:81/api/users/1/auth"], Some(&json!({ "type": "password", "current": "changeme", "secret": password }).to_string()));
        println!("NPM admin password set: {c} {b}");
    }
    let hosts = curl(&["-H", &bearer, "http://127.0.0.1:81/api/nginx/proxy-hosts"], None).1;
    if !hosts.contains("whoami.lab") {
        let (c, b) = curl(&["-X", "POST", "-H", &bearer, "http://127.0.0.1:81/api/nginx/proxy-hosts"],
            Some(&json!({ "domain_names": ["whoami.lab"], "forward_scheme": "http", "forward_host": format!("{net}.12"), "forward_port": 8080,
                "access_list_id": 0, "certificate_id": 0, "meta": {}, "advanced_config": "", "locations": [], "block_exploits": false, "caching_enabled": false, "allow_websocket_upgrade": false, "http2_support": false, "hsts_enabled": false, "hsts_subdomains": false, "ssl_forced": false }).to_string()));
        assert!(c == 200 || c == 201, "NPM proxy host: {c} {b}");
    }
    let b = until("the proxy reaches docker2", 120, || { let (c, b) = curl(&["-H", "Host: whoami.lab", "http://127.0.0.1:80/"], None); (c == 200 && b.contains("Hostname")).then_some(b) });
    let whoami = exec(&mut m, "lnx-docker2", "docker inspect -f '{{.Config.Hostname}}' whoami");
    println!("PROOF http://127.0.0.1:80/ Host: whoami.lab ->\n{b}");
    assert!(b.contains(&format!("Hostname: {}", whoami.trim())), "answered by docker2's whoami ({whoami})");

    for (vm, list) in [("lnx-docker1", vec!["portainer", "nginx-proxy-manager", "watchtower"]), ("lnx-docker2", vec!["portainer_agent", "watchtower", "whoami"]), ("lnx-docker3", vec!["portainer_agent", "watchtower"])] {
        let ps = exec(&mut m, vm, "docker ps --format '{{.Names}}\t{{.Image}}\t{{.Status}}'");
        println!("PROOF {vm} docker ps:\n{ps}");
        for c in list { assert!(ps.lines().any(|l| l.contains(c) && l.contains("Up")), "{vm}: {c} not running"); }
    }
    if keep { std::mem::forget(m); }
}

/// A daemon restart (upgrade) keeps VMs running: the new daemon adopts the OpenVMM process, its agent and console.
#[test]
fn vm_survives_daemon_restart() {
    let agent = agent_path();
    if !Path::new(PKG).join("vmlinux").exists() || !agent.exists() { eprintln!("skipped: test kernel or agent not built"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-adopt-{}", std::process::id()));
    let guard = DaemonGuard::new(home.clone());
    let mut m = Mcp::start(&home);
    let (t, err) = m.tool("vm_create", json!({ "name": "keep", "memory_mb": 512, "kernel": format!(r"{PKG}\vmlinux"), "initrd": format!(r"{PKG}\initrd"), "agent": true }));
    assert!(!err, "{t}");
    let (t, err) = m.tool("vm_start", json!({ "name": "keep", "force": true }));
    assert!(!err, "{t}");
    let (t, err) = m.tool("vm_exec", json!({ "name": "keep", "command": "echo before" }));
    assert!(!err && t.contains("before"), "{t}");
    let pid = |m: &mut Mcp| serde_json::from_str::<Value>(&m.tool("vm_list", json!({})).0).unwrap()[0]["vm"]["pid"].as_u64();
    let before = pid(&mut m).expect("running VM has a pid");

    // kill the daemon outright, as an upgrade or crash does; the next client starts a new one
    drop(m);
    let ep: Value = serde_json::from_str(&std::fs::read_to_string(home.join("run").join("daemon.json")).unwrap()).unwrap();
    Command::new("taskkill").args(["/PID", &ep["pid"].to_string(), "/F"]).output().unwrap();
    std::thread::sleep(Duration::from_secs(3));
    let mut m = Mcp::start(&home);
    let l: Value = serde_json::from_str(&m.tool("vm_list", json!({})).0).unwrap();
    assert_eq!((l[0]["running"].as_bool(), l[0]["vm"]["pid"].as_u64()), (Some(true), Some(before)), "{l}");
    let (t, err) = m.tool("vm_exec", json!({ "name": "keep", "command": "echo after" }));
    assert!(!err && t.contains("after"), "agent after restart: {t}");
    assert!(!m.tool("vm_pause", json!({ "name": "keep" })).1, "console after restart");
    let (t, err) = m.tool("vm_exec", json!({ "name": "keep", "command": "echo frozen", "timeout_s": 3 }));
    assert!(err && t.contains("timeout"), "a paused guest must not answer: {t}");
    assert!(!m.tool("vm_resume", json!({ "name": "keep" })).1);
    let (t, err) = m.tool("vm_exec", json!({ "name": "keep", "command": "echo resumed" }));
    assert!(!err && t.contains("resumed"), "{t}\n{}", std::fs::read_to_string(home.join("vms").join("keep").join("openvmm.log")).unwrap_or_default().lines().filter(|l| !l.contains("msr") && !l.contains("device io")).collect::<Vec<_>>().join("\n"));

    // a pause outlives the daemon: the next one reports it and can resume it
    let kill = |m: Mcp| {
        drop(m);
        let ep: Value = serde_json::from_str(&std::fs::read_to_string(home.join("run").join("daemon.json")).unwrap()).unwrap();
        Command::new("taskkill").args(["/PID", &ep["pid"].to_string(), "/F"]).output().unwrap();
        std::thread::sleep(Duration::from_secs(3));
        Mcp::start(&home)
    };
    let is_paused = |m: &mut Mcp| serde_json::from_str::<Value>(&m.tool("vm_list", json!({})).0).unwrap()[0]["paused"].as_bool();
    assert!(!m.tool("vm_pause", json!({ "name": "keep" })).1);
    let mut m = kill(m);
    assert_eq!(is_paused(&mut m), Some(true), "pause known after a restart");
    let (t, err) = m.tool("vm_resume", json!({ "name": "keep" }));
    assert!(!err, "{t}");
    assert!(m.tool("vm_exec", json!({ "name": "keep", "command": "echo again" })).0.contains("again"));

    // a live checkpoint cut off by the daemon's end: the next daemon resumes the VM and deletes the unfinished copy
    let dir = home.join("vms").join("keep");
    let partial = dir.join("checkpoints").join("cut.disk");
    std::fs::create_dir_all(partial.parent().unwrap()).unwrap();
    std::fs::write(&partial, b"half").unwrap();
    assert!(!m.tool("vm_pause", json!({ "name": "keep" })).1);
    std::fs::write(dir.join("checkpointing"), partial.display().to_string()).unwrap();
    let mut m = kill(m);
    assert_eq!(is_paused(&mut m), Some(false), "resumed after an unfinished checkpoint");
    assert!(!partial.exists() && !dir.join("checkpointing").exists());
    let (t, err) = m.tool("vm_exec", json!({ "name": "keep", "command": "echo running" }));
    assert!(!err && t.contains("running"), "{t}");
    // a marker naming a file outside the VM's checkpoints is never followed: the VM is resumed, the file kept
    let outside = home.join("not-a-checkpoint.txt");
    std::fs::write(&outside, b"keep me").unwrap();
    assert!(!m.tool("vm_pause", json!({ "name": "keep" })).1);
    std::fs::write(dir.join("checkpointing"), outside.display().to_string()).unwrap();
    let mut m = kill(m);
    assert_eq!(is_paused(&mut m), Some(false));
    assert!(outside.exists(), "a file outside the checkpoints folder survives");
    assert!(!m.tool("vm_stop", json!({ "name": "keep" })).1);
    assert!(!dir.join("checkpointing").exists());
    drop(guard);
}

/// vm_install_linux from an installer ISO: Alpine (the smallest) unattended over VNC, reboot from the disk, agent.
/// RHYPER_TEST_ALPINE_ISO, else D:\ISO\alpine-virt-*.iso. Needs internet (Alpine's mirror); about 10-30 minutes.
#[test]
fn linux_iso_install_alpine() {
    let iso = std::env::var_os("RHYPER_TEST_ALPINE_ISO").map(std::path::PathBuf::from).or_else(|| {
        std::fs::read_dir(r"D:\ISO").ok()?.flatten().map(|e| e.path()).find(|p| { let n = p.file_name().unwrap().to_string_lossy().to_lowercase(); n.starts_with("alpine-virt-") && n.ends_with(".iso") })
    });
    let Some(iso) = iso.filter(|p| p.is_file()) else { eprintln!("skipped: no Alpine ISO"); return; };
    if !agent_path().exists() { eprintln!("skipped: agent not built"); return; }
    let home = std::env::temp_dir().join(format!("rhyperd-isoinst-{}", std::process::id()));
    let _guard = DaemonGuard::new(home.clone());
    let mut m = Mcp::start(&home);
    let (t, err) = m.tool("vm_install_linux", json!({ "name": "alp", "iso": iso, "password": "Iso-test-pw1", "memory_mb": 1024, "force": true }));
    assert!(!err, "{t}");
    let end = Instant::now() + Duration::from_secs(3600);
    let st = loop {
        let (t, _) = m.tool("vm_install_status", json!({ "name": "alp" }));
        let v: Value = serde_json::from_str(&t).unwrap_or_else(|_| panic!("{t}"));
        if v["phase"] != "installing" || Instant::now() > end { break v; }
        std::thread::sleep(Duration::from_secs(20));
    };
    assert_eq!(st["phase"], "ready", "{st}\n{}", m.tool("vm_serial", json!({ "name": "alp", "lines": 40 })).0);
    let cfg = std::fs::read_to_string(home.join("vms").join("alp").join("vm.json")).unwrap();
    assert!(!cfg.contains("Iso-test-pw1") && !cfg.contains("seed.iso") && !cfg.contains(".iso\""), "password not stored, media detached: {cfg}");
    let (t, err) = m.tool("vm_exec", json!({ "name": "alp", "command": "cat /etc/alpine-release; rc-service rhyper-agent status; cat /etc/apk/repositories" }));
    assert!(!err && t.contains("started"), "{t}");
    let out = serde_json::from_str::<Value>(&t).unwrap()["stdout"].as_str().unwrap_or("").to_string();
    let repo = |end: &str| out.lines().any(|l| l.starts_with("http://dl-cdn.alpinelinux.org/alpine/v") && l.ends_with(end));
    assert!(repo("/main") && repo("/community"), "main and community repositories enabled: {out}");
    assert!(!m.tool("vm_stop", json!({ "name": "alp" })).1);
}

/// A free TCP port on this host.
fn free_port() -> u16 { std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port() }

/// One vm_database call; panics with the output unless it succeeds. Returns the result JSON.
fn db(m: &mut Mcp, vm: &str, engine: &str, action: &str, extra: Value) -> Value {
    let mut a = json!({ "name": vm, "engine": engine, "action": action });
    a.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    let (t, err) = m.tool("vm_database", a);
    assert!(!err, "{vm} {engine} {action}: {t}");
    serde_json::from_str(&t).unwrap_or_else(|_| json!({ "output": t }))
}

/// An official client image on this host's Docker; returns its stdout.
fn docker(args: &[&str]) -> String {
    let o = Command::new("docker").args(["run", "--rm"]).args(args).output().expect("docker");
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

/// Databases in VMs, over MCP only, in a temp store: PostgreSQL, MariaDB, Redis and SQL Server Developer installed in
/// one Ubuntu 24.04 VM and reached from this host through port forwards with Docker's official clients; management
/// actions on PostgreSQL and SQL Server; imports (a PostgreSQL .sql into an existing server, a MariaDB .sql.gz, a SQL
/// Server .bak into a new SQL Server in a second VM); and PostgreSQL and MariaDB installed by hand (apt, through
/// vm_exec) detected and managed with no password. Long (about 30 minutes), needs Docker and the cloud image, so it runs
/// only when asked: `cargo test --test mcp_e2e databases -- --ignored --nocapture`.
/// RHYPER_LAB_IMAGE: the cloud image (default %TEMP%\rhyper-linux-guest\noble.img; skipped without it).
#[test]
#[ignore]
fn databases() {
    let img = std::env::var("RHYPER_LAB_IMAGE").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir().join(r"rhyper-linux-guest\noble.img"));
    if !img.exists() { eprintln!("skipped: no cloud image at {}", img.display()); return; }
    if !agent_path().exists() { eprintln!("skipped: agent not built"); return; }
    if !Command::new("docker").arg("version").output().is_ok_and(|o| o.status.success()) { eprintln!("skipped: no Docker for the clients"); return; }
    let tmp = std::env::temp_dir().join(format!("rhyperd-db-{}", std::process::id()));
    let _guard = DaemonGuard::new(tmp.clone());
    std::fs::create_dir_all(tmp.join("run")).unwrap();
    std::fs::write(tmp.join("run").join("host_settings.json"), r#"{"reserve_mb":0}"#).unwrap();
    let mut m = Mcp::start(&tmp);
    let ports: Vec<(&str, u16, u16)> = [("postgresql", 5432), ("mariadb", 3306), ("redis", 6379), ("mssql", 1433)].into_iter().map(|(e, p)| (e, p, free_port())).collect();
    let fw: Vec<String> = ports.iter().map(|(_, g, h)| format!("tcp::{h}-:{g}")).collect();
    let mssql_port = free_port();
    for (vm, fw) in [("db1", fw.clone()), ("db2", vec![format!("tcp::{mssql_port}-:1433")])] {
        let (t, err) = m.tool("vm_install_linux", json!({ "name": vm, "image": img, "memory_mb": 4096, "cpus": 2, "disk_gb": 30, "password": "Vm-pass-1234", "network": true, "port_forwards": fw, "force": true }));
        assert!(!err, "{t}");
    }
    for vm in ["db1", "db2"] {
        until(&format!("{vm} ready"), 1200, || {
            let s: Value = serde_json::from_str(&m.tool("vm_install_status", json!({ "name": vm })).0).unwrap();
            assert!(s["phase"] != "failed" && s["phase"] != "stopped", "{s}");
            s["phase"].as_str().unwrap().starts_with("ready").then_some(())
        });
    }

    // refused before anything reaches the guest
    let (t, err) = m.tool("vm_database", json!({ "name": "db1", "engine": "mssql", "action": "install", "password": "Ms-Pass-12345" }));
    assert!(err && t.contains("accept_eula"), "{t}");
    let (t, err) = m.tool("vm_database", json!({ "name": "db1", "engine": "postgresql", "action": "install", "password": "weak" }));
    assert!(err && t.contains("8-128"), "{t}");

    // install all four in db1; the password never comes back
    let pw = "Db-Pass-12345";
    for (engine, _, host) in &ports {
        let mut a = json!({ "password": pw, "timeout_s": 3600 });
        if *engine == "mssql" { a["accept_eula"] = json!(true); }
        if *engine != "redis" { a["database"] = json!("appdb"); }
        let r = db(&mut m, "db1", engine, "install", a);
        println!("PROOF {engine} install: access {} | {}", r["access"], r["output"].as_str().unwrap_or("").lines().filter(|l| l.starts_with("health")).collect::<Vec<_>>().join(" "));
        assert!(!r.to_string().contains(pw), "{engine}: the password is masked");
        assert_eq!(r["host_forward"], format!("tcp::{host}-:{}", ports.iter().find(|p| p.0 == *engine).unwrap().1));
    }
    // idempotent: a second install finds it in place
    assert!(db(&mut m, "db1", "postgresql", "install", json!({ "password": pw }))["output"].as_str().unwrap().contains("already installed"));

    // from this host, through the port forwards, with the official clients
    let hp = |e: &str| ports.iter().find(|p| p.0 == e).unwrap().2.to_string();
    let pg = docker(&["-e", &format!("PGPASSWORD={pw}"), "postgres:17", "psql", "-h", "host.docker.internal", "-p", &hp("postgresql"), "-U", "rhyper_admin", "-d", "appdb", "-tAc", "SELECT 1"]);
    let my = docker(&["-e", &format!("MYSQL_PWD={pw}"), "mariadb:11", "mariadb", "--skip-ssl", "-h", "host.docker.internal", "-P", &hp("mariadb"), "-u", "rhyper_admin", "-N", "-e", "SELECT 1"]);
    let rd = docker(&["redis:8", "redis-cli", "-h", "host.docker.internal", "-p", &hp("redis"), "--user", "default", "-a", pw, "--no-auth-warning", "PING"]);
    let ms = docker(&["mcr.microsoft.com/mssql-tools", "/opt/mssql-tools/bin/sqlcmd", "-S", &format!("host.docker.internal,{}", hp("mssql")), "-U", "sa", "-P", pw, "-h", "-1", "-Q", "SET NOCOUNT ON; SELECT 1"]);
    println!("PROOF host clients: postgres {:?} mariadb {:?} redis {:?} sqlserver {:?}", pg.trim(), my.trim(), rd.trim(), ms.trim());
    assert!(pg.trim().ends_with('1') && my.trim().ends_with('1') && rd.contains("PONG") && ms.trim().ends_with('1'), "host connectivity");
    let noauth = docker(&["redis:8", "redis-cli", "-h", "host.docker.internal", "-p", &hp("redis"), "GET", "x"]);
    assert!(noauth.contains("NOAUTH"), "Redis refuses anonymous clients: {noauth}");

    // the list sees all four
    let l: Value = serde_json::from_str(&m.tool("vm_databases", json!({ "name": "db1", "rescan": true })).0).unwrap();
    println!("PROOF vm_databases db1: {l}");
    for e in ["postgresql", "mariadb", "redis", "mssql"] { assert!(l.as_array().unwrap().iter().any(|d| d["engine"] == e && d["healthy"] == true), "{e} listed"); }

    // management: PostgreSQL and SQL Server
    for (engine, user, upw) in [("postgresql", "clerk", "Shop-pw-1234"), ("mssql", "clerk", "Shop-Pw-98765")] {
        db(&mut m, "db1", engine, "create_user", json!({ "user": user, "password": upw }));
        db(&mut m, "db1", engine, "create_database", json!({ "database": "shop" }));
        db(&mut m, "db1", engine, "query", json!({ "database": "shop", "write": true, "sql": "CREATE TABLE items (id int, name varchar(20)); INSERT INTO items VALUES (1, 'a'), (2, 'b');" }));
        let (t, err) = m.tool("vm_database", json!({ "name": "db1", "engine": engine, "action": "query", "database": "shop", "sql": "INSERT INTO items VALUES (3, 'c')" }));
        let n = db(&mut m, "db1", engine, "query", json!({ "database": "shop", "sql": "SELECT COUNT(*) FROM items" }));
        assert!(n["output"].as_str().unwrap().lines().any(|l| l.trim() == "2"), "read-only query refused the insert ({err}: {t}): {n}");
        db(&mut m, "db1", engine, "grant", json!({ "database": "shop", "user": user, "privileges": "read" }));
        let us = db(&mut m, "db1", engine, "users", json!({}));
        assert!(us["users"].as_array().unwrap().iter().any(|u| u["name"] == user), "{us}");
        let ds = db(&mut m, "db1", engine, "databases", json!({}));
        assert!(ds["databases"].as_array().unwrap().iter().any(|d| d["name"] == "shop"), "{ds}");
        db(&mut m, "db1", engine, "set_password", json!({ "user": user, "password": format!("{upw}x") }));
        db(&mut m, "db1", engine, "revoke", json!({ "database": "shop", "user": user }));
        assert!(db(&mut m, "db1", engine, "service", json!({ "op": "restart" }))["output"].as_str().unwrap().contains("active"));
        until(&format!("{engine} back"), 120, || (!m.tool("vm_database", json!({ "name": "db1", "engine": engine, "action": "health" })).1).then_some(()));
        assert!(!db(&mut m, "db1", engine, "logs", json!({ "lines": 5 }))["output"].as_str().unwrap().is_empty());
        let f = if engine == "mssql" { "shop.bak" } else { "shop.dump" };
        db(&mut m, "db1", engine, "backup", json!({ "database": "shop", "file": f }));
        let bs = db(&mut m, "db1", engine, "backups", json!({}));
        assert!(bs["backups"].as_array().unwrap().iter().any(|b| b["file"] == f), "{bs}");
        let (t, err) = m.tool("vm_database", json!({ "name": "db1", "engine": engine, "action": "drop_database", "database": "shop" }));
        assert!(err && t.contains("confirm"), "{t}");
        db(&mut m, "db1", engine, "drop_user", json!({ "user": user, "confirm": true }));
        println!("PROOF {engine} management: users, databases, read-only query, grant/revoke, backup {f}, restart, logs");
    }

    // imports. PostgreSQL: a plain .sql made here, from the host, into the existing server
    let dir = tmp.join("files");
    std::fs::create_dir_all(&dir).unwrap();
    let sql = dir.join("crm.sql");
    std::fs::write(&sql, "CREATE TABLE customers (id int PRIMARY KEY, name text);\nINSERT INTO customers VALUES (1, 'Ada'), (2, 'Linus'), (3, 'Grace');\n").unwrap();
    let r = db(&mut m, "db1", "postgresql", "import", json!({ "database": "crm", "host_path": sql, "wait": true }));
    println!("PROOF postgresql .sql import: {} {}", r["format"], r["verify"]);
    assert_eq!(r["verify"][0], "1 tables, 3 rows");
    let (t, err) = m.tool("vm_database", json!({ "name": "db1", "engine": "postgresql", "action": "import", "database": "crm", "file": "crm.sql", "wait": true }));
    assert!(err && t.contains("replace"), "an existing database is not overwritten: {t}");
    db(&mut m, "db1", "postgresql", "import", json!({ "database": "crm", "file": "crm.sql", "replace": true, "confirm": true, "wait": true }));
    // MariaDB: the same rows as .sql.gz (gzipped here with .NET)
    let gz = dir.join("crm.sql.gz");
    std::fs::write(dir.join("my.sql"), "CREATE TABLE customers (id int PRIMARY KEY, name varchar(20));\nINSERT INTO customers VALUES (1, 'Ada'), (2, 'Linus'), (3, 'Grace'), (4, 'Ken');\n").unwrap();
    let ps = format!("$i = [IO.File]::OpenRead('{}'); $o = [IO.File]::Create('{}'); $z = New-Object IO.Compression.GZipStream($o, [IO.Compression.CompressionMode]::Compress); $i.CopyTo($z); $z.Close(); $i.Close()", dir.join("my.sql").display(), gz.display());
    assert!(Command::new("powershell").args(["-NoProfile", "-Command", &ps]).status().unwrap().success());
    let r = db(&mut m, "db1", "mariadb", "import", json!({ "database": "crm", "host_path": gz, "wait": true }));
    println!("PROOF mariadb .sql.gz import: {} {}", r["format"], r["verify"]);
    assert_eq!((r["format"].as_str(), r["verify"][0].as_str()), (Some("sql.gz"), Some("1 tables, 4 rows")));
    // Redis: an RDB snapshot (no database name); refused while keys exist, then replaced
    db(&mut m, "db1", "redis", "query", json!({ "write": true, "sql": "SET k1 v1\nSET k2 v2" }));
    db(&mut m, "db1", "redis", "backup", json!({ "file": "snap.rdb" }));
    let (t, err) = m.tool("vm_database", json!({ "name": "db1", "engine": "redis", "action": "import", "file": "snap.rdb", "wait": true }));
    assert!(err && t.contains("replace"), "an RDB over keys needs replace: {t}");
    let r = db(&mut m, "db1", "redis", "import", json!({ "file": "snap.rdb", "replace": true, "confirm": true, "wait": true }));
    println!("PROOF redis rdb import: {} {}", r["format"], r["verify"]);
    assert!(r["verify"].to_string().contains("DBSIZE"), "{r}");
    assert_eq!(db(&mut m, "db1", "redis", "query", json!({ "sql": "GET k2" }))["output"], "v2");
    // and an AOF (RESP commands): refused over db0's keys, replayed with replace
    let aof = dir.join("k3.aof");
    std::fs::write(&aof, "*3\r\n$3\r\nSET\r\n$2\r\nk3\r\n$2\r\nv3\r\n").unwrap();
    let (t, err) = m.tool("vm_database", json!({ "name": "db1", "engine": "redis", "action": "import", "database": "db0", "host_path": aof, "wait": true }));
    assert!(err && t.contains("replace"), "an AOF over keys needs replace: {t}");
    db(&mut m, "db1", "redis", "import", json!({ "database": "db0", "file": "k3.aof", "replace": true, "confirm": true, "wait": true }));
    assert_eq!(db(&mut m, "db1", "redis", "query", json!({ "sql": "GET k3" }))["output"], "v3");
    // SQL Server: a .bak of a database here, into a new SQL Server in db2 (installed first), with MOVE
    db(&mut m, "db1", "mssql", "create_database", json!({ "database": "parts" }));
    db(&mut m, "db1", "mssql", "query", json!({ "database": "parts", "write": true, "sql": "CREATE TABLE parts (id int, name nvarchar(20)); INSERT INTO parts VALUES (1, N'bolt'), (2, N'nut'), (3, N'gear'), (4, N'cog'), (5, N'pin');" }));
    db(&mut m, "db1", "mssql", "backup", json!({ "database": "parts", "file": "parts.bak" }));
    let bak = dir.join("parts.bak");
    db(&mut m, "db1", "mssql", "download", json!({ "file": "parts.bak", "host_path": bak }));
    db(&mut m, "db2", "mssql", "install", json!({ "password": pw, "accept_eula": true }));
    let r = db(&mut m, "db2", "mssql", "import", json!({ "database": "parts_copy", "host_path": bak, "wait": true }));
    println!("PROOF mssql .bak import into a new server: {} {}", r["format"], r["verify"]);
    assert_eq!((r["format"].as_str(), r["verify"][0].as_str()), (Some("bak"), Some("1 tables, 5 rows")));
    let ms2 = docker(&["mcr.microsoft.com/mssql-tools", "/opt/mssql-tools/bin/sqlcmd", "-S", &format!("host.docker.internal,{mssql_port}"), "-U", "sa", "-P", pw, "-h", "-1", "-d", "parts_copy", "-Q", "SET NOCOUNT ON; SELECT COUNT(*) FROM parts"]);
    assert_eq!(ms2.trim(), "5", "the import from the host: {ms2}");

    // installed by hand, not by rhyper: detected and managed with no password
    exec(&mut m, "db2", "export DEBIAN_FRONTEND=noninteractive; apt-get -q -o DPkg::Lock::Timeout=600 install -y postgresql mariadb-server >/dev/null && echo ok");
    let l: Value = serde_json::from_str(&m.tool("vm_databases", json!({ "name": "db2", "rescan": true })).0).unwrap();
    println!("PROOF vm_databases db2 (manual installs): {l}");
    for e in ["postgresql", "mariadb", "mssql"] { assert!(l.as_array().unwrap().iter().any(|d| d["engine"] == e), "{e} detected"); }
    for e in ["postgresql", "mariadb"] {
        let r = db(&mut m, "db2", e, "create_database", json!({ "database": "found" }));
        println!("PROOF {e} by hand: {}", r["access"]);
        assert!(r["access"][0].as_str().unwrap().starts_with("rhyper admin access:"));
        let ds = db(&mut m, "db2", e, "databases", json!({}));
        assert!(ds["databases"].as_array().unwrap().iter().any(|d| d["name"] == "found"), "{ds}");
    }
    // a server-to-server copy between the VMs on this host
    let r = db(&mut m, "db1", "mssql", "copy", json!({ "database": "parts", "target_vm": "db2", "target_database": "parts2", "wait": true }));
    println!("PROOF mssql copy db1 -> db2: {}", r["verify"]);
    assert_eq!(r["verify"][0], "1 tables, 5 rows");
}

/// vm_replicate to a second daemon over TLS: changed chunks only, the replica refuses vm_start, planned failover
/// starts it there with the source's last bytes and turns the source into a replica; unplanned failover on the node.
#[test]
fn replicate_and_fail_over() {
    if !Path::new(PKG).join("vmlinux").exists() || !agent_path().exists() { eprintln!("skipped: test kernel or agent not built"); return; }
    let local = std::env::temp_dir().join(format!("rhyperd-repl-src-{}", std::process::id()));
    let remote = std::env::temp_dir().join(format!("rhyperd-repl-dst-{}", std::process::id()));
    let (_g1, _g2) = (DaemonGuard::new(local.clone()), DaemonGuard::new(remote.clone()));
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let addr = format!("127.0.0.1:{port}");
    Command::new(env!("CARGO_BIN_EXE_rhyperd")).args(["serve", "--listen", &addr])
        .env("RHYPER_HOME", remote.join("vms")).env("RHYPER_RUNTIME", remote.join("run"))
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while std::net::TcpStream::connect(&addr).is_err() { assert!(Instant::now() < end, "node did not listen"); std::thread::sleep(Duration::from_millis(100)); }
    // the source listens too: the replica node replicates back to it after a failover
    let port2 = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let addr2 = format!("127.0.0.1:{port2}");
    Command::new(env!("CARGO_BIN_EXE_rhyperd")).args(["serve", "--listen", &addr2])
        .env("RHYPER_HOME", local.join("vms")).env("RHYPER_RUNTIME", local.join("run"))
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    while std::net::TcpStream::connect(&addr2).is_err() { assert!(Instant::now() < end + Duration::from_secs(10), "source did not listen"); std::thread::sleep(Duration::from_millis(100)); }
    let mut on_node = Mcp::start(&remote);
    let info: Value = serde_json::from_str(&on_node.tool("node_info", json!({})).0).unwrap();
    let mut m = Mcp::start(&local);
    let info2: Value = serde_json::from_str(&m.tool("node_info", json!({})).0).unwrap();
    assert!(!on_node.tool("node_add", json!({ "name": "src", "address": addr2, "fingerprint": info2["fingerprint"], "token": info2["token"] })).1);
    assert!(!m.tool("host_settings", json!({ "remote_roots": [PKG] })).1);
    assert!(!m.tool("node_add", json!({ "name": "n1", "address": addr, "fingerprint": info["fingerprint"], "token": info["token"] })).1);
    // the replica's kernel and initrd must be files the node lets remote nodes use
    assert!(!on_node.tool("host_settings", json!({ "remote_roots": [PKG] })).1);

    let d = local.join("disks");
    std::fs::create_dir_all(&d).unwrap();
    let mut img = b"REPLICA-ORIGINAL".to_vec();
    img.resize(16 << 20, 0);
    // ten more distinct data chunks: the first sync goes out in several batches
    for i in 1..=10 { img[i << 20..(i + 1) << 20].fill(i as u8); }
    let disk = |n: &str| { let p = d.join(format!("{n}.img")); std::fs::write(&p, &img).unwrap(); p.display().to_string() };
    let create = |m: &mut Mcp, n: &str| m.tool("vm_create", json!({ "name": n, "memory_mb": 512, "kernel": format!(r"{PKG}\vmlinux"), "initrd": format!(r"{PKG}\initrd"), "agent": true, "disk": disk(n) }));
    let (t, err) = create(&mut m, "rp");
    assert!(!err, "{t}");
    assert!(m.tool("vm_replicate", json!({ "name": "rp", "op": "enable", "target": "nope" })).1, "unknown node");
    let (t, err) = m.tool("vm_replicate", json!({ "name": "rp", "op": "enable", "target": "n1", "interval_min": 60 }));
    assert!(!err, "{t}");
    assert!(!m.tool("vm_start", json!({ "name": "rp", "force": true })).1);
    let (t, err) = m.tool("vm_replicate", json!({ "name": "rp", "op": "now" }));
    assert!(!err && t.contains("11 MB sent"), "first sync, a running VM (zeros are not sent): {t}");
    let (t, _) = m.tool("vm_exec", json!({ "name": "rp", "command": "for i in $(seq 50); do [ -b /dev/sda ] && break; sleep 0.2; done; printf REPLICA-CHANGED! > /dev/sda; sync; head -c 16 /dev/sda" }));
    assert!(t.contains("REPLICA-CHANGED!"), "{t}");
    let (t, err) = m.tool("vm_replicate", json!({ "name": "rp", "op": "now" }));
    assert!(!err && t.contains("1 MB sent"), "only the changed chunk: {t}");
    let (t, err) = m.tool("vm_replicate", json!({ "name": "rp", "op": "now" }));
    assert!(!err && t.contains("0 MB sent"), "nothing changed: {t}");
    let l: Value = serde_json::from_str(&on_node.tool("vm_list", json!({})).0).unwrap();
    assert_eq!(l[0]["replication"]["replica_of"].as_str().map(|_| l[0]["vm"]["name"].as_str()), Some(Some("rp")), "{l}");
    let (t, err) = on_node.tool("vm_start", json!({ "name": "rp" }));
    assert!(err && t.contains("replica"), "a replica never starts on its own: {t}");

    // planned failover: the source shuts down (pulled here: the test guest has no shutdown), last sync, start on n1
    assert!(!m.tool("vm_stop", json!({ "name": "rp" })).1);
    let (t, err) = m.tool("vm_failover", json!({ "name": "rp", "op": "planned" }));
    assert!(!err && t.contains("failed over"), "{t}");
    let (t, err) = on_node.tool("vm_exec", json!({ "name": "rp", "command": "for i in $(seq 50); do [ -b /dev/sda ] && break; sleep 0.2; done; head -c 16 /dev/sda" }));
    assert!(!err && t.contains("REPLICA-CHANGED!"), "the replica runs on the source's last bytes, agent key included: {t}");
    let (t, err) = m.tool("vm_start", json!({ "name": "rp" }));
    assert!(err && t.contains("replica"), "the old source is a replica now: {t}");
    // replicated back, then a planned failover home: the old source runs again with the bytes written on n1
    let (t, _) = on_node.tool("vm_exec", json!({ "name": "rp", "command": "printf REPLICA-ON-NODE! > /dev/sda; sync; head -c 16 /dev/sda" }));
    assert!(t.contains("REPLICA-ON-NODE!"), "{t}");
    let (t, err) = on_node.tool("vm_replicate", json!({ "name": "rp", "op": "enable", "target": "src" }));
    assert!(!err, "{t}");
    let (t, err) = on_node.tool("vm_replicate", json!({ "name": "rp", "op": "now" }));
    assert!(!err && t.contains("MB sent"), "reverse sync: {t}");
    assert!(!on_node.tool("vm_stop", json!({ "name": "rp" })).1);
    let (t, err) = on_node.tool("vm_failover", json!({ "name": "rp", "op": "planned" }));
    assert!(!err && t.contains("failed over"), "{t}");
    let (t, err) = m.tool("vm_exec", json!({ "name": "rp", "command": "for i in $(seq 50); do [ -b /dev/sda ] && break; sleep 0.2; done; head -c 16 /dev/sda" }));
    assert!(!err && t.contains("REPLICA-ON-NODE!"), "back home with the node's last bytes: {t}");
    assert!(!m.tool("vm_stop", json!({ "name": "rp" })).1);

    // unplanned failover on the node: the last copy that arrived starts
    assert!(!create(&mut m, "ru").1);
    assert!(!m.tool("vm_replicate", json!({ "name": "ru", "op": "enable", "target": "n1" })).1);
    assert!(!m.tool("vm_replicate", json!({ "name": "ru", "op": "now" })).1);
    let (t, err) = on_node.tool("vm_failover", json!({ "name": "ru", "op": "unplanned" }));
    assert!(!err && t.contains("started"), "{t}");
    let (t, _) = on_node.tool("vm_exec", json!({ "name": "ru", "command": "for i in $(seq 50); do [ -b /dev/sda ] && break; sleep 0.2; done; head -c 16 /dev/sda" }));
    assert!(t.contains("REPLICA-ORIGINAL"), "{t}");
    // a node VM that is not a replica is never written over
    let (t, err) = m.tool("vm_replicate", json!({ "name": "ru", "op": "now" }));
    assert!(err && t.contains("not a replica"), "{t}");
    // replica_receive rejects unsafe paths before writing anything
    let (t, err) = m.tool("replica_receive", json!({ "name": "bad", "op": "commit", "config": { "name": "bad", "cpus": 1, "memory_mb": 256, "disk": r"C:\Windows\System32\x.img" }, "crash_dump_path": r"..\evil" }));
    assert!(err, "replica_receive must reject unsafe paths: {t}");
    assert!(!on_node.tool("vm_stop", json!({ "name": "ru" })).1);
}

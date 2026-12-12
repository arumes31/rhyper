//! rhyper guest agent: runs inside a VM, executes commands signed with the VM's host key.
//! Transport: a serial port (default /dev/ttyS1 on Linux, COM2 on Windows), one JSON object per line.
//! `tcp:HOST:PORT` instead of a port connects out over TCP (for tests on the host).
//! Request:  {"msg": "<json text>", "sig": "<hex ed25519 signature of msg>"}
//!   msg:    {"n": <counter, strictly increasing>, "op": "ping" | "exec" | "info", "sh": "<command>",
//!            "shell": "cmd" (Windows only, optional; default PowerShell)}
//! Response: {"n": <counter>, "ok": bool, "code": <exit code>, "out": "...", "err": "..."}
//! `info` (Windows only) returns guest details as JSON text in `out`.

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};

#[derive(Deserialize)]
struct Envelope {
    msg: String,
    sig: String,
}

#[derive(Deserialize, Debug)]
struct Msg {
    n: u64,
    op: String,
    #[serde(default)]
    sh: String,
    #[serde(default)]
    #[cfg_attr(unix, allow(dead_code))] // Windows only
    shell: String,
}

#[cfg(windows)]
mod windows;

fn hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// Verifies and decodes one request line. `last` is the highest counter accepted so far.
fn check(line: &str, key: &VerifyingKey, last: u64) -> Result<Msg, String> {
    let env: Envelope = serde_json::from_str(line).map_err(|e| format!("bad request: {e}"))?;
    let sig = hex(&env.sig).and_then(|b| <[u8; 64]>::try_from(b).ok()).ok_or("bad signature encoding")?;
    key.verify(env.msg.as_bytes(), &Signature::from_bytes(&sig)).map_err(|_| "signature rejected".to_string())?;
    let msg: Msg = serde_json::from_str(&env.msg).map_err(|e| format!("bad message: {e}"))?;
    if msg.n <= last {
        return Err("replayed or stale counter".into());
    }
    Ok(msg)
}

/// The counter a refused request claims (unverified; only so the host can match the refusal). 0 if unreadable.
fn claimed_n(line: &str) -> u64 {
    serde_json::from_str::<Envelope>(line).ok()
        .and_then(|e| serde_json::from_str::<Value>(&e.msg).ok())
        .and_then(|m| m["n"].as_u64())
        .unwrap_or(0)
}

#[cfg(unix)]
fn command(msg: &Msg) -> std::process::Command {
    let mut c = std::process::Command::new("/bin/sh");
    c.args(["-c", &msg.sh]);
    c
}
#[cfg(windows)]
use windows::command;

fn output(n: u64, c: std::io::Result<std::process::Output>) -> Value {
    match c {
        Ok(o) => json!({
            "n": n, "ok": true, "code": o.status.code().unwrap_or(-1),
            "out": String::from_utf8_lossy(&o.stdout), "err": String::from_utf8_lossy(&o.stderr),
        }),
        Err(e) => json!({ "n": n, "ok": false, "code": -1, "out": "", "err": e.to_string() }),
    }
}

fn run(msg: &Msg) -> Value {
    match msg.op.as_str() {
        "ping" => json!({ "n": msg.n, "ok": true, "code": 0, "out": format!("rhyper-agent {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS), "err": "" }),
        "exec" => output(msg.n, command(msg).output()),
        #[cfg(windows)]
        "info" => output(msg.n, windows::info().output()),
        op => json!({ "n": msg.n, "ok": false, "code": -1, "out": "", "err": format!("unknown op {op}") }),
    }
}

/// Answers requests until the port closes.
fn serve(input: impl BufRead, mut out: impl Write, key: &VerifyingKey) {
    let mut last = 0u64;
    for line in input.lines().map_while(Result::ok) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let reply = match check(line, key, last) {
            Ok(msg) => {
                last = msg.n;
                run(&msg)
            }
            Err(e) => {
                log(&format!("refused request: {e}"));
                json!({ "n": claimed_n(line), "ok": false, "code": -1, "out": "", "err": e })
            }
        };
        let _ = writeln!(out, "{reply}");
        let _ = out.flush();
    }
}

fn load_key(path: &str) -> Result<VerifyingKey, String> {
    std::fs::read(path)
        .ok()
        .and_then(|b| <[u8; 32]>::try_from(b).ok())
        .and_then(|b| VerifyingKey::from_bytes(&b).ok())
        .ok_or_else(|| format!("no valid host key at {path}"))
}

/// Opens the port (retrying until it exists) and serves it; returns when it closes.
fn agent(dev: &str, key: &VerifyingKey) {
    if let Some(addr) = dev.strip_prefix("tcp:") {
        let s = std::net::TcpStream::connect(addr).unwrap_or_else(|e| {
            log(&format!("{addr}: {e}"));
            std::process::exit(1)
        });
        let out = s.try_clone().expect("clone socket");
        return serve(BufReader::new(s), out, key);
    }
    // the device appears once /dev is mounted by the distro's init
    let port = loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(dev) {
            Ok(f) => break f,
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
        }
    };
    make_raw(&port);
    log(&format!("{} listening on {dev}", env!("CARGO_PKG_VERSION")));
    let out = port.try_clone().expect("clone serial handle");
    #[cfg(windows)]
    let port = windows::Waiting(port);
    serve(BufReader::new(port), out, key);
}

/// Raw mode: no echo, no CR/LF translation, so the line protocol passes through unchanged.
#[cfg(unix)]
fn make_raw(f: &std::fs::File) {
    use std::os::unix::io::AsRawFd;
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(f.as_raw_fd(), &mut t) == 0 {
            libc::cfmakeraw(&mut t);
            libc::cfsetispeed(&mut t, libc::B115200);
            libc::cfsetospeed(&mut t, libc::B115200);
            libc::tcsetattr(f.as_raw_fd(), libc::TCSANOW, &t);
        }
    }
}

#[cfg(windows)]
use windows::{log, make_raw};

/// Status goes to the kernel log, which the host sees on the VM's serial console.
#[cfg(unix)]
fn log(msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open("/dev/kmsg") {
        let _ = f.write_all(format!("rhyper-agent: {msg}\n").as_bytes()); // one write = one kernel log record
    }
}

#[cfg(unix)]
const DEFAULTS: (&str, &str) = ("/dev/ttyS1", "/rhyper/host.pub");
#[cfg(windows)]
const DEFAULTS: (&str, &str) = (windows::PORT, windows::KEY);

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    if args.first().is_some_and(|a| a == "service") {
        return windows::service();
    }
    args.resize(2, String::new());
    let dev = if args[0].is_empty() { DEFAULTS.0 } else { &args[0] };
    let key_path = if args[1].is_empty() { DEFAULTS.1 } else { &args[1] };
    let key = load_key(key_path).unwrap_or_else(|e| {
        eprintln!("rhyper-agent: {e}");
        std::process::exit(1)
    });
    agent(dev, &key);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn signed(k: &SigningKey, msg: &str) -> String {
        let sig: String = k.sign(msg.as_bytes()).to_bytes().iter().map(|b| format!("{b:02x}")).collect();
        json!({ "msg": msg, "sig": sig }).to_string()
    }

    #[test]
    fn accepts_only_signed_fresh_messages() {
        let host = SigningKey::from_bytes(&[7; 32]);
        let other = SigningKey::from_bytes(&[9; 32]);
        let pubkey = host.verifying_key();
        let m = r#"{"n":5,"op":"exec","sh":"echo hi"}"#;

        let ok = check(&signed(&host, m), &pubkey, 4).unwrap();
        assert_eq!((ok.n, ok.op.as_str(), ok.sh.as_str()), (5, "exec", "echo hi"));
        assert!(check(&signed(&host, m), &pubkey, 5).unwrap_err().contains("replayed"));
        assert!(check(&signed(&other, m), &pubkey, 0).unwrap_err().contains("rejected"));
        // tampering with the signed text breaks the signature
        let tampered = signed(&host, m).replace("echo hi", "rm -rf /");
        assert!(check(&tampered, &pubkey, 0).unwrap_err().contains("rejected"));
        assert!(check("not json", &pubkey, 0).is_err());
        assert_eq!((claimed_n(&signed(&other, m)), claimed_n("8\"}")), (5, 0));
    }

    #[test]
    fn serve_answers_signed_requests_and_refuses_replays() {
        let host = SigningKey::from_bytes(&[7; 32]);
        let input = [signed(&host, r#"{"n":3,"op":"ping"}"#), signed(&host, r#"{"n":3,"op":"ping"}"#), signed(&host, r#"{"n":4,"op":"bogus"}"#)].join("\n");
        let mut out = Vec::new();
        serve(input.as_bytes(), &mut out, &host.verifying_key());
        let r: Vec<Value> = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(r.len(), 3);
        assert!(r[0]["ok"] == true && r[0]["out"].as_str().unwrap().starts_with("rhyper-agent ") && r[0]["n"] == 3);
        assert!(r[1]["ok"] == false && r[1]["err"].as_str().unwrap().contains("replayed"));
        assert!(r[2]["ok"] == false && r[2]["err"].as_str().unwrap().contains("unknown op"));
    }

    #[test]
    fn install_files_match_the_agent() {
        let (ps, sh, unit) = (include_str!("../install/install.ps1"), include_str!("../install/install.sh"), include_str!("../install/rhyper-agent.service"));
        #[cfg(windows)]
        assert!(ps.contains(&format!("-Name {} -DisplayName '{}'", windows::SERVICE_NAME, windows::DISPLAY_NAME)) && ps.contains(windows::KEY.rsplit('\\').next().unwrap()));
        assert!(ps.contains("-StartupType Automatic") && ps.contains("'\"{0}\" service'") && !ps.contains("-Credential"), "LocalSystem, automatic, service mode");
        assert!(sh.starts_with("#!/bin/sh") && sh.contains("set -e") && sh.contains("systemctl enable --now rhyper-agent.service"));
        assert!(unit.contains("ExecStart=/usr/local/bin/rhyper-agent /dev/ttyS1 /etc/rhyper/agent.pub") && unit.contains("WantedBy=multi-user.target"));
        for f in [ps, sh] { assert!(f.contains("agent.pub") && !f.to_lowercase().contains("private")); }
    }

    #[cfg(unix)]
    #[test]
    fn exec_reports_output_and_exit_code() {
        let r = run(&Msg { n: 1, op: "exec".into(), sh: "echo out; echo err >&2; exit 3".into(), shell: String::new() });
        assert_eq!((r["out"].as_str(), r["err"].as_str(), r["code"].as_i64()), (Some("out\n"), Some("err\n"), Some(3)));
    }
}

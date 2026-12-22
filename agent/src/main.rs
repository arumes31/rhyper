//! rhyper guest agent: runs inside a VM, executes commands signed with the VM's host key.
//! Transport: a serial port (default /dev/ttyS1 on Linux, COM2 on Windows), one JSON object per line.
//! `tcp:HOST:PORT` instead of a port connects out over TCP (for tests on the host).
//! Request:  {"msg": "<json text>", "sig": "<hex ed25519 signature of msg>"}
//!   msg:    {"n": <counter, strictly increasing>, "op": "ping" | "exec" | "exec_stdin" | "info", "sh": "<command>",
//!            exec_stdin passes `sh` on the shell's stdin instead of its command line, so secrets in it do not show
//!            in the guest's process list (/proc/<pid>/cmdline, Win32_Process.CommandLine);
//!            "shell": "cmd" (Windows only, optional; default PowerShell)}
//!   msg also carries "s": the session id from this agent's ping reply; every op but ping needs it, so a request
//!   recorded before the agent (re)started is refused. The counter only has to increase within a session.
//! Response: {"n": <counter>, "ok": bool, "code": <exit code>, "out": "...", "err": "..."}; ping adds "session".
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
    #[serde(default)]
    s: String,
    /// seconds the host waits for the reply (0: no limit); the command is killed after that
    #[serde(default)]
    t: u64,
}

/// Longest request line: a command plus its signature.
const MAX_LINE: u64 = 1 << 20;

/// A fresh id for this agent process: unique across boots and restarts (it need not be secret).
fn new_session() -> String {
    use std::hash::BuildHasher;
    let a = std::collections::hash_map::RandomState::new().hash_one((std::time::SystemTime::now(), std::process::id()));
    let b = std::collections::hash_map::RandomState::new().hash_one(a);
    format!("{a:016x}{b:016x}")
}

#[cfg(windows)]
mod windows;

fn hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// Verifies and decodes one request line. `last` is the highest counter accepted so far in `session`.
fn check(line: &str, key: &VerifyingKey, last: u64, session: &str) -> Result<Msg, (String, Option<u64>)> {
    let env: Envelope = serde_json::from_str(line).map_err(|e| (format!("bad request: {e}"), None))?;
    let sig = hex(&env.sig).and_then(|b| <[u8; 64]>::try_from(b).ok()).ok_or_else(|| ("bad signature encoding".into(), None))?;
    key.verify(env.msg.as_bytes(), &Signature::from_bytes(&sig)).map_err(|_| ("signature rejected".into(), None))?;
    let msg: Msg = serde_json::from_str(&env.msg).map_err(|e| (format!("bad message: {e}"), None))?;
    if msg.op != "ping" && msg.s != session {
        return Err(("stale session: ping for the current one".into(), None));
    }
    if msg.n <= last {
        return Err(("replayed or stale counter".into(), Some(last)));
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

/// A shell that reads its whole script from stdin, then runs it with stdin at /dev/null (so commands in the script
/// cannot swallow the rest of it). The command line holds only this fixed text.
#[cfg(unix)]
fn stdin_command() -> std::process::Command {
    let mut c = std::process::Command::new("/bin/sh");
    c.args(["-c", r#"s=$(cat); exec </dev/null; eval "$s""#]);
    c
}
#[cfg(windows)]
use windows::stdin_command;

/// Output kept per stream; the rest is read and dropped, so a chatty command cannot exhaust the guest's memory.
const MAX_OUT: usize = 8 << 20;

/// Output so far, whether some was cut, and whether the caller has stopped listening (then reads are dropped).
type Buf = std::sync::Arc<std::sync::Mutex<(Vec<u8>, bool, bool)>>;

/// Reads a pipe to the end into `buf`, keeping the first MAX_OUT bytes (and noting a cut); the buffer is shared, so
/// what arrived so far is kept even when a leftover child holds the pipe open.
fn capped(mut r: impl std::io::Read, buf: Buf) {
    let mut chunk = [0u8; 65536];
    loop {
        match r.read(&mut chunk) {
            Ok(0) => break,
            Ok(k) => {
                let mut b = buf.lock().unwrap_or_else(|e| e.into_inner());
                if b.2 { continue; } // a leftover child still writes: keep draining, keep nothing
                let room = MAX_OUT - b.0.len();
                b.0.extend_from_slice(&chunk[..k.min(room)]);
                b.1 |= k > room;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

/// Kills the command and everything it started: its process group (Unix) or process tree (Windows).
fn kill_tree(ch: &mut std::process::Child) {
    #[cfg(unix)]
    unsafe { libc::kill(-(ch.id() as i32), libc::SIGKILL); } // SAFETY: plain syscall on the group spawn made
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new(windows::system32("taskkill.exe")).args(["/T", "/F", "/PID", &ch.id().to_string()])
            .creation_flags(0x0800_0000).output();
    }
    let _ = ch.kill();
}

/// Runs a command with capped output and optional stdin; after `t` seconds (0: never) it and its children are killed,
/// so one hung command cannot stop the agent from serving the next request.
fn run_input(mut c: std::process::Command, t: u64, input: Option<String>) -> std::io::Result<(i32, Vec<u8>, Vec<u8>)> {
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    let mut ch = c.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    if let (Some(text), Some(mut w)) = (input, ch.stdin.take()) {
        std::thread::spawn(move || { let _ = w.write_all(text.as_bytes()); }); // dropping w closes stdin
    }
    let (out, err): (Buf, Buf) = Default::default();
    let mut readers = Vec::new();
    if let Some(p) = ch.stdout.take() { let b = out.clone(); readers.push(std::thread::spawn(move || capped(p, b))); }
    if let Some(p) = ch.stderr.take() { let b = err.clone(); readers.push(std::thread::spawn(move || capped(p, b))); }
    let end = (t > 0).then(|| Instant::now().checked_add(Duration::from_secs(t))).flatten();
    let mut timed_out = false;
    let status = if let Some(deadline) = end {
        let mut wait_ms = 2u64;
        loop {
            if let Some(s) = ch.try_wait()? { break s; }
            if Instant::now() >= deadline { kill_tree(&mut ch); timed_out = true; break ch.wait()?; }
            std::thread::sleep(Duration::from_millis(wait_ms));
            wait_ms = match wait_ms { 2 => 10, _ => 50 };
        }
    } else {
        ch.wait()?
    };
    // a child the command left running can hold the pipes open: wait for the readers only briefly, keep what came
    let grace = Instant::now() + Duration::from_secs(2);
    while readers.iter().any(|r| !r.is_finished()) && Instant::now() < grace { std::thread::sleep(Duration::from_millis(20)); }
    let take = |b: &Buf| { let mut g = b.lock().unwrap_or_else(|e| e.into_inner()); g.2 = true; (std::mem::take(&mut g.0), g.1) };
    let ((out, cut_o), (mut err, cut_e)) = (take(&out), take(&err));
    if cut_o || cut_e { err.extend_from_slice(format!("\n[rhyper-agent: output cut at {} MiB per stream]", MAX_OUT >> 20).as_bytes()); }
    if timed_out { err.extend_from_slice(format!("\n[rhyper-agent: killed after {t} s]").as_bytes()); }
    Ok((if timed_out { -1 } else { status.code().unwrap_or(-1) }, out, err))
}

fn output(n: u64, c: std::io::Result<(i32, Vec<u8>, Vec<u8>)>) -> Value {
    match c {
        Ok((code, out, err)) => json!({
            "n": n, "ok": true, "code": code,
            "out": String::from_utf8_lossy(&out), "err": String::from_utf8_lossy(&err),
        }),
        Err(e) => json!({ "n": n, "ok": false, "code": -1, "out": "", "err": e.to_string() }),
    }
}

fn run(msg: &Msg, session: &str) -> Value {
    match msg.op.as_str() {
        "ping" => json!({ "n": msg.n, "ok": true, "code": 0, "out": format!("rhyper-agent {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS), "err": "", "session": session }),
        "exec" => output(msg.n, run_input(command(msg), msg.t, None)),
        "exec_stdin" => output(msg.n, run_input(stdin_command(), msg.t, Some(msg.sh.clone()))),
        #[cfg(windows)]
        "info" => output(msg.n, run_input(windows::info(), if msg.t > 0 { msg.t } else { 120 }, None)),
        op => json!({ "n": msg.n, "ok": false, "code": -1, "out": "", "err": format!("unknown op {op}") }),
    }
}

/// Answers requests until the port closes or cannot be written (the caller reopens it).
fn serve(mut input: impl BufRead, mut out: impl Write, key: &VerifyingKey, session: &str) {
    let mut last = 0u64;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match std::io::Read::take(input.by_ref(), MAX_LINE).read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let too_long = !buf.ends_with(b"\n") && buf.len() as u64 >= MAX_LINE;
        if too_long {
            // skip the rest of the line
            loop {
                buf.clear();
                match std::io::Read::take(input.by_ref(), MAX_LINE).read_until(b'\n', &mut buf) { Ok(0) | Err(_) => return, Ok(_) if buf.ends_with(b"\n") => break, Ok(_) => {} }
            }
        }
        let text = String::from_utf8_lossy(&buf);
        let line = text.trim();
        if line.is_empty() && !too_long {
            continue;
        }
        let reply = match if too_long { Err(("request line too long".to_string(), None)) } else { check(line, key, last, session) } {
            Ok(msg) => {
                last = msg.n;
                run(&msg, session)
            }
            Err((e, hint)) => {
                log(&format!("refused request: {e}"));
                let mut r = json!({ "n": if too_long { 0 } else { claimed_n(line) }, "ok": false, "code": -1, "out": "", "err": e });
                if let Some(l) = hint { r["last"] = json!(l); }
                r
            }
        };
        let mut bw = std::io::BufWriter::new(&mut out);
        if serde_json::to_writer(&mut bw, &reply).map_err(std::io::Error::other).and_then(|_| bw.write_all(b"\n")).and_then(|_| bw.flush()).is_err() {
            log("cannot write the reply; reopening the port");
            return;
        }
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
        return serve(BufReader::new(s), out, key, &new_session());
    }
    // the device appears once /dev is mounted by the distro's init
    let mut logged = false;
    let port = loop {
        #[cfg(windows)]
        if windows::STOP.load(std::sync::atomic::Ordering::Relaxed) { return; }
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut opts, libc::O_NOCTTY);
        match opts.open(dev) {
            Ok(f) => break f,
            Err(e) => {
                if !logged { log(&format!("{dev}: {e}")); logged = true; }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    };
    make_raw(&port);
    log(&format!("{} listening on {dev}", env!("CARGO_PKG_VERSION")));
    let out = port.try_clone().expect("clone serial handle");
    #[cfg(windows)]
    let port = windows::Waiting(port);
    serve(BufReader::new(port), out, key, &new_session());
}

/// Raw mode: no echo, no CR/LF translation, so the line protocol passes through unchanged.
#[cfg(unix)]
fn make_raw(f: &std::fs::File) {
    use std::os::unix::io::AsRawFd;
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(f.as_raw_fd(), &mut t) == 0 {
            libc::cfmakeraw(&mut t);
            t.c_cflag |= libc::CLOCAL | libc::CREAD;
            t.c_cflag &= !libc::CRTSCTS;
            t.c_cc[libc::VMIN] = 1;
            t.c_cc[libc::VTIME] = 0;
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
    if dev.starts_with("tcp:") {
        agent(dev, &key);
    } else {
        loop {
            agent(dev, &key);
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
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
        let m = r#"{"n":5,"op":"exec","sh":"echo hi","s":"S1"}"#;

        let ok = check(&signed(&host, m), &pubkey, 4, "S1").unwrap();
        assert_eq!((ok.n, ok.op.as_str(), ok.sh.as_str()), (5, "exec", "echo hi"));
        assert!(check(&signed(&host, m), &pubkey, 5, "S1").unwrap_err().0.contains("replayed"));
        // a request from an earlier session (before a reboot) is refused, whatever its counter
        assert!(check(&signed(&host, m), &pubkey, 0, "S2").unwrap_err().0.contains("session"));
        assert!(check(&signed(&host, r#"{"n":5,"op":"exec","sh":"x"}"#), &pubkey, 0, "S1").unwrap_err().0.contains("session"));
        assert!(check(&signed(&host, r#"{"n":5,"op":"ping"}"#), &pubkey, 0, "S1").is_ok(), "ping needs no session");
        assert!(check(&signed(&other, m), &pubkey, 0, "S1").unwrap_err().0.contains("rejected"));
        // tampering with the signed text breaks the signature
        let tampered = signed(&host, m).replace("echo hi", "rm -rf /");
        assert!(check(&tampered, &pubkey, 0, "S1").unwrap_err().0.contains("rejected"));
        assert!(check("not json", &pubkey, 0, "S1").is_err());
        assert!(check(r#"{"msg":"{}","sig":"zz"}"#, &pubkey, 0, "S1").unwrap_err().0.contains("encoding"));
        assert!(check(r#"{"msg":"{}","sig":"00"}"#, &pubkey, 0, "S1").unwrap_err().0.contains("encoding"), "short signature");
        assert_eq!(hex("+1"), None);
        assert_eq!((claimed_n(r#"{"msg":"{\"n\":-1}","sig":""}"#), claimed_n(r#"{"msg":"[]","sig":""}"#), claimed_n("")), (0, 0, 0));
        assert_eq!((claimed_n(&signed(&other, m)), claimed_n("8\"}")), (5, 0));
    }

    #[test]
    fn serve_answers_signed_requests_and_refuses_replays() {
        let host = SigningKey::from_bytes(&[7; 32]);
        let long = "x".repeat(MAX_LINE as usize + 10);
        let input = [signed(&host, r#"{"n":3,"op":"ping"}"#), signed(&host, r#"{"n":3,"op":"ping"}"#), signed(&host, r#"{"n":4,"op":"bogus","s":"S"}"#), long, signed(&host, r#"{"n":5,"op":"ping"}"#)].join("\n");
        let mut out = Vec::new();
        serve(input.as_bytes(), &mut out, &host.verifying_key(), "S");
        let r: Vec<Value> = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(r.len(), 5);
        assert!(r[0]["ok"] == true && r[0]["out"].as_str().unwrap().starts_with("rhyper-agent ") && r[0]["n"] == 3 && r[0]["session"] == "S");
        assert!(r[1]["ok"] == false && r[1]["err"].as_str().unwrap().contains("replayed") && r[1]["last"] == 3);
        assert!(r[2]["ok"] == false && r[2]["err"].as_str().unwrap().contains("unknown op"));
        assert!(r[3]["ok"] == false && r[3]["err"].as_str().unwrap().contains("too long"));
        assert!(r[4]["ok"] == true, "the agent keeps serving after a long line");
        // a broken output stream ends serve instead of looping
        struct Broken;
        impl Write for Broken { fn write(&mut self, _: &[u8]) -> std::io::Result<usize> { Err(std::io::ErrorKind::BrokenPipe.into()) } fn flush(&mut self) -> std::io::Result<()> { Ok(()) } }
        let two = [signed(&host, r#"{"n":1,"op":"ping"}"#), signed(&host, r#"{"n":2,"op":"ping"}"#)].join("\n");
        serve(two.as_bytes(), Broken, &host.verifying_key(), "S");
    }

    #[test]
    fn install_files_match_the_agent() {
        let (ps, sh, unit, openrc) = (include_str!("../install/install.ps1"), include_str!("../install/install.sh"), include_str!("../install/rhyper-agent.service"), include_str!("../install/rhyper-agent.openrc"));
        #[cfg(windows)]
        assert!(ps.contains(&format!("-Name {} -DisplayName '{}'", windows::SERVICE_NAME, windows::DISPLAY_NAME)) && ps.contains(windows::KEY.rsplit('\\').next().unwrap()));
        assert!(ps.contains("-StartupType Automatic") && ps.contains("'\"{0}\" service'") && !ps.contains("-Credential"), "LocalSystem, automatic, service mode");
        assert!(sh.starts_with("#!/bin/sh") && !sh.contains('\r') && sh.contains("set -e") && sh.contains("systemctl enable --now rhyper-agent.service"));
        assert!(unit.contains("ExecStart=/usr/local/bin/rhyper-agent /dev/ttyS1 /etc/rhyper/agent.pub") && unit.contains("WantedBy=multi-user.target") && unit.contains("StartLimitIntervalSec=0"));
        assert!(openrc.contains("command=/usr/local/bin/rhyper-agent") && openrc.contains("command_args=\"/dev/ttyS1 /etc/rhyper/agent.pub\"") && openrc.contains("respawn_max=0") && !openrc.contains('\r'));
        for f in [ps, sh] { assert!(f.contains("agent.pub") && !f.to_lowercase().contains("private")); }
    }

    #[cfg(unix)]
    #[test]
    fn exec_stdin_keeps_the_script_off_the_command_line() {
        let sh = "SECRET='Pw-not-in-argv'\nf() {\n  echo \"$1\"\n}\nf 'multi-line ok'\ncat; tr '\\0' ' ' < /proc/$$/cmdline; echo; exit 4";
        let r = run(&Msg { n: 1, op: "exec_stdin".into(), sh: sh.into(), shell: String::new(), s: String::new(), t: 10 }, "S");
        let out = r["out"].as_str().unwrap();
        assert!(r["code"] == 4 && out.starts_with("multi-line ok\n"), "{r}");
        assert!(!out.contains("Pw-not-in-argv") && out.contains("eval"), "the shell's command line holds only the fixed reader: {out}");
    }

    #[cfg(unix)]
    #[test]
    fn exec_reports_output_and_exit_code() {
        let r = run(&Msg { n: 1, op: "exec".into(), sh: "echo out; echo err >&2; exit 3".into(), shell: String::new(), s: String::new(), t: 0 }, "S");
        assert_eq!((r["out"].as_str(), r["err"].as_str(), r["code"].as_i64()), (Some("out\n"), Some("err\n"), Some(3)));
    }

    #[cfg(unix)]
    #[test]
    fn exec_is_killed_after_its_deadline_and_output_is_capped() {
        let t = std::time::Instant::now();
        let r = run(&Msg { n: 1, op: "exec".into(), sh: "sleep 60".into(), shell: String::new(), s: String::new(), t: 1 }, "S");
        assert!(t.elapsed().as_secs() < 10 && r["code"] == -1 && r["err"].as_str().unwrap().contains("killed after 1 s"), "{r}");
        // the deadline covers what the command started, and output that came before it is kept
        let f = std::env::temp_dir().join(format!("rhyper-bg-{}", std::process::id()));
        let r = run(&Msg { n: 3, op: "exec".into(), sh: format!("echo before; (sleep 3; touch {}) & wait", f.display()), shell: String::new(), s: String::new(), t: 1 }, "S");
        assert_eq!(r["out"].as_str(), Some("before\n"), "{r}");
        std::thread::sleep(std::time::Duration::from_secs(4));
        assert!(!f.exists(), "the background child outlived the deadline");
        let r = run(&Msg { n: 2, op: "exec".into(), sh: "head -c 10000000 /dev/zero".into(), shell: String::new(), s: String::new(), t: 0 }, "S");
        assert!(r["out"].as_str().unwrap().len() == MAX_OUT && r["err"].as_str().unwrap().contains("output cut"), "{}", r["err"]);
    }
}

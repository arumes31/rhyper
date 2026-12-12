//! rhyper guest agent: runs inside a VM, executes commands signed with the host key.
//! Transport: a serial port (default /dev/ttyS1), one JSON object per line.
//! Request:  {"msg": "<json text>", "sig": "<hex ed25519 signature of msg>"}
//!   msg:    {"n": <counter, strictly increasing>, "op": "ping" | "exec", "sh": "<shell command>"}
//! Response: {"n": <counter>, "ok": bool, "code": <exit code>, "out": "...", "err": "..."}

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
}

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

fn run(msg: &Msg) -> Value {
    match msg.op.as_str() {
        "ping" => json!({ "n": msg.n, "ok": true, "code": 0, "out": concat!("rhyper-agent ", env!("CARGO_PKG_VERSION")), "err": "" }),
        "exec" => match std::process::Command::new("/bin/sh").args(["-c", &msg.sh]).output() {
            Ok(o) => json!({
                "n": msg.n, "ok": true, "code": o.status.code().unwrap_or(-1),
                "out": String::from_utf8_lossy(&o.stdout), "err": String::from_utf8_lossy(&o.stderr),
            }),
            Err(e) => json!({ "n": msg.n, "ok": false, "code": -1, "out": "", "err": e.to_string() }),
        },
        op => json!({ "n": msg.n, "ok": false, "code": -1, "out": "", "err": format!("unknown op {op}") }),
    }
}

/// Raw mode: no echo, no CR/LF translation, so the line protocol passes through unchanged.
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

/// Status goes to the kernel log, which the host sees on the VM's serial console.
fn log(msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open("/dev/kmsg") {
        let _ = f.write_all(format!("rhyper-agent: {msg}\n").as_bytes()); // one write = one kernel log record
    }
}

fn main() {
    let dev = std::env::args().nth(1).unwrap_or_else(|| "/dev/ttyS1".into());
    let key_path = std::env::args().nth(2).unwrap_or_else(|| "/rhyper/host.pub".into());
    let key = std::fs::read(&key_path)
        .ok()
        .and_then(|b| <[u8; 32]>::try_from(b).ok())
        .and_then(|b| VerifyingKey::from_bytes(&b).ok())
        .unwrap_or_else(|| {
            eprintln!("rhyper-agent: no valid host key at {key_path}");
            std::process::exit(1)
        });
    // the device appears once /dev is mounted by the distro's init
    let port = loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(&dev) {
            Ok(f) => break f,
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
        }
    };
    make_raw(&port);
    log(&format!("{} listening on {dev}", env!("CARGO_PKG_VERSION")));
    let mut out = port.try_clone().expect("clone serial handle");
    let mut last = 0u64;
    for line in BufReader::new(port).lines().map_while(Result::ok) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let reply = match check(line, &key, last) {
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
    fn exec_reports_output_and_exit_code() {
        let r = run(&Msg { n: 1, op: "exec".into(), sh: "echo out; echo err >&2; exit 3".into() });
        assert_eq!((r["out"].as_str(), r["err"].as_str(), r["code"].as_i64()), (Some("out\n"), Some("err\n"), Some(3)));
    }
}

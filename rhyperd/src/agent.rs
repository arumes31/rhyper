//! Host side of the guest agent: the per-VM keys, initrd injection, and signed exec.

use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use std::io::{BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Reads an Ed25519 signing key from `path`, creating a fresh one only when missing (`NotFound`).
/// Non-`NotFound` errors (e.g. DPAPI account mismatch or file lock) are returned so existing keys are never overwritten.
fn read_or_create_key(path: &Path, create: bool, err_msg: impl FnOnce(std::io::Error) -> String) -> Result<Option<SigningKey>, String> {
    match crate::secret::read(path) {
        Ok(b) => {
            let seed = zeroize::Zeroizing::new(<[u8; 32]>::try_from(b.as_slice()).map_err(|_| format!("{} is corrupt", path.display()))?);
            return Ok(Some(SigningKey::from_bytes(&seed)));
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(err_msg(e)),
        Err(_) => {}
    }
    if !create { return Ok(None); }
    let mut seed = zeroize::Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *seed).map_err(|e| e.to_string())?;
    if let Some(p) = path.parent() { std::fs::create_dir_all(p).map_err(|e| e.to_string())?; }
    crate::secret::write(path, &*seed)?;
    Ok(Some(SigningKey::from_bytes(&seed)))
}

/// The host key: 32-byte Ed25519 seed in the per-user runtime dir (DPAPI-protected), created on first use.
pub fn host_key() -> Result<SigningKey, String> {
    let path = crate::daemon::runtime_dir().join("host_key");
    read_or_create_key(&path, true, |e| format!("cannot read {}: {e}", path.display())).map(|k| k.unwrap())
}

/// The VM's agent key: 32-byte Ed25519 seed in `<vm dir>\agent.key` (DPAPI-protected); its public half goes into the guest.
/// With `create`, made when missing; otherwise a VM without one (created before per-VM keys) uses the per-user host key.
pub fn vm_key(vm_dir: &Path, create: bool) -> Result<SigningKey, String> {
    let path = vm_dir.join("agent.key");
    // sealed for another account (a user-mode daemon's key under the service): the host key would only be rejected
    match read_or_create_key(&path, create, |e| format!("cannot unseal the agent key ({e}); run `rhyperd migrate-store <store folder>` as the user who created the VM"))? {
        Some(k) => Ok(k),
        None => host_key(),
    }
}

/// The Windows guest agent (built with `--target x86_64-pc-windows-msvc`).
pub fn agent_binary_windows() -> PathBuf {
    // installed: beside rhyperd.exe (scripts/install.ps1); otherwise the dev build in this source tree
    std::env::var_os("RHYPER_AGENT_WINDOWS").map(Into::into).or_else(|| crate::beside_exe("rhyper-agent.exe")).unwrap_or_else(|| {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../agent/target/x86_64-pc-windows-msvc/release/rhyper-agent.exe")
    })
}

pub fn agent_binary() -> PathBuf {
    // installed: beside rhyperd.exe; otherwise the dev build in this source tree
    std::env::var_os("RHYPER_AGENT").map(Into::into).or_else(|| crate::beside_exe("rhyper-agent")).unwrap_or_else(|| {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../agent/target/release/rhyper-agent")
    })
}

/// One cpio "newc" archive.
/// Entries are (path, mode, data, (rdev major, minor)); the device number is for device nodes.
pub(crate) fn cpio(entries: &[(&str, u32, &[u8], (u32, u32))]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut put = |name: &str, mode: u32, data: &[u8], ino: u32, (maj, min): (u32, u32)| {
        let hdr = format!(
            "070701{ino:08x}{mode:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{maj:08x}{min:08x}{:08x}{:08x}",
            0, 0, 1, 0, data.len(), 0, 0, name.len() + 1, 0
        );
        out.extend_from_slice(hdr.as_bytes());
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        while out.len() % 4 != 0 { out.push(0); }
        out.extend_from_slice(data);
        while out.len() % 4 != 0 { out.push(0); }
    };
    for (i, (name, mode, data, rdev)) in entries.iter().enumerate() {
        put(name, *mode, data, i as u32 + 1, *rdev);
    }
    put("TRAILER!!!", 0, &[], 0, (0, 0));
    out
}

// Runs before /dev is mounted; busybox sh opens /dev/null for a background job, so the archive ships that node.
const INIT: &str = "#!/bin/sh\n# rhyper: start the guest agent, then the distro's own init.\n/rhyper/agent /dev/ttyS1 /rhyper/host.pub &\nexec /init \"$@\"\n";

/// The original initrd plus an appended archive with the agent, its init hook and the VM's public key.
/// Boot it with `rdinit=/rhyper/init`.
pub fn build_initrd(original: &Path, out: &Path, key: &SigningKey) -> Result<(), String> {
    let agent = std::fs::read(agent_binary()).map_err(|e| format!("guest agent not found at {}: {e}", agent_binary().display()))?;
    let pubkey = key.verifying_key().to_bytes();
    let mut data = std::fs::read(original).map_err(|e| format!("{}: {e}", original.display()))?;
    while data.len() % 4 != 0 { data.push(0); } // archives must start 4-byte aligned
    data.extend(cpio(&[
        ("dev", 0o040755, &[], (0, 0)),
        ("dev/null", 0o020666, &[], (1, 3)),
        ("rhyper", 0o040755, &[], (0, 0)),
        ("rhyper/init", 0o100755, INIT.as_bytes(), (0, 0)),
        ("rhyper/agent", 0o100755, &agent, (0, 0)),
        ("rhyper/host.pub", 0o100644, &pubkey, (0, 0)),
    ]));
    std::fs::write(out, data).map_err(|e| e.to_string())
}

/// A free 127.0.0.1 port for OpenVMM's agent serial listener.
// shortcut: the port is picked then released, so another program could take it in between; and any
// local user can connect to it (they still cannot run anything without the host key). Use a named pipe
// with an ACL once the daemon does overlapped I/O.
pub fn free_port() -> Result<u16, String> {
    std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| e.to_string())
}

pub struct AgentConn {
    stream: BufReader<TcpStream>,
    last: u64,
    key: SigningKey,
    /// The agent's session id from its last ping reply (agents before sessions send none).
    session: Option<String>,
}

impl AgentConn {
    pub fn connect(port: u16, key: SigningKey) -> Result<AgentConn, String> {
        let s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| format!("agent serial port: {e}"))?;
        Ok(AgentConn { stream: BufReader::new(s), last: 0, key, session: None })
    }

    fn next_n(&mut self) -> u64 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_micros() as u64).unwrap_or(0);
        self.last = now.max(self.last.saturating_add(1)); // increasing across daemon restarts, as the agent requires
        self.last
    }

    /// Guest-side kill deadline `t`, leaving a margin below the host wait `timeout` without crushing 3-6 s probes to 1 s.
    fn guest_timeout_s(timeout: Duration) -> u64 {
        let s = timeout.as_secs();
        if s > 10 { s - 5 } else { s.saturating_sub(1).max(1) }
    }

    /// Sends one signed request and waits for its reply (other lines are skipped).
    fn request(&mut self, op: &str, sh: &str, timeout: Duration) -> Result<Value, String> {
        self.request_in(op, sh, "", timeout)
    }

    /// `shell`: "" for the guest's default shell, or "cmd" (Windows guests).
    fn request_in(&mut self, op: &str, sh: &str, shell: &str, timeout: Duration) -> Result<Value, String> {
        let n = self.next_n();
        let mut msg = json!({ "n": n, "op": op, "sh": sh, "t": Self::guest_timeout_s(timeout) });
        if !shell.is_empty() { msg["shell"] = shell.into(); }
        if let Some(sess) = &self.session { msg["s"] = sess.as_str().into(); }
        let msg = msg.to_string();
        let sig: String = crate::secret::hex(&self.key.sign(msg.as_bytes()).to_bytes());
        let line = format!("{}\n", json!({ "msg": msg, "sig": sig }));
        // agent enforces a 1 MiB line limit and answers n=0; fail immediately instead of hanging for `timeout`
        if line.len() > (1 << 20) {
            return Err("request exceeds agent 1 MiB line limit".into());
        }
        let s = self.stream.get_mut();
        s.set_write_timeout(Some(timeout)).map_err(|e| e.to_string())?;
        s.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
        let end = Instant::now() + timeout;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() { return Err("timeout".into()); }
            self.stream.get_ref().set_read_timeout(Some(left)).map_err(|e| e.to_string())?;
            // read raw bytes so stray non-UTF-8 serial boot noise is skipped instead of aborting wait_ready
            let mut buf = Vec::new();
            use std::io::{BufRead, Read};
            match (&mut self.stream).take(crate::daemon::MAX_REPLY).read_until(b'\n', &mut buf) {
                Ok(0) => return Err("agent connection closed".into()),
                Ok(k) if !buf.ends_with(b"\n") && k as u64 >= crate::daemon::MAX_REPLY => return Err("agent reply line too long".into()),
                Ok(_) => {}
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Err("timeout".into()),
                Err(e) => return Err(e.to_string()),
            }
            let text = String::from_utf8_lossy(&buf);
            // replies to other requests and refusals of unreadable lines (n = 0, e.g. bytes sent before
            // the agent started) are skipped
            if let Ok(v) = serde_json::from_str::<Value>(text.trim()) {
                if v["n"] == n { return Ok(v); }
            }
        }
    }

    /// Waits until the agent answers (it starts during guest boot).
    pub fn wait_ready(&mut self, timeout: Duration) -> Result<String, String> {
        let end = Instant::now() + timeout;
        let mut bumped = false;
        loop {
            match self.request("ping", "", Duration::from_secs(1)) {
                Ok(v) if v["ok"] == true => {
                    self.session = v["session"].as_str().map(str::to_string);
                    return Ok(v["out"].as_str().unwrap_or("").to_string());
                }
                // host clock stepped backwards: bump past the agent's reported counter once (only sent on valid sig)
                Ok(v) if !bumped && v["last"].as_u64().is_some() => {
                    self.last = self.last.max(v["last"].as_u64().unwrap());
                    bumped = true;
                    continue;
                }
                Ok(v) => return Err(format!("guest agent refused: {}", v["err"].as_str().unwrap_or(""))),
                Err(e) if e == "timeout" && Instant::now() < end => continue,
                Err(e) => return Err(format!("guest agent not reachable: {e}")),
            }
        }
    }

    pub fn exec(&mut self, sh: &str, timeout: Duration) -> Result<(i64, String, String), String> {
        self.call("exec", sh, "", timeout)
    }

    /// One op (exec, info...); errors when the agent refuses it, e.g. "guest agent: unknown op info".
    pub fn call(&mut self, op: &str, sh: &str, shell: &str, timeout: Duration) -> Result<(i64, String, String), String> {
        let mut v = self.request_in(op, sh, shell, timeout)?;
        if v["ok"] != true && v["err"].as_str().is_some_and(|e| e.contains("stale session")) {
            // the guest rebooted under an open connection: take the new session, then send the request once more
            self.wait_ready(Duration::from_secs(10))?;
            v = self.request_in(op, sh, shell, timeout)?;
        } else if v["ok"] != true {
            if let Some(last) = v["last"].as_u64() {
                self.last = self.last.max(last);
                v = self.request_in(op, sh, shell, timeout)?;
            }
        }
        if v["ok"] != true { return Err(format!("guest agent: {}", v["err"].as_str().unwrap_or("exec failed"))); }
        Ok((v["code"].as_i64().unwrap_or(-1), v["out"].as_str().unwrap_or("").into(), v["err"].as_str().unwrap_or("").into()))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cpio_is_aligned_and_terminated() {
        let a = super::cpio(&[("d", 0o040755, &[], (0, 0)), ("d/f", 0o100644, b"hello", (0, 0)), ("n", 0o020666, &[], (1, 3))]);
        assert_eq!(a.len() % 4, 0);
        assert!(a.starts_with(b"070701"));
        let s = String::from_utf8_lossy(&a);
        assert!(s.contains("d/f\0") && s.contains("hello") && s.contains("TRAILER!!!\0"));
        // newc header: filesize field of d/f is 5
        let at = s.find("d/f\0").unwrap() - 110;
        assert_eq!(&s[at + 54..at + 62], "00000005");
        // device node n: rdevmajor 1, rdevminor 3 (/dev/null)
        let at = s.find("n\0").unwrap() - 110;
        assert_eq!((&s[at + 78..at + 86], &s[at + 86..at + 94]), ("00000001", "00000003"));
    }

    #[test]
    fn protocol_guards_and_recovery() {
        use super::*;
        use std::io::BufRead;
        assert_eq!(AgentConn::guest_timeout_s(Duration::from_secs(3)), 2);
        assert_eq!(AgentConn::guest_timeout_s(Duration::from_secs(5)), 4);
        assert_eq!(AgentConn::guest_timeout_s(Duration::from_secs(60)), 55);

        let key = SigningKey::from_bytes(&[7u8; 32]);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            // 1. ping with non-UTF-8 noise before reply, and simulate clock rollback ("last")
            r.read_line(&mut line).unwrap();
            let v: Value = serde_json::from_str(&line).unwrap();
            let msg: Value = serde_json::from_str(v["msg"].as_str().unwrap()).unwrap();
            let n1 = msg["n"].as_u64().unwrap();
            s.write_all(b"\xff\xfe boot noise\n").unwrap();
            writeln!(s, "{}", json!({ "n": n1, "ok": false, "err": "stale counter", "last": n1 + 1000 })).unwrap();
            // 2. retry ping succeeds with bumped counter
            line.clear();
            r.read_line(&mut line).unwrap();
            let v: Value = serde_json::from_str(&line).unwrap();
            let msg: Value = serde_json::from_str(v["msg"].as_str().unwrap()).unwrap();
            let n2 = msg["n"].as_u64().unwrap();
            assert!(n2 > n1 + 1000);
            writeln!(s, "{}", json!({ "n": n2, "ok": true, "out": "0.1.0", "session": "s1" })).unwrap();
        });
        let mut c = AgentConn::connect(port, key).unwrap();
        assert_eq!(c.wait_ready(Duration::from_secs(5)).unwrap(), "0.1.0");
        assert!(c.exec(&"x".repeat(1 << 20), Duration::from_secs(5)).unwrap_err().contains("1 MiB"));
        srv.join().unwrap();

        // read_or_create_key refuses to overwrite an unreadable/corrupt file
        let d = std::env::temp_dir().join(format!("rhyper-agent-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let kp = d.join("host_key");
        let corrupt = [crate::secret::MAGIC_USER, b"short"].concat();
        std::fs::write(&kp, &corrupt).unwrap();
        assert!(read_or_create_key(&kp, true, |e| e.to_string()).is_err());
        assert_eq!(std::fs::read(&kp).unwrap(), corrupt);
        let _ = std::fs::remove_dir_all(&d);
    }
}

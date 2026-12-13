//! Host side of the guest agent: the per-VM keys, initrd injection, and signed exec.

use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use std::io::{BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The host key: 32-byte Ed25519 seed in the per-user runtime dir (DPAPI-protected), created on first use.
pub fn host_key() -> Result<SigningKey, String> {
    let path = crate::daemon::runtime_dir().join("host_key");
    if let Ok(b) = crate::secret::read(&path) {
        let seed = zeroize::Zeroizing::new(<[u8; 32]>::try_from(b.as_slice()).map_err(|_| format!("{} is corrupt", path.display()))?);
        return Ok(SigningKey::from_bytes(&seed));
    }
    let mut seed = zeroize::Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *seed).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(crate::daemon::runtime_dir()).map_err(|e| e.to_string())?;
    crate::secret::write(&path, &*seed)?;
    Ok(SigningKey::from_bytes(&seed))
}

/// The VM's agent key: 32-byte Ed25519 seed in `<vm dir>\agent.key` (DPAPI-protected); its public half goes into the guest.
/// With `create`, made when missing; otherwise a VM without one (created before per-VM keys) uses the per-user host key.
pub fn vm_key(vm_dir: &Path, create: bool) -> Result<SigningKey, String> {
    let path = vm_dir.join("agent.key");
    match crate::secret::read(&path) {
        Ok(b) => {
            let seed = zeroize::Zeroizing::new(<[u8; 32]>::try_from(b.as_slice()).map_err(|_| format!("{} is corrupt", path.display()))?);
            return Ok(SigningKey::from_bytes(&seed));
        }
        // sealed for another account (a user-mode daemon's key under the service): the host key would only be rejected
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("cannot unseal the agent key ({e}); run `rhyperd migrate-store <store folder>` as the user who created the VM"));
        }
        Err(_) => {}
    }
    if !create { return host_key(); }
    let mut seed = zeroize::Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *seed).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(vm_dir).map_err(|e| e.to_string())?;
    crate::secret::write(&path, &*seed)?;
    Ok(SigningKey::from_bytes(&seed))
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
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_micros() as u64;
        self.last = now.max(self.last + 1); // increasing across daemon restarts, as the agent requires
        self.last
    }

    /// Sends one signed request and waits for its reply (other lines are skipped).
    fn request(&mut self, op: &str, sh: &str, timeout: Duration) -> Result<Value, String> {
        self.request_in(op, sh, "", timeout)
    }

    /// `shell`: "" for the guest's default shell, or "cmd" (Windows guests).
    fn request_in(&mut self, op: &str, sh: &str, shell: &str, timeout: Duration) -> Result<Value, String> {
        let n = self.next_n();
        // t: the agent kills the command a little before the host stops waiting, so its reply (partial output,
        // "killed after") still arrives in time
        let mut msg = json!({ "n": n, "op": op, "sh": sh, "t": timeout.as_secs().saturating_sub(5).max(1) });
        if !shell.is_empty() { msg["shell"] = shell.into(); }
        if let Some(sess) = &self.session { msg["s"] = sess.as_str().into(); }
        let msg = msg.to_string();
        let sig: String = crate::secret::hex(&self.key.sign(msg.as_bytes()).to_bytes());
        let s = self.stream.get_mut();
        s.write_all(format!("{}\n", json!({ "msg": msg, "sig": sig })).as_bytes()).map_err(|e| e.to_string())?;
        let end = Instant::now() + timeout;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() { return Err("timeout".into()); }
            self.stream.get_ref().set_read_timeout(Some(left)).map_err(|e| e.to_string())?;
            let mut line = String::new();
            // command output comes back in one line: allow a lot, but not without limit
            match crate::daemon::read_line_max(&mut self.stream, 256 << 20, &mut line) {
                Ok(false) => return Err("agent connection closed".into()),
                Ok(true) => {}
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Err("timeout".into()),
                Err(e) => return Err(e.to_string()),
            }
            // replies to other requests and refusals of unreadable lines (n = 0, e.g. bytes sent before
            // the agent started) are skipped
            if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                if v["n"] == n { return Ok(v); }
            }
        }
    }

    /// Waits until the agent answers (it starts during guest boot).
    pub fn wait_ready(&mut self, timeout: Duration) -> Result<String, String> {
        let end = Instant::now() + timeout;
        loop {
            match self.request("ping", "", Duration::from_secs(1)) {
                Ok(v) if v["ok"] == true => {
                    self.session = v["session"].as_str().map(str::to_string);
                    return Ok(v["out"].as_str().unwrap_or("").to_string());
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
}

//! The Windows guest agent against rhyperd's agent client on this host: the agent connects out over TCP
//! (`tcp:` transport) and a relay joins it to the port AgentConn connects to, as OpenVMM's COM2 listener does.

#![allow(clippy::zombie_processes)] // test daemons and agents are ended by pid, not waited on

use ed25519_dalek::SigningKey;
use std::net::TcpListener;
use std::path::Path;
use std::time::Duration;

#[test]
fn windows_agent_runs_signed_commands() {
    let agent = std::env::var_os("RHYPER_AGENT_WINDOWS").map(Into::into)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../agent/target/x86_64-pc-windows-msvc/release/rhyper-agent.exe"));
    if !agent.exists() { eprintln!("skipped: Windows agent not built"); return; }
    let key = SigningKey::from_bytes(&[42; 32]);
    let dir = std::env::temp_dir().join(format!("rhyper-agent-win-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pubkey = dir.join("agent.pub");
    std::fs::write(&pubkey, key.verifying_key().to_bytes()).unwrap();

    let (host_side, guest_side) = (TcpListener::bind("127.0.0.1:0").unwrap(), TcpListener::bind("127.0.0.1:0").unwrap());
    let (hp, gp) = (host_side.local_addr().unwrap().port(), guest_side.local_addr().unwrap().port());
    let child = std::process::Command::new(&agent).arg(format!("tcp:127.0.0.1:{gp}")).arg(&pubkey).spawn().unwrap();
    struct Guard(std::process::Child, std::path::PathBuf);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }
    let _guard = Guard(child, dir.clone());
    std::thread::spawn(move || {
        let (g, _) = guest_side.accept().unwrap();
        let (h, _) = host_side.accept().unwrap();
        let (mut g2, mut h2) = (g.try_clone().unwrap(), h.try_clone().unwrap());
        std::thread::spawn(move || { let _ = std::io::copy(&mut &g, &mut h2); });
        let _ = std::io::copy(&mut &h, &mut g2);
    });

    let mut c = rhyperd::agent::AgentConn::connect(hp, key).unwrap();
    assert!(c.wait_ready(Duration::from_secs(10)).unwrap().contains("windows"));
    let (code, out, _) = c.exec("hostname", Duration::from_secs(30)).unwrap();
    assert!(code == 0 && out.trim().eq_ignore_ascii_case(&std::env::var("COMPUTERNAME").unwrap()), "{code} {out}");
    let (code, out, _) = c.call("exec", "echo %OS%& exit /b 5", "cmd", Duration::from_secs(30)).unwrap();
    assert_eq!((code, out.trim()), (5, "Windows_NT"));
    let (_, out, _) = c.call("info", "", "", Duration::from_secs(60)).unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(v["os"].as_str().unwrap().contains("Windows") && v["ips"].is_array(), "{v}");
}

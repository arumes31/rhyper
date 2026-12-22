//! OpenSSH to guests through a VM's NAT port forward (127.0.0.1:<host port> to guest port 22): one place for the
//! program path, the checks on user names and ports, the per-VM known_hosts file and the password hand-off.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::CREATE_NO_WINDOW;

/// Windows' OpenSSH client (`ssh` or `scp`), by full path: never one found first on PATH.
pub fn exe(prog: &str) -> PathBuf { crate::system32(&format!("OpenSSH\\{prog}.exe")) }

/// Parses a loopback-reachable TCP forward (`tcp:[""|"0.0.0.0"|"127.0.0.1"]:<host_port>-[addr]:<guest_port>`).
/// Rejects UDP and non-loopback host binds so remote callers cannot bypass `ssh_port` validation.
pub(crate) fn tcp_loopback_forward(f: &str) -> Option<(u16, u16)> {
    let (host, guest) = f.strip_prefix("tcp:")?.split_once('-')?;
    let (bind, hport) = host.rsplit_once(':')?;
    if !matches!(bind, "" | "0.0.0.0" | "127.0.0.1") { return None; }
    let h = hport.parse::<u16>().ok().filter(|&p| p != 0)?;
    let g = guest.rsplit(':').next()?.parse::<u16>().ok().filter(|&p| p != 0)?;
    Some((h, g))
}

/// The host port of a loopback-reachable "tcp:[addr]:port-[addr]:22" forward (also "tcp::2222-:22").
pub fn forward_port(forwards: &[String]) -> Option<u16> {
    forwards.iter().find_map(|f| tcp_loopback_forward(f).filter(|&(_, g)| g == 22).map(|(h, _)| h))
}

/// A port given as a JSON number: 1-65535.
pub fn port_arg(v: u64) -> Result<u16, String> {
    u16::try_from(v).ok().filter(|&p| p != 0).ok_or_else(|| format!("ssh_port {v} must be 1-65535"))
}

/// A user name ssh cannot take for an option: letters, digits, . _ - \ @, not starting with '-'.
pub fn check_user(user: &str) -> Result<(), String> {
    if user.is_empty() || user.starts_with('-') || !user.chars().all(|c| c.is_alphanumeric() || "._-\\@".contains(c)) {
        return Err("user: letters, digits, . _ - \\ @, not starting with -".into());
    }
    Ok(())
}

/// The VM's own known_hosts: the guest's host key is pinned on first use (accept-new), so a different key on the
/// same port later is refused. Delete the file after reinstalling the guest.
pub fn known_hosts(vm_dir: &Path) -> PathBuf { vm_dir.join("ssh_known_hosts") }

/// `ssh` or `scp` to 127.0.0.1:`port`, with the guest key pinned in `known_hosts`. With a password, OpenSSH asks
/// rhyperd itself for it (SSH_ASKPASS, see main.rs): it is only in this child's environment, never on a command line.
pub fn command(prog: &str, port: u16, known_hosts: &Path, password: Option<&str>) -> Command {
    let mut c = Command::new(exe(prog));
    c.args([if prog == "scp" { "-P" } else { "-p" }, &port.to_string()]);
    c.args(["-o", "StrictHostKeyChecking=accept-new", "-o", "LogLevel=ERROR", "-o", "ConnectTimeout=15"]);
    c.arg("-o").arg(format!("UserKnownHostsFile=\"{}\"", known_hosts.display()));
    match password {
        Some(p) => {
            c.args(["-o", "PreferredAuthentications=password,keyboard-interactive", "-o", "NumberOfPasswordPrompts=1"]);
            c.env("SSH_ASKPASS", std::env::current_exe().unwrap_or_default()).env("SSH_ASKPASS_REQUIRE", "force").env("RHYPER_ASKPASS", p);
        }
        None => { c.args(["-o", "BatchMode=yes"]); }
    }
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ports_users_and_args() {
        assert_eq!(forward_port(&["udp::53-:53".into(), "tcp:127.0.0.1:2222-:22".into()]), Some(2222));
        assert_eq!(forward_port(&["tcp::2222-:22".into()]), Some(2222));
        assert_eq!(forward_port(&["udp::22-:22".into(), "tcp:192.168.1.5:2222-:22".into(), "tcp::0-:22".into(), "tcp::8080-:80".into(), "tcp::70000-:22".into()]), None);
        assert_eq!(tcp_loopback_forward("tcp:0.0.0.0:2200-:2222"), Some((2200, 2222)));
        assert_eq!(tcp_loopback_forward("udp::22-:53"), None);
        assert!(port_arg(0).is_err() && port_arg(65536).is_err() && port_arg(22).is_ok());
        for bad in ["", "-oProxyCommand=x", "a b", "a;b"] { assert!(check_user(bad).is_err(), "{bad}"); }
        assert!(check_user("DOM\\ann").is_ok());
        let c = command("scp", 2222, Path::new("kh"), None);
        let a: Vec<String> = c.get_args().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(a.starts_with(&["-P".into(), "2222".into()]) && a.contains(&"UserKnownHostsFile=\"kh\"".to_string()) && a.contains(&"BatchMode=yes".to_string()));
        assert!(!a.iter().any(|x| x.contains("NUL") || x.contains("StrictHostKeyChecking=no")));
    }
}

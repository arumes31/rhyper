//! Installing the guest agent into firmware-booted guests (vm_agent_install): an ISO on a DVD drive, or over SSH.

use crate::vm::{Drive, Store};
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};

pub const INSTALL_PS1: &str = include_str!("../../agent/install/install.ps1");
pub const INSTALL_SH: &str = include_str!("../../agent/install/install.sh");
pub const UNIT: &str = include_str!("../../agent/install/rhyper-agent.service");
pub const OPENRC: &str = include_str!("../../agent/install/rhyper-agent.openrc");
use crate::CREATE_NO_WINDOW;

/// The files that install the agent in a guest of the VM `name`: the agent binary, the VM's public key (`agent.pub`;
/// the private key never leaves the host) and the installer (`install.ps1`, or `install.sh` plus the systemd unit).
/// Creates the VM's agent key when missing. `os`: "windows" or "linux".
pub fn files(store: &Store, name: &str, os: &str) -> Result<Vec<(String, Vec<u8>)>, String> {
    let (bin, list): (_, &[(&str, &str)]) = match os {
        "windows" => (crate::agent::agent_binary_windows(), &[("install.ps1", INSTALL_PS1)]),
        "linux" => (crate::agent::agent_binary(), &[("install.sh", INSTALL_SH), ("rhyper-agent.service", UNIT), ("rhyper-agent.openrc", OPENRC)]),
        _ => return Err("os must be windows or linux".into()),
    };
    let agent = std::fs::read(&bin).map_err(|e| format!("guest agent not found at {}: {e}", bin.display()))?;
    let key = crate::agent::vm_key(&store.vm_dir(name), true)?;
    let mut out = vec![
        (if os == "windows" { "rhyper-agent.exe" } else { "rhyper-agent" }.to_string(), agent),
        ("agent.pub".to_string(), key.verifying_key().to_bytes().to_vec()),
    ];
    out.extend(list.iter().map(|(n, t)| (n.to_string(), t.as_bytes().to_vec())));
    Ok(out)
}

fn ps(script: &str, env: &[(&str, &Path)]) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new(crate::system32("WindowsPowerShell\\v1.0\\powershell.exe"));
    c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script]).creation_flags(CREATE_NO_WINDOW);
    for (k, v) in env { c.env(k, v); }
    let o = c.output().map_err(|e| format!("powershell: {e}"))?;
    if !o.status.success() { return Err(String::from_utf8_lossy(&o.stderr).trim().to_string()); }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Gives a file or folder an ACL for the daemon's user, SYSTEM (the service) and Administrators only: nothing
/// inherited, owner this user. For install media that holds password hashes, keys or passwords.
pub fn private(path: &Path) -> Result<(), String> {
    ps("$u = [Security.Principal.WindowsIdentity]::GetCurrent().User; $p = $env:RHYPER_PRIVATE; $dir = (Get-Item -LiteralPath $p).PSIsContainer; \
        $a = if ($dir) { New-Object Security.AccessControl.DirectorySecurity } else { New-Object Security.AccessControl.FileSecurity }; $a.SetAccessRuleProtection($true, $false); \
        $r = if ($dir) { New-Object Security.AccessControl.FileSystemAccessRule($u, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow') } else { New-Object Security.AccessControl.FileSystemAccessRule($u, 'FullControl', 'Allow') }; \
        $a.AddAccessRule($r); \
        foreach ($s in 'S-1-5-18', 'S-1-5-32-544') { $id = New-Object Security.Principal.SecurityIdentifier $s; $a.AddAccessRule($(if ($dir) { New-Object Security.AccessControl.FileSystemAccessRule($id, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow') } else { New-Object Security.AccessControl.FileSystemAccessRule($id, 'FullControl', 'Allow') })) }; \
        $a.SetOwner($u); Set-Acl -LiteralPath $p -AclObject $a", &[("RHYPER_PRIVATE", path)]).map(|_| ())
}

/// An ISO 9660 + Joliet image of the files with volume name `label`, built with Windows' IMAPI2FS.
/// When `restrict` is true, the staging dir and temp ISO are ACL'd to the daemon/SYSTEM/Admins before any secret bytes are written,
/// and the finished ISO is atomically renamed into `out` so an existing ISO is never destroyed on failure.
pub fn build_iso(files: &[(String, Vec<u8>)], out: &Path, label: &str, restrict: bool) -> Result<(), String> {
    if !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') { return Err("bad volume label".into()); }
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let pid = std::process::id();
    let src = out.with_extension(format!("{pid}-{seq}.src"));
    let tmp = out.with_extension(format!("{pid}-{seq}.iso.tmp"));
    let _ = std::fs::remove_dir_all(&src);
    std::fs::create_dir_all(&src).map_err(|e| e.to_string())?;
    let r = (|| {
        if restrict { private(&src)?; }
        for (n, b) in files {
            let p = src.join(n);
            if let Some(d) = p.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
            std::fs::write(p, b).map_err(|e| e.to_string())?;
        }
        ps(r#"
$fsi = New-Object -ComObject IMAPI2FS.MsftFileSystemImage
$fsi.FileSystemsToCreate = 3
$fsi.VolumeName = $env:RHYPER_LABEL
$fsi.Root.AddTree($env:RHYPER_SRC, $false)
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices; using System.Runtime.InteropServices.ComTypes;
public static class RhyperAgentIso { public static void Save(object o, string p) {
  var s = (IStream)o; var b = new byte[65536]; IntPtr n = Marshal.AllocHGlobal(4);
  try { using (var f = System.IO.File.Create(p)) { while (true) { s.Read(b, b.Length, n); int k = Marshal.ReadInt32(n); if (k <= 0) break; f.Write(b, 0, k); } } }
  finally { Marshal.FreeHGlobal(n); } } }
'@
[RhyperAgentIso]::Save($fsi.CreateResultImage().ImageStream, $env:RHYPER_OUT)
"#, &[("RHYPER_SRC", &src), ("RHYPER_OUT", &tmp), ("RHYPER_LABEL", Path::new(label))])?;
        if restrict { private(&tmp)?; }
        std::fs::rename(&tmp, out).map_err(|e| e.to_string())
    })();
    let _ = std::fs::remove_dir_all(&src);
    if r.is_err() { let _ = std::fs::remove_file(&tmp); }
    r
}

/// vm_agent_install: {name, os, method: media|ssh, ssh_user, ssh_password | ssh_key, ssh_port}.
/// Credentials are used for this call only: never saved or logged.
pub fn install(store: &Store, a: &Value) -> Result<String, String> {
    let s = |k: &str| a.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
    let name = s("name").ok_or("missing argument: name")?;
    let os = s("os").ok_or("missing argument: os")?;
    let mut vm = store.load(name)?;
    if vm.kernel.is_some() { return Err(format!("{name} boots a Linux kernel directly: it gets the agent from vm_create agent: true")); }
    if vm.settings.uefi_console == "com2" { return Err("the guest agent uses COM2: set uefi_console to something else first (vm_configure)".into()); }
    let files = files(store, name, os)?;
    let running = crate::vm::running(name);
    let msg = match s("method").ok_or("missing argument: method")? {
        "media" => {
            if running { return Err(format!("{name} is running: stop it to attach the agent media as a DVD drive")); }
            let iso = store.vm_dir(name).join("agent.iso");
            build_iso(&files, &iso, "RHYPER_AGENT", false)?;
            let p = iso.display().to_string();
            if !vm.settings.drives.iter().any(|d| d.path == p) {
                vm.settings.drives.push(Drive { path: p.clone(), dvd: true, read_only: true, ..Default::default() });
            }
            vm.settings.validate(false)?;
            vm.agent = true;
            store.save(&vm)?;
            let run = if os == "windows" { "powershell -ExecutionPolicy Bypass -File <dvd>:\\install.ps1 (elevated)" } else { "sudo sh /path/to/dvd/install.sh (after mounting it, e.g. mount /dev/sr0 /mnt)" };
            format!("attached {p} as a read-only DVD and set agent: true. Start {name}, then run {run} in the guest; vm_exec works once the agent answers")
        }
        "ssh" => {
            if !running { return Err(format!("{name} is not running: start it, then install over SSH")); }
            let user = s("ssh_user").ok_or("ssh needs ssh_user")?;
            let port = match a.get("ssh_port").and_then(Value::as_u64) {
                Some(p) => crate::ssh::port_arg(p)?,
                None => crate::ssh::forward_port(&vm.settings.port_forwards).ok_or("give ssh_port, or add a port forward to guest port 22 (port_forwards tcp::2222-:22)")?,
            };
            ssh_install(os, user, port, s("ssh_password"), s("ssh_key"), &files, &crate::ssh::known_hosts(&store.vm_dir(name)))?;
            if !vm.agent { vm.agent = true; store.save(&vm)?; }
            if !Store::agent_wired(name) {
                format!("installed the agent over SSH and set agent: true. Restart {name} (vm_shutdown or vm_stop, then vm_start) so COM2 carries the agent channel")
            } else {
                match store.exec(name, "hostname", std::time::Duration::from_secs(30)) {
                    Ok((_, out, _)) => format!("installed the agent over SSH; it answers (hostname {})", out.trim()),
                    Err(e) => format!("installed the agent over SSH, but it does not answer yet: {e}"),
                }
            }
        }
        _ => return Err("method must be media or ssh".into()),
    };
    Ok(msg)
}

/// ssh/scp to 127.0.0.1:port with a password or a key file.
fn ssh(prog: &str, port: u16, password: Option<&str>, key: Option<&str>, known_hosts: &Path) -> Command {
    let mut c = crate::ssh::command(prog, port, known_hosts, password);
    c.args(["-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3"]);
    if let Some(k) = key { c.args(["-i", k, "-o", "IdentitiesOnly=yes"]); }
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    c
}

fn run(mut c: Command, stdin: Option<&str>) -> Result<String, String> {
    use std::io::{Read, Write};
    c.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = c.spawn().map_err(|e| format!("ssh: {e}"))?;
    if let (Some(text), Some(mut i)) = (stdin, child.stdin.take()) { let _ = i.write_all(text.as_bytes()); }
    let drain = |r: Option<Box<dyn Read + Send>>| std::thread::spawn(move || { let mut b = Vec::new(); if let Some(r) = r { let _ = r.take(1 << 20).read_to_end(&mut b); } b });
    let out_h = drain(child.stdout.take().map(|r| Box::new(r) as _));
    let err_h = drain(child.stderr.take().map(|r| Box::new(r) as _));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    let status = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? { break st; }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("ssh timed out after 300s".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let out = format!("{}{}", String::from_utf8_lossy(&out_h.join().unwrap_or_default()), String::from_utf8_lossy(&err_h.join().unwrap_or_default()));
    if !status.success() { return Err(out.trim().to_string()); }
    Ok(out)
}

fn ssh_install(os: &str, user: &str, port: u16, password: Option<&str>, key: Option<&str>, files: &[(String, Vec<u8>)], kh: &Path) -> Result<(), String> {
    if password.is_none() && key.is_none() { return Err("ssh needs ssh_password or ssh_key".into()); }
    crate::ssh::check_user(user)?;
    if user.contains('@') { return Err("bad ssh_user".into()); }
    // staged in the VM's folder (beside its known_hosts), which only the daemon's account and admins may write:
    // in the shared temp folder another user could prepare the folder and swap the installer or the key
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let base = kh.parent().map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    let stage_root = base.join(format!("agent-stage-{}-{port}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&stage_root);
    let dir = stage_root.join("rhyper-agent");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let r = (|| {
        for (n, b) in files { std::fs::write(dir.join(n), b).map_err(|e| e.to_string())?; }
        let target = format!("{user}@127.0.0.1");
        let mut c = ssh("scp", port, password, key, kh);
        c.arg("-r").arg("--").arg(&dir).arg(format!("{target}:"));
        run(c, None).map_err(|e| format!("copying the agent: {e}"))?;
        let mut c = ssh("ssh", port, password, key, kh);
        c.arg("--").arg(&target);
        if os == "windows" {
            // OpenSSH on Windows runs an administrator's session elevated
            c.arg("powershell -NoProfile -ExecutionPolicy Bypass -File rhyper-agent/install.ps1");
            let r = run(c, None).map_err(|e| format!("install.ps1: {e}"));
            let mut c = ssh("ssh", port, password, key, kh);
            c.arg("--").arg(&target).arg("powershell -NoProfile -Command Remove-Item -Recurse -Force rhyper-agent");
            let _ = run(c, None);
            r.map(|_| ())
        } else {
            let sudo = if user == "root" { "" } else if password.is_some() { "sudo -S -p '' " } else { "sudo -n " };
            c.arg(format!("{sudo}sh rhyper-agent/install.sh; r=$?; rm -rf rhyper-agent; exit $r"));
            // sudo -S reads the password from stdin, so it stays off the guest's command line
            let pw = password.filter(|_| !sudo.is_empty()).map(|p| format!("{p}\n"));
            run(c, pw.as_deref()).map(|_| ()).map_err(|e| format!("install.sh: {e}"))
        }
    })();
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_files_and_forward() {
        assert!(INSTALL_PS1.contains("New-Service -Name rhyper-agent -DisplayName 'rhyper Guest Agent'") && INSTALL_PS1.contains("-StartupType Automatic"));
        assert!(INSTALL_SH.contains("/etc/rhyper/agent.pub") && UNIT.contains("/etc/rhyper/agent.pub") && !INSTALL_SH.contains('\r'));
    }

    #[test]
    fn iso_holds_the_files() {
        let d = std::env::temp_dir().join(format!("rhyper-iso-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let iso = d.join("t.iso");
        build_iso(&[("install.ps1".into(), b"Write-Output hi".to_vec()), ("agent.pub".into(), vec![7; 32])], &iso, "RHYPER_AGENT", false).unwrap();
        let b = std::fs::read(&iso).unwrap();
        let _ = std::fs::remove_dir_all(&d);
        assert!(b.len().is_multiple_of(2048) && &b[0x8001..0x8006] == b"CD001", "ISO 9660 volume descriptor");
        assert!(b.windows(15).any(|w| w == b"Write-Output hi") && b.windows(32).any(|w| w == [7; 32]));
    }
}

//! Secrets at rest, protected with DPAPI (CryptProtectData).
//!   - Secrets only the daemon reads (host and agent keys, TLS key, remote token, nodes.json) are sealed for the
//!     daemon's own user: for the service that is LocalSystem, so other local users cannot unseal them even
//!     where they can read the file. They start with MAGIC_USER.
//!   - The daemon's client token (daemon.json) must be unsealed by the clients: for the service it is sealed
//!     machine-wide (that file's ACL admits only SYSTEM, Administrators and the installing user). It starts with MAGIC.
//!
//! Files with MAGIC (machine-wide, from `migrate`) or plaintext (older versions) are re-sealed MAGIC_USER on first read.

use std::path::Path;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
use zeroize::Zeroizing;

pub(crate) const MAGIC: &[u8] = b"rhyper-dpapi1\n";
pub(crate) const MAGIC_USER: &[u8] = b"rhyper-dpapi2\n";

fn run(data: &[u8], protect: bool, machine: bool) -> Result<Zeroizing<Vec<u8>>, String> {
    let len = u32::try_from(data.len()).map_err(|_| "DPAPI: data too large".to_string())?;
    let input = CRYPT_INTEGER_BLOB { cbData: len, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    // SAFETY: input points at `data` (len bytes) for the call; out is filled by DPAPI and freed below
    let ok = unsafe {
        if protect {
            CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN | if machine { CRYPTPROTECT_LOCAL_MACHINE } else { 0 }, &mut out)
        } else {
            CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        }
    };
    if ok == 0 { return Err(format!("DPAPI: {}", std::io::Error::last_os_error())); }
    if out.pbData.is_null() { return Ok(Zeroizing::new(Vec::new())); }
    // SAFETY: DPAPI returned a LocalAlloc'd buffer of cbData bytes; it is copied, wiped and freed once
    let v = unsafe {
        let s = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let v = Zeroizing::new(s.to_vec());
        s.fill(0);
        LocalFree(out.pbData as _);
        v
    };
    Ok(v)
}

/// Seals a secret for this process's user (see the module notes).
pub fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
    run(data, true, false).map(|b| [MAGIC_USER, &b].concat())
}

/// Seals the daemon's client token: machine-wide when the daemon is the service, so its clients can unseal it.
pub fn protect_token(data: &[u8]) -> Result<Vec<u8>, String> {
    protect_scope(data, crate::daemon::machine_scope())
}

fn protect_scope(data: &[u8], machine: bool) -> Result<Vec<u8>, String> {
    run(data, true, machine).map(|b| [MAGIC, &b].concat())
}

/// Plaintext (unprotected legacy data) passes through unchanged.
pub fn unprotect(data: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    match data.strip_prefix(MAGIC_USER).or_else(|| data.strip_prefix(MAGIC)) { Some(b) => run(b, false, false), None => Ok(Zeroizing::new(data.to_vec())) }
}

pub fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    crate::write_atomic(path, &protect(data)?).map_err(|e| format!("{}: {e}", path.display()))
}

/// Reads a secret file; a plaintext or machine-sealed one is re-sealed for this user on the way.
pub fn read(path: &Path) -> std::io::Result<Zeroizing<Vec<u8>>> {
    let raw = std::fs::read(path)?;
    let plain = unprotect(&raw).map_err(|e| std::io::Error::other(format!("{}: {e}", path.display())))?;
    if !raw.starts_with(MAGIC_USER) {
        if !raw.starts_with(MAGIC) { crate::host::event(false, &format!("{}: plaintext secret sealed with DPAPI", path.display())); }
        if let Err(e) = write(path, &plain) { crate::host::event(true, &format!("re-sealing {e}")); }
    }
    Ok(plain)
}

/// Copies the files of runtime folder `from` that `to` lacks, re-sealing secrets machine-wide (for the service).
/// Runs as the user who owns `from`; the endpoint file and logs stay behind.
pub fn migrate(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for e in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?.flatten() {
        let (name, dest) = (e.file_name(), to.join(e.file_name()));
        let n = name.to_string_lossy();
        if !e.path().is_file() || dest.exists() || n.starts_with("daemon.") || n.starts_with("diagnostics-") { continue; }
        let raw = std::fs::read(e.path()).map_err(|e| e.to_string())?;
        let out = if raw.starts_with(MAGIC) || raw.starts_with(MAGIC_USER) {
            let Ok(plain) = unprotect(&raw) else {
                eprintln!("{}: sealed for another account, skipped", e.path().display());
                continue;
            };
            protect_scope(&plain, true)?
        } else {
            raw
        };
        crate::write_atomic(&dest, &out).map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    Ok(())
}

/// Re-seals every `<dir>\<vm>\*.key` (`agent.key`, `db-*.key`) machine-wide, so the service (LocalSystem) can read
/// secrets a user-mode daemon created. Runs as the user who sealed them; the store's ACL keeps other users out.
pub fn reseal_store(dir: &Path) -> Result<usize, String> {
    let mut n = 0;
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten() {
        let Ok(files) = std::fs::read_dir(e.path()) else { continue };
        for f in files.flatten() {
            let key = f.path();
            if key.extension().and_then(|x| x.to_str()) != Some("key") || !key.is_file() { continue; }
            let Ok(raw) = std::fs::read(&key) else { continue };
            // sealed for another account (e.g. already for the service): not ours to re-seal
            let Ok(plain) = unprotect(&raw) else { eprintln!("{}: sealed for another account, left as is", key.display()); continue };
            crate::write_atomic(&key, &protect_scope(&plain, true)?).map_err(|e| format!("{}: {e}", key.display()))?;
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    #[test]
    fn reseal_store_seals_machine_wide() {
        let d = std::env::temp_dir().join(format!("rhyper-reseal-{}", std::process::id()));
        std::fs::create_dir_all(d.join("vm1")).unwrap();
        super::write(&d.join("vm1").join("agent.key"), b"seed").unwrap();
        super::write(&d.join("vm1").join("db-redis.key"), b"pw").unwrap();
        assert_eq!(super::reseal_store(&d).unwrap(), 2);
        for (name, want) in [("agent.key", &b"seed"[..]), ("db-redis.key", &b"pw"[..])] {
            let raw = std::fs::read(d.join("vm1").join(name)).unwrap();
            assert!(raw.starts_with(super::MAGIC));
            assert_eq!(*super::unprotect(&raw).unwrap(), *want);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn round_trip_and_migration() {
        let p = super::protect(b"s3cret").unwrap();
        assert!(!p.windows(6).any(|w| w == b"s3cret"));
        assert_eq!(*super::unprotect(&p).unwrap(), b"s3cret");
        let f = std::env::temp_dir().join(format!("rhyper-secret-{}", std::process::id()));
        std::fs::write(&f, b"plain").unwrap();
        assert_eq!(*super::read(&f).unwrap(), b"plain");
        assert!(std::fs::read(&f).unwrap().starts_with(super::MAGIC_USER));
        assert_eq!(*super::read(&f).unwrap(), b"plain");
        // a machine-sealed file (from migrate) is re-sealed for the user
        std::fs::write(&f, super::protect_scope(b"m", true).unwrap()).unwrap();
        assert_eq!(*super::read(&f).unwrap(), b"m");
        assert!(std::fs::read(&f).unwrap().starts_with(super::MAGIC_USER));
        assert!(super::run(&[], true, false).is_ok(), "empty input");
        let _ = std::fs::remove_file(f);
    }
}

/// Lowercase hex of bytes.
pub fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

/// Bytes of hex text; None unless it is all hex pairs.
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

#[test]
fn hex_round_trip() {
    assert_eq!(unhex(&hex(&[0, 15, 255])), Some(vec![0, 15, 255]));
    for bad in ["0", "zz", "0g", "+1", "é0"] { assert_eq!(unhex(bad), None, "{bad}"); }
}

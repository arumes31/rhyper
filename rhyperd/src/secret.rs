//! Secrets at rest, protected with DPAPI (CryptProtectData): for the current user, or machine-wide in the
//! service's runtime folder (LocalSystem; that folder's ACL admits only SYSTEM, Administrators and the installing user).
//! Protected files start with MAGIC; older plaintext files are read as-is and rewritten protected.

use std::path::Path;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

pub(crate) const MAGIC: &[u8] = b"rhyper-dpapi1\n";

fn run(data: &[u8], protect: bool, machine: bool) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let ok = unsafe {
        if protect {
            CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN | if machine { CRYPTPROTECT_LOCAL_MACHINE } else { 0 }, &mut out)
        } else {
            CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        }
    };
    if ok == 0 { return Err(format!("DPAPI: {}", std::io::Error::last_os_error())); }
    let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
    unsafe { LocalFree(out.pbData as _) };
    Ok(v)
}

pub fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
    protect_scope(data, crate::daemon::machine_scope())
}

fn protect_scope(data: &[u8], machine: bool) -> Result<Vec<u8>, String> {
    run(data, true, machine).map(|b| [MAGIC, &b].concat())
}

/// Plaintext (unprotected legacy data) passes through unchanged.
pub fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    match data.strip_prefix(MAGIC) { Some(b) => run(b, false, false), None => Ok(data.to_vec()) }
}

pub fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    std::fs::write(path, protect(data)?).map_err(|e| format!("{}: {e}", path.display()))
}

/// Reads a secret file; a plaintext one is migrated to protected on the way.
pub fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let raw = std::fs::read(path)?;
    let plain = unprotect(&raw).map_err(|e| std::io::Error::other(format!("{}: {e}", path.display())))?;
    if !raw.starts_with(MAGIC) { let _ = write(path, &plain); }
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
        let out = if raw.starts_with(MAGIC) { protect_scope(&unprotect(&raw)?, true)? } else { raw };
        std::fs::write(&dest, out).map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn round_trip_and_migration() {
        let p = super::protect(b"s3cret").unwrap();
        assert!(!p.windows(6).any(|w| w == b"s3cret"));
        assert_eq!(super::unprotect(&p).unwrap(), b"s3cret");
        let f = std::env::temp_dir().join(format!("rhyper-secret-{}", std::process::id()));
        std::fs::write(&f, b"plain").unwrap();
        assert_eq!(super::read(&f).unwrap(), b"plain");
        assert!(std::fs::read(&f).unwrap().starts_with(super::MAGIC));
        assert_eq!(super::read(&f).unwrap(), b"plain");
        let _ = std::fs::remove_file(f);
    }
}

/// Lowercase hex of bytes.
pub fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

/// Bytes of hex text; pairs that are not hex are skipped.
pub fn unhex(s: &str) -> Vec<u8> { (0..s.len()).step_by(2).filter_map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect() }

#[test]
fn hex_round_trip() { assert_eq!(unhex(&hex(&[0, 15, 255])), vec![0, 15, 255]); }

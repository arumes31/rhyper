//! Secrets at rest, protected with DPAPI for the current user (CryptProtectData).
//! Protected files start with MAGIC; older plaintext files are read as-is and rewritten protected.

use std::path::Path;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

pub(crate) const MAGIC: &[u8] = b"rhyper-dpapi1\n";

fn run(data: &[u8], protect: bool) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let ok = unsafe {
        if protect {
            CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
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
    run(data, true).map(|b| [MAGIC, &b].concat())
}

/// Plaintext (unprotected legacy data) passes through unchanged.
pub fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    match data.strip_prefix(MAGIC) { Some(b) => run(b, false), None => Ok(data.to_vec()) }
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

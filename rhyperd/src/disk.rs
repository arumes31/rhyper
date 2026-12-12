//! Virtual disks in every common format, through qemu-img. OpenVMM itself reads raw images and
//! fixed VHDs; other formats are converted to a fixed VHD when a VM uses them.

use serde_json::Value;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Format names as qemu-img spells them, by what people call them.
pub const FORMATS: [(&str, &str); 7] = [("raw", "raw"), ("vhd", "vpc"), ("vhdx", "vhdx"), ("vmdk", "vmdk"), ("qcow2", "qcow2"), ("vdi", "vdi"), ("parallels", "parallels")];

fn qemu_img() -> String {
    std::env::var("RHYPER_QEMU_IMG").unwrap_or_else(|_| "qemu-img".into())
}

fn run(args: &[&str]) -> Result<String, String> {
    let out = Command::new(qemu_img()).args(args).creation_flags(CREATE_NO_WINDOW).output()
        .map_err(|e| format!("qemu-img not available ({e}); install it (choco install qemu-img) or set RHYPER_QEMU_IMG"))?;
    if !out.status.success() { return Err(String::from_utf8_lossy(&out.stderr).trim().to_string()); }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn qformat(f: &str) -> Result<&'static str, String> {
    FORMATS.iter().find(|(n, _)| n.eq_ignore_ascii_case(f)).map(|(_, q)| *q)
        .ok_or_else(|| format!("unknown format {f}; use one of: {}", FORMATS.map(|(n, _)| n).join(", ")))
}

/// qemu-img's view of a disk: format, virtual size, and for VHD whether it is fixed.
pub fn info(path: &str) -> Result<Value, String> {
    if !Path::new(path).is_file() { return Err(format!("file not found: {path}")); }
    // a fixed VHD has only a trailing footer, which qemu-img's format probe misses (it says raw)
    let args: &[&str] = if fixed_vhd_footer(path) { &["info", "-f", "vpc", "--output=json", path] } else { &["info", "--output=json", path] };
    serde_json::from_str(&run(args)?).map_err(|e| e.to_string())
}

fn fixed_vhd_footer(path: &str) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let mut cookie = [0u8; 8];
    std::fs::File::open(path).and_then(|mut f| { f.seek(SeekFrom::End(-512))?; f.read_exact(&mut cookie) }).is_ok() && &cookie == b"conectix"
}

pub fn create(path: &str, size_gb: u64, format: &str) -> Result<(), String> {
    if Path::new(path).exists() { return Err(format!("{path} already exists")); }
    if !(1..=65536).contains(&size_gb) { return Err("size_gb must be 1-65536".into()); }
    let q = qformat(format)?;
    let size = format!("{size_gb}G");
    let mut args = vec!["create", "-q", "-f", q];
    if q == "vpc" { args.extend(["-o", "subformat=fixed"]); } // OpenVMM boots fixed VHDs
    args.extend([path, &size]);
    run(&args).map(|_| ())
}

pub fn convert(src: &str, dest: &str, format: &str) -> Result<(), String> {
    if !Path::new(src).is_file() { return Err(format!("file not found: {src}")); }
    if Path::new(dest).exists() { return Err(format!("{dest} already exists")); }
    let q = qformat(format)?;
    let mut args = vec!["convert", "-q", "-O", q];
    if q == "vpc" { args.extend(["-o", "subformat=fixed"]); }
    args.extend([src, dest]);
    run(&args).map(|_| ())
}

/// True if OpenVMM can use the disk as it is: a raw image or a fixed VHD.
pub fn openvmm_native(path: &str) -> Result<bool, String> {
    let i = info(path)?;
    Ok(match i["format"].as_str() {
        Some("raw") => true,
        // qemu-img reports a VHD's subformat only through its footer; a fixed VHD's file size is the
        // virtual size plus the 512-byte footer
        Some("vpc") => std::fs::metadata(path).map(|m| m.len()).ok() == i["virtual-size"].as_u64().map(|v| v + 512),
        _ => false,
    })
}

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

/// `allocation`: "fixed" or "dynamic"; empty means the default (VHD fixed, which OpenVMM boots; others dynamic).
pub fn create(path: &str, size_gb: u64, format: &str, parent: Option<&str>, allocation: &str) -> Result<(), String> {
    if Path::new(path).exists() { return Err(format!("{path} already exists")); }
    if let Some(b) = parent { return create_child(path, format, b); }
    if !(1..=65536).contains(&size_gb) { return Err("size_gb must be 1-65536".into()); }
    let q = qformat(format)?;
    let size = format!("{size_gb}G");
    let mut args = vec!["create", "-q", "-f", q];
    match (q, allocation) {
        ("vpc", "" | "fixed") => args.extend(["-o", "subformat=fixed"]),
        ("vpc", "dynamic") => args.extend(["-o", "subformat=dynamic"]),
        ("vhdx", "fixed") => args.extend(["-o", "subformat=fixed"]),
        ("qcow2" | "raw", "fixed") => args.extend(["-o", "preallocation=full"]),
        ("vmdk", "fixed") => args.extend(["-o", "subformat=monolithicFlat"]),
        ("vdi", "fixed") => args.extend(["-o", "static=on"]),
        (_, "" | "dynamic") => {}
        (_, "fixed") => return Err(format!("{format} has no fixed allocation")),
        _ => return Err("allocation must be fixed or dynamic".into()),
    }
    args.extend([path, &size]);
    run(&args).map(|_| ())
}

/// A differencing disk: a qcow2 child that records only its changes over `parent`. Only qcow2 children
/// work (qemu-img has no backing files for vhd, vhdx or vdi); OpenVMM cannot follow the chain, so a VM
/// given a child gets a flattened fixed-VHD copy (vm_create converts it).
fn create_child(path: &str, format: &str, parent: &str) -> Result<(), String> {
    if qformat(format)? != "qcow2" { return Err("a differencing disk (parent) must be qcow2".into()); }
    let pf = info(parent)?["format"].as_str().unwrap_or("raw").to_string();
    // qemu-img resolves a relative backing path against the child's folder; pass it absolute
    let abs = std::fs::canonicalize(parent).map_err(|e| e.to_string())?.display().to_string();
    let abs = abs.trim_start_matches(r"\\?\");
    run(&["create", "-q", "-f", "qcow2", "-b", abs, "-F", &pf, path]).map(|_| ())
}

/// Folds a differencing disk's changes into its parent (qemu-img commit); the child stays valid and empty.
pub fn merge(path: &str) -> Result<(), String> {
    if info(path)?["backing-filename"].is_null() { return Err(format!("{path} has no parent disk")); }
    run(&["commit", "-q", path]).map(|_| ())
}

/// Rewrites a disk to the same format, dropping unused blocks, then replaces it. A fixed VHD stays fixed.
pub fn compact(path: &str) -> Result<(), String> {
    let i = info(path)?;
    if !i["backing-filename"].is_null() { return Err(format!("{path} is a differencing disk; merge it first")); }
    let q = i["format"].as_str().unwrap_or("raw").to_string();
    let tmp = format!("{path}.compacting");
    let _ = std::fs::remove_file(&tmp);
    let mut args = vec!["convert", "-q", "-f", &q, "-O", &q];
    if q == "vpc" && openvmm_native(path)? { args.extend(["-o", "subformat=fixed"]); }
    args.extend([path, &tmp]);
    // write a temp file first, so a failure never leaves a half-written disk
    if let Err(e) = run(&args) { let _ = std::fs::remove_file(&tmp); return Err(e); }
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Sets the disk's virtual size; shrinking (which cuts data off the end) needs `shrink`.
pub fn resize(path: &str, size_gb: u64, shrink: bool) -> Result<(), String> {
    if !(1..=65536).contains(&size_gb) { return Err("size_gb must be 1-65536".into()); }
    let i = info(path)?;
    let (cur, new) = (i["virtual-size"].as_u64().unwrap_or(0), size_gb << 30);
    if new < cur && !shrink { return Err(format!("{path} is {cur} bytes; {size_gb} GB would shrink it and lose data at the end: pass shrink: true")); }
    let f = i["format"].as_str().unwrap_or("raw");
    let size = format!("{size_gb}G");
    let mut args = vec!["resize", "-q", "-f", f];
    if new < cur { args.push("--shrink"); }
    args.extend([path, &size]);
    run(&args).map(|_| ())
}

/// `qemu-img check`: leaks and corruption, as qemu-img reports them.
pub fn check(path: &str) -> Result<Value, String> {
    let f = info(path)?["format"].as_str().unwrap_or("raw").to_string();
    let out = Command::new(qemu_img()).args(["check", "--output=json", "-f", &f, path]).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| e.to_string())?;
    // exit 2 = corruption, 3 = leaks: still a report; formats without checks fail with a message
    match serde_json::from_slice::<Value>(&out.stdout) {
        Ok(v) => Ok(v),
        Err(_) => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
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

//! Virtual disks in every common format, through qemu-img. OpenVMM itself reads raw images and
//! fixed VHDs; other formats are converted to a fixed VHD when a VM uses them.

use serde_json::Value;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use crate::CREATE_NO_WINDOW;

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

/// Tells whether a file is a disk of one of this store's VMs (set by the daemon). Such a disk is raw or a fixed
/// VHD by construction, and its guest writes its first bytes: qemu-img must never guess its format, or a guest
/// that writes a qcow2 header naming a host file as its parent gets that file read (convert) or written (commit).
pub static VM_DISK: std::sync::OnceLock<Box<dyn Fn(&Path) -> bool + Send + Sync>> = std::sync::OnceLock::new();

/// The format to force on qemu-img for `path`, or None to let it probe.
// shortcut: a disk file no VM refers to any more (its VM was deleted) is probed like any imported file; treat
// leftover guest disks as untrusted imports if that ever matters.
fn forced_format(path: &str) -> Option<&'static str> {
    // a fixed VHD (DiskType == 2) has only a trailing footer, which qemu-img's probe misses (it says raw)
    if fixed_vhd_footer(path) { return Some("vpc"); }
    // every other disk of a VM (even one named .vhd/.vhdx) is forced to raw so a guest-written qcow2 header
    // naming a host file as its parent is never followed
    if VM_DISK.get().is_some_and(|f| f(Path::new(path))) { return Some("raw"); }
    None
}

/// qemu-img's view of a disk: format, virtual size, and for VHD whether it is fixed.
pub fn info(path: &str) -> Result<Value, String> {
    if !Path::new(path).is_file() { return Err(format!("file not found: {path}")); }
    let mut args = vec!["info"];
    if let Some(f) = forced_format(path) { args.extend(["-f", f]); }
    args.extend(["--output=json", "--", path]);
    serde_json::from_str(&run(&args)?).map_err(|e| e.to_string())
}

/// Every other file qemu-img would open for this image: the parents of a differencing disk (the whole chain),
/// a qcow2 external data file and VMDK extents, as absolute paths. Empty for raw and fixed-VHD disks.
pub fn external_files(path: &str, follow: &mut dyn FnMut(&str) -> bool) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = path.to_string();
    // by the real path: "./x" under "x" is the same file again
    let key = |p: &str| std::fs::canonicalize(p).map(|c| c.display().to_string()).unwrap_or(p.to_string()).to_lowercase();
    let mut seen = std::collections::HashSet::new();
    // one image at a time, never --backing-chain: `follow` sees a parent before qemu-img opens it, and says no
    // to stop there (a parent on \\server\share would make this machine log in to that server).
    // shortcut: qemu-img opens a qcow2 data file and VMDK extents together with the image that names them, so
    // those are opened before `follow` sees them; read those two headers here if that open ever matters.
    // the top image is read the way the disk tools read it. A parent is read the way qemu-img will read it when
    // it follows the chain: as the format its child names, or probed; a guest's fake header counts there.
    let mut fmt = forced_format(path).map(str::to_string);
    loop {
        // by file and format: the same file read as another format refers to other files
        if !seen.insert(format!("{}|{fmt:?}", key(&cur))) || !Path::new(&cur).is_file() { break; }
        let mut args = vec!["info"];
        if let Some(f) = &fmt { args.extend(["-f", f]); }
        args.extend(["--output=json", "--", &cur]);
        let img: Value = serde_json::from_str(&run(&args)?).map_err(|e| e.to_string())?;
        let dir = Path::new(&cur).parent().unwrap_or(Path::new(""));
        let abs = |f: &str| if Path::new(f).is_absolute() { f.to_string() } else { dir.join(f).display().to_string() };
        let data = &img["format-specific"]["data"];
        let parent = img["full-backing-filename"].as_str().or(img["backing-filename"].as_str()).map(abs);
        let mut found: Vec<String> = data["data-file"].as_str().into_iter().chain(data["extents"].as_array().into_iter().flatten().filter_map(|e| e["filename"].as_str())).map(abs).collect();
        found.extend(parent.clone());
        for f in found {
            if Path::new(&f) == Path::new(path) || out.contains(&f) { continue; }
            out.push(f.clone());
            if !follow(&f) { return Ok(out); }
        }
        fmt = img["backing-filename-format"].as_str().map(str::to_string);
        // a chain that comes back to a file it passed has nothing new
        match parent { Some(p) => cur = p, None => break }
    }
    Ok(out)
}

fn fixed_vhd_footer(path: &str) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let mut footer = [0u8; 512];
    if std::fs::File::open(path).and_then(|mut f| { f.seek(SeekFrom::End(-512))?; f.read_exact(&mut footer) }).is_err() {
        return false;
    }
    // VHD footer cookie ("conectix") and DiskType at offset 60..64 (big-endian): 2 = Fixed, 3 = Dynamic, 4 = Differencing
    &footer[..8] == b"conectix" && u32::from_be_bytes([footer[60], footer[61], footer[62], footer[63]]) == 2
}

fn strip_verbatim(abs: &str) -> String {
    if let Some(unc) = abs.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = abs.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        abs.to_string()
    }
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
    args.extend(["--", path, &size]);
    run(&args).map(|_| ())
}

/// A differencing disk: a qcow2 child that records only its changes over `parent`. Only qcow2 children
/// work (qemu-img has no backing files for vhd, vhdx or vdi); OpenVMM cannot follow the chain, so a VM
/// given a child gets a flattened fixed-VHD copy (vm_create converts it).
fn create_child(path: &str, format: &str, parent: &str) -> Result<(), String> {
    if qformat(format)? != "qcow2" { return Err("a differencing disk (parent) must be qcow2".into()); }
    let pf = info(parent)?["format"].as_str().unwrap_or("raw").to_string();
    // qemu-img resolves a relative backing path against the child's folder; pass it absolute
    let raw_abs = std::fs::canonicalize(parent).map_err(|e| e.to_string())?.display().to_string();
    let abs = strip_verbatim(&raw_abs);
    if abs.starts_with('-') { return Err("parent path cannot start with '-'".into()); }
    run(&["create", "-q", "-f", "qcow2", "-b", &abs, "-F", &pf, "--", path]).map(|_| ())
}

/// Folds a differencing disk's changes into its parent (qemu-img commit); the child stays valid and empty.
pub fn merge(path: &str) -> Result<(), String> {
    let i = info(path)?;
    if i["backing-filename"].is_null() { return Err(format!("{path} has no parent disk")); }
    // the format info() saw: commit must not probe again
    run(&["commit", "-q", "-f", i["format"].as_str().unwrap_or("qcow2"), "--", path]).map(|_| ())
}

/// Rewrites a disk to the same format, dropping unused blocks, then replaces it. A fixed VHD stays fixed.
pub fn compact(path: &str) -> Result<(), String> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let i = info(path)?;
    if !i["backing-filename"].is_null() { return Err(format!("{path} is a differencing disk; merge it first")); }
    let q = i["format"].as_str().unwrap_or("raw").to_string();
    let tmp = format!("{path}.{}-{}.compacting", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let _ = std::fs::remove_file(&tmp);
    let mut args = vec!["convert", "-q", "-f", &q, "-O", &q];
    if q == "vpc" && openvmm_native(path)? { args.extend(["-o", "subformat=fixed"]); }
    args.extend(["--", path, &tmp]);
    // write a temp file first, so a failure never leaves a half-written disk
    if let Err(e) = run(&args) { let _ = std::fs::remove_file(&tmp); return Err(e); }
    std::fs::rename(&tmp, path).map_err(|e| { let _ = std::fs::remove_file(&tmp); e.to_string() })
}

/// Sets the disk's virtual size; shrinking (which cuts data off the end) needs `shrink`.
pub fn resize(path: &str, size_gb: u64, shrink: bool) -> Result<(), String> {
    if !(1..=65536).contains(&size_gb) { return Err("size_gb must be 1-65536".into()); }
    let i = info(path)?;
    let cur = i["virtual-size"].as_u64().ok_or("cannot read disk virtual-size")?;
    let new = size_gb << 30;
    if new < cur && !shrink { return Err(format!("{path} is {cur} bytes; {size_gb} GB would shrink it and lose data at the end: pass shrink: true")); }
    let f = i["format"].as_str().unwrap_or("raw");
    let size = format!("{size_gb}G");
    let mut args = vec!["resize", "-q", "-f", f];
    if new < cur { args.push("--shrink"); }
    args.extend(["--", path, &size]);
    run(&args).map(|_| ())
}

/// `qemu-img check`: leaks and corruption, as qemu-img reports them.
pub fn check(path: &str) -> Result<Value, String> {
    let f = info(path)?["format"].as_str().unwrap_or("raw").to_string();
    let out = Command::new(qemu_img()).args(["check", "--output=json", "-f", &f, "--", path]).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| e.to_string())?;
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
    let mut args = vec!["convert", "-q"];
    if let Some(f) = forced_format(src) { args.extend(["-f", f]); }
    args.extend(["-O", q]);
    if q == "vpc" { args.extend(["-o", "subformat=fixed"]); }
    args.extend(["--", src, dest]);
    run(&args).map(|_| ()).inspect_err(|_| { let _ = std::fs::remove_file(dest); })
}

/// True if OpenVMM can use the disk as it is: a raw image or a fixed VHD.
pub fn openvmm_native(path: &str) -> Result<bool, String> {
    let i = info(path)?;
    Ok(match i["format"].as_str() {
        Some("raw") => true,
        // qemu-img reports a VHD's subformat only through its footer; a fixed VHD has DiskType 2 and length = virtual + 512
        Some("vpc") => fixed_vhd_footer(path) && std::fs::metadata(path).map(|m| m.len()).ok() == i["virtual-size"].as_u64().and_then(|v| v.checked_add(512)),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    /// A guest can write any bytes at the start of its raw disk: a qcow2 header there must not make qemu-img
    /// follow the parent it names. Skipped without qemu-img.
    #[test]
    fn a_vm_disk_is_never_probed() {
        let d = std::env::temp_dir().join(format!("rhyper-probe-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = |n: &str| d.join(n).display().to_string();
        std::fs::write(p("secret.raw"), vec![b'S'; 65536]).unwrap();
        if super::run(&["create", "-q", "-f", "qcow2", "-b", &p("secret.raw"), "-F", "raw", &p("disk.img")]).is_err() { let _ = std::fs::remove_dir_all(&d); return; }
        // an imported file: probed, and its parent is reported for the path checks
        assert_eq!(super::external_files(&p("disk.img"), &mut |_| true).unwrap(), [p("secret.raw")]);
        // a VM's own disk: raw whatever its first bytes say
        let _ = super::VM_DISK.set(Box::new(|f| f.file_name().is_some_and(|n| n == "disk.img")));
        assert_eq!(super::info(&p("disk.img")).unwrap()["format"], "raw");
        assert!(super::external_files(&p("disk.img"), &mut |_| true).unwrap().is_empty());
        assert!(super::merge(&p("disk.img")).is_err());
        super::convert(&p("disk.img"), &p("out.raw"), "raw").unwrap();
        assert!(!std::fs::read(p("out.raw")).unwrap().starts_with(b"SSSS"), "the parent's contents were copied");
        // an imported image on top of that VM disk: qemu-img would follow the guest's header from there, so it is reported
        super::run(&["create", "-q", "-f", "qcow2", "-b", &p("disk.img"), "-F", "qcow2", &p("top.qcow2")]).unwrap();
        assert_eq!(super::external_files(&p("top.qcow2"), &mut |_| true).unwrap(), [p("disk.img"), p("secret.raw")]);
        // a parent is reported before anything opens it: one that is refused, or gone, is still named
        std::fs::remove_file(p("secret.raw")).unwrap();
        assert_eq!(super::external_files(&p("top.qcow2"), &mut |f| !f.ends_with("secret.raw")).unwrap(), [p("disk.img"), p("secret.raw")]);
        assert_eq!(super::external_files(&p("top.qcow2"), &mut |_| false).unwrap(), [p("disk.img")]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}

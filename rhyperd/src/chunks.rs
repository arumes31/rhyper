//! Checkpoints as chunks: a disk is cut into 1 MiB chunks, each stored once under its SHA-256 in a per-VM
//! store, and a checkpoint is a manifest listing its chunks in order. Chunks that do not change between
//! checkpoints are shared, and all-zero chunks (unused disk space) are not stored at all.
//!
//! Manifest: `RHYCHK1\n`, the disk length (u64 LE), then 32 bytes per chunk (its SHA-256, all zero for a zero chunk).
//! Crash order: chunks are written before the manifest (temp file, then rename), and a manifest is deleted before
//! the chunks only it used are swept, so a manifest never names a missing chunk.

use std::collections::HashSet;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub const CHUNK: usize = 1 << 20;
const MAGIC: &[u8; 8] = b"RHYCHK1\n";
const ZERO: [u8; 32] = [0; 32];

fn chunk_path(store: &Path, h: &[u8]) -> PathBuf { let x = crate::secret::hex(h); store.join(&x[..2]).join(x) }

/// What a save wrote: bytes of new chunks, and the disk's length.
pub struct Saved { pub new_bytes: u64, pub disk_bytes: u64 }

/// Saves `disk` as the manifest `manifest`, adding the chunks the store lacks.
pub fn save(disk: &Path, store: &Path, manifest: &Path) -> Result<Saved, String> { save_with(disk, store, manifest, &HashSet::new()) }

/// save, but chunks in `known` are not stored (replication: the replica has them already).
pub fn save_with(disk: &Path, store: &Path, manifest: &Path, known: &HashSet<[u8; 32]>) -> Result<Saved, String> {
    let mut f = fs::File::open(disk).map_err(|e| format!("{}: {e}", disk.display()))?;
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    let mut out = Vec::with_capacity(16 + (len as usize / CHUNK + 1) * 32);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&len.to_le_bytes());
    // read in batches of 64 chunks; hash and store each batch on all cores (hashing is the slow part)
    let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(16);
    let mut bufs: Vec<Vec<u8>> = (0..64).map(|_| vec![0u8; CHUNK]).collect();
    let mut new_bytes = 0;
    let mut total_read = 0u64;
    loop {
        let mut n_read = Vec::new();
        for b in bufs.iter_mut() {
            let n = read_full(&mut f, b)?;
            if n == 0 { break; }
            total_read += n as u64;
            n_read.push(n);
            if n < CHUNK { break; }
        }
        if n_read.is_empty() { break; }
        let next = std::sync::atomic::AtomicUsize::new(0);
        let results: Vec<Result<([u8; 32], u64), String>> = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..workers.min(n_read.len())).map(|_| sc.spawn(|| {
                let mut out = Vec::new();
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= n_read.len() { break out; }
                    out.push((i, store_chunk(store, &bufs[i][..n_read[i]], known)));
                }
            })).collect();
            let mut all: Vec<_> = hs.into_iter().flat_map(|h| h.join().unwrap()).collect();
            all.sort_by_key(|(i, _)| *i);
            all.into_iter().map(|(_, r)| r).collect()
        });
        for r in results { let (h, added) = r?; out.extend_from_slice(&h); new_bytes += added; }
        if *n_read.last().unwrap() < CHUNK { break; }
    }
    if total_read != len { return Err("disk size changed while reading".into()); }
    let tmp = manifest.with_extension("tmp");
    fs::File::create(&tmp).and_then(|mut m| m.write_all(&out).and_then(|_| m.sync_all()))
        .and_then(|_| fs::rename(&tmp, manifest)).map_err(|e| { let _ = fs::remove_file(&tmp); e.to_string() })?;
    Ok(Saved { new_bytes, disk_bytes: len })
}

/// Stores one chunk unless the store has it (all-zero chunks are never stored); its hash and the bytes added.
fn store_chunk(store: &Path, data: &[u8], known: &HashSet<[u8; 32]>) -> Result<([u8; 32], u64), String> {
    if data.iter().all(|&b| b == 0) { return Ok((ZERO, 0)); }
    let h: [u8; 32] = ring::digest::digest(&ring::digest::SHA256, data).as_ref().try_into().unwrap();
    let p = chunk_path(store, &h);
    if known.contains(&h) || p.exists() { return Ok((h, 0)); }
    fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    // a temp name per writer: two equal chunks of one disk may be stored at once
    let tmp = p.with_extension(format!("tmp{:?}", std::thread::current().id()).replace(|c: char| !c.is_ascii_alphanumeric(), ""));
    // synced before it is named: a later save trusts any chunk file that exists
    fs::File::create(&tmp).and_then(|mut f| f.write_all(data).and_then(|_| f.sync_all())).map_err(|e| { let _ = fs::remove_file(&tmp); format!("storing a chunk: {e}") })?;
    match fs::rename(&tmp, &p) {
        Ok(()) => Ok((h, data.len() as u64)),
        // the other writer won: same bytes
        Err(_) if p.exists() => { let _ = fs::remove_file(&tmp); Ok((h, 0)) }
        Err(e) => { let _ = fs::remove_file(&tmp); Err(format!("storing a chunk: {e}")) }
    }
}

fn read_full(f: &mut fs::File, buf: &mut [u8]) -> Result<usize, String> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) { Ok(0) => break, Ok(k) => n += k, Err(e) => return Err(e.to_string()) }
    }
    Ok(n)
}

/// The distinct stored (non-zero) chunk hashes of a manifest.
pub fn hashes(manifest: &Path) -> Result<HashSet<[u8; 32]>, String> {
    Ok(read_manifest(manifest)?.1.into_iter().filter(|h| *h != ZERO).collect())
}

/// Checks that `b` is a manifest (replication receives them) purely in memory.
pub fn check_manifest(b: &[u8]) -> Result<(), String> {
    parse_manifest(b, "manifest").map(|_| ())
}

/// A stored chunk's bytes.
pub fn read_chunk(store: &Path, h: &[u8; 32]) -> Result<Vec<u8>, String> { fs::read(chunk_path(store, h)).map_err(|e| format!("chunk {}: {e}", crate::secret::hex(h))) }

/// Stores a received chunk after checking its size (1..=CHUNK) and SHA-256 hash.
pub fn put_chunk(store: &Path, h: &[u8; 32], data: &[u8]) -> Result<(), String> {
    if data.is_empty() || data.len() > CHUNK { return Err(format!("chunk size {} out of range (1..={CHUNK})", data.len())); }
    if ring::digest::digest(&ring::digest::SHA256, data).as_ref() != h { return Err(format!("chunk {} does not match its hash", crate::secret::hex(h))); }
    store_chunk(store, data, &HashSet::new()).map(|_| ())
}

/// Whether the store holds a chunk.
pub fn has(store: &Path, h: &[u8; 32]) -> bool { chunk_path(store, h).exists() }

pub fn to_hex(h: &[u8; 32]) -> String { crate::secret::hex(h) }
pub fn from_hex(s: &str) -> Option<[u8; 32]> { crate::secret::unhex(s)?.try_into().ok() }

fn parse_manifest(b: &[u8], label: &str) -> Result<(u64, Vec<[u8; 32]>), String> {
    if b.len() < 16 || &b[..8] != MAGIC || !(b.len() - 16).is_multiple_of(32) { return Err(format!("{label}: not a checkpoint manifest")); }
    let len = u64::from_le_bytes(b[8..16].try_into().unwrap());
    let hashes: Vec<[u8; 32]> = b[16..].chunks(32).map(|c| c.try_into().unwrap()).collect();
    if hashes.len() as u64 != len.div_ceil(CHUNK as u64) { return Err(format!("{label}: manifest does not match its disk length")); }
    Ok((len, hashes))
}

/// The disk length and chunk hashes of a manifest.
fn read_manifest(manifest: &Path) -> Result<(u64, Vec<[u8; 32]>), String> {
    let b = fs::read(manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    parse_manifest(&b, &manifest.display().to_string())
}

/// Writes the disk a manifest describes to `out` (a new file), checking every chunk's length and hash.
pub fn restore(manifest: &Path, store: &Path, out: &Path) -> Result<(), String> {
    let (len, hashes) = read_manifest(manifest)?;
    let mut f = fs::File::create(out).map_err(|e| e.to_string())?;
    f.set_len(len).map_err(|e| e.to_string())?; // zero chunks are the file's zeros
    for (i, h) in hashes.iter().enumerate() {
        if *h == ZERO { continue; }
        let expected = (len - i as u64 * CHUNK as u64).min(CHUNK as u64) as usize;
        let data = fs::read(chunk_path(store, h)).map_err(|e| format!("chunk {} of the checkpoint: {e}", crate::secret::hex(h)))?;
        if data.len() != expected { return Err(format!("chunk {} has wrong size ({} != {expected})", crate::secret::hex(h), data.len())); }
        if ring::digest::digest(&ring::digest::SHA256, &data).as_ref() != h { return Err(format!("chunk {} is damaged", crate::secret::hex(h))); }
        f.seek(SeekFrom::Start(i as u64 * CHUNK as u64)).and_then(|_| f.write_all(&data)).map_err(|e| e.to_string())?;
    }
    f.sync_all().map_err(|e| e.to_string())
}

/// Deletes the chunks no manifest in `manifests` uses, and stale temp files. Returns the bytes freed.
pub fn sweep(store: &Path, manifests: &[PathBuf]) -> Result<u64, String> {
    let mut keep = HashSet::new();
    for m in manifests { keep.extend(read_manifest(m)?.1.into_iter().filter(|h| *h != ZERO).map(|h| crate::secret::hex(&h))); }
    let mut freed = 0;
    for d in fs::read_dir(store).into_iter().flatten().flatten() {
        for e in fs::read_dir(d.path()).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if !keep.contains(&n) {
                let sz = e.metadata().map(|m| m.len()).unwrap_or(0);
                if fs::remove_file(e.path()).is_ok() { freed += sz; }
            }
        }
        let _ = fs::remove_dir(d.path()); // only when empty
    }
    Ok(freed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(n: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("rhyper-chunks-{n}-{}", std::process::id())); let _ = fs::remove_dir_all(&d); fs::create_dir_all(&d).unwrap(); d }

    #[test]
    fn save_dedup_restore_sweep() {
        let d = tmp("a");
        let (disk, store) = (d.join("disk.vhd"), d.join("chunks"));
        // 5.5 chunks: data, zeros, data, zeros, data, half a chunk of data
        let mut v = vec![0u8; CHUNK * 5 + CHUNK / 2];
        v[..CHUNK].fill(1); v[2 * CHUNK..3 * CHUNK].fill(2); v[4 * CHUNK..].fill(3);
        fs::write(&disk, &v).unwrap();
        let s1 = save(&disk, &store, &d.join("a.chunks")).unwrap();
        assert_eq!((s1.disk_bytes, s1.new_bytes), (v.len() as u64, (3 * CHUNK + CHUNK / 2) as u64), "zero chunks are not stored");
        // one byte changes: only its chunk is new
        v[2 * CHUNK + 7] = 9;
        fs::write(&disk, &v).unwrap();
        let s2 = save(&disk, &store, &d.join("b.chunks")).unwrap();
        assert_eq!(s2.new_bytes, CHUNK as u64);
        // deleting the first leaves the second whole, byte for byte
        fs::remove_file(d.join("a.chunks")).unwrap();
        let freed = sweep(&store, &[d.join("b.chunks")]).unwrap();
        assert_eq!(freed, CHUNK as u64, "only the chunk a alone used goes");
        restore(&d.join("b.chunks"), &store, &d.join("out")).unwrap();
        assert_eq!(fs::read(d.join("out")).unwrap(), v);
        // a damaged chunk or wrong-sized chunk is refused
        let h = read_manifest(&d.join("b.chunks")).unwrap().1[0];
        fs::write(chunk_path(&store, &h), b"bad").unwrap();
        assert!(restore(&d.join("b.chunks"), &store, &d.join("out2")).unwrap_err().contains("wrong size"));
        assert!(read_manifest(&disk).is_err(), "a disk is no manifest");
        // replication: known chunks are not stored; a received chunk must match its hash and size
        let st2 = d.join("st2");
        let known = hashes(&d.join("b.chunks")).unwrap();
        assert_eq!(save_with(&disk, &st2, &d.join("c.chunks"), &known).unwrap().new_bytes, 0);
        let h = *known.iter().next().unwrap();
        assert!(put_chunk(&st2, &h, b"other bytes").is_err());
        assert!(put_chunk(&st2, &ZERO, &[]).is_err(), "empty chunk rejected");
        assert!(put_chunk(&st2, &ZERO, &vec![0u8; CHUNK + 1]).is_err(), "oversized chunk rejected");
        assert_eq!(from_hex(&to_hex(&h)), Some(h));
        let mb = format!("a{}b", "é".repeat(31));
        assert_eq!(mb.len(), 64);
        assert_eq!(from_hex(&mb), None, "multibyte UTF-8 must not panic");
        assert!(check_manifest(&fs::read(d.join("c.chunks")).unwrap()).is_ok() && check_manifest(b"junk").is_err());
        let _ = fs::remove_dir_all(&d);
    }
}

//! Replication of a VM's disk to another rhyper node (like Hyper-V Replica), with manual failover.
//!
//! The source cuts the disk into chunks (chunks.rs) every interval, sends the chunks the replica lacks over the
//! node link (TLS, see node.rs) and then the manifest and VM configuration. The replica keeps only the chunks of
//! the last complete sync and builds the disk from them at failover. Source side: `replication.json` in the VM's
//! folder. Replica side: `replica.json` (a replica never starts by itself: vm_start refuses it).

use crate::vm::{Store, VmConfig};
use base64::Engine;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const CONF: &str = "replication.json";
pub const REPLICA: &str = "replica.json";
const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
fn read_json(p: &Path) -> Option<Value> { fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok()) }
fn rdir(store: &Store, name: &str) -> PathBuf { store.vm_dir(name).join("replica") }

/// The node this VM is a replica of, when it is one (fails closed if replica.json exists but is unreadable/corrupt).
pub fn replica_of(store: &Store, name: &str) -> Option<String> {
    let p = store.vm_dir(name).join(REPLICA);
    if !p.exists() { return None; }
    Some(read_json(&p).and_then(|v| v["source"].as_str().map(str::to_string)).unwrap_or_default())
}

/// For vm_list: replication settings and state (source), or the replica's source.
pub fn status(store: &Store, name: &str) -> Value {
    json!({ "replication": read_json(&store.vm_dir(name).join(CONF)), "replica_of": replica_of(store, name) })
}

pub fn call(store: &Store, tool: &str, a: &Value) -> Option<Result<String, String>> {
    let s = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_string).ok_or(format!("missing argument: {k}"));
    Some(match tool {
        "vm_replicate" => (|| {
            let name = s("name")?;
            let vm = store.load(&name)?;
            let conf = store.vm_dir(&name).join(CONF);
            match s("op")?.as_str() {
                "enable" => {
                    if vm.disk.is_none() { return Err(format!("{name} has no disk to replicate")); }
                    if replica_of(store, &name).is_some() { return Err(format!("{name} is a replica; fail over to it first")); }
                    let node = s("target")?;
                    crate::node::get(&node)?;
                    let interval = a.get("interval_min").and_then(Value::as_u64).unwrap_or(15);
                    if !(1..=1440).contains(&interval) { return Err("interval_min: 1 to 1440".into()); }
                    crate::write_atomic(&conf, json!({ "node": node, "interval_min": interval }).to_string().as_bytes()).map_err(|e| e.to_string())?;
                    Ok(format!("{name} replicates to {node} every {interval} min; the first sync runs within a minute (or run op now)"))
                }
                "disable" => {
                    fs::remove_file(&conf).map_err(|_| format!("{name} is not replicated"))?;
                    let _ = fs::remove_dir_all(rdir(store, &name));
                    Ok(format!("replication of {name} disabled (the replica on the other node is kept)"))
                }
                "now" => sync(store, &name),
                "status" => Ok(status(store, &name).to_string()),
                o => Err(format!("unknown op {o}")),
            }
        })(),
        "vm_failover" => (|| {
            let name = s("name")?;
            match s("op")?.as_str() {
                // on the source: shut down cleanly, last sync, start on the replica; this VM becomes its replica
                "planned" => {
                    let conf = read_json(&store.vm_dir(&name).join(CONF)).ok_or(format!("{name} is not replicated"))?;
                    let node = conf["node"].as_str().unwrap_or("").to_string();
                    if crate::vm::running(&name) { store.shutdown(&name, std::time::Duration::from_secs(300))?; }
                    sync(store, &name)?;
                    // this copy stops being startable before the other one starts: never both
                    let mut vm = store.load(&name)?;
                    let auto = vm.settings.auto_start;
                    vm.settings.auto_start = false;
                    store.save(&vm)?;
                    crate::write_atomic(&store.vm_dir(&name).join(REPLICA), json!({ "source": node }).to_string().as_bytes()).map_err(|e| e.to_string())?;
                    let r = match crate::node::forward(&node, "replica_receive", &json!({ "op": "activate", "name": name, "start": true })) {
                        Ok(r) => r,
                        Err(e) => {
                            // taken back only when the node says the VM is still a replica there (not started)
                            let still = crate::node::forward(&node, "vm_replicate", &json!({ "name": name, "op": "status" })).ok()
                                .and_then(|s| serde_json::from_str::<Value>(&s).ok()).is_some_and(|v| v["replica_of"].is_string());
                            if !still { return Err(format!("failover of {name} to {node}: {e}; it may run there: this copy stays a replica (check {node}; run vm_start or vm_failover unplanned there if needed)")); }
                            let _ = fs::remove_file(store.vm_dir(&name).join(REPLICA));
                            vm.settings.auto_start = auto;
                            let _ = store.save(&vm);
                            return Err(format!("failover of {name} to {node}: {e}; {name} stays here"));
                        }
                    };
                    let _ = fs::remove_file(store.vm_dir(&name).join(CONF));
                    let _ = fs::remove_dir_all(rdir(store, &name));
                    Ok(format!("{name} failed over to {node} ({r}); here it is now a replica: replicate it back from {node} with vm_replicate"))
                }
                // on the replica: start the last copy that arrived
                "unplanned" => activate(store, &name, true),
                o => Err(format!("unknown op {o}")),
            }
        })(),
        "replica_receive" => receive(store, a),
        _ => return None,
    })
}

/// One sync: chunk the disk (a running VM pauses while it is read), send what the replica lacks, then commit.
pub fn sync(store: &Store, name: &str) -> Result<String, String> {
    let conf_path = store.vm_dir(name).join(CONF);
    let mut conf = read_json(&conf_path).ok_or(format!("{name} is not replicated"))?;
    let r = sync_once(store, name, conf["node"].as_str().unwrap_or(""));
    conf["last_try"] = now().into();
    match &r {
        // a VM that did not resume after its disk was read is an error to see, though the sync worked
        Ok((b, note)) => { conf["last_ok"] = now().into(); conf["last_bytes"] = (*b).into(); conf["last_error"] = if note.is_empty() { Value::Null } else { note.clone().into() }; }
        Err(e) => conf["last_error"] = e.clone().into(),
    }
    let _ = crate::write_atomic(&conf_path, conf.to_string().as_bytes());
    if let Ok((_, note)) = &r { if !note.is_empty() { crate::host::event(true, &format!("VM {name}: replication{note}")); } }
    r.map(|(b, note)| format!("{name} synced: {} MB sent{note}", b.div_ceil(1 << 20)))
}

fn sync_once(store: &Store, name: &str, node: &str) -> Result<(u64, String), String> {
    let vm = store.load(name)?;
    let disk = vm.disk.clone().ok_or(format!("{name} has no disk"))?;
    let rd = rdir(store, name);
    let (chunks, next, last) = (rd.join("chunks"), rd.join("next.chunks"), rd.join("last.chunks"));
    fs::create_dir_all(&chunks).map_err(|e| e.to_string())?;
    // chunks the replica got last time are not stored here again (this side keeps only what is unsent)
    let known = if last.exists() { crate::chunks::hashes(&last)? } else { HashSet::new() };
    let save = || crate::chunks::save_with(Path::new(&disk), &chunks, &next, &known).map(|_| ());
    let note = if crate::vm::running(name) { store.live_copy(&vm, &disk, &next, save, || Ok(()))? } else { save()?; String::new() };
    let all: Vec<[u8; 32]> = crate::chunks::hashes(&next)?.into_iter().collect();
    let mut missing = Vec::new();
    for batch in all.chunks(4096) {
        let r = crate::node::forward(node, "replica_receive", &json!({ "op": "missing", "name": name, "hashes": batch.iter().map(crate::chunks::to_hex).collect::<Vec<_>>() }))?;
        let v: Vec<String> = serde_json::from_str(&r).map_err(|e| format!("replica answered: {e}"))?;
        missing.extend(v.iter().filter_map(|h| crate::chunks::from_hex(h)));
    }
    let mut sent = 0u64;
    // 4 chunks: 5.6 MB of base64, under the daemon's 8 MiB request limit
    for batch in missing.chunks(4) {
        let mut items = Vec::new();
        for h in batch {
            let Ok(data) = crate::chunks::read_chunk(&chunks, h) else {
                // the replica lost a chunk it had: the next sync sends the whole disk
                let _ = fs::remove_file(&last);
                return Err("the replica is missing chunks it had; the next sync sends the whole disk".into());
            };
            sent += data.len() as u64;
            items.push(json!([crate::chunks::to_hex(h), B64.encode(&data)]));
        }
        crate::node::forward(node, "replica_receive", &json!({ "op": "put", "name": name, "chunks": items }))?;
    }
    let mut cfg = serde_json::to_value(&vm).map_err(|e| e.to_string())?;
    if let Some(o) = cfg.as_object_mut() { o.remove("pid"); o.remove("run"); }
    // send the unsealed 32-byte Ed25519 seed over the TLS 1.3 link: raw DPAPI ciphertext cannot unseal on another host
    let key = crate::secret::read(&store.vm_dir(name).join("agent.key")).ok().map(|k| B64.encode(&*k));
    let source = std::env::var("COMPUTERNAME").unwrap_or_default();
    crate::node::forward(node, "replica_receive", &json!({ "op": "commit", "name": name, "manifest": B64.encode(fs::read(&next).map_err(|e| e.to_string())?), "config": cfg, "agent_key": key, "from": source }))?;
    fs::rename(&next, &last).map_err(|e| e.to_string())?;
    // all sent: nothing needs to stay here
    let _ = crate::chunks::sweep(&chunks, &[]);
    Ok((sent, note))
}

/// The replica side of a sync, and failover (activate).
fn receive(store: &Store, a: &Value) -> Result<String, String> {
    let name = a.get("name").and_then(Value::as_str).ok_or("missing argument: name")?.to_string();
    crate::vm::valid_name(&name)?;
    let dir = store.vm_dir(&name);
    let chunks = dir.join("replica").join("chunks");
    // never written over a VM of this node that is not a replica
    if store.exists(&name) && !dir.join(REPLICA).exists() { return Err(format!("{name} exists on this node and is not a replica of it")); }
    // nor into a folder of that name that is something else (a library, a deleted VM's leftovers)
    if dir.exists() && !dir.join(REPLICA).exists() && !dir.join("replica").exists() { return Err(format!("{} exists on this node and is not a replica's folder", dir.display())); }
    let op = a.get("op").and_then(Value::as_str).unwrap_or("");
    if op != "activate" && crate::vm::running(&name) { return Err(format!("{name} is running here")); }
    match op {
        "missing" => {
            let hs = a.get("hashes").and_then(Value::as_array).ok_or("missing argument: hashes")?;
            let v: Vec<&str> = hs.iter().filter_map(Value::as_str).filter(|h| crate::chunks::from_hex(h).is_none_or(|h| !crate::chunks::has(&chunks, &h))).collect();
            Ok(serde_json::to_string(&v).unwrap())
        }
        "put" => {
            for it in a.get("chunks").and_then(Value::as_array).ok_or("missing argument: chunks")? {
                let h = it[0].as_str().and_then(crate::chunks::from_hex).ok_or("bad chunk hash")?;
                let data = B64.decode(it[1].as_str().unwrap_or("")).map_err(|e| e.to_string())?;
                fs::create_dir_all(&chunks).map_err(|e| e.to_string())?;
                crate::chunks::put_chunk(&chunks, &h, &data)?;
            }
            Ok("ok".into())
        }
        "commit" => {
            let m = B64.decode(a.get("manifest").and_then(Value::as_str).ok_or("missing argument: manifest")?).map_err(|e| e.to_string())?;
            crate::chunks::check_manifest(&m)?;
            // a generation (manifest, configuration, agent key) is staged whole, then swapped in by renames: a
            // failover never mixes one sync's disk with another's configuration or key
            let rep = dir.join("replica");
            let stage = rep.join("gen.tmp");
            let _ = fs::remove_dir_all(&stage);
            fs::create_dir_all(&stage).and_then(|_| fs::create_dir_all(&chunks)).map_err(|e| e.to_string())?;
            let manifest = stage.join("latest.chunks");
            fs::write(&manifest, &m).map_err(|e| e.to_string())?;
            if let Some(h) = crate::chunks::hashes(&manifest)?.into_iter().find(|h| !crate::chunks::has(&chunks, h)) {
                let _ = fs::remove_dir_all(&stage);
                return Err(format!("chunk {} was not sent", crate::chunks::to_hex(&h)));
            }
            let mut vm: VmConfig = serde_json::from_value(a.get("config").cloned().ok_or("missing argument: config")?).map_err(|e| format!("config: {e}"))?;
            vm.name = name.clone();
            // the disk is always disk.<ext> in this VM's folder: a sent name never picks the file
            let ext = vm.disk.as_deref().and_then(|d| Path::new(d).extension()).and_then(|x| x.to_str()).filter(|x| x.len() <= 8 && x.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or("img").to_string();
            if vm.disk.is_none() { return Err("config has no disk".into()); }
            vm.disk = Some(dir.join(format!("disk.{ext}")).display().to_string());
            // files of this node the replica would use follow the rules for remote clients: in the store or a remote root
            let roots = crate::mcp::remote_roots(store);
            for p in [&vm.kernel, &vm.initrd].into_iter().flatten() { crate::mcp::remote_path_ok(p, &roots).map_err(|e| format!("replica of {name}: {e}"))?; }
            if !vm.settings.crash_dump_path.is_empty() {
                crate::mcp::remote_path_ok(&vm.settings.crash_dump_path, &roots).map_err(|e| format!("replica of {name}: crash_dump_path: {e}"))?;
            }
            vm.pid = None;
            vm.run = None;
            vm.settings.auto_start = false;
            // ISOs and data disks of the source that this node lacks or that escape allowed roots are left out
            vm.settings.drives.retain(|d| !d.path.contains(',') && Path::new(&d.path).exists() && crate::mcp::remote_path_ok(&d.path, &roots).is_ok());
            for d in &vm.settings.drives {
                let mut bad = None;
                let _ = crate::disk::external_files(&d.path, &mut |f| {
                    bad = crate::mcp::remote_path_ok(f, &roots).err().or_else(|| (!Path::new(f).is_file()).then(|| format!("{f} is not a file")));
                    bad.is_none()
                });
                if let Some(e) = bad { return Err(format!("replica of {name}: drive {} refers to another file: {e}", d.path)); }
            }
            if !(1..=64).contains(&vm.cpus) { return Err(format!("replica of {name}: cpus must be 1-64")); }
            crate::vm::memory_ok(vm.memory_mb, vm.settings.max_memory_mb).map_err(|e| format!("replica of {name}: {e}"))?;
            vm.settings.validate_with(vm.kernel.is_some(), false).map_err(|e| format!("replica of {name}: {e}"))?;
            let staged = fs::write(stage.join("vm.json"), serde_json::to_string(&vm).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())
                .and_then(|_| match a.get("agent_key").and_then(Value::as_str) {
                    Some(k) => {
                        let raw = zeroize::Zeroizing::new(B64.decode(k).map_err(|e| e.to_string())?);
                        if raw.len() != 32 { return Err("agent_key must be 32 bytes".into()); }
                        crate::secret::write(&stage.join("agent.key"), &raw)
                    }
                    None => Ok(()),
                });
            if let Err(e) = staged { let _ = fs::remove_dir_all(&stage); return Err(e); }
            let (gen, old) = (rep.join("gen"), rep.join("gen.old"));
            let _ = fs::remove_dir_all(&old);
            if gen.exists() { fs::rename(&gen, &old).map_err(|e| e.to_string())?; }
            fs::rename(&stage, &gen).map_err(|e| e.to_string())?;
            let _ = fs::remove_dir_all(&old);
            crate::write_atomic(&dir.join(REPLICA), json!({ "source": a.get("from").and_then(Value::as_str).unwrap_or(""), "synced": now() }).to_string().as_bytes()).map_err(|e| e.to_string())?;
            // the VM as vm_list shows it; failover applies the generation again
            store.save(&vm)?;
            crate::chunks::sweep(&chunks, &[gen.join("latest.chunks")])?;
            Ok(format!("replica of {name} updated"))
        }
        "activate" => activate(store, &name, a.get("start").and_then(Value::as_bool).unwrap_or(true)),
        o => Err(format!("unknown op {o}")),
    }
}

/// Failover on the replica: builds the disk from the last complete sync, and the VM is a normal one from then on.
fn activate(store: &Store, name: &str, start: bool) -> Result<String, String> {
    let dir = store.vm_dir(name);
    if !dir.join(REPLICA).exists() { return Err(format!("{name} is not a replica on this node")); }
    // the last generation swapped in (gen.old when a swap was cut off between its renames)
    let gen = ["gen", "gen.old"].iter().map(|g| dir.join("replica").join(g)).find(|g| g.join("latest.chunks").exists())
        .ok_or(format!("{name}: no complete sync arrived yet"))?;
    let latest = gen.join("latest.chunks");
    let vm: VmConfig = serde_json::from_str(&fs::read_to_string(gen.join("vm.json")).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if vm.name != name { return Err("replica generation is for another VM".into()); }
    store.save(&vm)?;
    match crate::secret::read(&gen.join("agent.key")) {
        Ok(k) => crate::secret::write(&dir.join("agent.key"), &k)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => { let _ = fs::remove_file(dir.join("agent.key")); }
        Err(e) => return Err(format!("replica agent key: {e}")),
    }
    store.rebuild_agent_initrd(&vm)?;
    let disk = vm.disk.clone().ok_or("replica has no disk")?;
    let tmp = PathBuf::from(format!("{disk}.restoring"));
    crate::chunks::restore(&latest, &dir.join("replica").join("chunks"), &tmp).and_then(|_| fs::rename(&tmp, &disk).map_err(|e| e.to_string()))
        .inspect_err(|_| { let _ = fs::remove_file(&tmp); })?;
    fs::remove_file(dir.join(REPLICA)).map_err(|e| e.to_string())?;
    let _ = fs::remove_dir_all(dir.join("replica"));
    if !start { return Ok(format!("{name} is active here")); }
    store.start(name, false).map(|pid| format!("{name} started from its replica (openvmm pid {pid})"))
}

/// Runs due syncs: each replicated VM every interval_min, under its operation lock, in bounded parallel workers
/// so one slow initial sync never starves other VMs.
pub fn scheduler(store: std::sync::Arc<Store>) {
    std::thread::spawn(move || {
        let active = std::sync::Arc::new(std::sync::Mutex::new(HashSet::<String>::new()));
        loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
            for (vm, _) in store.list() {
                let Some(c) = read_json(&store.vm_dir(&vm.name).join(CONF)) else { continue };
                let due = c["last_try"].as_u64().unwrap_or(0) + c["interval_min"].as_u64().unwrap_or(15) * 60 <= now();
                if !due { continue; }
                {
                    let mut g = crate::vm::lock(&active);
                    if g.len() >= 4 || !g.insert(vm.name.clone()) { continue; }
                }
                let (st, act, vname) = (store.clone(), active.clone(), vm.name);
                std::thread::spawn(move || {
                    let l = crate::vm::op_lock(&vname);
                    let _g = crate::vm::lock(&l);
                    // re-check after acquiring op_lock: user may have disabled or run `op: now` meanwhile
                    let still_due = read_json(&st.vm_dir(&vname).join(CONF))
                        .is_some_and(|c| c["last_try"].as_u64().unwrap_or(0) + c["interval_min"].as_u64().unwrap_or(15) * 60 <= now());
                    if still_due {
                        if let Err(e) = sync(&st, &vname) { crate::host::event(true, &format!("VM {vname}: replication: {e}")); }
                    }
                    crate::vm::lock(&act).remove(&vname);
                });
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receive_validates_config_seals_key_and_fails_closed() {
        let d = std::env::temp_dir().join(format!("rhyper-rep-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let store = Store { root: d.clone(), openvmm: d.join("openvmm.exe") };
        let disk_src = d.join("src.raw");
        let data = vec![7u8; 4096];
        fs::write(&disk_src, &data).unwrap();
        let mpath = d.join("m.chunks");
        let cdir = d.join("c");
        crate::chunks::save(&disk_src, &cdir, &mpath).unwrap();
        let hs = crate::chunks::hashes(&mpath).unwrap();
        for h in &hs {
            let b = crate::chunks::read_chunk(&cdir, h).unwrap();
            receive(&store, &json!({ "op": "put", "name": "r1", "chunks": [[crate::chunks::to_hex(h), B64.encode(b)]] })).unwrap();
        }
        let manifest = B64.encode(fs::read(&mpath).unwrap());
        let cfg = json!({ "name": "r1", "cpus": 1, "memory_mb": 512, "disk": "C:\\src\\disk.raw" });
        // crash_dump_path outside allowed roots is rejected
        let mut bad_cfg = cfg.clone();
        bad_cfg["crash_dump_path"] = json!(r"C:\Windows\Temp\dump.vmrs");
        assert!(receive(&store, &json!({ "op": "commit", "name": "r1", "manifest": manifest, "config": bad_cfg })).is_err());
        // valid commit seals agent_key with DPAPI for this account
        let seed = [42u8; 32];
        receive(&store, &json!({ "op": "commit", "name": "r1", "manifest": manifest, "config": cfg, "agent_key": B64.encode(seed), "from": "src-host" })).unwrap();
        let sealed = fs::read(store.vm_dir("r1").join("replica/gen/agent.key")).unwrap();
        assert!(sealed.starts_with(crate::secret::MAGIC_USER));
        assert_eq!(*crate::secret::read(&store.vm_dir("r1").join("replica/gen/agent.key")).unwrap(), seed);
        // activate from gen succeeds and leaves sealed agent.key in VM dir
        activate(&store, "r1", false).unwrap();
        assert_eq!(*crate::secret::read(&store.vm_dir("r1").join("agent.key")).unwrap(), seed);
        assert_eq!(fs::read(store.vm_dir("r1").join("disk.raw")).unwrap(), data);
        assert!(replica_of(&store, "r1").is_none());
        // corrupt replica.json fails closed
        fs::write(store.vm_dir("r1").join(REPLICA), b"{bad").unwrap();
        assert!(replica_of(&store, "r1").is_some());
        let _ = fs::remove_dir_all(&d);
    }
}

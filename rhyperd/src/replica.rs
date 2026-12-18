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

/// The node this VM is a replica of, when it is one.
pub fn replica_of(store: &Store, name: &str) -> Option<String> {
    read_json(&store.vm_dir(name).join(REPLICA)).map(|v| v["source"].as_str().unwrap_or("").to_string())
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
                    fs::write(&conf, json!({ "node": node, "interval_min": interval }).to_string()).map_err(|e| e.to_string())?;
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
                    let r = crate::node::forward(&node, "replica_receive", &json!({ "op": "activate", "name": name, "start": true }))?;
                    let mut vm = store.load(&name)?;
                    vm.settings.auto_start = false;
                    store.save(&vm)?;
                    fs::write(store.vm_dir(&name).join(REPLICA), json!({ "source": node }).to_string()).map_err(|e| e.to_string())?;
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
        Ok(b) => { conf["last_ok"] = now().into(); conf["last_bytes"] = (*b).into(); conf["last_error"] = Value::Null; }
        Err(e) => conf["last_error"] = e.clone().into(),
    }
    let _ = fs::write(&conf_path, conf.to_string());
    r.map(|b| format!("{name} synced: {} MB sent", b.div_ceil(1 << 20)))
}

fn sync_once(store: &Store, name: &str, node: &str) -> Result<u64, String> {
    let vm = store.load(name)?;
    let disk = vm.disk.clone().ok_or(format!("{name} has no disk"))?;
    let rd = rdir(store, name);
    let (chunks, next, last) = (rd.join("chunks"), rd.join("next.chunks"), rd.join("last.chunks"));
    fs::create_dir_all(&chunks).map_err(|e| e.to_string())?;
    // chunks the replica got last time are not stored here again (this side keeps only what is unsent)
    let known = if last.exists() { crate::chunks::hashes(&last)? } else { HashSet::new() };
    let save = || crate::chunks::save_with(Path::new(&disk), &chunks, &next, &known).map(|_| ());
    if crate::vm::running(name) { store.live_copy(&vm, &disk, &next, save, || Ok(()))?; } else { save()?; }
    let all: Vec<[u8; 32]> = crate::chunks::hashes(&next)?.into_iter().collect();
    let mut missing = Vec::new();
    for batch in all.chunks(4096) {
        let r = crate::node::forward(node, "replica_receive", &json!({ "op": "missing", "name": name, "hashes": batch.iter().map(crate::chunks::to_hex).collect::<Vec<_>>() }))?;
        let v: Vec<String> = serde_json::from_str(&r).map_err(|e| format!("replica answered: {e}"))?;
        missing.extend(v.iter().filter_map(|h| crate::chunks::from_hex(h)));
    }
    let mut sent = 0u64;
    for batch in missing.chunks(8) {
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
    let key = fs::read(store.vm_dir(name).join("agent.key")).ok().map(|k| B64.encode(k));
    let source = std::env::var("COMPUTERNAME").unwrap_or_default();
    crate::node::forward(node, "replica_receive", &json!({ "op": "commit", "name": name, "manifest": B64.encode(fs::read(&next).map_err(|e| e.to_string())?), "config": cfg, "agent_key": key, "from": source }))?;
    fs::rename(&next, &last).map_err(|e| e.to_string())?;
    // all sent: nothing needs to stay here
    let _ = crate::chunks::sweep(&chunks, &[]);
    Ok(sent)
}

/// The replica side of a sync, and failover (activate).
fn receive(store: &Store, a: &Value) -> Result<String, String> {
    let name = a.get("name").and_then(Value::as_str).ok_or("missing argument: name")?.to_string();
    crate::vm::valid_name(&name)?;
    let dir = store.vm_dir(&name);
    let chunks = dir.join("replica").join("chunks");
    // never written over a VM of this node that is not a replica
    if store.exists(&name) && !dir.join(REPLICA).exists() { return Err(format!("{name} exists on this node and is not a replica of it")); }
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
            let latest = dir.join("replica").join("latest.chunks");
            let tmp = latest.with_extension("tmp");
            fs::create_dir_all(&chunks).map_err(|e| e.to_string())?;
            fs::write(&tmp, &m).map_err(|e| e.to_string())?;
            if let Some(h) = crate::chunks::hashes(&tmp)?.into_iter().find(|h| !crate::chunks::has(&chunks, h)) {
                let _ = fs::remove_file(&tmp);
                return Err(format!("chunk {} was not sent", crate::chunks::to_hex(&h)));
            }
            let mut vm: VmConfig = serde_json::from_value(a.get("config").cloned().ok_or("missing argument: config")?).map_err(|e| format!("config: {e}"))?;
            vm.name = name.clone();
            let file = vm.disk.as_deref().and_then(|d| Path::new(d).file_name()).map(|f| f.to_owned()).ok_or("config has no disk")?;
            vm.disk = Some(dir.join(file).display().to_string());
            vm.pid = None;
            vm.run = None;
            vm.settings.auto_start = false;
            // ISOs and data disks of the source that this node lacks are left out
            vm.settings.drives.retain(|d| Path::new(&d.path).exists());
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            fs::write(dir.join(REPLICA), json!({ "source": a.get("from").and_then(Value::as_str).unwrap_or(""), "synced": now() }).to_string()).map_err(|e| e.to_string())?;
            store.save(&vm)?;
            if let Some(k) = a.get("agent_key").and_then(Value::as_str) { fs::write(dir.join("agent.key"), B64.decode(k).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?; }
            store.rebuild_agent_initrd(&vm)?;
            fs::rename(&tmp, &latest).map_err(|e| e.to_string())?;
            crate::chunks::sweep(&chunks, &[latest])?;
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
    let latest = dir.join("replica").join("latest.chunks");
    if !latest.exists() { return Err(format!("{name}: no complete sync arrived yet")); }
    let vm = store.load(name)?;
    let disk = vm.disk.clone().ok_or("replica has no disk")?;
    let tmp = PathBuf::from(format!("{disk}.restoring"));
    crate::chunks::restore(&latest, &dir.join("replica").join("chunks"), &tmp).and_then(|_| fs::rename(&tmp, &disk).map_err(|e| e.to_string()))
        .inspect_err(|_| { let _ = fs::remove_file(&tmp); })?;
    fs::remove_file(dir.join(REPLICA)).map_err(|e| e.to_string())?;
    let _ = fs::remove_dir_all(dir.join("replica"));
    if !start { return Ok(format!("{name} is active here")); }
    store.start(name, false).map(|pid| format!("{name} started from its replica (openvmm pid {pid})"))
}

/// Runs due syncs: each replicated VM every interval_min, under its operation lock.
pub fn scheduler(store: std::sync::Arc<Store>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(60));
        for (vm, _) in store.list() {
            let Some(c) = read_json(&store.vm_dir(&vm.name).join(CONF)) else { continue };
            let due = c["last_try"].as_u64().unwrap_or(0) + c["interval_min"].as_u64().unwrap_or(15) * 60 <= now();
            if !due { continue; }
            let l = crate::vm::op_lock(&vm.name);
            let _g = crate::vm::lock(&l);
            if let Err(e) = sync(&store, &vm.name) { crate::host::event(true, &format!("VM {}: replication: {e}", vm.name)); }
        }
    });
}

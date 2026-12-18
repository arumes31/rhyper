//! A small DHCPv4 server for nat and internal switches: HNS's DHCP serves only HNS endpoints, not the
//! raw switch ports OpenVMM uses. One thread per switch, bound to the host vNIC (.1) on port 67,
//! hands out .100-.199 with the gateway and DNS at .1. A DISCOVER gets an offer held in memory for a
//! minute; only a REQUEST makes a lease, which lasts a day (renewed by each REQUEST) and is kept per switch.
//! Leases live in memory and are written to dhcp-<id>.json when they change, not read per packet.
//! A host firewall that blocks inbound traffic from 0.0.0.0 (Tailscale's does) drops the DISCOVER.

use crate::daemon::runtime_dir;
use crate::switch::Switch;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::{Ipv4Addr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

static RUNNING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

const LEASE_S: u64 = 86_400;
const OFFER_S: u64 = 60;

/// A lease file entry: an address, and when it expires (unix seconds). Files from older versions hold
/// only the address; those leases count as fresh until their next renewal.
#[derive(Serialize, Deserialize, Clone)]
#[serde(untagged)]
enum Entry { Old(String), Lease { ip: String, expires: u64 } }

/// One switch's leases (MAC, aa-bb-cc-dd-ee-ff upper case, to address and expiry) and pending offers.
#[derive(Default)]
struct Table { leases: BTreeMap<String, (String, u64)>, offers: HashMap<String, (String, u64)> }

/// The tables by lease file, loaded on first use.
static TABLES: Mutex<Option<HashMap<PathBuf, Table>>> = Mutex::new(None);

fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

fn leases_file(id: &str) -> PathBuf { runtime_dir().join(format!("dhcp-{id}.json")) }

fn with_table<T>(file: &Path, f: impl FnOnce(&mut Table) -> T) -> T {
    let mut g = TABLES.lock().unwrap_or_else(|e| e.into_inner());
    let t = g.get_or_insert_with(HashMap::new).entry(file.to_path_buf()).or_insert_with(|| {
        let disk: BTreeMap<String, Entry> = std::fs::read_to_string(file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let leases = disk.into_iter().map(|(m, e)| match e { Entry::Old(ip) => (m, (ip, now() + LEASE_S)), Entry::Lease { ip, expires } => (m, (ip, expires)) }).collect();
        Table { leases, offers: HashMap::new() }
    });
    f(t)
}

fn save(file: &Path, t: &Table) {
    let disk: BTreeMap<&String, Entry> = t.leases.iter().map(|(m, (ip, e))| (m, Entry::Lease { ip: ip.clone(), expires: *e })).collect();
    if let Err(e) = crate::write_atomic(file, serde_json::to_string_pretty(&disk).unwrap_or_default().as_bytes()) {
        crate::host::event(true, &format!("DHCP: cannot save leases to {}: {e}", file.display()));
    }
}

/// Current (unexpired) leases: MAC to IPv4 address.
fn leases_at(file: &Path) -> BTreeMap<String, String> {
    let t = now();
    with_table(file, |tb| tb.leases.iter().filter(|(_, (_, e))| *e > t).map(|(m, (ip, _))| (m.clone(), ip.clone())).collect())
}

pub fn leases(id: &str) -> BTreeMap<String, String> { leases_at(&leases_file(id)) }

pub fn forget(id: &str) {
    let f = leases_file(id);
    TABLES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).remove(&f);
    let _ = std::fs::remove_file(f);
}

/// The leased address of `mac` on any switch.
pub fn lease_of(mac: &str) -> Option<String> {
    let mac = mac.to_uppercase();
    crate::switch::list().iter().find_map(|s| leases(&s.id).get(&mac).cloned())
}

fn prefix(s: &Switch) -> String { s.subnet.split('/').next().unwrap_or("").rsplit_once('.').map(|(a, _)| a.to_string()).unwrap_or_default() }

/// Starts the server for a nat or internal switch unless it runs; it stops when the switch is deleted.
pub fn ensure(s: &Switch) {
    if !matches!(s.kind.as_str(), "nat" | "internal") { return; }
    if !RUNNING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(s.id.clone()) { return; }
    let s = s.clone();
    std::thread::spawn(move || {
        let alive = || crate::switch::list().iter().any(|x| x.id == s.id);
        let gw = format!("{}.1", prefix(&s));
        // the host vNIC address appears a moment after the switch
        let sock = loop {
            if !alive() { break None; }
            match UdpSocket::bind(format!("{gw}:67")) { Ok(k) => break Some(k), Err(_) => std::thread::sleep(Duration::from_secs(1)) }
        };
        if let Some(sock) = sock {
            if let Err(e) = sock.set_broadcast(true) { crate::host::event(true, &format!("switch {}: DHCP broadcast: {e}", s.name)); }
            let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
            crate::host::event(false, &format!("switch {}: DHCP server on {gw}:67", s.name));
            let (file, mut buf) = (leases_file(&s.id), [0u8; 1500]);
            while alive() {
                let Ok(n) = sock.recv(&mut buf) else { continue };
                if let Some(reply) = answer_at(&file, &s, &buf[..n]) {
                    if let Err(e) = sock.send_to(&reply, "255.255.255.255:68") { crate::host::event(true, &format!("switch {}: DHCP reply: {e}", s.name)); }
                }
            }
        }
        RUNNING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).remove(&s.id);
    });
}

/// The address for `mac`: its lease or offer, else a free one starting at a slot derived from the MAC, so a
/// static MAC gets the same address even if the leases are lost. Expired leases and offers free their address.
fn candidate(t: &mut Table, s: &Switch, mac: &str) -> Option<String> {
    let n = now();
    if let Some((ip, _)) = t.leases.get(mac) { return Some(ip.clone()); } // even expired: nobody else took it
    t.offers.retain(|_, (_, e)| *e > n);
    if let Some((ip, _)) = t.offers.get(mac) { return Some(ip.clone()); }
    let start = mac.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32)) % 100;
    let used: HashSet<&String> = t.leases.values().filter(|(_, e)| *e > n).map(|(ip, _)| ip).chain(t.offers.values().map(|(ip, _)| ip)).collect();
    let ip = (0..100).map(|i| format!("{}.{}", prefix(s), 100 + (start + i) % 100)).find(|ip| !used.contains(ip))?;
    // an expired lease on that address gives it up
    t.leases.retain(|_, (l, e)| *e > n || *l != ip);
    Some(ip)
}

fn ip4(s: &str) -> [u8; 4] { s.parse::<Ipv4Addr>().map(|a| a.octets()).unwrap_or([0; 4]) }

/// The reply to a client's DHCP packet, if any; leases are kept in `file`.
fn answer_at(file: &Path, s: &Switch, p: &[u8]) -> Option<Vec<u8>> {
    if p.len() < 240 || p[0] != 1 || p[2] != 6 || p[236..240] != [99, 130, 83, 99] { return None; }
    let (mut kind, mut requested, mut server) = (0u8, None, None);
    let mut i = 240;
    while i + 1 < p.len() && p[i] != 255 {
        if p[i] == 0 { i += 1; continue; }
        let (code, len) = (p[i], p[i + 1] as usize);
        let v = p.get(i + 2..i + 2 + len)?;
        match (code, len) { (53, 1) => kind = v[0], (50, 4) => requested = Some([v[0], v[1], v[2], v[3]]), (54, 4) => server = Some([v[0], v[1], v[2], v[3]]), _ => {} }
        i += 2 + len;
    }
    let gw = ip4(&format!("{}.1", prefix(s)));
    if server.is_some_and(|x| x != gw) { return None; } // the client chose another server
    let mac: String = p[28..34].iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join("-");
    let wanted = requested.unwrap_or([p[12], p[13], p[14], p[15]]);
    let (reply, ip) = with_table(file, |t| {
        let ip_s = candidate(t, s, &mac)?;
        let ip = ip4(&ip_s);
        let reply = match kind {
            1 => { t.offers.insert(mac.clone(), (ip_s, now() + OFFER_S)); 2 }
            3 if wanted == ip || wanted == [0; 4] => {
                t.offers.remove(&mac);
                t.leases.insert(mac.clone(), (ip_s, now() + LEASE_S));
                save(file, t);
                5
            }
            3 => 6,
            _ => return None,
        };
        Some((reply, ip))
    })?;
    let mut r = vec![0u8; 240];
    r[0] = 2;
    r[1..3].copy_from_slice(&p[1..3]);
    r[4..8].copy_from_slice(&p[4..8]); // xid
    r[10..12].copy_from_slice(&p[10..12]); // flags
    if reply != 6 { r[16..20].copy_from_slice(&ip); r[20..24].copy_from_slice(&gw); }
    r[28..44].copy_from_slice(&p[28..44]);
    r[236..240].copy_from_slice(&[99, 130, 83, 99]);
    r.extend([53, 1, reply, 54, 4]);
    r.extend(gw);
    if reply != 6 {
        r.extend([51, 4, 0, 1, 81, 128, 1, 4, 255, 255, 255, 0, 3, 4]); // one day; /24
        r.extend(gw);
        r.extend([6, 4]);
        r.extend(gw);
    }
    r.push(255);
    Some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(tag: &str) -> (PathBuf, Switch, Vec<u8>) {
        let file = std::env::temp_dir().join(format!("rhyper-dhcp-{tag}-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let s = Switch { name: "t".into(), kind: "nat".into(), id: tag.into(), subnet: "10.9.8.0/24".into(), adapter: String::new() };
        let mut p = vec![0u8; 240];
        p[0] = 1; p[1] = 1; p[2] = 6;
        p[28..34].copy_from_slice(&[0, 0x15, 0x5d, 1, 2, 3]);
        p[236..240].copy_from_slice(&[99, 130, 83, 99]);
        (file, s, p)
    }

    #[test]
    fn offer_and_ack() {
        let (file, s, p) = setup("ack");
        let mut discover = p.clone();
        discover.extend([53, 1, 1, 255]);
        let offer = answer_at(&file, &s, &discover).unwrap();
        assert_eq!((offer[242], offer[16..19].to_vec()), (2, vec![10, 9, 8]));
        let ip = offer[16..20].to_vec();
        assert!((100..200).contains(&ip[3]));
        assert!(leases_at(&file).is_empty(), "an offer is no lease");
        let mut request = p.clone();
        request.extend([53, 1, 3, 50, 4]);
        request.extend(&ip);
        request.push(255);
        assert_eq!(answer_at(&file, &s, &request).unwrap()[242], 5, "ACK");
        request[245 + 3] ^= 1; // another address
        assert_eq!(answer_at(&file, &s, &request).unwrap()[242], 6, "NAK");
        assert_eq!(leases_at(&file).get("00-15-5D-01-02-03"), Some(&format!("10.9.8.{}", ip[3])));
        assert!(std::fs::read_to_string(&file).unwrap().contains("expires"), "persisted on ACK");
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn discovers_do_not_exhaust_the_pool_and_expired_leases_free_it() {
        let (file, s, p) = setup("flood");
        for i in 0..100u8 {
            let mut d = p.clone();
            d[33] = i;
            d.extend([53, 1, 1, 255]);
            assert_eq!(answer_at(&file, &s, &d).unwrap()[242], 2);
        }
        assert!(leases_at(&file).is_empty());
        // offers expire; a lease that expired gives its address up to another MAC
        with_table(&file, |t| {
            t.offers.clear();
            for i in 0..100u32 { t.leases.insert(format!("M{i}"), (format!("10.9.8.{}", 100 + i), 1)); }
        });
        let mut d = p.clone();
        d.extend([53, 1, 1, 255]);
        assert_eq!(answer_at(&file, &s, &d).unwrap()[242], 2, "expired leases are reused");
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn malformed_packets_are_ignored() {
        let (file, s, p) = setup("bad");
        assert!(answer_at(&file, &s, &p[..239]).is_none(), "truncated");
        let mut bad = p.clone();
        bad.extend([53, 9, 1]); // option longer than the packet
        assert!(answer_at(&file, &s, &bad).is_none());
        let mut odd = p.clone();
        odd.extend([53, 2, 1, 1, 255]); // wrong length for message type
        assert!(answer_at(&file, &s, &odd).is_none());
        let mut cookie = p.clone();
        cookie[236] = 0;
        cookie.extend([53, 1, 1, 255]);
        assert!(answer_at(&file, &s, &cookie).is_none());
        let mut trailing = p.clone();
        trailing.extend([53, 1, 1, 0]); // no end option, padding last
        assert!(answer_at(&file, &s, &trailing).is_some());
    }
}

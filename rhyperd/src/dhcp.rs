//! A small DHCPv4 server for nat and internal switches: HNS's DHCP serves only HNS endpoints, not the
//! raw switch ports OpenVMM uses. One thread per switch, bound to the host vNIC (.1) on port 67,
//! hands out .100-.199 with the gateway and DNS at .1. Leases never expire and are kept per switch.
//! A host firewall that blocks inbound traffic from 0.0.0.0 (Tailscale's does) drops the DISCOVER.

use crate::daemon::runtime_dir;
use crate::switch::Switch;
use std::collections::{BTreeMap, HashSet};
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::Mutex;
use std::time::Duration;

static RUNNING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn leases_file(id: &str) -> std::path::PathBuf { runtime_dir().join(format!("dhcp-{id}.json")) }

/// MAC (aa-bb-cc-dd-ee-ff, upper case) to IPv4 address.
pub fn leases(id: &str) -> BTreeMap<String, String> {
    std::fs::read_to_string(leases_file(id)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn forget(id: &str) { let _ = std::fs::remove_file(leases_file(id)); }

/// The leased address of `mac` on any switch.
pub fn lease_of(mac: &str) -> Option<String> {
    let mac = mac.to_uppercase();
    crate::switch::list().iter().find_map(|s| leases(&s.id).get(&mac).cloned())
}

fn prefix(s: &Switch) -> String { s.subnet.split('/').next().unwrap_or("").rsplit_once('.').map(|(a, _)| a.to_string()).unwrap_or_default() }

/// Starts the server for a nat or internal switch unless it runs; it stops when the switch is deleted.
pub fn ensure(s: &Switch) {
    if !matches!(s.kind.as_str(), "nat" | "internal") { return; }
    if !RUNNING.lock().unwrap().get_or_insert_with(HashSet::new).insert(s.id.clone()) { return; }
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
            let _ = sock.set_broadcast(true);
            let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
            crate::host::event(false, &format!("switch {}: DHCP server on {gw}:67", s.name));
            let mut buf = [0u8; 1500];
            while alive() {
                let Ok(n) = sock.recv(&mut buf) else { continue };
                if let Some(reply) = answer(&s, &buf[..n]) { let _ = sock.send_to(&reply, "255.255.255.255:68"); }
            }
        }
        RUNNING.lock().unwrap().get_or_insert_with(HashSet::new).remove(&s.id);
    });
}

/// The address for `mac`: its lease, else a free one starting at a slot derived from the MAC, so a
/// static MAC gets the same address even if the leases are lost.
fn allocate(s: &Switch, mac: &str) -> Option<String> {
    let mut all = leases(&s.id);
    if let Some(ip) = all.get(mac) { return Some(ip.clone()); }
    let start = mac.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32)) % 100;
    let used: HashSet<&String> = all.values().collect();
    // shortcut: no expiry, 100 addresses per switch; add lease times when switches get crowded
    let ip = (0..100).map(|i| format!("{}.{}", prefix(s), 100 + (start + i) % 100)).find(|ip| !used.contains(ip))?;
    all.insert(mac.to_string(), ip.clone());
    let _ = std::fs::write(leases_file(&s.id), serde_json::to_string_pretty(&all).unwrap());
    Some(ip)
}

fn ip4(s: &str) -> [u8; 4] { s.parse::<Ipv4Addr>().map(|a| a.octets()).unwrap_or([0; 4]) }

/// The reply to a client's DHCP packet, if any.
fn answer(s: &Switch, p: &[u8]) -> Option<Vec<u8>> {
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
    let ip = ip4(&allocate(s, &mac)?);
    let wanted = requested.unwrap_or([p[12], p[13], p[14], p[15]]);
    let reply = match kind { 1 => 2, 3 if wanted == ip || wanted == [0; 4] => 5, 3 => 6, _ => return None };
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
    #[test]
    fn offer_and_ack() {
        let id = format!("test-{}", std::process::id());
        let s = super::Switch { name: "t".into(), kind: "nat".into(), id: id.clone(), subnet: "10.9.8.0/24".into(), adapter: String::new() };
        let _ = std::fs::create_dir_all(super::runtime_dir());
        let mut p = vec![0u8; 240];
        p[0] = 1; p[1] = 1; p[2] = 6;
        p[28..34].copy_from_slice(&[0, 0x15, 0x5d, 1, 2, 3]);
        p[236..240].copy_from_slice(&[99, 130, 83, 99]);
        let mut discover = p.clone();
        discover.extend([53, 1, 1, 255]);
        let offer = super::answer(&s, &discover).unwrap();
        assert_eq!((offer[242], offer[16..19].to_vec()), (2, vec![10, 9, 8]));
        let ip = offer[16..20].to_vec();
        assert!((100..200).contains(&ip[3]));
        let mut request = p.clone();
        request.extend([53, 1, 3, 50, 4]);
        request.extend(&ip);
        request.push(255);
        assert_eq!(super::answer(&s, &request).unwrap()[242], 5, "ACK");
        request[245 + 3] ^= 1; // another address
        assert_eq!(super::answer(&s, &request).unwrap()[242], 6, "NAK");
        assert_eq!(super::leases(&id).get("00-15-5D-01-02-03").map(|s| s.as_bytes().to_vec()), Some(format!("10.9.8.{}", ip[3]).into_bytes()));
        super::forget(&id);
    }
}

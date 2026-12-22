//! Virtual switches like Hyper-V's, as Host Network Service (HNS) networks on Windows' vmswitch,
//! which Virtual Machine Platform keeps without the Hyper-V role. VM NICs join them through
//! OpenVMM's DirectIO backend (`--net dio:<switch id>`).
//!   private  - VMs on the switch only
//!   internal - VMs and this host (host vNIC at the subnet's .1)
//!   nat      - like Hyper-V's Default Switch: DHCP, DNS and NAT to the host's network (HNS ICS)
//!   external - bridged to a physical adapter (HNS Transparent)

use crate::daemon::runtime_dir;
use crate::{wide, CREATE_NO_WINDOW};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::os::windows::process::CommandExt;
use windows_sys::core::{GUID, PWSTR};
use windows_sys::Win32::System::HostComputeNetwork::*;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Switch {
    pub name: String,
    pub kind: String,
    /// HNS network id; OpenVMM attaches NICs by it.
    pub id: String,
    #[serde(default)]
    pub subnet: String,
    #[serde(default)]
    pub adapter: String,
}

/// Takes ownership of an HNS-allocated string.
fn take(p: PWSTR) -> String {
    if p.is_null() { return String::new(); }
    let mut n = 0;
    unsafe { while *p.add(n) != 0 { n += 1; } }
    let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) });
    unsafe { windows_sys::Win32::System::Com::CoTaskMemFree(p as _) };
    s
}

fn hr(r: i32, err: PWSTR, what: &str) -> Result<(), String> {
    let e = take(err);
    if r < 0 { Err(format!("{what} failed (0x{:08x}){}", r as u32, if e.is_empty() { String::new() } else { format!(": {e}") })) } else { Ok(()) }
}

fn parse_guid(s: &str) -> Result<GUID, String> {
    let h: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if h.len() != 32 { return Err(format!("bad GUID {s}")); }
    let n = |a: usize, b: usize| u64::from_str_radix(&h[a..b], 16).unwrap();
    let mut d4 = [0u8; 8];
    for (i, b) in d4.iter_mut().enumerate() { *b = n(16 + 2 * i, 18 + 2 * i) as u8; }
    Ok(GUID { data1: n(0, 8) as u32, data2: n(8, 12) as u16, data3: n(12, 16) as u16, data4: d4 })
}

fn new_guid() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS random generator");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = crate::secret::hex(&b);
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// HNS network ids that exist now.
pub fn hns_ids() -> Result<Vec<String>, String> {
    let (mut out, mut err): (PWSTR, PWSTR) = (std::ptr::null_mut(), std::ptr::null_mut());
    let q = wide("{}");
    hr(unsafe { HcnEnumerateNetworks(q.as_ptr(), &mut out, &mut err) }, err, "listing HNS networks")?;
    let v: Vec<String> = serde_json::from_str(&take(out)).unwrap_or_default();
    Ok(v.into_iter().map(|s| s.to_lowercase()).collect())
}

/// (name, type) of an HNS network.
fn hns_props(id: &str) -> Option<(String, String)> {
    let g = parse_guid(id).ok()?;
    let (mut h, mut err): (*mut core::ffi::c_void, PWSTR) = (std::ptr::null_mut(), std::ptr::null_mut());
    hr(unsafe { HcnOpenNetwork(&g, &mut h, &mut err) }, err, "opening a network").ok()?;
    let (mut out, mut err): (PWSTR, PWSTR) = (std::ptr::null_mut(), std::ptr::null_mut());
    let q = wide("{}");
    let r = hr(unsafe { HcnQueryNetworkProperties(h, q.as_ptr(), &mut out, &mut err) }, err, "querying a network");
    unsafe { HcnCloseNetwork(h) };
    r.ok()?;
    let v: Value = serde_json::from_str(&take(out)).ok()?;
    Some((v["Name"].as_str()?.to_string(), v["Type"].as_str()?.to_string()))
}

/// An rhyper internal/nat switch on this host, from any rhyper store (HNS allows one that takes ports).
pub fn host_attached_rhyper_switch() -> Option<String> {
    hns_ids().ok()?.iter().filter_map(|id| hns_props(id))
        .find(|(n, t)| n.starts_with("rhyper-") && t.eq_ignore_ascii_case("Internal")).map(|(n, _)| n)
}

fn hns_create(s: &Switch) -> Result<(), String> {
    let mut cfg = json!({ "SchemaVersion": { "Major": 2, "Minor": 0 }, "Name": format!("rhyper-{}", s.name) });
    let ipam = |subnet: &str| {
        let gw = format!("{}.1", subnet.rsplit_once('.').map(|(a, _)| a).unwrap_or(subnet));
        json!([{ "Type": "Static", "Subnets": [{ "IpAddressPrefix": subnet, "Routes": [{ "NextHop": gw, "DestinationPrefix": "0.0.0.0/0" }] }] }])
    };
    match s.kind.as_str() {
        "private" => cfg["Type"] = json!("Private"),
        "internal" => { cfg["Type"] = json!("Internal"); cfg["Ipams"] = ipam(&s.subnet); }
        // an internal switch with WinNAT for its subnet (set up in create): HNS's own NAT and ICS types,
        // and their DHCP, serve only HNS endpoints, not the raw switch ports OpenVMM uses
        "nat" => { cfg["Type"] = json!("Internal"); cfg["Ipams"] = ipam(&s.subnet); }
        "external" => {
            cfg["Type"] = json!("Transparent");
            cfg["Policies"] = json!([{ "Type": "NetAdapterName", "Settings": { "NetworkAdapterName": s.adapter } }]);
        }
        k => return Err(format!("unknown switch type {k}")),
    }
    let (id, settings) = (parse_guid(&s.id)?, wide(&cfg.to_string()));
    let (mut h, mut err): (*mut core::ffi::c_void, PWSTR) = (std::ptr::null_mut(), std::ptr::null_mut());
    hr(unsafe { HcnCreateNetwork(&id, settings.as_ptr(), &mut h, &mut err) }, err, "creating the switch")?;
    unsafe { HcnCloseNetwork(h) };
    Ok(())
}

pub fn hns_delete(id: &str) -> Result<(), String> {
    let g = parse_guid(id)?;
    let mut err: PWSTR = std::ptr::null_mut();
    hr(unsafe { HcnDeleteNetwork(&g, &mut err) }, err, "deleting the switch")
}

fn ps(script: &str) -> Result<String, String> {
    let o = std::process::Command::new(crate::system32("WindowsPowerShell\\v1.0\\powershell.exe")).args(["-NoProfile", "-NonInteractive", "-Command", script]).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(String::from_utf8_lossy(&o.stdout).into_owned()) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
}

fn nat_name(s: &Switch) -> String { format!("rhyper-{}", s.name) }

/// WinNAT for a nat switch's subnet (names and subnets are validated, so they are safe in the script).
fn nat_up(s: &Switch) -> Result<(), String> {
    ps(&format!("if (-not (Get-NetNat -Name '{0}' -ErrorAction SilentlyContinue)) {{ New-NetNat -Name '{0}' -InternalIPInterfaceAddressPrefix '{1}' | Out-Null }}", nat_name(s), s.subnet))
        .map(|_| ()).map_err(|e| format!("setting up NAT for {}: {e}", s.subnet))
}

fn nat_down(s: &Switch) {
    let _ = ps(&format!("Remove-NetNat -Name '{}' -Confirm:$false -ErrorAction SilentlyContinue", nat_name(s)));
}

fn registry() -> std::path::PathBuf { runtime_dir().join("switches.json") }

/// Serializes create, delete and rename (each a read-modify-write of switches.json).
static REGISTRY: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn load() -> Result<Vec<Switch>, String> {
    match std::fs::read_to_string(registry()) {
        Ok(s) => serde_json::from_str(&s).map_err(|e| format!("switches.json: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("switches.json: {e}")),
    }
}

pub fn list() -> Vec<Switch> {
    load().unwrap_or_default()
}

fn save(all: &[Switch]) -> Result<(), String> {
    std::fs::create_dir_all(runtime_dir()).map_err(|e| e.to_string())?;
    crate::write_atomic(&registry(), serde_json::to_string_pretty(all).unwrap().as_bytes()).map_err(|e| e.to_string())
}

pub fn get(name: &str) -> Result<Switch, String> {
    list().into_iter().find(|s| s.name == name).ok_or_else(|| format!("unknown switch: {name}"))
}

/// Physical adapters an external switch can bind to; cached for a minute (switch_list is polled).
pub fn adapters() -> Vec<String> {
    static CACHE: std::sync::Mutex<Option<(std::time::Instant, Vec<String>)>> = std::sync::Mutex::new(None);
    {
        let c = crate::vm::lock(&CACHE);
        if let Some((t, v)) = c.as_ref() { if t.elapsed() < std::time::Duration::from_secs(60) { return v.clone(); } }
    }
    let v = adapters_now();
    *crate::vm::lock(&CACHE) = Some((std::time::Instant::now(), v.clone()));
    v
}

fn adapters_now() -> Vec<String> {
    let out = std::process::Command::new(crate::system32("WindowsPowerShell\\v1.0\\powershell.exe")).args(["-NoProfile", "-NonInteractive", "-Command", "Get-NetAdapter -Physical | ForEach-Object Name"])
        .creation_flags(CREATE_NO_WINDOW)
        .output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    out.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

fn valid_subnet(s: &str) -> bool {
    // canonical a.b.c.0/24 (no leading zeros, reserved ranges or broadcast)
    let Some((ip_s, "24")) = s.split_once('/') else { return false };
    let Ok(ip) = ip_s.parse::<std::net::Ipv4Addr>() else { return false };
    let o = ip.octets();
    o[3] == 0 && !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast() && o[0] < 240
}

pub fn create(name: &str, kind: &str, subnet: Option<String>, adapter: Option<String>) -> Result<Switch, String> {
    crate::vm::valid_name(name)?;
    let _g = crate::vm::lock(&REGISTRY);
    let mut all = load()?;
    if all.iter().any(|s| s.name == name) { return Err(format!("switch {name} already exists")); }
    let subnet = match kind {
        "internal" | "nat" => {
            let s = subnet.unwrap_or_else(|| format!("192.168.{}.0/24", 200 + all.len() % 50));
            if !valid_subnet(&s) { return Err("subnet must look like 192.168.77.0/24".into()); }
            s
        }
        "private" | "external" => String::new(),
        k => return Err(format!("switch type must be private, internal, nat or external, not {k}")),
    };
    // shortcut: HNS layers all host-attached networks on one vmswitch and only the first takes OpenVMM
    // ports, so one internal/nat switch per host; lift when OpenVMM can attach by the layered switch id
    if matches!(kind, "internal" | "nat") {
        if let Some(o) = all.iter().find(|o| matches!(o.kind.as_str(), "internal" | "nat")) {
            return Err(format!("only one internal or nat switch per host for now; {} already is one", o.name));
        }
        if let Some(n) = host_attached_rhyper_switch() {
            return Err(format!("only one internal or nat switch per host for now; HNS network {n} already is one"));
        }
    }
    let adapter = if kind == "external" {
        let a = adapter.ok_or("external switches need adapter: the physical network adapter's name")?;
        if !adapters_now().contains(&a) { return Err(format!("no physical network adapter named {a}; have: {}", adapters().join(", "))); }
        a
    } else { String::new() };
    let s = Switch { name: name.into(), kind: kind.into(), id: new_guid(), subnet, adapter };
    hns_create(&s)?;
    if kind == "nat" {
        if let Err(e) = nat_up(&s) { let _ = hns_delete(&s.id); return Err(e); }
    }
    all.push(s.clone());
    if let Err(e) = save(&all) {
        if kind == "nat" { nat_down(&s); }
        let _ = hns_delete(&s.id);
        return Err(e);
    }
    crate::dhcp::ensure(&s);
    Ok(s)
}

pub fn delete(name: &str, in_use_by: Vec<String>) -> Result<(), String> {
    let _g = crate::vm::lock(&REGISTRY);
    let all = load()?;
    let s = all.iter().find(|x| x.name == name).cloned().ok_or_else(|| format!("unknown switch: {name}"))?;
    if !in_use_by.is_empty() { return Err(format!("switch {name} is used by {}", in_use_by.join(", "))); }
    if s.kind == "nat" { nat_down(&s); }
    if hns_ids()?.contains(&s.id) { hns_delete(&s.id)?; }
    save(&all.into_iter().filter(|x| x.name != name).collect::<Vec<_>>())?;
    crate::dhcp::forget(&s.id);
    Ok(())
}

/// Renames a switch whose VMs are stopped; the caller updates the VMs' switch setting. The HNS network
/// keeps its id (VMs attach by it) and old name.
pub fn rename(name: &str, new: &str, running: Vec<String>) -> Result<(), String> {
    crate::vm::valid_name(new)?;
    let _g = crate::vm::lock(&REGISTRY);
    let mut all = load()?;
    if all.iter().any(|s| s.name == new) { return Err(format!("switch {new} already exists")); }
    let s = all.iter_mut().find(|s| s.name == name).ok_or_else(|| format!("unknown switch: {name}"))?;
    if !running.is_empty() { return Err(format!("switch {name} has running VMs: {}", running.join(", "))); }
    if s.kind == "nat" {
        nat_down(s);
        let old = s.name.clone();
        s.name = new.into();
        if let Err(e) = nat_up(s) {
            // put the old NAT back: a failed rename must not leave the switch without one
            s.name = old;
            if let Err(e2) = nat_up(s) { crate::host::event(true, &format!("switch {name}: restoring its NAT failed: {e2}")); }
            return Err(e);
        }
    } else {
        s.name = new.into();
    }
    save(&all)
}

/// HNS networks do not survive a reboot: recreate the registered ones (same ids) if missing.
pub fn ensure_all() {
    let ids = match hns_ids() { Ok(i) => i, Err(e) => { crate::host::event(true, &format!("switches: {e}")); return; } };
    for s in list() {
        if !ids.contains(&s.id) {
            if let Err(e) = hns_create(&s) { crate::host::event(true, &format!("switch {}: recreating it: {e}", s.name)); }
        }
        if s.kind == "nat" {
            if let Err(e) = nat_up(&s) { crate::host::event(true, &format!("switch {}: {e}", s.name)); }
        }
        crate::dhcp::ensure(&s);
    }
}

pub fn status() -> Value {
    let ids = hns_ids().unwrap_or_default();
    json!(list().into_iter().map(|s| { let up = ids.contains(&s.id); json!({ "switch": s, "active": up }) }).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    #[test]
    fn guids_and_subnets() {
        let g = super::new_guid();
        let p = super::parse_guid(&g).unwrap();
        assert_eq!(format!("{:08x}", p.data1), g[..8]);
        assert!(super::valid_subnet("10.1.2.0/24") && !super::valid_subnet("010.0.0.0/24") && !super::valid_subnet("0.0.0.0/24") && !super::valid_subnet("127.0.0.0/24") && !super::valid_subnet("255.255.255.0/24") && !super::valid_subnet("10.1.2.5/24") && !super::valid_subnet("10.1.2.0/16") && !super::valid_subnet("x"));
    }
}

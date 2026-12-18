//! UEFI network boot (PXE over IPv4) for Generation 2 VMs.
//!
//! mu_msvm only network-boots from an NVRAM boot entry (its default boot never tries PXE: Hyper-V writes the entry
//! from the host), and OpenVMM starts every VM with empty NVRAM. So rhyper hands OpenVMM a custom NVRAM file
//! (`--custom-uefi-json`) with Boot0000 = the first network adapter and BootOrder = 0000, and asks the firmware to
//! try its default boot (disks, DVDs) when that fails.

use base64::Engine;

/// OpenVMM's fixed instance ID of the first `--net` adapter (`parse_endpoint`, data1 = adapter index).
const NIC0_INSTANCE: [u8; 16] = guid(0x0000_0000, 0xda43, 0x11ed, [0x93, 0x6a, 0x00, 0x15, 0x5d, 0x6d, 0xb5, 0x2f]);
/// VMBus interface type of the synthetic network adapter (netvsc).
const NETVSC_TYPE: [u8; 16] = guid(0xf861_5163, 0xdf3e, 0x46c5, [0x91, 0x3f, 0xf2, 0xd2, 0xf9, 0x65, 0xed, 0x0e]);
/// mu_msvm's vendor GUID of a VMBus channel device path node (EFI_VMBUS_CHANNEL_DEVICE_PATH_GUID).
const VMBUS_CHANNEL_NODE: [u8; 16] = guid(0x9b17_e5a2, 0x0891, 0x42dd, [0xb6, 0x53, 0x80, 0xb5, 0xc2, 0x28, 0x09, 0xba]);
/// EFI_GLOBAL_VARIABLE, the namespace of Boot#### and BootOrder.
const EFI_GLOBAL_VARIABLE: [u8; 16] = guid(0x8be4_df61, 0x93ca, 0x11d2, [0xaa, 0x0d, 0x00, 0xe0, 0x98, 0x03, 0x2b, 0x8c]);
/// NON_VOLATILE | BOOTSERVICE_ACCESS | RUNTIME_ACCESS
const NV_BS_RT: u32 = 7;

/// An EFI_GUID in its in-memory (mixed-endian) layout.
const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
    let (a, b, c) = (d1.to_le_bytes(), d2.to_le_bytes(), d3.to_le_bytes());
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4], d4[5], d4[6], d4[7]]
}

fn node(kind: u8, sub: u8, body: &[u8]) -> Vec<u8> {
    let len = (body.len() + 4) as u16;
    let mut n = vec![kind, sub];
    n.extend(len.to_le_bytes());
    n.extend(body);
    n
}

/// A stable MAC for a VM without one, so its boot entry stays valid: 00-15-5D (Hyper-V's prefix) and an FNV-1a
/// hash of the name.
pub fn mac_for(name: &str) -> String {
    let h = name.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193)).to_be_bytes();
    format!("00-15-5D-{:02X}-{:02X}-{:02X}", h[1], h[2], h[3])
}

fn parse_mac(mac: &str) -> Result<[u8; 6], String> {
    let parts: Vec<u8> = mac.split(['-', ':']).map(|p| u8::from_str_radix(p, 16)).collect::<Result<_, _>>()
        .map_err(|_| format!("bad MAC {mac}"))?;
    parts.try_into().map_err(|_| format!("bad MAC {mac}"))
}

/// The device path mu_msvm gives the PXE (IPv4) LoadFile handle of the first adapter:
/// AcpiEx(MSFT1000,,VMBus)/VMBus channel(netvsc, instance)/MAC(mac,1)/IPv4(0.0.0.0)/End.
fn nic_device_path(mac: [u8; 6]) -> Vec<u8> {
    let mut acpi = vec![0u8; 12]; // HID, UID, CID: 0, the strings carry the IDs
    acpi.extend(b"MSFT1000\0\0VMBus\0"); // HidStr, empty UidStr, CidStr
    let mut channel = VMBUS_CHANNEL_NODE.to_vec();
    channel.extend(NETVSC_TYPE);
    channel.extend(NIC0_INSTANCE);
    let mut mac_node = mac.to_vec();
    mac_node.resize(32, 0);
    mac_node.push(1); // IfType: Ethernet
    let ipv4 = [0u8; 23]; // addresses, ports, protocol, DHCP (StaticIpAddress = 0), gateway, mask
    [node(2, 2, &acpi), node(1, 4, &channel), node(3, 11, &mac_node), node(3, 12, &ipv4), node(0x7f, 0xff, &[])].concat()
}

/// EFI_LOAD_OPTION: attributes (ACTIVE), device path length, UCS-2 description, device path.
fn load_option(description: &str, path: &[u8]) -> Vec<u8> {
    let mut o = 1u32.to_le_bytes().to_vec();
    o.extend((path.len() as u16).to_le_bytes());
    o.extend(description.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    o.extend(path);
    o
}

/// The `--custom-uefi-json` file: Boot0000 = network adapter, BootOrder = 0000. No signature changes.
pub fn nvram_json(mac: &str) -> Result<String, String> {
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let var = |value: &[u8]| serde_json::json!({ "guid": b64(&EFI_GLOBAL_VARIABLE), "attributes": b64(&NV_BS_RT.to_le_bytes()), "value": b64(value) });
    let boot = load_option("Network boot (PXE IPv4)", &nic_device_path(parse_mac(mac)?));
    Ok(serde_json::json!({
        "type": "Microsoft.Compute/disks",
        "properties": { "uefiSettings": {
            "signatureMode": "Append",
            "signatures": {},
            "Boot0000": var(&boot),
            "BootOrder": var(&0u16.to_le_bytes()),
        } }
    }).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_path_nodes_have_mu_msvm_sizes() {
        let p = nic_device_path([0, 0x15, 0x5d, 1, 2, 3]);
        let mut sizes = Vec::new();
        let mut i = 0;
        while i < p.len() {
            let len = u16::from_le_bytes([p[i + 2], p[i + 3]]) as usize;
            sizes.push((p[i], p[i + 1], len));
            i += len;
        }
        // VMBUS_ROOT_NODE 32, VMBUS_DEVICE_PATH 52, MAC_ADDR_DEVICE_PATH 37, IPv4_DEVICE_PATH 27, end 4
        assert_eq!(sizes, [(2, 2, 32), (1, 4, 52), (3, 11, 37), (3, 12, 27), (0x7f, 0xff, 4)]);
        assert_eq!(&p[36..52], &VMBUS_CHANNEL_NODE, "channel node starts with its vendor GUID");
        assert_eq!(&p[88..94], &[0, 0x15, 0x5d, 1, 2, 3]);
    }

    #[test]
    fn json_parses_as_openvmm_custom_vars() {
        let j: serde_json::Value = serde_json::from_str(&nvram_json("00-15-5D-0A-0B-0C").unwrap()).unwrap();
        let s = &j["properties"]["uefiSettings"];
        assert_eq!(s["signatureMode"], "Append");
        let order = base64::engine::general_purpose::STANDARD.decode(s["BootOrder"]["value"].as_str().unwrap()).unwrap();
        assert_eq!(order, [0, 0]);
        let boot = base64::engine::general_purpose::STANDARD.decode(s["Boot0000"]["value"].as_str().unwrap()).unwrap();
        assert_eq!(u16::from_le_bytes([boot[4], boot[5]]) as usize, 32 + 52 + 37 + 27 + 4, "FilePathListLength");
        assert!(nvram_json("00-15-5D-0A-0B").is_err());
    }

    #[test]
    fn generated_macs_are_stable_and_hyper_v_prefixed() {
        assert_eq!(mac_for("pc1"), mac_for("pc1"));
        assert_ne!(mac_for("pc1"), mac_for("pc2"));
        assert!(mac_for("pc1").starts_with("00-15-5D-") && parse_mac(&mac_for("pc1")).is_ok());
    }
}

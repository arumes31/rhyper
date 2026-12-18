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

/// The device path of the first adapter's PXE (IPv4) LoadFile handle, byte for byte as the firmware builds it, since
/// the boot manager matches it exactly: AcpiEx(VMBus) / VMBus channel(netvsc, instance) / MAC / IPv4 / End.
/// - root: the shipped MSVM.fd (mu_msvm v26.0.62 and its legacy build) assembles HID string "VMBus" with empty UID
///   and CID strings (24 bytes); newer sources use "MSFT1000"/"VMBus", so a firmware update must be checked here.
/// - MAC: NetvscDxe zeroes the whole node, address and IfType, by agreement with Hyper-V's boot entries.
/// - IPv4: UefiPxeBcDxe's child node is all zeros (DHCP, no addresses).
fn nic_device_path() -> Vec<u8> {
    let mut root = vec![0u8; 12]; // _HID, _UID, _CID: 0, the strings carry the IDs
    root.extend(b"VMBus\0\0\0"); // HidStr "VMBus", empty UidStr, empty CidStr
    let mut channel = VMBUS_CHANNEL_NODE.to_vec();
    channel.extend(NETVSC_TYPE);
    channel.extend(NIC0_INSTANCE);
    [node(2, 2, &root), node(1, 4, &channel), node(3, 11, &[0; 33]), node(3, 12, &[0; 23]), node(0x7f, 0xff, &[])].concat()
}

/// EFI_LOAD_OPTION: attributes (ACTIVE), device path length, UCS-2 description, device path.
fn load_option(description: &str, path: &[u8]) -> Vec<u8> {
    let mut o = 1u32.to_le_bytes().to_vec();
    o.extend((path.len() as u16).to_le_bytes());
    o.extend(description.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    o.extend(path);
    o
}

/// The `--custom-uefi-json` file: Boot0000 = network adapter, BootOrder = 0000. Signature mode Append with no lists
/// leaves the Secure Boot template's PK, KEK, db and dbx as they are.
pub fn nvram_json() -> String {
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let var = |value: &[u8]| serde_json::json!({ "guid": b64(&EFI_GLOBAL_VARIABLE), "attributes": b64(&NV_BS_RT.to_le_bytes()), "value": b64(value) });
    let boot = load_option("Network boot (PXE IPv4)", &nic_device_path());
    serde_json::json!({
        "type": "Microsoft.Compute/disks",
        "properties": { "uefiSettings": {
            "signatureMode": "Append",
            "signatures": {},
            "Boot0000": var(&boot),
            "BootOrder": var(&0u16.to_le_bytes()),
        } }
    }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_path_matches_the_firmware_nodes() {
        let p = nic_device_path();
        let mut sizes = Vec::new();
        let mut i = 0;
        while i < p.len() {
            let len = u16::from_le_bytes([p[i + 2], p[i + 3]]) as usize;
            sizes.push((p[i], p[i + 1], len));
            i += len;
        }
        // VMBus root 24 (the firmware's code writes header 02 02 18 00), VMBUS_DEVICE_PATH 52, MAC 37, IPv4 27, end 4
        assert_eq!(sizes, [(2, 2, 24), (1, 4, 52), (3, 11, 37), (3, 12, 27), (0x7f, 0xff, 4)]);
        assert_eq!(&p[16..24], b"VMBus\0\0\0");
        assert_eq!(&p[28..44], &VMBUS_CHANNEL_NODE, "channel node starts with its vendor GUID");
        assert!(p[80..113].iter().all(|&b| b == 0), "NetvscDxe leaves MAC and IfType zero");
    }

    #[test]
    fn json_parses_as_openvmm_custom_vars() {
        let j: serde_json::Value = serde_json::from_str(&nvram_json()).unwrap();
        let s = &j["properties"]["uefiSettings"];
        assert_eq!(s["signatureMode"], "Append");
        let order = base64::engine::general_purpose::STANDARD.decode(s["BootOrder"]["value"].as_str().unwrap()).unwrap();
        assert_eq!(order, [0, 0]);
        let boot = base64::engine::general_purpose::STANDARD.decode(s["Boot0000"]["value"].as_str().unwrap()).unwrap();
        assert_eq!(u16::from_le_bytes([boot[4], boot[5]]) as usize, 24 + 52 + 37 + 27 + 4, "FilePathListLength");
    }
}

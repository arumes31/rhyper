//! MCP server over stdio: newline-delimited JSON-RPC 2.0.

use crate::vm::{Settings, Store, VmConfig};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

fn tools() -> Value {
    let name = json!({ "type": "string", "description": "VM name: letters, digits, '-' or '_'" });
    let mut list = vm_tools(&name);
    list.as_array_mut().unwrap().extend(crate::windows::tools().as_array().unwrap().iter().cloned());
    list.as_array_mut().unwrap().extend(crate::winrole::tools().as_array().unwrap().iter().cloned());
    list.as_array_mut().unwrap().extend(crate::screen::tools(&name).as_array().unwrap().iter().cloned());
    list.as_array_mut().unwrap().extend(crate::linux::tools(&name).as_array().unwrap().iter().cloned());
    list.as_array_mut().unwrap().extend(crate::database::tools(&name).as_array().unwrap().iter().cloned());
    // vm_create takes every setting too
    let extra = settings_schema(&name);
    for t in list.as_array_mut().unwrap().iter_mut().filter(|t| t["name"] == "vm_create") {
        for (k, v) in extra.as_object().unwrap() { t["inputSchema"]["properties"][k] = v.clone(); }
    }
    // every VM tool can run on another rhyper node
    for t in list.as_array_mut().unwrap() {
        t["inputSchema"]["properties"]["node"] = json!({ "type": "string", "description": "Run on this rhyper node (see node_list); omit for this machine" });
    }
    let s = json!({ "type": "string" });
    list.as_array_mut().unwrap().extend(json!([
        { "name": "vm_open_folder", "description": "Open a VM's folder (its vm.json, logs and copied disks) in Explorer on this machine, and return the folder's path. Local only.",
          "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name, "open": { "type": "boolean", "default": true, "description": "false: only return the path" } } } },
        { "name": "node_info", "description": "This machine's node identity for pairing: TLS certificate fingerprint and remote token (secret). Remote access is on only when the daemon runs with --listen.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "node_add", "description": "Add another rhyper node. Connects over TLS, checks the certificate fingerprint and the token, then saves it.",
          "inputSchema": { "type": "object", "required": ["name", "address", "fingerprint", "token"], "properties": { "name": name, "address": { "type": "string", "description": "host:port" }, "fingerprint": s, "token": s } } },
        { "name": "node_list", "description": "List added nodes and whether each is reachable.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "node_remove", "description": "Forget a node.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } },
        { "name": "host_health", "description": "Daemon version and uptime, host CPU busy % since the previous host_health call, physical memory (total and available bytes; memory: total_mb, available_mb, commit_limit_mb, committed_mb), VMs running and stopped, Windows Hypervisor Platform availability, OpenVMM path, and whether the Hyper-V role is enabled.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "host_settings", "description": "Get the host settings, or change those given: reserve_mb (RAM kept for the host when starting VMs, default 2048), vm_dir (folder for new VMs; empty: RHYPER_HOME), disk_dir (folder for relative disk_create paths) and remote_roots (more folders whose files clients of remote nodes may use, e.g. an ISO library). Returns the settings.",
          "inputSchema": { "type": "object", "properties": { "reserve_mb": { "type": "integer", "minimum": 0 }, "vm_dir": { "type": "string", "description": "absolute path, or empty" }, "disk_dir": { "type": "string", "description": "absolute path, or empty" },
            "remote_roots": { "type": "array", "items": { "type": "string" }, "description": "Existing local folders; remote clients' file paths (disks, drives, ISOs, images, keys) must be in the VM store, vm_dir, disk_dir or one of these" } } } },
        { "name": "host_diagnostics", "description": "Write a support zip (daemon log, VM configs, switches, nodes; secrets left out or redacted) to the runtime dir and return its path.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "host_storage", "description": "Total and free bytes of the drives holding RHYPER_HOME and the vm_dir and disk_dir host settings.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "wsl_list", "description": "WSL distros on this machine: name, state, version and whether it is the default.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "wsl_action", "description": "Start, stop or set_default a WSL distro, or shutdown all of WSL (no name). Distros are never deleted; Docker Desktop's distros are not stopped.",
          "inputSchema": { "type": "object", "required": ["action"], "properties": { "name": s, "action": { "type": "string", "enum": ["start", "stop", "set_default", "shutdown"] } } } },
        { "name": "wsl_online", "description": "WSL distros that can be installed (wsl --list --online).", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "wsl_install", "description": "Install a WSL distro from wsl_online without launching it.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": s } } }
    ]).as_array().unwrap().iter().cloned());
    list
}

fn settings_schema(name: &Value) -> Value {
    let (b, s) = (json!({ "type": "boolean" }), json!({ "type": "string" }));
    json!({
        "name": name,
        "cpus": { "type": "integer", "minimum": 1, "maximum": 64 }, "memory_mb": { "type": "integer", "minimum": 128 },
        "max_memory_mb": { "type": "integer", "description": "Memory hot-add: memory_mb may then grow up to this (MB) while the VM runs (vm_configure memory_mb; even MB values). 0: off. The host commits the whole maximum at start; the guest needs a virtio-mem driver (Linux 5.8+, Windows: virtio-win viomem; Windows shrinks only partly). Not with nested_virt" },
        "firmware": { "type": "string", "enum": ["uefi", "bios"], "description": "uefi = Generation 2, bios = Generation 1 (disk-booted VMs)" },
        "secure_boot": b, "secure_boot_template": { "type": "string", "enum": ["windows", "uefi-ca"] }, "tpm": b,
        "nested_virt": { "type": "boolean", "description": "Expose virtualization extensions to the guest (KVM, so Docker and nested VMs in Linux). OpenVMM on WHP has no VMBus then, so the VM needs firmware bios: IDE disks and DVDs, VGA display on VNC with virtio-input keyboard and tablet, virtio-net NIC; Linux guests also get the boot disk on virtio-blk. Linux only: Windows Server 2022 Setup did not get past its boot logo without VMBus in tests. Needs rhyper's OpenVMM patch (scripts/openvmm-nested.patch)" },
        "virtio_root": { "type": "boolean", "description": "nested_virt Linux: the boot disk also on virtio-blk (IDE then read-only), since Linux ignores IDE disks under Hyper-V's BIOS. vm_install_linux sets it; set it when making a Linux VM nested by hand. Not for Windows (no inbox virtio-blk driver)" },
        "drives": { "type": "array", "description": "More drives: hard disks or DVD drives (ISO files)", "items": { "type": "object", "required": ["path"], "properties": { "path": s, "dvd": b, "read_only": b, "bus": { "type": "string", "enum": ["scsi", "nvme"], "description": "nvme: an NVMe disk (UEFI and Linux VMs, not DVDs)" } } } },
        "network": { "type": "boolean", "description": "Network adapter on rhyper's per-VM NAT (with port_forwards)" },
        "switch": { "type": "string", "description": "Network adapter on this virtual switch (switch_create); empty = none" },
        "mac": { "type": "string", "description": "Static MAC XX-XX-XX-XX-XX-XX; empty = dynamic" },
        "port_forwards": { "type": "array", "items": s, "description": "Host-to-guest forwards like tcp::2222-:22" },
        "vnc_port": { "type": ["integer", "null"], "description": "Graphical console over VNC on 127.0.0.1:port; null = none" },
        "display_resolution": { "type": "string", "enum": ["", "1024x768", "1280x720", "1280x1024", "1600x900", "1920x1080"], "description": "The only display resolution offered to the guest's Hyper-V video driver, so Windows (also an installed one) and Linux come up at it once that driver loads; needs vnc_port and UEFI firmware. The UEFI firmware's own screens (boot logo, PXE) stay 1024x768. Empty = OpenVMM's default (1024x768; 1280x1024 selectable in the guest)" },
        "boot_order": { "type": "array", "items": { "type": "string", "enum": ["optical", "hdd", "net", "floppy"] }, "description": "BIOS boot order" },
        "auto_start": { "type": "boolean", "description": "Start when the rhyper daemon starts" },
        "on_guest_reset": { "type": "string", "enum": ["reset", "halt"] },
        "smbios_manufacturer": { "type": "string", "description": "SMBIOS system manufacturer (sys_vendor); empty = default" },
        "smbios_product": { "type": "string", "description": "SMBIOS product name" }, "smbios_serial": { "type": "string", "description": "SMBIOS serial number" },
        "smbios_uuid": { "type": "string", "description": "SMBIOS system UUID: a GUID or \"random\"" },
        "notes": s,
        "smt": { "type": "string", "enum": ["auto", "force", "off"], "description": "SMT (hyperthreading) topology; empty = auto" },
        "vps_per_socket": { "type": ["integer", "null"], "minimum": 1, "maximum": 64, "description": "Virtual processors per socket (sockets = cpus / this); null = one socket" },
        "guest_watchdog": { "type": "boolean", "description": "Guest watchdog device (ACPI WDAT)" },
        "on_guest_watchdog": { "type": "string", "enum": ["reset", "halt"], "description": "When the watchdog fires (needs guest_watchdog); default reset. halt turns the VM off" },
        "on_guest_crash": { "type": "string", "enum": ["reset", "halt"], "description": "When the guest triple-faults; default halt (the VM turns off)" },
        "crash_dump_path": { "type": "string", "description": "Write a WinDbg .vmrs dump to this file on a guest crash; empty = none" },
        "on_guest_shutdown": { "type": "string", "enum": ["reset", "halt"], "description": "When the guest powers off; default halt (the VM turns off)" },
        "hibernation": { "type": "boolean", "description": "Let the guest hibernate (UEFI or BIOS firmware)" },
        "virtio_rng": { "type": "boolean", "description": "virtio entropy device (/dev/hwrng)" },
        "disable_frontpage": { "type": "boolean", "description": "UEFI: power off instead of showing the frontpage when nothing boots" },
        "pxe": { "type": "boolean", "description": "UEFI: network boot (PXE over IPv4) from the switch adapter before the disks and DVDs. Every start tries the network first (NVRAM is not kept): turn it off once the guest is installed" },
        "uefi_console": { "type": "string", "enum": ["default", "com1", "com2", "none"], "description": "UEFI console mode" },
        "start_order": { "type": "integer", "minimum": 0, "description": "Auto-start VMs start in ascending order (then by name)" },
        "auto_start_delay_s": { "type": "integer", "minimum": 0, "maximum": 3600, "description": "Seconds to wait before this VM auto-starts" },
        "auto_stop_action": { "type": "string", "enum": ["turn_off", "shut_down"], "description": "When the daemon stops: turn_off (default) or shut_down through the guest agent (needs agent; turned off if it does not power off in 30 s). Save is not possible yet: OpenVMM cannot save state to disk" },
        "tags": { "type": "array", "items": s, "description": "Labels for grouping and filtering (at most 16; letters, digits, - _ .). Can change while the VM runs" },
        "folder": { "type": "string", "description": "Inventory folder, levels separated by /, e.g. Production/Web; empty = none. Can change while the VM runs" }
    })
}

fn vm_tools(name: &Value) -> Value {
    let fmt = json!({ "type": "string", "enum": crate::disk::FORMATS.map(|(n, _)| n), "default": "vhd" });
    json!([
        { "name": "vm_list", "description": "List rhyper VMs with their configuration and running state; running VMs also report memory_bytes (working set of the OpenVMM process and its workers, which hold the guest RAM), uptime_s and cpu_percent (CPU time of those processes since the previous vm_list, per virtual processor: 100 = all its processors busy; null on the first call after a start). checkpoints: number of checkpoints. Guest IPv4 addresses: ips (from the agent when connected, else DHCP leases of rhyper switches); agent_connected tells whether the guest agent has answered (after the first vm_exec or vm_guest_info).", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "vm_create", "description": "Define a new VM. Give kernel (+ initrd) for Linux direct boot, or disk for UEFI boot; with both, the disk is attached to the Linux VM. The disk may be raw, VHD, VHDX, VMDK, QCOW2, VDI or Parallels: anything but raw or fixed VHD is converted into the VM's folder first.",
          "inputSchema": { "type": "object", "required": ["name"], "properties": {
            "name": name, "cpus": { "type": "integer", "default": 2 }, "memory_mb": { "type": "integer", "default": 1024 },
            "kernel": { "type": "string" }, "initrd": { "type": "string" }, "cmdline": { "type": "string" }, "disk": { "type": "string" }, "disk_size_gb": { "type": "integer", "description": "Create a new empty fixed VHD of this size in the VM's folder (firmware boot, no disk or kernel given), e.g. to install from an ISO in drives" },
            "template": { "type": "string", "description": "Clone this stopped VM's disk into the new VM's folder as a fixed VHD (firmware boot, no disk or kernel given); settings are not copied" },
            "agent": { "type": "boolean", "default": false, "description": "The rhyper guest agent, so vm_exec works: injected into the initrd for Linux direct boot (needs kernel + initrd); for disk-booted VMs COM2 is wired for an agent installed with vm_agent_install" } } } },
        { "name": "vm_start", "description": "Start a VM. Refused when its memory plus the host reserve (host_settings reserve_mb) exceeds the host's free RAM, unless force is set. Warns when nested_virt is set and the host cannot run nested virtualization.",
          "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name, "force": { "type": "boolean", "default": false, "description": "Start despite the host memory check" } } } },
        { "name": "vm_stop", "description": "Turn off a VM immediately (like pulling the power).", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } },
        { "name": "vm_shutdown", "description": "Shut down a VM cleanly from inside (needs the guest agent). Waits until it has powered off.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name, "timeout_s": { "type": "integer", "default": 60 } } } },
        { "name": "disk_create", "description": "Create an empty virtual disk. VHD is created fixed-size, which VMs boot directly. With parent, creates a qcow2 differencing disk on it (size_gb is ignored); a VM given one gets a flattened copy, as OpenVMM cannot read the chain.",
          "inputSchema": { "type": "object", "required": ["path"], "properties": { "path": { "type": "string", "description": "relative paths go under the host setting disk_dir" }, "size_gb": { "type": "integer" }, "format": fmt, "parent": { "type": "string", "description": "parent disk path" },
            "allocation": { "type": "string", "enum": ["fixed", "dynamic"], "description": "default: fixed for VHD (which VMs boot), dynamic otherwise; parallels has no fixed" } } } },
        { "name": "disk_compact", "description": "Reclaim unused space: rewrite the disk in its own format (qemu-img convert) and replace it. Refused while a VM using it runs, and for differencing disks.", "inputSchema": { "type": "object", "required": ["path"], "properties": { "path": { "type": "string" } } } },
        { "name": "disk_resize", "description": "Set a disk's virtual size (qemu-img resize). Only the disk grows: extend the guest's partition and filesystem inside the guest afterwards. Shrinking cuts data off the end and needs shrink: true. Refused while a VM using it runs.",
          "inputSchema": { "type": "object", "required": ["path", "size_gb"], "properties": { "path": { "type": "string" }, "size_gb": { "type": "integer" }, "shrink": { "type": "boolean" } } } },
        { "name": "disk_check", "description": "Check a disk for corruption and leaked clusters (qemu-img check; qcow2, vhdx, vdi, vmdk, parallels).", "inputSchema": { "type": "object", "required": ["path"], "properties": { "path": { "type": "string" } } } },
        { "name": "disk_orphans", "description": "Disk files under the VM store that no VM uses (checkpoints excluded).", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "disk_convert", "description": "Convert a disk between formats (raw, vhd, vhdx, vmdk, qcow2, vdi, parallels), e.g. import a VMware VMDK or export to QCOW2. vm_create also converts a non-native disk automatically.",
          "inputSchema": { "type": "object", "required": ["source", "dest", "format"], "properties": { "source": { "type": "string" }, "dest": { "type": "string" }, "format": fmt } } },
        { "name": "disk_info", "description": "Format, virtual size and allocation of a disk file, and its parent (backing-filename) if it is a differencing disk.", "inputSchema": { "type": "object", "required": ["path"], "properties": { "path": { "type": "string" } } } },
        { "name": "disk_merge", "description": "Merge a differencing disk's changes into its parent (qemu-img commit). Stop VMs using either first.", "inputSchema": { "type": "object", "required": ["path"], "properties": { "path": { "type": "string" } } } },
        { "name": "vm_replicate", "description": "Replication of a VM's disk to another rhyper node (see node_add), like Hyper-V Replica: op enable (target, interval_min, default 15), disable, now (sync at once) or status. Each sync sends only the 1 MiB chunks the replica lacks over the node's TLS link; a running VM pauses while its disk is read. The replica is a stopped VM on the node that vm_start refuses until a failover.", "inputSchema": { "type": "object", "properties": { "name": { "type": "string" }, "op": { "type": "string", "enum": ["enable", "disable", "now", "status"] }, "target": { "type": "string", "description": "Replica node, as node_list names it (op enable)" }, "interval_min": { "type": "integer", "description": "Minutes between syncs, 1-1440 (default 15)" } }, "required": ["name", "op"] } },
        { "name": "vm_failover", "description": "Failover of a replicated VM. op planned, on the source: shuts the VM down cleanly, syncs a last time, starts it on the replica node, and turns this copy into its replica (replicate back with vm_replicate on the other node). op unplanned, on the replica node: starts the last complete copy that arrived.", "inputSchema": { "type": "object", "properties": { "name": { "type": "string" }, "op": { "type": "string", "enum": ["planned", "unplanned"] } }, "required": ["name", "op"] } },
        { "name": "replica_receive", "description": "The replica side of vm_replicate, called by the source node over the node link: op missing (hashes), put (chunks), commit (manifest, config, agent_key, from) or activate (start).", "inputSchema": { "type": "object", "properties": { "name": { "type": "string" }, "op": { "type": "string", "enum": ["missing", "put", "commit", "activate"] }, "hashes": { "type": "array", "items": { "type": "string" } }, "chunks": { "type": "array" }, "manifest": { "type": "string" }, "config": { "type": "object" }, "agent_key": { "type": "string" }, "from": { "type": "string" }, "start": { "type": "boolean" } }, "required": ["name", "op"] } },
        { "name": "vm_checkpoint", "description": "Checkpoints of a VM's disk: op create, restore, delete, rename, notes or list. Stored as deduplicated 1 MiB chunks: a checkpoint keeps only the chunks no other one has, and delete frees the chunks no checkpoint uses. A running VM is checkpointed live: the VM pauses while the disk is read and resumes (crash-consistent; its guest is first asked to flush its caches when its agent answers, best effort). Restore replaces the VM's current disk contents; a running VM is turned off for it and started again. list returns name, created (unix seconds) and notes of each. Checkpoints are flat full copies: there is no parent chain.",
          "inputSchema": { "type": "object", "required": ["name", "op"], "properties": { "name": name, "op": { "type": "string", "enum": ["create", "restore", "delete", "rename", "notes", "list"] }, "checkpoint": { "type": "string" },
            "new_name": { "type": "string", "description": "rename: the new checkpoint name" }, "notes": { "type": "string", "description": "notes, or create: the checkpoint's description" } } } },
        { "name": "vm_pause", "description": "Pause a running VM (its processors stop; memory is kept).", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } },
        { "name": "vm_resume", "description": "Resume a paused VM.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } },
        { "name": "vm_clone", "description": "Copy a stopped VM to a new name. Full (default): its writable disks are copied into the new VM's folder; DVDs and read-only drives are shared. linked: share the source's files instead, only for VMs without writable disks (Linux direct boot), as OpenVMM cannot boot differencing disks. The clone gets no static MAC and no port forwards, and a new VNC port if the source has one.",
          "inputSchema": { "type": "object", "required": ["name", "new_name"], "properties": { "name": name, "new_name": name, "linked": { "type": "boolean", "default": false } } } },
        { "name": "vm_configure", "description": "Change a stopped VM's settings, like Hyper-V's Settings dialog. A running VM changes only tags, folder and, when it started with max_memory_mb, memory_mb (hot-add). Give only what changes; returns all settings. The same fields are accepted by vm_create.",
          "inputSchema": { "type": "object", "required": ["name"], "properties": settings_schema(name) } },
        { "name": "switch_create", "description": "Create a virtual switch like Hyper-V's: private (VMs only), internal (VMs and this host), nat (DHCP, DNS and NAT, like the Default Switch) or external (bridged to a physical adapter; the host's connection on it is shared). Attach VMs with the switch setting.",
          "inputSchema": { "type": "object", "required": ["name", "type"], "properties": { "name": name, "type": { "type": "string", "enum": ["private", "internal", "nat", "external"] },
            "subnet": { "type": "string", "description": "internal/nat: a.b.c.0/24; the host is .1" }, "adapter": { "type": "string", "description": "external: physical adapter name (see switch_list)" } } } },
        { "name": "switch_list", "description": "Virtual switches and the physical adapters an external switch can use.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "switch_rename", "description": "Rename a virtual switch and update the VMs on it. Its VMs must be stopped.", "inputSchema": { "type": "object", "required": ["name", "new_name"], "properties": { "name": name, "new_name": name } } },
        { "name": "switch_delete", "description": "Delete a virtual switch no VM uses.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } },
        { "name": "vm_delete", "description": "Delete a stopped VM's definition and logs. Disk files given at create time are kept.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } },
        { "name": "vm_exec", "description": "Run a command inside a running VM through the rhyper guest agent (commands are signed with the VM's agent key), or with user and password over SSH (Windows guests). Linux guests run it with /bin/sh, Windows guests with PowerShell (or cmd with shell: cmd). Returns exit code, stdout and stderr.",
          "inputSchema": { "type": "object", "required": ["name", "command"], "properties": { "name": name, "command": { "type": "string" }, "timeout_s": { "type": "integer", "default": 60 },
            "shell": { "type": "string", "enum": ["powershell", "cmd"], "description": "Windows guests only; default powershell" },
            "user": { "type": "string", "description": "Run over SSH instead (Windows guests: OpenSSH Server, cmd.exe shell) as this user, through the VM's port forward to guest port 22" },
            "password": { "type": "string", "description": "SSH password for user; used for this call only, never stored" },
            "ssh_port": { "type": "integer", "description": "SSH host port, if not a port_forwards entry to guest port 22" } } } },
        { "name": "vm_guest_info", "description": "Guest OS name, kernel, hostname, uptime, memory (mem_total_mb, mem_available_mb) and first IPv4 address (ipv4; null without one) of a running VM, through the rhyper guest agent. Windows guests also report ips and logged-on users.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } },
        { "name": "vm_agent_install", "description": "Install the rhyper guest agent in a disk-booted Windows or Linux guest and set agent: true (COM2 becomes the agent channel; COM1 stays the console). media: build an ISO with the agent, the VM's public key and install.ps1 / install.sh, and attach it as a read-only DVD to the stopped VM; run the installer in the guest. ssh: copy and install over SSH through the VM's NAT port forward to guest port 22 (the VM must run; an administrator or a sudo-capable user). Credentials are used once and never stored.",
          "inputSchema": { "type": "object", "required": ["name", "os", "method"], "properties": { "name": name, "os": { "type": "string", "enum": ["windows", "linux"] }, "method": { "type": "string", "enum": ["media", "ssh"] },
            "ssh_user": { "type": "string" }, "ssh_password": { "type": "string", "description": "Secret; not stored" }, "ssh_key": { "type": "string", "description": "Path of a private key file on this host" },
            "ssh_port": { "type": "integer", "description": "Host port; default: the port forward to guest port 22" } } } },
        { "name": "vm_serial", "description": "Read the last lines of a VM's serial console.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name, "lines": { "type": "integer", "default": 50 } } } }
    ])
}

/// An optional integer argument that must fit u32 (no silent truncation of 2^32 + 2 to 2, and rejects negative/non-integer values).
pub(crate) fn u32_arg(a: &Value, k: &str) -> Result<Option<u32>, String> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().and_then(|n| u32::try_from(n).ok()).map(Some).ok_or_else(|| format!("{k} must be a non-negative integer fitting u32")),
    }
}

/// Settings given in the arguments, over `base`: fields not given keep their value.
pub(crate) fn settings_arg(a: &Value, base: Settings) -> Result<Settings, String> {
    let mut v = serde_json::to_value(base).map_err(|e| e.to_string())?;
    for (k, val) in v.as_object_mut().into_iter().flatten() {
        if let Some(x) = a.get(k) { *val = x.clone(); }
    }
    serde_json::from_value(v).map_err(|e| format!("invalid settings: {e}"))
}

/// Records a VM start or stop and its outcome in the daemon log and the Event Log.
fn logged(vm: &str, what: &str, r: Result<String, String>) -> Result<String, String> {
    match &r { Ok(t) => crate::host::event(false, &format!("VM {vm}: {t}")), Err(e) => crate::host::event(true, &format!("VM {vm}: {what} failed: {e}")) }
    r
}

fn call(store: &Store, tool: &str, a: &Value) -> Result<String, String> {
    if let Some(r) = crate::screen::call(store, tool, a) { return r; }
    let s = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_string);
    let name = || s("name").ok_or_else(|| "missing argument: name".to_string());
    match tool {
        "vm_list" => Ok(serde_json::to_string_pretty(&store.list().into_iter().map(|(vm, r)| {
            let st = if r { crate::vm::process_stats(&vm.name, vm.cpus) } else { None };
            json!({ "agent_connected": r && vm.agent && Store::agent_connected(&vm.name), "paused": r && crate::vm::paused(&vm.name), "ips": if r { store.guest_ips(&vm) } else { vec![] }, "checkpoints": store.checkpoint_count(&vm.name), "replication": crate::replica::status(store, &vm.name), "vm": vm, "running": r,
                "memory_bytes": st.map(|x| x.0), "uptime_s": st.map(|x| x.1), "cpu_percent": st.and_then(|x| x.2) })
        }).collect::<Vec<_>>()).unwrap()),
        "vm_create" => {
            let vm = VmConfig {
                name: name()?,
                cpus: u32_arg(a, "cpus")?.unwrap_or(2),
                memory_mb: u32_arg(a, "memory_mb")?.unwrap_or(1024),
                kernel: s("kernel"), initrd: s("initrd"), cmdline: s("cmdline").unwrap_or_default(), disk: s("disk"), pid: None, run: None,
                agent: a.get("agent").and_then(Value::as_bool).unwrap_or(false),
                settings: settings_arg(a, Default::default())?,
            };
            let n = vm.name.clone();
            let mut vm = vm;
            // a new empty disk in the VM's folder, e.g. to install from an ISO on a DVD drive
            // a copy of a stopped VM's disk, like cloning from a template
            if let Some(src) = s("template") {
                if vm.disk.is_some() || vm.kernel.is_some() || a.get("disk_size_gb").is_some() { return Err("template clones a disk: leave out disk, kernel and disk_size_gb".into()); }
                let t = store.load(&src)?;
                if crate::vm::running(&src) { return Err(format!("stop {src} before cloning it")); }
                let from = t.disk.ok_or_else(|| format!("{src} has no disk to clone"))?;
                crate::vm::valid_name(&n)?;
                if store.exists(&n) { return Err(format!("VM {n} already exists")); }
                let d = store.new_dir(&n)?;
                let p = d.join("disk.vhd").display().to_string();
                let fail_dir = |e: String| { store.abandon_dir(&d); let _ = std::fs::remove_dir_all(&d); e };
                if let Err(e) = crate::disk::convert(&from, &p, "vhd") { return Err(fail_dir(e)); }
                // the clone's guest holds the template's agent public key: keep the key pair
                let key = store.vm_dir(&src).join("agent.key");
                if key.exists() { if let Err(e) = std::fs::copy(&key, d.join("agent.key")) { return Err(fail_dir(format!("copying {src}'s agent key: {e}"))); } }
                vm.disk = Some(p);
                return store.create(vm).map(|_| format!("created {n} from {src}")).map_err(fail_dir);
            }
            let new_disk = match a.get("disk_size_gb").and_then(Value::as_u64) {
                Some(gb) if vm.disk.is_none() && vm.kernel.is_none() => {
                    crate::vm::valid_name(&n)?;
                    if store.exists(&n) { return Err(format!("VM {n} already exists")); }
                    let d = store.new_dir(&n)?;
                    let p = d.join("disk.vhd").display().to_string();
                    if let Err(e) = crate::disk::create(&p, gb, "vhd", None, "fixed") { store.abandon_dir(&d); let _ = std::fs::remove_dir_all(&d); return Err(e); }
                    vm.disk = Some(p);
                    true
                }
                Some(_) => return Err("disk_size_gb makes a new disk for a firmware-booted VM: leave out disk and kernel".into()),
                None => false,
            };
            let d = store.vm_dir(&n);
            store.create(vm).map(|_| format!("created {n}")).inspect_err(|_| if new_disk { store.abandon_dir(&d); let _ = std::fs::remove_dir_all(&d); })
        }
        "vm_start" => {
            let n = name()?;
            let r = logged(&n, "start", store.start(&n, a.get("force").and_then(Value::as_bool).unwrap_or(false)).map(|pid| format!("started (openvmm pid {pid})")))?;
            let nested = store.load(&n).map(|vm| vm.settings.nested_virt).unwrap_or(false);
            Ok(match nested.then(crate::host::nested_supported).flatten() {
                Some(false) => format!("{r}; warning: this host does not support nested virtualization (WHP refused it), so the guest cannot run its own VMs"),
                _ => r,
            })
        }
        "vm_stop" => { let n = name()?; logged(&n, "stop", store.stop(&n).map(|_| "stopped".into())) }
        "vm_shutdown" => store.shutdown(&name()?, std::time::Duration::from_secs(a.get("timeout_s").and_then(Value::as_u64).unwrap_or(60).clamp(1, 3600))).map(|_| "shut down".into()),
        "disk_create" => {
            let mut p = s("path").ok_or("missing argument: path")?;
            let dd = crate::host::settings().disk_dir;
            if !dd.is_empty() && std::path::Path::new(&p).is_relative() { p = std::path::Path::new(&dd).join(&p).display().to_string(); }
            crate::disk::create(&p, a.get("size_gb").and_then(Value::as_u64).unwrap_or(0), &s("format").unwrap_or(if s("parent").is_some() { "qcow2" } else { "vhd" }.into()), s("parent").as_deref(), &s("allocation").unwrap_or_default()).map(|_| format!("created {p}"))
        }
        "disk_convert" => {
            let (src, dest) = (s("source").ok_or("missing argument: source")?, s("dest").ok_or("missing argument: dest")?);
            crate::disk::convert(&src, &dest, &s("format").ok_or("missing argument: format")?).map(|_| format!("converted to {dest}"))
        }
        "disk_info" => crate::disk::info(&s("path").ok_or("missing argument: path")?).map(|v| serde_json::to_string_pretty(&v).unwrap()),
        "disk_merge" => {
            let p = s("path").ok_or("missing argument: path")?;
            // the parent as an absolute path: the image may name it relative to its own folder
            let mut files = crate::disk::external_files(&p, &mut |_| true)?;
            files.push(p.clone());
            store.refuse_if_in_use(&files.iter().map(String::as_str).collect::<Vec<_>>())?;
            crate::disk::merge(&p).map(|_| format!("merged {p} into its parent"))
        }
        "disk_compact" => { let p = s("path").ok_or("missing argument: path")?; store.refuse_if_in_use(&[&p])?; crate::disk::compact(&p).map(|_| format!("compacted {p}")) }
        "disk_resize" => {
            let p = s("path").ok_or("missing argument: path")?;
            store.refuse_if_in_use(&[&p])?;
            let gb = a.get("size_gb").and_then(Value::as_u64).ok_or("missing argument: size_gb")?;
            crate::disk::resize(&p, gb, a.get("shrink").and_then(Value::as_bool).unwrap_or(false)).map(|_| format!("resized {p} to {gb} GB; grow the partition and filesystem inside the guest"))
        }
        "disk_check" => crate::disk::check(&s("path").ok_or("missing argument: path")?).map(|v| serde_json::to_string_pretty(&v).unwrap()),
        "disk_orphans" => Ok(serde_json::to_string_pretty(&store.orphan_disks()).unwrap()),
        "vm_checkpoint" => store.checkpoint(&name()?, &s("op").ok_or("missing argument: op")?, s("checkpoint").as_deref(), s("new_name").as_deref(), s("notes").as_deref()),
        "vm_pause" => store.pause(&name()?, true).map(|_| "paused".into()),
        "vm_resume" => store.pause(&name()?, false).map(|_| "resumed".into()),
        "vm_configure" => {
            let n = name()?;
            let current = store.load(&n)?.settings;
            store.configure(&n, settings_arg(a, current)?, u32_arg(a, "cpus")?, u32_arg(a, "memory_mb")?).map(|_| {
                let vm = store.load(&n).unwrap();
                let mut v = serde_json::to_value(&vm.settings).unwrap();
                v["cpus"] = json!(vm.cpus);
                v["memory_mb"] = json!(vm.memory_mb);
                serde_json::to_string_pretty(&v).unwrap()
            })
        }
        "switch_create" => crate::switch::create(&name()?, &s("type").unwrap_or("private".into()), s("subnet"), s("adapter"))
            .map(|sw| serde_json::to_string_pretty(&sw).unwrap()),
        "switch_list" => Ok(serde_json::to_string_pretty(&json!({ "switches": crate::switch::status(), "adapters": crate::switch::adapters() })).unwrap()),
        "switch_rename" => {
            let (n, new) = (name()?, s("new_name").ok_or("missing argument: new_name")?);
            let users: Vec<_> = store.list().into_iter().filter(|(vm, _)| vm.settings.switch == n).collect();
            crate::switch::rename(&n, &new, users.iter().filter(|(_, r)| *r).map(|(vm, _)| vm.name.clone()).collect())?;
            for (mut vm, _) in users { vm.settings.switch = new.clone(); store.save(&vm)?; }
            Ok(format!("renamed switch {n} to {new}"))
        }
        "switch_delete" => {
            let n = name()?;
            let users = store.list().into_iter().filter(|(vm, _)| vm.settings.switch == n).map(|(vm, _)| vm.name).collect();
            crate::switch::delete(&n, users).map(|_| format!("deleted switch {n}"))
        }
        "vm_delete" => store.delete(&name()?).map(|_| "deleted".into()),
        "vm_clone" => {
            let (n, new) = (name()?, s("new_name").ok_or("missing argument: new_name")?);
            store.clone_vm(&n, &new, a.get("linked").and_then(Value::as_bool).unwrap_or(false)).map(|_| format!("cloned {n} to {new}"))
        }
        "vm_open_folder" => {
            let n = name()?;
            store.load(&n)?;
            let dir = store.vm_dir(&n);
            if a.get("open").and_then(Value::as_bool).unwrap_or(true) {
                // a folder, never a file path (Explorer would run a file)
                std::process::Command::new(crate::windows_dir().join("explorer.exe")).arg(&dir).spawn().map_err(|e| e.to_string())?;
            }
            Ok(dir.display().to_string())
        }
        "vm_exec" => {
            if a.get("user").is_some_and(|u| !u.is_null()) { return crate::screen::ssh_exec(store, a, std::time::Duration::from_secs(a.get("timeout_s").and_then(Value::as_u64).unwrap_or(60).clamp(1, 3600))); }
            let cmd = s("command").ok_or("missing argument: command")?;
            let t = a.get("timeout_s").and_then(Value::as_u64).unwrap_or(60).clamp(1, 3600);
            let shell = match s("shell").as_deref() { None | Some("powershell") => "", Some("cmd") => "cmd", Some(x) => return Err(format!("shell must be powershell or cmd, not {x}")) };
            store.agent_call(&name()?, "exec", &cmd, shell, std::time::Duration::from_secs(t))
                .map(|(code, out, err)| serde_json::to_string_pretty(&json!({ "exit_code": code, "stdout": out, "stderr": err })).unwrap())
        }
        "vm_agent_install" => crate::agent_media::install(store, a),
        "vm_install_linux" => crate::linux::install(store, a),
        "vm_linux_apps" => crate::linux::apps(store, a),
        "vm_database" => crate::database::call(store, a),
        "vm_databases" => crate::database::list(store, a),
        "vm_guest_info" => {
            // Windows agents answer the info op with JSON; Linux agents refuse it, and get the shell script below
            match store.agent_call(&name()?, "info", "", "", std::time::Duration::from_secs(60)) {
                Ok((_, out, err)) => {
                    let v: Value = serde_json::from_str(out.trim()).map_err(|e| format!("guest info: {e}: {err}{out}"))?;
                    return Ok(serde_json::to_string_pretty(&v).unwrap());
                }
                Err(e) if !e.contains("unknown op") => return Err(e),
                Err(_) => {}
            }
            let sh = "([ -r /etc/os-release ] && . /etc/os-release; echo \"${PRETTY_NAME:-$(uname -s)}\"); uname -r; cat /proc/sys/kernel/hostname; cut -d' ' -f1 /proc/uptime; while read k v u; do case $k in MemTotal:|MemAvailable:) echo $v;; esac; done < /proc/meminfo; ip -4 -o addr show scope global 2>/dev/null | while read i d f a r; do echo ${a%/*}; done";
            let (code, out, err) = store.exec(&name()?, sh, std::time::Duration::from_secs(30))?;
            let l: Vec<&str> = out.lines().collect();
            if code != 0 || l.len() < 4 { return Err(format!("guest info failed ({code}): {err}{out}")); }
            let mb = |i: usize| l.get(i).and_then(|v| v.trim().parse::<u64>().ok()).map(|kb| kb / 1024);
            Ok(serde_json::to_string_pretty(&json!({ "os": l[0], "kernel": l[1], "hostname": l[2], "uptime_s": l[3].parse::<f64>().unwrap_or(0.0), "mem_total_mb": mb(4), "mem_available_mb": mb(5), "ipv4": l.get(6).map(|s| s.trim()).filter(|s| !s.is_empty()) })).unwrap())
        }
        "vm_serial" => store.serial(&name()?, a.get("lines").and_then(Value::as_u64).unwrap_or(50).min(100_000) as usize),
        _ => Err(format!("unknown tool: {tool}")),
    }
}

/// A tools/call result: text, plus an image when the text carries a screenshot.
fn tool_result(result: Result<String, String>) -> Value {
    let (text, err) = match result { Ok(t) => (t, false), Err(e) => (e, true) };
    match text.strip_prefix(crate::screen::IMAGE).and_then(|t| t.split_once('\n')) {
        Some((png, text)) => json!({ "resultType": "complete", "content": [{ "type": "text", "text": text }, { "type": "image", "data": png, "mimeType": "image/png" }], "isError": err }),
        None => json!({ "resultType": "complete", "content": [{ "type": "text", "text": text }], "isError": err }),
    }
}

/// Tools that run as the calling user rather than in the daemon, which as a LocalSystem service has no user
/// session: WSL distros are per user, and Explorer opens on the caller's desktop. Local clients (`rhyperd mcp`,
/// the desktop app) call this first; `daemon` calls the daemon. None: send the call to the daemon unchanged.
pub fn as_user(tool: &str, args: &Value, daemon: impl FnOnce(&Value) -> Result<String, String>) -> Option<Result<String, String>> {
    if args.get("node").is_some_and(|v| !v.is_null()) { return None; } // the daemon forwards or refuses node calls
    if tool.starts_with("wsl_") { return crate::wsl::call(tool, args); }
    if tool == "vm_open_folder" && args.get("open").and_then(Value::as_bool).unwrap_or(true) {
        let mut a = args.clone();
        a["open"] = json!(false);
        return Some(daemon(&a).and_then(|dir| {
            // a folder, never a file path (Explorer would run a file)
            if !std::path::Path::new(&dir).is_dir() { return Err(format!("not a folder: {dir}")); }
            std::process::Command::new(crate::windows_dir().join("explorer.exe")).arg(&dir).spawn().map_err(|e| e.to_string())?;
            Ok(dir)
        }));
    }
    None
}

/// `local`: the caller is on this machine, so node tools and forwarding to nodes are allowed.
pub fn handle(store: &Store, req: &Value, local: bool) -> Option<Value> {
    let id = req.get("id")?.clone(); // notifications get no reply
    let params = req.get("params").cloned().unwrap_or(Value::Null);
    let result = match req.get("method").and_then(Value::as_str).unwrap_or("") {
        "initialize" => json!({
            "protocolVersion": params.get("protocolVersion").cloned().unwrap_or(json!("2026-07-28")),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "rhyperd", "version": env!("CARGO_PKG_VERSION") }
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "resultType": "complete", "tools": tools() }),
        "tools/call" => {
            let tool = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            // node and WSL tools act on this machine only and are never forwarded or served remotely
            let local_only = tool.starts_with("node_") || tool.starts_with("wsl_") || tool.starts_with("host_") || tool == "vm_open_folder";
            let node_err = args.get("node").is_some_and(|v| !v.is_null() && !v.is_string()).then(|| "node must be a string".to_string());
            let node = args.get("node").and_then(Value::as_str);
            let forwarded = local && node.is_some();
            // before the locks: finding them reads the disk a remote caller named, which must be an allowed one
            let checked = node_err.map_or(Ok(()), Err).and_then(|_| check_keys(tool, &args)).and_then(|_| if local { Ok(()) } else { remote_check(store, tool, &args) });
            // per-VM operation locks, taken by the daemon that owns the VM
            let locks: Vec<_> = if forwarded || checked.is_err() { vec![] } else { all_locks(store, tool, &args).iter().map(|n| crate::vm::op_lock(n)).collect() };
            let _held: Vec<_> = locks.iter().map(|l| crate::vm::lock(l)).collect();
            let result = if let Err(e) = checked { Err(e) } else { match (local, node) {
                (true, Some(_)) if local_only => Err(format!("{tool} runs on this machine only")),
                (true, Some(node)) => crate::node::forward(node, tool, &args),
                (false, Some(_)) => Err("node argument is not allowed on a remote connection".into()),
                (true, None) => crate::node::call(tool, &args).or_else(|| crate::host::call(store, tool, &args)).or_else(|| crate::wsl::call(tool, &args)).or_else(|| crate::windows::call(store, tool, &args)).or_else(|| crate::winrole::call(store, tool, &args)).or_else(|| crate::replica::call(store, tool, &args)).unwrap_or_else(|| call(store, tool, &args)),
                (false, None) if local_only => Err(format!("{tool} is only available locally")),
                (false, None) => crate::windows::call(store, tool, &args).or_else(|| crate::winrole::call(store, tool, &args)).or_else(|| crate::replica::call(store, tool, &args)).unwrap_or_else(|| call(store, tool, &args)),
            } };
            tool_result(result)
        }
        m => return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("method not found: {m}") } })),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// VM names a tool changes, sorted (locks are taken in this order): see vm::op_lock. vm_shutdown is left out,
/// so vm_stop can always turn off a VM whose shutdown hangs; tools that only act inside the guest are left out too.
fn vm_locks(tool: &str, a: &Value) -> Vec<String> {
    const LOCKED: [&str; 16] = ["vm_create", "vm_start", "vm_stop", "vm_configure", "vm_checkpoint", "vm_delete", "vm_clone", "vm_pause", "vm_resume", "vm_agent_install", "vm_install_linux", "vm_install_windows", "vm_docker_link", "vm_replicate", "vm_failover", "replica_receive"];
    if !LOCKED.contains(&tool) { return vec![]; }
    // sorted, so two calls on the same VMs lock them in one order
    let mut v: Vec<String> = ["name", "new_name", "template", "windows", "linux"].iter().filter_map(|k| a.get(*k).and_then(Value::as_str)).filter(|n| crate::vm::valid_name(n).is_ok()).map(str::to_string).collect();
    v.sort();
    v.dedup();
    v
}

/// vm_locks, plus the VMs whose disks a disk tool rewrites: the tool runs for minutes, and a VM started meanwhile
/// would have its disk replaced or resized under it. One sorted list, so every call locks in the same order.
fn all_locks(store: &Store, tool: &str, a: &Value) -> Vec<String> {
    let mut v = vm_locks(tool, a);
    if matches!(tool, "disk_compact" | "disk_resize" | "disk_merge") {
        if let Some(p) = a.get("path").and_then(Value::as_str) {
            let mut files = if tool == "disk_merge" { crate::disk::external_files(p, &mut |_| true).unwrap_or_default() } else { vec![] };
            files.push(p.to_string());
            v.extend(store.vms_using(&files));
        }
    } else if matches!(tool, "switch_rename" | "switch_delete") {
        if let Some(sw) = a.get("name").and_then(Value::as_str) {
            v.extend(store.list().into_iter().filter(|(vm, _)| vm.settings.switch == sw).map(|(vm, _)| vm.name));
        }
    } else if tool == "vm_database" && a.get("action").and_then(Value::as_str) == Some("config") && a.get("forward").is_some_and(|x| !x.is_null()) {
        if let Some(n) = a.get("name").and_then(Value::as_str).filter(|n| crate::vm::valid_name(n).is_ok()) {
            v.push(n.to_string());
        }
    }
    v.sort();
    v.dedup();
    v
}

/// Argument names a tool takes, from its schema (built once).
fn schema_keys(tool: &str) -> Option<&'static std::collections::HashSet<String>> {
    static KEYS: std::sync::OnceLock<std::collections::HashMap<String, std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| tools().as_array().into_iter().flatten().map(|t| {
        (t["name"].as_str().unwrap_or("").to_string(), t["inputSchema"]["properties"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default())
    }).collect()).get(tool)
}

/// Settings tools refuse argument names they do not know: a typo like "netwrok" must not report success.
fn check_keys(tool: &str, a: &Value) -> Result<(), String> {
    if !matches!(tool, "vm_create" | "vm_configure" | "host_settings") { return Ok(()); }
    let (Some(known), Some(o)) = (schema_keys(tool), a.as_object()) else { return Ok(()) };
    match o.keys().find(|k| !known.contains(*k)) {
        Some(k) => Err(format!("{tool}: unknown argument {k:?}")),
        None => Ok(()),
    }
}

/// Path arguments a remote client may give.
const PATH_KEYS: [&str; 12] = ["host_path", "disk", "kernel", "initrd", "iso", "image", "path", "source", "dest", "parent", "crash_dump_path", "ssh_key"];

/// Folders a remote client's file paths must be in: the VM store, the vm_dir and disk_dir host settings and the
/// remote_roots host setting, as canonical paths.
pub(crate) fn remote_roots(store: &Store) -> Vec<std::path::PathBuf> {
    let s = crate::host::settings();
    std::iter::once(store.root.display().to_string()).chain([s.vm_dir, s.disk_dir]).chain(s.remote_roots)
        .filter(|r| !r.is_empty()).filter_map(|r| std::fs::canonicalize(r).ok()).collect()
}

/// A remote client's path: absolute, local (drive-letter prefix only, no UNC/device paths), and, with links resolved, inside an allowed root.
pub(crate) fn remote_path_ok(p: &str, roots: &[std::path::PathBuf]) -> Result<(), String> {
    use std::path::{Component, Prefix};
    let path = std::path::Path::new(p);
    let disk_prefix = matches!(path.components().next(), Some(Component::Prefix(pre)) if matches!(pre.kind(), Prefix::Disk(_)));
    if !disk_prefix || !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(format!("{p}: remote clients give absolute local paths (no UNC, no ..)"));
    }
    // a file that does not exist yet (disk_create, disk_convert dest): its folder must be inside a root;
    // dangling symlinks still exist via symlink_metadata and must not fall back to their parent directory
    let canon = match std::fs::symlink_metadata(path) {
        Ok(_) => std::fs::canonicalize(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => path.parent()
            .ok_or_else(|| std::io::Error::other("no folder"))
            .and_then(|parent| std::fs::canonicalize(parent).map(|d| d.join(path.file_name().unwrap_or_default()))),
        Err(e) => Err(e),
    }.map_err(|e| format!("{p}: {e}"))?;
    if roots.iter().any(|r| canon.starts_with(r)) { Ok(()) } else {
        Err(format!("{p} is outside the folders remote clients may use (the VM store, vm_dir, disk_dir and the host setting remote_roots on that node)"))
    }
}

/// Limits for remote (TLS) clients: file paths stay inside the allowed folders, and SSH goes only to the VM's own
/// port forwards. Everything else a remote client may do to VMs is unchanged.
fn remote_check(store: &Store, tool: &str, a: &Value) -> Result<(), String> {
    let roots = remote_roots(store);
    let dd = if tool == "disk_create" { crate::host::settings().disk_dir } else { String::new() };
    let mut paths: Vec<String> = PATH_KEYS.iter()
        // ssh_key is a public key string in vm_install_linux, only a host file path in vm_agent_install
        .filter(|&&k| k != "ssh_key" || tool == "vm_agent_install")
        .filter_map(|&k| a.get(k).and_then(Value::as_str).filter(|p| !p.is_empty()).map(|p| (k, p)))
        .map(|(k, p)| {
            // only disk_create's "path" is resolved under disk_dir in call(); never "parent"
            if tool == "disk_create" && k == "path" && !dd.is_empty() && std::path::Path::new(p).is_relative() {
                std::path::Path::new(&dd).join(p).display().to_string()
            } else {
                p.to_string()
            }
        }).collect();
    paths.extend(a.get("drives").and_then(Value::as_array).into_iter().flatten().filter_map(|d| d["path"].as_str()).map(str::to_string));
    for p in &paths {
        remote_path_ok(p, &roots)?;
        // a differencing disk, qcow2 data file or VMDK extent makes qemu-img open more files: those count too.
        // A file qemu-img cannot read at all has none it could follow. Each is checked before it is opened.
        let mut bad = None;
        let _ = crate::disk::external_files(p, &mut |f| { // a file, not an address: qemu-img takes "nbd:host:port" as a parent too
            bad = remote_path_ok(f, &roots).err().or_else(|| (!std::path::Path::new(f).is_file()).then(|| format!("{f} is not a file")));
            bad.is_none()
        });
        if let Some(e) = bad { return Err(format!("{p} refers to another file: {e}")); }
    }
    if let Some(port) = a.get("ssh_port").and_then(Value::as_u64) {
        let name = a.get("name").and_then(Value::as_str).ok_or("missing argument: name")?;
        let fwd = store.load(name)?.settings.port_forwards;
        let ok = fwd.iter().any(|f| crate::ssh::tcp_loopback_forward(f).is_some_and(|(h, _)| h as u64 == port));
        if !ok { return Err(format!("ssh_port {port}: remote clients may only use a host port of {name}'s port_forwards")); }
    }
    Ok(())
}

/// `rhyperd mcp`: relays MCP stdio to the daemon, starting it if needed, so VMs outlive this process.
pub fn relay() {
    let exe = std::env::current_exe().expect("current exe");
    let mut client = match crate::daemon::Client::connect_or_start(&exe) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rhyperd mcp: {e}");
            std::process::exit(1);
        }
    };
    let stdout = std::io::stdout();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        if line.trim().is_empty() { continue; }
        // WSL and Explorer run here, as the user who runs this relay
        if let Ok(req) = serde_json::from_str::<Value>(&line) {
            let p = &req["params"];
            if req["method"] == "tools/call" && req.get("id").is_some() {
                let args = p.get("arguments").cloned().unwrap_or(json!({}));
                if let Some(r) = as_user(p["name"].as_str().unwrap_or(""), &args, |a| client.tool(p["name"].as_str().unwrap_or(""), a.clone())) {
                    let mut out = stdout.lock();
                    let _ = writeln!(out, "{}", json!({ "jsonrpc": "2.0", "id": req["id"], "result": tool_result(r) }));
                    let _ = out.flush();
                    continue;
                }
            }
        }
        match client.raw(&line) {
            Ok(Some(reply)) => {
                let mut out = stdout.lock();
                let _ = writeln!(out, "{reply}");
                let _ = out.flush();
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("rhyperd mcp: daemon connection lost: {e}");
                std::process::exit(1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_link_locks_both_vms_in_order() {
        assert_eq!(vm_locks("vm_docker_link", &json!({ "windows": "win", "linux": "lin" })), ["lin", "win"]);
        assert_eq!(vm_locks("vm_docker_link", &json!({ "linux": "lin", "windows": "win" })), ["lin", "win"]);
    }

    #[test]
    fn security_guards_and_routing() {
        let d = std::env::temp_dir().join(format!("rhyper-mcp-sec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store { root: d.clone(), openvmm: d.join("openvmm.exe") };
        let roots = vec![std::fs::canonicalize(&d).unwrap()];

        // mixed-slash UNC, device paths and traversal are rejected before any filesystem access
        for bad in [r"\/evil\share\x", r"/\evil\share\x", r"/\.\PhysicalDrive0", r"\\server\share\x", r"C:\foo\..\bar"] {
            assert!(remote_path_ok(bad, &roots).is_err(), "{bad}");
        }
        assert!(remote_path_ok(&d.join("new.vhd").display().to_string(), &roots).is_ok());

        // disk_create relative parent must not pass remote_check
        assert!(remote_check(&store, "disk_create", &json!({ "path": d.join("x.qcow2"), "parent": "ntoskrnl.exe" })).is_err());
        // vm_install_linux ssh_key is a public key string, not a host path
        assert!(remote_check(&store, "vm_install_linux", &json!({ "name": "web", "image": d.join("new.img"), "ssh_key": "ssh-ed25519 AAAA test@host" })).is_ok());
        // ssh_port must match a tcp loopback forward, never UDP or a LAN bind
        let k = d.join("vmlinuz");
        std::fs::write(&k, b"").unwrap();
        let vm = VmConfig { name: "sw".into(), cpus: 1, memory_mb: 512, kernel: Some(k.display().to_string()), initrd: None, cmdline: String::new(), disk: None, pid: None, run: None, agent: false,
            settings: Settings { network: true, port_forwards: vec!["udp::22-:53".into(), "tcp:192.168.1.2:2222-:22".into(), "tcp::2223-:22".into()], ..Default::default() } };
        std::fs::create_dir_all(d.join("sw")).unwrap();
        std::fs::write(d.join("sw").join("vm.json"), serde_json::to_vec(&vm).unwrap()).unwrap();
        assert!(remote_check(&store, "vm_exec", &json!({ "name": "sw", "command": "id", "ssh_port": 22 })).is_err());
        assert!(remote_check(&store, "vm_exec", &json!({ "name": "sw", "command": "id", "ssh_port": 2222 })).is_err());
        assert!(remote_check(&store, "vm_exec", &json!({ "name": "sw", "command": "id", "ssh_port": 2223 })).is_ok());

        // u32_arg rejects negatives and strings
        assert_eq!(u32_arg(&json!({}), "cpus").unwrap(), None);
        assert_eq!(u32_arg(&json!({ "cpus": null }), "cpus").unwrap(), None);
        assert!(u32_arg(&json!({ "cpus": -1 }), "cpus").is_err());
        assert!(u32_arg(&json!({ "cpus": "4" }), "cpus").is_err());
        assert!(u32_arg(&json!({ "cpus": u64::MAX }), "cpus").is_err());
        assert_eq!(u32_arg(&json!({ "cpus": 4 }), "cpus").unwrap(), Some(4));

        // local_only tools refuse node argument instead of running locally; non-string node rejected
        let r = handle(&store, &json!({ "id": 1, "method": "tools/call", "params": { "name": "node_remove", "arguments": { "name": "db", "node": "other" } } }), true).unwrap();
        assert_eq!(r["result"]["isError"], true);
        let r = handle(&store, &json!({ "id": 2, "method": "tools/call", "params": { "name": "vm_list", "arguments": { "node": 123 } } }), true).unwrap();
        assert_eq!(r["result"]["isError"], true);
        // "node": null is treated as local (as_user runs, locks taken)
        assert!(as_user("wsl_list", &json!({ "node": null }), |_| Err("daemon".into())).is_some());
        assert_eq!(all_locks(&store, "vm_database", &json!({ "name": "sw", "action": "config", "forward": "add" })), ["sw"]);

        let _ = std::fs::remove_dir_all(&d);
    }

    /// Markdown reference of every MCP tool, as `docs/MCP.md` holds it.
    fn reference() -> String {
        let mut md = String::from("# MCP tools\n\nGenerated from `rhyperd/src/mcp.rs` by the `mcp_reference_is_current` test; do not edit by hand.\nRegenerate with `$env:RHYPER_UPDATE_DOCS=1; cargo test --lib mcp_reference`.\n");
        for t in tools().as_array().unwrap() {
            md += &format!("\n## `{}`\n\n{}\n", t["name"].as_str().unwrap(), t["description"].as_str().unwrap());
            let req: Vec<&str> = t["inputSchema"]["required"].as_array().map(|r| r.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            let props = t["inputSchema"]["properties"].as_object().unwrap();
            if props.is_empty() { md += "\nNo arguments.\n"; continue; }
            md += "\n| Argument | Type | Required | Description |\n|---|---|---|---|\n";
            for (k, v) in props {
                let ty = match &v["enum"] {
                    Value::Array(e) => e.iter().map(|x| format!("`{x}`")).collect::<Vec<_>>().join(", "),
                    _ => v["type"].to_string().replace('"', ""),
                };
                let desc = v["description"].as_str().unwrap_or("").replace('|', "\\|");
                md += &format!("| `{k}` | {ty} | {} | {desc} |\n", if req.contains(&k.as_str()) { "yes" } else { "" });
            }
        }
        md
    }

    #[test]
    fn mcp_reference_is_current() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/MCP.md");
        let want = reference();
        if std::env::var_os("RHYPER_UPDATE_DOCS").is_some() { std::fs::write(path, &want).unwrap(); }
        let have = std::fs::read_to_string(path).unwrap_or_default().replace("\r\n", "\n");
        assert!(have == want, "docs/MCP.md is stale: rerun with RHYPER_UPDATE_DOCS=1");
    }

    #[test]
    fn tool_schemas_are_valid_and_handled() {
        // shortcut: checks call()'s match arms in the source instead of calling each tool, which would touch HNS and keys
        let src = concat!(include_str!("mcp.rs"), include_str!("node.rs"), include_str!("host.rs"), include_str!("wsl.rs"), include_str!("windows.rs"), include_str!("winrole.rs"), include_str!("screen.rs"), include_str!("replica.rs")); // node_*, host_* and wsl_* tools are handled there
        let mut seen = std::collections::HashSet::new();
        for t in tools().as_array().unwrap() {
            let name = t["name"].as_str().filter(|n| !n.is_empty()).expect("tool name");
            assert!(seen.insert(name.to_string()), "duplicate tool {name}");
            assert!(t["description"].as_str().is_some_and(|d| !d.is_empty()), "{name}: description");
            let s = &t["inputSchema"];
            assert_eq!(s["type"], "object", "{name}: inputSchema type");
            let props = s["properties"].as_object().unwrap_or_else(|| panic!("{name}: properties"));
            for r in s["required"].as_array().into_iter().flatten() {
                assert!(props.contains_key(r.as_str().unwrap()), "{name}: required {r} not in properties");
            }
            assert!(src.contains(&format!("\"{name}\" =>")), "{name}: not handled in call");
        }
    }
}

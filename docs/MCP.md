# MCP tools

Generated from `rhyperd/src/mcp.rs` by the `mcp_reference_is_current` test; do not edit by hand.
Regenerate with `$env:RHYPER_UPDATE_DOCS=1; cargo test --lib mcp_reference`.

## `vm_list`

List rhyper VMs with their configuration and running state; running VMs also report memory_bytes (working set of the OpenVMM process and its workers, which hold the guest RAM), uptime_s and cpu_percent (CPU time of those processes since the previous vm_list, per virtual processor: 100 = all its processors busy; null on the first call after a start). checkpoints: number of checkpoints. Guest IPv4 addresses: ips (from the agent when connected, else DHCP leases of rhyper switches); agent_connected tells whether the guest agent has answered (after the first vm_exec or vm_guest_info).

| Argument | Type | Required | Description |
|---|---|---|---|
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `vm_create`

Define a new VM. Give kernel (+ initrd) for Linux direct boot, or disk for UEFI boot; with both, the disk is attached to the Linux VM. The disk may be raw, VHD, VHDX, VMDK, QCOW2, VDI or Parallels: anything but raw or fixed VHD is converted into the VM's folder first.

| Argument | Type | Required | Description |
|---|---|---|---|
| `agent` | boolean |  | The rhyper guest agent, so vm_exec works: injected into the initrd for Linux direct boot (needs kernel + initrd); for disk-booted VMs COM2 is wired for an agent installed with vm_agent_install |
| `auto_start` | boolean |  | Start when the rhyper daemon starts |
| `auto_start_delay_s` | integer |  | Seconds to wait before this VM auto-starts |
| `auto_stop_action` | `"turn_off"`, `"shut_down"` |  | When the daemon stops: turn_off (default) or shut_down through the guest agent (needs agent; turned off if it does not power off in 30 s). Save is not possible yet: OpenVMM cannot save state to disk |
| `boot_order` | array |  | BIOS boot order |
| `cmdline` | string |  |  |
| `cpus` | integer |  |  |
| `crash_dump_path` | string |  | Write a WinDbg .vmrs dump to this file on a guest crash; empty = none |
| `disable_frontpage` | boolean |  | UEFI: power off instead of showing the frontpage when nothing boots |
| `disk` | string |  |  |
| `disk_size_gb` | integer |  | Create a new empty fixed VHD of this size in the VM's folder (firmware boot, no disk or kernel given), e.g. to install from an ISO in drives |
| `display_resolution` | `""`, `"1024x768"`, `"1280x720"`, `"1280x1024"`, `"1600x900"`, `"1920x1080"` |  | The only display resolution offered to the guest's Hyper-V video driver, so Windows (also an installed one) and Linux come up at it once that driver loads; needs vnc_port, not with nested_virt. The UEFI firmware's own screens (boot logo, PXE) stay 1024x768. Empty = OpenVMM's default (1024x768; 1280x1024 selectable in the guest) |
| `drives` | array |  | More drives: hard disks or DVD drives (ISO files) |
| `firmware` | `"uefi"`, `"bios"` |  | uefi = Generation 2, bios = Generation 1 (disk-booted VMs) |
| `folder` | string |  | Inventory folder, levels separated by /, e.g. Production/Web; empty = none. Can change while the VM runs |
| `guest_watchdog` | boolean |  | Guest watchdog device (ACPI WDAT) |
| `hibernation` | boolean |  | Let the guest hibernate (UEFI or BIOS firmware) |
| `initrd` | string |  |  |
| `kernel` | string |  |  |
| `mac` | string |  | Static MAC XX-XX-XX-XX-XX-XX; empty = dynamic |
| `max_memory_mb` | integer |  | Memory hot-add: memory_mb may then grow up to this (MB) while the VM runs (vm_configure memory_mb; even MB values). 0: off. The host commits the whole maximum at start; the guest needs a virtio-mem driver (Linux 5.8+, Windows: virtio-win viomem; Windows shrinks only partly). Not with nested_virt |
| `memory_mb` | integer |  |  |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `nested_virt` | boolean |  | Expose virtualization extensions to the guest (KVM, so Docker and nested VMs in Linux). OpenVMM on WHP has no VMBus then, so the VM needs firmware bios: IDE disks and DVDs, VGA display on VNC with virtio-input keyboard and tablet, virtio-net NIC; Linux guests also get the boot disk on virtio-blk. Linux only: Windows Server 2022 Setup did not get past its boot logo without VMBus in tests. Needs rhyper's OpenVMM patch (scripts/openvmm-nested.patch) |
| `network` | boolean |  | Network adapter on rhyper's per-VM NAT (with port_forwards) |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `notes` | string |  |  |
| `on_guest_crash` | `"reset"`, `"halt"` |  | When the guest triple-faults; default halt (the VM turns off) |
| `on_guest_reset` | `"reset"`, `"halt"` |  |  |
| `on_guest_shutdown` | `"reset"`, `"halt"` |  | When the guest powers off; default halt (the VM turns off) |
| `on_guest_watchdog` | `"reset"`, `"halt"` |  | When the watchdog fires (needs guest_watchdog); default reset. halt turns the VM off |
| `port_forwards` | array |  | Host-to-guest forwards like tcp::2222-:22 |
| `pxe` | boolean |  | UEFI: network boot (PXE over IPv4) from the switch adapter before the disks and DVDs. Every start tries the network first (NVRAM is not kept): turn it off once the guest is installed |
| `secure_boot` | boolean |  |  |
| `secure_boot_template` | `"windows"`, `"uefi-ca"` |  |  |
| `smbios_manufacturer` | string |  | SMBIOS system manufacturer (sys_vendor); empty = default |
| `smbios_product` | string |  | SMBIOS product name |
| `smbios_serial` | string |  | SMBIOS serial number |
| `smbios_uuid` | string |  | SMBIOS system UUID: a GUID or "random" |
| `smt` | `"auto"`, `"force"`, `"off"` |  | SMT (hyperthreading) topology; empty = auto |
| `start_order` | integer |  | Auto-start VMs start in ascending order (then by name) |
| `switch` | string |  | Network adapter on this virtual switch (switch_create); empty = none |
| `tags` | array |  | Labels for grouping and filtering (at most 16; letters, digits, - _ .). Can change while the VM runs |
| `template` | string |  | Clone this stopped VM's disk into the new VM's folder as a fixed VHD (firmware boot, no disk or kernel given); settings are not copied |
| `tpm` | boolean |  |  |
| `uefi_console` | `"default"`, `"com1"`, `"com2"`, `"none"` |  | UEFI console mode |
| `virtio_rng` | boolean |  | virtio entropy device (/dev/hwrng) |
| `virtio_root` | boolean |  | nested_virt Linux: the boot disk also on virtio-blk (IDE then read-only), since Linux ignores IDE disks under Hyper-V's BIOS. vm_install_linux sets it; set it when making a Linux VM nested by hand. Not for Windows (no inbox virtio-blk driver) |
| `vnc_port` | [integer,null] |  | Graphical console over VNC on 127.0.0.1:port; null = none |
| `vps_per_socket` | [integer,null] |  | Virtual processors per socket (sockets = cpus / this); null = one socket |

## `vm_start`

Start a VM. Refused when its memory plus the host reserve (host_settings reserve_mb) exceeds the host's free RAM, unless force is set. Warns when nested_virt is set and the host cannot run nested virtualization.

| Argument | Type | Required | Description |
|---|---|---|---|
| `force` | boolean |  | Start despite the host memory check |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `vm_stop`

Turn off a VM immediately (like pulling the power).

| Argument | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `vm_shutdown`

Shut down a VM cleanly from inside (needs the guest agent). Waits until it has powered off.

| Argument | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `timeout_s` | integer |  |  |

## `disk_create`

Create an empty virtual disk. VHD is created fixed-size, which VMs boot directly. With parent, creates a qcow2 differencing disk on it (size_gb is ignored); a VM given one gets a flattened copy, as OpenVMM cannot read the chain.

| Argument | Type | Required | Description |
|---|---|---|---|
| `allocation` | `"fixed"`, `"dynamic"` |  | default: fixed for VHD (which VMs boot), dynamic otherwise; parallels has no fixed |
| `format` | `"raw"`, `"vhd"`, `"vhdx"`, `"vmdk"`, `"qcow2"`, `"vdi"`, `"parallels"` |  |  |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `parent` | string |  | parent disk path |
| `path` | string | yes | relative paths go under the host setting disk_dir |
| `size_gb` | integer |  |  |

## `disk_compact`

Reclaim unused space: rewrite the disk in its own format (qemu-img convert) and replace it. Refused while a VM using it runs, and for differencing disks.

| Argument | Type | Required | Description |
|---|---|---|---|
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `path` | string | yes |  |

## `disk_resize`

Set a disk's virtual size (qemu-img resize). Only the disk grows: extend the guest's partition and filesystem inside the guest afterwards. Shrinking cuts data off the end and needs shrink: true. Refused while a VM using it runs.

| Argument | Type | Required | Description |
|---|---|---|---|
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `path` | string | yes |  |
| `shrink` | boolean |  |  |
| `size_gb` | integer | yes |  |

## `disk_check`

Check a disk for corruption and leaked clusters (qemu-img check; qcow2, vhdx, vdi, vmdk, parallels).

| Argument | Type | Required | Description |
|---|---|---|---|
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `path` | string | yes |  |

## `disk_orphans`

Disk files under the VM store that no VM uses (checkpoints excluded).

| Argument | Type | Required | Description |
|---|---|---|---|
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `disk_convert`

Convert a disk between formats (raw, vhd, vhdx, vmdk, qcow2, vdi, parallels), e.g. import a VMware VMDK or export to QCOW2. vm_create also converts a non-native disk automatically.

| Argument | Type | Required | Description |
|---|---|---|---|
| `dest` | string | yes |  |
| `format` | `"raw"`, `"vhd"`, `"vhdx"`, `"vmdk"`, `"qcow2"`, `"vdi"`, `"parallels"` | yes |  |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `source` | string | yes |  |

## `disk_info`

Format, virtual size and allocation of a disk file, and its parent (backing-filename) if it is a differencing disk.

| Argument | Type | Required | Description |
|---|---|---|---|
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `path` | string | yes |  |

## `disk_merge`

Merge a differencing disk's changes into its parent (qemu-img commit). Stop VMs using either first.

| Argument | Type | Required | Description |
|---|---|---|---|
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `path` | string | yes |  |

## `vm_replicate`

Replication of a VM's disk to another rhyper node (see node_add), like Hyper-V Replica: op enable (target, interval_min, default 15), disable, now (sync at once) or status. Each sync sends only the 1 MiB chunks the replica lacks over the node's TLS link; a running VM pauses while its disk is read. The replica is a stopped VM on the node that vm_start refuses until a failover.

| Argument | Type | Required | Description |
|---|---|---|---|
| `interval_min` | integer |  | Minutes between syncs, 1-1440 (default 15) |
| `name` | string | yes |  |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `op` | `"enable"`, `"disable"`, `"now"`, `"status"` | yes |  |
| `target` | string |  | Replica node, as node_list names it (op enable) |

## `vm_failover`

Failover of a replicated VM. op planned, on the source: shuts the VM down cleanly, syncs a last time, starts it on the replica node, and turns this copy into its replica (replicate back with vm_replicate on the other node). op unplanned, on the replica node: starts the last complete copy that arrived.

| Argument | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes |  |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `op` | `"planned"`, `"unplanned"` | yes |  |

## `replica_receive`

The replica side of vm_replicate, called by the source node over the node link: op missing (hashes), put (chunks), commit (manifest, config, agent_key, from) or activate (start).

| Argument | Type | Required | Description |
|---|---|---|---|
| `agent_key` | string |  |  |
| `chunks` | array |  |  |
| `config` | object |  |  |
| `from` | string |  |  |
| `hashes` | array |  |  |
| `manifest` | string |  |  |
| `name` | string | yes |  |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `op` | `"missing"`, `"put"`, `"commit"`, `"activate"` | yes |  |
| `start` | boolean |  |  |

## `vm_checkpoint`

Checkpoints of a VM's disk: op create, restore, delete, rename, notes or list. Stored as deduplicated 1 MiB chunks: a checkpoint keeps only the chunks no other one has, and delete frees the chunks no checkpoint uses. A running VM is checkpointed live: the VM pauses while the disk is read and resumes (crash-consistent; its guest is first asked to flush its caches when its agent answers, best effort). Restore replaces the VM's current disk contents; a running VM is turned off for it and started again. list returns name, created (unix seconds) and notes of each. Checkpoints are flat full copies: there is no parent chain.

| Argument | Type | Required | Description |
|---|---|---|---|
| `checkpoint` | string |  |  |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `new_name` | string |  | rename: the new checkpoint name |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `notes` | string |  | notes, or create: the checkpoint's description |
| `op` | `"create"`, `"restore"`, `"delete"`, `"rename"`, `"notes"`, `"list"` | yes |  |

## `vm_pause`

Pause a running VM (its processors stop; memory is kept).

| Argument | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `vm_resume`

Resume a paused VM.

| Argument | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `vm_clone`

Copy a stopped VM to a new name. Full (default): its writable disks are copied into the new VM's folder; DVDs and read-only drives are shared. linked: share the source's files instead, only for VMs without writable disks (Linux direct boot), as OpenVMM cannot boot differencing disks. The clone gets no static MAC and no port forwards, and a new VNC port if the source has one.

| Argument | Type | Required | Description |
|---|---|---|---|
| `linked` | boolean |  |  |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `new_name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `vm_configure`

Change a stopped VM's settings, like Hyper-V's Settings dialog. A running VM changes only tags, folder and, when it started with max_memory_mb, memory_mb (hot-add). Give only what changes; returns all settings. The same fields are accepted by vm_create.

| Argument | Type | Required | Description |
|---|---|---|---|
| `auto_start` | boolean |  | Start when the rhyper daemon starts |
| `auto_start_delay_s` | integer |  | Seconds to wait before this VM auto-starts |
| `auto_stop_action` | `"turn_off"`, `"shut_down"` |  | When the daemon stops: turn_off (default) or shut_down through the guest agent (needs agent; turned off if it does not power off in 30 s). Save is not possible yet: OpenVMM cannot save state to disk |
| `boot_order` | array |  | BIOS boot order |
| `cpus` | integer |  |  |
| `crash_dump_path` | string |  | Write a WinDbg .vmrs dump to this file on a guest crash; empty = none |
| `disable_frontpage` | boolean |  | UEFI: power off instead of showing the frontpage when nothing boots |
| `display_resolution` | `""`, `"1024x768"`, `"1280x720"`, `"1280x1024"`, `"1600x900"`, `"1920x1080"` |  | The only display resolution offered to the guest's Hyper-V video driver, so Windows (also an installed one) and Linux come up at it once that driver loads; needs vnc_port, not with nested_virt. The UEFI firmware's own screens (boot logo, PXE) stay 1024x768. Empty = OpenVMM's default (1024x768; 1280x1024 selectable in the guest) |
| `drives` | array |  | More drives: hard disks or DVD drives (ISO files) |
| `firmware` | `"uefi"`, `"bios"` |  | uefi = Generation 2, bios = Generation 1 (disk-booted VMs) |
| `folder` | string |  | Inventory folder, levels separated by /, e.g. Production/Web; empty = none. Can change while the VM runs |
| `guest_watchdog` | boolean |  | Guest watchdog device (ACPI WDAT) |
| `hibernation` | boolean |  | Let the guest hibernate (UEFI or BIOS firmware) |
| `mac` | string |  | Static MAC XX-XX-XX-XX-XX-XX; empty = dynamic |
| `max_memory_mb` | integer |  | Memory hot-add: memory_mb may then grow up to this (MB) while the VM runs (vm_configure memory_mb; even MB values). 0: off. The host commits the whole maximum at start; the guest needs a virtio-mem driver (Linux 5.8+, Windows: virtio-win viomem; Windows shrinks only partly). Not with nested_virt |
| `memory_mb` | integer |  |  |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `nested_virt` | boolean |  | Expose virtualization extensions to the guest (KVM, so Docker and nested VMs in Linux). OpenVMM on WHP has no VMBus then, so the VM needs firmware bios: IDE disks and DVDs, VGA display on VNC with virtio-input keyboard and tablet, virtio-net NIC; Linux guests also get the boot disk on virtio-blk. Linux only: Windows Server 2022 Setup did not get past its boot logo without VMBus in tests. Needs rhyper's OpenVMM patch (scripts/openvmm-nested.patch) |
| `network` | boolean |  | Network adapter on rhyper's per-VM NAT (with port_forwards) |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `notes` | string |  |  |
| `on_guest_crash` | `"reset"`, `"halt"` |  | When the guest triple-faults; default halt (the VM turns off) |
| `on_guest_reset` | `"reset"`, `"halt"` |  |  |
| `on_guest_shutdown` | `"reset"`, `"halt"` |  | When the guest powers off; default halt (the VM turns off) |
| `on_guest_watchdog` | `"reset"`, `"halt"` |  | When the watchdog fires (needs guest_watchdog); default reset. halt turns the VM off |
| `port_forwards` | array |  | Host-to-guest forwards like tcp::2222-:22 |
| `pxe` | boolean |  | UEFI: network boot (PXE over IPv4) from the switch adapter before the disks and DVDs. Every start tries the network first (NVRAM is not kept): turn it off once the guest is installed |
| `secure_boot` | boolean |  |  |
| `secure_boot_template` | `"windows"`, `"uefi-ca"` |  |  |
| `smbios_manufacturer` | string |  | SMBIOS system manufacturer (sys_vendor); empty = default |
| `smbios_product` | string |  | SMBIOS product name |
| `smbios_serial` | string |  | SMBIOS serial number |
| `smbios_uuid` | string |  | SMBIOS system UUID: a GUID or "random" |
| `smt` | `"auto"`, `"force"`, `"off"` |  | SMT (hyperthreading) topology; empty = auto |
| `start_order` | integer |  | Auto-start VMs start in ascending order (then by name) |
| `switch` | string |  | Network adapter on this virtual switch (switch_create); empty = none |
| `tags` | array |  | Labels for grouping and filtering (at most 16; letters, digits, - _ .). Can change while the VM runs |
| `tpm` | boolean |  |  |
| `uefi_console` | `"default"`, `"com1"`, `"com2"`, `"none"` |  | UEFI console mode |
| `virtio_rng` | boolean |  | virtio entropy device (/dev/hwrng) |
| `virtio_root` | boolean |  | nested_virt Linux: the boot disk also on virtio-blk (IDE then read-only), since Linux ignores IDE disks under Hyper-V's BIOS. vm_install_linux sets it; set it when making a Linux VM nested by hand. Not for Windows (no inbox virtio-blk driver) |
| `vnc_port` | [integer,null] |  | Graphical console over VNC on 127.0.0.1:port; null = none |
| `vps_per_socket` | [integer,null] |  | Virtual processors per socket (sockets = cpus / this); null = one socket |

## `switch_create`

Create a virtual switch like Hyper-V's: private (VMs only), internal (VMs and this host), nat (DHCP, DNS and NAT, like the Default Switch) or external (bridged to a physical adapter; the host's connection on it is shared). Attach VMs with the switch setting.

| Argument | Type | Required | Description |
|---|---|---|---|
| `adapter` | string |  | external: physical adapter name (see switch_list) |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `subnet` | string |  | internal/nat: a.b.c.0/24; the host is .1 |
| `type` | `"private"`, `"internal"`, `"nat"`, `"external"` | yes |  |

## `switch_list`

Virtual switches and the physical adapters an external switch can use.

| Argument | Type | Required | Description |
|---|---|---|---|
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `switch_rename`

Rename a virtual switch and update the VMs on it. Its VMs must be stopped.

| Argument | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `new_name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `switch_delete`

Delete a virtual switch no VM uses.

| Argument | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `vm_delete`

Delete a stopped VM's definition and logs. Disk files given at create time are kept.

| Argument | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `vm_exec`

Run a command inside a running VM through the rhyper guest agent (commands are signed with the VM's agent key), or with user and password over SSH (Windows guests). Linux guests run it with /bin/sh, Windows guests with PowerShell (or cmd with shell: cmd). Returns exit code, stdout and stderr.

| Argument | Type | Required | Description |
|---|---|---|---|
| `command` | string | yes |  |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `password` | string |  | SSH password for user; used for this call only, never stored |
| `shell` | `"powershell"`, `"cmd"` |  | Windows guests only; default powershell |
| `ssh_port` | integer |  | SSH host port, if not a port_forwards entry to guest port 22 |
| `timeout_s` | integer |  |  |
| `user` | string |  | Run over SSH instead (Windows guests: OpenSSH Server, cmd.exe shell) as this user, through the VM's port forward to guest port 22 |

## `vm_guest_info`

Guest OS name, kernel, hostname, uptime, memory (mem_total_mb, mem_available_mb) and first IPv4 address (ipv4; null without one) of a running VM, through the rhyper guest agent. Windows guests also report ips and logged-on users.

| Argument | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `vm_agent_install`

Install the rhyper guest agent in a disk-booted Windows or Linux guest and set agent: true (COM2 becomes the agent channel; COM1 stays the console). media: build an ISO with the agent, the VM's public key and install.ps1 / install.sh, and attach it as a read-only DVD to the stopped VM; run the installer in the guest. ssh: copy and install over SSH through the VM's NAT port forward to guest port 22 (the VM must run; an administrator or a sudo-capable user). Credentials are used once and never stored.

| Argument | Type | Required | Description |
|---|---|---|---|
| `method` | `"media"`, `"ssh"` | yes |  |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `os` | `"windows"`, `"linux"` | yes |  |
| `ssh_key` | string |  | Path of a private key file on this host |
| `ssh_password` | string |  | Secret; not stored |
| `ssh_port` | integer |  | Host port; default: the port forward to guest port 22 |
| `ssh_user` | string |  |  |

## `vm_serial`

Read the last lines of a VM's serial console.

| Argument | Type | Required | Description |
|---|---|---|---|
| `lines` | integer |  |  |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `vm_install_windows`

Create and start a Windows VM (UEFI, Secure Boot with the windows template, TPM, NAT network, VNC) that installs itself unattended from a Windows ISO, then runs C:\rhyper\setup.ps1: local users, OpenSSH Server, winget apps, optional Tailscale login, Windows Update until none are left, then it shuts down. Follow it with vm_install_status. The answer media holds the passwords: it stays in the VM's folder with an ACL for the current user only and is deleted after setup finishes or with the VM. A domain join only works when the guest can reach a domain controller over the NAT network.

| Argument | Type | Required | Description |
|---|---|---|---|
| `admin_password` | string | yes |  |
| `admin_user` | string | yes |  |
| `apps` | array |  | catalog names (windows_catalog) or winget package ids |
| `computer_name` | string |  | default: the VM name (15 characters at most) |
| `cpus` | integer |  |  |
| `disk_size_gb` | integer |  |  |
| `domain` | object |  | optional unattended domain join (needs a reachable domain controller) |
| `domain_users` | array |  | DOMAIN\user accounts added to local Administrators |
| `edition` | string |  | image name in the ISO's install.wim/esd, exact or a unique part (e.g. "Datacenter (Desktop Experience)"); default: Windows 11 Pro, or Standard (Desktop Experience) on a Server ISO |
| `features` | array |  | Windows features before the apps: friendly names (windows_catalog) or raw optional-feature / server-feature names |
| `force` | boolean |  | start despite the host memory check (see vm_start) |
| `iso` | string | yes | Windows 10/11 ISO path |
| `locale` | string |  |  |
| `mac` | string |  | Static MAC XX-XX-XX-XX-XX-XX of the switch adapter; default: a random one |
| `memory_mb` | integer |  |  |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `ssh_port_forward` | integer |  | host port forwarded to the guest's SSH port 22 (tcp::<port>-:22) |
| `start` | boolean |  | false: create only |
| `switch` | string |  | Also an adapter on this virtual switch (switch_create), besides the NAT adapter |
| `tailscale_authkey` | string |  | tailscale up --authkey after the apps (install Tailscale.Tailscale in apps) |
| `timezone` | string |  | Windows time zone id, e.g. W. Europe Standard Time |
| `tpm` | boolean |  | virtual TPM (Windows 11 needs it; Server 2019 does not) |
| `users` | array |  | more local accounts |
| `vnc_port` | integer |  | Default: a free port |
| `windows_updates` | boolean |  |  |

## `vm_install_apps`

Install catalog apps and Windows features on a running Windows VM over SSH (OpenSSH Server, as set up by vm_install_windows), with the same installer logic. Returns at once; follow it with vm_install_status. Features that need a reboot are reported, not rebooted.

| Argument | Type | Required | Description |
|---|---|---|---|
| `apps` | array |  | catalog names (windows_catalog) or winget ids |
| `features` | array |  |  |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `password` | string | yes |  |
| `ssh_port` | integer |  | host port forwarded to the guest's 22; default: from the VM's port_forwards |
| `user` | string | yes | a local administrator |

## `vm_docker_link`

Give a Windows VM a docker CLI that uses a Linux VM's Docker Engine over SSH: makes a key in the Windows guest, authorizes it for linux_user on the Linux VM, pins the Linux VM's SSH host key, writes a machine-wide ssh_config host 'rhyper-docker', and sets DOCKER_HOST=ssh://rhyper-docker machine-wide (not when the Windows VM runs its own Docker Engine: then use docker -H ssh://rhyper-docker). Checks the link before it replaces a previous one; host: the Linux VM's address, default its address on the rhyper switch both VMs are on (needs a static mac on the Linux VM, which vm_install_linux sets). Installs the pinned docker CLI if missing. Both VMs must run with the guest agent and share a rhyper switch (or give host); the Linux VM needs Docker (vm_linux_apps docker).

| Argument | Type | Required | Description |
|---|---|---|---|
| `host` | string |  | address of the Linux VM as the Windows VM reaches it; default: its address on the rhyper switch both VMs are on |
| `linux` | string | yes | VM name: letters, digits, '-' or '_' |
| `linux_user` | string |  | account on the Linux VM; it joins the docker group |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `windows` | string | yes | VM name: letters, digits, '-' or '_' |
| `windows_user` | string |  | the Windows account that runs docker: the key is readable by it (and SYSTEM and Administrators), and OpenSSH then refuses it to everyone else, SYSTEM included. Without it only SYSTEM and elevated administrator sessions can use it |

## `windows_catalog`

App names and Windows feature names that vm_install_windows and vm_install_apps accept, with the winget ids or feature names they map to.

| Argument | Type | Required | Description |
|---|---|---|---|
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `vm_install_status`

Progress of vm_install_windows or vm_install_linux. Windows: phase, progress lines, done or failed from the VM's serial log; once done and the VM is off, deletes the answer media. Linux: phase installing (copy, resize, seed, start), failed, stopped, booting (agent not answering yet), cloud-init (first boot running), ready or ready_with_errors, with hostname and IPs once the agent answers.

| Argument | Type | Required | Description |
|---|---|---|---|
| `lines` | integer |  |  |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `vm_windows_role`

Configure a Windows Server role in a running VM through the guest agent: idempotent (re-running skips what is done), reboots the guest and resumes when the role needs it, and returns the PROGRESS lines (also appended to <vm>\windows-role.log). Roles: network (static IPv4: ip, prefix_length, gateway, dns, mtu), ad_forest (new forest: domain, netbios, safe_mode_password; password becomes DOMAIN\Administrator's), ad_dc (extra DC: domain, user, password, safe_mode_password), domain_join (domain, user, password, ou; dns first), ad_objects (ous, groups, users [{name, password, ou, groups}]), dhcp (scope_start, scope_end, prefix_length, router, dns, domain; authorized in AD), ca (Enterprise Root CA: user, password, ca_name), features (Install-WindowsFeature names). Passwords are used for this call only and never stored.

| Argument | Type | Required | Description |
|---|---|---|---|
| `ca_name` | string |  |  |
| `dns` | array |  |  |
| `domain` | string |  |  |
| `gateway` | string |  |  |
| `groups` | array |  |  |
| `ip` | string |  |  |
| `mtu` | integer |  |  |
| `name` | string | yes |  |
| `names` | array |  |  |
| `netbios` | string |  |  |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `ou` | string |  |  |
| `ous` | array |  |  |
| `password` | string |  |  |
| `prefix_length` | integer |  |  |
| `role` | `"network"`, `"ad_forest"`, `"ad_dc"`, `"domain_join"`, `"ad_objects"`, `"dhcp"`, `"ca"`, `"features"` | yes |  |
| `router` | string |  |  |
| `safe_mode_password` | string |  | DSRM password |
| `scope_end` | string |  |  |
| `scope_start` | string |  |  |
| `timeout_s` | integer |  | whole call, reboots included |
| `user` | string |  | domain admin, e.g. LAB\Administrator |
| `users` | array |  |  |

## `vm_screenshot`

Screenshot of a running VM's display (needs vnc_port). Returns a PNG image and its resolution.

| Argument | Type | Required | Description |
|---|---|---|---|
| `max_width` | integer |  | Downscale screenshots wider than this; x/y of vm_mouse are in this scale too |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `vm_type`

Type text on a VM's keyboard (needs vnc_port). ASCII, newline and tab work everywhere; other Latin-1 characters are typed with Alt+Numpad and work in Windows only.

| Argument | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `text` | string | yes |  |

## `vm_keys`

Press key combos in order on a VM's keyboard (needs vnc_port), e.g. ctrl+alt+del, win+r, enter, alt+f4, f12, shift+tab. Modifiers: ctrl, alt, shift, win. Keys: a-z, 0-9, punctuation, enter, esc, tab, space, backspace, delete, insert, home, end, pgup, pgdn, up, down, left, right, f1-f12.

| Argument | Type | Required | Description |
|---|---|---|---|
| `keys` | array | yes |  |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |

## `vm_mouse`

Move or click the mouse at x, y in vm_screenshot pixels (needs vnc_port). The pointer is Hyper-V's absolute synthetic mouse (nested_virt VMs: a virtio tablet): it works in Windows and Linux desktops, not in UEFI/BIOS screens or text consoles.

| Argument | Type | Required | Description |
|---|---|---|---|
| `action` | `"move"`, `"click"`, `"double"`, `"right"`, `"drag"` |  |  |
| `button` | `"left"`, `"middle"`, `"right"` |  |  |
| `max_width` | integer |  | Downscale screenshots wider than this; x/y of vm_mouse are in this scale too |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `to_x` | integer |  | drag: end point |
| `to_y` | integer |  | drag: end point |
| `x` | integer | yes |  |
| `y` | integer | yes |  |

## `vm_wait_screen`

Wait until a VM's screen changes (until_changed, default) or stops changing for 3 s, then return a screenshot. On timeout returns the last screenshot and says so.

| Argument | Type | Required | Description |
|---|---|---|---|
| `max_width` | integer |  | Downscale screenshots wider than this; x/y of vm_mouse are in this scale too |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `timeout_s` | integer |  |  |
| `until_changed` | boolean |  |  |

## `vm_install_linux`

Create and start a Linux VM from a cloud image (Ubuntu/Debian cloud .img, any disk format): copies it into the VM's folder as a raw disk, resizes it, and boots it with a cloud-init seed ISO that sets hostname, user, password (SHA-512 hash only; never stored in clear) or SSH key, network (static ip on the switch adapter, else DHCP) and installs the rhyper guest agent on first boot. Runs in the background: poll vm_install_status. With iso instead of image: an unattended install from the distro's own installer ISO (Ubuntu Server/Desktop autoinstall, Debian/Kali preseed, Alpine setup-alpine answer file, Fedora/Rocky kickstart), driven over the VM's VNC console where the boot needs a key; the installer puts the agent in place, powers off, and the VM is booted from its disk without the ISO. Per-VM NAT unless switch is given; UEFI unless firmware: bios (not Debian/Kali).

| Argument | Type | Required | Description |
|---|---|---|---|
| `cpus` | integer |  |  |
| `desktop` | boolean |  | ISO installs: a desktop (Fedora Workstation, Debian Xfce, Rocky Server with GUI); Kali defaults to its Xfce desktop |
| `disk_gb` | integer |  |  |
| `distro` | `"ubuntu"`, `"debian"`, `"kali"`, `"alpine"`, `"fedora"`, `"rocky"` |  | Default: from the ISO file name |
| `dns` | array |  | Default: 1.1.1.1, 8.8.8.8 |
| `firmware` | `"uefi"`, `"bios"` |  |  |
| `force` | boolean |  | Start even if host memory looks short |
| `gateway` | string |  | Default: .1 of ip's subnet |
| `hostname` | string |  | Default: name |
| `image` | string |  | Cloud image path on this host (or give iso) |
| `ip` | string |  | Static address on the switch adapter, like 192.168.123.11/24; omit for DHCP |
| `iso` | string |  | Installer ISO path (Ubuntu live-server/desktop, Debian netinst/DVD, Kali installer, Alpine, Fedora Server netinst/Everything, Rocky); needs password |
| `memory_mb` | integer |  |  |
| `mtu` | integer |  | MTU of the switch adapter (with ip), e.g. 1280 when the host routes through Tailscale |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `network` | boolean |  | Also a per-VM NAT adapter (for port_forwards) |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `password` | string |  | Secret; only its hash goes into the guest |
| `port_forwards` | array |  | Host-to-guest forwards like tcp::9443-:9443 (needs network) |
| `ssh_key` | string |  | OpenSSH public key line |
| `start` | boolean |  |  |
| `switch` | string |  | Virtual switch for the main adapter |
| `user` | string |  | Sudo user (passwordless sudo) |
| `vnc_port` | integer |  | Default: a free port |

## `vm_linux_apps`

Install apps in a running Linux VM through the guest agent, in the order given; each is idempotent. docker (Docker Engine + compose plugin from Docker's apt repo), hello-world (docker run hello-world), portainer-server (9443, 8000), portainer-agent (9001), nginx-proxy-manager (compose in /opt/nginx-proxy-manager; 80, 81, 443), watchtower, git, curl, htop, unattended-upgrades, node, python. Returns each app's result and output tail; stops at the first failure.

| Argument | Type | Required | Description |
|---|---|---|---|
| `apps` | array | yes |  |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `timeout_s` | integer |  | Per app |

## `vm_database`

Install, detect and manage a database engine in a running VM through the guest agent: PostgreSQL (PGDG repo), MariaDB (distro or MariaDB's repo), Redis (packages.redis.io) and SQL Server (packages.microsoft.com on Ubuntu 22.04/24.04; Microsoft's signed installer on Windows guests, which support SQL Server only). Linux guests: Ubuntu or Debian. Every action is idempotent where it can be. rhyper gets admin access by itself (peer auth as postgres, MariaDB root or rhyper@localhost over unix_socket, an ACL user / SQL login rhyper whose random password is sealed on the host, SYSTEM on Windows) and reports how in `access`; action access with op revoke removes it. Passwords go only into the signed agent request, are never stored or logged and are masked in results. install: packages, config (service at boot, listen address, port, firewall port when ufw/firewalld/Windows Firewall is on), the admin user, an optional database, and a health check over TCP with the password (plus a refused no-password login). SQL Server needs accept_eula: true. Port forwards to the host are VM settings that apply at start: config with forward add/remove changes them while the VM is stopped. drop_database, drop_user, restore and uninstall need confirm: true. query is read-only unless write: true (a guard against mistakes, not a security boundary). import loads a file from the guest backup folder (file), the host (host_path, uploaded) or a URL into database: PostgreSQL .sql and pg_dump custom/tar, MariaDB .sql, Redis RDB/AOF, SQL Server .bak (RESTORE WITH MOVE) or .sql; .gz and .zip unpacked; format detected from name and content; then verified (tables/rows, DBSIZE). copy backs a database up and imports it into target_vm on the same host. import and copy run in the background: poll import_status. A new server: vm_install_linux (Ubuntu 24.04 cloud image, with network and port_forwards) and then install here.

| Argument | Type | Required | Description |
|---|---|---|---|
| `accept_eula` | boolean |  | SQL Server install: you accept Microsoft's licence terms (also for mssql-tools18). Refused without it |
| `action` | `"import"`, `"import_status"`, `"copy"`, `"verify"`, `"install"`, `"detect"`, `"access"`, `"config"`, `"service"`, `"health"`, `"databases"`, `"create_database"`, `"drop_database"`, `"users"`, `"create_user"`, `"set_password"`, `"drop_user"`, `"grant"`, `"revoke"`, `"backup"`, `"backups"`, `"restore"`, `"download"`, `"upload"`, `"query"`, `"logs"`, `"upgrade"`, `"uninstall"` | yes |  |
| `admin_password` | string |  | Its password; used for this call only |
| `admin_user` | string |  | An existing admin login, once, when rhyper cannot get access by itself (Redis without readable requirepass, SQL Server on Linux) |
| `confirm` | boolean |  | Needed by drop_database, drop_user, restore, uninstall and replace |
| `database` | string |  | Database name (Redis: db0-db15). install: an initial database |
| `edition` | `"developer"`, `"express"`, `"evaluation"`, `"standard_developer"`, `"enterprise_developer"` |  | SQL Server edition. Developer is free for development and test only; Express is free with limits (10 GB per database, limited memory and cores) |
| `engine` | `"postgresql"`, `"mariadb"`, `"redis"`, `"mssql"` |  | Needed by every action but detect |
| `file` | string |  | Backup file name in the guest's backup folder (backup: default <database>-<time>; restore, download, upload) |
| `forward` | `"add"`, `"remove"` |  | config: change the VM's port forward (VM stopped) |
| `host_path` | string |  | download/upload: a file on the host running the VM |
| `host_port` | integer |  | install: report the forward to this host port; config with forward: add or remove tcp::<host_port>-:<port> |
| `lines` | integer |  | logs: lines |
| `listen` | `"all"`, `"localhost"` |  | install default: all (needed for port forwards); config: change it |
| `max_rows` | integer |  | query: rows returned (max 10000) |
| `memory_mb` | integer |  | Memory hint: PostgreSQL shared_buffers 1/4, MariaDB buffer pool 1/2, Redis maxmemory, SQL Server memory limit |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `op` | `"start"`, `"stop"`, `"restart"`, `"status"`, `"grant"`, `"revoke"` |  | service: start, stop, restart or status; access: grant (default) or revoke |
| `password` | string |  | Password of user (install, create_user, set_password): 8-128 printable ASCII characters without spaces, quotes, \, ` or $. Never stored |
| `port` | integer |  | Engine port; default 5432, 3306, 6379 or 1433 |
| `privileges` | `"read"`, `"write"`, `"all"` |  | grant |
| `product_key` | string |  | SQL Server product key (Standard/Enterprise) instead of a free edition: XXXXX-XXXXX-XXXXX-XXXXX-XXXXX |
| `replace` | boolean |  | import: overwrite an existing database (with confirm: true); otherwise import refuses one |
| `reset_sa` | boolean |  | SQL Server on Linux, access: reset the sa password (mssql-conf set-sa-password, service restart) to rhyper's sealed secret when no login is known |
| `sql` | string |  | query: SQL (Redis: commands, one per line) |
| `target_database` | string |  | copy: the database name there (default: database) |
| `target_vm` | string |  | copy: the VM (on the same host) that gets the database; the same engine must run there |
| `timeout_s` | integer |  |  |
| `url` | string |  | import: an http(s) URL the guest downloads into its backup folder |
| `user` | string |  | install: admin user (default postgres-style: rhyper_admin; SQL Server: sa). create_user, set_password, drop_user, grant, revoke: the user |
| `version` | string |  | install: PostgreSQL major (default: newest PGDG), MariaDB series like 11.4 (default: the distro's), SQL Server 2022 or 2025 (default: what Microsoft ships for the Ubuntu release); Redis: newest only |
| `wait` | boolean |  | import, copy: wait for the end instead of running in the background (then poll import_status) |
| `write` | boolean |  | query: allow writes |

## `vm_databases`

Databases found in running VMs with a guest agent (installed by rhyper or not): engine, version, port, service state, data folder, unit, size and the host port forward. Results are cached and refreshed in the background (so listing never waits on guests); rescan: true scans now. name: one VM.

| Argument | Type | Required | Description |
|---|---|---|---|
| `name` | string |  | VM name: letters, digits, '-' or '_' |
| `node` | string |  | Run on this rhyper node (see node_list); omit for this machine |
| `rescan` | boolean |  |  |

## `vm_open_folder`

Open a VM's folder (its vm.json, logs and copied disks) in Explorer on this machine, and return the folder's path. Local only.

| Argument | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `open` | boolean |  | false: only return the path |

## `node_info`

This machine's node identity for pairing: TLS certificate fingerprint and remote token (secret). Remote access is on only when the daemon runs with --listen.

No arguments.

## `node_add`

Add another rhyper node. Connects over TLS, checks the certificate fingerprint and the token, then saves it.

| Argument | Type | Required | Description |
|---|---|---|---|
| `address` | string | yes | host:port |
| `fingerprint` | string | yes |  |
| `name` | string | yes | VM name: letters, digits, '-' or '_' |
| `token` | string | yes |  |

## `node_list`

List added nodes and whether each is reachable.

No arguments.

## `node_remove`

Forget a node.

| Argument | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | VM name: letters, digits, '-' or '_' |

## `host_health`

Daemon version and uptime, host CPU busy % since the previous host_health call, physical memory (total and available bytes; memory: total_mb, available_mb, commit_limit_mb, committed_mb), VMs running and stopped, Windows Hypervisor Platform availability, OpenVMM path, and whether the Hyper-V role is enabled.

No arguments.

## `host_settings`

Get the host settings, or change those given: reserve_mb (RAM kept for the host when starting VMs, default 2048), vm_dir (folder for new VMs; empty: RHYPER_HOME), disk_dir (folder for relative disk_create paths) and remote_roots (more folders whose files clients of remote nodes may use, e.g. an ISO library). Returns the settings.

| Argument | Type | Required | Description |
|---|---|---|---|
| `disk_dir` | string |  | absolute path, or empty |
| `remote_roots` | array |  | Existing local folders; remote clients' file paths (disks, drives, ISOs, images, keys) must be in the VM store, vm_dir, disk_dir or one of these |
| `reserve_mb` | integer |  |  |
| `vm_dir` | string |  | absolute path, or empty |

## `host_diagnostics`

Write a support zip (daemon log, VM configs, switches, nodes; secrets left out or redacted) to the runtime dir and return its path.

No arguments.

## `host_storage`

Total and free bytes of the drives holding RHYPER_HOME and the vm_dir and disk_dir host settings.

No arguments.

## `wsl_list`

WSL distros on this machine: name, state, version and whether it is the default.

No arguments.

## `wsl_action`

Start, stop or set_default a WSL distro, or shutdown all of WSL (no name). Distros are never deleted; Docker Desktop's distros are not stopped.

| Argument | Type | Required | Description |
|---|---|---|---|
| `action` | `"start"`, `"stop"`, `"set_default"`, `"shutdown"` | yes |  |
| `name` | string |  |  |

## `wsl_online`

WSL distros that can be installed (wsl --list --online).

No arguments.

## `wsl_install`

Install a WSL distro from wsl_online without launching it.

| Argument | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes |  |

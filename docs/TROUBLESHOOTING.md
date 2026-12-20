# Troubleshooting

rhyperd runs every VM as an OpenVMM process on the Windows Hypervisor Platform (WHP). When a VM
fails to start, rhyperd reports OpenVMM's error; `vm_serial` shows the guest's serial log.

## Windows Hypervisor Platform not enabled

OpenVMM needs the `HypervisorPlatform` Windows feature (WHP). WSL2 only needs `VirtualMachinePlatform`,
so WSL working does not mean WHP is on. Enable it (elevated) and reboot:

```powershell
Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform
```

## Running rhyper inside a VM (nested virtualization)

If the rhyper host is itself a VM, the outer hypervisor must expose virtualization extensions to it
(on Hyper-V: `Set-VMProcessor -VMName <host> -ExposeVirtualizationExtensions $true` while it is off).
Without that, WHP is not available in the host. To run a hypervisor inside a rhyper VM, set the VM's
`nested_virt` setting (OpenVMM `--nested-virt`).

## Nested virtualization in a VM (`nested_virt`)

WHP rejects the hypercall exit OpenVMM needs for VMBus messages on a nested partition, so a `nested_virt` VM
runs without VMBus: Generation 1 (`firmware: bios`, which the Linux installers pick for it), IDE disks and DVDs,
VGA on VNC with a virtio keyboard and tablet, virtio-net NICs, and for Linux the boot disk also on virtio-blk
(Linux's `ata_piix` ignores IDE disks under Hyper-V's BIOS). `vm_install_linux` sets that up (setting `virtio_root`); set `virtio_root` too when switching a Linux VM to
`nested_virt` by hand, or it stops in its initramfs. Its initramfs must also hold `virtio_pci` and `virtio_blk` (Ubuntu 24.04 cloud images have them; a host-only dracut image, as on Fedora or Rocky, may not): before switching, run `dracut -f --add-drivers "virtio_pci virtio_blk"` (dracut) or add both to `/etc/initramfs-tools/modules` and run `update-initramfs -u`. Switching by hand needs a disk that boots with BIOS (a GRUB in the MBR or a BIOS boot partition; a disk with only an EFI boot loader stops before its initramfs), a raw disk image (not VHD or VHDX), and no UEFI-only settings (`secure_boot`, `tpm`). The Debian and Kali ISO installs need UEFI (their BIOS boot menu cannot load the preseed), so `nested_virt` works with their cloud images, not their ISOs. Extra data disks of a nested Linux VM are not visible to it. Linux guests get `/dev/kvm` (Docker, KVM). Windows
Server 2022 Setup did not get past its boot logo without VMBus (debug build, up to 10 minutes per configuration;
Linux's log shows the PCAT firmware still advertises VMBus, `hv_vmbus: hv_post_msg() failed`), so
`vm_install_windows` refuses `nested_virt`.

Stock OpenVMM refuses `--pcat` with `--no-vmbus` and has no `--virtio-input` (nor `--video-resolution`, for
`display_resolution`). `scripts/install.ps1` therefore
ships a patched OpenVMM: it makes `D:\BUILD\openvmm-nested` (`-NestedOpenVmm`) as a git worktree of the
`-OpenVmm` checkout when missing, applies `scripts/openvmm-nested.patch` (against microsoft/openvmm 3410437) once,
and builds there; the `-OpenVmm` checkout itself is not changed. If the patch no longer applies after updating
OpenVMM, the install stops with the `git apply` error. The patch: PCAT without VMBus (no IDE accelerator, high MMIO range kept),
virtio on plain PCI without VMBus (32-bit BAR on the PCAT bus, one chipset name per slot), virtio-blk on PCI, and a
new `virtio_input` device.

## OpenVMM: "failed to find vmbus"

VMBus devices (SCSI disks, network adapters) on a Linux direct-boot VM need the Hyper-V
enlightenments, OpenVMM's `--hv`. rhyperd adds `--hv` itself when a Linux VM has drives, `network`
or a `switch`. If you run OpenVMM by hand with such devices, pass `--hv`. The guest kernel also needs
the Hyper-V VMBus drivers (`hv_vmbus`, `hv_storvsc`, `hv_netvsc`).

## Generation 1 (BIOS) firmware

`firmware: bios` uses Hyper-V's own BIOS from the Windows component store: rhyperd takes the newest
`vmfirmwarepcat.dll` (`amd64_hyperv-vmfirmware-pcat_*`) and `vmemulateddevices.dll`
(`amd64_hyperv-vmemulateddevices_*`) from `%SystemRoot%\WinSxS`. If the error says
"Generation 1 BIOS (vmfirmwarepcat.dll) not found in Windows", this Windows has no copy of those
components; use `firmware: uefi` (Generation 2). BIOS VMs boot from a disk, not a Linux kernel.
Secure Boot and TPM need UEFI firmware.

## TPM

`tpm: true` passes `--tpm` to OpenVMM, which works only with an OpenVMM built with
`cargo build --features tpm`. That build compiles the TPM reference stack and needs Perl, LLVM
(clang) and NASM on `PATH`. Point rhyperd at the binary with `RHYPER_OPENVMM` (default
`D:\BUILD\openvmm\target\debug\openvmm.exe`).

## qemu-img missing

`disk_create`, `disk_convert`, `disk_info` and `vm_create` with a non-raw, non-fixed-VHD disk need
`qemu-img`. The error reads "qemu-img not available ...". Install it (`choco install qemu-img`) or
set `RHYPER_QEMU_IMG` to its full path.

## Virtual switch limits

- Only one `internal` or `nat` switch per host for now: HNS layers them on one vmswitch, so
  `switch_create` refuses a second one ("only one internal or nat switch per host for now").
- `nat` and `internal` switches get a DHCP server from `rhyperd` (HNS's own DHCP serves only HNS
  endpoints): it binds UDP 67 on the host vNIC (`.1`), hands out `.100`-`.199` with gateway and DNS
  at `.1`, and keeps a VM's static MAC on the same address. Leases are in `dhcp-<switch id>.json` in
  the runtime folder. If guests get no lease, a host firewall is dropping the DISCOVER (source
  `0.0.0.0`): Tailscale's WFP rule "Block inbound all (IPv4)" does, even with Windows Firewall off
  (`pktmon` shows "INET: receive inspection"). Then give the guest a static IP in the subnet with the
  gateway at `.1`.
- `vm_create` and `vm_configure` refuse a static `mac` another VM already uses, and `port_forwards` to a
  host port that is already bound (`vm_start` checks again).
- `private` and `external` switches have no such limit; per-VM NAT (`network: true` with
  `port_forwards`) needs no switch.

## Guest agent (`vm_exec`, `vm_shutdown`)

- The VM must be created with `agent: true` and a kernel + initrd (Linux direct boot); Windows guests
  are not supported yet.
- rhyperd reads the agent binary from `RHYPER_AGENT`, default `agent/target/release/rhyper-agent`
  in the source tree. Build it in Docker:
  `docker run --rm -v "<repo>/agent:/src" -w /src rust:1-alpine sh -c "apk add musl-dev && cargo build --release"`.
- The agent runs only commands signed with the per-user host key `%LOCALAPPDATA%\rhyper\host_key`,
  with a strictly increasing counter. A VM created by another Windows user (other key) rejects them.
- It listens on the VM's second serial port (`--com2`, on a 127.0.0.1 port); the guest's own init
  starts after it, so check `vm_serial` if `vm_exec` times out.

## WSL and Docker Desktop

rhyper uses WHP, not the Hyper-V role, so WSL2 and Docker Desktop (WSL2 backend) keep running next
to rhyper VMs. rhyper never deletes a WSL distro.
Docker Desktop's backend cannot be swapped; rhyper Docker host VMs are used through
`docker context use rhyper`. Hyper-V's `NATSwitch` / `HyperV-NAT` is gone without the Hyper-V role;
rhyper provides NAT itself.

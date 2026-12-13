# Linux installs from installer ISOs

`vm_install_linux` with `iso` (instead of `image`) installs a distro from its own installer ISO, unattended:

```json
{ "name": "debian-13", "iso": "D:\\ISO\\debian-13.8.0-amd64-netinst.iso", "password": "<secret>", "user": "rhyper" }
```

It creates the VM (empty raw disk, the ISO and a seed ISO as DVDs, per-VM NAT unless `switch` is given, a VNC
console on a free port unless `vnc_port` is given, UEFI unless `firmware: bios`), starts it and drives the
installer in the background. `vm_install_status` shows the phase; the job is `installing` until the guest agent
answers after the first boot from the disk.

| Distro | Answers | How the installer finds them | Seed label |
|---|---|---|---|
| Ubuntu Server / Desktop (24.04+) | Subiquity autoinstall (`user-data`, `meta-data`) | NoCloud volume; `linux /casper/vmlinuz autoinstall` typed at GRUB's command line so nothing asks for confirmation | `cidata` |
| Debian, Kali | debian-installer preseed (`preseed.cfg` in an extra initrd, `rhyper.cpio`) | GRUB's command line: `search --file /rhyper.cpio`, then `initrd /install.amd/initrd.gz ($s)/rhyper.cpio` | `RHYPERSEED` |
| Alpine | `setup-alpine -e -f answers` (`ERASE_DISKS=/dev/sda`), then `rhyper.sh` adds the user, password, agent, curl | typed at the live root login | `RHYPERSEED` |
| Fedora, Rocky | Anaconda kickstart (`ks.cfg`) | Anaconda reads an `OEMDRV` volume by itself; GRUB's default entry boots | `OEMDRV` |

Boot keys go over VNC. The GRUB menu is recognised by its answer to the arrow keys (Down changes the screen, Up
restores it), then `c` opens the command line. Alpine's login is the first screen that stays still for 8 s.

Every installer writes `RHYPER-SETUP: phase=installing` and `phase=agent-installed` to COM1 (the serial log) and
powers off (autoinstall `shutdown: poweroff`, `debian-installer/exit/poweroff`, kickstart `poweroff`). The daemon
then detaches the ISO and the seed, deletes the seed, starts the VM from its disk and waits for the agent.

The agent goes into the new system from the seed: `install.sh` enables the systemd unit when run in a chroot
(no `/run/systemd/system`) and uses OpenRC (`rhyper-agent.openrc`, supervise-daemon) on Alpine.

## Passwords

`password` is required. Only its SHA-512 crypt hash goes on the seed, which is deleted after the install; the
password itself is not stored in `vm.json` or logs. The user gets sudo (Ubuntu, Debian, Kali: the installer's
first user; Alpine: `wheel` with a sudoers drop-in; Fedora/Rocky: `wheel`); root stays locked except on Alpine.

## Options and limits

- `desktop: true`: Debian with Xfce, Fedora Workstation (`@^workstation-product-environment`), Rocky Server with
  GUI. Kali installs its Xfce desktop unless `desktop: false`. Ubuntu Desktop ISOs install the desktop.
- Debian and Kali need UEFI: their BIOS menu is isolinux, which cannot load an initrd from the seed disc.
- Fedora Live ISOs (Workstation Live) do not take a kickstart: install Workstation from the Server netinst (or
  Everything) ISO with `desktop: true`.
- Disks: 20 GB, 40 GB for desktops and Kali (`disk_gb`).
- No NVRAM is kept, so installs that boot from the disk rely on `\EFI\BOOT\BOOTX64.EFI` (Debian/Kali preseed sets
  `force-efi-extra-removable`).

## Tested (2026-12-13, rhyper on OpenVMM/WHP, per-VM NAT)

| Distro | ISO | Firmware | Result |
|---|---|---|---|
| Ubuntu Server 26.04.1 | ubuntu-26.04.1-live-server-amd64.iso | UEFI | installed, rebooted from disk, agent, curl |
| Ubuntu Server 24.04.5 | ubuntu-24.04.5-live-server-amd64.iso | BIOS | installed, rebooted from disk, agent, curl |
| Debian 13.8 | debian-13.8.0-amd64-netinst.iso | UEFI | installed, rebooted from disk, agent, curl |
| Alpine 3.25 | alpine-virt-3.25.0-x86_64.iso | UEFI | installed, rebooted from disk, agent, curl (e2e test `linux_iso_install_alpine`) |
| Fedora 45 Server | Fedora-Server-netinst-x86_64-45-1.4.iso | UEFI | installed, rebooted from disk, agent, curl |
| Fedora 45 Workstation | same netinst, `desktop: true` | UEFI | as above, GDM and GNOME; the synthetic mouse works |
| Rocky 10.3 | Rocky-10.3-x86_64-minimal.iso | UEFI | installed, rebooted from disk, agent, curl |
| Ubuntu Desktop 24.04.5 | ubuntu-24.04.5.1-desktop-amd64.iso | UEFI | installed, rebooted from disk, agent, curl (not preinstalled; apt), GDM; the synthetic mouse works |
| Ubuntu Desktop 26.04.1 | ubuntu-26.04.1-desktop-amd64.iso | UEFI | as Ubuntu Desktop 24.04 |
| Kali 2026.3 | kali-linux-2026.3-installer-amd64.iso | UEFI | installed with no input (about 37 min), rebooted from disk, agent, curl; kernel 7.1.5+kali |

Pitfalls found on the way: the Desktop installer's late-commands have no `curtin` (the agent goes in with
chroot); BIOS GRUB drops keys typed 10 ms apart (keys are paced 60 ms); Alpine runs a getty on ttyS1, the
agent's port (install.sh comments it out); the BIOS text console is not readable over VNC (installer logs
can be sent to `/dev/ttyS0` and read with `vm_serial`); d-i's apt-cdrom scans every CD drive and waits for "the next disc" when the seed is a CD,
so Debian and Kali get the seed as a read-only disk. Ubuntu Desktop has no `curl` preinstalled.

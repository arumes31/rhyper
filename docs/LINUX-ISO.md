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

//! Unattended Linux installs from a distro's own installer ISO (vm_install_linux with `iso`).
//!
//! - Ubuntu Server and Desktop: Subiquity autoinstall from a `cidata` seed ISO (NoCloud); the `autoinstall` kernel
//!   parameter is typed at GRUB's command line over VNC, so no confirmation is asked.
//! - Debian and Kali: debian-installer preseeding from an extra initrd (preseed.cfg at its root, plus the agent files),
//!   a cpio on the seed ISO that GRUB loads beside the installer's own initrd. UEFI only: the BIOS menu is isolinux,
//!   which cannot read a second disc.
//! - Alpine: typed at the live system's root login: mounts the seed and runs `setup-alpine -f answers`.
//!
//! Each installer reports `RHYPER-SETUP: phase=...` lines on COM1 (the VM's serial log) and powers off. A background
//! thread then detaches the ISO and the seed (which holds the password's SHA-512 hash, never the password), boots the
//! VM from its disk and waits for the guest agent, which the installer put in place.

use crate::screen::Rfb;
use crate::vm::{Drive, Settings, Store, VmConfig};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const KEY_DOWN: u32 = 0xff54;
const KEY_UP: u32 = 0xff52;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Distro { Ubuntu, Debian, Kali, Alpine, Fedora, Rocky }

impl Distro {
    /// From the `distro` argument, else from the ISO's file name.
    pub fn pick(arg: Option<&str>, iso: &str) -> Result<Distro, String> {
        let s = arg.map(str::to_ascii_lowercase).unwrap_or_else(|| std::path::Path::new(iso).file_name().map(|f| f.to_string_lossy().to_ascii_lowercase()).unwrap_or_default());
        for (k, d) in [("ubuntu", Distro::Ubuntu), ("debian", Distro::Debian), ("kali", Distro::Kali), ("alpine", Distro::Alpine), ("fedora", Distro::Fedora), ("rocky", Distro::Rocky)] {
            if s.contains(k) { return Ok(d); }
        }
        Err("distro: ubuntu, debian, kali, alpine, fedora or rocky (not recognised from the ISO's file name)".into())
    }
}

/// `disk`: the target disk device (`/dev/vda` for nested_virt VMs, whose Linux sees the boot disk only on virtio-blk).
pub struct Opts { pub host: String, pub user: String, pub hash: String, pub ssh_key: Option<String>, pub desktop: Option<bool>, pub disk: &'static str }

fn serial(phase: &str) -> String { format!("echo 'RHYPER-SETUP: phase={phase}' > /dev/ttyS0") }

/// Finds the seed among the CD drives and mounts it on /run/rhyper-seed (Ubuntu's live system).
const MOUNT_SEED: &str = "mkdir -p /run/rhyper-seed; for d in /dev/sr*; do mount -o ro $d /run/rhyper-seed 2>/dev/null || continue; \
    [ -f /run/rhyper-seed/install.sh ] && break; umount /run/rhyper-seed; done";

/// Subiquity autoinstall user-data (JSON is YAML). The agent comes from the seed into the target in late-commands
/// (plain chroot: the Desktop installer's late-commands have no curtin on PATH).
pub fn autoinstall(o: &Opts) -> String {
    let late = format!("{MOUNT_SEED}; mkdir -p /target/tmp/rhyper && cp /run/rhyper-seed/install.sh /run/rhyper-seed/agent.pub /run/rhyper-seed/rhyper-agent \
        /run/rhyper-seed/rhyper-agent.service /run/rhyper-seed/rhyper-agent.openrc /target/tmp/rhyper/ && for m in dev proc sys run; do mount --bind /$m /target/$m 2>/dev/null; done; chroot /target sh /tmp/rhyper/install.sh; r=$?; for m in run sys proc dev; do umount /target/$m 2>/dev/null; done; [ $r = 0 ] \
        && rm -rf /target/tmp/rhyper && {}", serial("agent-installed"));
    let mut ssh = json!({ "install-server": true, "allow-pw": true });
    if let Some(k) = &o.ssh_key { ssh["authorized-keys"] = json!([k]); }
    let ai = json!({ "autoinstall": {
        "version": 1,
        "locale": "en_US.UTF-8", "keyboard": { "layout": "us" },
        "identity": { "hostname": o.host, "username": o.user, "realname": o.user, "password": o.hash },
        "ssh": ssh,
        "storage": { "layout": { "name": "direct" } },
        "early-commands": [serial("installing")],
        "late-commands": [late],
        "error-commands": ["echo 'RHYPER-SETUP-FAILED: the installer failed (see /var/log/installer in the live system)' > /dev/ttyS0"],
        // poweroff, not reboot: the watcher detaches the ISO and boots from the disk
        "shutdown": "poweroff",
    } });
    format!("#cloud-config\n{ai}\n")
}

/// debian-installer preseed for Debian (netinst: base system from the mirror) and Kali (installer ISO: desktop from the disc).
pub fn preseed(d: Distro, o: &Opts) -> String {
    let (mirror, dir, tasks) = match d {
        Distro::Kali => ("http.kali.org", "/kali", if o.desktop.unwrap_or(true) { "desktop-xfce, meta-default, standard" } else { "standard" }),
        _ => ("deb.debian.org", "/debian", if o.desktop.unwrap_or(false) { "standard, ssh-server, desktop, xfce-desktop" } else { "standard, ssh-server" }),
    };
    let key = o.ssh_key.as_ref().map(|k| format!(" && mkdir -p /target/home/{u}/.ssh && printf '%s\\n' '{k}' > /target/home/{u}/.ssh/authorized_keys && chmod 700 /target/home/{u}/.ssh && chmod 600 /target/home/{u}/.ssh/authorized_keys && in-target chown -R {u}:{u} /home/{u}/.ssh", u = o.user)).unwrap_or_default();
    let late = format!("cp -r /rhyper /target/tmp/rhyper && in-target sh /tmp/rhyper/install.sh && rm -rf /target/tmp/rhyper{key} && {} || echo 'RHYPER-SETUP-FAILED: preseed late_command failed' > /dev/ttyS0", serial("agent-installed"));
    let mut p = String::new();
    let mut l = |k: &str, t: &str, v: &str| p.push_str(&format!("d-i {k} {t} {v}\n"));
    l("debian-installer/locale", "string", "en_US.UTF-8");
    l("keyboard-configuration/xkb-keymap", "select", "us");
    l("netcfg/choose_interface", "select", "auto");
    l("netcfg/get_hostname", "string", &o.host);
    l("netcfg/hostname", "string", &o.host);
    l("netcfg/get_domain", "string", "");
    l("hw-detect/load_firmware", "boolean", "false");
    l("mirror/country", "string", "manual");
    l("mirror/http/hostname", "string", mirror);
    l("mirror/http/directory", "string", dir);
    l("mirror/http/proxy", "string", "");
    l("apt-setup/use_mirror", "boolean", "true");
    l("apt-setup/cdrom/set-first", "boolean", "false");
    l("apt-setup/disable-cdrom-entries", "boolean", "true");
    l("apt-setup/cdrom/set-next", "boolean", "false");
    l("apt-setup/cdrom/set-failed", "boolean", "false");
    l("passwd/root-login", "boolean", "false");
    l("passwd/user-fullname", "string", &o.user);
    l("passwd/username", "string", &o.user);
    l("passwd/user-password-crypted", "password", &o.hash);
    l("clock-setup/utc", "boolean", "true");
    l("time/zone", "string", "UTC");
    l("clock-setup/ntp", "boolean", "false");
    l("partman-auto/disk", "string", o.disk);
    l("partman-auto/method", "string", "regular");
    l("partman-auto/choose_recipe", "select", "atomic");
    l("partman-lvm/device_remove_lvm", "boolean", "true");
    l("partman-md/device_remove_md", "boolean", "true");
    l("partman-partitioning/confirm_write_new_label", "boolean", "true");
    l("partman/choose_partition", "select", "finish");
    l("partman/confirm", "boolean", "true");
    l("partman/confirm_nooverwrite", "boolean", "true");
    l("partman-efi/non_efi_system", "boolean", "true");
    l("pkgsel/include", "string", "curl sudo openssh-server");
    l("pkgsel/upgrade", "select", "none");
    l("grub-installer/only_debian", "boolean", "true");
    l("grub-installer/bootdev", "string", "default");
    // firmware without saved boot entries (OpenVMM keeps no NVRAM) boots \EFI\BOOT\BOOTX64.EFI
    l("grub-installer/force-efi-extra-removable", "boolean", "true");
    l("finish-install/reboot_in_progress", "note", "");
    l("debian-installer/exit/poweroff", "boolean", "true");
    l("preseed/early_command", "string", &serial("installing"));
    l("preseed/late_command", "string", &late);
    p + &format!("tasksel tasksel/first multiselect {tasks}\npopularity-contest popularity-contest/participate boolean false\n")
}

/// Alpine: the answer file and the script typed at the live root prompt runs (from the seed, mounted on /s).
/// The answer file is sourced by setup-alpine: its repository is the CDN for the live system's release, named directly
/// (edge for an _alpha or _git release, as setup-apkrepos maps them; the script adds the community repository,
/// which -c only adds to a picked mirror),
/// because `-1` (first mirror) needs mirrors.alpinelinux.org, which fails the install whenever that list is down.
pub fn alpine(o: &Opts) -> (String, String) {
    let answers = format!("KEYMAPOPTS=\"us us\"\nHOSTNAMEOPTS={}\nDEVDOPTS=mdev\nINTERFACESOPTS=\"auto lo\niface lo inet loopback\n\nauto eth0\niface eth0 inet dhcp\n\"\n\
        DNSOPTS=none\nTIMEZONEOPTS=UTC\nPROXYOPTS=none\nAPKREPOSOPTS=\"http://dl-cdn.alpinelinux.org/alpine/$(case $(cat /etc/alpine-release) in (*_alpha*|*_git*) echo edge;; (*) echo v$(cut -d. -f1,2 /etc/alpine-release);; esac)/main\"\nUSEROPTS=none\nSSHDOPTS=openssh\nNTPOPTS=none\nDISKOPTS=\"-m sys {}\"\nLBUOPTS=none\nAPKCACHEOPTS=none\n", o.host, o.disk);
    let key = o.ssh_key.as_ref().map(|k| format!("mkdir -p /mnt/home/{u}/.ssh && echo '{k}' > /mnt/home/{u}/.ssh/authorized_keys && chmod 700 /mnt/home/{u}/.ssh && chmod 600 /mnt/home/{u}/.ssh/authorized_keys && chroot /mnt chown -R {u}:{u} /home/{u}/.ssh\n", u = o.user)).unwrap_or_default();
    let script = format!("#!/bin/sh\n# rhyper: unattended Alpine install, run from the seed on /s\nset -e\n{}\n\
        trap \"echo 'RHYPER-SETUP-FAILED: setup-alpine failed' > /dev/ttyS0\" EXIT\n\
        ERASE_DISKS={d} setup-alpine -e -f /s/answers\n\
        root=$(ls {d}[0-9]* | sort | tail -1)\nmount $root /mnt\n\
        r=$(head -n1 /etc/apk/repositories); printf '%s\\n' \"$r\" \"${{r%/main}}/community\" > /mnt/etc/apk/repositories\n\
        mkdir -p /mnt/tmp/rhyper; cp /s/install.sh /s/agent.pub /s/rhyper-agent /s/rhyper-agent.service /s/rhyper-agent.openrc /mnt/tmp/rhyper/\n\
        chroot /mnt sh /tmp/rhyper/install.sh; rm -rf /mnt/tmp/rhyper\n\
        apk --root /mnt add curl sudo || true\n\
        chroot /mnt adduser -D -s /bin/sh {u}\nchroot /mnt addgroup {u} wheel\n\
        mkdir -p /mnt/etc/sudoers.d; echo '%wheel ALL=(ALL:ALL) ALL' > /mnt/etc/sudoers.d/wheel; chmod 440 /mnt/etc/sudoers.d/wheel\n\
        printf '%s\\n' 'root:{h}' '{u}:{h}' | chroot /mnt chpasswd -e\n{key}\
        umount /mnt\n{}\ntrap - EXIT\npoweroff\n", serial("installing"), serial("agent-installed"), u = o.user, h = o.hash, d = o.disk);
    (answers, script)
}

/// Anaconda kickstart (Fedora, Rocky) on an OEMDRV-labelled seed, which Anaconda reads without a boot parameter.
/// No `url`: netinst ISOs use the distro's mirrors, full ISOs their own repository.
pub fn kickstart(d: Distro, o: &Opts) -> String {
    let env = match (d, o.desktop.unwrap_or(false)) {
        (Distro::Fedora, true) => "@^workstation-product-environment",
        (Distro::Fedora, false) => "@^server-product-environment",
        (_, true) => "@^graphical-server-environment",
        _ => "@^minimal-environment",
    };
    let key = o.ssh_key.as_ref().map(|k| format!("sshkey --username={} \"{k}\"\n", o.user)).unwrap_or_default();
    format!("text\nlang en_US.UTF-8\nkeyboard us\ntimezone UTC --utc\nnetwork --bootproto=dhcp --hostname={h} --activate\n\
        rootpw --lock\nuser --name={u} --groups=wheel --iscrypted --password={hash}\n{key}\
        zerombr\nclearpart --all --initlabel\nautopart --type=plain\nbootloader\nfirstboot --disable\n{gui}poweroff\n\
        %packages\n{env}\ncurl\n%end\n\
        %pre\n{start}\n%end\n\
        %post --nochroot\nset -e\ntrap \"echo 'RHYPER-SETUP-FAILED: kickstart post failed' > /dev/ttyS0\" EXIT\nmkdir -p /run/rhyper-seed /mnt/sysimage/tmp/rhyper\nmount -o ro /dev/disk/by-label/OEMDRV /run/rhyper-seed\n\
        cp /run/rhyper-seed/install.sh /run/rhyper-seed/agent.pub /run/rhyper-seed/rhyper-agent /run/rhyper-seed/rhyper-agent.service /run/rhyper-seed/rhyper-agent.openrc /mnt/sysimage/tmp/rhyper/\n\
        chroot /mnt/sysimage sh /tmp/rhyper/install.sh && (chroot /mnt/sysimage restorecon -R /usr/local/bin /etc/rhyper /etc/systemd/system 2>/dev/null || true) && rm -rf /mnt/sysimage/tmp/rhyper\n\
        {done}\ntrap - EXIT\n%end\n\
        %onerror\necho 'RHYPER-SETUP-FAILED: anaconda failed' > /dev/ttyS0\n%end\n",
        h = o.host, u = o.user, hash = o.hash, gui = if o.desktop.unwrap_or(false) { "xconfig --startxonboot\n" } else { "" },
        start = serial("installing"), done = serial("agent-installed"))
}

/// What is typed at GRUB's command line (after 'c'), one line each; Alpine boots straight to its login instead.
pub fn grub_lines(d: Distro, desktop: bool) -> Vec<&'static str> {
    match d {
        Distro::Ubuntu => vec!["linux /casper/vmlinuz autoinstall ---", "initrd /casper/initrd", "boot"],
        Distro::Debian => vec!["search --no-floppy --set=s --file /rhyper.cpio",
            "linux /install.amd/vmlinuz priority=critical ---", "initrd /install.amd/initrd.gz ($s)/rhyper.cpio", "boot"],
        // Kali's own simple-cdd preseed and profiles install the desktop from the disc; ours answers the rest
        Distro::Kali => vec!["search --no-floppy --set=s --file /rhyper.cpio",
            if desktop {
                "linux /install.amd/vmlinuz net.ifnames=0 preseed/file=/cdrom/simple-cdd/default.preseed simple-cdd/profiles=kali,offline desktop=xfce priority=critical ---"
            } else {
                "linux /install.amd/vmlinuz net.ifnames=0 preseed/file=/cdrom/simple-cdd/default.preseed simple-cdd/profiles=kali,offline priority=critical ---"
            },
            "initrd /install.amd/initrd.gz ($s)/rhyper.cpio", "boot"],
        Distro::Alpine | Distro::Fedora | Distro::Rocky => vec![],
    }
}

/// Typed at Alpine's live console: log in as root, mount the seed on /s and run its script.
pub const ALPINE_LOGIN: &str = "root\n";
pub const ALPINE_RUN: &str = "mkdir -p /s; for d in /dev/sr*; do mount -r $d /s 2>/dev/null && [ -f /s/rhyper.sh ] && break; umount /s 2>/dev/null; done; sh /s/rhyper.sh\n";

/// The seed ISO's files for the distro: the answers plus the agent (binary, this VM's public key, installers).
fn seed_files(d: Distro, o: &Opts, agent: Vec<(String, Vec<u8>)>) -> Vec<(String, Vec<u8>)> {
    match d {
        Distro::Ubuntu => {
            let mut f = vec![("user-data".to_string(), autoinstall(o).into_bytes()), ("meta-data".to_string(), format!("instance-id: rhyper-{}\n", o.host).into_bytes())];
            f.extend(agent);
            f
        }
        Distro::Debian | Distro::Kali => {
            let p = preseed(d, o);
            let mut e: Vec<(String, u32, Vec<u8>)> = vec![("preseed.cfg".into(), 0o100644, p.into_bytes()), ("rhyper".into(), 0o040755, vec![])];
            e.extend(agent.into_iter().map(|(n, b)| (format!("rhyper/{n}"), if n == "rhyper-agent" || n.ends_with(".sh") { 0o100755 } else { 0o100644 }, b)));
            let refs: Vec<(&str, u32, &[u8], (u32, u32))> = e.iter().map(|(n, m, b)| (n.as_str(), *m, b.as_slice(), (0, 0))).collect();
            vec![("rhyper.cpio".to_string(), crate::agent::cpio(&refs))]
        }
        Distro::Fedora | Distro::Rocky => {
            let mut f = vec![("ks.cfg".to_string(), kickstart(d, o).into_bytes())];
            f.extend(agent);
            f
        }
        Distro::Alpine => {
            let (answers, script) = alpine(o);
            let mut f = vec![("answers".to_string(), answers.into_bytes()), ("rhyper.sh".to_string(), script.into_bytes())];
            f.extend(agent);
            f
        }
    }
}

/// Whether two frames differ by more than a blinking text cursor (a few hundred bytes).
fn differs(a: &[u8], b: &[u8]) -> bool { a.len() != b.len() || a.iter().zip(b).filter(|(x, y)| x != y).count() > 4096 }

/// Waits for GRUB's menu and types `lines` at its command line. The menu is recognised by its answer to the arrow
/// keys: Down changes the screen and Up restores it exactly (firmware screens do not react; the first Down also
/// stops GRUB's countdown).
fn drive_grub(port: u16, lines: &[&str], deadline: Instant) -> Result<(), String> {
    let mut c = loop {
        match Rfb::connect(port) { Ok(c) => break c, Err(e) if Instant::now() > deadline => return Err(e), Err(_) => std::thread::sleep(Duration::from_secs(1)) }
    };
    let pause = || std::thread::sleep(Duration::from_millis(400));
    loop {
        if Instant::now() > deadline { return Err("GRUB's menu did not show up".into()); }
        c.shot()?;
        let a = c.fb.clone();
        c.tap(KEY_DOWN)?; pause(); c.shot()?;
        let b = c.fb.clone();
        c.tap(KEY_UP)?; pause(); c.shot()?;
        if differs(&a, &b) && !differs(&c.fb, &a) && a.iter().any(|&p| p != 0) { break; }
        std::thread::sleep(Duration::from_millis(600));
    }
    c.tap('c' as u32)?;
    std::thread::sleep(Duration::from_secs(1));
    for l in lines {
        // BIOS GRUB reads a PS/2 keyboard that drops keys sent 10 ms apart: pace them
        for ch in l.chars() { c.tap(ch as u32)?; std::thread::sleep(Duration::from_millis(60)); }
        c.tap(0xff0d)?;
        std::thread::sleep(Duration::from_millis(700));
    }
    Ok(())
}

/// Waits until Alpine's live console has settled at its login prompt, then logs in and runs the seed's script.
fn drive_alpine(port: u16, deadline: Instant) -> Result<(), String> {
    let start = Instant::now();
    let mut c = loop {
        match Rfb::connect(port) { Ok(c) => break c, Err(e) if Instant::now() > deadline => return Err(e), Err(_) => std::thread::sleep(Duration::from_secs(1)) }
    };
    c.shot()?;
    let (mut last, mut since) = (c.fb.clone(), Instant::now());
    // the login prompt is the first screen that stays still for 8 s once the boot has run for 20 s
    loop {
        if Instant::now() > deadline { return Err("Alpine's login prompt did not show up".into()); }
        std::thread::sleep(Duration::from_millis(500));
        c.shot()?;
        if differs(&c.fb, &last) { last = c.fb.clone(); since = Instant::now(); }
        if start.elapsed() > Duration::from_secs(20) && since.elapsed() > Duration::from_secs(8) && last.iter().any(|&p| p != 0) { break; }
    }
    for t in [ALPINE_LOGIN, ALPINE_RUN] {
        for ch in t.chars() { c.tap(if ch == '\n' { 0xff0d } else { ch as u32 })?; std::thread::sleep(Duration::from_millis(60)); }
        std::thread::sleep(Duration::from_secs(3));
    }
    Ok(())
}

/// The last RHYPER-SETUP line of the serial log: Ok(phase) or Err(failure).
fn progress(store: &Store, name: &str) -> Result<Option<String>, String> {
    let log = crate::windows::read_tail_bytes(&store.serial_log(name), 4 << 20);
    let v = crate::windows::parse_status(&log, 1);
    if let Some(f) = v["failed"].as_str() { return Err(f.to_string()); }
    Ok(log.contains("RHYPER-SETUP: phase=").then(|| v["phase"].as_str().unwrap_or("").to_string()))
}

/// The background part: boot driving, waiting for the installer, detaching the media, first boot from disk.
fn watch(store: &Store, name: &str, d: Distro, desktop: bool, vnc: u16, media: &[String]) -> Result<String, String> {
    let job = |m: String| crate::linux::job(name, false, m);
    job("booting the installer".into());
    let deadline = Instant::now() + Duration::from_secs(600);
    match d {
        Distro::Alpine => drive_alpine(vnc, deadline)?,
        // GRUB's default entry boots Anaconda, which finds ks.cfg on the OEMDRV disc by itself
        Distro::Fedora | Distro::Rocky => {}
        _ => drive_grub(vnc, &grub_lines(d, desktop), deadline)?,
    }
    let started = Instant::now();
    job("installer started; waiting for its first progress line on COM1".into());
    let mut seen = false;
    while crate::vm::running(name) {
        std::thread::sleep(Duration::from_secs(5));
        match progress(store, name)? {
            Some(p) => { seen = true; job(format!("installing ({} min): {p}", started.elapsed().as_secs() / 60)); }
            None if started.elapsed() > Duration::from_secs(900) => return Err("no progress from the installer in 15 min: the boot keys may have missed (see vm_screenshot)".into()),
            None => {}
        }
        if started.elapsed() > Duration::from_secs(4 * 3600) { return Err("the installer has run for 4 hours".into()); }
    }
    let log = crate::windows::read_tail_bytes(&store.serial_log(name), 4 << 20);
    if !seen || !log.contains("phase=agent-installed") { return Err("the VM stopped before the installer finished (no agent-installed on COM1)".into()); }
    // the installer powered off: boot from the disk, without the ISO and the seed (it holds the password hash)
    let mins = started.elapsed().as_secs() / 60;
    {
        // under the VM's lock, like a client's vm_start or vm_configure: two starts would open the disk twice
        let op = crate::vm::op_lock(name);
        let _op = crate::vm::lock(&op);
        let mut vm = store.load(name)?;
        vm.settings.drives.retain(|x| !media.contains(&x.path));
        store.save(&vm)?;
        // a client may have started it in the meantime, with the installer media still attached: not the boot we
        // want, and it holds the seed open
        if crate::vm::running(name) { let _ = store.stop(name); }
        let _ = std::fs::remove_file(store.vm_dir(name).join("seed.iso"));
        job(format!("installed in {mins} min; booting from the disk"));
        store.start(name, true)?;
    }
    let up = Instant::now();
    loop {
        std::thread::sleep(Duration::from_secs(5));
        if let Ok((0, out, _)) = store.exec(name, "uname -sr", Duration::from_secs(10)) {
            return Ok(format!("installed in {mins} min, rebooted from the disk; the agent answers ({})", out.trim()));
        }
        if up.elapsed() > Duration::from_secs(900) { return Err("booted from the disk, but the agent does not answer after 15 min".into()); }
        if !crate::vm::running(name) { return Err("the VM stopped during its first boot from the disk".into()); }
    }
}

/// vm_install_linux with `iso`: validates, creates the VM (empty disk, ISO, seed, VNC), starts it and drives the
/// installer in the background (see vm_install_status).
pub fn install(store: &Store, a: &Value) -> Result<String, String> {
    let s = |k: &str| a.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
    let name = s("name").ok_or("missing argument: name")?.to_string();
    crate::vm::valid_name(&name)?;
    let iso = s("iso").ok_or("missing argument: iso")?.to_string();
    if !std::path::Path::new(&iso).is_file() { return Err(format!("file not found: {iso}")); }
    if store.exists(&name) { return Err(format!("VM {name} already exists")); }
    if crate::linux::busy(&name) { return Err(format!("{name} is being installed")); }
    let d = Distro::pick(s("distro"), &iso)?;
    if d == Distro::Fedora && iso.to_ascii_lowercase().contains("live") {
        return Err("Fedora Live ISOs do not take a kickstart: use the Server netinst or Everything ISO, with desktop: true for Workstation".into());
    }
    let password = s("password").ok_or("missing argument: password (ISO installs set it for the user; only its hash goes into the guest)")?;
    let user = s("user").unwrap_or("rhyper").to_string();
    if user == "root" || user.len() > 32 || !user.starts_with(|c: char| c.is_ascii_lowercase()) || !user.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c)) {
        return Err("user: lowercase letters, digits, '_' or '-', not root".into());
    }
    let host = s("hostname").unwrap_or(&name).to_string();
    if host.is_empty() || host.len() > 63 || host.starts_with('-') || host.ends_with('-') || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("hostname: 1-63 letters, digits or '-', not starting or ending with '-'".into());
    }
    let ssh_key = s("ssh_key").map(str::to_string);
    if let Some(k) = &ssh_key {
        if k.contains(['\n', '\r', '\'', '"', '\\', '`', '$']) || (!k.starts_with("ssh-") && !k.starts_with("ecdsa-")) {
            return Err("ssh_key: one OpenSSH public key line without quotes, \\, ` or $".into());
        }
    }
    if !a.get("start").and_then(Value::as_bool).unwrap_or(true) {
        return Err("ISO installs require start: true (they boot the installer immediately)".into());
    }
    let mut settings: Settings = crate::mcp::settings_arg(a, Default::default())?;
    // nested_virt VMs run on the BIOS chipset (no VMBus: VGA and IDE); the image boots either way
    if settings.nested_virt { settings.firmware = "bios".into(); settings.virtio_root = true; }
    // the installers partition every disk they see (kickstart clearpart --all, autoinstall, d-i): attach data disks after
    if settings.drives.iter().any(|d| !d.dvd && !d.read_only) {
        return Err("drives: attach writable disks after the install; the installer would erase them".into());
    }
    if settings.firmware.is_empty() { settings.firmware = "uefi".into(); }
    if settings.firmware == "bios" && matches!(d, Distro::Debian | Distro::Kali) {
        return Err("Debian and Kali ISO installs need UEFI: their BIOS boot menu (isolinux) cannot load the preseed from the seed disc".into());
    }
    crate::linux::install_defaults(&mut settings)?;
    let vnc = settings.vnc_port.unwrap();
    let hash = crate::linux::hash_password(password)?;
    let desktop = a.get("desktop").and_then(Value::as_bool).unwrap_or(d == Distro::Kali);
    let o = Opts { host, user, hash, ssh_key, desktop: a.get("desktop").and_then(Value::as_bool), disk: if settings.virtio_root_disk() { "/dev/vda" } else { "/dev/sda" } };
    let num = |k: &str, def: u64| a.get(k).and_then(Value::as_u64).unwrap_or(def);
    let gb = num("disk_gb", if d == Distro::Kali || o.desktop == Some(true) || iso.to_ascii_lowercase().contains("desktop") { 40 } else { 20 });
    if !(1..=65536).contains(&gb) { return Err("disk_gb must be 1-65536".into()); }
    let dir = store.vm_dir(&name);
    let force = a.get("force").and_then(Value::as_bool).unwrap_or(false);
    let made = std::cell::Cell::new(false);
    let r = (|| -> Result<String, String> {
        store.new_dir(&name)?;
        made.set(true);
        let disk = dir.join("disk.img").display().to_string();
        crate::disk::create(&disk, gb, "raw", None, "")?;
        let seed = dir.join("seed.iso");
        // a placeholder until the VM exists: create checks drive paths, and the seed needs the key create makes
        std::fs::write(&seed, b"").map_err(|e| e.to_string())?;
        settings.drives.push(Drive { path: iso.clone(), dvd: true, read_only: true, ..Default::default() });
        // d-i's apt-cdrom scans every CD drive and waits for "the next disc" when the seed has no packages; a disk it skips
        let seed_dvd = !matches!(d, Distro::Debian | Distro::Kali);
        settings.drives.push(Drive { path: seed.display().to_string(), dvd: seed_dvd, read_only: true, ..Default::default() });
        settings.notes = format!("unattended {d:?} install from {iso} (vm_install_linux)");
        let vm = VmConfig { name: name.clone(), cpus: crate::mcp::u32_arg(a, "cpus")?.unwrap_or(2), memory_mb: crate::mcp::u32_arg(a, "memory_mb")?.unwrap_or(4096), disk: Some(disk), agent: true, settings, ..Default::default() };
        vm.settings.validate(false)?;
        // create first: it makes the VM's agent key, whose public half goes on the seed
        store.create(vm)?;
        let files = seed_files(d, &o, crate::agent_media::files(store, &name, "linux")?);
        crate::agent_media::build_iso(&files, &seed, match d { Distro::Ubuntu => "cidata", Distro::Fedora | Distro::Rocky => "OEMDRV", _ => "RHYPERSEED" }, true)?;
        store.start_picked_vnc(&name, force, a.get("vnc_port").is_none())?;
        Ok(String::new())
    })();
    // the port the VM really got (start_picked_vnc may have picked another)
    let vnc = if r.is_ok() { store.load(&name).ok().and_then(|v| v.settings.vnc_port).unwrap_or(vnc) } else { vnc };
    let msg = match r {
        Err(e) => {
            if made.get() {
                store.abandon_dir(&dir);
                let _ = std::fs::remove_dir_all(&dir);
            }
            return Err(e);
        }
        Ok(m) if !m.is_empty() => return Ok(m),
        Ok(_) => format!("{name} started from {iso} ({d:?}, VNC 127.0.0.1:{vnc}); the installer runs unattended and powers off, then the VM boots from its disk. Poll vm_install_status"),
    };
    let (store, media) = (Store { root: store.root.clone(), openvmm: store.openvmm.clone() }, vec![iso, dir.join("seed.iso").display().to_string()]);
    crate::linux::job(&name, false, "booting the installer");
    std::thread::spawn(move || {
        let r = watch(&store, &name, d, desktop, vnc, &media);
        crate::linux::job(&name, true, r.unwrap_or_else(|e| format!("failed: {e}")));
    });
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn o() -> Opts { Opts { host: "deb".into(), user: "ann".into(), hash: "$6$salt$hash".into(), ssh_key: None, desktop: None, disk: "/dev/sda" } }

    #[test]
    fn iso_install_refuses_writable_data_disks() {
        // the installers erase every disk they see: data disks are attached after the install
        let root = std::env::temp_dir().join(format!("rhyper-isodrv-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let iso = root.join("Rocky-10.3-x86_64-dvd1.iso");
        std::fs::write(&iso, b"x").unwrap();
        let store = crate::vm::Store { root: root.join("vms"), openvmm: "openvmm.exe".into() };
        let a = serde_json::json!({ "name": "rk", "iso": iso, "password": "pw", "drives": [{ "path": root.join("data.img") }] });
        let e = install(&store, &a).unwrap_err();
        assert!(e.contains("attach writable disks after the install"), "{e}");
        assert!(!store.exists("rk"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn distro_from_name() {
        assert_eq!(Distro::pick(None, r"D:\ISO\ubuntu-24.04.5-live-server-amd64.iso").unwrap(), Distro::Ubuntu);
        assert_eq!(Distro::pick(None, "kali-linux-2026.3-installer-amd64.iso").unwrap(), Distro::Kali);
        assert_eq!(Distro::pick(Some("Alpine"), "x.iso").unwrap(), Distro::Alpine);
        assert_eq!(Distro::pick(None, "Rocky-10.3-x86_64-minimal.iso").unwrap(), Distro::Rocky);
        assert!(Distro::pick(None, "arch.iso").is_err());
    }

    #[test]
    fn answers() {
        let u = autoinstall(&o());
        let v: Value = serde_json::from_str(u.strip_prefix("#cloud-config\n").unwrap()).unwrap();
        assert_eq!(v["autoinstall"]["identity"]["password"], "$6$salt$hash");
        assert_eq!(v["autoinstall"]["shutdown"], "poweroff");
        assert!(v["autoinstall"]["late-commands"][0].as_str().unwrap().contains("chroot /target sh /tmp/rhyper/install.sh"));
        let p = preseed(Distro::Debian, &o());
        assert!(p.contains("d-i passwd/user-password-crypted password $6$salt$hash\n") && p.contains("d-i debian-installer/exit/poweroff boolean true"));
        assert!(p.contains("mirror/http/hostname string deb.debian.org") && p.contains("tasksel/first multiselect standard, ssh-server\n"));
        assert!(preseed(Distro::Kali, &o()).contains("http.kali.org") && preseed(Distro::Kali, &o()).contains("desktop-xfce"));
        let (a, s) = alpine(&o());
        assert!(a.contains("DISKOPTS=\"-m sys /dev/sda\"") && s.contains("ERASE_DISKS=/dev/sda setup-alpine -e -f /s/answers") && s.contains("'ann:$6$salt$hash'"));
        assert!(a.contains("APKREPOSOPTS=\"http://dl-cdn.alpinelinux.org/alpine/$(case $(cat /etc/alpine-release) in (*_alpha*|*_git*) echo edge;; (*) echo v$(cut -d. -f1,2 /etc/alpine-release);; esac)/main\""), "no mirror list needed: {a}");
        assert!(grub_lines(Distro::Kali, true)[2].ends_with("($s)/rhyper.cpio"));
        assert!(grub_lines(Distro::Kali, true)[1].contains("desktop=xfce"));
        assert!(!grub_lines(Distro::Kali, false)[1].contains("desktop=xfce"));
        let ps_key = preseed(Distro::Debian, &Opts { ssh_key: Some("ssh-ed25519 AAAA u@h".into()), ..o() });
        assert!(ps_key.contains("authorized_keys") && ps_key.contains("chmod 600"));
        let k = kickstart(Distro::Fedora, &Opts { desktop: Some(true), ..o() });
        assert!(k.contains("user --name=ann --groups=wheel --iscrypted --password=$6$salt$hash\n") && k.contains("@^workstation-product-environment") && k.contains("\npoweroff\n"));
        assert!(kickstart(Distro::Rocky, &o()).contains("@^minimal-environment"));
    }

    #[test]
    fn preseed_cpio() {
        let f = seed_files(Distro::Debian, &o(), vec![("rhyper-agent".into(), b"ELF".to_vec()), ("install.sh".into(), b"#!/bin/sh".to_vec())]);
        assert_eq!(f.len(), 1);
        let c = String::from_utf8_lossy(&f[0].1);
        assert!(c.contains("preseed.cfg\0") && c.contains("rhyper/rhyper-agent\0") && c.contains("TRAILER!!!"));
    }
}

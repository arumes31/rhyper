//! Linux VMs from cloud images (vm_install_linux, vm_install_status) and app stacks in them (vm_linux_apps).
//! The guest agent comes in on the cloud-init seed ISO and is installed on first boot, so no SSH step is needed.

use crate::vm::{Drive, Settings, Store, VmConfig};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

/// Progress of installs this daemon started: VM name -> (done, message).
static JOBS: Mutex<Option<HashMap<String, (bool, String)>>> = Mutex::new(None);

/// Whether a background install of `name` is running.
pub(crate) fn busy(name: &str) -> bool { crate::vm::lock(&JOBS).as_ref().and_then(|j| j.get(name)).is_some_and(|(done, _)| !done) }

/// Drops a VM's install job (vm_delete).
pub(crate) fn forget_job(name: &str) { crate::vm::lock(&JOBS).get_or_insert_with(HashMap::new).remove(name); }

pub(crate) fn job(name: &str, done: bool, msg: impl Into<String>) {
    crate::vm::lock(&JOBS).get_or_insert_with(HashMap::new).insert(name.to_string(), (done, msg.into()));
}

/// "a.b.c.d/len" -> (address, prefix length).
fn cidr(s: &str) -> Option<(std::net::Ipv4Addr, u8)> {
    let (ip, len) = s.split_once('/')?;
    let len: u8 = len.parse().ok().filter(|l| (8..=30).contains(l))?;
    Some((ip.parse().ok()?, len))
}

/// The cloud-init seed: user-data, meta-data and network-config (JSON is valid YAML, so nothing needs escaping),
/// plus the agent files and install.sh, which a runcmd runs from the mounted seed.
fn seed(a: &Value, name: &str, mac: &str, pw_hash: Option<String>, agent: Vec<(String, Vec<u8>)>) -> Result<Vec<(String, Vec<u8>)>, String> {
    let s = |k: &str| a.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
    let host = s("hostname").unwrap_or(name);
    if host.is_empty() || host.len() > 63 || host.starts_with('-') || host.ends_with('-') || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("hostname: 1-63 letters, digits or '-', not starting or ending with '-'".into());
    }
    let user = s("user").unwrap_or("rhyper");
    if user == "root" || user.len() > 32 || !user.starts_with(|c: char| c.is_ascii_lowercase() || c == '_') || !user.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c)) {
        return Err("user: lowercase letters, digits, '_' or '-', not root".into());
    }
    let mut u = json!({ "name": user, "shell": "/bin/bash", "groups": ["sudo"], "sudo": "ALL=(ALL) NOPASSWD:ALL", "lock_passwd": pw_hash.is_none() });
    if let Some(h) = &pw_hash { u["hashed_passwd"] = json!(h); }
    if let Some(k) = s("ssh_key") {
        if k.contains(['\n', '\r']) || !k.starts_with("ssh-") && !k.starts_with("ecdsa-") { return Err("ssh_key: one OpenSSH public key line".into()); }
        u["ssh_authorized_keys"] = json!([k]);
    }
    // the seed DVD holds install.sh, the agent and the VM's public key; find it among the CD drives, or by its label
    // when it is an NVMe namespace (nested_virt VMs have no VMBus SCSI DVD)
    let install = "mkdir -p /run/rhyper-seed; for d in /dev/sr* /dev/disk/by-label/cidata; do mount -o ro $d /run/rhyper-seed 2>/dev/null || continue; \
        if [ -f /run/rhyper-seed/install.sh ]; then sh /run/rhyper-seed/install.sh; umount /run/rhyper-seed; break; fi; umount /run/rhyper-seed; done";
    let user_data = json!({ "hostname": host, "users": [u], "ssh_pwauth": pw_hash.is_some(), "runcmd": [["sh", "-c", install]] });
    let nic = mac.replace('-', ":").to_lowercase();
    // networkd applies the first matching .network file, and netplan names them by id: "lan" (by MAC) wins over "nat"
    let mut eth = serde_json::Map::new();
    match s("ip") {
        Some(ip) => {
            let (addr, len) = cidr(ip).ok_or("ip must look like 192.168.123.11/24")?;
            let o = addr.octets();
            let gw = s("gateway").map(str::to_string).unwrap_or(format!("{}.{}.{}.1", o[0], o[1], o[2]));
            gw.parse::<std::net::Ipv4Addr>().map_err(|_| "gateway must be an IPv4 address")?;
            let dns: Vec<String> = match a.get("dns").and_then(Value::as_array) {
                Some(v) => v.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                None => vec!["1.1.1.1".into(), "8.8.8.8".into()],
            };
            if dns.iter().any(|d| d.parse::<std::net::Ipv4Addr>().is_err()) { return Err("dns: IPv4 addresses".into()); }
            let mut lan = json!({ "match": { "macaddress": nic }, "addresses": [format!("{addr}/{len}")],
                "routes": [{ "to": "default", "via": gw }], "nameservers": { "addresses": dns } });
            if let Some(m) = a.get("mtu").and_then(Value::as_u64) {
                if !(576..=9000).contains(&m) { return Err("mtu must be 576-9000".into()); }
                lan["mtu"] = json!(m);
            }
            eth.insert("lan".into(), lan);
            // the per-VM NAT adapter (port forwards): an address, but no default route or DNS
            eth.insert("nat".into(), json!({ "match": { "name": "e*" }, "dhcp4": true, "dhcp4-overrides": { "use-routes": false, "use-dns": false } }));
        }
        None => { eth.insert("all".into(), json!({ "match": { "name": "e*" }, "dhcp4": true })); }
    }
    let mut f = vec![
        ("user-data".to_string(), format!("#cloud-config\n{user_data}\n").into_bytes()),
        ("meta-data".to_string(), json!({ "instance-id": format!("rhyper-{name}-{}", std::process::id()), "local-hostname": host }).to_string().into_bytes()),
        ("network-config".to_string(), json!({ "version": 2, "ethernets": eth }).to_string().into_bytes()),
    ];
    f.extend(agent);
    Ok(f)
}

/// SHA-512 crypt string ("$6$rounds=5000$salt$hash") for cloud-init, kickstart and preseed
pub(crate) fn hash_password(p: &str) -> Result<String, String> {
    use sha_crypt::PasswordHasher;
    // glibc crypt() reads at most 16 salt characters: 12 random bytes encode to exactly 16
    let mut salt = [0u8; 12];
    getrandom::fill(&mut salt).map_err(|e| e.to_string())?;
    sha_crypt::ShaCrypt::SHA512.hash_password_with_salt(p.as_bytes(), &salt).map(|h| h.to_string()).map_err(|e| format!("hashing the password: {e:?}"))
}

pub(crate) fn random_mac() -> String {
    let mut b = [0u8; 3];
    getrandom::fill(&mut b).expect("OS random generator");
    format!("00-15-5D-{:02X}-{:02X}-{:02X}", b[0], b[1], b[2])
}

/// vm_install_linux: validates, then copies, resizes, seeds, creates and starts in the background (see vm_install_status).
pub fn install(store: &Store, a: &Value) -> Result<String, String> {
    if a.get("iso").is_some_and(|v| !v.is_null()) { return crate::linux_iso::install(store, a); }
    let s = |k: &str| a.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
    let name = s("name").ok_or("missing argument: name")?.to_string();
    crate::vm::valid_name(&name)?;
    let image = s("image").ok_or("missing argument: image (a cloud image, e.g. noble-server-cloudimg-amd64.img)")?.to_string();
    if !std::path::Path::new(&image).is_file() { return Err(format!("file not found: {image}")); }
    if store.exists(&name) { return Err(format!("VM {name} already exists")); }
    if crate::vm::lock(&JOBS).as_ref().and_then(|j| j.get(&name)).is_some_and(|(done, _)| !done) { return Err(format!("{name} is being installed")); }
    let gb = a.get("disk_gb").and_then(Value::as_u64).unwrap_or(20);
    if !(1..=65536).contains(&gb) { return Err("disk_gb must be 1-65536".into()); }
    let mut settings: Settings = crate::mcp::settings_arg(a, Default::default())?;
    // nested_virt VMs run on the BIOS chipset (no VMBus: VGA and IDE); the image boots either way
    if settings.nested_virt { settings.firmware = "bios".into(); settings.virtio_root = true; }
    install_defaults(&mut settings)?;
    if s("ip").is_some() && settings.switch.is_empty() { return Err("ip is for the switch adapter: give switch".into()); }
    let vm = VmConfig {
        name: name.clone(), cpus: crate::mcp::u32_arg(a, "cpus")?.unwrap_or(2),
        memory_mb: crate::mcp::u32_arg(a, "memory_mb")?.unwrap_or(4096),
        kernel: None, initrd: None, cmdline: String::new(), disk: None, pid: None, run: None, agent: true, settings,
    };
    vm.settings.validate(false)?;
    // only the SHA-512 crypt hash goes on the seed; the password itself is used here and dropped
    let pw_hash = match s("password") {
        Some(p) => Some(hash_password(p)?),
        None => None,
    };
    seed(a, &name, &vm.settings.mac, pw_hash.clone(), Vec::new())?; // validate before going to the background
    let start = a.get("start").and_then(Value::as_bool).unwrap_or(true);
    let force = a.get("force").and_then(Value::as_bool).unwrap_or(false);
    let (store, mut a) = (Store { root: store.root.clone(), openvmm: store.openvmm.clone() }, a.clone());
    if let Some(o) = a.as_object_mut() { o.remove("password"); }
    let vm_name = name.clone();
    {
        // check and claim in one step: two calls for one name must not both start copying
        let mut j = crate::vm::lock(&JOBS);
        let j = j.get_or_insert_with(HashMap::new);
        if j.get(&name).is_some_and(|(done, _)| !done) { return Err(format!("{name} is being installed")); }
        j.insert(name.clone(), (false, "copying the image".into()));
    }
    // the VM's operation lock is held until the VM exists: the caller holds it now, this thread takes it next
    let op = crate::vm::op_lock(&name);
    std::thread::spawn(move || {
        let _op = crate::vm::lock(&op);
        let made = std::cell::Cell::new(false);
        let r = (|| -> Result<String, String> {
            let dir = store.new_dir(&name)?;
            made.set(true);
            let disk = dir.join("disk.img").display().to_string();
            crate::disk::convert(&image, &disk, "raw")?;
            job(&name, false, format!("resizing the disk to {gb} GB"));
            crate::disk::resize(&disk, gb, false)?;
            job(&name, false, "building the cloud-init seed");
            let mut vm = vm;
            vm.disk = Some(disk);
            // create first: it makes the VM's agent key, whose public half goes on the seed
            store.create(vm.clone())?;
            let files = seed(&a, &name, &vm.settings.mac, pw_hash, crate::agent_media::files(&store, &name, "linux")?)?;
            let iso = dir.join("seed.iso");
            crate::agent_media::build_iso(&files, &iso, "cidata", true)?; // staging + ISO ACL'd before secrets are written
            let mut vm = store.load(&name)?;
            vm.settings.drives.push(Drive { path: iso.display().to_string(), dvd: true, read_only: true, ..Default::default() });
            store.save(&vm)?;
            if !start { return Ok(format!("created {name}; start it, then poll vm_install_status")); }
            job(&name, false, "starting");
            store.start_picked_vnc(&name, force, a.get("vnc_port").is_none())?;
            Ok(format!("{name} started; cloud-init installs the agent on first boot"))
        })();
        match r {
            Ok(m) => job(&name, true, m),
            Err(e) => {
                // nothing half-made stays behind unless the VM was created
                if made.get() && !store.exists(&name) {
                    let d = store.vm_dir(&name);
                    store.abandon_dir(&d);
                    let _ = std::fs::remove_dir_all(d);
                }
                job(&name, true, format!("failed: {e}"));
            }
        }
    });
    Ok(format!("installing {} in the background; poll vm_install_status", vm_name))
}

/// A vm_install_linux VM: a job for it in this daemon, or its cloud-init seed.
pub fn is_install(store: &Store, name: &str) -> bool {
    crate::vm::lock(&JOBS).as_ref().is_some_and(|j| j.contains_key(name)) || store.vm_dir(name).join("seed.iso").exists()
        // an ISO install keeps no seed afterwards: its notes say where it came from
        || store.load(name).is_ok_and(|vm| vm.settings.notes.ends_with("(vm_install_linux)"))
}

/// vm_install_status (Linux side): the background step, then whether the agent answers and what cloud-init says.
pub fn status(store: &Store, name: &str) -> Result<String, String> {
    let j = crate::vm::lock(&JOBS).as_ref().and_then(|j| j.get(name).cloned());
    if let Some((false, m)) = &j { return Ok(json!({ "phase": "installing", "detail": m }).to_string()); }
    // an ISO install that failed leaves the installer running: say so, not "booting"
    if let Some((true, m)) = &j { if m.starts_with("failed") && store.vm_dir(name).join("seed.iso").exists() { return Ok(json!({ "phase": "failed", "detail": m }).to_string()); } }
    if !store.exists(name) || !crate::vm::running(name) {
        // a failed start is stale once the VM runs (e.g. started by hand afterwards)
        if let Some((true, m)) = &j { if m.starts_with("failed") { return Ok(json!({ "phase": "failed", "detail": m }).to_string()); } }
        store.load(name)?;
        return Ok(json!({ "phase": "stopped", "detail": j.map(|x| x.1) }).to_string());
    }
    match store.exec(name, "echo \"$(cloud-init status 2>/dev/null | sed -n 's/^status: //p')\"; hostname; hostname -I 2>/dev/null || hostname -i", Duration::from_secs(10)) {
        Err(e) => Ok(json!({ "phase": "booting", "detail": format!("the agent does not answer yet ({e})") }).to_string()),
        Ok((0, out, _)) => {
            let l: Vec<&str> = out.lines().collect();
            let ci = l.first().copied().unwrap_or("");
            // ISO installs: no cloud-init (Debian, Alpine) or a disabled one
            let phase = match ci { "done" | "" | "disabled" => "ready", "error" | "degraded" => "ready_with_errors", _ => "cloud-init" };
            Ok(json!({ "phase": phase, "cloud_init": ci, "hostname": l.get(1), "ips": l.get(2).map(|x| x.split_whitespace().collect::<Vec<_>>()) }).to_string())
        }
        Ok((code, out, err)) => Ok(json!({ "phase": "booting", "detail": format!("status probe exited {code}: {}{}", err.trim(), out.trim()) }).to_string()),
    }
}

pub fn tools(name: &Value) -> Value {
    json!([
        { "name": "vm_install_linux", "description": "Create and start a Linux VM from a cloud image (Ubuntu/Debian cloud .img, any disk format): copies it into the VM's folder as a raw disk, resizes it, and boots it with a cloud-init seed ISO that sets hostname, user, password (SHA-512 hash only; never stored in clear) or SSH key, network (static ip on the switch adapter, else DHCP) and installs the rhyper guest agent on first boot. Runs in the background: poll vm_install_status. With iso instead of image: an unattended install from the distro's own installer ISO (Ubuntu Server/Desktop autoinstall, Debian/Kali preseed, Alpine setup-alpine answer file, Fedora/Rocky kickstart), driven over the VM's VNC console where the boot needs a key; the installer puts the agent in place, powers off, and the VM is booted from its disk without the ISO. Per-VM NAT unless switch is given; UEFI unless firmware: bios (not Debian/Kali).",
          "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name, "image": { "type": "string", "description": "Cloud image path on this host (or give iso)" },
            "iso": { "type": "string", "description": "Installer ISO path (Ubuntu live-server/desktop, Debian netinst/DVD, Kali installer, Alpine, Fedora Server netinst/Everything, Rocky); needs password" },
            "distro": { "type": "string", "enum": ["ubuntu", "debian", "kali", "alpine", "fedora", "rocky"], "description": "Default: from the ISO file name" },
            "desktop": { "type": "boolean", "description": "ISO installs: a desktop (Fedora Workstation, Debian Xfce, Rocky Server with GUI); Kali defaults to its Xfce desktop" },
            "firmware": { "type": "string", "enum": ["uefi", "bios"], "default": "uefi" }, "vnc_port": { "type": "integer", "description": "Default: a free port" },
            "cpus": { "type": "integer", "default": 2 }, "memory_mb": { "type": "integer", "default": 4096 }, "disk_gb": { "type": "integer", "default": 20 },
            "hostname": { "type": "string", "description": "Default: name" }, "user": { "type": "string", "default": "rhyper", "description": "Sudo user (passwordless sudo)" },
            "password": { "type": "string", "description": "Secret; only its hash goes into the guest" }, "ssh_key": { "type": "string", "description": "OpenSSH public key line" },
            "switch": { "type": "string", "description": "Virtual switch for the main adapter" }, "network": { "type": "boolean", "description": "Also a per-VM NAT adapter (for port_forwards)" },
            "port_forwards": { "type": "array", "items": { "type": "string" }, "description": "Host-to-guest forwards like tcp::9443-:9443 (needs network)" },
            "ip": { "type": "string", "description": "Static address on the switch adapter, like 192.168.123.11/24; omit for DHCP" },
            "gateway": { "type": "string", "description": "Default: .1 of ip's subnet" }, "dns": { "type": "array", "items": { "type": "string" }, "description": "Default: 1.1.1.1, 8.8.8.8" },
            "mtu": { "type": "integer", "description": "MTU of the switch adapter (with ip), e.g. 1280 when the host routes through Tailscale" },
            "start": { "type": "boolean", "default": true }, "force": { "type": "boolean", "description": "Start even if host memory looks short" } } } },
        { "name": "vm_linux_apps", "description": "Install apps in a running Linux VM through the guest agent, in the order given; each is idempotent. docker (Docker Engine + compose plugin from Docker's apt repo), hello-world (docker run hello-world), portainer-server (9443, 8000), portainer-agent (9001), nginx-proxy-manager (compose in /opt/nginx-proxy-manager; 80, 81, 443), watchtower, git, curl, htop, unattended-upgrades, node, python. Returns each app's result and output tail; stops at the first failure.",
          "inputSchema": { "type": "object", "required": ["name", "apps"], "properties": { "name": name,
            "apps": { "type": "array", "items": { "type": "string", "enum": crate::linux::APPS.iter().map(|x| x.0).collect::<Vec<_>>() } },
            "timeout_s": { "type": "integer", "default": 1800, "description": "Per app" } } } }
    ])
}

const APT: &str = "export DEBIAN_FRONTEND=noninteractive; cloud-init status --wait >/dev/null 2>&1; \
    apt_get() { apt-get -q -o DPkg::Lock::Timeout=600 \"$@\"; }; \
    apt_install() { ls /var/lib/apt/lists/*_Packages >/dev/null 2>&1 || apt_get update; apt_get install -y \"$@\"; }; \
    need_docker() { command -v docker >/dev/null || { echo 'install docker first'; exit 3; }; }; \
    run_once() { n=$1; shift; docker inspect \"$n\" >/dev/null 2>&1 && { docker start \"$n\" >/dev/null; echo \"$n already exists\"; return 0; }; docker run -d --name \"$n\" \"$@\"; }\n";

/// (app, script). Each is idempotent: it checks before it installs or runs.
pub const APPS: &[(&str, &str)] = &[
    ("docker", r#"if command -v docker >/dev/null && docker compose version >/dev/null 2>&1; then docker --version; exit 0; fi
apt_get update && apt_get install -y ca-certificates curl
. /etc/os-release
install -m 0755 -d /etc/apt/keyrings
curl -fsSL "https://download.docker.com/linux/$ID/gpg" -o /etc/apt/keyrings/docker.asc
chmod a+r /etc/apt/keyrings/docker.asc
printf 'Types: deb\nURIs: https://download.docker.com/linux/%s\nSuites: %s\nComponents: stable\nArchitectures: %s\nSigned-By: /etc/apt/keyrings/docker.asc\n' "$ID" "${UBUNTU_CODENAME:-$VERSION_CODENAME}" "$(dpkg --print-architecture)" > /etc/apt/sources.list.d/docker.sources
apt_get update && apt_get install -y docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin
# containers get the uplink's MTU when it is below Docker's 1500 (e.g. a host routing through Tailscale)
dev=$(ip route show default | sed -n 's/.* dev \([^ ]*\).*/\1/p' | head -1)
mtu=""
[ -n "$dev" ] && mtu=$(ip -o link show "$dev" | sed -n 's/.* mtu \([0-9]*\).*/\1/p') || true
if [ -n "$mtu" ] && [ "$mtu" -lt 1500 ] && [ ! -f /etc/docker/daemon.json ]; then mkdir -p /etc/docker; echo "{\"mtu\": $mtu}" > /etc/docker/daemon.json; fi
systemctl enable --now docker
systemctl restart docker
docker --version && docker compose version"#),
    ("hello-world", "need_docker; docker run --rm hello-world"),
    ("portainer-server", "need_docker; docker volume create portainer_data >/dev/null; run_once portainer -p 8000:8000 -p 9443:9443 --restart=always -v /var/run/docker.sock:/var/run/docker.sock -v portainer_data:/data portainer/portainer-ce:lts"),
    ("portainer-agent", "need_docker; run_once portainer_agent -p 9001:9001 --restart=always -v /var/run/docker.sock:/var/run/docker.sock -v /var/lib/docker/volumes:/var/lib/docker/volumes -v /:/host portainer/agent:lts"),
    ("nginx-proxy-manager", r#"need_docker; mkdir -p /opt/nginx-proxy-manager && cd /opt/nginx-proxy-manager
cat > docker-compose.yml <<'EOF'
services:
  app:
    image: 'docker.io/jc21/nginx-proxy-manager:latest'
    restart: unless-stopped
    ports:
      - '80:80'
      - '81:81'
      - '443:443'
    volumes:
      - ./data:/data
      - ./letsencrypt:/etc/letsencrypt
EOF
# compose networks ignore daemon.json's mtu: give this one the uplink's (see docker)
mtu=$(sed -n 's/.*"mtu": *\([0-9]*\).*/\1/p' /etc/docker/daemon.json 2>/dev/null)
[ -n "$mtu" ] && printf 'networks:\n  default:\n    driver_opts:\n      com.docker.network.driver.mtu: "%s"\n' "$mtu" >> docker-compose.yml
docker compose up -d"#),
    // the maintained fork: containrrr/watchtower speaks a Docker API version current engines refuse
    ("watchtower", "need_docker; run_once watchtower --restart unless-stopped -v /var/run/docker.sock:/var/run/docker.sock nickfedor/watchtower"),
    ("git", "apt_install git"),
    ("curl", "apt_install curl"),
    ("htop", "apt_install htop"),
    ("unattended-upgrades", "apt_install unattended-upgrades"),
    ("node", "apt_install nodejs npm && node --version"),
    ("python", "apt_install python3 python3-pip python3-venv && python3 --version"),
];

/// vm_linux_apps: runs each app's script through the agent, in order; stops at the first failure.
pub fn apps(store: &Store, a: &Value) -> Result<String, String> {
    let name = a.get("name").and_then(Value::as_str).ok_or("missing argument: name")?;
    let list: Vec<&str> = a.get("apps").and_then(Value::as_array).ok_or("missing argument: apps")?.iter().filter_map(Value::as_str).collect();
    let t = Duration::from_secs(a.get("timeout_s").and_then(Value::as_u64).unwrap_or(1800).clamp(1, 7200));
    let scripts = list.iter().map(|n| APPS.iter().find(|(a, _)| a == n).map(|x| x.1)
        .ok_or_else(|| format!("unknown app {n}; have: {}", APPS.iter().map(|x| x.0).collect::<Vec<_>>().join(", ")))).collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::new();
    for (app, sh) in list.iter().zip(scripts) {
        let (code, so, se) = store.exec(name, &format!("{APT}set -e\n{sh}"), t)?;
        let tail = |s: &str| s.lines().rev().take(15).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
        out.push(json!({ "app": app, "ok": code == 0, "exit_code": code, "output": tail(&format!("{so}{se}")) }));
        if code != 0 { return Err(serde_json::to_string_pretty(&out).unwrap()); }
    }
    Ok(serde_json::to_string_pretty(&out).unwrap())
}

/// What every Linux install promises in its schema: per-VM NAT unless a switch is given, a static MAC on the switch
/// adapter (vm_docker_link finds the guest by it), and a VNC console on a free port.
pub(crate) fn install_defaults(settings: &mut Settings) -> Result<(), String> {
    if settings.switch.is_empty() { settings.network = true; } // per-VM NAT: its own DHCP and DNS
    if settings.mac.is_empty() && !settings.switch.is_empty() { settings.mac = random_mac(); }
    if settings.vnc_port.is_none() { settings.vnc_port = Some(crate::agent::free_port()?); }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn install_defaults_give_nat_or_a_switch_mac_and_vnc() {
        let mut s = super::Settings::default();
        super::install_defaults(&mut s).unwrap();
        assert!(s.network && s.mac.is_empty() && s.vnc_port.is_some_and(|p| p > 0));
        let mut s = super::Settings { switch: "lab".into(), vnc_port: Some(5901), ..Default::default() };
        super::install_defaults(&mut s).unwrap();
        assert!(!s.network && s.mac.len() == 17 && s.vnc_port == Some(5901));
    }

    use super::*;

    #[test]
    fn install_routing() {
        // vm_install_status sends a VM to the Linux side only when it has a cloud-init seed (or a job here)
        let root = std::env::temp_dir().join(format!("rhyper-route-{}", std::process::id()));
        let store = Store { root: root.clone(), openvmm: "openvmm.exe".into() };
        for n in ["lnx", "win"] { std::fs::create_dir_all(store.vm_dir(n)).unwrap(); }
        std::fs::write(store.vm_dir("lnx").join("seed.iso"), b"x").unwrap();
        assert!(is_install(&store, "lnx"), "seeded VM routes to Linux");
        assert!(!is_install(&store, "win"), "unseeded VM routes to Windows");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn seed_and_catalog() {
        let a = json!({ "user": "lab", "ip": "192.168.123.11/24", "ssh_key": "ssh-ed25519 AAAA x" });
        let f = seed(&a, "lnx-docker1", "00-15-5D-01-02-03", Some("$6$hash".into()), vec![]).unwrap();
        let get = |n: &str| String::from_utf8(f.iter().find(|x| x.0 == n).unwrap().1.clone()).unwrap();
        let ud = get("user-data");
        assert!(ud.starts_with("#cloud-config\n"));
        let v: Value = serde_json::from_str(ud.trim_start_matches("#cloud-config\n")).unwrap();
        assert_eq!(v["users"][0]["hashed_passwd"], "$6$hash");
        assert_eq!(v["hostname"], "lnx-docker1");
        let n: Value = serde_json::from_str(&get("network-config")).unwrap();
        assert_eq!(n["ethernets"]["lan"]["match"]["macaddress"], "00:15:5d:01:02:03");
        assert_eq!(n["ethernets"]["lan"]["routes"][0]["via"], "192.168.123.1");
        assert!(seed(&json!({ "ip": "300.1.1.1/24" }), "x", "", None, vec![]).is_err());
        assert!(seed(&json!({ "user": "Root;rm" }), "x", "", None, vec![]).is_err());
        assert!(seed(&json!({ "ssh_key": "ssh-rsa A\nruncmd" }), "x", "", None, vec![]).is_err());
        let h = hash_password("pw").unwrap();
        use sha_crypt::PasswordVerifier;
        sha_crypt::ShaCrypt::SHA512.verify_password(b"pw", &sha_crypt::PasswordHash::new(&h).unwrap()).unwrap();
        // a field equal to the password, not "pw" anywhere: the random salt and hash may contain it
        assert!(h.starts_with("$6$") && h.split('$').all(|f| f != "pw"), "{h}");
        assert_eq!(h.split('$').nth(3).unwrap().len(), 16, "glibc truncates longer salts: {h}");
        assert!(APPS.iter().all(|(_, s)| !s.contains('\r')));
    }
}

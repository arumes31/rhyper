//! Unattended Windows installs: `vm_install_windows` and `vm_install_status`.
//!
//! The answer file and setup script go on a small ISO (built with Windows' IMAPI2FS) attached as a second DVD.
//! It holds the account passwords, so it lives in `<vm>\install\` with an ACL for the current user only, and is
//! deleted once the guest reports RHYPER-SETUP-DONE (or with the VM). Passwords never go to vm.json or logs.

use crate::vm::{Drive, Settings, Store, VmConfig};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

pub fn tools() -> Value {
    let name = json!({ "type": "string", "description": "VM name: letters, digits, '-' or '_'" });
    let s = json!({ "type": "string" });
    json!([
        { "name": "vm_install_windows", "description": "Create and start a Windows VM (UEFI, Secure Boot with the windows template, TPM, NAT network, VNC) that installs itself unattended from a Windows ISO, then runs C:\\rhyper\\setup.ps1: local users, OpenSSH Server, winget apps, optional Tailscale login, Windows Update until none are left, then it shuts down. Follow it with vm_install_status. The answer media holds the passwords: it stays in the VM's folder with an ACL for the current user only and is deleted after setup finishes or with the VM. A domain join only works when the guest can reach a domain controller over the NAT network.",
          "inputSchema": { "type": "object", "required": ["name", "iso", "admin_user", "admin_password"], "properties": {
            "name": name, "iso": { "type": "string", "description": "Windows 10/11 ISO path" },
            "cpus": { "type": "integer", "default": 2 }, "memory_mb": { "type": "integer", "default": 8192 }, "disk_size_gb": { "type": "integer", "default": 64 },
            "edition": { "type": "string", "description": "image name in the ISO's install.wim/esd, exact or a unique part (e.g. \"Datacenter (Desktop Experience)\"); default: Windows 11 Pro, or Standard (Desktop Experience) on a Server ISO" },
            "locale": { "type": "string", "default": "en-US" }, "timezone": { "type": "string", "default": "UTC", "description": "Windows time zone id, e.g. W. Europe Standard Time" },
            "computer_name": { "type": "string", "description": "default: the VM name (15 characters at most)" },
            "admin_user": s, "admin_password": s,
            "users": { "type": "array", "description": "more local accounts", "items": { "type": "object", "required": ["name", "password"], "properties": { "name": s, "password": s, "admin": { "type": "boolean" }, "full_name": s } } },
            "domain": { "type": "object", "description": "optional unattended domain join (needs a reachable domain controller)", "required": ["name", "join_user", "join_password"], "properties": { "name": s, "join_user": s, "join_password": s, "ou": s } },
            "domain_users": { "type": "array", "items": s, "description": "DOMAIN\\user accounts added to local Administrators" },
            "apps": { "type": "array", "items": s, "description": "catalog names (windows_catalog) or winget package ids" },
            "nested_virt": { "type": "boolean", "default": false, "description": "expose virtualization extensions (Hyper-V, WSL 2, Sandbox, Docker Desktop). The VM is then installed on the BIOS chipset (MBR, no Secure Boot or TPM, so not Windows 11) without VMBus, and the pinned virtio-win drivers (NetKVM network, vioinput VNC keyboard and mouse) are installed first from a DVD" },
            "features": { "type": "array", "items": s, "description": "Windows features before the apps: friendly names (windows_catalog) or raw optional-feature / server-feature names" },
            "windows_updates": { "type": "boolean", "default": true },
            "tailscale_authkey": { "type": "string", "description": "tailscale up --authkey after the apps (install Tailscale.Tailscale in apps)" },
            "tpm": { "type": "boolean", "default": true, "description": "virtual TPM (Windows 11 needs it; Server 2019 does not)" },
            "vnc_port": { "type": "integer", "default": 5950 },
            "ssh_port_forward": { "type": "integer", "description": "host port forwarded to the guest's SSH port 22 (tcp::<port>-:22)" },
            "start": { "type": "boolean", "default": true, "description": "false: create only" },
            "force": { "type": "boolean", "default": false, "description": "start despite the host memory check (see vm_start)" } } } },
        { "name": "vm_install_apps", "description": "Install catalog apps and Windows features on a running Windows VM over SSH (OpenSSH Server, as set up by vm_install_windows), with the same installer logic. Returns at once; follow it with vm_install_status. Features that need a reboot are reported, not rebooted.",
          "inputSchema": { "type": "object", "required": ["name", "user", "password"], "properties": { "name": name,
            "apps": { "type": "array", "items": s, "description": "catalog names (windows_catalog) or winget ids" }, "features": { "type": "array", "items": s },
            "user": { "type": "string", "description": "a local administrator" }, "password": s,
            "ssh_port": { "type": "integer", "description": "host port forwarded to the guest's 22; default: from the VM's port_forwards" } } } },
        { "name": "vm_windows_virtio", "description": "Install the virtio-win NetKVM (network) and vioinput (VNC keyboard and mouse) drivers in a Windows VM, for nested_virt VMs (no VMBus) that were not installed with them. Stopped VM: attaches the pinned, SHA-256-checked virtio-win ISO as a DVD; start it and call again. Running VM with the ISO: installs the drivers through the guest agent (each driver catalog must be validly signed).",
          "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } },
        { "name": "vm_docker_link", "description": "Give a Windows VM a docker CLI that uses a Linux VM's Docker Engine over SSH: makes a key in the Windows guest, authorizes it for linux_user on the Linux VM, pins the Linux VM's SSH host key, writes a machine-wide ssh_config host 'rhyper-docker', and sets DOCKER_HOST=ssh://rhyper-docker machine-wide. Installs the pinned docker CLI if missing. Both VMs must run with the guest agent and share a rhyper switch (or give host); the Linux VM needs Docker (vm_linux_apps docker).",
          "inputSchema": { "type": "object", "required": ["windows", "linux"], "properties": { "windows": name, "linux": name,
            "linux_user": { "type": "string", "default": "rhyper", "description": "account on the Linux VM; it joins the docker group" },
            "windows_user": { "type": "string", "description": "a non-administrator Windows account that may use the key too (administrators always can)" },
            "host": { "type": "string", "description": "address of the Linux VM as the Windows VM reaches it; default: its address on a switch both VMs share" } } } },
        { "name": "windows_catalog", "description": "App names and Windows feature names that vm_install_windows and vm_install_apps accept, with the winget ids or feature names they map to.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "vm_install_status", "description": "Progress of vm_install_windows or vm_install_linux. Windows: phase, progress lines, done or failed from the VM's serial log; once done and the VM is off, deletes the answer media. Linux: phase installing (copy, resize, seed, start), failed, stopped, booting (agent not answering yet), cloud-init (first boot running), ready or ready_with_errors, with hostname and IPs once the agent answers.",
          "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name, "lines": { "type": "integer", "default": 20 } } } }
    ])
}

pub fn call(store: &Store, tool: &str, a: &Value) -> Option<Result<String, String>> {
    match tool {
        "vm_install_windows" => Some(install(store, a)),
        "vm_install_status" => Some(status(store, a)),
        "vm_install_apps" => Some(install_apps(store, a)),
        "windows_catalog" => Some(Ok(serde_json::to_string_pretty(&catalog()).unwrap())),
        "vm_windows_virtio" => Some(windows_virtio(store, a)),
        "vm_docker_link" => Some(docker_link(store, a)),
        _ => None,
    }
}

/// Friendly app names: winget ids, or `script:<name>` for an official install script (see SCRIPTS in setup.ps1).
/// Without winget (Server 2019/2022 when the bootstrap fails), winget ids install from their winget-pkgs manifest.
pub const APPS: &[(&str, &[&str])] = &[
    ("7zip", &["7zip.7zip"]), ("docker-desktop", &["Docker.DockerDesktop"]), ("adobe-reader", &["Adobe.Acrobat.Reader.64-bit"]),
    ("notepad++", &["Notepad++.Notepad++"]), ("vscode", &["Microsoft.VisualStudioCode"]),
    ("vcredist-all", &["Microsoft.VCRedist.2005.x86", "Microsoft.VCRedist.2005.x64", "Microsoft.VCRedist.2008.x86", "Microsoft.VCRedist.2008.x64",
        "Microsoft.VCRedist.2010.x86", "Microsoft.VCRedist.2010.x64", "Microsoft.VCRedist.2012.x86", "Microsoft.VCRedist.2012.x64",
        "Microsoft.VCRedist.2013.x86", "Microsoft.VCRedist.2013.x64", "Microsoft.VCRedist.2015+.x86", "Microsoft.VCRedist.2015+.x64"]),
    ("chrome", &["Google.Chrome"]), ("firefox", &["Mozilla.Firefox"]), ("git", &["Git.Git"]), ("python", &["Python.Python.3.13"]),
    ("nodejs", &["OpenJS.NodeJS.LTS"]), ("powershell7", &["Microsoft.PowerShell"]), ("putty", &["PuTTY.PuTTY"]), ("winscp", &["WinSCP.WinSCP"]),
    ("vlc", &["VideoLAN.VLC"]), ("tailscale", &["Tailscale.Tailscale"]), ("forticlient-vpn", &["script:forticlient-vpn"]),
    // FortiClient VPN is not in winget: Fortinet's official installer (links.fortinet.com/forticlient/win/vpnagent)
    // Anthropic's native installer (code.claude.com/docs/en/setup) and OpenAI's standalone installer (github.com/openai/codex)
    ("claude-cli", &["script:claude-cli"]), ("codex-cli", &["script:codex-cli"]),
    // Docker Engine for Windows containers (process isolation, no nested virtualization); needs the containers feature
    ("docker-ce", &["script:docker-ce"]),
];
/// Friendly feature names: (name, client optional feature(s), server feature); empty: none on that family.
pub const FEATURES: &[(&str, &str, &str)] = &[
    ("telnet", "TelnetClient", "Telnet-Client"), ("hyper-v", "Microsoft-Hyper-V-All", "Hyper-V"),
    ("wsl", "Microsoft-Windows-Subsystem-Linux,VirtualMachinePlatform", "Microsoft-Windows-Subsystem-Linux"),
    ("iis", "IIS-WebServerRole", "Web-Server"), ("containers", "Containers", "Containers"), ("netfx3", "NetFx3", "NET-Framework-Core"),
    ("sandbox", "Containers-DisposableClientVM", ""), ("openssh-server", "", ""),
];
/// Apps and features that need nested virtualization in the guest to run (listed by windows_catalog).
const NESTED: &[&str] = &["docker-desktop", "Docker.DockerDesktop", "hyper-v", "wsl", "sandbox", "Microsoft-Hyper-V-All", "Hyper-V", "VirtualMachinePlatform", "Containers-DisposableClientVM"];

/// Catalog names to winget ids / scripts; a raw id (with a '.') passes through.
pub fn resolve_apps(apps: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for a in apps {
        if let Some((_, ids)) = APPS.iter().find(|(n, _)| n.eq_ignore_ascii_case(a)) { out.extend(ids.iter().map(|s| s.to_string())); continue; }
        if !a.contains('.') || !a.chars().all(|c| c.is_ascii_alphanumeric() || ".-_+".contains(c)) {
            return Err(format!("unknown app {a:?}: give a winget id or one of {}", APPS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")));
        }
        out.push(a.clone());
    }
    Ok(out)
}

/// Feature names to (client, server) names; other names pass through as given on both.
pub fn resolve_features(f: &[String]) -> Result<Vec<(String, String)>, String> {
    f.iter().map(|x| {
        if let Some((_, c, s)) = FEATURES.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(x)) { return Ok((c.to_string(), s.to_string())); }
        if x.is_empty() || !x.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) { return Err(format!("invalid feature {x:?}")); }
        Ok((x.clone(), x.clone()))
    }).collect()
}

pub fn catalog() -> Value {
    json!({ "apps": APPS.iter().map(|(n, ids)| json!({ "name": n, "installs": ids })).collect::<Vec<_>>(),
            "features": FEATURES.iter().map(|(n, c, s)| json!({ "name": n, "client": c, "server": s })).collect::<Vec<_>>(),
            "nested_virt": NESTED })
}

/// XML text and attribute escaping.
fn x(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}
/// PowerShell single-quoted string.
fn q(s: &str) -> String { format!("'{}'", s.replace('\'', "''")) }

pub struct Opts {
    pub edition: String, pub locale: String, pub timezone: String, pub computer_name: String,
    pub admin_user: String, pub admin_password: String,
    /// (name, password, admin, full_name)
    pub users: Vec<(String, String, bool, String)>,
    /// (name, join_user, join_password, ou)
    pub domain: Option<(String, String, String, String)>,
    pub domain_users: Vec<String>, pub apps: Vec<String>, pub windows_updates: bool,
    /// (client, server) feature names
    pub features: Vec<(String, String)>,
    /// nested_virt: BIOS (MBR) layout, and the virtio-win drivers (NetKVM, vioinput) from their DVD before anything else
    pub virtio: bool,
}


fn opts(a: &Value, vm: &str) -> Result<Opts, String> {
    let s = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_string);
    let req = |k: &str| s(k).filter(|v| !v.is_empty()).ok_or(format!("missing argument: {k}"));
    let strs = |k: &str| -> Vec<String> { a.get(k).and_then(Value::as_array).map(|v| v.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default() };
    let users = a.get("users").and_then(Value::as_array).cloned().unwrap_or_default().iter().map(|u| {
        let f = |k: &str| u.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        if f("name").is_empty() || f("password").is_empty() { return Err("each user needs name and password".to_string()); }
        Ok((f("name"), f("password"), u.get("admin").and_then(Value::as_bool).unwrap_or(false), f("full_name")))
    }).collect::<Result<Vec<_>, _>>()?;
    let domain = match a.get("domain").filter(|d| !d.is_null()) {
        Some(d) => {
            let f = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            if f("name").is_empty() || f("join_user").is_empty() || f("join_password").is_empty() { return Err("domain needs name, join_user and join_password".into()); }
            Some((f("name"), f("join_user"), f("join_password"), f("ou")))
        }
        None => None,
    };
    let cn = s("computer_name").unwrap_or_else(|| vm.chars().take(15).collect());
    if cn.is_empty() || cn.len() > 15 || !cn.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') { return Err("computer_name: 1-15 letters, digits or '-'".into()); }
    Ok(Opts {
        edition: s("edition").unwrap_or_default(), locale: s("locale").unwrap_or("en-US".into()),
        timezone: s("timezone").unwrap_or("UTC".into()), computer_name: cn,
        admin_user: req("admin_user")?, admin_password: req("admin_password")?, users, domain,
        domain_users: strs("domain_users"), apps: resolve_apps(&strs("apps"))?, features: resolve_features(&strs("features"))?, windows_updates: a.get("windows_updates").and_then(Value::as_bool).unwrap_or(true),
        virtio: false,
    })
}

/// Generic (non-activating) setup keys, so Setup does not stop at the product key page.
fn generic_key(edition: &str) -> Option<&'static str> {
    let e = edition.to_ascii_lowercase();
    [("pro", "VK7JG-NPHTM-C97JM-9MPGT-3V66T"), ("home", "YTMG3-N6DKC-DKB77-7M9GH-8HVX7"), ("education", "YNMGQ-8RYV3-4PGQ3-C8XTP-7CFBY"), ("enterprise", "XGVPP-NMH47-7TTHJ-W3FW7-8HV2C")]
        .iter().find(|(k, _)| e.ends_with(k)).map(|(_, v)| *v)
}

/// Disk layout: GPT for UEFI; MBR with an active system partition for BIOS (nested_virt VMs).
fn partitions(bios: bool) -> &'static str {
    if bios {
        concat!("<CreatePartitions>\n",
            "        <CreatePartition wcm:action=\"add\"><Order>1</Order><Type>Primary</Type><Size>500</Size></CreatePartition>\n",
            "        <CreatePartition wcm:action=\"add\"><Order>2</Order><Type>Primary</Type><Extend>true</Extend></CreatePartition>\n",
            "      </CreatePartitions><ModifyPartitions>\n",
            "        <ModifyPartition wcm:action=\"add\"><Order>1</Order><PartitionID>1</PartitionID><Format>NTFS</Format><Label>System</Label><Active>true</Active></ModifyPartition>\n",
            "        <ModifyPartition wcm:action=\"add\"><Order>2</Order><PartitionID>2</PartitionID><Format>NTFS</Format><Label>Windows</Label><Letter>C</Letter></ModifyPartition>\n",
            "      </ModifyPartitions>")
    } else {
        concat!("<CreatePartitions>\n",
            "        <CreatePartition wcm:action=\"add\"><Order>1</Order><Type>EFI</Type><Size>260</Size></CreatePartition>\n",
            "        <CreatePartition wcm:action=\"add\"><Order>2</Order><Type>MSR</Type><Size>16</Size></CreatePartition>\n",
            "        <CreatePartition wcm:action=\"add\"><Order>3</Order><Type>Primary</Type><Extend>true</Extend></CreatePartition>\n",
            "      </CreatePartitions><ModifyPartitions>\n",
            "        <ModifyPartition wcm:action=\"add\"><Order>1</Order><PartitionID>1</PartitionID><Format>FAT32</Format><Label>System</Label></ModifyPartition>\n",
            "        <ModifyPartition wcm:action=\"add\"><Order>2</Order><PartitionID>2</PartitionID></ModifyPartition>\n",
            "        <ModifyPartition wcm:action=\"add\"><Order>3</Order><PartitionID>3</PartitionID><Format>NTFS</Format><Label>Windows</Label><Letter>C</Letter></ModifyPartition>\n",
            "      </ModifyPartitions>")
    }
}

pub fn unattend_xml(o: &Opts) -> String {
    let comp = |pass: &str, name: &str, body: &str| format!(
        "    <component name=\"{name}\" processorArchitecture=\"amd64\" publicKeyToken=\"31bf3856ad364e35\" language=\"neutral\" versionScope=\"nonSxS\" xmlns:wcm=\"http://schemas.microsoft.com/WMIConfig/2002/State\">\n{body}    </component>\n").replace("PASS", pass);
    let pw = |p: &str| format!("<Password><Value>{}</Value><PlainText>true</PlainText></Password>", x(p));
    let l = x(&o.locale);
    let intl = format!("      <InputLocale>{l}</InputLocale><SystemLocale>{l}</SystemLocale><UILanguage>{l}</UILanguage><UserLocale>{l}</UserLocale>\n");
    let com1 = |phase: &str, n: u32| format!("<RunSynchronousCommand wcm:action=\"add\"><Order>{n}</Order><Path>cmd /c echo RHYPER-SETUP: phase={phase}&gt;COM1 &amp; exit /b 0</Path></RunSynchronousCommand>");
    let key = generic_key(&o.edition).map(|k| format!("<ProductKey><Key>{k}</Key><WillShowUI>OnError</WillShowUI></ProductKey>")).unwrap_or_default();
    let pe = comp("windowsPE", "Microsoft-Windows-International-Core-WinPE", &format!("      <SetupUILanguage><UILanguage>{l}</UILanguage></SetupUILanguage>\n{intl}"))
        + &comp("windowsPE", "Microsoft-Windows-Setup", &format!(concat!(
            "      <RunSynchronous>{}</RunSynchronous>\n",
            "      <DiskConfiguration><Disk wcm:action=\"add\"><DiskID>0</DiskID><WillWipeDisk>true</WillWipeDisk>{}</Disk></DiskConfiguration>\n",
            "      <ImageInstall><OSImage><InstallFrom><MetaData wcm:action=\"add\"><Key>/IMAGE/NAME</Key><Value>{}</Value></MetaData></InstallFrom>\n",
            "        <InstallTo><DiskID>0</DiskID><PartitionID>{}</PartitionID></InstallTo></OSImage></ImageInstall>\n",
            "      <UserData><AcceptEula>true</AcceptEula>{}</UserData>\n"), com1("windowsPE", 1), partitions(o.virtio), x(&o.edition), if o.virtio { 2 } else { 3 }, key));
    let join = o.domain.as_ref().map(|(d, u, p, ou)| comp("specialize", "Microsoft-Windows-UnattendedJoin", &format!(
        "      <Identification><Credentials><Domain>{}</Domain><Username>{}</Username><Password>{}</Password></Credentials><JoinDomain>{}</JoinDomain>{}</Identification>\n",
        x(d), x(u), x(p), x(d), if ou.is_empty() { String::new() } else { format!("<MachineObjectOU>{}</MachineObjectOU>", x(ou)) }))).unwrap_or_default();
    // copy the setup script from whichever drive holds the answer media
    let copy = "cmd /c for %d in (D E F G H I J K L M N O P) do if exist %d:\\rhyper-setup.ps1 (mkdir C:\\rhyper 2&gt;nul &amp; copy /y %d:\\rhyper-setup.ps1 C:\\rhyper\\setup.ps1)";
    let spec = comp("specialize", "Microsoft-Windows-Shell-Setup", &format!("      <ComputerName>{}</ComputerName><TimeZone>{}</TimeZone>\n", x(&o.computer_name), x(&o.timezone)))
        + &join
        + &comp("specialize", "Microsoft-Windows-Deployment", &format!("      <RunSynchronous>{}<RunSynchronousCommand wcm:action=\"add\"><Order>2</Order><Path>{copy}</Path></RunSynchronousCommand></RunSynchronous>\n", com1("specialize", 1)));
    let account = |n: &str, p: &str, admin: bool, full: &str| format!(
        "        <LocalAccount wcm:action=\"add\"><Name>{}</Name><DisplayName>{}</DisplayName><Group>{}</Group>{}</LocalAccount>\n",
        x(n), x(if full.is_empty() { n } else { full }), if admin { "Administrators" } else { "Users" }, pw(p));
    let accounts: String = std::iter::once(account(&o.admin_user, &o.admin_password, true, "")).chain(o.users.iter().map(|(n, p, a, f)| account(n, p, *a, f))).collect();
    let oobe = comp("oobeSystem", "Microsoft-Windows-International-Core", &intl)
        + &comp("oobeSystem", "Microsoft-Windows-Shell-Setup", &format!(concat!(
            "      <TimeZone>{}</TimeZone>\n",
            "      <OOBE><HideEULAPage>true</HideEULAPage><HideOEMRegistrationScreen>true</HideOEMRegistrationScreen><HideOnlineAccountScreens>true</HideOnlineAccountScreens><HideWirelessSetupInOOBE>true</HideWirelessSetupInOOBE><HideLocalAccountScreen>true</HideLocalAccountScreen><ProtectYourPC>3</ProtectYourPC></OOBE>\n",
            "      <UserAccounts><LocalAccounts>\n{}      </LocalAccounts></UserAccounts>\n",
            "      <AutoLogon><Enabled>true</Enabled><LogonCount>9999</LogonCount><Username>{}</Username>{}</AutoLogon>\n",
            "      <FirstLogonCommands><SynchronousCommand wcm:action=\"add\"><Order>1</Order><CommandLine>powershell -NoProfile -ExecutionPolicy Bypass -File C:\\rhyper\\setup.ps1</CommandLine><Description>rhyper setup</Description></SynchronousCommand></FirstLogonCommands>\n"),
            x(&o.timezone), accounts, x(&o.admin_user), pw(&o.admin_password)));
    format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<unattend xmlns=\"urn:schemas-microsoft-com:unattend\">\n  <settings pass=\"windowsPE\">\n{pe}  </settings>\n  <settings pass=\"specialize\">\n{spec}  </settings>\n  <settings pass=\"oobeSystem\">\n{oobe}  </settings>\n</unattend>\n")
}

/// The setup script. Holds no secrets: the Tailscale key is read from the answer media at run time.
/// `mode`: "setup" (first boot, with resume task, updates and shutdown) or "apps" (vm_install_apps over SSH).
/// docker-ce app and vm_docker_link: the pinned Docker static build for Windows. Its binaries are not Authenticode-signed
/// and Docker publishes no checksum, so the zip's hash is pinned here. To update: take a version from
/// https://download.docker.com/win/static/stable/x86_64/, run `Get-FileHash -Algorithm SHA256` on its zip, change both.
pub const DOCKER_VERSION: &str = "29.10.2";
pub const DOCKER_SHA256: &str = "3438BFA948DBDC580C02D2F8679589A3FF18876192EE5EC999275B27A67B54BF";

pub fn setup_ps1(o: &Opts, mode: &str) -> String {
    let list = |v: &[String]| format!("@({})", v.iter().map(|s| q(s)).collect::<Vec<_>>().join(","));
    let feats = list(&o.features.iter().map(|(c, s)| format!("{c}|{s}")).collect::<Vec<_>>());
    format!("$Apps = {}\n$DomainUsers = {}\n$Updates = ${}\n$AdminUser = {}\n$Features = {feats}\n$Mode = {}\n$Virtio = ${}\n$DockerVersion = '{DOCKER_VERSION}'; $DockerSha256 = '{DOCKER_SHA256}'\n{}", list(&o.apps), list(&o.domain_users), o.windows_updates, q(&o.admin_user), q(mode), o.virtio, SETUP_BODY.replace("VIRTIO_FN\n", &format!("{VIRTIO_FN}\n")))
}

/// Installs NetKVM (virtio-net) and vioinput (virtio keyboard/tablet) from the virtio-win DVD for this Windows
/// version; for nested_virt VMs, which have no VMBus NIC or input. Each catalog must be validly signed.
pub const VIRTIO_FN: &str = r#"function Install-Virtio {
    $v = (Get-Volume | Where-Object { $_.DriveLetter -and (Test-Path "$($_.DriveLetter):\NetKVM") -and (Test-Path "$($_.DriveLetter):\vioinput") } | Select-Object -First 1).DriveLetter
    if (-not $v) { throw 'virtio-win DVD not found' }
    $b = [Environment]::OSVersion.Version.Build
    $os = if ((Get-CimInstance Win32_OperatingSystem).ProductType -ne 1) { if ($b -ge 26100) { '2k25' } elseif ($b -ge 20348) { '2k22' } elseif ($b -ge 17763) { '2k19' } else { '2k16' } } else { if ($b -ge 22000) { 'w11' } else { 'w10' } }
    foreach ($d in 'NetKVM', 'vioinput') {
        $dir = "${v}:\$d\$os\amd64"
        Get-ChildItem $dir -Filter *.cat | ForEach-Object { $s = Get-AuthenticodeSignature $_.FullName; if ($s.Status -ne 'Valid') { throw "$($_.Name) is not validly signed ($($s.Status))" } }
        $out = pnputil.exe /add-driver "$dir\*.inf" /install 2>&1 | Out-String
        if ($LASTEXITCODE -notin 0, 259, 3010) { throw "pnputil $d exited ${LASTEXITCODE}: $out" }
        Say "driver $d ($os) installed"
    }
}"#;

const SETUP_BODY: &str = r#"$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$ProgressPreference = 'SilentlyContinue'
$Dir = 'C:\rhyper'; $Log = "$Dir\setup.log"
New-Item -ItemType Directory -Force $Dir | Out-Null
function Emit($l) {
    Add-Content -Path $Log -Value $l
    try { $p = New-Object System.IO.Ports.SerialPort 'COM1', 115200; $p.Open(); $p.WriteLine($l); $p.Close() } catch {}
}
function Say($m) { Emit "RHYPER-SETUP: $(Get-Date -Format s) $m" }
function Done-State($k) { Test-Path "$Dir\$k.done" }
function Mark($k) { New-Item -ItemType File -Force "$Dir\$k.done" | Out-Null }
function Stop-Autologon {
    $w = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'
    Set-ItemProperty $w AutoAdminLogon '0'; Remove-ItemProperty $w DefaultPassword -ErrorAction SilentlyContinue
    Unregister-ScheduledTask -TaskName 'rhyper-setup' -Confirm:$false -ErrorAction SilentlyContinue
}
# Without winget: the newest manifest of the id in microsoft/winget-pkgs, its x64 (or neutral) installer, silently.
function Install-FromManifest($id) {
    $parts = $id.Split('.')
    $path = "manifests/$($id.Substring(0,1).ToLower())/$($parts -join '/')"
    $h = @{ 'User-Agent' = 'rhyper-setup' }
    # assign first: Windows PowerShell 5 emits a JSON array as one object down a pipeline
    $list = Invoke-RestMethod "https://api.github.com/repos/microsoft/winget-pkgs/contents/$path" -Headers $h
    $vers = $list | Where-Object type -eq 'dir' | ForEach-Object name
    $ver = $vers | Sort-Object { try { [version]($_ -replace '[^0-9.]', '') } catch { [version]'0.0' } } | Select-Object -Last 1
    $y = (Invoke-WebRequest "https://raw.githubusercontent.com/microsoft/winget-pkgs/master/$path/$ver/$id.installer.yaml" -UseBasicParsing -Headers $h).Content
    $blocks = $y -split '(?m)^- '
    $b = ($blocks | Where-Object { $_ -match 'Architecture:\s*x64' -and $_ -notmatch 'Scope:\s*user' } | Select-Object -First 1)
    if (-not $b) { $b = $blocks | Where-Object { $_ -match 'InstallerUrl' } | Select-Object -First 1 }
    $get = { param($k) foreach ($t in @($b, $y)) { if ($t -match "(?m)^\s*${k}:\s*'?([^'\r\n]+)'?") { return $Matches[1].Trim() } } }
    $url = & $get 'InstallerUrl'; $type = & $get 'InstallerType'; $silent = & $get 'Silent'; $sha = & $get 'InstallerSha256'
    if (-not $url) { throw "no installer for $id in winget-pkgs" }
    if ($sha -notmatch '^[0-9A-Fa-f]{64}$') { throw "no InstallerSha256 for $id in winget-pkgs" }
    $ext = if ($type -in 'msi', 'wix' -or $url -match '\.msi$') { 'msi' } else { 'exe' }
    $f = "$env:TEMP\$id.$ext"
    Say "downloading $id $ver ($type) from $url"
    Invoke-WebRequest $url -OutFile $f -UseBasicParsing
    # the manifest's hash (winget checks the same one): a swapped download is not run
    if ((Get-FileHash $f -Algorithm SHA256).Hash -ne $sha.ToUpper()) { Remove-Item $f -Force; throw "$id download does not match its winget-pkgs SHA-256" }
    if ($ext -eq 'msi') { $p = Start-Process msiexec.exe -ArgumentList "/i `"$f`" /qn /norestart" -Wait -PassThru }
    else {
        if (-not $silent) { $silent = @{ inno = '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART'; nullsoft = '/S'; burn = '/quiet /norestart' }[$type] }
        if (-not $silent) { $silent = '/quiet /norestart' }
        $p = Start-Process $f -ArgumentList $silent -Wait -PassThru
    }
    if ($p.ExitCode -notin 0, 3010, 1641) { throw "$id installer exited $($p.ExitCode)" }
}
VIRTIO_FN
function Media-File($n) { Get-PSDrive -PSProvider FileSystem | ForEach-Object { Join-Path $_.Root $n } | Where-Object { Test-Path $_ } | Select-Object -First 1 }
try {
    Say 'phase=setup'
    if ($Mode -eq 'setup' -and -not (Get-ScheduledTask -TaskName 'rhyper-setup' -ErrorAction SilentlyContinue)) {
        # resume after each reboot: autologon, then this task
        $a = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -ExecutionPolicy Bypass -File $Dir\setup.ps1"
        Register-ScheduledTask -TaskName 'rhyper-setup' -Action $a -Trigger (New-ScheduledTaskTrigger -AtLogOn -User $AdminUser) -RunLevel Highest -User $AdminUser | Out-Null
    }
    if ($Virtio -and $Mode -eq 'setup' -and -not (Done-State 'virtio')) {
        Say 'phase=virtio'
        Install-Virtio
        Mark 'virtio'
    }
    if ($Mode -eq 'setup' -and -not (Done-State 'agent')) {
        Say 'phase=agent'
        $m = (Get-Volume | Where-Object { $_.DriveLetter -and (Test-Path "$($_.DriveLetter):\rhyper-agent\install.ps1") } | Select-Object -First 1).DriveLetter
        if (-not $m) { throw 'rhyper agent media not found' }
        powershell.exe -NoProfile -ExecutionPolicy Bypass -File "${m}:\rhyper-agent\install.ps1"
        if ($LASTEXITCODE -ne 0) { throw "rhyper agent install failed ($LASTEXITCODE)" }
        Say 'rhyper agent installed'
        Mark 'agent'
    }
    foreach ($u in $DomainUsers) { try { Add-LocalGroupMember -Group Administrators -Member $u; Say "added $u to Administrators" } catch { Say "domain user ${u}: $_" } }
    # VM console: never blank the display (Windows default turns it off after 10 min idle)
    if ($Mode -eq 'setup') { powercfg /change monitor-timeout-ac 0 | Out-Null; powercfg /change monitor-timeout-dc 0 | Out-Null }
    if ($Mode -eq 'setup' -and -not (Done-State 'ssh')) {
        Say 'phase=ssh'
        $c = Get-WindowsCapability -Online -Name 'OpenSSH.Server*' | Select-Object -First 1
        if ($c.State -ne 'Installed') {
            # the capability comes from Windows Update and can hang for hours (seen on Windows 11 26H2): bounded, then Microsoft's Win32-OpenSSH MSI
            $j = Start-Job { param($n) Add-WindowsCapability -Online -Name $n } -ArgumentList $c.Name
            if (-not (Wait-Job $j -Timeout 900)) {
                Stop-Job $j -ErrorAction SilentlyContinue
                Say 'Add-WindowsCapability OpenSSH.Server timed out after 15 min; installing Win32-OpenSSH (github.com/PowerShell/Win32-OpenSSH)'
                $rel = Invoke-RestMethod 'https://api.github.com/repos/PowerShell/Win32-OpenSSH/releases/latest' -Headers @{ 'User-Agent' = 'rhyper-setup' }
                $u = ($rel.assets | Where-Object name -like 'OpenSSH-Win64-*.msi' | Select-Object -First 1).browser_download_url
                $f = "$env:TEMP\OpenSSH-Win64.msi"; Invoke-WebRequest $u -OutFile $f -UseBasicParsing
                $sig = Get-AuthenticodeSignature $f; if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'Microsoft') { throw 'OpenSSH MSI is not validly signed by Microsoft' }
                $p = Start-Process msiexec.exe "/i `"$f`" /qn /norestart" -Wait -PassThru
                if ($p.ExitCode -notin 0, 3010) { throw "OpenSSH MSI exited $($p.ExitCode)" }
            }
        }
        Set-Service sshd -StartupType Automatic; Start-Service sshd
        Remove-NetFirewallRule -Name 'rhyper-ssh' -ErrorAction SilentlyContinue
        New-NetFirewallRule -Name 'rhyper-ssh' -DisplayName 'OpenSSH Server (rhyper)' -Direction Inbound -Protocol TCP -LocalPort 22 -Action Allow -Profile Any | Out-Null
        Say "sshd $((Get-Service sshd).Status)"
        Mark 'ssh'
    }
    if ($Features.Count -and ($Mode -ne 'setup' -or -not (Done-State 'features'))) {
        Say 'phase=features'
        $server = (Get-CimInstance Win32_OperatingSystem).ProductType -ne 1
        $restart = $false
        foreach ($fs in $Features) {
            $f = $fs.Split('|'); $names = if ($server) { $f[1] } else { $f[0] }
            if (-not $names) { Say "feature ${fs}: not on this OS family, skipped"; continue }
            foreach ($n in $names.Split(',')) {
                try {
                    if ($server) { $r = Install-WindowsFeature -Name $n -IncludeManagementTools; if (-not $r.Success) { throw "not installed ($($r.ExitCode))" }; if ("$($r.RestartNeeded)" -eq 'Yes') { $restart = $true } }
                    else { $r = Enable-WindowsOptionalFeature -Online -FeatureName $n -All -NoRestart; if ($r.RestartNeeded) { $restart = $true } }
                    Say "feature $n enabled ($(if ($server) { 'Install-WindowsFeature' } else { 'Enable-WindowsOptionalFeature' }))"
                } catch { Say "item-failed: feature ${n}: $($_.Exception.Message)" }
            }
        }
        Mark 'features'
        if ($restart) {
            if ($Mode -eq 'setup') { Say 'rebooting for features'; Restart-Computer -Force; exit 0 }
            Say 'features need a reboot'
        }
    }
    $Scripts = @{
        'claude-cli' = { & ([scriptblock]::Create((Invoke-RestMethod 'https://claude.ai/install.ps1'))); if (-not (Test-Path "$env:USERPROFILE\.local\bin\claude.exe")) { throw 'claude.exe not found after install' } }
        'forticlient-vpn' = {
            $f = "$env:TEMP\FortiClientVPNInstaller.exe"
            # links.fortinet.com/forticlient/win/vpnagent redirects here; Invoke-WebRequest fails on that redirect
            Invoke-WebRequest 'https://filestore.fortinet.com/forticlient/downloads/FortiClientVPNInstaller.exe' -OutFile $f -UseBasicParsing
            $sig = Get-AuthenticodeSignature $f; if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'Fortinet') { throw 'installer is not validly signed by Fortinet' }
            # an online downloader: it fetches FortiClientVPN.exe and starts it without /quiet, so that waits on its welcome
            # dialog for ever (seen on Server 2022 and Windows 11). Once the download is there, stop it and run the payload quietly.
            $p = Start-Process $f -ArgumentList '/quiet /norestart' -PassThru
            $full = "$env:TEMP\FortiClientVPN.exe"
            for ($i = 0; $i -lt 180 -and -not $p.HasExited -and -not (Get-Process FortiClientVPN -ErrorAction SilentlyContinue); $i++) { Start-Sleep 10 }
            Get-Process FortiClientVPNInstaller, FortiClientVPN -ErrorAction SilentlyContinue | Stop-Process -Force
            if (-not (Test-Path $full)) { throw 'FortiClient VPN download did not finish in 30 min' }
            $sig = Get-AuthenticodeSignature $full; if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'Fortinet') { throw 'FortiClientVPN.exe is not validly signed by Fortinet' }
            $p = Start-Process $full -ArgumentList '/quiet /norestart' -PassThru
            if (-not $p.WaitForExit(1800000)) { Stop-Process -Id $p.Id -Force; throw 'FortiClientVPN.exe /quiet did not finish in 30 min' }
            if ($p.ExitCode -notin 0, 3010) { throw "FortiClientVPN.exe exited $($p.ExitCode)" }
            if (-not (Test-Path "$env:ProgramFiles\Fortinet\FortiClient\FortiClient.exe")) { throw 'FortiClient.exe not found after install' }
        }
        # Docker Engine (Moby static build from download.docker.com) for Windows containers in process isolation: no
        # Hyper-V, so it runs without nested virtualization. Needs the containers feature (listed before it in features).
        'docker-ce' = {
            if (Get-Service docker -ErrorAction SilentlyContinue) { Start-Service docker; & "$env:ProgramFiles\Docker\docker.exe" version; return }
            $zip = "docker-$DockerVersion.zip"; $f = "$env:TEMP\$zip"
            Invoke-WebRequest "https://download.docker.com/win/static/stable/x86_64/$zip" -OutFile $f -UseBasicParsing
            # the static binaries are not Authenticode-signed and Docker publishes no checksum: the hash is pinned in rhyperd
            $h = (Get-FileHash $f -Algorithm SHA256).Hash
            if ($h -ne $DockerSha256) { Remove-Item $f; throw "$zip SHA-256 $h does not match the pinned $DockerSha256" }
            Expand-Archive $f -DestinationPath $env:ProgramFiles -Force
            $mp = [Environment]::GetEnvironmentVariable('Path', 'Machine'); if ($mp -notlike "*$env:ProgramFiles\Docker*") { [Environment]::SetEnvironmentVariable('Path', "$mp;$env:ProgramFiles\Docker", 'Machine') }
            & "$env:ProgramFiles\Docker\dockerd.exe" --register-service; if ($LASTEXITCODE) { throw "dockerd --register-service exited $LASTEXITCODE" }
            Start-Service docker; & "$env:ProgramFiles\Docker\docker.exe" version
        }
        # the installer asks y/N questions on a console (seen hanging the first-boot setup) unless CODEX_NON_INTERACTIVE is set
        'codex-cli' = { $env:CODEX_NON_INTERACTIVE = '1'; & ([scriptblock]::Create((Invoke-RestMethod 'https://chatgpt.com/codex/install.ps1')))
            if (-not (Test-Path "$env:LOCALAPPDATA\Programs\OpenAI\Codex\bin\codex.exe")) { throw 'codex.exe not found after install' } }
    }
    if ($Apps.Count -and ($Mode -ne 'setup' -or -not (Done-State 'apps'))) {
        Say 'phase=apps'
        $wg = { Get-Command winget.exe -ErrorAction SilentlyContinue }
        for ($i = 0; ($Apps | Where-Object { $_ -notlike 'script:*' }) -and -not (& $wg) -and $i -lt 20; $i++) {
            if ($i -eq 0) { try { Add-AppxPackage -RegisterByFamilyName -MainPackage Microsoft.DesktopAppInstaller_8wekyb3d8bbwe } catch {} }
            Start-Sleep 30
        }
        if (($Apps | Where-Object { $_ -notlike 'script:*' }) -and -not (& $wg)) {
            Say 'bootstrapping winget (Microsoft.WinGet.Client: App Installer, VCLibs, UI.Xaml)'
            # bounded: Repair-WinGetPackageManager was seen spinning for over an hour on Server 2022
            $j = Start-Job {
                Install-PackageProvider -Name NuGet -MinimumVersion 2.8.5.201 -Force | Out-Null
                Set-PSRepository PSGallery -InstallationPolicy Trusted
                Install-Module Microsoft.WinGet.Client -Force -Scope AllUsers
                Repair-WinGetPackageManager -AllUsers -Latest -Force
            }
            if (-not (Wait-Job $j -Timeout 600)) { Stop-Job $j -ErrorAction SilentlyContinue; Say 'winget bootstrap timed out after 10 min' }
            else { try { Receive-Job $j -ErrorAction Stop | Out-Null } catch { Say "winget bootstrap failed: $($_.Exception.Message)" } }
            $env:Path += ";$env:LOCALAPPDATA\Microsoft\WindowsApps"
            # Server: App Installer may install without the alias; call it by path
            $p = Get-ChildItem "$env:ProgramFiles\WindowsApps\Microsoft.DesktopAppInstaller_*_x64__8wekyb3d8bbwe\winget.exe" -ErrorAction SilentlyContinue | Select-Object -Last 1
            if ($p -and -not (& $wg)) { $env:Path += ";$($p.DirectoryName)" }
        }
        $UseWinget = [bool](& $wg)
        if ($UseWinget) { try { & winget.exe --version | Out-Null; if ($LASTEXITCODE) { $UseWinget = $false } } catch { $UseWinget = $false } }
        Say "app installer: $(if ($UseWinget) { 'winget' } else { 'winget-pkgs manifests (winget unavailable)' })"
        foreach ($id in $Apps) {
          try {
            if ($id -like 'script:*') { $n = $id.Substring(7); Say "installing $n (official script)"; & $Scripts[$n]; Say "installed $n (script)"; continue }
            if (-not $UseWinget) { Install-FromManifest $id; Say "installed $id (manifest)"; continue }
            $code = 1
            for ($t = 1; $t -le 3 -and $code -ne 0; $t++) {
                Say "installing $id (try $t)"
                & winget.exe install --id $id --exact --silent --accept-package-agreements --accept-source-agreements --disable-interactivity | Out-Null
                $code = $LASTEXITCODE
                if ($code -eq -1978335189) { $code = 0 } # already installed
            }
            # e.g. Tailscale's installer fails under winget on Windows 11 26H2 (-1978335138): its manifest's installer directly
            if ($code -ne 0) { Say "winget install exited $code; trying the winget-pkgs manifest"; Install-FromManifest $id; Say "installed $id (manifest)"; continue }
            Say "installed $id (winget)"
          } catch { Say "item-failed: ${id}: $($_.Exception.Message)" }
        }
        $k = Media-File 'rhyper-tailscale.key'
        $ts = 'C:\Program Files\Tailscale\tailscale.exe'
        if ($k -and (Test-Path $ts)) {
            $ka = '--authkey=' + (Get-Content $k -Raw).Trim()
            & $ts up $ka --unattended | Out-Null
            Say "tailscale up exited $LASTEXITCODE"
        }
        Mark 'apps'
    }
    if ($Updates) {
        Say 'phase=updates'
        $round = [int](Get-Content "$Dir\rounds" -ErrorAction SilentlyContinue)
        while ($true) {
            $round++; Set-Content "$Dir\rounds" $round
            if ($round -gt 40) { throw 'Windows Update did not converge after 40 rounds' }
            $s = New-Object -ComObject Microsoft.Update.Session
            $r = $null
            for ($t = 1; -not $r; $t++) { try { $r = $s.CreateUpdateSearcher().Search("IsInstalled=0 and IsHidden=0 and Type='Software'") } catch { if ($t -ge 5) { throw }; Say "update search failed: $_"; Start-Sleep 60 } }
            if ($r.Updates.Count -eq 0) { Say 'no updates left'; break }
            $c = New-Object -ComObject Microsoft.Update.UpdateColl
            foreach ($u in $r.Updates) { if (-not $u.EulaAccepted) { $u.AcceptEula() }; [void]$c.Add($u); Say "update: $($u.Title)" }
            try {
                $d = $s.CreateUpdateDownloader(); $d.Updates = $c; [void]$d.Download()
                $n = $s.CreateUpdateInstaller(); $n.Updates = $c; $res = $n.Install()
            } catch { Say "update round $round failed: $($_.Exception.Message)"; Start-Sleep 60; continue }
            $ok = 0; for ($i = 0; $i -lt $c.Count; $i++) { if ($res.GetUpdateResult($i).ResultCode -eq 2) { $ok++ } }
            Say "round $round installed $ok of $($c.Count) updates, result $($res.ResultCode), reboot $($res.RebootRequired)"
            if ($res.RebootRequired) { Say 'rebooting'; Restart-Computer -Force; exit 0 }
            if ($ok -eq 0) { Say 'updates left that do not install; stopping the update loop'; break }
        }
    }
    Say 'phase=done'
    if ($Mode -ne 'setup') { Emit 'RHYPER-SETUP-DONE'; exit 0 }
    Stop-Autologon
    Emit 'RHYPER-SETUP-DONE'
    shutdown.exe /s /t 10
} catch {
    if ($Mode -eq 'setup') { Stop-Autologon }
    Emit "RHYPER-SETUP-FAILED: $($_.Exception.Message)"
}
"#;

fn ps(script: &str, env: &[(&str, &Path)]) -> Result<String, String> {
    let mut c = std::process::Command::new(crate::system32("WindowsPowerShell\\v1.0\\powershell.exe"));
    c.args(["-NoProfile", "-NonInteractive", "-Command", script]).creation_flags(0x0800_0000);
    for (k, v) in env { c.env(k, v); }
    let o = c.output().map_err(|e| format!("powershell: {e}"))?;
    if !o.status.success() { return Err(String::from_utf8_lossy(&o.stderr).trim().to_string()); }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// Image names in the ISO's install.wim/esd (from the WIM header's XML resource).
pub fn editions(iso: &Path) -> Result<Vec<String>, String> {
    let drive = ps("$i = Mount-DiskImage -ImagePath $env:RHYPER_ISO -Access ReadOnly -StorageType ISO -PassThru -ErrorAction Stop; $l = ($i | Get-Volume).DriveLetter; if (-not $l) { throw 'the ISO has no drive letter after mounting' }; $l", &[("RHYPER_ISO", iso)]).map_err(|e| format!("cannot mount {}: {e}", iso.display()))?;
    let r = (|| {
        let root = PathBuf::from(format!("{}:\\sources", drive.lines().last().unwrap_or("").trim()));
        let p = ["install.wim", "install.esd"].iter().map(|f| root.join(f)).find(|p| p.is_file()).ok_or("no sources\\install.wim or install.esd on the ISO")?;
        let mut f = std::fs::File::open(&p).map_err(|e| e.to_string())?;
        let mut h = [0u8; 0x60];
        f.read_exact(&mut h).map_err(|e| e.to_string())?;
        if &h[..8] != b"MSWIM\0\0\0" { return Err(format!("{} is not a WIM", p.display())); }
        let u = |o: usize| u64::from_le_bytes(h[o..o + 8].try_into().unwrap());
        let (size, off) = (u(0x48) & 0x00ff_ffff_ffff_ffff, u(0x50));
        if size > 64 << 20 { return Err("WIM XML too large".into()); }
        let mut b = vec![0u8; size as usize];
        std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(off)).map_err(|e| e.to_string())?;
        f.read_exact(&mut b).map_err(|e| e.to_string())?;
        Ok(wim_names(&b))
    })();
    let _ = ps("Dismount-DiskImage -ImagePath $env:RHYPER_ISO | Out-Null", &[("RHYPER_ISO", iso)]);
    r
}

/// The image to install: an exact name, else the one name containing `want`. Default: Windows 11 Pro, or on a
/// Server ISO the Standard edition with Desktop Experience.
pub fn pick_edition(names: &[String], want: &str) -> Result<String, String> {
    let server = names.iter().any(|n| n.contains("Server"));
    let want = if !want.is_empty() { want } else if server { "Standard (Desktop Experience)" } else { "Windows 11 Pro" };
    let lw = want.to_lowercase();
    if let Some(n) = names.iter().find(|n| n.to_lowercase() == lw) { return Ok(n.clone()); }
    let mut m: Vec<&String> = names.iter().filter(|n| n.to_lowercase().contains(&lw)).collect();
    // "Standard (Desktop Experience)" also matches nothing when names read "...Standard Evaluation (Desktop Experience)"
    // eval ISOs name images "Windows Server 2022 SERVERSTANDARD" (Desktop Experience) and "...SERVERSTANDARDCORE"
    if m.is_empty() {
        if let Some(ed) = ["standard", "datacenter"].iter().find(|e| lw.contains(*e)) {
            let tag = format!("server{ed}{}", if lw.contains("desktop") { "" } else { "core" });
            m = names.iter().filter(|n| n.to_lowercase().ends_with(&tag)).collect();
        }
    }
    if m.is_empty() { m = names.iter().filter(|n| lw.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).all(|w| n.to_lowercase().contains(w))).collect(); }
    match m.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(format!("edition {want:?} is not in the ISO; it has: {}", names.join(", "))),
        _ => Err(format!("edition {want:?} matches several images: {}", m.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

/// `<IMAGE><NAME>` values from the UTF-16LE WIM XML.
fn wim_names(b: &[u8]) -> Vec<String> {
    let s = String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>());
    s.split("<IMAGE ").skip(1).filter_map(|i| i.split("<NAME>").nth(1)?.split("</NAME>").next().map(str::to_string)).collect()
}

/// Taps Enter on the VNC console for the first 25 s, past "Press any key to boot from CD or DVD"; not longer,
/// or it presses Cancel in Windows Setup, which loads in under a minute.
fn tap_keys(port: u16) {
    std::thread::spawn(move || {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(25);
        while std::time::Instant::now() < end {
            let r = (|| -> std::io::Result<()> {
                let mut s = std::net::TcpStream::connect(("127.0.0.1", port))?;
                s.set_read_timeout(Some(std::time::Duration::from_secs(10)))?;
                let mut v = [0u8; 12];
                s.read_exact(&mut v)?;
                s.write_all(b"RFB 003.008\n")?;
                let mut n = [0u8; 1];
                s.read_exact(&mut n)?;
                let mut types = vec![0u8; n[0] as usize];
                s.read_exact(&mut types)?;
                s.write_all(&[1])?; // no authentication
                let mut ok = [0u8; 4];
                s.read_exact(&mut ok)?;
                s.write_all(&[1])?; // shared
                let mut init = [0u8; 24];
                s.read_exact(&mut init)?;
                let mut name = vec![0u8; u32::from_be_bytes(init[20..24].try_into().unwrap()) as usize];
                s.read_exact(&mut name)?;
                while std::time::Instant::now() < end {
                    for down in [1u8, 0] { s.write_all(&[4, down, 0, 0, 0, 0, 0xff, 0x0d])?; }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                Ok(())
            })();
            if r.is_err() { std::thread::sleep(std::time::Duration::from_secs(1)); }
        }
    });
}

/// virtio-win (Red Hat's signed Windows virtio drivers), pinned. To update: take a release from
/// https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/archive-virtio/, compute the ISO's SHA-256 and
/// change both values; Install-Virtio also checks each driver catalog's signature in the guest.
const VIRTIO_WIN: (&str, &str) = ("https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/archive-virtio/virtio-win-0.1.302-1/virtio-win-0.1.302.iso",
    "303f7ae40dad495d6ae474fdc571df58958a4dbc5c37a522d80f9a203867949d");

fn sha256_file(p: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut c = ring::digest::Context::new(&ring::digest::SHA256);
    let mut b = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut b).map_err(|e| e.to_string())?;
        if n == 0 { break; }
        c.update(&b[..n]);
    }
    Ok(c.finish().as_ref().iter().map(|x| format!("{x:02x}")).collect())
}

/// The pinned virtio-win ISO: RHYPER_VIRTIO_WIN, else cached in the runtime folder (downloaded once); verified either way.
pub fn virtio_iso() -> Result<PathBuf, String> {
    let (url, sha) = VIRTIO_WIN;
    let path = match std::env::var_os("RHYPER_VIRTIO_WIN") {
        Some(p) => PathBuf::from(p),
        None => {
            let p = crate::daemon::runtime_dir().join(url.rsplit('/').next().unwrap_or("virtio-win.iso"));
            if !p.is_file() {
                let part = p.with_extension("part");
                let ok = std::process::Command::new("curl.exe").args(["-fsSL", "--retry", "3", "-o"]).arg(&part).arg(url)
                    .creation_flags(0x0800_0000).status().map(|s| s.success()).unwrap_or(false);
                if !ok { let _ = std::fs::remove_file(&part); return Err(format!("downloading {url} failed")); }
                let got = sha256_file(&part)?;
                if got != sha { let _ = std::fs::remove_file(&part); return Err(format!("virtio-win ISO SHA-256 {got} does not match the pinned {sha}")); }
                std::fs::rename(&part, &p).map_err(|e| e.to_string())?;
            }
            p
        }
    };
    let got = sha256_file(&path)?;
    if got != sha { return Err(format!("{}: SHA-256 {got} does not match the pinned virtio-win {sha}", path.display())); }
    Ok(path)
}

fn windows_virtio(store: &Store, a: &Value) -> Result<String, String> {
    let name = a.get("name").and_then(Value::as_str).ok_or("missing argument: name")?;
    let mut vm = store.load(name)?;
    let iso = virtio_iso()?;
    let p = iso.display().to_string();
    if !vm.settings.drives.iter().any(|d| d.path.eq_ignore_ascii_case(&p)) {
        if crate::vm::running(name) { return Err(format!("{name} runs without the virtio-win DVD: stop it, call again to attach it, then start it")); }
        vm.settings.drives.push(Drive { path: p, dvd: true, read_only: true, ..Default::default() });
        store.save(&vm)?;
        return Ok(format!("attached {} to {name}; start it, then call vm_windows_virtio again", iso.display()));
    }
    if !crate::vm::running(name) { return Err(format!("start {name}, then call again")); }
    let script = format!("$ErrorActionPreference = 'Stop'\nfunction Say($l) {{ Write-Output $l }}\n{VIRTIO_FN}\nInstall-Virtio");
    let (code, out, err) = store.agent_call(name, "exec", &script, "", std::time::Duration::from_secs(300))?;
    if code != 0 { return Err(format!("driver install failed ({code}): {}{}", out.trim(), err.trim())); }
    Ok(out.trim().to_string())
}

/// Guest IPv4 addresses through the agent, without loopback and OpenVMM's per-VM NAT (10.0.0.0/24, isolated per VM).
fn shared_ips(store: &Store, name: &str, windows: bool) -> Result<Vec<String>, String> {
    let cmd = if windows { "(Get-NetIPAddress -AddressFamily IPv4).IPAddress" } else { "hostname -I" };
    let (_, out, _) = store.agent_call(name, "exec", cmd, "", std::time::Duration::from_secs(30))?;
    Ok(out.split_whitespace().filter(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok() && !ip.starts_with("127.") && !ip.starts_with("10.0.0.")).map(str::to_string).collect())
}

/// The Linux address in a /24 the Windows VM also has.
fn pick_host(win: &[String], lin: &[String]) -> Option<String> {
    let net = |ip: &str| ip.rsplit_once('.').map(|(n, _)| n.to_string());
    lin.iter().find(|l| win.iter().any(|w| net(w) == net(l))).cloned()
}

fn docker_link(store: &Store, a: &Value) -> Result<String, String> {
    let s = |k: &str| a.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
    let (win, lin) = (s("windows").ok_or("missing argument: windows")?, s("linux").ok_or("missing argument: linux")?);
    let user = s("linux_user").unwrap_or("rhyper");
    if !user.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c)) || user.starts_with('-') { return Err("invalid linux_user".into()); }
    let wuser = s("windows_user");
    if wuser.is_some_and(|u| !u.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))) { return Err("invalid windows_user".into()); }
    let host = match s("host") {
        Some(h) if h.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c)) => h.to_string(),
        Some(_) => return Err("invalid host".into()),
        None => pick_host(&shared_ips(store, win, true)?, &shared_ips(store, lin, false)?)
            .ok_or("the VMs share no network: put both on one rhyper switch (vm_configure switch, with an address on each), or give host")?,
    };
    let t = std::time::Duration::from_secs(120);
    let (code, hostkey, err) = store.agent_call(lin, "exec", &format!(
        "command -v docker >/dev/null || {{ echo 'no docker on this VM: vm_linux_apps docker' >&2; exit 3; }}; id {user} >/dev/null || exit 4; \
         usermod -aG docker {user} && cat /etc/ssh/ssh_host_ed25519_key.pub"), "", t)?;
    if code != 0 { return Err(format!("{lin}: {}", err.trim())); }
    let hostkey = hostkey.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    if !hostkey.starts_with("ssh-ed25519 ") { return Err(format!("{lin}: no ed25519 SSH host key")); }
    let grant = wuser.map(|u| format!(" /grant {u}:R")).unwrap_or_default();
    let ps = format!(r##"$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'
$d = "$env:ProgramData\rhyper\docker"; New-Item -ItemType Directory -Force $d | Out-Null
$k = "$d\id_ed25519"
if (-not (Test-Path $k)) {{ cmd /c "ssh-keygen -q -t ed25519 -N """" -C rhyper-docker -f $k"; if ($LASTEXITCODE) {{ throw "ssh-keygen exited $LASTEXITCODE" }} }}
# OpenSSH refuses a private key others can read: SYSTEM, Administrators and the given user only
icacls $k /inheritance:r /grant SYSTEM:F /grant Administrators:F{grant} | Out-Null
Set-Content "$d\known_hosts" '{host} {hostkey}' -Encoding ascii
$c = "$env:ProgramData\ssh\ssh_config"; New-Item -ItemType Directory -Force (Split-Path $c) | Out-Null
$old = if (Test-Path $c) {{ (Get-Content $c -Raw) -replace '(?s)# rhyper-docker begin.*?# rhyper-docker end\r?\n?', '' }} else {{ '' }}
Set-Content $c ($old + "# rhyper-docker begin`nHost rhyper-docker`n  HostName {host}`n  User {user}`n  IdentityFile $k`n  UserKnownHostsFile $d\known_hosts`n  StrictHostKeyChecking yes`n# rhyper-docker end`n") -Encoding ascii
[Environment]::SetEnvironmentVariable('DOCKER_HOST', 'ssh://rhyper-docker', 'Machine')
$exe = "$env:ProgramFiles\Docker\docker.exe"
if (-not (Test-Path $exe)) {{
    $zip = "$env:TEMP\docker-{DOCKER_VERSION}.zip"
    Invoke-WebRequest "https://download.docker.com/win/static/stable/x86_64/docker-{DOCKER_VERSION}.zip" -OutFile $zip -UseBasicParsing
    $h = (Get-FileHash $zip -Algorithm SHA256).Hash; if ($h -ne '{DOCKER_SHA256}') {{ Remove-Item $zip; throw "docker zip SHA-256 $h does not match the pinned {DOCKER_SHA256}" }}
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $z = [IO.Compression.ZipFile]::OpenRead($zip); New-Item -ItemType Directory -Force (Split-Path $exe) | Out-Null
    try {{ [IO.Compression.ZipFileExtensions]::ExtractToFile(($z.Entries | Where-Object FullName -eq 'docker/docker.exe'), $exe, $true) }} finally {{ $z.Dispose() }}
    $mp = [Environment]::GetEnvironmentVariable('Path', 'Machine'); if ($mp -notlike "*$(Split-Path $exe)*") {{ [Environment]::SetEnvironmentVariable('Path', "$mp;$(Split-Path $exe)", 'Machine') }}
}}
Get-Content "$k.pub""##);
    let (code, out, err) = store.agent_call(win, "exec", &ps, "", std::time::Duration::from_secs(300))?;
    let pubkey = out.lines().map(str::trim).find(|l| l.starts_with("ssh-ed25519 ")).map(str::to_string);
    let Some(pubkey) = pubkey.filter(|_| code == 0) else { return Err(format!("{win}: {}{}", out.trim(), err.trim())) };
    if pubkey.contains(['\'', '\n']) { return Err("unexpected public key".into()); }
    let (code, _, err) = store.agent_call(lin, "exec", &format!(
        "h=$(getent passwd {user} | cut -d: -f6) && mkdir -p $h/.ssh && touch $h/.ssh/authorized_keys && \
         (grep -qxF '{pubkey}' $h/.ssh/authorized_keys || echo '{pubkey}' >> $h/.ssh/authorized_keys) && \
         chown -R {user}: $h/.ssh && chmod 700 $h/.ssh && chmod 600 $h/.ssh/authorized_keys"), "", t)?;
    if code != 0 { return Err(format!("{lin}: {}", err.trim())); }
    Ok(format!("{win}: DOCKER_HOST=ssh://rhyper-docker ({user}@{host}, host key pinned) for new sessions; docker uses {lin}'s engine"))
}

fn media_dir(store: &Store, name: &str) -> PathBuf { store.vm_dir(name).join("install") }

/// Builds `<vm>\install\answers.iso` from the files; the folder gets an ACL for the current user only first.
fn build_media(dir: &Path, files: &[(String, Vec<u8>)]) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // a fresh DACL: this user only, nothing inherited or explicit from elsewhere
    crate::agent_media::private(dir)?;
    let iso = dir.join("answers.iso");
    crate::agent_media::build_iso(files, &iso, "RHYPER").map(|_| iso)
}

fn install(store: &Store, a: &Value) -> Result<String, String> {
    let name = a.get("name").and_then(Value::as_str).ok_or("missing argument: name")?.to_string();
    crate::vm::valid_name(&name)?;
    if store.exists(&name) { return Err(format!("VM {name} already exists")); }
    let iso = PathBuf::from(a.get("iso").and_then(Value::as_str).ok_or("missing argument: iso")?);
    if !iso.is_file() { return Err(format!("file not found: {}", iso.display())); }
    let mut o = opts(a, &name)?;
    let nested = a.get("nested_virt").and_then(Value::as_bool).unwrap_or(false);
    o.virtio = nested;
    // fetched (or found) and verified before anything is created
    let virtio = if nested { Some(virtio_iso()?) } else { None };
    let names = editions(&iso)?;
    o.edition = pick_edition(&names, &o.edition)?;
    let num = |k: &str, d: u64| a.get(k).and_then(Value::as_u64).unwrap_or(d);
    let vnc = num("vnc_port", 5950) as u16;
    let dir = store.vm_dir(&name);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let r = (|| {
        let disk = dir.join("disk.vhd").display().to_string();
        crate::disk::create(&disk, num("disk_size_gb", 64), "vhd", None, "fixed")?;
        let (xml, script) = (unattend_xml(&o), setup_ps1(&o, "setup"));
        let key = a.get("tailscale_authkey").and_then(Value::as_str).filter(|k| !k.is_empty());
        let mut files = vec![("autounattend.xml".to_string(), xml.into_bytes()), ("rhyper-setup.ps1".to_string(), script.into_bytes())];
        if let Some(k) = key { files.push(("rhyper-tailscale.key".into(), k.as_bytes().to_vec())); }
        // the Windows guest agent (exe, this VM's public key, installer)
        files.extend(crate::agent_media::files(store, &name, "windows")?.into_iter().map(|(n, b)| (format!("rhyper-agent\\{n}"), b)));
        let media = build_media(&media_dir(store, &name), &files)?;
        let dvd = |p: &Path| Drive { path: p.display().to_string(), dvd: true, read_only: true, ..Default::default() };
        let mut drives = vec![dvd(&iso), dvd(&media)];
        drives.extend(virtio.as_deref().map(dvd));
        let settings = Settings {
            // nested_virt: OpenVMM on WHP has no VMBus then, so the BIOS chipset (VGA, IDE) with virtio-net and virtio-input
            firmware: if nested { "bios" } else { "uefi" }.into(), secure_boot: !nested, secure_boot_template: if nested { "" } else { "windows" }.into(),
            tpm: !nested && a.get("tpm").and_then(Value::as_bool).unwrap_or(true), network: true, vnc_port: Some(vnc),
            drives,
            port_forwards: a.get("ssh_port_forward").and_then(Value::as_u64).map(|p| vec![format!("tcp::{p}-:22")]).unwrap_or_default(),
            notes: "unattended Windows install (vm_install_windows)".into(),
            nested_virt: nested,
            ..Default::default()
        };
        store.create(VmConfig { name: name.clone(), agent: true, cpus: crate::mcp::u32_arg(a, "cpus")?.unwrap_or(2), memory_mb: crate::mcp::u32_arg(a, "memory_mb")?.unwrap_or(8192), disk: Some(disk), settings, ..Default::default() })
    })();
    if let Err(e) = r { let _ = std::fs::remove_dir_all(&dir); return Err(e); }
    let mut msg = format!("created {name} ({}), answer media in {}", o.edition, media_dir(store, &name).display());
    if a.get("start").and_then(Value::as_bool).unwrap_or(true) {
        let pid = store.start(&name, a.get("force").and_then(Value::as_bool).unwrap_or(false)).inspect_err(|_| { let _ = std::fs::remove_dir_all(&dir); })?;
        // UEFI asks for a key to boot from DVD; BIOS boots the DVD by itself while the disk is empty, and a key later
        // would start Setup again
        if !nested { tap_keys(vnc); }
        msg += &format!("; started (openvmm pid {pid}), VNC on 127.0.0.1:{vnc}; follow it with vm_install_status");
    }
    if o.domain.is_some() { msg += "; the domain join needs a domain controller the guest can reach over the NAT network"; }
    Ok(msg)
}

fn install_apps(store: &Store, a: &Value) -> Result<String, String> {
    let name = a.get("name").and_then(Value::as_str).ok_or("missing argument: name")?;
    let vm = store.load(name)?;
    if !crate::vm::running(name) { return Err(format!("{name} is not running")); }
    let s = |k: &str| a.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string).ok_or(format!("missing argument: {k}"));
    let (user, pw) = (s("user")?, s("password")?);
    if user.starts_with('-') || !user.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) { return Err("invalid user name".into()); }
    let port = match a.get("ssh_port").and_then(Value::as_u64) { Some(p) => Some(crate::ssh::port_arg(p)?), None => crate::ssh::forward_port(&vm.settings.port_forwards) }
        .ok_or("no ssh_port given and the VM has no tcp::<port>-:22 port forward")?;
    let mut o = opts(&json!({ "admin_user": user, "admin_password": "-", "apps": a.get("apps"), "features": a.get("features") }), "x")?;
    o.windows_updates = false;
    if o.apps.is_empty() && o.features.is_empty() { return Err("give apps or features".into()); }
    let script = setup_ps1(&o, "apps");
    let log = store.vm_dir(name).join("install-apps.log");
    let out = std::fs::File::create(&log).map_err(|e| e.to_string())?;
    // a script on ssh's stdin stalls past a few KB on Server 2022's inbox OpenSSH: copy it over with scp, then run the file
    let local = store.vm_dir(name).join("install-apps.ps1");
    std::fs::write(&local, &script).map_err(|e| e.to_string())?;
    let kh = crate::ssh::known_hosts(&store.vm_dir(name));
    let mut scp = crate::ssh::command("scp", port, &kh, Some(&pw));
    scp.stdin(std::process::Stdio::null()).arg("--").arg(&local).arg(format!("{user}@127.0.0.1:C:/rhyper/install-apps.ps1"))
        .stdout(out.try_clone().map_err(|e| e.to_string())?).stderr(out.try_clone().map_err(|e| e.to_string())?);
    let mut ssh = crate::ssh::command("ssh", port, &kh, Some(&pw));
    ssh.stdin(std::process::Stdio::null()).args(["--", &format!("{user}@127.0.0.1"),
        "powershell -NoProfile -ExecutionPolicy Bypass -File C:\\rhyper\\install-apps.ps1"])
        .stdout(out.try_clone().map_err(|e| e.to_string())?).stderr(out);
    std::thread::spawn(move || {
        if scp.status().map(|s| s.success()).unwrap_or(false) { let _ = ssh.status(); }
        let _ = std::fs::remove_file(local);
    });
    Ok(format!("installing on {name} over SSH (port {port}); progress in vm_install_status and {}", log.display()))
}

/// Phase, recent progress and outcome from the RHYPER-SETUP lines of the serial log.
pub fn parse_status(log: &str, lines: usize) -> Value {
    let ours: Vec<&str> = log.lines().filter(|l| l.contains("RHYPER-SETUP")).map(str::trim).collect();
    let phase = ours.iter().rev().find_map(|l| l.split("phase=").nth(1)).map(|p| p.split_whitespace().next().unwrap_or("").to_string());
    let failed = ours.iter().rev().find_map(|l| l.strip_prefix("RHYPER-SETUP-FAILED:").map(str::trim));
    let done = ours.contains(&"RHYPER-SETUP-DONE");
    let item_failures: Vec<&str> = ours.iter().filter_map(|l| l.split("item-failed: ").nth(1)).collect();
    json!({ "phase": phase.unwrap_or_else(|| "installing Windows (no setup output yet)".into()), "done": done, "failed": failed, "item_failures": item_failures,
            "progress": ours[ours.len().saturating_sub(lines)..] })
}

fn status(store: &Store, a: &Value) -> Result<String, String> {
    let name = a.get("name").and_then(Value::as_str).ok_or("missing argument: name")?;
    if crate::linux::is_install(store, name) { return crate::linux::status(store, name); }
    let mut vm = store.load(name)?;
    let mut log = std::fs::read(store.serial_log(name)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    // vm_install_apps output (COM1 may be busy or absent)
    if let Ok(b) = std::fs::read(store.vm_dir(name).join("install-apps.log")) { log += &String::from_utf8_lossy(&b); }
    let mut v = parse_status(&log, a.get("lines").and_then(Value::as_u64).unwrap_or(20) as usize);
    let running = crate::vm::running(name);
    v["running"] = json!(running);
    let dir = media_dir(store, name);
    if v["done"] == true && dir.exists() {
        // the media holds passwords: drop it once setup finished; OpenVMM holds it open while the VM runs
        let before = vm.settings.drives.len();
        vm.settings.drives.retain(|d| !Path::new(&d.path).starts_with(&dir));
        if vm.settings.drives.len() != before { store.save(&vm)?; }
        v["media"] = json!(if !running && std::fs::remove_dir_all(&dir).is_ok() { "deleted" } else { "detached; deleted once the VM is off (call vm_install_status again)" });
    }
    Ok(serde_json::to_string_pretty(&v).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn o() -> Opts {
        Opts { edition: "Windows 11 Pro".into(), locale: "en-US".into(), timezone: "UTC".into(), computer_name: "w11".into(),
            admin_user: "admin".into(), admin_password: "p<&>\"'w".into(), users: vec![("bob".into(), "b&b".into(), false, "Bob <B>".into())],
            domain: None, domain_users: vec![], apps: vec!["Tailscale.Tailscale".into(), "Fortinet.FortiClientVPN".into()], windows_updates: true, features: vec![], virtio: false }
    }
    #[test]
    fn xml_escapes_and_sections() {
        let x = unattend_xml(&o());
        assert!(x.contains("<Value>p&lt;&amp;&gt;&quot;&apos;w</Value>") && !x.contains("p<&>"), "password escaped");
        assert!(x.contains("<DisplayName>Bob &lt;B&gt;</DisplayName><Group>Users</Group>"));
        assert!(x.contains("<Value>Windows 11 Pro</Value>") && x.contains("VK7JG-NPHTM") && x.contains("<Type>EFI</Type>"));
        assert!(!x.contains("UnattendedJoin"));
        let mut d = o();
        d.domain = Some(("corp.example".into(), "joiner".into(), "j&p".into(), "OU=PCs,DC=corp".into()));
        let x = unattend_xml(&d);
        assert!(x.contains("UnattendedJoin") && x.contains("<JoinDomain>corp.example</JoinDomain>") && x.contains("<Password>j&amp;p</Password>") && x.contains("<MachineObjectOU>OU=PCs,DC=corp</MachineObjectOU>"));
        assert_eq!(x.matches("<component").count(), x.matches("</component>").count());
    }
    #[test]
    fn script_lists_and_no_secrets() {
        let mut v = o();
        v.domain_users = vec!["CORP\\o'neil".into()];
        let s = setup_ps1(&v, "setup");
        assert!(s.starts_with("$Apps = @('Tailscale.Tailscale','Fortinet.FortiClientVPN')\n$DomainUsers = @('CORP\\o''neil')\n$Updates = $true\n"));
        assert!(!s.contains("p<&>") && !s.contains("b&b"), "no passwords in the script");
        assert!(s.contains("RHYPER-SETUP-DONE") && s.contains("OpenSSH.Server") && s.contains("-LocalPort 22"));
        v.apps.clear();
        assert!(setup_ps1(&v, "apps").starts_with("$Apps = @()\n") && setup_ps1(&v, "apps").contains("$Mode = 'apps'"));
        assert!(opts(&json!({ "admin_user": "a", "admin_password": "b", "apps": ["x; rm"] }), "vm").is_err(), "winget ids are checked");
        let e = opts(&json!({ "admin_user": "a", "admin_password": "b", "apps": ["notavalidname"] }), "vm").err().unwrap();
        assert!(e.contains("7zip") && e.contains("claude-cli"), "{e}");
        let o2 = opts(&json!({ "admin_user": "a", "admin_password": "b", "apps": ["vcredist-all", "Some.Id", "claude-cli"], "features": ["telnet", "wsl", "Foo-Bar"] }), "vm").unwrap();
        assert_eq!(o2.apps.len(), 14);
        assert!(o2.apps.contains(&"Microsoft.VCRedist.2015+.x86".into()) && o2.apps.contains(&"script:claude-cli".into()));
        let s = setup_ps1(&o2, "setup");
        assert!(s.contains("$Features = @('TelnetClient|Telnet-Client','Microsoft-Windows-Subsystem-Linux,VirtualMachinePlatform|Microsoft-Windows-Subsystem-Linux','Foo-Bar|Foo-Bar')"), "{}", &s[..600]);
    }
    #[test]
    fn nested_install_is_bios_with_virtio() {
        let mut v = o();
        v.virtio = true;
        let x = unattend_xml(&v);
        assert!(x.contains("<Active>true</Active>") && !x.contains("<Type>EFI</Type>") && x.contains("<PartitionID>2</PartitionID></InstallTo>"), "{x}");
        let s = setup_ps1(&v, "setup");
        assert!(s.contains("$Virtio = $true") && s.contains("function Install-Virtio") && s.contains("'NetKVM', 'vioinput'"));
        assert!(setup_ps1(&o(), "setup").contains("$Virtio = $false"));
        assert!(DOCKER_SHA256.len() == 64 && DOCKER_SHA256.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(VIRTIO_WIN.1.len() == 64 && VIRTIO_WIN.1.chars().all(|c| c.is_ascii_hexdigit()));
    }
    #[test]
    fn docker_host_on_a_shared_subnet() {
        let w = vec!["192.168.123.20".to_string()];
        assert_eq!(pick_host(&w, &["172.17.0.1".into(), "192.168.123.11".into()]).as_deref(), Some("192.168.123.11"));
        assert_eq!(pick_host(&w, &["172.17.0.1".into()]), None);
    }
    #[test]
    fn every_script_app_has_a_script() {
        let s = setup_ps1(&o(), "apps");
        for id in APPS.iter().flat_map(|(_, ids)| ids.iter()).filter_map(|i| i.strip_prefix("script:")) {
            assert!(s.contains(&format!("'{id}' = {{")), "no script block for {id}");
        }
    }
    #[test]
    fn script_parses() {
        let mut v = o();
        v.features = resolve_features(&["telnet".into(), "hyper-v".into()]).unwrap();
        v.apps = resolve_apps(&["vcredist-all".into(), "claude-cli".into()]).unwrap();
        v.virtio = true;
        for mode in ["setup", "apps"] {
            let out = std::process::Command::new("powershell.exe").args(["-NoProfile", "-Command", "$e = $null; [void][Management.Automation.Language.Parser]::ParseInput($env:S, [ref]$null, [ref]$e); $e | % Message; exit $e.Count"])
                .env("S", setup_ps1(&v, mode)).output().unwrap();
            assert!(out.status.success(), "{mode}: {}", String::from_utf8_lossy(&out.stdout));
        }
    }
    #[test]
    fn status_lines() {
        let log = "UEFI junk\nRHYPER-SETUP: phase=windowsPE\r\nRHYPER-SETUP: 2026 phase=apps\nRHYPER-SETUP: 2026 installing x\n";
        let v = parse_status(log, 10);
        assert_eq!(v["phase"], "apps");
        assert_eq!(v["done"], false);
        assert_eq!(v["progress"].as_array().unwrap().len(), 3);
        let v = parse_status(&format!("{log}RHYPER-SETUP-FAILED: winget is not available\n"), 10);
        assert_eq!(v["failed"], "winget is not available");
        assert_eq!(parse_status("RHYPER-SETUP-DONE\r\n", 5)["done"], true);
    }
    #[test]
    fn editions_pick() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let w = v(&["Windows 11 Home", "Windows 11 Pro", "Windows 11 Pro N"]);
        assert_eq!(pick_edition(&w, "").unwrap(), "Windows 11 Pro");
        assert_eq!(pick_edition(&w, "windows 11 home").unwrap(), "Windows 11 Home");
        assert!(pick_edition(&w, "Education").is_err());
        let s = v(&["Windows Server 2022 Standard Evaluation", "Windows Server 2022 Standard Evaluation (Desktop Experience)", "Windows Server 2022 Datacenter Evaluation", "Windows Server 2022 Datacenter Evaluation (Desktop Experience)"]);
        assert_eq!(pick_edition(&s, "").unwrap(), "Windows Server 2022 Standard Evaluation (Desktop Experience)");
        assert_eq!(pick_edition(&s, "Datacenter (Desktop Experience)").unwrap(), "Windows Server 2022 Datacenter Evaluation (Desktop Experience)");
        assert!(pick_edition(&s, "Standard").is_err(), "ambiguous");
        let e = v(&["Windows Server 2022 SERVERSTANDARDCORE", "Windows Server 2022 SERVERSTANDARD", "Windows Server 2022 SERVERDATACENTERCORE", "Windows Server 2022 SERVERDATACENTER"]);
        assert_eq!(pick_edition(&e, "").unwrap(), "Windows Server 2022 SERVERSTANDARD");
        assert_eq!(pick_edition(&e, "Datacenter (Desktop Experience)").unwrap(), "Windows Server 2022 SERVERDATACENTER");
        assert_eq!(pick_edition(&e, "Datacenter Core").unwrap(), "Windows Server 2022 SERVERDATACENTERCORE");
    }
    #[test]
    fn wim_xml_names() {
        let xml = "<WIM><IMAGE INDEX=\"1\"><NAME>Windows 11 Home</NAME></IMAGE><IMAGE INDEX=\"2\"><NAME>Windows 11 Pro</NAME></IMAGE></WIM>";
        let b: Vec<u8> = xml.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        assert_eq!(wim_names(&b), ["Windows 11 Home", "Windows 11 Pro"]);
        // malformed XML: odd length, no NAME, unclosed NAME, garbage
        assert_eq!(wim_names(&b[..b.len() - 1]), ["Windows 11 Home", "Windows 11 Pro"]);
        let enc = |x: &str| -> Vec<u8> { x.encode_utf16().flat_map(|c| c.to_le_bytes()).collect() };
        assert!(wim_names(&enc("<IMAGE INDEX=\"1\"></IMAGE>")).is_empty());
        assert_eq!(wim_names(&enc("<IMAGE x><NAME>cut")), ["cut"]);
        assert!(wim_names(&[0xff; 7]).is_empty() && wim_names(&[]).is_empty());
    }
}

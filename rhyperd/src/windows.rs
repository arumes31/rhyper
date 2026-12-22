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
            "features": { "type": "array", "items": s, "description": "Windows features before the apps: friendly names (windows_catalog) or raw optional-feature / server-feature names" },
            "windows_updates": { "type": "boolean", "default": true },
            "tailscale_authkey": { "type": "string", "description": "tailscale up --authkey after the apps (install Tailscale.Tailscale in apps)" },
            "tpm": { "type": "boolean", "default": true, "description": "virtual TPM (Windows 11 needs it; Server 2019 does not)" },
            "vnc_port": { "type": "integer", "description": "Default: a free port" },
            "switch": { "type": "string", "description": "Also an adapter on this virtual switch (switch_create), besides the NAT adapter" }, "mac": { "type": "string", "description": "Static MAC XX-XX-XX-XX-XX-XX of the switch adapter; default: a random one" },
            "ssh_port_forward": { "type": "integer", "description": "host port forwarded to the guest's SSH port 22 (tcp::<port>-:22)" },
            "start": { "type": "boolean", "default": true, "description": "false: create only" },
            "force": { "type": "boolean", "default": false, "description": "start despite the host memory check (see vm_start)" } } } },
        { "name": "vm_install_apps", "description": "Install catalog apps and Windows features on a running Windows VM over SSH (OpenSSH Server, as set up by vm_install_windows), with the same installer logic. Returns at once; follow it with vm_install_status. Features that need a reboot are reported, not rebooted.",
          "inputSchema": { "type": "object", "required": ["name", "user", "password"], "properties": { "name": name,
            "apps": { "type": "array", "items": s, "description": "catalog names (windows_catalog) or winget ids" }, "features": { "type": "array", "items": s },
            "user": { "type": "string", "description": "a local administrator" }, "password": s,
            "ssh_port": { "type": "integer", "description": "host port forwarded to the guest's 22; default: from the VM's port_forwards" } } } },
        { "name": "vm_docker_link", "description": "Give a Windows VM a docker CLI that uses a Linux VM's Docker Engine over SSH: makes a key in the Windows guest, authorizes it for linux_user on the Linux VM, pins the Linux VM's SSH host key, writes a machine-wide ssh_config host 'rhyper-docker', and sets DOCKER_HOST=ssh://rhyper-docker machine-wide (not when the Windows VM runs its own Docker Engine: then use docker -H ssh://rhyper-docker). Checks the link before it replaces a previous one; host: the Linux VM's address, default its address on the rhyper switch both VMs are on (needs a static mac on the Linux VM, which vm_install_linux sets). Installs the pinned docker CLI if missing. Both VMs must run with the guest agent and share a rhyper switch (or give host); the Linux VM needs Docker (vm_linux_apps docker).",
          "inputSchema": { "type": "object", "required": ["windows", "linux"], "properties": { "windows": name, "linux": name,
            "linux_user": { "type": "string", "default": "rhyper", "description": "account on the Linux VM; it joins the docker group" },
            "windows_user": { "type": "string", "description": "the Windows account that runs docker: the key is readable by it (and SYSTEM and Administrators), and OpenSSH then refuses it to everyone else, SYSTEM included. Without it only SYSTEM and elevated administrator sessions can use it" },
            "host": { "type": "string", "description": "address of the Linux VM as the Windows VM reaches it; default: its address on the rhyper switch both VMs are on" } } } },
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
/// PowerShell single-quoted string. PowerShell also ends one at the typographic quotes U+2018 to U+201B
/// (a name like O’Brien), so those are doubled like the plain quote.
pub(crate) fn q(s: &str) -> String {
    let mut o = String::from("'");
    for c in s.chars() { o.push(c); if matches!(c, '\'' | '\u{2018}'..='\u{201B}') { o.push(c); } }
    o + "'"
}

#[test]
fn q_doubles_every_quote_powershell_knows() {
    assert_eq!((q("a'b"), q("O\u{2019}Brien"), q("x")), ("'a''b'".into(), "'O\u{2019}\u{2019}Brien'".into(), "'x'".into()));
}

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
    let admin_user = req("admin_user")?;
    if admin_user.eq_ignore_ascii_case("administrator") { return Err("admin_user cannot be 'Administrator' (OOBE creates a new LocalAccount; pick another name)".into()); }
    Ok(Opts {
        edition: s("edition").unwrap_or_default(), locale: s("locale").unwrap_or("en-US".into()),
        timezone: s("timezone").unwrap_or("UTC".into()), computer_name: cn,
        admin_user, admin_password: req("admin_password")?, users, domain,
        domain_users: strs("domain_users"), apps: resolve_apps(&strs("apps"))?, features: resolve_features(&strs("features"))?, windows_updates: a.get("windows_updates").and_then(Value::as_bool).unwrap_or(true),
    })
}

/// Generic (non-activating) setup keys, so Setup does not stop at the product key page.
fn generic_key(edition: &str) -> Option<&'static str> {
    let e = edition.to_ascii_lowercase();
    [("pro", "VK7JG-NPHTM-C97JM-9MPGT-3V66T"), ("home", "YTMG3-N6DKC-DKB77-7M9GH-8HVX7"), ("education", "YNMGQ-8RYV3-4PGQ3-C8XTP-7CFBY"), ("enterprise", "XGVPP-NMH47-7TTHJ-W3FW7-8HV2C")]
        .iter().find(|(k, _)| e.ends_with(k)).map(|(_, v)| *v)
}

pub fn unattend_xml(o: &Opts) -> String {
    let comp = |name: &str, body: &str| format!(
        "    <component name=\"{name}\" processorArchitecture=\"amd64\" publicKeyToken=\"31bf3856ad364e35\" language=\"neutral\" versionScope=\"nonSxS\" xmlns:wcm=\"http://schemas.microsoft.com/WMIConfig/2002/State\">\n{body}    </component>\n");
    let pw = |p: &str| format!("<Password><Value>{}</Value><PlainText>true</PlainText></Password>", x(p));
    let l = x(&o.locale);
    let intl = format!("      <InputLocale>{l}</InputLocale><SystemLocale>{l}</SystemLocale><UILanguage>{l}</UILanguage><UserLocale>{l}</UserLocale>\n");
    let com1 = |phase: &str, n: u32| format!("<RunSynchronousCommand wcm:action=\"add\"><Order>{n}</Order><Path>cmd /c echo RHYPER-SETUP: phase={phase}&gt;COM1 &amp; exit /b 0</Path></RunSynchronousCommand>");
    let key = generic_key(&o.edition).map(|k| format!("<ProductKey><Key>{k}</Key><WillShowUI>OnError</WillShowUI></ProductKey>")).unwrap_or_default();
    let pe = comp("Microsoft-Windows-International-Core-WinPE", &format!("      <SetupUILanguage><UILanguage>{l}</UILanguage></SetupUILanguage>\n{intl}"))
        + &comp("Microsoft-Windows-Setup", &format!(concat!(
            "      <RunSynchronous>{}</RunSynchronous>\n",
            "      <DiskConfiguration><Disk wcm:action=\"add\"><DiskID>0</DiskID><WillWipeDisk>true</WillWipeDisk><CreatePartitions>\n",
            "        <CreatePartition wcm:action=\"add\"><Order>1</Order><Type>EFI</Type><Size>260</Size></CreatePartition>\n",
            "        <CreatePartition wcm:action=\"add\"><Order>2</Order><Type>MSR</Type><Size>16</Size></CreatePartition>\n",
            "        <CreatePartition wcm:action=\"add\"><Order>3</Order><Type>Primary</Type><Extend>true</Extend></CreatePartition>\n",
            "      </CreatePartitions><ModifyPartitions>\n",
            "        <ModifyPartition wcm:action=\"add\"><Order>1</Order><PartitionID>1</PartitionID><Format>FAT32</Format><Label>System</Label></ModifyPartition>\n",
            "        <ModifyPartition wcm:action=\"add\"><Order>2</Order><PartitionID>2</PartitionID></ModifyPartition>\n",
            "        <ModifyPartition wcm:action=\"add\"><Order>3</Order><PartitionID>3</PartitionID><Format>NTFS</Format><Label>Windows</Label><Letter>C</Letter></ModifyPartition>\n",
            "      </ModifyPartitions></Disk></DiskConfiguration>\n",
            "      <ImageInstall><OSImage><InstallFrom><MetaData wcm:action=\"add\"><Key>/IMAGE/NAME</Key><Value>{}</Value></MetaData></InstallFrom>\n",
            "        <InstallTo><DiskID>0</DiskID><PartitionID>3</PartitionID></InstallTo></OSImage></ImageInstall>\n",
            "      <UserData><AcceptEula>true</AcceptEula>{}</UserData>\n"), com1("windowsPE", 1), x(&o.edition), key));
    let join = o.domain.as_ref().map(|(d, u, p, ou)| comp("Microsoft-Windows-UnattendedJoin", &format!(
        "      <Identification><Credentials><Domain>{}</Domain><Username>{}</Username><Password>{}</Password></Credentials><JoinDomain>{}</JoinDomain>{}</Identification>\n",
        x(d), x(u), x(p), x(d), if ou.is_empty() { String::new() } else { format!("<MachineObjectOU>{}</MachineObjectOU>", x(ou)) }))).unwrap_or_default();
    // copy the setup script from whichever drive holds the answer media
    let copy = "cmd /c for %d in (D E F G H I J K L M N O P) do if exist %d:\\rhyper-setup.ps1 (mkdir C:\\rhyper 2&gt;nul &amp; copy /y %d:\\rhyper-setup.ps1 C:\\rhyper\\setup.ps1)";
    let spec = comp("Microsoft-Windows-Shell-Setup", &format!("      <ComputerName>{}</ComputerName><TimeZone>{}</TimeZone>\n", x(&o.computer_name), x(&o.timezone)))
        + &join
        + &comp("Microsoft-Windows-Deployment", &format!("      <RunSynchronous>{}<RunSynchronousCommand wcm:action=\"add\"><Order>2</Order><Path>{copy}</Path></RunSynchronousCommand></RunSynchronous>\n", com1("specialize", 1)));
    let account = |n: &str, p: &str, admin: bool, full: &str| format!(
        "        <LocalAccount wcm:action=\"add\"><Name>{}</Name><DisplayName>{}</DisplayName><Group>{}</Group>{}</LocalAccount>\n",
        x(n), x(if full.is_empty() { n } else { full }), if admin { "Administrators" } else { "Users" }, pw(p));
    let accounts: String = std::iter::once(account(&o.admin_user, &o.admin_password, true, "")).chain(o.users.iter().map(|(n, p, a, f)| account(n, p, *a, f))).collect();
    let oobe = comp("Microsoft-Windows-International-Core", &intl)
        + &comp("Microsoft-Windows-Shell-Setup", &format!(concat!(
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
/// docker-ce app and vm_docker_link: the pinned Docker static build for Windows. Its binaries are not Authenticode-signed,
/// so the zip's hash is pinned here. To update: take a version from https://download.docker.com/win/static/stable/x86_64/,
/// run `Get-FileHash -Algorithm SHA256` on its zip, compare it with the `docker-<version>.zip.sha256` file Docker
/// publishes beside it, and change both constants only when they match.
pub const DOCKER_VERSION: &str = "29.10.2";
pub const DOCKER_SHA256: &str = "3438BFA948DBDC580C02D2F8679589A3FF18876192EE5EC999275B27A67B54BF";

pub fn setup_ps1(o: &Opts, mode: &str) -> String {
    let list = |v: &[String]| format!("@({})", v.iter().map(|s| q(s)).collect::<Vec<_>>().join(","));
    let feats = list(&o.features.iter().map(|(c, s)| format!("{c}|{s}")).collect::<Vec<_>>());
    format!("$Apps = {}\n$DomainUsers = {}\n$Updates = ${}\n$AdminUser = {}\n$Features = {feats}\n$Mode = {}\n$DockerVersion = '{DOCKER_VERSION}'; $DockerSha256 = '{DOCKER_SHA256}'\n{}", list(&o.apps), list(&o.domain_users), o.windows_updates, q(&o.admin_user), q(mode), SETUP_BODY)
}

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
# Publishers whose manifest URL is unversioned: their Authenticode signer (subject CN) replaces the outdated hash.
$Signers = @{ 'Google.Chrome' = 'Google LLC' }
# Without winget: the newest manifest of the id in microsoft/winget-pkgs, its x64 (or neutral) installer, silently.
function Install-FromManifest($id) {
    $parts = $id.Split('.')
    $path = "manifests/$($id.Substring(0,1).ToLower())/$($parts -join '/')"
    $h = @{ 'User-Agent' = 'rhyper-setup' }
    # assign first: Windows PowerShell 5 emits a JSON array as one object down a pipeline
    $list = Invoke-RestMethod "https://api.github.com/repos/microsoft/winget-pkgs/contents/$path" -Headers $h
    $vers = $list | Where-Object { $_.type -eq 'dir' -and $_.name -notmatch '-(alpha|beta|rc|preview)' } | ForEach-Object name
    if (-not $vers) { $vers = $list | Where-Object type -eq 'dir' | ForEach-Object name }
    $ver = $vers | Sort-Object { ($_.Split('.')[0..3] | ForEach-Object { $n = 0; [int]::TryParse(($_ -replace '[^0-9]', ''), [ref]$n) | Out-Null; '{0:D10}' -f $n }) -join '.' } | Select-Object -Last 1
    $y = (Invoke-WebRequest "https://raw.githubusercontent.com/microsoft/winget-pkgs/master/$path/$ver/$id.installer.yaml" -UseBasicParsing -Headers $h).Content
    $blocks = $y -split '(?m)^- '
    # an architecture the guest runs (x64, then x86) before machine scope: arm64 never wins over a per-user x64 installer
    $b = foreach ($arch in 'x64', 'x86|neutral') { foreach ($user in $false, $true) { $blocks | Where-Object { $_ -match 'InstallerUrl' -and $_ -match "Architecture:\s*($arch)" -and ($user -or $_ -notmatch 'Scope:\s*user') } | Select-Object -First 1 } }
    $b = @($b) + @($blocks | Where-Object { $_ -match 'InstallerUrl' }) | Select-Object -First 1
    # strip both single and double YAML quotes; fall back only to the top-level header ($blocks[0]), never an unrelated arch block
    $get = { param($k) foreach ($t in @($b, $blocks[0])) { if ($t -match "(?m)^\s*${k}:\s*(['`"]?)([^'`"\r\n]+)\1\s*$") { return $Matches[2].Trim() } } }
    $url = & $get 'InstallerUrl'; $type = & $get 'InstallerType'; $silent = & $get 'Silent'; $sha = & $get 'InstallerSha256'
    # the block's own switches (Python: InstallAllUsers=1 PrependPath=1, WinSCP: /ALLUSERS); without them Python's burn
    # installs per-user (JustForMe), which as SYSTEM fails with 0x80070003 (path not found) and exits 3
    $custom = if ($b -match "(?m)^\s*Custom:\s*(['`"]?)([^'`"\r\n]+)\1\s*$") { $Matches[2].Trim() }
    if (-not $url) { throw "no installer for $id in winget-pkgs" }
    if ($sha -notmatch '^[0-9A-Fa-f]{64}$') { throw "no InstallerSha256 for $id in winget-pkgs" }
    $ext = if ($type -in 'msi', 'wix' -or $url -match '\.msi$') { 'msi' } elseif ($type -in 'msix', 'appx') { 'msixbundle' } else { 'exe' }
    $f = "$env:TEMP\$id.$ext"
    Say "downloading $id $ver ($type) from $url"
    # a non-browser agent: SourceForge (WinSCP) answers a browser with an HTML page, other clients with a redirect to the file
    Invoke-WebRequest $url -OutFile $f -UseBasicParsing -UserAgent 'rhyper-setup'
    # the manifest's hash (winget checks the same one): a swapped download is not run
    if ((Get-FileHash $f -Algorithm SHA256).Hash -ne $sha.ToUpper()) {
        # an unversioned URL (Chrome's enterprise MSI) outdates its manifest hash: only its publisher's valid signature stands in
        $sig = Get-AuthenticodeSignature $f; $signer = $Signers[$id]
        if (-not $signer -or $sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch "^CN=$([regex]::Escape($signer)),") { Remove-Item $f -Force; throw "$id download does not match its winget-pkgs SHA-256" }
        Say "$id hash differs from its manifest (unversioned URL); signed by $signer"
    }
    # an MSIX (PowerShell 7) is no executable: provision it for all users (Add-AppxPackage fails as SYSTEM)
    if ($ext -eq 'msixbundle') { Add-AppxProvisionedPackage -Online -PackagePath $f -SkipLicense | Out-Null; return }
    if ($ext -eq 'msi') { $p = Start-Process msiexec.exe -ArgumentList "/i `"$f`" /qn /norestart $custom" -PassThru }
    else {
        if (-not $silent) { $silent = @{ inno = '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART'; nullsoft = '/S'; burn = '/quiet /norestart' }[$type] }
        if (-not $silent) { $silent = '/quiet /norestart' }
        $p = Start-Process $f -ArgumentList "$silent $custom" -PassThru
    }
    if (-not $p.WaitForExit(1800000)) { try { $p.Kill() } catch {}; throw "$id installer timed out after 30 min" }
    if ($p.ExitCode -notin 0, 3010, 1641) { throw "$id installer exited $($p.ExitCode)" }
}
function Media-File($n) { Get-PSDrive -PSProvider FileSystem | ForEach-Object { Join-Path $_.Root $n } | Where-Object { Test-Path $_ } | Select-Object -First 1 }
try {
    Say 'phase=setup'
    if ($Mode -eq 'setup' -and -not (Get-ScheduledTask -TaskName 'rhyper-setup' -ErrorAction SilentlyContinue)) {
        # resume after each reboot: autologon, then this task
        $a = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -ExecutionPolicy Bypass -File $Dir\setup.ps1"
        Register-ScheduledTask -TaskName 'rhyper-setup' -Action $a -Trigger (New-ScheduledTaskTrigger -AtLogOn -User $AdminUser) -RunLevel Highest -User $AdminUser | Out-Null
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
                $sig = Get-AuthenticodeSignature $f; if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch '(^|,\s*)O=Microsoft Corporation(,|$)') { Remove-Item $f -Force -ErrorAction SilentlyContinue; throw 'OpenSSH MSI is not validly signed by Microsoft' }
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
        # upstream official installer script (unpinned HTTPS URL)
        'claude-cli' = { & ([scriptblock]::Create((Invoke-RestMethod 'https://claude.ai/install.ps1'))); if (-not (Test-Path "$env:USERPROFILE\.local\bin\claude.exe")) { throw 'claude.exe not found after install' } }
        'forticlient-vpn' = {
            $f = "$env:TEMP\FortiClientVPNInstaller.exe"
            # links.fortinet.com/forticlient/win/vpnagent redirects here; Invoke-WebRequest fails on that redirect
            Invoke-WebRequest 'https://filestore.fortinet.com/forticlient/downloads/FortiClientVPNInstaller.exe' -OutFile $f -UseBasicParsing
            $sig = Get-AuthenticodeSignature $f; if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch '(^|,\s*)O=Fortinet(,|$|\s+Inc)') { Remove-Item $f -Force -ErrorAction SilentlyContinue; throw 'installer is not validly signed by Fortinet' }
            # an online downloader: it fetches FortiClientVPN.exe and starts it without /quiet, so that waits on its welcome
            # dialog for ever (seen on Server 2022 and Windows 11). Once the download is there, stop it and run the payload quietly.
            $p = Start-Process $f -ArgumentList '/quiet /norestart' -PassThru
            $full = "$env:TEMP\FortiClientVPN.exe"
            for ($i = 0; $i -lt 180 -and -not $p.HasExited -and -not (Get-Process FortiClientVPN -ErrorAction SilentlyContinue); $i++) { Start-Sleep 10 }
            Get-Process FortiClientVPNInstaller, FortiClientVPN -ErrorAction SilentlyContinue | Stop-Process -Force
            if (-not (Test-Path $full)) { throw 'FortiClient VPN download did not finish in 30 min' }
            $sig = Get-AuthenticodeSignature $full; if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch '(^|,\s*)O=Fortinet(,|$|\s+Inc)') { Remove-Item $full -Force -ErrorAction SilentlyContinue; throw 'FortiClientVPN.exe is not validly signed by Fortinet' }
            $p = Start-Process $full -ArgumentList '/quiet /norestart' -PassThru
            if (-not $p.WaitForExit(1800000)) { Stop-Process -Id $p.Id -Force; throw 'FortiClientVPN.exe /quiet did not finish in 30 min' }
            if ($p.ExitCode -notin 0, 3010) { throw "FortiClientVPN.exe exited $($p.ExitCode)" }
            if (-not (Test-Path "$env:ProgramFiles\Fortinet\FortiClient\FortiClient.exe")) { throw 'FortiClient.exe not found after install' }
        }
        # Docker Engine (Moby static build from download.docker.com) for Windows containers in process isolation: no
        # Hyper-V, so it runs without nested virtualization. Needs the containers feature (listed before it in features).
        'docker-ce' = {
            # ready within 2 minutes, or the install fails: the local engine's named pipe, whatever DOCKER_HOST says.
            # Once it is up it is the default: a DOCKER_HOST vm_docker_link set is removed, any other value is the user's.
            function Wait-Docker {
                Start-Service docker
                foreach ($i in 1..24) { & "$env:ProgramFiles\Docker\docker.exe" -H npipe:////./pipe/docker_engine version 2>$null | Out-Null; if (-not $LASTEXITCODE) { break }; Start-Sleep 5 }
                if ($LASTEXITCODE) { throw 'docker version still fails 2 minutes after starting the docker service' }
                if ([Environment]::GetEnvironmentVariable('DOCKER_HOST', 'Machine') -eq 'ssh://rhyper-docker') { [Environment]::SetEnvironmentVariable('DOCKER_HOST', $null, 'Machine') }
            }
            if (Get-Service docker -ErrorAction SilentlyContinue) { Wait-Docker; return }
            $zip = "docker-$DockerVersion.zip"; $f = "$env:TEMP\$zip"
            Invoke-WebRequest "https://download.docker.com/win/static/stable/x86_64/$zip" -OutFile $f -UseBasicParsing
            try {
                # the static binaries are not Authenticode-signed: the hash is pinned in rhyperd (checked against Docker's .sha256)
                $h = (Get-FileHash $f -Algorithm SHA256).Hash
                if ($h -ne $DockerSha256) { throw "$zip SHA-256 $h does not match the pinned $DockerSha256" }
                Expand-Archive $f -DestinationPath $env:ProgramFiles -Force
            } finally { Remove-Item $f -Force -ErrorAction SilentlyContinue }
            $mp = [Environment]::GetEnvironmentVariable('Path', 'Machine'); if ($mp -notlike "*$env:ProgramFiles\Docker*") { [Environment]::SetEnvironmentVariable('Path', "$mp;$env:ProgramFiles\Docker", 'Machine') }
            # process isolation by default: Hyper-V isolation needs nested virtualization, which these VMs lack
            $cfg = "$env:ProgramData\docker\config"; New-Item -ItemType Directory -Force $cfg | Out-Null
            if (-not (Test-Path "$cfg\daemon.json")) { Set-Content "$cfg\daemon.json" '{ "exec-opts": ["isolation=process"] }' -Encoding ascii }
            & "$env:ProgramFiles\Docker\dockerd.exe" --register-service; if ($LASTEXITCODE) { throw "dockerd --register-service exited $LASTEXITCODE" }
            Wait-Docker
        }
        # upstream official installer script (unpinned HTTPS URL); non-interactive avoids y/N hangs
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
            & $ts up "--authkey=file:$k" --unattended | Out-Null
            if ($LASTEXITCODE -ne 0) { Say "item-failed: tailscale up exited $LASTEXITCODE" }
            else { Say 'tailscale up ok' }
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
    c.args(["-NoProfile", "-NonInteractive", "-Command", script]).creation_flags(crate::CREATE_NO_WINDOW);
    for (k, v) in env { c.env(k, v); }
    let o = c.output().map_err(|e| format!("powershell: {e}"))?;
    if !o.status.success() { return Err(String::from_utf8_lossy(&o.stderr).trim().to_string()); }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// Image names in the ISO's install.wim/esd (from the WIM header's XML resource).
pub fn editions(iso: &Path) -> Result<Vec<String>, String> {
    let drive = ps("$i = Mount-DiskImage -ImagePath $env:RHYPER_ISO -Access ReadOnly -StorageType ISO -PassThru -ErrorAction Stop; try { $l = ($i | Get-Volume).DriveLetter; if (-not $l) { throw 'the ISO has no drive letter after mounting' }; $l } catch { Dismount-DiskImage -ImagePath $env:RHYPER_ISO -ErrorAction SilentlyContinue | Out-Null; throw }", &[("RHYPER_ISO", iso)]).map_err(|e| format!("cannot mount {}: {e}", iso.display()))?;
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
    let s = String::from_utf16_lossy(&b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>());
    s.split("<IMAGE ").skip(1).filter_map(|i| i.split("<NAME>").nth(1)?.split("</NAME>").next().map(str::to_string)).collect()
}

/// Taps Enter on the VNC console for the first 25 s, past "Press any key to boot from CD or DVD"; not longer,
/// or it presses Cancel in Windows Setup, which loads in under a minute.
fn tap_keys(port: u16) {
    std::thread::spawn(move || {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(25);
        while std::time::Instant::now() < end {
            if let Ok(mut c) = crate::screen::Rfb::connect(port) {
                while std::time::Instant::now() < end {
                    if c.tap(0xff0d).is_err() { break; }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
            } else {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
    });
}

/// The Linux VM's address on the rhyper switch both VMs are attached to: the guest interface whose MAC is the
/// switch adapter's (configured) MAC. None when they share no switch or the MAC is dynamic.
fn switch_host(store: &Store, win: &str, lin: &str) -> Result<Option<String>, String> {
    let (w, l) = (store.load(win)?, store.load(lin)?);
    if l.settings.switch.is_empty() || l.settings.switch != w.settings.switch || l.settings.mac.is_empty() { return Ok(None); }
    let mac = l.settings.mac.replace('-', ":").to_ascii_lowercase();
    let (_, out, _) = store.agent_call(lin, "exec", &format!(
        "for i in /sys/class/net/*; do [ \"$(cat $i/address)\" = '{mac}' ] && ip -o -4 addr show dev ${{i##*/}}; done"), "", std::time::Duration::from_secs(30))?;
    Ok(first_ipv4(&out))
}

/// The first IPv4 address in `ip -o -4 addr` output (`... inet 10.98.98.11/24 ...`).
/// Link-local (169.254/16) addresses only when there is no other.
fn first_ipv4(out: &str) -> Option<String> {
    let w: Vec<&str> = out.split_whitespace().collect();
    let ips: Vec<std::net::Ipv4Addr> = w.windows(2).filter(|p| p[0] == "inet").filter_map(|p| p[1].split('/').next()?.parse().ok()).collect();
    ips.iter().find(|ip| !ip.is_link_local()).or(ips.first()).map(|ip| ip.to_string())
}

/// An OpenSSH ed25519 key line, reduced to type and base64 (it goes into scripts that run as SYSTEM or root).
fn ed25519(line: &str) -> Option<String> {
    let mut w = line.split_whitespace();
    let (t, b) = (w.next()?, w.next()?);
    (t == "ssh-ed25519" && b.chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c))).then(|| format!("{t} {b}"))
}

/// PowerShell: `Lock $path $isDir` gives a protected DACL in one Set-Acl; reads the windows_user SID from `$u`.
const LOCK: &str = r#"# OpenSSH refuses a private key others can read: SYSTEM, Administrators (SIDs: names are localized) and windows_user
# Owner SYSTEM: a folder or file a standard user made beforehand (ProgramData lets users create folders) is not theirs
# afterwards. $readers: SIDs with read access (default: windows_user).
function Lock($p, $dir, $readers = @($u)) {
    $a = if ($dir) { New-Object Security.AccessControl.DirectorySecurity } else { New-Object Security.AccessControl.FileSecurity }
    $a.SetAccessRuleProtection($true, $false)
    $a.SetOwner((New-Object Security.Principal.SecurityIdentifier 'S-1-5-18'))
    $inh = if ($dir) { 'ContainerInherit, ObjectInherit' } else { 'None' }
    foreach ($s in @('S-1-5-18', 'S-1-5-32-544') + @($readers | Where-Object { $_ })) {
        $r = if ($s -in 'S-1-5-18', 'S-1-5-32-544') { 'FullControl' } else { 'ReadAndExecute' }
        $a.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule((New-Object Security.Principal.SecurityIdentifier $s), $r, $inh, 'None', 'Allow')))
    }
    Set-Acl $p $a
}
# made by SYSTEM or an administrator, not by a user who could have kept a copy or changed it
function Trusted($p) { (Get-Acl $p).GetOwner([Security.Principal.SecurityIdentifier]).Value -in 'S-1-5-18', 'S-1-5-32-544' }
"#;

/// Shell for the Linux agent (root): adds `pubkey` to the account's authorized_keys, running as the account; prints
/// key-added when it was not there yet; then puts the account in the docker group. `user` and `pubkey` are validated
/// (account-name characters, ed25519 base64).
fn authorize_script(user: &str, pubkey: &str) -> String {
    // look up home from /etc/passwd so BusyBox su (Alpine) does not keep HOME=/root; fall back to $HOME for unprivileged tests
    format!("su -s /bin/sh -c 'umask 077; h=$(awk -F: '\\''$1==\"{user}\"{{print $6}}'\\'' /etc/passwd 2>/dev/null); d=\"${{h:-$HOME}}/.ssh\"; f=\"$d/authorized_keys\"; mkdir -p \"$d\" && touch \"$f\" && chmod 700 \"$d\" && chmod 600 \"$f\" && \
        {{ grep -qxF \"{pubkey}\" \"$f\" || {{ echo \"{pubkey}\" >> \"$f\" && echo key-added; }}; }}' {user} && usermod -aG docker {user}")
}

/// Shell that removes exactly `pubkey` from the account's authorized_keys, as the account.
fn unauthorize_script(user: &str, pubkey: &str) -> String {
    format!("su -s /bin/sh -c 'umask 077; h=$(awk -F: '\\''$1==\"{user}\"{{print $6}}'\\'' /etc/passwd 2>/dev/null); f=\"${{h:-$HOME}}/.ssh/authorized_keys\"; grep -vxF \"{pubkey}\" \"$f\" > \"$f.rhyper\"; mv \"$f.rhyper\" \"$f\"' {user}")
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
        None => switch_host(store, win, lin)?.ok_or("give host: the VMs are not on one rhyper switch with a static MAC on the Linux VM, or its adapter there has no IPv4 address")?,
    };
    let t = std::time::Duration::from_secs(120);
    // 1. Linux, read-only: docker, the account, the host key, and whether the account is in docker already
    let (code, out, err) = store.agent_call(lin, "exec", &format!(
        "command -v docker >/dev/null || {{ echo 'no docker on this VM: vm_linux_apps docker' >&2; exit 3; }}; id {user} >/dev/null || exit 4; \
         cat /etc/ssh/ssh_host_ed25519_key.pub || exit 5; id -nG {user} | tr ' ' '\\n' | grep -qx docker && echo in-docker || true"), "", t)?;
    if code != 0 { return Err(format!("{lin}: {}", err.trim())); }
    let hostkey = out.lines().find_map(ed25519).ok_or(format!("{lin}: no ed25519 SSH host key"))?;
    let was_member = out.lines().any(|l| l.trim() == "in-docker");
    // 2. Windows: the key, in a folder whose DACL is set in one step (never readable by other users)
    let sid = wuser.map(|u| format!("(New-Object Security.Principal.NTAccount '{u}').Translate([Security.Principal.SecurityIdentifier]).Value")).unwrap_or("$null".into());
    let (code, out, err) = store.agent_call(win, "exec", &format!(r##"$ErrorActionPreference = 'Stop'
$u = {sid}
{LOCK}
# not under ProgramData\rhyper (administrators only): users must read known_hosts
$d = "$env:ProgramData\rhyper-docker"; $kd = "$d\key"; $k = "$kd\id_ed25519"
# anything not made by SYSTEM or an administrator: take it over and make a new key (its owner may hold a copy)
$fresh = $false
foreach ($p in $d, $kd, $k, "$k.pub") {{ if ((Test-Path $p) -and -not (Trusted $p)) {{ $fresh = $true }} }}
# users read known_hosts and the public key, and may create nothing here; the key folder is for SYSTEM and administrators
New-Item -ItemType Directory -Force $kd | Out-Null; Lock $d $true @('S-1-5-32-545'); Lock $kd $true @()
if ($fresh) {{ Remove-Item -Force $k, "$k.pub" -ErrorAction SilentlyContinue }}
# a new key is locked before it is written; an existing key keeps its ACL until the new link is checked (step 4)
if (-not (Test-Path $k)) {{ cmd /c "ssh-keygen -q -t ed25519 -N """" -C rhyper-docker -f $k"; if ($LASTEXITCODE) {{ throw "ssh-keygen exited $LASTEXITCODE" }}; Lock $k $false; Lock "$k.pub" $false @('S-1-5-32-545') }}
Get-Content "$k.pub""##), "", t)?;
    let pubkey = out.lines().find_map(ed25519).filter(|_| code == 0).ok_or_else(|| format!("{win}: {}{}", out.trim(), err.trim()))?;
    // 3. Linux: authorize the key, as the account itself (a symlinked ~/.ssh gets no more than the account could do),
    // then docker membership as root. A later failure undoes both: the key only if this run added it, the
    // membership only if the account was not in docker before.
    let r = store.agent_call(lin, "exec", &authorize_script(user, &pubkey), "", t);
    let added = r.as_ref().is_ok_and(|(_, out, _)| out.lines().any(|l| l.trim() == "key-added"));
    let undo = || {
        let mut sh = String::new();
        if added { sh += &unauthorize_script(user, &pubkey); sh += "; "; }
        if !was_member { sh += &format!("gpasswd -d {user} docker"); }
        if !sh.is_empty() { let _ = store.agent_call(lin, "exec", &sh, "", t); }
    };
    let (code, _, err) = r.inspect_err(|_| undo())?;
    if code != 0 { undo(); return Err(format!("{lin}: {}", err.trim())); }
    // 4. Windows: stage the config, check it with ssh -G and a docker connection through it, then publish; a failure
    // leaves the previous link as it was. The connection check runs as SYSTEM with a copy of the key only SYSTEM and
    // administrators can read: OpenSSH refuses the key itself to SYSTEM once windows_user may read it.
    let (code, out, err) = store.agent_call(win, "exec", &format!(r##"$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$u = {sid}
{LOCK}
$d = "$env:ProgramData\rhyper-docker"; $k = "$d\key\id_ed25519"
$oldkey = Get-Acl "$d\key"; $oldacl = Get-Acl $k
$c = "$env:ProgramData\ssh\ssh_config"; $cn = "$d\ssh_config.new"; $kh = "$d\known_hosts"; $probe = "$d\key\probe"
$hadkh = Test-Path $kh; $hadc = Test-Path $c; $oldhost = [Environment]::GetEnvironmentVariable('DOCKER_HOST', 'Machine')
try {{
# backups before anything changes, so every failure below can restore
if ($hadkh) {{ Copy-Item -Force $kh "$kh.bak" }}; if ($hadc) {{ Copy-Item -Force $c "$c.rhyper-bak" }}
Set-Content "$d\known_hosts.new" '{host} {hostkey}' -Encoding ascii
New-Item -ItemType Directory -Force (Split-Path $c) | Out-Null
$rest = if (Test-Path $c) {{ (Get-Content $c -Raw) -replace '(?s)# rhyper-docker begin.*?# rhyper-docker end\r?\n?', '' }} else {{ '' }}
# first in the file: OpenSSH takes the first value it finds, so a later 'Host *' cannot override these
# ends with 'Host *', so options the file had before the block apply to every host again, as they did
$block = "# rhyper-docker begin`r`nHost rhyper-docker`r`n  HostName {host}`r`n  User {user}`r`n  IdentityFile $k`r`n  UserKnownHostsFile $d\known_hosts`r`n  StrictHostKeyChecking yes`r`n  HostKeyAlgorithms ssh-ed25519`r`n  BatchMode yes`r`nHost *`r`n# rhyper-docker end`r`n"
Set-Content $cn (($block -replace [regex]::Escape("$d\known_hosts"), "$d\known_hosts.new") + $rest) -Encoding ascii
Lock "$d\key" $true; Lock $k $false
$g = & ssh -G -F $cn rhyper-docker; if ($LASTEXITCODE) {{ throw "ssh -G exited $LASTEXITCODE" }}
foreach ($want in 'user {user}', 'hostname {host}', 'batchmode yes') {{ if ($g -notcontains $want) {{ throw "ssh -G rhyper-docker does not give '$want'" }} }}
Copy-Item -Force $k $probe; Lock $probe $false @()
try {{ & ssh -F $cn -i $probe rhyper-docker docker version --format '{{{{.Server.Os}}}}'; if ($LASTEXITCODE) {{ throw "ssh to the Linux VM failed ($LASTEXITCODE)" }} }} finally {{ Remove-Item -Force $probe }}
$exe = "$env:ProgramFiles\Docker\docker.exe"
if (-not (Test-Path $exe)) {{
    $zip = "$env:TEMP\docker-{DOCKER_VERSION}.zip"
    Invoke-WebRequest "https://download.docker.com/win/static/stable/x86_64/docker-{DOCKER_VERSION}.zip" -OutFile $zip -UseBasicParsing
    try {{
        $h = (Get-FileHash $zip -Algorithm SHA256).Hash; if ($h -ne '{DOCKER_SHA256}') {{ throw "docker zip SHA-256 $h does not match the pinned {DOCKER_SHA256}" }}
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $z = [IO.Compression.ZipFile]::OpenRead($zip); New-Item -ItemType Directory -Force (Split-Path $exe) | Out-Null
        try {{ [IO.Compression.ZipFileExtensions]::ExtractToFile(($z.Entries | Where-Object FullName -eq 'docker/docker.exe'), $exe, $true) }} finally {{ $z.Dispose() }}
    }} finally {{ Remove-Item $zip -Force -ErrorAction SilentlyContinue }}
    $mp = [Environment]::GetEnvironmentVariable('Path', 'Machine'); if ($mp -notlike "*$(Split-Path $exe)*") {{ [Environment]::SetEnvironmentVariable('Path', "$mp;$(Split-Path $exe)", 'Machine') }}
}}
}} catch {{ Set-Acl "$d\key" $oldkey; Set-Acl $k $oldacl; Remove-Item "$d\known_hosts.new", $cn, "$kh.bak", "$c.rhyper-bak" -ErrorAction SilentlyContinue; throw }}
# publish; if that fails partway, put back what changed: files, ACLs and DOCKER_HOST
$khdone = $false; $cdone = $false
try {{
    $khdone = $true; Move-Item -Force "$d\known_hosts.new" $kh
    $cdone = $true; Set-Content $c ($block + $rest) -Encoding ascii; Remove-Item $cn
    # a local Docker Engine (docker-ce) keeps the default endpoint: DOCKER_HOST would send its commands to Linux.
    # Only a DOCKER_HOST this tool set is removed then; any other value is the user's.
    if (Get-Service docker -ErrorAction SilentlyContinue) {{
        if ($oldhost -eq 'ssh://rhyper-docker') {{ [Environment]::SetEnvironmentVariable('DOCKER_HOST', $null, 'Machine') }}
        'local-engine'
    }} else {{ [Environment]::SetEnvironmentVariable('DOCKER_HOST', 'ssh://rhyper-docker', 'Machine') }}
}} catch {{
    if ($khdone) {{ if ($hadkh) {{ Move-Item -Force "$kh.bak" $kh }} else {{ Remove-Item $kh -ErrorAction SilentlyContinue }} }}
    if ($cdone) {{ if ($hadc) {{ Move-Item -Force "$c.rhyper-bak" $c }} else {{ Remove-Item $c -ErrorAction SilentlyContinue }} }}
    Remove-Item "$kh.bak", "$c.rhyper-bak" -ErrorAction SilentlyContinue
    [Environment]::SetEnvironmentVariable('DOCKER_HOST', $oldhost, 'Machine')
    Set-Acl "$d\key" $oldkey; Set-Acl $k $oldacl; Remove-Item "$d\known_hosts.new", $cn -ErrorAction SilentlyContinue; throw
}}
Remove-Item "$kh.bak", "$c.rhyper-bak" -ErrorAction SilentlyContinue
'published'"##), "", std::time::Duration::from_secs(300)).inspect_err(|_| undo())?;
    if code != 0 || !out.contains("published") { undo(); return Err(format!("{win}: {}{}", out.trim(), err.trim())); }
    Ok(if out.contains("local-engine") {
        format!("{win}: ssh host rhyper-docker ({user}@{host}, host key pinned); its local Docker Engine stays the default, so use docker -H ssh://rhyper-docker for {lin}'s engine")
    } else {
        format!("{win}: DOCKER_HOST=ssh://rhyper-docker ({user}@{host}, host key pinned) for new sessions; docker uses {lin}'s engine")
    })
}

/// The optional `switch` (and `mac`) arguments: a second adapter on that switch, with a static MAC (random unless
/// given) so vm_docker_link and DHCP reservations can find it.
fn switch_arg(a: &Value, mut st: Settings) -> Result<Settings, String> {
    let s = |k: &str| a.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
    if let Some(sw) = s("switch") {
        st.switch = sw;
        st.mac = s("mac").unwrap_or_else(crate::linux::random_mac);
    } else if s("mac").is_some() {
        return Err("mac is for the switch adapter: give switch".into());
    }
    Ok(st)
}

fn media_dir(store: &Store, name: &str) -> PathBuf { store.vm_dir(name).join("install") }

/// Builds `<vm>\install\answers.iso` from the files; the folder gets an ACL for the current user only first.
fn build_media(dir: &Path, files: &[(String, Vec<u8>)]) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // a fresh DACL: this user only, nothing inherited or explicit from elsewhere
    crate::agent_media::private(dir)?;
    let iso = dir.join("answers.iso");
    crate::agent_media::build_iso(files, &iso, "RHYPER", true).map(|_| iso)
}

fn install(store: &Store, a: &Value) -> Result<String, String> {
    let name = a.get("name").and_then(Value::as_str).ok_or("missing argument: name")?.to_string();
    crate::vm::valid_name(&name)?;
    if a.get("nested_virt").and_then(Value::as_bool) == Some(true) {
        // measured: on the BIOS chipset without VMBus, Windows (Server 2022 Setup) never gets past its boot logo
        return Err("nested_virt is not supported for Windows VMs: OpenVMM on WHP has no VMBus with it, and Windows Server 2022 Setup did \
            not get past its boot logo without VMBus in tests. For Docker: the docker-ce app (Windows containers) and vm_docker_link to a nested_virt Linux VM (Linux containers)".into());
    }
    if store.exists(&name) { return Err(format!("VM {name} already exists")); }
    let iso = PathBuf::from(a.get("iso").and_then(Value::as_str).ok_or("missing argument: iso")?);
    if !iso.is_file() { return Err(format!("file not found: {}", iso.display())); }
    let mut o = opts(a, &name)?;
    let num = |k: &str, d: u64| a.get(k).and_then(Value::as_u64).unwrap_or(d);
    let cpus = crate::mcp::u32_arg(a, "cpus")?.unwrap_or(2);
    let memory_mb = crate::mcp::u32_arg(a, "memory_mb")?.unwrap_or(8192);
    if !(1..=64).contains(&cpus) { return Err("cpus must be 1-64".into()); }
    if !(128..=1_048_576).contains(&memory_mb) { return Err("memory_mb must be 128-1048576".into()); }
    let disk_gb = num("disk_size_gb", 64);
    if !(1..=65536).contains(&disk_gb) { return Err("disk_size_gb must be 1-65536".into()); }
    // validate port, switch, settings and agent binary before mounting the ISO or writing a 64 GB fixed VHD
    let mut vnc = match a.get("vnc_port").and_then(Value::as_u64) {
        Some(p) => u16::try_from(p).ok().filter(|&p| p >= 1024).ok_or("vnc_port must be 1024-65535")?,
        None => crate::agent::free_port()?,
    };
    let mut pre_settings = Settings {
        firmware: "uefi".into(), secure_boot: true, secure_boot_template: "windows".into(),
        tpm: a.get("tpm").and_then(Value::as_bool).unwrap_or(true), network: true, vnc_port: Some(vnc),
        drives: vec![Drive { path: iso.display().to_string(), dvd: true, read_only: true, ..Default::default() }],
        port_forwards: a.get("ssh_port_forward").and_then(Value::as_u64).map(|p| vec![format!("tcp::{p}-:22")]).unwrap_or_default(),
        notes: "unattended Windows install (vm_install_windows)".into(),
        ..Default::default()
    };
    pre_settings = switch_arg(a, pre_settings)?;
    if !pre_settings.switch.is_empty() { crate::switch::get(&pre_settings.switch)?; }
    pre_settings.validate(false)?;
    let agent_bin = crate::agent::agent_binary_windows();
    if !agent_bin.is_file() { return Err(format!("guest agent not found at {}", agent_bin.display())); }
    let names = editions(&iso)?;
    o.edition = pick_edition(&names, &o.edition)?;
    let dir = store.new_dir(&name)?;
    let r = (|| {
        let disk = dir.join("disk.vhd").display().to_string();
        crate::disk::create(&disk, disk_gb, "vhd", None, "fixed")?;
        let (xml, script) = (unattend_xml(&o), setup_ps1(&o, "setup"));
        let key = a.get("tailscale_authkey").and_then(Value::as_str).filter(|k| !k.is_empty());
        let mut files = vec![("autounattend.xml".to_string(), xml.into_bytes()), ("rhyper-setup.ps1".to_string(), script.into_bytes())];
        if let Some(k) = key { files.push(("rhyper-tailscale.key".into(), k.as_bytes().to_vec())); }
        // the Windows guest agent (exe, this VM's public key, installer)
        files.extend(crate::agent_media::files(store, &name, "windows")?.into_iter().map(|(n, b)| (format!("rhyper-agent\\{n}"), b)));
        let media = build_media(&media_dir(store, &name), &files)?;
        pre_settings.drives.push(Drive { path: media.display().to_string(), dvd: true, read_only: true, ..Default::default() });
        store.create(VmConfig { name: name.clone(), agent: true, cpus, memory_mb, disk: Some(disk), settings: pre_settings, ..Default::default() })
    })();
    if let Err(e) = r { store.abandon_dir(&dir); let _ = std::fs::remove_dir_all(&dir); return Err(e); }
    let mut msg = format!("created {name} ({}), answer media in {}", o.edition, media_dir(store, &name).display());
    if a.get("start").and_then(Value::as_bool).unwrap_or(true) {
        let force = a.get("force").and_then(Value::as_bool).unwrap_or(false);
        let pid = store.start_picked_vnc(&name, force, a.get("vnc_port").is_none()).inspect_err(|_| { store.abandon_dir(&dir); let _ = std::fs::remove_dir_all(&dir); })?;
        vnc = store.load(&name)?.settings.vnc_port.unwrap_or(vnc);
        tap_keys(vnc);
        msg += &format!("; started (openvmm pid {pid}), VNC on 127.0.0.1:{vnc}; follow it with vm_install_status");
    }
    if o.domain.is_some() { msg += "; the domain join needs a domain controller the guest can reach over the NAT network"; }
    Ok(msg)
}

static APP_INSTALLS: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);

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
    {
        let mut g = crate::vm::lock(&APP_INSTALLS);
        if !g.get_or_insert_with(std::collections::HashSet::new).insert(name.to_string()) {
            return Err(format!("app install is already running on {name}"));
        }
    }
    let script = setup_ps1(&o, "apps");
    let log = store.vm_dir(name).join("install-apps.log");
    let out = match std::fs::File::create(&log) {
        Ok(f) => f,
        Err(e) => { crate::vm::lock(&APP_INSTALLS).get_or_insert_with(std::collections::HashSet::new).remove(name); return Err(e.to_string()); }
    };
    // a script on ssh's stdin stalls past a few KB on Server 2022's inbox OpenSSH: copy it over with scp, then run the file
    let local = store.vm_dir(name).join("install-apps.ps1");
    if let Err(e) = std::fs::write(&local, &script) {
        crate::vm::lock(&APP_INSTALLS).get_or_insert_with(std::collections::HashSet::new).remove(name);
        return Err(e.to_string());
    }
    let kh = crate::ssh::known_hosts(&store.vm_dir(name));
    let mut mk = crate::ssh::command("ssh", port, &kh, Some(&pw));
    mk.stdin(std::process::Stdio::null()).args(["--", &format!("{user}@127.0.0.1"), "powershell -NoProfile -Command \"New-Item -ItemType Directory -Force C:\\rhyper | Out-Null\""])
        .stdout(out.try_clone().map_err(|e| e.to_string())?).stderr(out.try_clone().map_err(|e| e.to_string())?);
    let mut scp = crate::ssh::command("scp", port, &kh, Some(&pw));
    scp.stdin(std::process::Stdio::null()).arg("--").arg(&local).arg(format!("{user}@127.0.0.1:C:/rhyper/install-apps.ps1"))
        .stdout(out.try_clone().map_err(|e| e.to_string())?).stderr(out.try_clone().map_err(|e| e.to_string())?);
    let mut ssh = crate::ssh::command("ssh", port, &kh, Some(&pw));
    ssh.stdin(std::process::Stdio::null()).args(["--", &format!("{user}@127.0.0.1"),
        "powershell -NoProfile -ExecutionPolicy Bypass -File C:\\rhyper\\install-apps.ps1"])
        .stdout(out.try_clone().map_err(|e| e.to_string())?).stderr(out);
    let (vm_name, log_bg) = (name.to_string(), log.clone());
    std::thread::spawn(move || {
        let append_err = |msg: &str| {
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log_bg) {
                let _ = writeln!(f, "RHYPER-SETUP-FAILED: {msg}");
            }
        };
        if !mk.status().is_ok_and(|s| s.success()) {
            append_err("failed to create C:\\rhyper over SSH");
        } else if !scp.status().is_ok_and(|s| s.success()) {
            append_err("failed to copy install-apps.ps1 over SCP");
        } else if !ssh.status().is_ok_and(|s| s.success()) {
            append_err("install-apps.ps1 exited non-zero over SSH");
        }
        let _ = std::fs::remove_file(local);
        crate::vm::lock(&APP_INSTALLS).get_or_insert_with(std::collections::HashSet::new).remove(&vm_name);
    });
    Ok(format!("installing on {name} over SSH (port {port}); progress in vm_install_status and {}", log.display()))
}

/// Phase, recent progress and outcome from the RHYPER-SETUP lines of the serial log.
pub fn parse_status(log: &str, lines: usize) -> Value {
    let ours: Vec<&str> = log.lines().filter(|l| l.contains("RHYPER-SETUP")).map(str::trim).collect();
    let phase = ours.iter().rev().find_map(|l| l.split("phase=").nth(1)).map(|p| p.split_whitespace().next().unwrap_or("").to_string());
    let failed = ours.iter().rev().find_map(|l| l.split_once("RHYPER-SETUP-FAILED:").map(|(_, r)| r.trim()));
    let done = ours.iter().any(|l| l.contains("RHYPER-SETUP-DONE"));
    let item_failures: Vec<&str> = ours.iter().filter_map(|l| l.split("item-failed: ").nth(1)).collect();
    json!({ "phase": phase.unwrap_or_else(|| "installing Windows (no setup output yet)".into()), "done": done, "failed": failed, "item_failures": item_failures,
            "progress": ours[ours.len().saturating_sub(lines)..] })
}

/// Reads at most the last `max` bytes of a file (serial logs can grow large during long installs).
pub(crate) fn read_tail_bytes(path: &Path, max: u64) -> String {
    use std::io::{Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return String::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let from = len.saturating_sub(max);
    let mut b = Vec::new();
    if f.seek(SeekFrom::Start(from)).is_err() || (&mut f).take(len - from).read_to_end(&mut b).is_err() { return String::new(); }
    String::from_utf8_lossy(&b).into_owned()
}

fn status(store: &Store, a: &Value) -> Result<String, String> {
    let name = a.get("name").and_then(Value::as_str).ok_or("missing argument: name")?;
    if crate::linux::is_install(store, name) { return crate::linux::status(store, name); }
    store.load(name)?;
    let lines = a.get("lines").and_then(Value::as_u64).unwrap_or(20) as usize;
    let apps_log = store.vm_dir(name).join("install-apps.log");
    // parse install-apps.log alone when present so initial OS setup's RHYPER-SETUP-DONE doesn't mask an active app install
    let log = if apps_log.is_file() {
        read_tail_bytes(&apps_log, 4 << 20)
    } else {
        read_tail_bytes(&store.serial_log(name), 4 << 20)
    };
    let mut v = parse_status(&log, lines);
    let running = crate::vm::running(name);
    v["running"] = json!(running);
    let dir = media_dir(store, name);
    if v["done"] == true && dir.exists() {
        let op = crate::vm::op_lock(name);
        let _og = crate::vm::lock(&op);
        if let Ok(mut vm) = store.load(name) {
            // the media holds passwords: drop it once setup finished; OpenVMM holds it open while the VM runs
            let before = vm.settings.drives.len();
            vm.settings.drives.retain(|d| !Path::new(&d.path).starts_with(&dir));
            if vm.settings.drives.len() != before { store.save(&vm)?; }
            v["media"] = json!(if !crate::vm::running(name) && std::fs::remove_dir_all(&dir).is_ok() { "deleted" } else { "detached; deleted once the VM is off (call vm_install_status again)" });
        }
    }
    Ok(serde_json::to_string_pretty(&v).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn o() -> Opts {
        Opts { edition: "Windows 11 Pro".into(), locale: "en-US".into(), timezone: "UTC".into(), computer_name: "w11".into(),
            admin_user: "admin".into(), admin_password: "p<&>\"'w".into(), users: vec![("bob".into(), "b&b".into(), false, "Bob <B>".into())],
            domain: None, domain_users: vec![], apps: vec!["Tailscale.Tailscale".into(), "Fortinet.FortiClientVPN".into()], windows_updates: true, features: vec![] }
    }
    #[test]
    fn xml_escapes_and_sections() {
        let x = unattend_xml(&o());
        assert!(x.contains("<Value>p&lt;&amp;&gt;&quot;&apos;w</Value>") && !x.contains("p<&>"), "password escaped");
        assert!(x.contains("<DisplayName>Bob &lt;B&gt;</DisplayName><Group>Users</Group>"));
        assert!(x.contains("<Value>Windows 11 Pro</Value>") && x.contains("VK7JG-NPHTM") && x.contains("<Type>EFI</Type>"));
        assert!(!x.contains("UnattendedJoin"));
        // "PASS" inside passwords or computer name must never be rewritten
        let mut p = o();
        p.admin_password = "MYPASS123!".into();
        p.computer_name = "BYPASS01".into();
        let px = unattend_xml(&p);
        assert!(px.contains("<Value>MYPASS123!</Value>") && px.contains("<ComputerName>BYPASS01</ComputerName>"));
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
        assert!(s.contains("'msix', 'appx'") && s.contains("Add-AppxProvisionedPackage"), "MSIX manifests are provisioned, not run");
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
    fn docker_zip_is_pinned() {
        assert!(DOCKER_SHA256.len() == 64 && DOCKER_SHA256.chars().all(|c| c.is_ascii_hexdigit()));
        let s = setup_ps1(&o(), "apps");
        assert!(s.contains(&format!("$DockerSha256 = '{DOCKER_SHA256}'")) && s.contains("does not match the pinned"));
    }
    #[test]
    fn install_takes_switch() {
        let st = switch_arg(&json!({ "switch": "lab" }), Settings { network: true, ..Default::default() }).unwrap();
        assert!(st.switch == "lab" && st.network && st.mac.len() == 17, "{st:?}");
        let st = switch_arg(&json!({ "switch": "lab", "mac": "00-15-5D-00-00-01" }), Settings::default()).unwrap();
        assert_eq!(st.mac, "00-15-5D-00-00-01");
        assert!(switch_arg(&json!({}), Settings::default()).unwrap().switch.is_empty());
        assert!(switch_arg(&json!({ "mac": "00-15-5D-00-00-01" }), Settings::default()).is_err());
    }

    #[test]
    fn docker_link_authorizes_as_the_account() {
        let k = "ssh-ed25519 AAAAC3Nza";
        let a = authorize_script("rhyper", k);
        assert!(a.starts_with("su -s /bin/sh -c ") && a.contains("' rhyper && usermod -aG docker rhyper") && !a.contains("chown"), "{a}");
        assert!(a.contains("echo key-added") && a.contains(&format!("grep -qxF \"{k}\"")));
        let u = unauthorize_script("rhyper", k);
        assert!(u.contains(&format!("grep -vxF \"{k}\"")) && u.ends_with("' rhyper"), "{u}");
        // a real shell: the key is added once, then removed, and a key that was there before stays
        if std::process::Command::new("sh").arg("-c").arg("true").status().is_ok_and(|s| s.success()) {
            let home = std::env::temp_dir().join(format!("rhyper-ak-{}", std::process::id()));
            std::fs::create_dir_all(home.join(".ssh")).unwrap();
            std::fs::write(home.join(".ssh/authorized_keys"), "ssh-ed25519 OLD\n").unwrap();
            // the same commands, without su (tests run unprivileged)
            let body = |s: &str| s.split_once("-c '").unwrap().1.rsplit_once("' rhyper").unwrap().0.replace("'\\''", "'");
            let run = |s: &str| String::from_utf8(std::process::Command::new("sh").arg("-c").arg(s).env("HOME", &home).output().unwrap().stdout).unwrap();
            assert_eq!(run(&body(&a)).trim(), "key-added");
            assert_eq!(run(&body(&a)).trim(), "", "added once");
            run(&body(&u));
            assert_eq!(std::fs::read_to_string(home.join(".ssh/authorized_keys")).unwrap(), "ssh-ed25519 OLD\n");
            let _ = std::fs::remove_dir_all(&home);
        }
    }

    #[test]
    fn docker_link_parses_guest_output() {
        assert_eq!(first_ipv4("3: enp0s10    inet 10.0.0.7/24 brd 10.0.0.255 scope global enp0s10").as_deref(), Some("10.0.0.7"));
        assert_eq!(first_ipv4(""), None);
        let two = "3: e0    inet 169.254.20.10/16 scope link e0\n3: e0    inet 10.0.0.7/24 scope global e0";
        assert_eq!(first_ipv4(two).as_deref(), Some("10.0.0.7"));
        assert_eq!(first_ipv4("3: e0    inet 169.254.20.10/16 scope link").as_deref(), Some("169.254.20.10"));
        assert_eq!(ed25519("ssh-ed25519 AAAAC3Nza+/= root@x").as_deref(), Some("ssh-ed25519 AAAAC3Nza+/="));
        assert_eq!(ed25519("ssh-ed25519 AAA';rm -rf /"), None);
        assert_eq!(ed25519("ssh-rsa AAAA"), None);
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
        for mode in ["setup", "apps"] {
            let out = std::process::Command::new("powershell.exe").args(["-NoProfile", "-Command", "$e = $null; [void][Management.Automation.Language.Parser]::ParseInput($env:S, [ref]$null, [ref]$e); $e | % Message; exit $e.Count"])
                .env("S", setup_ps1(&v, mode)).output().unwrap();
            assert!(out.status.success(), "{mode}: {}", String::from_utf8_lossy(&out.stdout));
        }
    }
    /// Install-FromManifest with mocked downloads: machine-scope x64 block and its Custom switches, and the
    /// signer fallback for Google.Chrome only when its manifest hash is outdated.
    #[test]
    fn manifest_install_picks_and_verifies() {
        let t = r#"
$ErrorActionPreference = 'Stop'
$e = $null; $ast = [Management.Automation.Language.Parser]::ParseInput($env:S, [ref]$null, [ref]$e)
$ast.FindAll({ $args[0] -is [Management.Automation.Language.FunctionDefinitionAst] -and $args[0].Name -in 'Install-FromManifest', 'Say' }, $true) | % { . ([scriptblock]::Create($_.Extent.Text)) }
$Signers = @{ 'Google.Chrome' = 'Google LLC' }
function Emit($l) { }
function Invoke-RestMethod { @([pscustomobject]@{ type = 'dir'; name = '3.13.17' }) }
function Invoke-WebRequest { param($Uri, $OutFile, [switch]$UseBasicParsing, $Headers, $UserAgent)
    if (-not $OutFile) { return [pscustomobject]@{ Content = $global:Y } }
    if ($UserAgent -ne 'rhyper-setup') { throw 'browser agent' }; $global:Url = $Uri; Set-Content $OutFile 'x' }
function Get-FileHash { [pscustomobject]@{ Hash = $global:H } }
$global:Cn = 'CN=Google LLC, O=Google LLC'
function Get-AuthenticodeSignature { [pscustomobject]@{ Status = 'Valid'; SignerCertificate = [pscustomobject]@{ Subject = $global:Cn } } }
function Start-Process { param($FilePath, $ArgumentList, [switch]$Wait, [switch]$PassThru) $global:Sw = $ArgumentList; New-Object psobject -Property @{ ExitCode = 0 } | Add-Member -PassThru -MemberType ScriptMethod -Name WaitForExit -Value { param($ms) $true } }
$sha = 'A' * 64; $global:H = $sha
$global:Y = "InstallerType: burn`nInstallers:`n- Architecture: x64`n  Scope: user`n  InstallerUrl: https://p/user.exe`n  InstallerSha256: $sha`n  InstallerSwitches:`n    Custom: InstallAllUsers=0`n- Architecture: x64`n  Scope: machine`n  InstallerUrl: https://p/machine.exe`n  InstallerSha256: $sha`n  InstallerSwitches:`n    Custom: InstallAllUsers=1 PrependPath=1`n"
Install-FromManifest 'Python.Python.3.13'
if ($Url -ne 'https://p/machine.exe' -or $Sw -ne '/quiet /norestart InstallAllUsers=1 PrependPath=1') { throw "python: $Url $Sw" }
$global:H = 'B' * 64
Install-FromManifest 'Google.Chrome'
try { Install-FromManifest 'Python.Python.3.13'; throw 'unsigned-fallback' } catch { if ($_.Exception.Message -notmatch 'SHA-256') { throw } }
$global:Cn = 'CN=Google LLC Evil, O=x'
try { Install-FromManifest 'Google.Chrome'; throw 'other-signer' } catch { if ($_.Exception.Message -notmatch 'SHA-256') { throw } }
$global:H = $sha
$global:Y = "Installers:`n- Architecture: x86`n  InstallerType: inno`n  Scope: user`n  InstallerUrl: https://w/u.exe`n  InstallerSha256: $sha`n  InstallerSwitches:`n    Custom: /CURRENTUSER`n- Architecture: x86`n  InstallerType: inno`n  Scope: machine`n  InstallerUrl: https://w/m.exe`n  InstallerSha256: $sha`n  InstallerSwitches:`n    Custom: /ALLUSERS`n"
Install-FromManifest 'WinSCP.WinSCP'
if ($Url -ne 'https://w/m.exe' -or $Sw -ne '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /ALLUSERS') { throw "winscp: $Url $Sw" }
'ok'
"#;
        let out = std::process::Command::new("powershell.exe").args(["-NoProfile", "-Command", "iex $env:T"]).env("T", t).env("S", setup_ps1(&o(), "apps")).output().unwrap();
        let so = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && so.trim_end().ends_with("ok"), "{so}{}", String::from_utf8_lossy(&out.stderr));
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
        assert_eq!(parse_status("console prefix RHYPER-SETUP-DONE\r\n", 5)["done"], true);
        assert_eq!(parse_status("prefix RHYPER-SETUP-FAILED: boom\n", 5)["failed"], "boom");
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

//! `vm_windows_role`: Windows Server roles through the guest agent (AD DS, DHCP, AD CS, domain join, ...).
//!
//! Each role is one idempotent PowerShell script: it checks what is already there, does the rest, prints
//! `PROGRESS: ...` lines and ends with `RESULT: done` or `RESULT: reboot`. On reboot the tool restarts the guest,
//! waits for the agent and runs the script again. Scripts are sent over `exec_stdin`, keeping passwords off the
//! guest's PowerShell command line and out of the host's disk.

use crate::vm::Store;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub fn tools() -> Value {
    let s = json!({ "type": "string" });
    let strs = json!({ "type": "array", "items": { "type": "string" } });
    json!([{ "name": "vm_windows_role", "description": concat!(
        "Configure a Windows Server role in a running VM through the guest agent: idempotent (re-running skips what is done), ",
        "reboots the guest and resumes when the role needs it, and returns the PROGRESS lines (also appended to <vm>\\windows-role.log). ",
        "Roles: network (static IPv4: ip, prefix_length, gateway, dns, mtu), ad_forest (new forest: domain, netbios, safe_mode_password; password becomes DOMAIN\\Administrator's), ",
        "ad_dc (extra DC: domain, user, password, safe_mode_password), domain_join (domain, user, password, ou; dns first), ",
        "ad_objects (ous, groups, users [{name, password, ou, groups}]), dhcp (scope_start, scope_end, prefix_length, router, dns, domain; authorized in AD), ",
        "ca (Enterprise Root CA: user, password, ca_name), features (Install-WindowsFeature names). ",
        "Passwords are used for this call only and never stored."),
      "inputSchema": { "type": "object", "required": ["name", "role"], "properties": {
        "name": s, "role": { "type": "string", "enum": ["network", "ad_forest", "ad_dc", "domain_join", "ad_objects", "dhcp", "ca", "features"] },
        "ip": s, "prefix_length": { "type": "integer", "default": 24 }, "gateway": s, "dns": strs.clone(), "mtu": { "type": "integer" },
        "domain": s, "netbios": s, "user": { "type": "string", "description": "domain admin, e.g. LAB\\Administrator" }, "password": s,
        "safe_mode_password": { "type": "string", "description": "DSRM password" }, "ou": s,
        "ous": strs.clone(), "groups": strs.clone(),
        "users": { "type": "array", "items": { "type": "object", "required": ["name", "password"], "properties": { "name": s, "password": s, "ou": s, "groups": strs.clone() } } },
        "scope_start": s, "scope_end": s, "router": s, "ca_name": s, "names": strs,
        "timeout_s": { "type": "integer", "default": 3600, "description": "whole call, reboots included" } } } }])
}

pub fn call(store: &Store, tool: &str, a: &Value) -> Option<Result<String, String>> {
    match tool { "vm_windows_role" => Some(run(store, a)), _ => None }
}

use crate::windows::q;

fn list(v: &[String]) -> String { format!("@({})", v.iter().map(|s| q(s)).collect::<Vec<_>>().join(",")) }

const PRELUDE: &str = r#"$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'
function P($m) { [Console]::Out.WriteLine("PROGRESS: $m") }  # not pipeline output: functions return their pipeline
function Need-Features($n) {
    $r = Install-WindowsFeature -Name $n -IncludeManagementTools
    if (-not $r.Success) { throw "Install-WindowsFeature $n failed ($($r.ExitCode))" }
    P "features $($n -join ', '): $($r.ExitCode)"
    "$($r.RestartNeeded)" -eq 'Yes'
}
function Cred($u, $p) { New-Object PSCredential($u, (ConvertTo-SecureString $p -AsPlainText -Force)) }
function Wait-AD { for ($i = 0; $i -lt 60; $i++) { try { Get-ADDomain | Out-Null; return } catch { Start-Sleep 10 } }; throw 'AD web services did not answer in 10 min' }
"#;

/// The role's script body (after PRELUDE).
pub fn script(a: &Value) -> Result<String, String> {
    let s = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let req = |k: &str| Some(s(k)).filter(|v| !v.is_empty()).ok_or(format!("missing argument: {k}"));
    let strs = |k: &str| -> Vec<String> { a.get(k).and_then(Value::as_array).map(|v| v.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default() };
    let plen = a.get("prefix_length").and_then(Value::as_u64).unwrap_or(24);
    let check_ip = |k: &str, v: &str| v.parse::<std::net::Ipv4Addr>().map(|_| ()).map_err(|_| format!("{k}: invalid IPv4 address {v:?}"));
    let body = match s("role").as_str() {
        "network" => {
            if !(1..=32).contains(&plen) { return Err("prefix_length must be 1-32".into()); }
            let ip = req("ip")?;
            check_ip("ip", &ip)?;
            let gw = s("gateway");
            if !gw.is_empty() { check_ip("gateway", &gw)?; }
            let dns = strs("dns");
            for d in &dns { check_ip("dns", d)?; }
            let mtu = match a.get("mtu").and_then(Value::as_u64) {
                Some(m) if !(576..=9000).contains(&m) => return Err("mtu must be 576-9000".into()),
                Some(m) => format!("Set-NetIPInterface -InterfaceIndex $n.ifIndex -NlMtuBytes {m}; P 'mtu {m}'"),
                None => String::new(),
            };
            // prefer the adapter holding the IP, else the first non-NAT-looking Up adapter (or lowest ifIndex)
            format!(r#"$ip = {ip}; $n = Get-NetIPAddress -IPAddress $ip -ErrorAction SilentlyContinue | Get-NetAdapter -ErrorAction SilentlyContinue
if (-not $n) {{ $n = Get-NetAdapter | Where-Object Status -eq 'Up' | Sort-Object ifIndex | Select-Object -First 1 }}
$cur = Get-NetIPAddress -InterfaceIndex $n.ifIndex -AddressFamily IPv4 -ErrorAction SilentlyContinue
if (-not ($cur | Where-Object {{ $_.IPAddress -eq $ip -and $_.PrefixOrigin -eq 'Manual' }})) {{
    Set-NetIPInterface -InterfaceIndex $n.ifIndex -Dhcp Disabled
    $cur | Remove-NetIPAddress -Confirm:$false -ErrorAction SilentlyContinue
    Get-NetRoute -InterfaceIndex $n.ifIndex -DestinationPrefix 0.0.0.0/0 -ErrorAction SilentlyContinue | Remove-NetRoute -Confirm:$false
    $g = {gw}; if ($g) {{ New-NetIPAddress -InterfaceIndex $n.ifIndex -IPAddress $ip -PrefixLength {plen} -DefaultGateway $g | Out-Null }} else {{ New-NetIPAddress -InterfaceIndex $n.ifIndex -IPAddress $ip -PrefixLength {plen} | Out-Null }}
    P "$($n.Name): $ip/{plen} gateway $g"
}} else {{ P "$($n.Name) already has $ip" }}
$d = {dns}; if ($d.Count) {{ Set-DnsClientServerAddress -InterfaceIndex $n.ifIndex -ServerAddresses $d; P "dns $($d -join ', ')" }}
{mtu}
'RESULT: done'"#, ip = q(&ip), gw = q(&gw), dns = list(&dns))
        }
        "ad_forest" => format!(r#"$d = {d}
if ((Get-CimInstance Win32_ComputerSystem).DomainRole -ge 4) {{ Wait-AD; P "domain controller of $((Get-ADDomain).DNSRoot)"; 'RESULT: done'; return }}
if (Need-Features 'AD-Domain-Services') {{ 'RESULT: reboot'; return }}
# the built-in Administrator becomes the domain's Administrator: promotion needs it to have a password
Set-LocalUser Administrator -Password (ConvertTo-SecureString {p} -AsPlainText -Force); Enable-LocalUser Administrator
P "promoting to the first DC of a new forest $d"
Install-ADDSForest -DomainName $d -DomainNetbiosName {nb} -SafeModeAdministratorPassword (ConvertTo-SecureString {sm} -AsPlainText -Force) -InstallDns -NoRebootOnCompletion -Force -WarningAction SilentlyContinue | Out-Null
P 'promotion done, rebooting'
'RESULT: reboot'"#, d = q(&req("domain")?), nb = q(&req("netbios")?), sm = q(&req("safe_mode_password")?), p = q(&req("password")?)),
        "ad_dc" => format!(r#"$d = {d}
if ((Get-CimInstance Win32_ComputerSystem).DomainRole -ge 4) {{ Wait-AD; P "domain controller of $((Get-ADDomain).DNSRoot)"; 'RESULT: done'; return }}
if (Need-Features 'AD-Domain-Services') {{ 'RESULT: reboot'; return }}
P "adding a domain controller to $d"
Install-ADDSDomainController -DomainName $d -Credential (Cred {u} {p}) -SafeModeAdministratorPassword (ConvertTo-SecureString {sm} -AsPlainText -Force) -InstallDns -NoRebootOnCompletion -Force -WarningAction SilentlyContinue | Out-Null
P 'promotion done, rebooting'
'RESULT: reboot'"#, d = q(&req("domain")?), u = q(&req("user")?), p = q(&req("password")?), sm = q(&req("safe_mode_password")?)),
        "domain_join" => format!(r#"$d = {d}; $cs = Get-CimInstance Win32_ComputerSystem
if ($cs.PartOfDomain -and $cs.Domain -eq $d) {{ P "member of $d"; 'RESULT: done'; return }}
$a = @{{ DomainName = $d; Credential = (Cred {u} {p}); Force = $true }}; $ou = {ou}; if ($ou) {{ $a.OUPath = $ou }}
Add-Computer @a
P "joined $d, rebooting"
'RESULT: reboot'"#, d = q(&req("domain")?), u = q(&req("user")?), p = q(&req("password")?), ou = q(&s("ou"))),
        "ad_objects" => {
            let users = a.get("users").and_then(Value::as_array).cloned().unwrap_or_default().iter().map(|u| {
                let f = |k: &str| u.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                if f("name").is_empty() || f("password").is_empty() { return Err("each user needs name and password".to_string()); }
                let g: Vec<String> = u.get("groups").and_then(Value::as_array).map(|v| v.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
                Ok(format!("@{{ n = {}; p = {}; ou = {}; g = {} }}", q(&f("name")), q(&f("password")), q(&f("ou")), list(&g)))
            }).collect::<Result<Vec<_>, _>>()?;
            format!(r#"Wait-AD; $dn = (Get-ADDomain).DistinguishedName
function Esc-Ldap([string]$x) {{ $x -replace '\\', '\5c' -replace '\*', '\2a' -replace '\(', '\28' -replace '\)', '\29' -replace "`0", '\00' }}
function Esc-Dn([string]$x) {{ $x = $x -replace '([,\\+"<>;=])', '\$1'; if ($x.StartsWith('#') -or $x.StartsWith(' ')) {{ $x = '\' + $x }}; if ($x.EndsWith(' ')) {{ $x = $x.Substring(0, $x.Length - 1) + '\ ' }}; $x }}
foreach ($o in {ous}) {{ $path = $dn; foreach ($part in ($o -split '/' | Where-Object {{ $_ }})) {{ $lf = "(ou=$(Esc-Ldap $part))"; if (-not (Get-ADOrganizationalUnit -LDAPFilter $lf -SearchBase $path -SearchScope OneLevel)) {{ New-ADOrganizationalUnit -Name $part -Path $path; P "ou $part created" }}; $path = "OU=$(Esc-Dn $part),$path" }} }}
foreach ($g in {groups}) {{ if (-not (Get-ADGroup -Filter {{ Name -eq $g }})) {{ New-ADGroup -Name $g -GroupScope Global -GroupCategory Security; P "group $g created" }} }}
foreach ($u in @({users})) {{
    $un = $u.n
    $path = $null; if ($u.ou) {{ $parts = @($u.ou -split '/' | Where-Object {{ $_ }}); [array]::Reverse($parts); $path = ($parts | ForEach-Object {{ "OU=$(Esc-Dn $_)" }}) -join ',' }}
    $path = if ($path) {{ "$path,$dn" }} else {{ "CN=Users,$dn" }}
    if (-not (Get-ADUser -Filter {{ SamAccountName -eq $un }})) {{ New-ADUser -Name $un -SamAccountName $un -UserPrincipalName "$un@$((Get-ADDomain).DNSRoot)" -Path $path -AccountPassword (ConvertTo-SecureString $u.p -AsPlainText -Force) -Enabled $true; P "user $un created" }}
    foreach ($g in $u.g) {{ Add-ADGroupMember -Identity $g -Members $un; P "user $un in $g" }}
}}
'RESULT: done'"#, ous = list(&strs("ous")), groups = list(&strs("groups")), users = users.join(","))
        }
        "dhcp" => {
            if !(1..=32).contains(&plen) { return Err("prefix_length must be 1-32".into()); }
            let (st, en, rt, dns) = (req("scope_start")?, req("scope_end")?, s("router"), strs("dns"));
            check_ip("scope_start", &st)?;
            check_ip("scope_end", &en)?;
            if !rt.is_empty() { check_ip("router", &rt)?; }
            for d in &dns { check_ip("dns", d)?; }
            format!(r#"if (Need-Features 'DHCP') {{ 'RESULT: reboot'; return }}
$start = {st}; $end = {en}; $mask = (0..3 | ForEach-Object {{ 256 - [math]::Pow(2, 8 - [math]::Min(8, [math]::Max(0, {plen} - 8 * $_))) }}) -join '.'
$net = [ipaddress](([ipaddress]$start).Address -band ([ipaddress]$mask).Address)
$net = $net.IPAddressToString
if (-not (Get-DhcpServerv4Scope -ScopeId $net -ErrorAction SilentlyContinue)) {{ Add-DhcpServerv4Scope -Name 'rhyper lab' -StartRange $start -EndRange $end -SubnetMask $mask -State Active; P "scope $net $start-$end" }}
$o = @{{ ScopeId = $net }}; if ({rt}) {{ $o.Router = {rt} }}; $dns = {dns}; if ($dns.Count) {{ $o.DnsServer = $dns }}; if ({dom}) {{ $o.DnsDomain = {dom} }}
Set-DhcpServerv4OptionValue @o -Force
Set-ItemProperty HKLM:\SOFTWARE\Microsoft\ServerManager\Roles\12 -Name ConfigurationState -Value 2 -ErrorAction SilentlyContinue
$fq = [Net.Dns]::GetHostEntry('').HostName; $ip = (Get-NetIPAddress -AddressFamily IPv4 | Where-Object PrefixOrigin -eq 'Manual' | Select-Object -First 1).IPAddress
if (-not (Get-DhcpServerInDC | Where-Object IPAddress -eq $ip)) {{ Add-DhcpServerInDC -DnsName $fq -IPAddress $ip; P "authorized $fq ($ip) in AD" }}
Add-DhcpServerSecurityGroup -ErrorAction SilentlyContinue; Restart-Service DHCPServer
P "dhcp scope $net active; authorized: $((Get-DhcpServerInDC | ForEach-Object DnsName) -join ', ')"
'RESULT: done'"#, st = q(&st), en = q(&en), rt = q(&rt), dns = list(&dns), dom = q(&s("domain")))
        }
        "ca" => format!(r#"if (Need-Features 'ADCS-Cert-Authority') {{ 'RESULT: reboot'; return }}
if (Get-Service CertSvc -ErrorAction SilentlyContinue | Where-Object Status -eq 'Running') {{ P "CA $((certutil -cainfo name | Select-String 'CA name').Line)"; 'RESULT: done'; return }}
$cn = {cn}
Install-AdcsCertificationAuthority -CAType EnterpriseRootCa -CACommonName $cn -Credential (Cred {u} {p}) -KeyLength 2048 -HashAlgorithmName SHA256 -ValidityPeriod Years -ValidityPeriodUnits 5 -Force | Out-Null
P "Enterprise Root CA $cn installed"
'RESULT: done'"#, cn = q(&req("ca_name")?), u = q(&req("user")?), p = q(&req("password")?)),
        "features" => {
            let n = strs("names");
            if n.is_empty() || !n.iter().all(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))) { return Err("names: feature names (letters, digits, - _ .)".into()); }
            format!("if (Need-Features {}) {{ 'RESULT: reboot'; return }}\n'RESULT: done'", list(&n))
        }
        r => return Err(format!("unknown role {r:?}")),
    };
    Ok(format!("{PRELUDE}{body}"))
}

fn run(store: &Store, a: &Value) -> Result<String, String> {
    let name = a.get("name").and_then(Value::as_str).ok_or("missing argument: name")?;
    store.load(name)?;
    let sc = script(a)?;
    let role = a["role"].as_str().unwrap_or("");
    // PowerShell error text quotes the failing line, which can hold a password: never return or log one
    let mut secrets: Vec<String> = ["password", "safe_mode_password"].iter().filter_map(|k| a.get(*k).and_then(Value::as_str))
        .chain(a.get("users").and_then(Value::as_array).into_iter().flatten().filter_map(|u| u.get("password").and_then(Value::as_str)))
        .filter(|p| p.len() >= 4).flat_map(|p| { let e = q(p); [p.to_string(), e[1..e.len() - 1].to_string()] }).collect(); // as typed, and as the script quotes it
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let redact = |t: &str| redact_secrets(t, &secrets);
    let end = Instant::now() + Duration::from_secs(a.get("timeout_s").and_then(Value::as_u64).unwrap_or(3600).clamp(60, 4 * 3600));
    let log_path = store.vm_dir(name).join("windows-role.log");
    let mut progress = Vec::new();
    let note = |l: &str, progress: &mut Vec<String>| {
        progress.push(l.to_string());
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log_path) {
            use std::io::Write;
            let _ = writeln!(f, "{} {role}: {l}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0));
        }
    };
    for round in 1..=6 {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() { return Err(format!("{role}: timed out\n{}", progress.join("\n"))); }
        let (code, out, err) = store.agent_call(name, "exec_stdin", &sc, "", left).map_err(|e| {
            if e.contains("unknown op") {
                format!("{name}: its guest agent is too old to take scripts on stdin (rhyper does not put passwords on a command line); update it with vm_agent_install")
            } else { redact(&e) }
        })?;
        let (out, err) = (redact(&out), redact(&err));
        for l in out.lines().filter_map(|l| l.trim().strip_prefix("PROGRESS: ")) { note(l, &mut progress); }
        let result = out.lines().rev().find_map(|l| l.trim().strip_prefix("RESULT: ").map(str::to_string));
        match result.as_deref() {
            Some("done") if code == 0 => return Ok(serde_json::to_string_pretty(&json!({ "role": role, "done": true, "rounds": round, "progress": progress })).unwrap()),
            Some("reboot") => {
                note(&format!("round {round}: rebooting the guest (output: {})", out.trim().replace('\n', " / ")), &mut progress);
                // capture boot time before rebooting so slow feature shutdowns don't match the pre-reboot agent
                let prev_boot = boot_time(store, name);
                let _ = store.agent_call(name, "exec", "shutdown.exe /r /t 5 /f /d p:4:1", "", Duration::from_secs(60));
                std::thread::sleep(Duration::from_secs(15));
                wait_agent(store, name, end, prev_boot.as_deref())?;
                note("agent back after reboot", &mut progress);
            }
            _ => return Err(format!("{role} failed (exit {code}): {}\n{}\n{}", err.trim(), out.trim(), progress.join("\n"))),
        }
    }
    Err(format!("{role}: still asking for a reboot after 6 rounds\n{}", progress.join("\n")))
}

fn redact_secrets(t: &str, secrets: &[String]) -> String {
    secrets.iter().fold(t.to_string(), |acc, p| acc.replace(p.as_str(), "********"))
}

fn boot_time(store: &Store, name: &str) -> Option<String> {
    store.agent_call(name, "exec", "(Get-CimInstance Win32_OperatingSystem).LastBootUpTime.ToFileTimeUtc()", "", Duration::from_secs(20))
        .ok().filter(|(c, _, _)| *c == 0).map(|(_, o, _)| o.trim().to_string()).filter(|s| !s.is_empty())
}

/// Polls the agent until it answers with a boot time different from `prev_boot` (when known).
fn wait_agent(store: &Store, name: &str, end: Instant, prev_boot: Option<&str>) -> Result<(), String> {
    while Instant::now() < end {
        if let Some(cur) = boot_time(store, name) {
            if prev_boot.is_none_or(|p| p != cur) { return Ok(()); }
        }
        std::thread::sleep(Duration::from_secs(10));
    }
    Err(format!("{name}: the agent did not come back after the reboot"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scripts_quote_and_validate() {
        let s = script(&json!({ "role": "ad_forest", "domain": "lab.rhyper.test", "netbios": "LAB", "safe_mode_password": "a'b", "password": "x" })).unwrap();
        assert!(s.contains("'a''b'") && s.contains("Install-ADDSForest"));
        assert!(script(&json!({ "role": "ad_forest", "domain": "x" })).is_err());
        assert!(script(&json!({ "role": "features", "names": ["Web-Server; rm"] })).is_err());
        assert!(script(&json!({ "role": "nope" })).is_err());
        let u = script(&json!({ "role": "ad_objects", "users": [{ "name": "alice", "password": "p", "groups": ["G"] }] })).unwrap();
        assert!(u.contains("$un = $u.n") && u.contains("Esc-Ldap") && u.contains("Esc-Dn") && u.contains("g = @('G')"));
        // ca_name with Unicode right double quote is single-quoted, never interpolated into "..."
        let ca = script(&json!({ "role": "ca", "ca_name": "LabCA\u{201D}; whoami; #", "user": "LAB\\Admin", "password": "pw" })).unwrap();
        assert!(ca.contains("P \"Enterprise Root CA $cn installed\"") && ca.contains("$cn = 'LabCA\u{201D}; whoami; #'"));
        // network and dhcp validate IPs, prefix_length and mtu
        assert!(script(&json!({ "role": "network", "ip": "bad", "prefix_length": 24 })).is_err());
        assert!(script(&json!({ "role": "network", "ip": "10.0.0.2", "prefix_length": 99 })).is_err());
        assert!(script(&json!({ "role": "network", "ip": "10.0.0.2", "mtu": 100 })).is_err());
        assert!(script(&json!({ "role": "dhcp", "scope_start": "10.0.0.10", "scope_end": "not-ip" })).is_err());
        // short passwords are ignored by redaction and longer secrets win over prefixes
        let mut secs = vec!["on".to_string(), "pass12".to_string(), "pass1234".to_string()];
        secs.retain(|p| p.len() >= 4);
        secs.sort_by_key(|s| std::cmp::Reverse(s.len()));
        assert_eq!(redact_secrets("RESULT: done pass1234 pass12", &secs), "RESULT: done ******** ********");
    }
}

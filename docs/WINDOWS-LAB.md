# Windows Server lab and Windows 11 on rhyper

## `vm_windows_role`

Configures a Windows Server role in a running VM through the guest agent (COM2; no network or WinRM needed).
Each role is one idempotent PowerShell script: it checks what is there, does the rest, prints `PROGRESS:` lines
and ends with `RESULT: done` or `RESULT: reboot`. On `reboot` the tool restarts the guest, waits for the agent
and runs the script again (up to 6 rounds). Progress lines are returned and appended to `<vm>\windows-role.log`.

| Role | Arguments | Does |
|---|---|---|
| `network` | `ip`, `prefix_length`, `gateway`, `dns`, `mtu` | static IPv4 on the switch adapter |
| `ad_forest` | `domain`, `netbios`, `safe_mode_password`, `password` | AD DS + DNS, new forest; `password` becomes `DOMAIN\Administrator`'s |
| `ad_dc` | `domain`, `user`, `password`, `safe_mode_password` | extra domain controller (with DNS) |
| `domain_join` | `domain`, `user`, `password`, `ou` | joins and reboots |
| `ad_objects` | `ous` (`Lab/Users` nests), `groups`, `users` [{name, password, ou, groups}] | OUs, global groups, users |
| `dhcp` | `scope_start`, `scope_end`, `prefix_length`, `router`, `dns`, `domain` | DHCP role, scope, options, authorized in AD |
| `ca` | `user`, `password`, `ca_name` | AD CS Enterprise Root CA |
| `features` | `names` | `Install-WindowsFeature`, reboot when asked |

Passwords are passed per call and never stored on the host. They are inside the script text for that run, so
the guest sees them on the PowerShell command line while it runs. The agent runs as SYSTEM: steps that need a
domain admin's network identity (DFS namespace and replication, certificate template ACLs, NLB across nodes, IIS
shared configuration on a UNC path) run in `scripts/windows_lab.py` as a one-off scheduled task under
`LAB\Administrator`; its script file is deleted when it finishes. The agent runs one command at a time, so that
helper polls the task with short `vm_exec` calls instead of waiting inside one.

## The lab

`scripts/windows_lab.py` builds it from scratch over MCP (stages `vms network ad dhcp join ca dfs iis farm w19
lease catalog check`, each idempotent; `rds` builds the RDS farm on request):

```powershell
$env:RHYPERD = 'C:\Program Files\rhyper\rhyperd.exe'   # or a build
$env:RHYPER_LAB_PASSWORD = '<password>'                # rhadmin, LAB\Administrator, DSRM, lab users
python scripts\windows_lab.py                          # or: python scripts\windows_lab.py iis farm check
```

| VM | OS | IP | Role |
|---|---|---|---|
| `lab-dc1` | Server 2022 | 192.168.123.100 | first DC of `lab.rhyper.test` (NetBIOS `LAB`), DNS, DHCP (scope .200-.220) |
| `lab-dc2` | Server 2022 | .101 | second DC, DNS |
| `lab-fs1`, `lab-fs2` | Server 2022 | .102, .103 | DFS namespace `\\lab.rhyper.test\lab` (files, www, iis-config, iis-certs), DFS-R between both |
| `lab-web1`, `lab-web2` | Server 2022 | .104, .105 | IIS farm: site `farm` from `\\lab.rhyper.test\lab\www`, shared configuration and Centralized Certificate Store on the namespace, NLB (multicast) VIP .110 |
| `lab-ca` | Server 2022 | .106 | Enterprise Root CA `rhyper Lab Root CA`; WSUS |
| `lab-w19` | Server 2019 | .107 | domain member, IIS, RDS Session Host |
| `win11-test` | Windows 11 Enterprise | .108 | domain member |

All are 8192 MB, 2 vCPUs (`win11-test` 4), on the `lab` nat switch (192.168.123.0/24, host .1), MTU 1280
(Tailscale exit node), static addresses with both DCs as DNS. Installs run on rhyper's per-VM NAT first
(`vm_install_windows`, no updates), then the VMs move to the switch. OUs `Lab/{Users,Servers,Groups}`, groups
`Lab-Admins`, `Lab-WebOps`, `Lab-Users`, users `alice`, `bob`, `svc-iis` (IIS UNC identity).

The farm certificate (`www.lab.rhyper.test`, SAN `farm.lab.rhyper.test`) comes from the lab CA's WebServer
template through `certreq` (Get-Certificate would make the key non-exportable; the CCS needs a PFX). The host
reaches the farm through `netsh interface portproxy`: `127.0.0.1:8080` to VIP:80 and `127.0.0.1:8443` to VIP:443.

```powershell
curl.exe http://127.0.0.1:8080/node.aspx                      # LAB-WEB1 or LAB-WEB2
curl.exe --ssl-no-revoke --cacert $env:TEMP\rhyper-lab-root.pem --resolve www.lab.rhyper.test:8443:127.0.0.1 https://www.lab.rhyper.test:8443/node.aspx
```

## What works on OpenVMM, what does not

Measured on this lab (Server 2022 unless noted), from the `catalog` and `check` stages:

| Item | Result | Evidence / why |
|---|---|---|
| AD DS, 2 DCs | works | `repadmin /replsummary`: LAB-DC1 and LAB-DC2 0/5 fails |
| AD-integrated DNS | works | `lab.rhyper.test` (Domain), `_msdcs.lab.rhyper.test` (Forest) |
| DHCP | works | authorized `lab-dc1.lab.rhyper.test`; `lab-w19` leased 192.168.123.200 from .100 |
| DFS-N + DFS-R | works | file written on LAB-FS1 read on LAB-FS2 |
| IIS shared config + CCS | works | both nodes serve the site from the namespace; HTTPS by SNI from the CCS |
| NLB | works (multicast) | VIP .110; 20 host requests: LAB-WEB1 11, LAB-WEB2 9. ARR not needed |
| AD CS | works | `CN=www.lab.rhyper.test` issued by `rhyper Lab Root CA`; host curl checks the chain |
| Server 2019 member | works | domain member, IIS 200 |
| Print Server | works | `LabPrinter` shared as `\\LAB-FS2\LabPrinter` (Generic / Text Only; Microsoft Print to PDF is not on Server) |
| FTP | works | `220 Microsoft FTP Service` |
| RDS Session Host | works | TermService running; licensing grace period (no RD Licensing server) |
| WSUS | works | WSUS 10.0.20348.143 on 8530 (no sync run: it downloads tens of GB) |
| Failover Clustering | works, no storage | `lab-clu` (.111), both nodes Up; no shared disks (rhyper has no shared VHDX / iSCSI target in the lab) |
| Windows Admin Center | works | service running, gateway answers HTTPS (403 to an unauthenticated curl) |
| Nested Hyper-V, WSL 2, Docker Desktop, Sandbox | does not run | WHP refuses the hypercall exit OpenVMM needs for VMBus messages on a nested partition (`set up partition`: invalid parameter), so `nested_virt` VMs run without VMBus. Server 2022 Setup on the BIOS chipset without VMBus stops at its boot logo (0% CPU); with the Hyper-V enlightenments also hidden (and the reference-time MSR emulated for the BIOS) it spins after reading 400 MB of the DVD. `vm_install_windows` refuses `nested_virt` |
| Docker Engine, Windows containers (Server 2022) | works | `docker-ce` app + `containers` feature; `docker run --rm --isolation=process mcr.microsoft.com/windows/nanoserver:ltsc2022 cmd /c ver`: `Microsoft Windows [Version 10.0.20348.6019]` |
| Linux containers from a Windows guest | works | `vm_docker_link` to a `nested_virt` Linux Docker VM on a shared rhyper switch: `docker run --rm alpine uname -sm`: `Linux x86_64` |

Rough timings on this host: an unattended Server install to the agent about 12 min, AD forest 6 min,
second DC 8 min, the whole lab about 3 h. The OpenSSH capability and the winget bootstrap dominate app installs.

## Windows 11 (`win11-test`)

Windows 11 Enterprise Evaluation 26H2 (build 26300.10251 after updates), 8192 MB, 4 vCPUs, TPM and Secure Boot,
`rhadmin` (admin) and `user1` (not admin). Installed and checked from the registry: Tailscale, FortiClient VPN,
7-Zip, Docker Desktop, Adobe Acrobat Reader, Notepad++, VS Code, the VC++ 2005-2022 redistributables, Claude Code
and the Codex CLI; TelnetClient, Hyper-V, WSL and VirtualMachinePlatform enabled; all Windows updates. Hyper-V's
services run and `Get-VMHost` answers, but `Start-VM` fails ("one of the Hyper-V components is not running": no
virtualization extensions in the guest), and Docker Desktop starts and stops at "WSL not installed" for the same
reason (WSL 2 needs the hypervisor).

### Apps and features, 2026-12-13

After a hard power-off (hung ~10 h in an update shutdown) `win11-test` booted, the agent answered, `chkdsk C: /scan`
found no problems (0 KB in bad sectors), Windows Update had 0 pending updates and no reboot pending (UBR 10251),
and the earlier apps were all still registered (7-Zip, Acrobat, Docker Desktop, FortiClient VPN, Notepad++,
Tailscale, VC++ runtimes).

The apps ran through setup.ps1's `apps` mode (the same script `vm_install_apps` copies over), started as a SYSTEM
scheduled task through `vm_exec`, because `vm_install_apps` needs a local admin's password for SSH and the lab
password is not on the host. winget as SYSTEM is not on `PATH`: the bootstrap (`Repair-WinGetPackageManager`)
fails under Windows PowerShell ("not supported in Windows PowerShell"), then setup finds `winget.exe` by path.

| App | Result | Path | Evidence |
|---|---|---|---|
| firefox | installed | winget | `firefox.exe` 162.0 |
| git | installed | winget | `git --version`: 2.56.1.windows.2 |
| nodejs | installed | winget | `node --version` v26.15.0, `npm` 11.21.3 |
| putty | installed | winget | `plink -V`: Release 0.85 |
| vlc | installed | winget | `vlc.exe` 3.0.24.0 |
| powershell7 | installed | manifest (after fix) | winget `-2147024809`; the manifest is an `.msixbundle`, which setup ran as an exe ("not a valid application"). Now provisioned with `Add-AppxProvisionedPackage`: `pwsh -v` PowerShell 7.7.1 |
| chrome | not installed | manifest refused | winget `-1978335215` x3; the manifest URL is Google's unversioned "latest" MSI, so its SHA-256 no longer matches the manifest: setup refused it |
| winscp | not installed | manifest refused | winget `-1978334964`; the manifest URL is a SourceForge `/download` page (HTML), SHA-256 mismatch: refused |
| python | not installed | both failed | winget `-1978335226` (installer failed, as SYSTEM); the manifest's burn installer exited 3 |

Checks: the manifest fallback verifies the download's SHA-256 against `InstallerSha256` (refusals above show it
runs; success is not logged). Authenticode is checked only for the Win32-OpenSSH MSI and FortiClient, not for
winget/manifest apps; winget checks its own hash.

### Apps over SSH (`vm_install_apps` path), `rds-sh1` (Server 2022), 2026-12-13

`vm_install_apps` copies setup.ps1 (`apps` mode) to the guest and runs it over SSH as the local admin. Over SSH the
winget bootstrap cannot work: App Installer's MSIX deployment fails with `0x80073D19` ("a user was logged off"),
because an SSH logon has no interactive profile session. So on Server every app takes the winget-pkgs manifest path.
The earlier winget codes decode as: Chrome `0x8A150011` installer hash mismatch, WinSCP `0x8A15010C` install
cancelled, Python `0x8A150006` installer failed.

Root causes in the manifest path, and the fixes:

- **Chrome**: the manifest URL is Google's unversioned enterprise MSI (served 159.0.8154.59 while the manifest
  said 157.0.8103.79), so its SHA-256 is stale. Now a hash mismatch is accepted only for ids in `$Signers`
  (`Google.Chrome` = `Google LLC`), when the file has a valid Authenticode signature with that subject CN. Every
  other id still requires the manifest hash.
- **WinSCP**: SourceForge's `/download` URL returns an HTML page to a browser user agent and a redirect to the
  file to other clients. Downloads now use the `rhyper-setup` user agent, and the manifest SHA-256 matches.
- **Python**: burn exit 3 is `0x80070003` (path not found) from the per-user (`JustForMe`) MSI packages when
  run as SYSTEM, reproduced with `/log`. The block's `InstallerSwitches: Custom` was never passed. Setup now picks
  the machine-scope block and passes its switches (`InstallAllUsers=1 PrependPath=1`, WinSCP `/ALLUSERS`).

Verified in a fresh SSH session as `rhadmin` with the machine `PATH`:

| App | Result | Path | Evidence |
|---|---|---|---|
| chrome | installed | manifest, Authenticode `CN=Google LLC` | `chrome.exe` 159.0.8154.59 |
| winscp | installed | manifest, SHA-256 | `C:\Program Files (x86)\WinSCP\WinSCP.exe` 6.7.2.0 |
| python | installed (all users) | manifest, SHA-256 | `C:\Program Files\Python313\python.exe`, `python --version` 3.13.17 |
| firefox | installed | manifest | `firefox.exe` 162.0 |
| git | installed | manifest | `git --version` 2.56.1.windows.2 |
| nodejs | installed | manifest | `node --version` v26.15.0, `npm` 11.21.3 |
| putty | installed | manifest | `plink -V` Release 0.85 |
| vlc | installed | manifest | `vlc.exe` 3.0.24.0 |
| powershell7 | provisioned | manifest (`.msixbundle`) | `Microsoft.PowerShell` provisioned package; `pwsh` is registered per user at the next interactive logon, so it was not run over SSH |

Not proven against the installed service: the service runs the released build, so the fixed setup.ps1 was copied
and run with the same SSH steps `vm_install_apps` uses.

| Feature | Windows 11 | Server 2022 (`rds-gw`, via `vm_windows_role features`) |
|---|---|---|
| `containers` | `Containers` Enabled after a reboot (dism) | `Containers` Installed after a reboot; `vmcompute` (Manual) starts |
| `netfx3` | `NetFx3` Enabled (`NDP\v3.5 Install=1`), from Windows Update, about 14 min | `NET-Framework-Core` Installed |

## RDS farm

Four Server 2022 VMs (6144 MB, 2 vCPUs) on the `lab` switch, joined to `lab.rhyper.test`; `python
scripts\windows_lab.py rds` builds it (opt-in stage).

| VM | IP | Role |
|---|---|---|
| `rds-cb` | .112 | RD Connection Broker, RD Web Access, RD Licensing (PerUser) |
| `rds-gw` | .113 | RD Gateway, certificate `CN=RDS-GW.lab.rhyper.test` from `rhyper Lab Root CA` (Machine template) |
| `rds-sh1`, `rds-sh2` | .114, .115 | RD Session Hosts, collection `Lab` (user group `LAB\RDS-Users`) |

Steps: `vm_install_windows`, then `vm_configure` onto the switch, `vm_windows_role network` and `domain_join`;
`New-RDSessionDeployment`, `Add-RDServer` (RDS-LICENSING, RDS-GATEWAY), `New-RDSessionCollection`,
`Set-RDLicenseConfiguration -Mode PerUser` and `Set-RDDeploymentGatewayConfiguration` run on `rds-cb` as a domain
account that is local admin on all four (a scheduled task: the RemoteDesktop module needs a user, not SYSTEM). The
gateway certificate is enrolled as SYSTEM on `rds-gw` and bound with `RDS:\GatewayServer\SSLCertificate\Thumbprint`.

| Check | Result |
|---|---|
| `Get-RDServer` | RDS-CB {CONNECTION-BROKER, WEB-ACCESS, LICENSING}, RDS-GW {GATEWAY}, RDS-SH1/2 {RD-SERVER} |
| Collection | `Lab`, PooledUnmanaged, size 2, both hosts NewConnectionAllowed |
| RD Web | `https://rds-cb.lab.rhyper.test/RDWeb` 200 (login page) from the host |
| RD Gateway | TSGateway running; 443 serves the lab CA certificate; CAP `RDG_CAP_AllUsers`, RAPs `RDG_AllDomainComputers`, `RDG_RDConnectionBrokers` |
| RDP direct | FreeRDP 3 (`xfreerdp3 +auth-only` in Docker) to rds-sh1 and rds-sh2 as `LAB\rdsuser1`: NLA passes and the server reaches licensing; 4624 on both from 192.168.123.1. A wrong password fails NLA |
| RDP via gateway | `/gateway:g:rds-gw...,type:http` to both hosts: gateway events 200 (CAP, NTLM), 300 (RAP), 302 connected, 303; 4624 on the hosts from .113 |

Not tested: a full graphical session (FreeRDP `+auth-only` stops after licensing) and RD Web's feed with a
signed-in user. RD Licensing is installed but not activated (grace period). After a reboot `TSGateway`
(Automatic) was found stopped once and was started by hand.

## Pitfalls met on the way

- `vm_install_windows` used to turn on `nested_virt` for Hyper-V, WSL and Docker Desktop. OpenVMM on WHP refuses
  VMBus (synic) with nested virtualization, and the network and disks need VMBus, so such a VM did not start.
  `nested_virt` is now refused for Windows; those features install but their hypervisor does not run.
- `Add-WindowsCapability OpenSSH.Server` hung for about an hour on Windows 11 26H2; it is bounded to 15 minutes,
  then Microsoft's Win32-OpenSSH MSI (signature checked) is installed. `Repair-WinGetPackageManager` spun for over
  an hour on Server 2022; the winget bootstrap is bounded to 10 minutes, then apps install from their winget-pkgs
  manifest. When winget itself fails an app (Tailscale on Windows 11 26H2: `-1978335138`), the manifest is tried.
- First-boot winget installs on Windows 11 26H2 failed with `-1978335138` while the same installs over SSH
  later worked; the manifest fallback covers it. FortiClient's online installer starts its payload without
  `/quiet` and waits on a dialog: setup now runs the downloaded payload quietly. The Codex installer asks y/N on a
  console unless `CODEX_NON_INTERACTIVE` is set.
- A script piped to ssh's stdin stalls past a few KB on Server 2022's inbox OpenSSH: `vm_install_apps` copies it
  with `scp` and runs it with `-File`.
- `vm_install_apps` fed its script to `powershell -Command -`, which runs stdin line by line and breaks multi-line
  `try`/`catch`; it now reads stdin whole. It also skipped apps already marked done by the first-boot setup.
- MCP tools run in the daemon: a new build needs a daemon restart (VMs are adopted).
- IIS: after shared configuration switches over, WAS can read a half-written app pool config (500.19); an
  `iisreset` fixes it. http.sys needs `netsh http add sslcert ccs=443` on every node for the CCS. ASP.NET compiles
  as the UNC user, so `svc-iis` needs write access to `Temporary ASP.NET Files`. NLB rules: the cluster-wide
  default rule is replaced by one per port, else the default host takes all traffic.
- A `vm_exec` command over about 4 KB never got an answer on Windows guests (timeout): serial.sys keeps 4 KB of
  COM2 input and, without flow control, drops the rest, so the signed request line arrived cut. The agent now sets
  a 2 MiB input queue (`SetupComm`); guests need the new agent (vm_agent_install) to take longer commands.
- The installed service looked for the Windows agent in the build tree (`vm_install_windows` failed: "guest agent
  not found"); the installer now ships `rhyper-agent.exe` beside `rhyperd.exe`. Two `vm_install_windows` at once
  failed on the fixed VNC port 5950; the default is now a free port.

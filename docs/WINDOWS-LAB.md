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
lease catalog check`, each idempotent):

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

RESULTS_PLACEHOLDER

## Pitfalls met on the way

- `vm_install_windows` used to turn on `nested_virt` for Hyper-V, WSL and Docker Desktop. OpenVMM on WHP refuses
  VMBus (synic) with nested virtualization, and the network and disks need VMBus, so such a VM did not start.
  `nested_virt` is now opt-in; those features install but their hypervisor does not run.
- `Add-WindowsCapability OpenSSH.Server` hung for about an hour on Windows 11 26H2; it is bounded to 15 minutes,
  then Microsoft's Win32-OpenSSH MSI (signature checked) is installed. `Repair-WinGetPackageManager` spun for over
  an hour on Server 2022; the winget bootstrap is bounded to 10 minutes, then apps install from their winget-pkgs
  manifest. When winget itself fails an app (Tailscale on Windows 11 26H2: `-1978335138`), the manifest is tried.
- `vm_install_apps` fed its script to `powershell -Command -`, which runs stdin line by line and breaks multi-line
  `try`/`catch`; it now reads stdin whole. It also skipped apps already marked done by the first-boot setup.
- MCP tools run in the daemon: a new build needs a daemon restart (VMs are adopted).
- IIS: after shared configuration switches over, WAS can read a half-written app pool config (500.19); an
  `iisreset` fixes it. http.sys needs `netsh http add sslcert ccs=443` on every node for the CCS. ASP.NET compiles
  as the UNC user, so `svc-iis` needs write access to `Temporary ASP.NET Files`. NLB rules: the cluster-wide
  default rule is replaced by one per port, else the default host takes all traffic.

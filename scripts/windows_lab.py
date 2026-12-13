"""Build the rhyper Windows Server lab from scratch over MCP (see docs/WINDOWS-LAB.md).

    python scripts/windows_lab.py [stage ...]      stages: vms network ad dhcp join ca dfs iis farm w19 check (default: all)

Every stage is idempotent: re-running skips what exists. Environment:
  RHYPERD               rhyperd.exe to run as the MCP server (default: rhyperd on PATH)
  RHYPER_LAB_PASSWORD   password of rhadmin, LAB\\Administrator, DSRM and the lab users (required; never stored)
  RHYPER_LAB_ISO        Server 2022 ISO (default D:\\ISO\\WindowsServer2022_eval_en-us.iso)
  RHYPER_LAB_ISO2019    Server 2019 ISO for lab-w19 (default D:\\ISO\\WindowsServer2019_eval_en-us.iso)
  RHYPER_LAB_SWITCH     rhyper nat switch on 192.168.123.0/24 (default lab)
  RHYPER_LAB_PORT       host port forwarded to the farm's HTTP (default 8080; HTTPS on PORT+363 = 8443)
"""
import json, os, subprocess, sys, threading, time

PW = os.environ.get("RHYPER_LAB_PASSWORD") or sys.exit("set RHYPER_LAB_PASSWORD")
ISO = os.environ.get("RHYPER_LAB_ISO", r"D:\ISO\WindowsServer2022_eval_en-us.iso")
ISO19 = os.environ.get("RHYPER_LAB_ISO2019", r"D:\ISO\WindowsServer2019_eval_en-us.iso")
SWITCH = os.environ.get("RHYPER_LAB_SWITCH", "lab")
PORT = int(os.environ.get("RHYPER_LAB_PORT", "8080"))
DOMAIN, NETBIOS, NET = "lab.rhyper.test", "LAB", "192.168.123."
ADMIN = f"{NETBIOS}\\Administrator"
DNS = [NET + "100", NET + "101"]
VIP = NET + "110"
FARM = "www." + DOMAIN
# name: (last octet, iso, vnc port)
VMS = {"lab-dc1": (100, ISO, 5971), "lab-dc2": (101, ISO, 5972), "lab-fs1": (102, ISO, 5973), "lab-fs2": (103, ISO, 5974),
       "lab-web1": (104, ISO, 5975), "lab-web2": (105, ISO, 5976), "lab-ca": (106, ISO, 5977), "lab-w19": (107, ISO19, 5978)}
MEMBERS = ["lab-fs1", "lab-fs2", "lab-web1", "lab-web2", "lab-ca", "lab-w19"]
EXTRA = os.environ.get("RHYPER_LAB_EXTRA_MEMBERS", "win11-test:108").split(",")  # existing VMs to put on the lab and join


def log(m): print(time.strftime("%H:%M:%S"), m, flush=True)


class Mcp:
    """One rhyperd MCP server process (tools run in it, so one per thread)."""
    def __init__(self):
        self.p = subprocess.Popen([os.environ.get("RHYPERD", "rhyperd"), "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.n = 0
        self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "windows_lab", "version": "1"}})

    def rpc(self, method, params):
        self.n += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params}) + "\n"); self.p.stdin.flush()
        return json.loads(self.p.stdout.readline())["result"]

    def tool(self, tool, **args):
        r = self.rpc("tools/call", {"name": tool, "arguments": args})
        t = r["content"][0]["text"]
        if r.get("isError"): raise RuntimeError(f"{tool} {args.get('name', '')}: {t}")
        return t

    def ps(self, vm, cmd, timeout=600):
        r = json.loads(self.tool("vm_exec", name=vm, command=cmd, timeout_s=timeout))
        if r["exit_code"] != 0: raise RuntimeError(f"{vm}: exit {r['exit_code']}: {r['stderr'].strip()} {r['stdout'].strip()}")
        return r["stdout"].strip()

    def admin(self, vm, script, timeout=1800):
        """Run a script as LAB\\Administrator (a scheduled task with the password, so it has network credentials:
        DFS and AD changes need a domain admin, which the agent's SYSTEM account is not). Task and files are removed after."""
        import base64
        body = "$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'\ntry {\n" + script + "\n} catch { 'TASK-FAILED: ' + $_.Exception.Message + ' ' + $_.InvocationInfo.PositionMessage }"
        b = base64.b64encode(body.encode("utf-8")).decode()
        pw = PW.replace("'", "''")
        out = self.ps(vm, f"""$f = 'C:\\rhyper\\admin-task.ps1'; $o = "$f.out"; Remove-Item $o -ErrorAction SilentlyContinue
[IO.File]::WriteAllText($f, [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{b}')))
$a = New-ScheduledTaskAction -Execute powershell.exe -Argument "-NoProfile -ExecutionPolicy Bypass -Command `"& '$f' *> '$o'`""
Register-ScheduledTask -TaskName rhyper-admin -Action $a -User '{ADMIN}' -Password '{pw}' -RunLevel Highest -Force | Out-Null
Start-ScheduledTask rhyper-admin; Start-Sleep 3
$end = (Get-Date).AddSeconds({timeout})
while ((Get-ScheduledTask rhyper-admin).State -eq 'Running' -and (Get-Date) -lt $end) {{ Start-Sleep 3 }}
Unregister-ScheduledTask rhyper-admin -Confirm:$false
Get-Content $o -Raw -ErrorAction SilentlyContinue; Remove-Item $f, $o -ErrorAction SilentlyContinue""", timeout + 120)
        if "TASK-FAILED" in out: raise RuntimeError(f"{vm} (as {ADMIN}): {out}")
        return out

    def role(self, vm, role, **a):
        r = json.loads(self.tool("vm_windows_role", name=vm, role=role, **a))
        log(f"{vm} {role}: " + "; ".join(r["progress"][-4:]))
        return r


def parallel(names, fn):
    errs = []
    def run(n):
        try: fn(Mcp(), n)
        except Exception as e: errs.append(f"{n}: {e}"); log(f"FAILED {n}: {e}")
    ts = [threading.Thread(target=run, args=(n,)) for n in names]
    for t in ts: t.start()
    for t in ts: t.join()
    if errs: raise RuntimeError("; ".join(errs))


def vms():
    """Unattended installs (NAT during setup), then move each VM to the lab switch and start it."""
    def one(m, n):
        octet, iso, vnc = VMS[n]
        have = {v["vm"]["name"]: v for v in json.loads(m.tool("vm_list"))}
        if n not in have:
            log(m.tool("vm_install_windows", name=n, iso=iso, admin_user="rhadmin", admin_password=PW, computer_name=n.upper(), cpus=2, memory_mb=8192,
                       windows_updates=False, tpm=iso != ISO19, vnc_port=vnc, force=True))
        while True:
            st = json.loads(m.tool("vm_install_status", name=n, lines=1))
            if st["failed"]: raise RuntimeError(f"install failed: {st['failed']}")
            if st["done"] and not st["running"]: break
            if have.get(n, {}).get("vm", {}).get("switch") == SWITCH: break  # installed earlier
            time.sleep(60)
        v = json.loads(m.tool("vm_list"))
        v = next(x for x in v if x["vm"]["name"] == n)
        if v["vm"]["switch"] != SWITCH:
            m.tool("vm_configure", name=n, switch=SWITCH, network=False, port_forwards=[])
            log(f"{n}: on switch {SWITCH}")
        if not v["running"]: log(m.tool("vm_start", name=n, force=True))
    parallel(VMS, one)


def network():
    def one(m, n):
        octet = VMS[n][0]
        m.role(n, "network", ip=f"{NET}{octet}", prefix_length=24, gateway=NET + "1", dns=DNS, mtu=1280)
    parallel(list(VMS), one)


def ad():
    m = Mcp()
    m.role("lab-dc1", "ad_forest", domain=DOMAIN, netbios=NETBIOS, safe_mode_password=PW, password=PW)
    # forward internet names through the host's NAT gateway's resolver
    m.ps("lab-dc1", "Set-DnsServerForwarder -IPAddress 1.1.1.1,8.8.8.8")
    m.role("lab-dc2", "ad_dc", domain=DOMAIN, user=ADMIN, password=PW, safe_mode_password=PW)
    m.role("lab-dc1", "ad_objects", ous=["Lab", "Lab/Users", "Lab/Servers", "Lab/Groups"], groups=["Lab-Admins", "Lab-WebOps", "Lab-Users"],
           users=[{"name": "alice", "password": PW, "ou": "Lab/Users", "groups": ["Lab-Admins", "Lab-Users"]},
                  {"name": "bob", "password": PW, "ou": "Lab/Users", "groups": ["Lab-WebOps", "Lab-Users"]},
                  {"name": "svc-iis", "password": PW, "ou": "Lab/Users", "groups": ["Lab-WebOps"]}])
    log("repadmin: " + m.ps("lab-dc1", "repadmin /syncall /AdeP | Out-Null; repadmin /replsummary | Out-String"))


def dhcp():
    Mcp().role("lab-dc1", "dhcp", scope_start=NET + "200", scope_end=NET + "220", prefix_length=24, router=NET + "1", dns=DNS, domain=DOMAIN)


def join():
    names = MEMBERS + [e.split(":")[0] for e in EXTRA if e]
    def one(m, n):
        if n not in VMS:  # an existing VM (win11-test): onto the lab switch with its static address
            v = next(x for x in json.loads(m.tool("vm_list")) if x["vm"]["name"] == n)
            if v["vm"]["switch"] != SWITCH:
                if v["running"]: m.tool("vm_shutdown", name=n, timeout_s=300)
                m.tool("vm_configure", name=n, switch=SWITCH, network=False, port_forwards=[])
                v["running"] = False
            if not v["running"]: m.tool("vm_start", name=n, force=True); time.sleep(90)
            octet = int(next(e for e in EXTRA if e.startswith(n + ":")).split(":")[1])
            m.role(n, "network", ip=f"{NET}{octet}", prefix_length=24, gateway=NET + "1", dns=DNS, mtu=1280)
        m.role(n, "domain_join", domain=DOMAIN, user=ADMIN, password=PW, ou=f"OU=Servers,OU=Lab,DC=lab,DC=rhyper,DC=test")
    parallel(names, one)


def ca():
    m = Mcp()
    m.role("lab-ca", "ca", user=ADMIN, password=PW, ca_name="rhyper Lab Root CA")
    # web servers may enroll for the WebServer template
    m.admin("lab-ca", r"""$t = [ADSI]"LDAP://CN=WebServer,CN=Certificate Templates,CN=Public Key Services,CN=Services,CN=Configuration,DC=lab,DC=rhyper,DC=test"
$sid = (New-Object Security.Principal.NTAccount('LAB\Domain Computers')).Translate([Security.Principal.SecurityIdentifier])
$enroll = [Guid]'0e10c968-78fb-11d2-90d4-00c04f79dc55'
if (-not ($t.ObjectSecurity.Access | Where-Object { $_.IdentityReference -like '*Domain Computers' -and $_.ObjectType -eq $enroll })) {
  $t.ObjectSecurity.AddAccessRule((New-Object DirectoryServices.ActiveDirectoryAccessRule($sid, 'ExtendedRight', 'Allow', $enroll))); $t.CommitChanges() }
'ok'""")


DFS_SETUP = r"""
foreach ($d in 'C:\Shares\files','C:\Shares\iis-config','C:\Shares\iis-certs','C:\Shares\www') { New-Item -ItemType Directory -Force $d | Out-Null }
foreach ($s in 'files','iis-config','iis-certs','www') { if (-not (Get-SmbShare $s -ErrorAction SilentlyContinue)) { New-SmbShare -Name $s -Path "C:\Shares\$s" -FullAccess 'LAB\Domain Admins','LAB\Lab-WebOps','LAB\Domain Computers' | Out-Null } }
foreach ($s in 'files','iis-config','iis-certs','www') { icacls "C:\Shares\$s" /grant 'LAB\Lab-WebOps:(OI)(CI)M' 'LAB\Domain Computers:(OI)(CI)RX' /Q | Out-Null }
'ok'"""


def dfs():
    feats = ["FS-DFS-Namespace", "FS-DFS-Replication", "RSAT-DFS-Mgmt-Con"]
    parallel(["lab-fs1", "lab-fs2"], lambda m, n: (m.role(n, "features", names=feats), m.ps(n, DFS_SETUP)))
    m = Mcp()
    # domain namespace \\lab.rhyper.test\lab with a folder per share, targets on both file servers; DFS-R keeps them in sync
    m.admin("lab-fs1", r"""
New-Item -ItemType Directory -Force C:\DFSRoots\lab | Out-Null
if (-not (Get-SmbShare lab -ErrorAction SilentlyContinue)) { New-SmbShare -Name lab -Path C:\DFSRoots\lab -ReadAccess Everyone | Out-Null }
if (-not (Get-DfsnRoot -Path '\\lab.rhyper.test\lab' -ErrorAction SilentlyContinue)) { New-DfsnRoot -Path '\\lab.rhyper.test\lab' -TargetPath '\\LAB-FS1\lab' -Type DomainV2 | Out-Null }
foreach ($s in 'files','iis-config','iis-certs','www') {
  $p = "\\lab.rhyper.test\lab\$s"
  if (-not (Get-DfsnFolder -Path $p -ErrorAction SilentlyContinue)) { New-DfsnFolder -Path $p -TargetPath "\\LAB-FS1\$s" | Out-Null }
  if (-not (Get-DfsnFolderTarget -Path $p | Where-Object TargetPath -like '*LAB-FS2*')) { New-DfsnFolderTarget -Path $p -TargetPath "\\LAB-FS2\$s" | Out-Null }
  $g = "lab-$s"
  if (-not (Get-DfsReplicationGroup -GroupName $g -ErrorAction SilentlyContinue)) {
    New-DfsReplicationGroup -GroupName $g | New-DfsReplicatedFolder -FolderName $s | Out-Null
    Add-DfsrMember -GroupName $g -ComputerName LAB-FS1,LAB-FS2 | Out-Null
    Add-DfsrConnection -GroupName $g -SourceComputerName LAB-FS1 -DestinationComputerName LAB-FS2 | Out-Null
    Set-DfsrMembership -GroupName $g -FolderName $s -ContentPath "C:\Shares\$s" -ComputerName LAB-FS1 -PrimaryMember $true -Force | Out-Null
    Set-DfsrMembership -GroupName $g -FolderName $s -ContentPath "C:\Shares\$s" -ComputerName LAB-FS2 -Force | Out-Null
  }
}
Update-DfsrConfigurationFromAD -ComputerName LAB-FS1,LAB-FS2
'ok'""", 900)
    proof = f"dfs-proof-{int(time.time())}.txt"
    m.ps("lab-fs1", f"Set-Content C:\\Shares\\files\\{proof} 'written on LAB-FS1 {time.ctime()}'")
    for i in range(40):
        try:
            log("DFS-R proof: on LAB-FS2: " + m.ps("lab-fs2", f"Get-Content C:\\Shares\\files\\{proof}")); break
        except RuntimeError:
            if i == 0: m.ps("lab-fs2", "Update-DfsrConfigurationFromAD")
            time.sleep(30)
    else: raise RuntimeError("DFS-R: the file did not reach LAB-FS2 in 20 min")
    log("DFS namespace: " + m.ps("lab-web1", r"Get-ChildItem \\lab.rhyper.test\lab | ForEach-Object Name | Out-String"))


IIS_NODE = r"""
$pw = '__PW__'
New-Item -ItemType Directory -Force C:\rhyper | Out-Null
# the site's content is read as LAB\svc-iis (UNC), so ASP.NET compiles as that user
foreach ($d in "$env:windir\Microsoft.NET\Framework64\v4.0.30319\Temporary ASP.NET Files", "$env:windir\Temp") { icacls $d /grant 'LAB\svc-iis:(OI)(CI)M' /Q | Out-Null }
# Centralized Certificate Store and shared configuration, both on the DFS namespace
$ccs = Get-ItemProperty HKLM:\SOFTWARE\Microsoft\IIS\CentralCertProvider -ErrorAction SilentlyContinue
if (-not $ccs.Enabled) { Enable-WebCentralCertProvider -CertStoreLocation '\\lab.rhyper.test\lab\iis-certs' -UserName 'LAB\svc-iis' -Password $pw -PrivateKeyPassword $pw; 'ccs enabled' }
"""

IIS_FIRST = r"""
$pw = '__PW__'
Import-Module WebAdministration
if (-not (Test-Path '\\lab.rhyper.test\lab\www\index.html')) { Set-Content '\\lab.rhyper.test\lab\www\index.html' '<h1>rhyper lab farm</h1><p>served by <!--#echo var="SERVER_NAME"--></p>' }
Set-Content '\\lab.rhyper.test\lab\www\node.aspx' '<%@ Page Language="C#" %><%= Environment.MachineName %>'
if (-not (Get-Website farm)) { New-Website -Name farm -PhysicalPath '\\lab.rhyper.test\lab\www' -Port 80 -HostHeader '' -Force | Out-Null; Stop-Website 'Default Web Site'; Set-ItemProperty 'IIS:\Sites\Default Web Site' serverAutoStart False }
Set-WebConfigurationProperty -PSPath IIS:\ -Filter "system.applicationHost/sites/site[@name='farm']/application[@path='/']/virtualDirectory[@path='/']" -Name userName -Value 'LAB\svc-iis'
Set-WebConfigurationProperty -PSPath IIS:\ -Filter "system.applicationHost/sites/site[@name='farm']/application[@path='/']/virtualDirectory[@path='/']" -Name password -Value $pw
if (-not (Get-WebBinding -Name farm -Protocol https)) { New-WebBinding -Name farm -Protocol https -Port 443 -HostHeader '__FARM__' -SslFlags 3 }
if (-not (Test-Path '\\lab.rhyper.test\lab\iis-config\applicationHost.config')) {
  Export-IISConfiguration -PhysicalPath '\\lab.rhyper.test\lab\iis-config' -KeyEncryptionPassword (ConvertTo-SecureString $pw -AsPlainText -Force) -Force -UserName 'LAB\svc-iis' -Password (ConvertTo-SecureString $pw -AsPlainText -Force) }
'exported'
"""

IIS_SHARED = r"""
$pw = '__PW__'
$s = Get-IISSharedConfig | Out-String
if ($s -notmatch 'Enabled\s*=\s*True') {
  Enable-IISSharedConfig -PhysicalPath '\\lab.rhyper.test\lab\iis-config' -KeyEncryptionPassword (ConvertTo-SecureString $pw -AsPlainText -Force) -UserName 'LAB\svc-iis' -Password (ConvertTo-SecureString $pw -AsPlainText -Force) -Force -DontCopyRemoteKeys:$false
  iisreset /restart | Out-Null }
Get-IISSharedConfig | Out-String
"""

CERT = r"""
$pw = '__PW__'
$f = '\\lab.rhyper.test\lab\iis-certs\__FARM__.pfx'
if (-not (Test-Path $f)) {
  # certreq, not Get-Certificate: the WebServer template marks keys non-exportable, and the CCS needs a PFX
  $d = "$env:TEMP\farm-cert"; New-Item -ItemType Directory -Force $d | Out-Null
  Set-Content "$d\req.inf" "[NewRequest]`r`nSubject=`"CN=__FARM__`"`r`nExportable=TRUE`r`nKeyLength=2048`r`nMachineKeySet=TRUE`r`n[Extensions]`r`n2.5.29.17=`"{text}dns=__FARM__&dns=farm.lab.rhyper.test`"`r`n[RequestAttributes]`r`nCertificateTemplate=WebServer"
  Remove-Item "$d\req.req","$d\req.cer","$d\req.rsp" -ErrorAction SilentlyContinue
  certreq -q -f -new "$d\req.inf" "$d\req.req" | Out-Null
  certreq -q -f -submit -config 'LAB-CA.lab.rhyper.test\rhyper Lab Root CA' "$d\req.req" "$d\req.cer" | Out-Null
  if (-not (Test-Path "$d\req.cer")) { throw 'the CA issued no certificate' }
  certreq -q -accept "$d\req.cer" | Out-Null
  $r = @{ Certificate = (Get-ChildItem Cert:\LocalMachine\My | Where-Object { $_.Subject -eq 'CN=__FARM__' -and $_.HasPrivateKey -and $_.PrivateKey.CspKeyContainerInfo.Exportable -ne $false } | Sort-Object NotBefore | Select-Object -Last 1) }
  Export-PfxCertificate -Cert $r.Certificate -FilePath $f -Password (ConvertTo-SecureString $pw -AsPlainText -Force) | Out-Null }
$c = Get-PfxData -FilePath $f -Password (ConvertTo-SecureString $pw -AsPlainText -Force)
"$($c.EndEntityCertificates[0].Subject) issued by $($c.EndEntityCertificates[0].Issuer)"
"""


def iis():
    w = ["lab-web1", "lab-web2"]
    feats = ["Web-Server", "Web-Asp-Net45", "Web-Mgmt-Console", "Web-Scripting-Tools", "Web-CertProvider", "Web-Mgmt-Service"]
    sub = lambda s: s.replace("__PW__", PW.replace("'", "''")).replace("__FARM__", FARM)
    parallel(w, lambda m, n: m.role(n, "features", names=feats))
    m = Mcp()
    log("certificate: " + m.admin("lab-web1", sub(CERT), 900))
    for n in w: log(f"{n}: " + m.admin(n, sub(IIS_NODE)))
    log("lab-web1: " + m.admin("lab-web1", sub(IIS_FIRST)))
    for n in w: log(f"{n} shared config: " + m.admin(n, sub(IIS_SHARED)))


NLB = r"""
Import-Module NetworkLoadBalancingClusters
$nic = (Get-NetIPAddress -IPAddress '__IP__').InterfaceAlias
if (-not (Get-NlbCluster -ErrorAction SilentlyContinue)) {
  if ('__FIRST__' -eq '1') { New-NlbCluster -InterfaceName $nic -ClusterPrimaryIP '__VIP__' -SubnetMask 255.255.255.0 -ClusterName farm -OperationMode Multicast -Force | Out-Null
    Get-NlbClusterPortRule | Remove-NlbClusterPortRule -Force; Add-NlbClusterPortRule -StartPort 80 -EndPort 80 -Protocol Tcp -Affinity None | Out-Null; Add-NlbClusterPortRule -StartPort 443 -EndPort 443 -Protocol Tcp -Affinity Single | Out-Null }
}
Get-NlbClusterNode | Out-String
"""

def farm():
    """Load balancer for web1/web2: NLB (multicast) if the VIP answers, else ARR on lab-ca. Host port forward to it with netsh portproxy."""
    m = Mcp()
    lb = os.environ.get("RHYPER_LAB_LB", "nlb")
    target = VIP
    if lb == "nlb":
        parallel(["lab-web1", "lab-web2"], lambda m, n: m.role(n, "features", names=["NLB", "RSAT-NLB"]))
        m.admin("lab-web1", NLB.replace("__IP__", NET + "104").replace("__VIP__", VIP).replace("__FIRST__", "1"), 600)
        m.admin("lab-web1", f"if (-not (Get-NlbClusterNode | Where-Object Name -eq 'LAB-WEB2')) {{ Get-NlbCluster | Add-NlbClusterNode -NewNodeName LAB-WEB2.{DOMAIN} -NewNodeInterface (Invoke-Command LAB-WEB2 {{ (Get-NetIPAddress -IPAddress '{NET}105').InterfaceAlias }}) | Out-Null }}; Get-NlbClusterNode | Out-String", 600)
    else:
        target = NET + "106"
        m.role("lab-ca", "features", names=["Web-Server", "Web-Mgmt-Console"])
        m.admin("lab-ca", ARR_SETUP, 900)
    m.ps("lab-dc1", f"Add-DnsServerResourceRecordA -ZoneName {DOMAIN} -Name www -IPv4Address {target} -ErrorAction SilentlyContinue; Add-DnsServerResourceRecordA -ZoneName {DOMAIN} -Name farm -IPv4Address {target} -ErrorAction SilentlyContinue; 'ok'")
    # the host reaches the lab switch at .1: a host port forward (portproxy) to the load balancer
    for hp, gp in ((PORT, 80), (PORT + 363, 443)):
        subprocess.run(["netsh", "interface", "portproxy", "add", "v4tov4", f"listenport={hp}", "listenaddress=127.0.0.1", f"connectport={gp}", f"connectaddress={target}"], check=True)
    log(f"host 127.0.0.1:{PORT} -> {target}:80, 127.0.0.1:{PORT + 363} -> {target}:443")


ARR_SETUP = r"""
$ProgressPreference = 'SilentlyContinue'
if (-not (Test-Path "$env:ProgramFiles\IIS\Application Request Routing")) {
  foreach ($u in 'https://download.microsoft.com/download/1/2/8/128E2E22-C1B9-44A4-BE2A-5859ED1D4592/rewrite_amd64_en-US.msi','https://download.microsoft.com/download/E/9/8/E9849D6A-020E-47E4-9FD0-A023E99B54EB/requestRouter_amd64.msi') {
    $f = "$env:TEMP\$(Split-Path $u -Leaf)"; Invoke-WebRequest $u -OutFile $f -UseBasicParsing
    $p = Start-Process msiexec.exe "/i `"$f`" /qn /norestart" -Wait -PassThru; if ($p.ExitCode -notin 0,3010) { throw "$f exited $($p.ExitCode)" } } }
Import-Module WebAdministration
$farm = "webFarms/webFarm[@name='lab']"
if (-not (Get-WebConfiguration -PSPath IIS:\ -Filter $farm)) {
  Add-WebConfiguration -PSPath IIS:\ -Filter webFarms -Value @{ name = 'lab' }
  foreach ($a in '192.168.123.104','192.168.123.105') { Add-WebConfiguration -PSPath IIS:\ -Filter $farm -Value @{ address = $a } }
  Set-WebConfigurationProperty -PSPath IIS:\ -Filter "$farm/applicationRequestRouting/loadBalancing" -Name algorithm -Value WeightedRoundRobin }
Set-WebConfigurationProperty -PSPath IIS:\ -Filter system.webServer/proxy -Name enabled -Value True
Set-WebConfigurationProperty -PSPath IIS:\ -Filter system.webServer/proxy -Name preserveHostHeader -Value True
$r = "system.webServer/rewrite/globalRules/rule[@name='ARR_lab']"
if (-not (Get-WebConfiguration -PSPath IIS:\ -Filter $r)) {
  Add-WebConfiguration -PSPath IIS:\ -Filter system.webServer/rewrite/globalRules -Value @{ name = 'ARR_lab'; patternSyntax = 'Wildcard'; stopProcessing = 'True' }
  Set-WebConfigurationProperty -PSPath IIS:\ -Filter "$r/match" -Name url -Value '*'
  Set-WebConfigurationProperty -PSPath IIS:\ -Filter "$r/action" -Name type -Value Rewrite
  Set-WebConfigurationProperty -PSPath IIS:\ -Filter "$r/action" -Name url -Value 'http://lab/{R:0}' }
'arr ok'
"""


def w19():
    """Server 2019: domain join (done in join) and IIS."""
    m = Mcp()
    m.role("lab-w19", "features", names=["Web-Server"])
    log("lab-w19 IIS: " + m.ps("lab-w19", "(Invoke-WebRequest http://localhost -UseBasicParsing).StatusCode; (Get-CimInstance Win32_ComputerSystem).Domain; (Get-CimInstance Win32_OperatingSystem).Caption"))


def check():
    m = Mcp()
    log("replication: " + m.ps("lab-dc1", "repadmin /replsummary | Out-String"))
    log("domain members: " + m.ps("lab-dc1", "Get-ADComputer -Filter * | ForEach-Object Name | Sort-Object | Out-String"))
    log("DHCP authorized: " + m.ps("lab-dc1", "Get-DhcpServerInDC | Out-String; Get-DhcpServerv4Lease -ScopeId 192.168.123.0 | Out-String"))
    for n in ("lab-web1", "lab-web2"): log(f"{n}: " + m.ps(n, "(Invoke-WebRequest http://localhost/node.aspx -UseBasicParsing).Content"))
    for u in (f"http://127.0.0.1:{PORT}/node.aspx", f"https://127.0.0.1:{PORT + 363}/node.aspx"):
        r = subprocess.run(["curl.exe", "-sk", "--resolve", f"{FARM}:{PORT + 363}:127.0.0.1", u.replace("127.0.0.1", FARM) if "https" in u else u, "-w", " %{http_code}"], capture_output=True, text=True)
        log(f"host curl {u}: {r.stdout.strip()}")


STAGES = {"vms": vms, "network": network, "ad": ad, "dhcp": dhcp, "join": join, "ca": ca, "dfs": dfs, "iis": iis, "farm": farm, "w19": w19, "check": check}

if __name__ == "__main__":
    for s in sys.argv[1:] or list(STAGES):
        log(f"== {s}"); STAGES[s]()

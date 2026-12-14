# Installs the rhyper guest agent as the "rhyper Guest Agent" service (automatic start, LocalSystem).
# Run elevated from the folder holding rhyper-agent.exe and agent.pub (the rhyper agent media or an SSH copy).
$ErrorActionPreference = 'Stop'
$bin = Join-Path $env:ProgramFiles 'rhyper'
$data = Join-Path $env:ProgramData 'rhyper'
New-Item -ItemType Directory -Force $bin, $data | Out-Null
# whoever can replace agent.pub can run commands as SYSTEM: SYSTEM and Administrators only, owned by Administrators
# the folder's DACL is replaced in one step (no other grant survives), then its contents inherit from it
$acl = New-Object System.Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true, $false)
foreach ($sid in 'S-1-5-18', 'S-1-5-32-544') {
  $acl.AddAccessRule((New-Object System.Security.AccessControl.FileSystemAccessRule((New-Object System.Security.Principal.SecurityIdentifier $sid), 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')))
}
$acl.SetOwner((New-Object System.Security.Principal.SecurityIdentifier 'S-1-5-32-544'))
Set-Acl $data $acl
Get-ChildItem $data -Force | ForEach-Object { icacls $_.FullName /setowner '*S-1-5-32-544' /T /C | Out-Null; icacls $_.FullName /reset /T /C | Out-Null }
$svc = Get-Service rhyper-agent -ErrorAction SilentlyContinue
$exe = Join-Path $bin 'rhyper-agent.exe'
# a running exe can be renamed but not overwritten: put the new one in place first, so a refused stop cannot leave the guest without an agent
if (Test-Path $exe) { Remove-Item "$exe.old" -Force -ErrorAction SilentlyContinue; Move-Item $exe "$exe.old" -Force }
Copy-Item (Join-Path $PSScriptRoot 'rhyper-agent.exe') $bin -Force
if ($svc) {
    try { Stop-Service rhyper-agent -Force -ErrorAction Stop }
    catch {
        # the service refused the stop control (seen on Server 2022 during an update): end its process instead
        $id = (Get-CimInstance Win32_Service -Filter "Name='rhyper-agent'").ProcessId
        if ($id) { Stop-Process -Id $id -Force }
        # its failure action may already have restarted it with the new exe: then Start-Service below has nothing to do
        try { (Get-Service rhyper-agent).WaitForStatus('Stopped', [TimeSpan]::FromSeconds(30)) } catch { }
    }
}
Copy-Item (Join-Path $PSScriptRoot 'agent.pub') $data -Force
if (-not $svc) {
    New-Service -Name rhyper-agent -DisplayName 'rhyper Guest Agent' -Description 'Runs commands signed by the rhyper host (vm_exec).' `
        -BinaryPathName ('"{0}" service' -f (Join-Path $bin 'rhyper-agent.exe')) -StartupType Automatic | Out-Null
}
sc.exe failure rhyper-agent reset= 86400 actions= restart/5000/restart/5000/restart/5000 | Out-Null
Start-Service rhyper-agent
Remove-Item "$exe.old" -Force -ErrorAction SilentlyContinue
Write-Output 'rhyper Guest Agent installed and running'

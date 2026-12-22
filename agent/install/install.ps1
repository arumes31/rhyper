# Installs the rhyper guest agent as the "rhyper Guest Agent" service (automatic start, LocalSystem).
# Run elevated from the folder holding rhyper-agent.exe and agent.pub (the rhyper agent media or an SSH copy).
$ErrorActionPreference = 'Stop'
$bin = Join-Path $env:ProgramFiles 'rhyper'
$data = Join-Path $env:ProgramData 'rhyper'
if ((Test-Path $data) -and ((Get-Item $data -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "$data is a reparse point" }
New-Item -ItemType Directory -Force $bin, $data | Out-Null
if ((Get-Item $data -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "$data is a reparse point" }
# whoever can replace agent.pub can run commands as SYSTEM: SYSTEM and Administrators only, owned by Administrators
# the folder's DACL is replaced in one step (no other grant survives), then its contents inherit from it
$acl = New-Object System.Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true, $false)
foreach ($sid in 'S-1-5-18', 'S-1-5-32-544') {
  $acl.AddAccessRule((New-Object System.Security.AccessControl.FileSystemAccessRule((New-Object System.Security.Principal.SecurityIdentifier $sid), 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')))
}
$acl.SetOwner((New-Object System.Security.Principal.SecurityIdentifier 'S-1-5-32-544'))
Set-Acl $data $acl
Get-ChildItem $data -Force | ForEach-Object {
  icacls $_.FullName /setowner '*S-1-5-32-544' /T /C | Out-Null
  if ($LASTEXITCODE -ne 0) { throw "icacls /setowner failed on $($_.FullName) ($LASTEXITCODE)" }
  icacls $_.FullName /reset /T /C | Out-Null
  if ($LASTEXITCODE -ne 0) { throw "icacls /reset failed on $($_.FullName) ($LASTEXITCODE)" }
}
$svc = Get-Service rhyper-agent -ErrorAction SilentlyContinue
$oldPid = if ($svc) { (Get-CimInstance Win32_Service -Filter "Name='rhyper-agent'").ProcessId } else { 0 }
$exe = Join-Path $bin 'rhyper-agent.exe'
$old = "$exe.old.$PID"
# a running exe can be renamed but not overwritten: put the new one and the key in place first, so a refused stop
# (or the restart that follows ending the process) cannot leave the guest without an agent or with the old key
Copy-Item (Join-Path $PSScriptRoot 'rhyper-agent.exe') "$exe.new" -Force
Copy-Item (Join-Path $PSScriptRoot 'agent.pub') (Join-Path $data 'agent.pub.new') -Force
Move-Item (Join-Path $data 'agent.pub.new') (Join-Path $data 'agent.pub') -Force
if (Test-Path $exe) { Move-Item $exe $old -Force }
Move-Item "$exe.new" $exe -Force
if ($svc) {
    try { Stop-Service rhyper-agent -Force -ErrorAction Stop }
    catch {
        # the service refused the stop control (seen on Server 2022 during an update): end its process instead
        $id = (Get-CimInstance Win32_Service -Filter "Name='rhyper-agent'").ProcessId
        if ($id) { Stop-Process -Id $id -Force -ErrorAction SilentlyContinue } # it may have exited on its own meanwhile
        # its failure action may already have restarted it with the new exe: then Start-Service below has nothing to do
        try { (Get-Service rhyper-agent).WaitForStatus('Stopped', [TimeSpan]::FromSeconds(30)) } catch { }
    }
}
if (-not $svc) {
    New-Service -Name rhyper-agent -DisplayName 'rhyper Guest Agent' -Description 'Runs commands signed by the rhyper host (vm_exec).' `
        -BinaryPathName ('"{0}" service' -f (Join-Path $bin 'rhyper-agent.exe')) -StartupType Automatic | Out-Null
}
sc.exe failure rhyper-agent reset= 86400 actions= restart/5000/restart/5000/restart/5000 | Out-Null
# the failure action may be starting it at the same moment: only a service that still does not run is an error
try { Start-Service rhyper-agent } catch { (Get-Service rhyper-agent).WaitForStatus('Running', [TimeSpan]::FromSeconds(30)) }
$newSvc = Get-CimInstance Win32_Service -Filter "Name='rhyper-agent'"
if ($newSvc.State -ne 'Running' -or ($oldPid -and $newSvc.ProcessId -eq $oldPid)) { throw "rhyper-agent did not restart (state=$($newSvc.State), pid=$($newSvc.ProcessId))" }
Remove-Item $old -Force -ErrorAction SilentlyContinue
Get-ChildItem $bin -Filter 'rhyper-agent.exe.old*' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
Write-Output 'rhyper Guest Agent installed and running'

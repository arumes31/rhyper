<#
Registers and starts the Windows service "rhyper" (rhyperd as LocalSystem, delayed automatic start), or removes it.
The installer runs this elevated, as the installing user, after copying the files (ui/src-tauri/windows/hooks.nsh).

  - Runtime folder: %ProgramData%\rhyper\runtime, ACL'd to SYSTEM, Administrators and the installing user (read:
    the daemon's endpoint file). The user's %LOCALAPPDATA%\rhyper (host settings, host key, nodes, TLS identity)
    is copied in once and re-sealed machine-wide; the service then re-seals its own secrets for LocalSystem on first
    read (only the client token in daemon.json stays machine-scope).
  - Store: the installing user's RHYPER_HOME (and RHYPER_QEMU_IMG, RHYPER_LISTEN) go into the service's environment.
  - The service is not started while another rhyperd.exe (a dev daemon) runs: two daemons must not share a store.
#>
param([Parameter(Mandatory)][string]$InstallDir, [switch]$Uninstall)
$ErrorActionPreference = 'Stop'
$svc = 'rhyper'
function Assert-NotReparse([string]$path) {
  if ((Test-Path $path) -and ((Get-Item $path -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "$path is a reparse point" }
}
function Wait-ServiceStopped([string]$name, [int]$secs = 15) {
  $s = Get-Service $name -ErrorAction SilentlyContinue
  if ($s -and $s.Status -ne 'Stopped') { try { $s.WaitForStatus('Stopped', [TimeSpan]::FromSeconds($secs)) } catch { } }
}
if ($Uninstall) {
  # VMs keep running; nothing under RHYPER_HOME or the runtime folder is removed
  if (Get-Service $svc -ErrorAction SilentlyContinue) {
    Stop-Service $svc -Force -ErrorAction SilentlyContinue
    Wait-ServiceStopped $svc 15
    sc.exe delete $svc | Out-Null
  }
  return
}
$pdRoot = Join-Path $env:ProgramData 'rhyper'
$rt = Join-Path $pdRoot 'runtime'
foreach ($d in $pdRoot, $rt) { Assert-NotReparse $d; New-Item -ItemType Directory -Force $d | Out-Null; Assert-NotReparse $d }
$user = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
icacls $pdRoot /setowner '*S-1-5-32-544' /C | Out-Null
if ($LASTEXITCODE) { throw "icacls /setowner $pdRoot failed" }
icacls $pdRoot /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' "*${user}:(OI)(CI)RX" | Out-Null
if ($LASTEXITCODE) { throw "icacls $pdRoot failed" }
icacls $rt /setowner '*S-1-5-32-544' /T /C | Out-Null
if ($LASTEXITCODE) { throw "icacls /setowner $rt failed" }
icacls $rt /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' "*${user}:(OI)(CI)RX" | Out-Null
if ($LASTEXITCODE) { throw "icacls $rt failed" }
Get-ChildItem -LiteralPath $rt -Force | ForEach-Object {
  icacls $_.FullName /reset /T /C | Out-Null
  if ($LASTEXITCODE) { throw "icacls /reset $($_.FullName) failed" }
}
# the default store (no RHYPER_HOME): ProgramData inherits "Users: read/create" otherwise, which would let any
# local user read VM disks and keys. SYSTEM and Administrators full, the installing user modify.
$defaultVms = Join-Path $pdRoot 'vms'
if (-not [Environment]::GetEnvironmentVariable('RHYPER_HOME', 'User') -and -not [Environment]::GetEnvironmentVariable('RHYPER_HOME', 'Machine')) {
  Assert-NotReparse $defaultVms
  New-Item -ItemType Directory -Force $defaultVms | Out-Null
  Assert-NotReparse $defaultVms
  icacls $defaultVms /setowner '*S-1-5-32-544' /C | Out-Null
  if ($LASTEXITCODE) { throw "icacls /setowner $defaultVms failed" }
  icacls $defaultVms /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' "*${user}:(OI)(CI)M" | Out-Null
  if ($LASTEXITCODE) { throw "icacls $defaultVms failed" }
}
$old = Join-Path $env:LOCALAPPDATA 'rhyper'
if (Test-Path $old) { & "$InstallDir\rhyperd.exe" migrate-runtime $old $rt; if ($LASTEXITCODE) { throw 'migrate-runtime failed' } }
# VM agent keys a user-mode daemon sealed for this user: re-seal them machine-wide so the service can sign for those VMs
$stores = @([Environment]::GetEnvironmentVariable('RHYPER_HOME', 'User'), [Environment]::GetEnvironmentVariable('RHYPER_HOME', 'Machine'), $defaultVms)
$hs = Join-Path $rt 'host_settings.json'
if (Test-Path $hs) { $stores += (Get-Content $hs -Raw | ConvertFrom-Json).vm_dir }
$stores = @($stores | Where-Object { $_ -and (Test-Path $_) } | Select-Object -Unique)
if ($stores) { & "$InstallDir\rhyperd.exe" migrate-store @stores; if ($LASTEXITCODE) { throw 'migrate-store failed' } }

$bin = "`"$InstallDir\rhyperd.exe`" service"
# not sc.exe binPath=: Windows PowerShell mangles the embedded quotes
$svcKey = "HKLM:\SYSTEM\CurrentControlSet\Services\$svc"
if (Get-Service $svc -ErrorAction SilentlyContinue) { Set-ItemProperty $svcKey -Name ImagePath -Value $bin }
else { New-Service -Name $svc -BinaryPathName $bin -DisplayName 'rhyper VM daemon' -StartupType Automatic | Out-Null }
sc.exe config $svc start= delayed-auto | Out-Null
if ($LASTEXITCODE) { throw "sc.exe config $svc failed ($LASTEXITCODE)" }
sc.exe description $svc 'Runs rhyper VMs (OpenVMM) and the rhyper daemon; starts auto-start VMs at boot.' | Out-Null
sc.exe failure $svc reset= 86400 actions= restart/5000/restart/5000// | Out-Null
$existing = @((Get-ItemProperty $svcKey -Name Environment -ErrorAction SilentlyContinue).Environment | Where-Object { $_ })
$envMap = [ordered]@{}
foreach ($e in $existing) { $k, $v = $e -split '=', 2; if ($k) { $envMap[$k] = $v } }
$envMap['RHYPER_RUNTIME'] = $rt
foreach ($n in 'RHYPER_HOME', 'RHYPER_QEMU_IMG', 'RHYPER_LISTEN') {
  $v = [Environment]::GetEnvironmentVariable($n, 'User'); if (-not $v) { $v = [Environment]::GetEnvironmentVariable($n, 'Machine') }
  if ($v) { $envMap[$n] = $v }
}
$envs = @($envMap.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" })
Set-ItemProperty $svcKey -Name Environment -Type MultiString -Value $envs

# only a daemon on the service's own store blocks it (it holds the store's .rhyperd.lock unshared); dev and test
# daemons on other stores do not
Wait-ServiceStopped $svc 15
$store = if ($envMap.Contains('RHYPER_HOME')) { $envMap['RHYPER_HOME'] } else { $defaultVms }
$lock = Join-Path $store '.rhyperd.lock'
if (Test-Path $lock) {
  try { [IO.File]::Open($lock, 'Open', 'ReadWrite', 'None').Dispose() }
  catch {
    $hr = if ($_.Exception.InnerException) { $_.Exception.InnerException.HResult } else { $_.Exception.HResult }
    if ($hr -eq -2147024864) { Write-Warning "service registered, not started: another rhyperd serves $store; stop it, then Start-Service $svc"; return }
    throw
  }
}
Start-Service $svc

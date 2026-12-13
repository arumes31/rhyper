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
if ($Uninstall) {
  # VMs keep running; nothing under RHYPER_HOME or the runtime folder is removed
  if (Get-Service $svc -ErrorAction SilentlyContinue) { sc.exe stop $svc | Out-Null; sc.exe delete $svc | Out-Null }
  return
}
$rt = Join-Path $env:ProgramData 'rhyper\runtime'
New-Item -ItemType Directory -Force $rt | Out-Null
$user = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
icacls $rt /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' "*${user}:(OI)(CI)RX" | Out-Null
if ($LASTEXITCODE) { throw "icacls $rt failed" }
# the default store (no RHYPER_HOME): ProgramData inherits "Users: read/create" otherwise, which would let any
# local user read VM disks and keys. SYSTEM and Administrators full, the installing user modify.
if (-not [Environment]::GetEnvironmentVariable('RHYPER_HOME', 'User') -and -not [Environment]::GetEnvironmentVariable('RHYPER_HOME', 'Machine')) {
  $vms = Join-Path $env:ProgramData 'rhyper\vms'
  New-Item -ItemType Directory -Force $vms | Out-Null
  icacls $vms /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' "*${user}:(OI)(CI)M" | Out-Null
  if ($LASTEXITCODE) { throw "icacls $vms failed" }
}
$old = Join-Path $env:LOCALAPPDATA 'rhyper'
if (Test-Path $old) { & "$InstallDir\rhyperd.exe" migrate-runtime $old $rt; if ($LASTEXITCODE) { throw 'migrate-runtime failed' } }
# VM agent keys a user-mode daemon sealed for this user: re-seal them machine-wide so the service can sign for those VMs
$stores = @([Environment]::GetEnvironmentVariable('RHYPER_HOME', 'User'), [Environment]::GetEnvironmentVariable('RHYPER_HOME', 'Machine'))
$hs = Join-Path $rt 'host_settings.json'
if (Test-Path $hs) { $stores += (Get-Content $hs -Raw | ConvertFrom-Json).vm_dir }
$stores = @($stores | Where-Object { $_ -and (Test-Path $_) } | Select-Object -Unique)
if ($stores) { & "$InstallDir\rhyperd.exe" migrate-store @stores; if ($LASTEXITCODE) { throw 'migrate-store failed' } }

$bin = "`"$InstallDir\rhyperd.exe`" service"
# not sc.exe binPath=: Windows PowerShell mangles the embedded quotes
if (Get-Service $svc -ErrorAction SilentlyContinue) { Set-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\$svc" -Name ImagePath -Value $bin }
else { New-Service -Name $svc -BinaryPathName $bin -DisplayName 'rhyper VM daemon' -StartupType Automatic | Out-Null }
sc.exe config $svc start= delayed-auto | Out-Null
if ($LASTEXITCODE) { throw "sc.exe config $svc failed ($LASTEXITCODE)" }
sc.exe description $svc 'Runs rhyper VMs (OpenVMM) and the rhyper daemon; starts auto-start VMs at boot.' | Out-Null
sc.exe failure $svc reset= 86400 actions= restart/5000/restart/5000// | Out-Null
$envs = @("RHYPER_RUNTIME=$rt")
foreach ($n in 'RHYPER_HOME', 'RHYPER_QEMU_IMG', 'RHYPER_LISTEN') {
  $v = [Environment]::GetEnvironmentVariable($n, 'User'); if (-not $v) { $v = [Environment]::GetEnvironmentVariable($n, 'Machine') }
  if ($v) { $envs += "$n=$v" }
}
Set-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\$svc" -Name Environment -Type MultiString -Value $envs

# only a daemon on the service's own store blocks it (it holds the store's .rhyperd.lock unshared); dev and test
# daemons on other stores do not
$store = ($envs | Where-Object { $_ -like 'RHYPER_HOME=*' } | Select-Object -First 1) -replace '^RHYPER_HOME=', ''
if (-not $store) { $store = Join-Path $env:ProgramData 'rhyper\vms' }
$lock = Join-Path $store '.rhyperd.lock'
if (Test-Path $lock) {
  try { [IO.File]::Open($lock, 'Open', 'ReadWrite', 'None').Dispose() }
  catch { Write-Warning "service registered, not started: another rhyperd serves $store; stop it, then Start-Service $svc"; return }
}
Start-Service $svc

#Requires -RunAsAdministrator
<#
Builds the rhyper release installer and installs it silently over any existing install.
Run it after building a new version:  scripts\install.ps1   (from an elevated PowerShell)

Installs per machine into C:\Program Files\rhyper (the LocalSystem service must not run an exe from a
user-writable folder), with a Start menu entry and an Apps & features entry. The "rhyper" service runs rhyperd
from boot. An upgrade stops only the installed app and the service: VMs keep running and the new daemon adopts
them. The store (RHYPER_HOME, e.g. D:\rhyper) and settings are never touched, also not by the uninstaller.

  -OpenVmm       openvmm checkout (default D:\BUILD\openvmm): the UEFI firmware from its .packages, and the base
                 of the patched tree
  -NestedOpenVmm openvmm tree with scripts\openvmm-nested.patch applied (default D:\BUILD\openvmm-nested), built and
                 shipped as openvmm.exe: nested_virt VMs need it (no VMBus, VGA, virtio input), memory hot-add the
                 OpenVMM commit it is made for. Made as a git worktree of that commit of -OpenVmm (fetch it there
                 first), and moved to it when it is on another; -OpenVmm itself is never changed
  -DebugOpenVmm  build and ship the patched tree's debug build instead of its release build
#>
param([string]$OpenVmm = 'D:\BUILD\openvmm', [string]$NestedOpenVmm = 'D:\BUILD\openvmm-nested', [string]$Agent = '', [switch]$DebugOpenVmm)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot
$target = Join-Path $repo 'target-int'   # separate target dir: a running dev build locks target\debug
$installDir = Join-Path $env:ProgramFiles 'rhyper'
$OpenVmm = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OpenVmm)
$NestedOpenVmm = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($NestedOpenVmm)
if ($Agent) { $Agent = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Agent) }
$origLoc = Get-Location
$origTargetDir = $env:CARGO_TARGET_DIR
Set-Location $repo   # rust-toolchain.toml applies by working directory
try {

# native tools (cargo, git) write progress to stderr: under 'Stop' with redirected output Windows PowerShell 5.1 turns it into a terminating error; a command that never ran (not found) leaves LASTEXITCODE at -1
function Invoke-Step([string]$what, [scriptblock]$cmd) { Write-Host "== $what"; $ErrorActionPreference = 'Continue'; $global:LASTEXITCODE = -1; & $cmd; if ($LASTEXITCODE) { throw "$what failed ($LASTEXITCODE)" } }

# not Get-FileHash: an elevated Windows PowerShell started from pwsh 7 inherits its PSModulePath and loads pwsh 7's Utility module, which lacks it
function Get-Sha256([string]$path) { $s = [IO.File]::OpenRead($path); $sha = [Security.Cryptography.SHA256]::Create(); try { [BitConverter]::ToString($sha.ComputeHash($s)) } finally { $sha.Dispose(); $s.Dispose() } }

# the top folder of its own git work tree. In a plain folder inside another repository git apply skips every path and
# still exits 0 (the patch would count as applied), and cargo builds the enclosing tree
function Test-WorkTreeRoot([string]$dir) { $ErrorActionPreference = 'Continue'; ((git -C $dir rev-parse --is-inside-work-tree --show-prefix 2>$null) -join '') -eq 'true' }

# 0. the patched openvmm tree: a worktree of -OpenVmm with the nested patch, never -OpenVmm itself
$patch = Join-Path $repo 'scripts\openvmm-nested.patch'
# the OpenVMM commit the patch is made for (virtio-mem hot-add came after the older pin)
$pin = '79a7c94daae0ca6f7ffee8e7b427b63ab82c4dd1'
if (-not (Test-Path $NestedOpenVmm)) {
  Invoke-Step 'openvmm-nested worktree' { git -C $OpenVmm worktree add --detach $NestedOpenVmm $pin }
}
if (-not (Test-WorkTreeRoot $NestedOpenVmm)) { throw "$NestedOpenVmm is not the top folder of a git work tree: remove it (it is made again), or give another -NestedOpenVmm" }
$ErrorActionPreference = 'Continue'
$head = (git -C $NestedOpenVmm rev-parse HEAD 2>$null)
$ErrorActionPreference = 'Stop'
if ($head -ne $pin) {
  # an older patched tree: its changes (the old patch, and anything else) go to a stash, not away (-u, not -a: the
  # ignored .packages junction and target stay), then it moves to the pin
  Invoke-Step "openvmm-nested to $($pin.Substring(0, 7))" { git -C $NestedOpenVmm stash push --include-untracked --quiet -m "rhyper install.ps1: before moving to $pin"; if (-not $LASTEXITCODE) { git -C $NestedOpenVmm checkout --detach --quiet $pin } }
}
# an expected failure (patch not applied yet): Windows PowerShell 5.1 would stop on its stderr under 'Stop'
$ErrorActionPreference = 'Continue'
git -C $NestedOpenVmm apply --reverse --check $patch 2>$null
$notApplied = $LASTEXITCODE
$ErrorActionPreference = 'Stop'
if ($notApplied) {
  # it does not apply over an earlier version of the patch on this commit: that goes to a stash (not away), then the
  # current patch. Changes it does not collide with stay
  $ErrorActionPreference = 'Continue'
  git -C $NestedOpenVmm apply --check $patch 2>$null
  $collides = $LASTEXITCODE
  $dirty = git -C $NestedOpenVmm status --porcelain 2>$null
  $ErrorActionPreference = 'Stop'
  if ($collides -and $dirty) {
    Invoke-Step 'stash the older patch in openvmm-nested' { git -C $NestedOpenVmm stash push --include-untracked --quiet -m "rhyper install.ps1: before a newer openvmm-nested.patch" }
  }
  Invoke-Step 'apply openvmm-nested.patch' { git -C $NestedOpenVmm apply $patch }
}
# .packages (protoc, firmware) is not in git: share -OpenVmm's
if (-not (Test-Path "$NestedOpenVmm\.packages")) { New-Item -ItemType Junction -Path "$NestedOpenVmm\.packages" -Target "$OpenVmm\.packages" | Out-Null }

# 1. build: daemon, openvmm, then the UI and its NSIS installer
$env:CARGO_TARGET_DIR = $target
Invoke-Step 'rhyperd (release)' { cargo build --release --manifest-path "$repo\rhyperd\Cargo.toml" }
# the debug profile is built too: an existing target\debug\openvmm.exe may be older than the patch or the sources
$vmmProfile = if ($DebugOpenVmm) { 'debug' } else { 'release' }
$vmmRelease = @(if (-not $DebugOpenVmm) { '--release' })   # an array: splatted below
Remove-Item Env:CARGO_TARGET_DIR
if (-not $env:PROTOC) { $env:PROTOC = "$OpenVmm\.packages\Google.Protobuf.Tools\tools\protoc.exe" }
# OpenSSL (TPM) builds need Perl and NASM (CONTRIBUTING.md); add the usual install folders when not on PATH
# (Strawberry Perl ships nasm.exe in c\bin)
foreach ($d in 'C:\Strawberry\perl\bin', 'C:\Strawberry\c\bin', "$env:ProgramFiles\NASM", "$env:ProgramFiles\LLVM\bin") { if ((Test-Path $d) -and ($env:PATH -split ';') -notcontains $d) { $env:PATH += ";$d" } }
# from the OpenVMM tree: its .cargo\config.toml and toolchain apply by working directory
Push-Location $NestedOpenVmm
# OpenVMM has no rust-toolchain.toml: without this, rustup's global default (possibly windows-gnu) builds it, and
# OpenSSL then fails to configure for mingw64. The global rustup default is left alone
# a +toolchain argument: the environment (and any RUSTUP_TOOLCHAIN the caller set) stays as it is
try { Invoke-Step "openvmm, nested patch ($vmmProfile)" { cargo +stable-x86_64-pc-windows-msvc build @vmmRelease -p openvmm --features tpm } } finally { Pop-Location }
$env:CARGO_TARGET_DIR = $target
$agent = if ($Agent) { $Agent } else { Join-Path $repo 'agent\target\release\rhyper-agent' }   # built in Docker (CONTRIBUTING.md)
# Windows guest agent (vm_install_windows, vm_agent_install): built on the host, shipped beside rhyperd.exe
# from agent\: cargo reads .cargo\config.toml (static CRT) from the working directory, not from --manifest-path
Push-Location "$repo\agent"
try { Invoke-Step 'rhyper-agent.exe (release)' { cargo build --release --target x86_64-pc-windows-msvc } } finally { Pop-Location }
if (Select-String -LiteralPath "$target\x86_64-pc-windows-msvc\release\rhyper-agent.exe" -Pattern 'VCRUNTIME140.dll' -SimpleMatch -Quiet) { throw 'rhyper-agent.exe needs the VC++ runtime, which Windows Server lacks: build it with the static CRT (agent\.cargo\config.toml)' }
# Microsoft firmware is not in git: bundled from the local openvmm .packages at build time
$fd = '.packages/hyperv.uefi.mscoreuefi.x64.RELEASE/MsvmX64/RELEASE_VS2022/FV/MSVM.fd'
$res = [ordered]@{
  "$target\release\rhyperd.exe" = 'rhyperd.exe'
  "$NestedOpenVmm\target\$vmmProfile\openvmm.exe" = 'openvmm.exe'
  $agent = 'rhyper-agent'
  "$target\x86_64-pc-windows-msvc\release\rhyper-agent.exe" = 'rhyper-agent.exe'
  "$OpenVmm\$fd" = $fd
}
$legacy = "$OpenVmm\.packages\mu_msvm-legacy\MSVM.fd"   # optional, preferred when present (CONTRIBUTING.md)
if (Test-Path $legacy) { $res[$legacy] = '.packages/mu_msvm-legacy/MSVM.fd' }
foreach ($f in $res.Keys) { if (-not (Test-Path $f)) { throw "missing $f" } }
# shipped with rhyper's boot logo and name in place of Project Mu's; the openvmm tree keeps the original
foreach ($f in @($res.Keys | Where-Object { $res[$_] -like '*MSVM.fd' })) {
  $patched = Join-Path "$target\firmware" $res[$f]
  & "$PSScriptRoot\firmware-logo.ps1" -Source $f -Destination $patched
  $res[$patched] = $res[$f]; $res.Remove($f)
}
# a build suffix, so Apps & features shows which build is installed
$base = (Get-Content "$repo\ui\src-tauri\tauri.conf.json" -Raw | ConvertFrom-Json).version
$version = "$base-b$(Get-Date -Format 'yyyyMMddHHmm')"
New-Item -ItemType Directory -Force $target | Out-Null
$cfg = Join-Path $target 'install.conf.json'
# mainBinaryName: the installer closes the running app by exe name; "rhyper.exe" leaves a dev rhyper-ui.exe alone
[IO.File]::WriteAllText($cfg, (@{ version = $version; mainBinaryName = 'rhyper'; bundle = @{ resources = $res } } | ConvertTo-Json -Depth 5), [Text.UTF8Encoding]::new($false))
if (-not (Get-Command cargo-tauri -ErrorAction SilentlyContinue)) { Invoke-Step 'install tauri-cli' { cargo install tauri-cli --version '^2' --locked } }
Invoke-Step "rhyper $version installer" { Push-Location "$repo\ui\src-tauri"; try { cargo tauri build --bundles nsis --config $cfg } finally { Pop-Location } }
$setup = Get-ChildItem "$target\release\bundle\nsis\*$version*-setup.exe" -ErrorAction SilentlyContinue | Sort-Object LastWriteTime | Select-Object -Last 1
if (-not $setup) { throw "missing installer matching *$version*-setup.exe" }
Write-Host "installer: $($setup.FullName)"

# 2. close the installed app (only processes running from the install folder); the installer's hook stops the service
Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Name -notin 'openvmm', 'rhyperd' -and $_.Path -and $_.Path.StartsWith("$installDir\", 'OrdinalIgnoreCase') } | Stop-Process -Force -ErrorAction SilentlyContinue

# 3. install silently over the existing install
Write-Host "== installing into $installDir"
$p = Start-Process $setup.FullName -ArgumentList '/S' -Wait -PassThru
if ($p.ExitCode) { throw "installer failed ($($p.ExitCode))" }
foreach ($f in $res.GetEnumerator()) {
  $dest = Join-Path $installDir $f.Value
  if ((Get-Sha256 $f.Key) -ne (Get-Sha256 $dest)) { throw "$dest was not updated" }
}
$svc = Get-Service rhyper -ErrorAction SilentlyContinue
if (-not $svc) { throw 'the installer did not register the rhyper service (see scripts/service.ps1)' }
if ($svc.Status -ne 'Running') { throw "the rhyper service is $($svc.Status), expected Running" }
$svc | Format-Table Name, Status, StartType
Write-Host "installed rhyper $version"
} finally {
  if ($null -eq $origTargetDir) { Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue } else { $env:CARGO_TARGET_DIR = $origTargetDir }
  Set-Location $origLoc
}

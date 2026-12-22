<#
Checks the logic of install.ps1 that needs no build: which folders count as the patched OpenVMM tree, and that the
debug profile is built too. It reads the functions and the build step out of install.ps1 (which is never run) and
uses throwaway git repositories:  scripts\install.tests.ps1 [-Root <empty folder outside any repository>]
Run it under Windows PowerShell 5.1 and PowerShell 7, also with redirected output (*> log).
#>
param([string]$Root = (Join-Path ([IO.Path]::GetTempPath()) "rhyper-install-tests-$PID"))
$ErrorActionPreference = 'Stop'
$ast = [Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot 'install.ps1'), [ref]$null, [ref]$null)
foreach ($f in $ast.FindAll({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] }, $false)) { . ([scriptblock]::Create($f.Extent.Text)) }

$failed = 0
function Check([string]$name, [bool]$ok) { Write-Host "$(if ($ok) { 'PASS' } else { 'FAIL' })  $name"; if (-not $ok) { $script:failed++ } }
# git writes to stderr: see Invoke-Step in install.ps1
function Invoke-Git { $ErrorActionPreference = 'Continue'; git @args 2>&1 | Out-Null; if ($LASTEXITCODE) { throw "git $args failed ($LASTEXITCODE)" } }

function Remove-TreeSafe([string]$path) {
  if (-not (Test-Path $path)) { return }
  Get-ChildItem $path -Force -Recurse -ErrorAction SilentlyContinue | Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint } | Sort-Object { $_.FullName.Length } -Descending | ForEach-Object { [IO.Directory]::Delete($_.FullName) }
  Remove-Item $path -Recurse -Force -ErrorAction SilentlyContinue
}
Remove-TreeSafe $Root
New-Item -ItemType Directory -Force $Root | Out-Null
$origCeiling = $env:GIT_CEILING_DIRECTORIES
$env:GIT_CEILING_DIRECTORIES = $Root   # a repository above $Root must not count
try {
  $main = Join-Path $Root 'openvmm'
  Invoke-Git init -q $main
  Set-Content (Join-Path $main 'a.txt') 'one'
  Invoke-Git -C $main add a.txt
  Invoke-Git -C $main -c user.name=t -c user.email=t@example.invalid commit -q -m init
  Invoke-Git -C $main worktree add --detach (Join-Path $Root 'linked') HEAD
  Invoke-Git -C $main worktree add --detach (Join-Path $Root 'with space') HEAD
  Invoke-Git clone -q $main (Join-Path $Root 'clone')
  New-Item -ItemType Directory (Join-Path $main 'sub'), (Join-Path $Root 'plain') | Out-Null
  New-Item -ItemType Junction -Path (Join-Path $Root 'junction') -Target (Join-Path $Root 'linked') | Out-Null

  Check 'a linked worktree is a tree' (Test-WorkTreeRoot (Join-Path $Root 'linked'))
  Check 'a worktree in a path with a space is a tree' (Test-WorkTreeRoot (Join-Path $Root 'with space'))
  Check 'a clone is a tree' (Test-WorkTreeRoot (Join-Path $Root 'clone'))
  Check 'a junction to a worktree is a tree' (Test-WorkTreeRoot (Join-Path $Root 'junction'))
  Check 'a folder inside another repository is not' (-not (Test-WorkTreeRoot (Join-Path $main 'sub')))
  Check 'a .git folder is not' (-not (Test-WorkTreeRoot (Join-Path $main '.git')))
  Check 'a folder outside any repository is not' (-not (Test-WorkTreeRoot (Join-Path $Root 'plain')))
  Check 'a missing folder is not' (-not (Test-WorkTreeRoot (Join-Path $Root 'missing')))
  Check 'the caller keeps Stop' ($ErrorActionPreference -eq 'Stop')

  # the openvmm build step with cargo replaced: both profiles build, only release passes --release
  $step = $ast.Find({ param($n) $n -is [Management.Automation.Language.CommandAst] -and $n.GetCommandName() -eq 'Invoke-Step' -and $n.Extent.Text -like '*-p openvmm*' }, $true)
  $run = [scriptblock]::Create($step.Extent.Text)
  function cargo { $script:cargoArgs = $args; $global:LASTEXITCODE = 0 }
  $sets = $ast.FindAll({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and $n.Left.Extent.Text -in '$vmmProfile', '$vmmRelease' }, $false)
  Check 'profile and build arguments are set once each' ($sets.Count -eq 2)
  foreach ($DebugOpenVmm in $true, $false) {
    foreach ($a in $sets) { . ([scriptblock]::Create($a.Extent.Text)) }
    $script:cargoArgs = $null
    . $run 6>$null
    Check "the $vmmProfile openvmm is built: cargo $cargoArgs" (($vmmProfile -eq $(if ($DebugOpenVmm) { 'debug' } else { 'release' })) -and ($cargoArgs -join ' ') -eq "+stable-x86_64-pc-windows-msvc build $(if (-not $DebugOpenVmm) { '--release ' })-p openvmm --features tpm")
  }
  $inIf = $false
  for ($n = $step.Parent; $n; $n = $n.Parent) { if ($n -is [Management.Automation.Language.IfStatementAst]) { $inIf = $true } }
  Check 'the openvmm build is not behind a condition' (-not $inIf)

  # firmware-logo.ps1 synthetic fixture: patches unchecksummed FFS bitmap + title, refuses checksummed title
  $fwSrc = Join-Path $Root 'fw-in.fd'
  $fwOut = Join-Path $Root 'fw-out.fd'
  $bmp = [IO.File]::ReadAllBytes((Join-Path $PSScriptRoot 'firmware-logo.bmp'))
  $titleBytes = [byte[]](@(0x14) + [Text.Encoding]::Unicode.GetBytes("Project MU`0"))
  function New-FfsFile([Guid]$guid, [byte]$type, [byte]$attrs, [byte[]]$payload) {
    $total = 24 + $payload.Length
    $h = New-Object byte[] $total
    [Array]::Copy($guid.ToByteArray(), 0, $h, 0, 16)
    $h[18] = $type; $h[19] = $attrs
    $h[20] = $total -band 0xFF; $h[21] = ($total -shr 8) -band 0xFF; $h[22] = ($total -shr 16) -band 0xFF
    $h[23] = 0xF8
    [int]$s = 0; for ($i = 0; $i -lt 23; $i++) { if ($i -ne 17) { $s = ($s + $h[$i]) -band 0xFF } }
    $h[16] = (256 - $s) -band 0xFF
    [Array]::Copy($payload, 0, $h, 24, $payload.Length)
    return $h
  }
  $secLen = $bmp.Length + 4
  $sec = New-Object byte[] $secLen
  $sec[0] = $secLen -band 0xFF; $sec[1] = ($secLen -shr 8) -band 0xFF; $sec[2] = ($secLen -shr 16) -band 0xFF; $sec[3] = 0x19
  [Array]::Copy($bmp, 0, $sec, 4, $bmp.Length)
  $sec[34] = 0xAA  # differ past header so patching is observable
  $f1 = New-FfsFile ([Guid]'7bb28b99-61bb-11d5-9a5d-0090273fc14d') 2 0 $sec
  $pad1 = New-Object byte[] ((8 - ($f1.Length % 8)) % 8)
  $f2 = New-FfsFile ([Guid]'11111111-1111-1111-1111-111111111111') 2 0 $titleBytes
  $pad2 = New-Object byte[] ((8 - ($f2.Length % 8)) % 8)
  $buf = [byte[]]($f1 + $pad1 + $f2 + $pad2)
  [IO.File]::WriteAllBytes($fwSrc, $buf)
  & (Join-Path $PSScriptRoot 'firmware-logo.ps1') -Source $fwSrc -Destination $fwOut 3>$null
  $patched = [IO.File]::ReadAllBytes($fwOut)
  $textP = [Text.Encoding]::GetEncoding(28591).GetString($patched)
  Check 'firmware-logo patches bitmap and unchecksummed title' (($patched[28 + 30] -eq $bmp[30]) -and $textP.Contains([Text.Encoding]::GetEncoding(28591).GetString([Text.Encoding]::Unicode.GetBytes('rhyper    '))))

  $f3 = New-FfsFile ([Guid]'22222222-2222-2222-2222-222222222222') 2 0x40 $titleBytes
  [IO.File]::WriteAllBytes($fwSrc, $f3)
  & (Join-Path $PSScriptRoot 'firmware-logo.ps1') -Source $fwSrc -Destination $fwOut 3>$null
  $textC = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($fwOut))
  Check 'firmware-logo skips checksummed FFS title' $textC.Contains([Text.Encoding]::GetEncoding(28591).GetString([Text.Encoding]::Unicode.GetBytes("Project MU`0")))

  $svcLines = Get-Content (Join-Path $PSScriptRoot 'service.ps1')
  $badIcacls = @($svcLines | Where-Object { $_ -match '^\s*icacls\b' -and $_ -match '/inheritance:r\b' -and $_ -match '\s/T(\s|$)' })
  Check 'service.ps1 never combines icacls /inheritance:r with /T' ($badIcacls.Count -eq 0)
} finally {
  if ($null -eq $origCeiling) { Remove-Item Env:GIT_CEILING_DIRECTORIES -ErrorAction SilentlyContinue } else { $env:GIT_CEILING_DIRECTORIES = $origCeiling }
  Remove-TreeSafe $Root
}
if ($failed) { Write-Host "FAILED $failed"; exit 1 }
Write-Host 'PASSED'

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

if (Test-Path $Root) { Remove-Item $Root -Recurse -Force }
New-Item -ItemType Directory -Force $Root | Out-Null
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
} finally {
  Remove-Item Env:GIT_CEILING_DIRECTORIES
  $j = Join-Path $Root 'junction'
  if (Test-Path $j) { [IO.Directory]::Delete($j) }   # the link only: Windows PowerShell 5.1 would follow it
  Remove-Item $Root -Recurse -Force
}
if ($failed) { Write-Host "FAILED $failed"; exit 1 }
Write-Host 'PASSED'

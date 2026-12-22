<#
Writes a copy of a mu_msvm UEFI firmware (MSVM.fd) with rhyper's logo and name in place of Project Mu's.
  scripts\firmware-logo.ps1 -Source <MSVM.fd> -Destination <patched MSVM.fd>
- The boot logo (EDK2's standard logo file, a 200x200 24-bit BMP) and the 50x50 icon in the header of the
  firmware's own screens (Boot Summary, settings): each is one raw section in a firmware volume that is not
  compressed, in a file without a data checksum, so a bitmap of the same size swaps in byte for byte.
  The bitmaps are scripts\firmware-logo.bmp and firmware-logo-50.bmp, rendered from ui\src\logo.svg.
- The "Project MU" title beside that icon: a UCS-2 string of the same length.
Whatever is laid out otherwise in a firmware is left as it is, with a warning.
#>
param([Parameter(Mandatory)][string]$Source, [Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Stop'
# .NET resolves relative paths against the process folder, not PowerShell's location
$Source = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Source)
$Destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
$fd = [IO.File]::ReadAllBytes($Source)
$latin1 = [Text.Encoding]::GetEncoding(28591)   # one char per byte: IndexOf finds byte sequences
$text = $latin1.GetString($fd)
$find = { param($bytes, $from) $text.IndexOf($latin1.GetString($bytes), $from, [StringComparison]::Ordinal) }

# firmware file GUID -> bitmap that replaces the one in its raw section
$logos = [ordered]@{ '7bb28b99-61bb-11d5-9a5d-0090273fc14d' = 'firmware-logo.bmp'; 'afdaeab5-3f81-4e93-8ee3-228434ba283d' = 'firmware-logo-50.bmp' }
foreach ($g in $logos.Keys) {
  $new = [IO.File]::ReadAllBytes((Join-Path $PSScriptRoot $logos[$g]))
  $done = 0
  for ($at = & $find ([Guid]$g).ToByteArray() 0; $at -ge 0; $at = & $find ([Guid]$g).ToByteArray() ($at + 16)) {
    # FFS file header: GUID, header and data checksums, type, attributes, 24-bit size, state; then the raw section
    # (a name section may follow it). The old bitmap must match the new one in size and shape.
    $sec = $at + 24; $bmp = $sec + 4
    if ($bmp + $new.Length -gt $fd.Length) { break }
    $ok = $fd[$at + 18] -eq 2 -and -not ($fd[$at + 19] -band 0x40) -and ([BitConverter]::ToInt32($fd, $at + 20) -band 0xFFFFFF) -ge $new.Length + 28 -and
      $fd[$sec + 3] -eq 0x19 -and ([BitConverter]::ToInt32($fd, $sec) -band 0xFFFFFF) -eq $new.Length + 4 -and
      [Linq.Enumerable]::SequenceEqual([byte[]]$fd[$bmp..($bmp + 29)], [byte[]]$new[0..29])   # BM, size, offset, width, height, bpp
    if (-not $ok) { continue }
    [Array]::Copy($new, 0, $fd, $bmp, $new.Length)
    $done++
  }
  if (-not $done) { Write-Warning "$Source`: no bitmap like $($logos[$g]) in file $g, left as it is" }
}

# the title: an HII string block (0x14, UCS-2, NUL-terminated); same length, so the string table keeps its layout
function Test-EnclosingFfsChecksum([byte[]]$buf, [int]$pos, [int]$len) {
  $start = ($pos - 24) -band (-bnot 7)
  $limit = [Math]::Max(0, $pos - 0x400000)
  for ($h = $start; $h -ge $limit; $h -= 8) {
    $type = $buf[$h + 18]
    if ($type -lt 1 -or $type -gt 0x0E) { continue }
    $size = [BitConverter]::ToInt32($buf, $h + 20) -band 0xFFFFFF
    if ($size -lt 28 -or $h + $size -lt $pos + $len -or $h + $size -gt $buf.Length) { continue }
    [int]$sum = 0
    for ($i = 0; $i -lt 23; $i++) { if ($i -ne 17) { $sum = ($sum + $buf[$h + $i]) -band 0xFF } }
    if ($sum -eq 0) { return [bool]($buf[$h + 19] -band 0x40) }
  }
  return $false
}
$old = [byte[]](@(0x14) + [Text.Encoding]::Unicode.GetBytes("Project MU`0"))
$at = & $find $old 0
if ($at -ge 0) {
  if (Test-EnclosingFfsChecksum $fd $at $old.Length) { Write-Warning "$Source`: ""Project MU"" is in a checksummed FFS file, left as it is" }
  else { [Array]::Copy([Text.Encoding]::Unicode.GetBytes('rhyper    '), 0, $fd, $at + 1, 20) }
}
else { Write-Warning "$Source`: no ""Project MU"" title, left as it is" }

New-Item -ItemType Directory -Force (Split-Path $Destination) | Out-Null   # absolute: there is always a parent
[IO.File]::WriteAllBytes($Destination, $fd)

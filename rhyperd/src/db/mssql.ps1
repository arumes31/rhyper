# rhyper database library for Windows guests: SQL Server (default instance MSSQLSERVER), run by the guest agent as SYSTEM.
# rhyper connects with Windows authentication as NT AUTHORITY\SYSTEM; the prelude sets $ACTION and the options.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
function Die($m) { [Console]::Error.WriteLine($m); exit 2 }
function Inst { Get-Service 'MSSQLSERVER', 'MSSQL$*' -ErrorAction SilentlyContinue | Select-Object -First 1 }
$svc = Inst
$server = if ($svc -and $svc.Name -ne 'MSSQLSERVER') { '.\' + $svc.Name.Substring(6) } else { '.' }
$BK = 'C:\rhyper\db-backups'
function Sql([string]$q, [string]$db = 'master', [switch]$Cap) {
  $c = New-Object System.Data.SqlClient.SqlConnection "Server=$server;Database=$db;Integrated Security=SSPI;Connect Timeout=15;TrustServerCertificate=True"
  $c.Open()
  try {
    $cmd = $c.CreateCommand(); $cmd.CommandText = $q; $cmd.CommandTimeout = 0
    $r = $cmd.ExecuteReader(); $out = New-Object System.Collections.Generic.List[string]; $n = 0
    do {
      if ($r.FieldCount) { $out.Add((0..($r.FieldCount - 1) | ForEach-Object { $r.GetName($_) }) -join "`t") }
      while ($r.Read()) { if (-not $Cap -or $n++ -lt $ROWS) { $out.Add((0..($r.FieldCount - 1) | ForEach-Object { "$($r.GetValue($_))" }) -join "`t") } }
    } while ($r.NextResult())
    $r.Close(); if ($Cap -and $n -gt $ROWS) { $out.Add("... (cut at $ROWS rows)") }; $out
  } finally { $c.Close() }
}
function Rows([string]$q) { Sql $q | Select-Object -Skip 1 | ForEach-Object { $_ -replace "`t", '|' } }
function CanSql { try { (Sql 'SELECT IS_SRVROLEMEMBER(''sysadmin'')' | Select-Object -Skip 1) -eq '1' } catch { $false } }
function Access {
  if ($OP -eq 'revoke') {
    if (Test-Path 'C:\rhyper\db-system-sysadmin') { Sql "ALTER SERVER ROLE sysadmin DROP MEMBER [NT AUTHORITY\SYSTEM]" | Out-Null; Remove-Item 'C:\rhyper\db-system-sysadmin'; 'rhyper admin access: removed (NT AUTHORITY\SYSTEM is no longer sysadmin)' }
    else { 'rhyper admin access: nothing to remove (rhyper did not add SYSTEM)' }
    return
  }
  if (CanSql) { 'rhyper admin access: Windows auth as NT AUTHORITY\SYSTEM'; return }
  # Microsoft's documented recovery: single-user mode for sqlcmd-style clients only, add SYSTEM to sysadmin, restart
  $n = $svc.Name; Stop-Service $n -Force
  & net.exe start $n '/mSQLCMD' | Out-Null
  Start-Sleep 5
  $sqlcmd = (Get-Command sqlcmd.exe -ErrorAction SilentlyContinue).Source
  $q = "IF SUSER_ID('NT AUTHORITY\SYSTEM') IS NULL CREATE LOGIN [NT AUTHORITY\SYSTEM] FROM WINDOWS; ALTER SERVER ROLE sysadmin ADD MEMBER [NT AUTHORITY\SYSTEM];"
  if ($sqlcmd) { & $sqlcmd -S $server -E -b -Q $q | Out-Null; $ok = $LASTEXITCODE -eq 0 }
  else { try { $c = New-Object System.Data.SqlClient.SqlConnection "Server=$server;Integrated Security=SSPI;Application Name=SQLCMD;TrustServerCertificate=True"; $c.Open(); $k = $c.CreateCommand(); $k.CommandText = $q; [void]$k.ExecuteNonQuery(); $c.Close(); $ok = $true } catch { $ok = $false } }
  Stop-Service $n -Force; Start-Service $n; Start-Sleep 3
  if (-not $ok -or -not (CanSql)) { Die 'could not make NT AUTHORITY\SYSTEM sysadmin in single-user mode' }
  New-Item -ItemType File -Force 'C:\rhyper\db-system-sysadmin' | Out-Null
  'rhyper admin access: granted via single-user mode (-mSQLCMD): NT AUTHORITY\SYSTEM added to sysadmin'
}
function Install {
  if ($svc) { "SQL Server already installed: $($svc.Name)"; return }
  if (-not $ACCEPT_EULA) { Die 'accept_eula is required' }
  # Microsoft's current bootstrappers, as linked from microsoft.com/sql-server/sql-server-downloads: SQL Server 2025
  # Enterprise Developer (fwlink 2344711 -> SQL2025-SSEI-EntDev.exe) and Express (fwlink 2216019 -> SQL2025-SSEI-Expr.exe).
  # The 2022 Developer bootstrapper (fwlink 2215158) is retired: it reports "no longer supported" and waits on a dialog.
  $url = @{ Express = 'https://go.microsoft.com/fwlink/p/?linkid=2216019' }[$EDITION]
  if (-not $url) { $url = 'https://go.microsoft.com/fwlink/?linkid=2344711' }
  [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
  $d = 'C:\rhyper\sqlsetup'; New-Item -ItemType Directory -Force $d | Out-Null
  $boot = "$d\ssei.exe"; Invoke-WebRequest $url -OutFile $boot -UseBasicParsing
  function Signed($f) { $s = Get-AuthenticodeSignature $f; if ($s.Status -ne 'Valid' -or $s.SignerCertificate.Subject -notmatch '(^|,\s*)O=Microsoft Corporation(,|$)') { Remove-Item $f -Force; Die "$f is not signed by Microsoft ($($s.Status))" } }
  Signed $boot
  $media = if ($EDITION -eq 'Express') { 'Core' } else { 'CAB' }
  # the bootstrapper is a GUI app: an error shows a dialog nobody sees in the agent's session, so bound the wait
  $p = Start-Process $boot -ArgumentList '/ACTION=Download', "/MEDIAPATH=$d\media", "/MEDIATYPE=$media", '/QUIET' -PassThru
  if (-not $p.WaitForExit(3600000)) { $p.Kill(); Die 'the SQL Server bootstrapper did not finish its download within 60 minutes (see C:\Program Files\Microsoft SQL Server\*\SSEI\LogFiles)' }
  if ($p.ExitCode -ne 0) { Die "the SQL Server bootstrapper exited $($p.ExitCode) (see C:\Program Files\Microsoft SQL Server\*\SSEI\LogFiles)" }
  $pkg = Get-ChildItem "$d\media\*.exe" | Select-Object -First 1
  if (-not $pkg) { Die 'the SQL Server bootstrapper downloaded no media' }
  Signed $pkg.FullName
  & $pkg.FullName /Q /X:"$d\x" | Out-Null
  $setup = "$d\x\setup.exe"; Signed $setup
  # Windows auth only at setup (no password on the setup command line); SYSTEM is the sysadmin rhyper uses
  $a = @('/Q', '/ACTION=Install', '/FEATURES=SQLEngine', '/INSTANCENAME=MSSQLSERVER', '/SQLSYSADMINACCOUNTS="NT AUTHORITY\SYSTEM"', '/TCPENABLED=1', '/IACCEPTSQLSERVERLICENSETERMS', '/UPDATEENABLED=0')
  if ($PRODUCT_KEY) { $a += "/PID=$PRODUCT_KEY" }
  $p = Start-Process $setup -ArgumentList $a -PassThru
  if (-not $p.WaitForExit(5400000)) { $p.Kill(); Die 'SQL Server setup did not finish within 90 minutes; see C:\Program Files\Microsoft SQL Server\*\Setup Bootstrap\Log' }
  if ($p.ExitCode -notin 0, 3010) { Die "SQL Server setup exited $($p.ExitCode); see C:\Program Files\Microsoft SQL Server\*\Setup Bootstrap\Log" }
  Remove-Item $d -Recurse -Force -ErrorAction SilentlyContinue
  New-Item -ItemType File -Force 'C:\rhyper\db-system-sysadmin' | Out-Null
  $script:svc = Inst; "SQL Server installed ($EDITION)"
}
function Configure {
  $inst = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Microsoft SQL Server\Instance Names\SQL').($svc.Name -replace '^MSSQL\$', '' -replace '^MSSQLSERVER$', 'MSSQLSERVER')
  $root = "HKLM:\SOFTWARE\Microsoft\Microsoft SQL Server\$inst\MSSQLServer"
  Set-ItemProperty $root LoginMode 2  # SQL logins too (mixed mode)
  Set-ItemProperty "$root\SuperSocketNetLib\Tcp" Enabled 1
  if ($PORT) { Set-ItemProperty "$root\SuperSocketNetLib\Tcp\IPAll" TcpPort "$PORT"; Set-ItemProperty "$root\SuperSocketNetLib\Tcp\IPAll" TcpDynamicPorts '' }
  if ($LISTEN -in 'all', 'localhost') {
    Set-ItemProperty "$root\SuperSocketNetLib\Tcp" ListenOnAllIPs ([int]($LISTEN -ne 'localhost'))
    if ($LISTEN -eq 'localhost') {
      $lp = if ($PORT) { "$PORT" } else { (Get-ItemProperty "$root\SuperSocketNetLib\Tcp\IPAll").TcpPort }
      Get-ChildItem "$root\SuperSocketNetLib\Tcp" -ErrorAction SilentlyContinue | Where-Object { $_.PSChildName -match '^IP\d+$' -and (Get-ItemProperty $_.PSPath).IpAddress -eq '127.0.0.1' } | ForEach-Object {
        Set-ItemProperty $_.PSPath Enabled 1; Set-ItemProperty $_.PSPath Active 1
        if ($lp) { Set-ItemProperty $_.PSPath TcpPort "$lp"; Set-ItemProperty $_.PSPath TcpDynamicPorts '' }
      }
    }
  }
  if ($MEM) { Sql "EXEC sp_configure 'show advanced options', 1; RECONFIGURE; EXEC sp_configure 'max server memory (MB)', $MEM; RECONFIGURE;" | Out-Null }
  Set-Service $svc.Name -StartupType Automatic; Restart-Service $svc.Name -Force; Start-Sleep 3
  $script:PORT = (Get-ItemProperty "$root\SuperSocketNetLib\Tcp\IPAll").TcpPort
  if ($LISTEN -eq 'all' -and $PORT) {
    if (-not (Get-NetFirewallRule -Name "rhyper-mssql-$PORT" -ErrorAction SilentlyContinue)) { New-NetFirewallRule -Name "rhyper-mssql-$PORT" -DisplayName "SQL Server $PORT (rhyper)" -Direction Inbound -Protocol TCP -LocalPort $PORT -Action Allow | Out-Null; "Windows Firewall: opened $PORT/tcp" }
  }
  "SQL Server listening on port $PORT"
}
function UserSet([switch]$Admin) {
  if (-not $U -or -not $P) { Die 'user and password are needed' }
  $r = if ($Admin -and $U -ne 'sa') { "ALTER SERVER ROLE sysadmin ADD MEMBER [$U];" } else { '' }
  $e = if ($U -eq 'sa') { 'ALTER LOGIN [sa] ENABLE;' } else { '' }
  Sql "IF SUSER_ID('$U') IS NULL CREATE LOGIN [$U] WITH PASSWORD = '$P'; ELSE ALTER LOGIN [$U] WITH PASSWORD = '$P'; $e $r" | Out-Null; "login $U set"
}
function Health {
  if ((Sql 'SELECT 1' | Select-Object -Skip 1) -ne '1') { Die 'health: SELECT 1 failed' }
  if ($U -and $P) {
    if (-not $PORT) {  # not given: the instance's TCP port
      $inst = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Microsoft SQL Server\Instance Names\SQL').($svc.Name -replace '^MSSQL\$', '' -replace '^MSSQLSERVER$', 'MSSQLSERVER')
      $script:PORT = (Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Microsoft SQL Server\$inst\MSSQLServer\SuperSocketNetLib\Tcp\IPAll").TcpPort
    }
    # the builder quotes each value: a password holding ;Integrated Security=true stays a password
    $b = New-Object System.Data.SqlClient.SqlConnectionStringBuilder
    $b['Data Source'] = "tcp:127.0.0.1,$PORT"; $b['User ID'] = $U; $b['Password'] = $P; $b['TrustServerCertificate'] = $true; $b['Connect Timeout'] = 15
    $c = New-Object System.Data.SqlClient.SqlConnection $b.ConnectionString
    try { $c.Open(); $c.Close() } catch { Die "health: login as $U failed" }
    "health: ok (SELECT 1; $U logs in over TCP $PORT)"
  } else { 'health: ok (SELECT 1)' }
}
function Detect {
  Get-Service 'MSSQLSERVER', 'MSSQL$*', 'postgresql*', 'MariaDB*', 'MySQL*', 'Redis*' -ErrorAction SilentlyContinue | ForEach-Object {
    $e = switch -Wildcard ($_.Name) { 'MSSQL*' { 'mssql' } 'postgresql*' { 'postgresql' } 'Redis*' { 'redis' } default { 'mariadb' } }
    $w = Get-CimInstance Win32_Service -Filter "Name='$($_.Name)'"
    $exe = ($w.PathName -replace '^"([^"]+)".*', '$1' -replace '^(\S+).*', '$1')
    $v = try { (Get-Item $exe).VersionInfo.ProductVersion } catch { '' }
    $port = ''
    if ($e -eq 'mssql') {
      $ik = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Microsoft SQL Server\Instance Names\SQL' -ErrorAction SilentlyContinue).($_.Name -replace '^MSSQL\$', '' -replace '^MSSQLSERVER$', 'MSSQLSERVER')
      if ($ik) {
        $tp = "HKLM:\SOFTWARE\Microsoft\Microsoft SQL Server\$ik\MSSQLServer\SuperSocketNetLib\Tcp"
        $port = (Get-ItemProperty "$tp\IPAll" -ErrorAction SilentlyContinue).TcpPort
        if (-not $port) {
          $ip = Get-ChildItem $tp -ErrorAction SilentlyContinue | Where-Object { $_.PSChildName -match '^IP\d+$' -and (Get-ItemProperty $_.PSPath).IpAddress -eq '127.0.0.1' } | Select-Object -First 1
          if ($ip) { $port = (Get-ItemProperty $ip.PSPath -ErrorAction SilentlyContinue).TcpPort }
        }
      }
      if (-not $port) { $port = (Get-NetTCPConnection -State Listen -OwningProcess $w.ProcessId -ErrorAction SilentlyContinue | Where-Object { $_.LocalPort -ne 1434 } | Select-Object -First 1).LocalPort }
    } else {
      $port = (Get-NetTCPConnection -State Listen -OwningProcess $w.ProcessId -ErrorAction SilentlyContinue | Select-Object -First 1).LocalPort
    }
    $st = if ($_.Status -eq 'Running') { 'active' } else { 'inactive' }
    "$e|$v|$port|$st||$($_.Name)|"
  }
}
if ($ACTION -notin 'detect', 'install') { if (-not $svc) { Die 'SQL Server is not installed' }; if ($ACTION -notin 'access', 'service', 'backups', 'upgrade', 'uninstall') { Access } }
if ($ACTION -in 'backup', 'backups', 'import', 'restore') { New-Item -ItemType Directory -Force $BK | Out-Null }
switch ($ACTION) {
  'detect' { Detect }
  'access' { Access }
  'install' { Install; Access; Configure; UserSet -Admin; if ($DB) { Sql "IF DB_ID('$DB') IS NULL CREATE DATABASE [$DB]" | Out-Null; "created database $DB" }; Health }
  'config' { Configure; Health }
  'service' { $n = $svc.Name; switch ($OP) { 'start' { Start-Service $n } 'stop' { Stop-Service $n -Force } 'restart' { Restart-Service $n -Force } }; if ((Get-Service $n).Status -eq 'Running') { 'active' } else { 'inactive' } }
  'health' { Health }
  'databases' { Rows "SELECT d.name, (SELECT SUM(CAST(f.size AS bigint)) * 8192 FROM sys.master_files f WHERE f.database_id = d.database_id), SUSER_SNAME(d.owner_sid) FROM sys.databases d WHERE d.database_id > 4 ORDER BY 1" }
  'create_database' { Sql "IF DB_ID('$DB') IS NULL CREATE DATABASE [$DB]" | Out-Null; "created database $DB" }
  'drop_database' { Sql "IF DB_ID('$DB') IS NOT NULL BEGIN ALTER DATABASE [$DB] SET SINGLE_USER WITH ROLLBACK IMMEDIATE; DROP DATABASE [$DB]; END" | Out-Null; "dropped database $DB" }
  'users' { Rows "SELECT name, type_desc + CASE WHEN IS_SRVROLEMEMBER('sysadmin', name) = 1 THEN ' sysadmin' ELSE '' END FROM sys.server_principals WHERE type IN ('S', 'U', 'G') AND name NOT LIKE '##%' ORDER BY 1" }
  { $_ -in 'create_user', 'set_password' } { UserSet }
  'drop_user' { Sql "IF SUSER_ID('$U') IS NOT NULL DROP LOGIN [$U]" | Out-Null; "dropped login $U" }
  'grant' { $roles = @{ read = @('db_datareader'); write = @('db_datareader', 'db_datawriter') }[$PRIV]; if (-not $roles) { $roles = @('db_owner') }
    Sql ("USE [$DB]; IF USER_ID('$U') IS NULL CREATE USER [$U] FOR LOGIN [$U]; " + (($roles | ForEach-Object { "ALTER ROLE [$_] ADD MEMBER [$U];" }) -join ' ')) | Out-Null; "granted $PRIV on $DB to $U" }
  'revoke' { Sql "USE [$DB]; DROP USER IF EXISTS [$U];" | Out-Null; "revoked $U on $DB" }
  'backup' { if (-not $FILE) { $FILE = "$DB-$(Get-Date -Format yyyyMMdd-HHmmss).bak" }; Sql "BACKUP DATABASE [$DB] TO DISK = N'$BK\$FILE' WITH INIT" | Out-Null; "$BK\$FILE" }
  'backups' { Get-ChildItem $BK -File | Where-Object { $_.Extension -ne '.part' } | ForEach-Object { "$($_.Name)|$($_.Length)|$([DateTimeOffset]::new($_.LastWriteTimeUtc).ToUnixTimeSeconds())" } }
  'restore' { if (-not (Test-Path "$BK\$FILE")) { Die "no backup $FILE in $BK" }; Sql "RESTORE DATABASE [$DB] FROM DISK = N'$BK\$FILE' WITH REPLACE" | Out-Null; "restored $FILE into $DB" }
  'query' { $q = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($Q64)); if ($WRITE -ne '1') { $q = "SET XACT_ABORT ON; BEGIN TRANSACTION; $q`nIF @@TRANCOUNT > 0 ROLLBACK;" }; Sql $q $(if ($DB) { $DB } else { 'master' }) -Cap }
  'import' {
    if (-not (Test-Path "$BK\$FILE")) { Die "no file $FILE in $BK" }
    if ($FMT -ne 'bak') { Die "SQL Server on Windows imports a .bak, not $FMT" }
    $exists = (Sql "SELECT COUNT(*) FROM sys.databases WHERE name = '$DB'" | Select-Object -Skip 1) -eq '1'
    if ($exists -and $REPLACE -ne '1') { Die "database $DB exists: give replace: true (and confirm: true) to overwrite it" }
    $dd = ((Sql "SELECT CAST(SERVERPROPERTY('InstanceDefaultDataPath') AS nvarchar(400))" | Select-Object -Skip 1) -replace '\\?$', '\') -replace "'", "''"
    $ld = ((Sql "SELECT CAST(SERVERPROPERTY('InstanceDefaultLogPath') AS nvarchar(400))" | Select-Object -Skip 1) -replace '\\?$', '\') -replace "'", "''"
    $i = 0; $mv = (Sql "RESTORE FILELISTONLY FROM DISK = N'$BK\$FILE'" | Select-Object -Skip 1 | ForEach-Object {
      $f = $_ -split "`t"; $i++; $log = $f[2] -eq 'L'; $x = if ($log) { if ($i -gt 1) { "_$i.ldf" } else { '.ldf' } } elseif ($i -gt 1) { "_$i.ndf" } else { '.mdf' }
      ", MOVE N'$($f[0] -replace "'", "''")' TO N'$(if ($log) { $ld } else { $dd })$DB$x'" }) -join ''
    $r = if ($REPLACE -eq '1') { ', REPLACE' } else { '' }
    Sql "RESTORE DATABASE [$DB] FROM DISK = N'$BK\$FILE' WITH RECOVERY$r$mv" | Out-Null; "imported $FILE (bak) into $DB"
    $v = Sql "USE [$DB]; SELECT CAST(COUNT(DISTINCT t.object_id) AS varchar) + ' tables, ' + CAST(COALESCE(SUM(p.rows), 0) AS varchar) + ' rows' FROM sys.tables t LEFT JOIN sys.partitions p ON p.object_id = t.object_id AND p.index_id IN (0, 1)" | Select-Object -Skip 1
    "verify: $v"
  }
  'logs' { $l = (Sql "SELECT SERVERPROPERTY('ErrorLogFileName')" | Select-Object -Skip 1); Get-Content $l -Tail $LINES }
  'upgrade' { Die 'upgrade SQL Server on Windows with Windows Update or a cumulative update package' }
  'uninstall' { Die 'uninstall SQL Server on Windows from Settings > Apps (its setup needs the installation media)' }
  default { Die "SQL Server on Windows: $ACTION is not supported" }
}

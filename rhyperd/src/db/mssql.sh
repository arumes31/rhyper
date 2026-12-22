# Microsoft SQL Server on Linux from packages.microsoft.com: 2022 on Ubuntu 22.04, 2025 on Ubuntu 24.04.
# rhyper manages it as the SQL login rhyper (sysadmin), whose random password RHP is sealed on the host.
BK=/var/opt/mssql/backup
UNIT=mssql-server
SQLCMD=/opt/mssql-tools18/bin/sqlcmd
mport() { p=$(sed -n 's/^tcpport *= *//p' /var/opt/mssql/mssql.conf 2>/dev/null | head -1); echo "${p:-1433}"; }
# sq: sqlcmd as the login in SU/SP (the password goes in the environment, not the command line)
sq() { SQLCMDPASSWORD="$SP" "$SQLCMD" -S "127.0.0.1,$(mport)" -U "$SU" -C -b -l 15 "$@"; }
# the batch goes on stdin: it can hold passwords (CREATE LOGIN), and argv shows in the process list
sqt() { printf '%s\nGO\n' "SET NOCOUNT ON; $1" | sq -h -1 -W -s '|' -i /dev/stdin; }
can() { SU=$1 SP=$2; [ -n "$SP" ] && LASTERR=$(sq -Q 'SELECT 1' 2>&1); }
# Right after a (re)start SQL Server first refuses connections, then fails database access with
# Msg 904 "cannot be autostarted during server shutdown or startup" until startup recovery is done: wait for both.
login() {
  i=0; while :; do
    can rhyper "$RHP" && break; can "${AU:-sa}" "$AP" && break
    i=$((i+1)); case "$LASTERR" in *"Login failed"*) i=30 ;; esac  # the server answers: wrong credentials, no point waiting
    [ $i -lt 30 ] && systemctl is-active -q mssql-server || die "cannot log in to SQL Server: give admin_user and admin_password once, or reset_sa: true (rhyper then adds its own login)"
    sleep 3
  done
  i=0; until sq -Q "IF DB_ID(N'${DB:-master}') IS NOT NULL EXEC('SELECT TOP 0 1 FROM [${DB:-master}].sys.objects')" >/dev/null 2>&1; do
    i=$((i+1)); [ $i -lt 40 ] || return 0; sleep 3
  done
}
e_access() {
  if [ "$OP" = revoke ]; then can "${AU:-sa}" "$AP" || die "give admin_user and admin_password to remove the rhyper login"
    sqt "IF SUSER_ID('rhyper') IS NOT NULL DROP LOGIN [rhyper]" && echo "rhyper admin access: removed (login rhyper dropped)"; return; fi
  can rhyper "$RHP" && { echo "rhyper admin access: SQL login rhyper"; return 0; }
  if ! can "${AU:-sa}" "$AP"; then
    [ "$RESET_SA" = 1 ] || die "cannot log in to SQL Server: give admin_user and admin_password once, or reset_sa: true"
    # Microsoft's documented path: mssql-conf set-sa-password with the service stopped; sa gets rhyper's sealed password
    systemctl stop "$UNIT" && MSSQL_SA_PASSWORD="$RHP" /opt/mssql/bin/mssql-conf -n set-sa-password >/dev/null && systemctl start "$UNIT" || die "set-sa-password failed"
    i=0; until can sa "$RHP" || [ $i -ge 30 ]; do sleep 2; i=$((i + 1)); done
    can sa "$RHP" || die "sa login failed after set-sa-password"
    echo "rhyper admin access: the sa password was reset (mssql-conf set-sa-password) to rhyper's sealed secret"
  fi
  sqt "IF SUSER_ID('rhyper') IS NULL CREATE LOGIN [rhyper] WITH PASSWORD = '$RHP'; ELSE ALTER LOGIN [rhyper] WITH PASSWORD = '$RHP'; ALTER SERVER ROLE sysadmin ADD MEMBER [rhyper];" || return 1
  SU=rhyper SP=$RHP; echo "rhyper admin access: granted (added SQL login rhyper, sysadmin)"
}
case "$ACTION" in install|detect|access|service|logs|backups|upgrade|uninstall) ;; *) [ -x "$SQLCMD" ] && login ;; esac
e_install() {
  need_apt; . /etc/os-release
  case "$VERSION_ID" in 22.04) rel=2022 ;; 24.04) rel=2025 ;; *) die "SQL Server on Linux: Ubuntu 22.04 (SQL Server 2022) or 24.04 (2025), not $PRETTY_NAME" ;; esac
  [ "$ID" = ubuntu ] || die "SQL Server on Linux: Ubuntu 22.04 or 24.04, not $PRETTY_NAME"
  [ -z "$V" ] || [ "$V" = "$rel" ] || die "Ubuntu $VERSION_ID gets SQL Server $rel from Microsoft, not $V"
  [ "$(awk '/MemTotal/ {print $2}' /proc/meminfo)" -ge 1900000 ] || die "SQL Server needs at least 2 GB of memory in the VM"
  if [ ! -x /opt/mssql/bin/sqlservr ] || [ ! -x "$SQLCMD" ]; then
    apt_get update && apt_get install -y curl ca-certificates gpg || return 1
    curl -fsSL https://packages.microsoft.com/keys/microsoft.asc | gpg --batch --yes --dearmor -o /usr/share/keyrings/microsoft-prod.gpg || return 1
    curl -fsSL "https://packages.microsoft.com/config/ubuntu/$VERSION_ID/mssql-server-$rel.list" -o "/etc/apt/sources.list.d/mssql-server-$rel.list" || return 1
    curl -fsSL "https://packages.microsoft.com/config/ubuntu/$VERSION_ID/prod.list" -o /etc/apt/sources.list.d/mssql-release.list || return 1
    # ACCEPT_EULA: the caller passed accept_eula: true (rhyper refuses the install otherwise)
    apt_get update && apt_get install -y mssql-server && ACCEPT_EULA=Y apt_get install -y mssql-tools18 unixodbc-dev || return 1
  fi
  if [ ! -f /var/opt/mssql/data/master.mdf ]; then
    pid=$EDITION; [ "$pid" = Developer ] && [ "$rel" = 2025 ] && pid=EnterpriseDeveloper
    slog=$(mktemp)
    MSSQL_PID="$pid" MSSQL_SA_PASSWORD="$P" ACCEPT_EULA=Y MSSQL_TCP_PORT="${PORT:-1433}" /opt/mssql/bin/mssql-conf -n setup >"$slog" 2>&1 || { tail -5 "$slog"; rm -f "$slog"; return 1; }
    rm -f "$slog"
    echo "SQL Server $rel set up ($pid)"
  else echo "SQL Server already set up: $(dpkg-query -W -f='${Version}' mssql-server)"; fi
  systemctl enable -q "$UNIT"; systemctl start "$UNIT"
  i=0; until can sa "$P" || can rhyper "$RHP" || [ $i -ge 30 ]; do sleep 2; i=$((i + 1)); done
  AU=sa AP=$P e_access
}
e_configure() {
  c=/opt/mssql/bin/mssql-conf
  [ -n "$PORT" ] && $c set network.tcpport "$PORT" >/dev/null
  case "$LISTEN" in all) $c unset network.ipaddress >/dev/null 2>&1 ;; localhost) $c set network.ipaddress 127.0.0.1 >/dev/null ;; esac
  [ -n "$MEM" ] && $c set memory.memorylimitmb "$MEM" >/dev/null
  systemctl restart "$UNIT" || return 1
  i=0; until can rhyper "$RHP" || [ $i -ge 30 ]; do sleep 2; i=$((i + 1)); done
  PORT=$(mport) fw_open
  echo "SQL Server listening on port $(mport)"
}
e_user_set() {
  [ -n "$U" ] && [ -n "$P" ] || die "user and password are needed"
  r=; [ "$1" = admin ] && [ "$U" != sa ] && r="ALTER SERVER ROLE sysadmin ADD MEMBER [$U];"
  sqt "IF SUSER_ID('$U') IS NULL CREATE LOGIN [$U] WITH PASSWORD = '$P'; ELSE ALTER LOGIN [$U] WITH PASSWORD = '$P'; $r" && echo "login $U set"
}
e_health() {
  [ "$(sqt 'SELECT 1')" = 1 ] || die "health: SELECT 1 failed"
  if [ -n "$U" ] && [ -n "$P" ]; then
    r=$(SQLCMDPASSWORD="$P" "$SQLCMD" -S "127.0.0.1,$(mport)" -U "$U" -C -b -h -1 -W -Q 'SET NOCOUNT ON; SELECT 1') || die "health: login as $U failed"
    echo "health: ok (SELECT 1 as $U over TCP = $r)"
  else echo "health: ok (SELECT 1 over TCP on $(mport))"; fi
}
e_databases() { sqt "SELECT d.name, (SELECT SUM(CAST(f.size AS bigint)) * 8192 FROM sys.master_files f WHERE f.database_id = d.database_id), SUSER_SNAME(d.owner_sid) FROM sys.databases d WHERE d.database_id > 4 ORDER BY 1"; }
e_db_create() {
  [ -n "$DB" ] || die "database is needed"
  sqt "IF DB_ID('$DB') IS NULL CREATE DATABASE [$DB];" && echo "created database $DB"
  [ -z "$U" ] || [ "$ACTION" != install ] || [ "$U" = sa ] || sqt "USE [$DB]; IF USER_ID('$U') IS NULL CREATE USER [$U] FOR LOGIN [$U]; ALTER ROLE db_owner ADD MEMBER [$U];"
}
e_db_drop() { sqt "IF DB_ID('$DB') IS NOT NULL BEGIN ALTER DATABASE [$DB] SET SINGLE_USER WITH ROLLBACK IMMEDIATE; DROP DATABASE [$DB]; END" && echo "dropped database $DB"; }
e_users() { sqt "SELECT name, type_desc + CASE WHEN IS_SRVROLEMEMBER('sysadmin', name) = 1 THEN ' sysadmin' ELSE '' END FROM sys.server_principals WHERE type IN ('S', 'U', 'G') AND name NOT LIKE '##%' ORDER BY 1"; }
e_user_drop() { sqt "IF SUSER_ID('$U') IS NOT NULL DROP LOGIN [$U]" && echo "dropped login $U"; }
e_grant() {
  case "$PRIV" in read) r="ALTER ROLE db_datareader ADD MEMBER [$U];" ;; write) r="ALTER ROLE db_datareader ADD MEMBER [$U]; ALTER ROLE db_datawriter ADD MEMBER [$U];" ;; *) r="ALTER ROLE db_owner ADD MEMBER [$U];" ;; esac
  sqt "USE [$DB]; IF USER_ID('$U') IS NULL CREATE USER [$U] FOR LOGIN [$U]; $r" && echo "granted $PRIV on $DB to $U"
}
e_revoke() { sqt "USE [$DB]; DROP USER IF EXISTS [$U];" && echo "revoked $U on $DB"; }
e_backup() { f=$(backup_path .bak); chown mssql:mssql "$BK"; sqt "BACKUP DATABASE [$DB] TO DISK = N'$f' WITH INIT" && echo "$f"; }
e_restore() { chown mssql "$BK/$FILE"; sqt "RESTORE DATABASE [$DB] FROM DISK = N'$BK/$FILE' WITH REPLACE" >/dev/null && echo "restored $FILE into $DB"; }
e_query() {
  # !! runs a shell; :r, :out, :error and :perftrace read or write files; -X disables !! and :ED as well
  no_client_cmds '^[[:space:]]*(!!|:)' 'sqlcmd'
  o=$(mktemp); q=$(mktemp)
  # read-only: run it in a transaction that is rolled back
  { [ "$WRITE" = 1 ] || echo "SET XACT_ABORT ON; BEGIN TRANSACTION;"; query_text; echo; [ "$WRITE" = 1 ] || echo "IF @@TRANCOUNT > 0 ROLLBACK;"; } > "$q"
  sq -X -x -d "${DB:-master}" -W -s '	' -i "$q" > "$o" 2>&1; rc=$?
  cap "$o"; rm -f "$o" "$q"; return $rc
}
e_logs() {
  f=/var/opt/mssql/log/errorlog; [ -f "$f" ] || { journalctl -u "$UNIT" -n "$LINES" --no-pager; return; }
  # older releases write UTF-16 (with a byte order mark)
  if head -c2 "$f" | od -An -tx1 | grep -q "ff fe"; then iconv -f UTF-16 -t UTF-8 "$f" | tail -n "$LINES"; else tail -n "$LINES" "$f"; fi
}
e_upgrade() { need_apt; apt_get update && apt_get install -y --only-upgrade mssql-server && dpkg-query -W -f='${Version}\n' mssql-server; }
e_uninstall() { need_apt; systemctl stop "$UNIT"; apt_get remove -y mssql-server && echo "removed SQL Server; its data stays in /var/opt/mssql"; }
e_db_exists() { [ "$(sqt "SELECT COUNT(*) FROM sys.databases WHERE name = '$DB'")" = 1 ]; }
e_import() {
  case "$FMT" in
    bak)
      chown mssql "$BK/$FILE"
      dd=$(sqt "SELECT CAST(SERVERPROPERTY('InstanceDefaultDataPath') AS nvarchar(400))"); ld=$(sqt "SELECT CAST(SERVERPROPERTY('InstanceDefaultLogPath') AS nvarchar(400))")
      # each logical file moves to the instance's data or log folder, named after the target database
      # logical names come from the file: split on the unit separator (not |, which a name may hold) and double their '
      us=$(printf '\037')
      mv=$(printf '%s\nGO\n' "SET NOCOUNT ON; RESTORE FILELISTONLY FROM DISK = N'$BK/$FILE'" | sq -h -1 -W -s "$us" -i /dev/stdin | awk -F"$us" -v db="$DB" -v dd="$dd" -v ld="$ld" 'BEGIN { sub(/\/?$/, "/", dd); sub(/\/?$/, "/", ld) } $1 != "" { i++; n = $1; gsub(/\047/, "\047\047", n); d = ($3 == "L") ? ld : dd; x = ($3 == "L") ? ((i > 1) ? "_" i ".ldf" : ".ldf") : ((i > 1) ? "_" i ".ndf" : ".mdf"); printf ", MOVE N%c%s%c TO N%c%s%s%s%c", 39, n, 39, 39, d, db, x, 39 }')
      r=; [ "$REPLACE" = 1 ] && r=", REPLACE"
      sqt "RESTORE DATABASE [$DB] FROM DISK = N'$BK/$FILE' WITH RECOVERY$r$mv" >/dev/null || return 1 ;;
    sql|sql.gz|sql.zip)
      [ "$REPLACE" = 1 ] && e_db_drop >/dev/null
      sqt "CREATE DATABASE [$DB]" >/dev/null || return 1
      # -X: no !! (shell) or :ED; -x: no $(var) substitution (it would reach SQLCMDPASSWORD); : commands refused
      t=$(mktemp); cat_src > "$t"
      if grep -Eq '^[[:space:]]*(!!|:)' "$t"; then rm -f "$t"; die "the file holds sqlcmd commands (!!, :r, :out ...) that run programs or touch files in the guest"; fi
      sq -X -x -d "$DB" -i "$t" >/dev/null; rc=$?; rm -f "$t"; [ $rc -eq 0 ] || return 1 ;;
    *) die "SQL Server imports a .bak or a .sql script, not $FMT (.bacpac needs sqlpackage)" ;;
  esac
  [ -z "$U" ] || [ "$U" = sa ] || sqt "USE [$DB]; IF USER_ID('$U') IS NULL CREATE USER [$U] FOR LOGIN [$U]; ALTER ROLE db_owner ADD MEMBER [$U];" >/dev/null
  echo "imported $FILE ($FMT) into $DB"
}
e_verify() { sqt "USE [$DB]; SELECT 'verify: ' + CAST(COUNT(DISTINCT t.object_id) AS varchar) + ' tables, ' + CAST(COALESCE(SUM(p.rows), 0) AS varchar) + ' rows' FROM sys.tables t LEFT JOIN sys.partitions p ON p.object_id = t.object_id AND p.index_id IN (0, 1)"; }

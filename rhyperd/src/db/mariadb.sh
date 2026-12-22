# MariaDB: the distro's packages, or a given version from MariaDB's own repository (mariadb_repo_setup).
BK=/var/backups/rhyper/mariadb
UNIT=mariadb; systemctl cat mariadb >/dev/null 2>&1 || { systemctl cat mysql >/dev/null 2>&1 && UNIT=mysql; }
# after the distro files (mariadb.conf.d/50-server.cnf sets bind-address): known once MariaDB is installed
cnf() { CNF=/etc/mysql/mariadb.conf.d/99-rhyper.cnf; [ -d /etc/mysql/mariadb.conf.d ] || CNF=/etc/mysql/conf.d/99-rhyper.cnf; }; cnf
Q='`'
cli() { command -v mariadb >/dev/null && echo mariadb || echo mysql; }
# root over the local socket (unix_socket auth, as root in the guest), else the OS user rhyper as the MariaDB account
# rhyper@localhost IDENTIFIED VIA unix_socket (made by e_access)
MYU=root
my_() { if [ "$MYU" = root ]; then $(cli) --protocol=socket -uroot "$@"; else runuser -u rhyper -- $(cli) --protocol=socket -urhyper "$@"; fi; }
e_access() {
  if [ "$OP" = revoke ]; then
    MYU=root; my_ -e 'SELECT 1' >/dev/null 2>&1 || MYU=rhyper
    my_ -e "DROP USER IF EXISTS 'rhyper'@'localhost'" 2>/dev/null
    [ -f /var/lib/rhyper-db-user ] && userdel rhyper && rm -f /var/lib/rhyper-db-user
    echo "rhyper admin access: removed (rhyper@localhost dropped; root keeps its own unix_socket login)"; return 0
  fi
  MYU=root; my_ -e 'SELECT 1' >/dev/null 2>&1 && { echo "rhyper admin access: root over unix_socket"; return 0; }
  MYU=rhyper; id rhyper >/dev/null 2>&1 && my_ -e 'SELECT 1' >/dev/null 2>&1 && { echo "rhyper admin access: rhyper@localhost over unix_socket"; return 0; }
  id rhyper >/dev/null 2>&1 || { useradd -r -s /usr/sbin/nologin rhyper && touch /var/lib/rhyper-db-user; }
  sql="CREATE USER IF NOT EXISTS 'rhyper'@'localhost' IDENTIFIED VIA unix_socket; GRANT ALL PRIVILEGES ON *.* TO 'rhyper'@'localhost' WITH GRANT OPTION;"
  if [ -n "$AP" ] && MYSQL_PWD="$AP" $(cli) --protocol=socket -u"${AU:-root}" -e "$sql" 2>/dev/null; then echo "rhyper admin access: granted (rhyper@localhost via unix_socket, added as ${AU:-root})"; return 0; fi
  # MariaDB's documented recovery: grant tables and networking off, add the account, restart normally
  systemctl stop "$UNIT" || return 1
  mkdir -p /run/mysqld && chown mysql:mysql /run/mysqld
  mysqld_safe --skip-grant-tables --skip-networking >/dev/null 2>&1 &
  i=0; until $(cli) --protocol=socket -uroot -e 'SELECT 1' >/dev/null 2>&1 || [ $i -ge 30 ]; do sleep 1; i=$((i + 1)); done
  $(cli) --protocol=socket -uroot -e "FLUSH PRIVILEGES; $sql"; rc=$?
  # FLUSH PRIVILEGES turned the grant tables back on: shut down as the new account, else stop the processes
  adm=$(command -v mariadb-admin || echo mysqladmin)
  { [ $rc -eq 0 ] && runuser -u rhyper -- "$adm" --protocol=socket -urhyper shutdown 2>/dev/null; } || { pkill -x mysqld_safe; pkill -x mariadbd || pkill -x mysqld; }
  i=0; while pgrep -x mariadbd >/dev/null || pgrep -x mysqld >/dev/null; do [ $i -ge 30 ] && break; sleep 1; i=$((i + 1)); done
  systemctl start "$UNIT" || return 1
  [ $rc -eq 0 ] && my_ -e 'SELECT 1' >/dev/null 2>&1 || die "could not add rhyper@localhost"
  echo "rhyper admin access: granted via the skip-grant-tables recovery (local socket only, then restarted normally): rhyper@localhost via unix_socket"
}
case "$ACTION" in install|detect|access|service|logs|backups|upgrade|uninstall) ;; *) { command -v mariadbd || command -v mysqld; } >/dev/null && e_access ;; esac
cnf_get() { sed -n "s/^$1 *= *//p" "$CNF" 2>/dev/null; }
myport() { p=$(my_ -N -e 'SELECT @@port' 2>/dev/null); echo "${p:-3306}"; }
e_install() {
  need_apt
  if command -v mariadbd >/dev/null || command -v mysqld >/dev/null; then echo "MariaDB/MySQL already installed: $($(cli) --version)"; return 0; fi
  apt_get update && apt_get install -y curl ca-certificates || return 1
  if [ -n "$V" ]; then
    td=$(mktemp -d) || return 1
    (
      cd "$td" &&
      curl -fsSL https://r.mariadb.com/downloads/mariadb_repo_setup -o mariadb_repo_setup &&
      curl -fsSL https://r.mariadb.com/downloads/mariadb_repo_setup.sha256 -o mariadb_repo_setup.sha256 &&
      sha256sum -c mariadb_repo_setup.sha256 &&
      bash ./mariadb_repo_setup --mariadb-server-version="mariadb-$V" --skip-maxscale --skip-tools
    ); rc=$?; rm -rf "$td"; [ $rc -eq 0 ] || return 1
  fi
  apt_get install -y mariadb-server mariadb-client || return 1
  UNIT=mariadb
}
e_configure() {
  cnf
  mkdir -p "$(dirname "$CNF")"
  p=${PORT:-$(cnf_get port)}; b=$(cnf_get bind-address); m=$(cnf_get innodb_buffer_pool_size)
  case "$LISTEN" in all) b=0.0.0.0 ;; localhost) b=127.0.0.1 ;; esac
  [ -n "$MEM" ] && m="$((MEM / 2))M"
  { echo "# written by rhyper (vm_database config)"; echo "[mysqld]"; [ -n "$p" ] && echo "port = $p"; [ -n "$b" ] && echo "bind-address = $b"; [ -n "$m" ] && echo "innodb_buffer_pool_size = $m"; } > "$CNF"
  systemctl enable -q "$UNIT"; systemctl restart "$UNIT" || return 1
  PORT=$(myport) fw_open
  echo "MariaDB listening on port $(myport) (bind-address ${b:-default})"
}
e_user_set() {
  [ -n "$U" ] && [ -n "$P" ] || die "user and password are needed"
  g=; [ "$1" = admin ] && g="GRANT ALL PRIVILEGES ON *.* TO '$U'@'%' WITH GRANT OPTION;"
  my_ <<SQL && echo "user $U set"
CREATE USER IF NOT EXISTS '$U'@'%' IDENTIFIED BY '$P';
ALTER USER '$U'@'%' IDENTIFIED BY '$P';
$g
SQL
}
e_health() {
  p=$(myport)
  my_ -N -e 'SELECT 1' >/dev/null || die "health: MariaDB does not answer on its socket"
  if [ -n "$U" ] && [ -n "$P" ]; then
    r=$(MYSQL_PWD="$P" $(cli) -h 127.0.0.1 -P "$p" -u "$U" -N -e 'SELECT 1') || die "health: login as $U failed"
    MYSQL_PWD= $(cli) -h 127.0.0.1 -P "$p" -u "$U" -N -e 'SELECT 1' >/dev/null 2>&1 && die "health: $U logs in without a password"
    echo "health: ok (SELECT 1 as $U over TCP = $r; no-password login refused)"
  else echo "health: ok (answers on its socket, port $p)"; fi
}
e_databases() { my_ -N -B -e "SELECT s.schema_name, COALESCE(SUM(t.data_length + t.index_length), 0), '' FROM information_schema.schemata s LEFT JOIN information_schema.tables t ON t.table_schema = s.schema_name WHERE s.schema_name NOT IN ('information_schema', 'performance_schema', 'mysql', 'sys') GROUP BY s.schema_name ORDER BY 1" | tr '\t' '|'; }
e_db_create() {
  [ -n "$DB" ] || die "database is needed"
  my_ -e "CREATE DATABASE IF NOT EXISTS $Q$DB$Q" && echo "created database $DB"
  [ -z "$U" ] || [ "$ACTION" != install ] || my_ -e "GRANT ALL PRIVILEGES ON $Q$DB$Q.* TO '$U'@'%'"
}
e_db_drop() { my_ -e "DROP DATABASE IF EXISTS $Q$DB$Q" && echo "dropped database $DB"; }
e_users() { my_ -N -B -e "SELECT user, host FROM mysql.user ORDER BY 1" | tr '\t' '|'; }
e_user_drop() { my_ -e "DROP USER IF EXISTS '$U'@'%'" && echo "dropped user $U"; }
e_grant() {
  case "$PRIV" in read) t=SELECT ;; write) t="SELECT, INSERT, UPDATE, DELETE" ;; *) t="ALL PRIVILEGES" ;; esac
  my_ -e "GRANT $t ON $Q$DB$Q.* TO '$U'@'%'" && echo "granted $PRIV on $DB to $U"
}
e_revoke() { my_ -e "REVOKE ALL PRIVILEGES ON $Q$DB$Q.* FROM '$U'@'%'" && echo "revoked $U on $DB"; }
e_backup() {
  f=$(backup_path .sql); d=$(command -v mariadb-dump || command -v mysqldump)
  if [ "$MYU" = root ]; then "$d" --protocol=socket -uroot --single-transaction --routines "$DB" > "$f.part"; else runuser -u rhyper -- "$d" --protocol=socket -urhyper --single-transaction --routines "$DB" > "$f.part"; fi && mv -f "$f.part" "$f" && echo "$f" || { rm -f "$f.part"; return 1; }
}
# SQL from a file (restore, import) runs as root: refuse client commands that run a shell or write files, and turn
# off system where the client can
my_file() {
  t=$(mktemp); cat > "$t" || { rm -f "$t"; return 1; }
  # \! \T \P \. \e case-sensitive (dumps hold \t escapes; even backslashes like \\! are escaped literals)
  if grep -Eq '(^|[^\\])(\\\\)*\\[!TP.e]' "$t" || grep -Eiq '^[[:space:]]*(system|tee|source|pager|edit)([[:space:]]|$)' "$t"; then rm -f "$t"; die "the file holds mysql client commands (system, \\!, tee, \\T, source, pager, edit) that run programs or write files in the guest"; fi
  sc=; $(cli) --help 2>/dev/null | grep -q -- '--system-command' && sc=--skip-system-command
  my_ $sc "$@" < "$t"; rc=$?; rm -f "$t"; return $rc
}
e_restore() { my_ -e "CREATE DATABASE IF NOT EXISTS $Q$DB$Q" && my_file "$DB" < "$BK/$FILE" && echo "restored $FILE into $DB"; }
e_query() {
  o=$(mktemp); ro="SET SESSION TRANSACTION READ ONLY;"; [ "$WRITE" = 1 ] && ro=
  # system / \! run a shell, tee / \T write files, source / \. read them, pager / \P / edit / \e run programs
  if query_text | grep -Eq '(^|[^\\])(\\\\)*\\[!TP.e]'; then rm -f "$o"; die "query: mysql client commands are not allowed (they run programs or touch files in the guest); send SQL only"; fi
  no_client_cmds '^[[:space:]]*(system|tee|source|pager|edit)([[:space:]]|$)' 'mysql'
  sc=; $(cli) --help 2>/dev/null | grep -q -- '--system-command' && sc=--skip-system-command
  { echo "$ro"; query_text; } | my_ -B $sc ${DB:+-D "$DB"} > "$o" 2>&1; rc=$?
  cap "$o"; rm -f "$o"; return $rc
}
e_logs() { journalctl -u "$UNIT" -n "$LINES" --no-pager; }
e_upgrade() { need_apt; apt_get update && apt_get install -y --only-upgrade mariadb-server mariadb-client && $(cli) --version; }
e_uninstall() { need_apt; systemctl stop "$UNIT"; apt_get remove -y mariadb-server && echo "removed MariaDB; its data stays in /var/lib/mysql"; }
e_db_exists() { my_ -N -e "SELECT 1 FROM information_schema.schemata WHERE schema_name = '$DB'" | grep -q 1; }
e_import() {
  [ "$REPLACE" = 1 ] && my_ -e "DROP DATABASE IF EXISTS $Q$DB$Q"
  my_ -e "CREATE DATABASE $Q$DB$Q" || return 1
  case "$FMT" in
    sql|sql.gz|sql.zip)
      t=$(mktemp); cat_src > "$t" || { rm -f "$t"; return 1; }
      my_file "$DB" < "$t"; rc=$?; rm -f "$t"; [ $rc -eq 0 ] || return 1 ;;
    *) die "MariaDB imports .sql, .sql.gz or .zip, not $FMT" ;;
  esac
  [ -z "$U" ] || my_ -e "GRANT ALL PRIVILEGES ON $Q$DB$Q.* TO '$U'@'%'"
  echo "imported $FILE ($FMT) into $DB"
}
e_verify() {
  t=$(my_ -N -e "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = '$DB'")
  tf=$(mktemp); my_ -N -e "SELECT table_name FROM information_schema.tables WHERE table_schema = '$DB' AND table_type = 'BASE TABLE'" > "$tf" || { rm -f "$tf"; return 1; }
  r=0; while IFS= read -r x; do [ -n "$x" ] || continue; xq=$(printf %s "$x" | sed 's/`/``/g'); r=$((r + $(my_ -N -e "SELECT COUNT(*) FROM $Q$DB$Q.$Q$xq$Q"))); done < "$tf"; rm -f "$tf"
  echo "verify: $t tables, $r rows"
}

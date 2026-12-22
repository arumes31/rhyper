# rhyper database library: shared helpers. The caller sets ACTION, ENGINE and the option variables in a prelude.
export DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1
cloud-init status --wait >/dev/null 2>&1
apt_get() { apt-get -q -o DPkg::Lock::Timeout=600 "$@"; }
need_apt() { command -v apt-get >/dev/null || { echo "rhyper installs databases in Ubuntu or Debian guests (apt)"; exit 3; }; }
die() { echo "$*" >&2; exit 2; }
# opens PORT only where a firewall is already on; never turns one on
fw_open() {
  [ "$LISTEN" = localhost ] && return 0
  if command -v ufw >/dev/null && ufw status 2>/dev/null | grep -q 'Status: active'; then ufw allow "$PORT/tcp" >/dev/null && echo "ufw: opened $PORT/tcp"; fi
  if command -v firewall-cmd >/dev/null && firewall-cmd --state >/dev/null 2>&1; then firewall-cmd -q --permanent --add-port="$PORT/tcp" && firewall-cmd -q --reload && echo "firewalld: opened $PORT/tcp"; fi
  return 0
}
# SQL text from the request (base64, so it needs no quoting)
query_text() { printf %s "$Q64" | base64 -d; }
# query runs SQL only: client commands that run programs or touch files (as root in the guest) are refused
no_client_cmds() { if query_text | grep -Eiq -- "$1"; then die "query: $2 client commands are not allowed (they run programs or touch files in the guest); send SQL only"; fi; }
# name|size|mtime of the backup files
list_backups() { mkdir -p "$BK"; find "$BK" -maxdepth 1 -type f ! -name '*.part' -printf '%f|%s|%Ts\n' | sort; }
backup_path() { mkdir -p "$BK"; chmod 700 "$BK"; [ -n "$FILE" ] || FILE="${DB:-all}-$(date +%Y%m%d-%H%M%S)$1"; echo "$BK/$FILE"; }
need_file() { [ -n "$FILE" ] && [ -f "$BK/$FILE" ] || die "no backup $FILE in $BK"; }
cap() { head -n "$((ROWS + 1))" "$1" | cut -c1-4000; [ "$(wc -l < "$1")" -gt "$((ROWS + 1))" ] && echo "... (cut at $ROWS rows)"; return 0; }
# one engine's state: engine|version|port|state|datadir|unit|size_bytes
detect() {
  if command -v pg_lsclusters >/dev/null; then
    pg_lsclusters -h 2>/dev/null | while read -r v c p st o d l; do
      echo "postgresql|$v|$p|$(systemctl is-active "postgresql@$v-$c" 2>/dev/null)|$d|postgresql@$v-$c|$(du -sb "$d" 2>/dev/null | cut -f1)"
    done
  fi
  for b in mariadbd mysqld; do
    f=$(command -v $b || ls /usr/sbin/$b 2>/dev/null) || continue
    [ -n "$f" ] || continue
    v=$($f --version 2>/dev/null | grep -o '[0-9]*\.[0-9]*\.[0-9]*' | head -1)
    u=mariadb; systemctl cat mariadb >/dev/null 2>&1 || u=mysql
    p=$(ss -Hltnp 2>/dev/null | grep -E '"(mariadbd|mysqld)"' | awk '{print $4}' | sed 's/.*://' | head -1)
    [ -n "$p" ] || p=$(sed -n 's/^port *= *//p' /etc/mysql/mariadb.conf.d/99-rhyper.cnf /etc/mysql/conf.d/99-rhyper.cnf /etc/mysql/mariadb.conf.d/50-server.cnf 2>/dev/null | tail -1)
    echo "mariadb|$v|${p:-3306}|$(systemctl is-active $u 2>/dev/null)|/var/lib/mysql|$u|$(du -sb /var/lib/mysql 2>/dev/null | cut -f1)"
    break
  done
  if command -v redis-server >/dev/null; then
    v=$(redis-server --version | sed 's/.*v=\([^ ]*\).*/\1/')
    u=redis-server; systemctl cat redis-server >/dev/null 2>&1 || u=redis
    p=$(ss -Hltnp 2>/dev/null | grep '"redis-server"' | awk '{print $4}' | sed 's/.*://' | head -1)
    [ -n "$p" ] || p=$(sed -n 's/^port  *//p' /etc/redis/redis.conf 2>/dev/null | tail -1)
    echo "redis|$v|${p:-6379}|$(systemctl is-active $u 2>/dev/null)|/var/lib/redis|$u|$(du -sb /var/lib/redis 2>/dev/null | cut -f1)"
  fi
  if [ -x /opt/mssql/bin/sqlservr ]; then
    v=$(dpkg-query -W -f='${Version}' mssql-server 2>/dev/null)
    p=$(sed -n 's/^tcpport *= *//p' /var/opt/mssql/mssql.conf 2>/dev/null | head -1)
    echo "mssql|$v|${p:-1433}|$(systemctl is-active mssql-server 2>/dev/null)|/var/opt/mssql/data|mssql-server|$(du -sb /var/opt/mssql/data 2>/dev/null | cut -f1)"
  fi
}
svc() { case "$OP" in status) systemctl is-active "$UNIT" || true;; start|stop|restart) systemctl "$OP" "$UNIT" || return $?; systemctl is-active "$UNIT" || true;; *) die "op: start, stop, restart or status";; esac; }
main() {
  case "$ACTION" in
    detect) detect ;;
    access) e_access ;;
    install) e_install && { [ "$ENGINE" = redis ] || [ "$ENGINE" = mssql ] || e_access; } && e_configure && e_user_set admin && { [ -z "$DB" ] || e_db_create; } && e_health ;;
    config) e_configure && e_health ;;
    service) svc ;;
    health) e_health ;;
    databases) e_databases ;;
    create_database) e_db_create ;;
    drop_database) e_db_drop ;;
    users) e_users ;;
    create_user|set_password) e_user_set ;;
    drop_user) e_user_drop ;;
    grant) e_grant ;;
    revoke) e_revoke ;;
    backup) e_backup ;;
    backups) list_backups ;;
    restore) need_file && e_restore ;;
    import) need_file && import_guard && e_import && e_verify ;;
    verify) e_verify ;;
    query) e_query ;;
    logs) e_logs ;;
    upgrade) e_upgrade ;;
    uninstall) e_uninstall ;;
    *) die "unknown action $ACTION" ;;
  esac
}
# import source as a stream: decompressed .gz/.zip, else the file as is
cat_src() { case "$FMT" in *.gz) gunzip -c "$BK/$FILE" ;; *.zip) unzip -p "$BK/$FILE" ;; *) cat "$BK/$FILE" ;; esac; }
import_guard() {
  [ "$ENGINE" = redis ] && return 0 # Redis has numbered databases, no name: e_import guards a non-empty keyspace itself
  [ -n "$DB" ] || die "import needs database"
  if e_db_exists; then [ "$REPLACE" = 1 ] || die "database $DB exists: give replace: true (and confirm: true) to overwrite it"; fi
  return 0
}

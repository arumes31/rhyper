# PostgreSQL from the PGDG apt repository (apt.postgresql.org), one cluster per major version ("<version> main").
BK=/var/backups/rhyper/postgresql
pg_pick() {
  # the cluster: by version, else by port, else the first
  line=$(pg_lsclusters -h 2>/dev/null | awk -v v="$V" -v p="$PORT" '(v != "" && $1 == v) || (v == "" && p != "" && $3 == p) { print; exit }')
  [ -n "$line" ] || [ -n "$V" ] || line=$(pg_lsclusters -h 2>/dev/null | head -1)
  CV=$(echo "$line" | awk '{print $1}'); CN=$(echo "$line" | awk '{print $2}'); CP=$(echo "$line" | awk '{print $3}')
  UNIT="postgresql@$CV-$CN"
}
command -v pg_lsclusters >/dev/null && pg_pick
psql_() { runuser -u postgres -- psql -X -q -v ON_ERROR_STOP=1 -p "$CP" "$@"; }
# rhyper works as the postgres OS user over the local socket (peer auth)
hba_file() { f=$(ls /etc/postgresql/"$CV"/"$CN"/pg_hba.conf 2>/dev/null); [ -n "$f" ] || f=$(runuser -u postgres -- psql -X -tAc 'SHOW hba_file' -p "$CP" 2>/dev/null); echo "$f"; }
e_access() {
  h=$(hba_file); [ -n "$h" ] || die "PostgreSQL is not installed"
  if [ "$OP" = revoke ]; then
    if grep -q '# rhyper-access' "$h"; then sed -i '/# rhyper-access/d' "$h" && systemctl reload "$UNIT" && echo "rhyper admin access: removed the peer line rhyper added"
    else echo "rhyper admin access: nothing to remove (peer auth for postgres is the distro default)"; fi
    return 0
  fi
  if runuser -u postgres -- psql -X -p "$CP" -tAc 'SELECT 1' >/dev/null 2>&1; then echo "rhyper admin access: peer auth as the postgres OS user"; return 0; fi
  # a narrowly scoped line first in pg_hba.conf: only the postgres OS user, only over the local socket
  sed -i '1i local all postgres peer # rhyper-access' "$h" && systemctl reload "$UNIT" && sleep 1
  runuser -u postgres -- psql -X -p "$CP" -tAc 'SELECT 1' >/dev/null 2>&1 || die "no peer access for postgres even after adding a pg_hba line"
  echo "rhyper admin access: granted (added 'local all postgres peer' to $h)"
}
case "$ACTION" in install|detect|access|service|logs|backups|upgrade|uninstall) ;; *) [ -n "$CV" ] && e_access ;; esac
e_install() {
  need_apt
  if [ -z "$CV" ]; then
    apt_get update && apt_get install -y curl ca-certificates postgresql-common || return 1
    [ -f /etc/apt/sources.list.d/pgdg.list ] || [ -f /etc/apt/sources.list.d/pgdg.sources ] || /usr/share/postgresql-common/pgdg/apt.postgresql.org.sh -y || return 1
    # no version: the newest major PGDG ships (the postgresql metapackage)
    apt_get install -y "postgresql${V:+-$V}" || return 1
    pg_pick
    [ -n "$CV" ] || die "no PostgreSQL cluster after the install"
  else echo "PostgreSQL $CV already installed (cluster $CN, port $CP)"; fi
}
e_configure() {
  [ -n "$CV" ] || die "PostgreSQL is not installed"
  [ -n "$PORT" ] && [ "$PORT" != "$CP" ] && pg_conftool -s "$CV" "$CN" set port "$PORT"
  case "$LISTEN" in all) pg_conftool -s "$CV" "$CN" set listen_addresses '*' ;; localhost) pg_conftool -s "$CV" "$CN" set listen_addresses 'localhost' ;; esac
  [ -n "$MEM" ] && pg_conftool -s "$CV" "$CN" set shared_buffers "$((MEM / 4))MB"
  hba=$(runuser -u postgres -- psql -X -tAc 'SHOW hba_file' -p "$CP" 2>/dev/null || echo "/etc/postgresql/$CV/$CN/pg_hba.conf")
  # password (SCRAM) logins over the network; local socket logins stay peer
  grep -q '# rhyper$' "$hba" || printf 'host all all 0.0.0.0/0 scram-sha-256 # rhyper\nhost all all ::/0 scram-sha-256 # rhyper\n' >> "$hba"
  systemctl enable -q postgresql 2>/dev/null; systemctl enable -q "$UNIT" 2>/dev/null
  systemctl restart "$UNIT" || return 1
  [ -n "$PORT" ] && CP=$PORT
  PORT=$CP fw_open
  echo "PostgreSQL $CV listening on port $CP ($(runuser -u postgres -- psql -X -tAc 'SHOW listen_addresses' -p "$CP"))"
}
e_user_set() {
  [ -n "$U" ] && [ -n "$P" ] || die "user and password are needed"
  attrs=LOGIN; [ "$1" = admin ] && attrs="LOGIN SUPERUSER CREATEDB CREATEROLE"
  psql_ <<SQL
DO \$\$BEGIN IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = '$U') THEN CREATE ROLE "$U"; END IF; END\$\$;
ALTER ROLE "$U" WITH $attrs PASSWORD '$P';
SQL
  [ $? -eq 0 ] && echo "role $U set"
}
e_health() {
  runuser -u postgres -- pg_isready -q -p "$CP" || die "health: PostgreSQL is not accepting connections on $CP"
  if [ -n "$U" ] && [ -n "$P" ]; then
    r=$(PGPASSWORD="$P" psql -X -h 127.0.0.1 -p "$CP" -U "$U" -d postgres -tAc 'SELECT 1') || die "health: login as $U failed"
    PGPASSWORD= psql -X -w -h 127.0.0.1 -p "$CP" -U "$U" -d postgres -tAc 'SELECT 1' >/dev/null 2>&1 && die "health: $U logs in without a password"
    echo "health: ok (SELECT 1 as $U over TCP = $r; no-password login refused)"
  else echo "health: ok (accepting connections on $CP)"; fi
}
e_databases() { psql_ -tA -F'|' -c "SELECT datname, pg_database_size(datname), pg_get_userbyid(datdba) FROM pg_database WHERE NOT datistemplate ORDER BY 1"; }
e_db_create() {
  [ -n "$DB" ] || die "database is needed"
  psql_ -tAc "SELECT 1 FROM pg_database WHERE datname = '$DB'" | grep -q 1 && { echo "database $DB exists"; return 0; }
  psql_ -c "CREATE DATABASE \"$DB\"${U:+ OWNER \"$U\"}" && echo "created database $DB"
}
e_db_drop() { psql_ -c "DROP DATABASE IF EXISTS \"$DB\" WITH (FORCE)" && echo "dropped database $DB"; }
e_users() { psql_ -tA -F'|' -c "SELECT rolname, concat_ws(' ', CASE WHEN rolsuper THEN 'superuser' END, CASE WHEN rolcanlogin THEN 'login' END) FROM pg_roles WHERE rolname !~ '^pg_' ORDER BY 1"; }
e_user_drop() { psql_ -c "DROP ROLE IF EXISTS \"$U\"" && echo "dropped role $U"; }
e_grant() {
  case "$PRIV" in read) t=SELECT ;; write) t="SELECT, INSERT, UPDATE, DELETE" ;; *) t=ALL ;; esac
  d=CONNECT; [ "$PRIV" = all ] && d=ALL
  s=USAGE; [ "$PRIV" = all ] && s=ALL
  psql_ -c "GRANT $d ON DATABASE \"$DB\" TO \"$U\"" && psql_ -d "$DB" <<SQL && echo "granted $PRIV on $DB to $U"
GRANT $s ON SCHEMA public TO "$U";
GRANT $t ON ALL TABLES IN SCHEMA public TO "$U";
ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT $t ON TABLES TO "$U";
SQL
}
e_revoke() {
  psql_ -d "$DB" <<SQL && psql_ -c "REVOKE ALL ON DATABASE \"$DB\" FROM \"$U\"" && echo "revoked $U on $DB"
ALTER DEFAULT PRIVILEGES IN SCHEMA public REVOKE ALL ON TABLES FROM "$U";
REVOKE ALL ON ALL TABLES IN SCHEMA public FROM "$U";
REVOKE ALL ON SCHEMA public FROM "$U";
SQL
}
e_backup() { f=$(backup_path .dump); runuser -u postgres -- pg_dump -p "$CP" -Fc "$DB" > "$f.part" && mv -f "$f.part" "$f" && echo "$f" || { rm -f "$f.part"; return 1; }; }
e_restore() {
  psql_ -tAc "SELECT 1 FROM pg_database WHERE datname = '$DB'" | grep -q 1 || psql_ -c "CREATE DATABASE \"$DB\""
  runuser -u postgres -- pg_restore -p "$CP" --clean --if-exists --no-owner -d "$DB" < "$BK/$FILE" && echo "restored $FILE into $DB"
}
e_query() {
  o=$(mktemp); ro="-c default_transaction_read_only=on"; [ "$WRITE" = 1 ] && ro=
  # -c sends the text to the server as is: psql meta-commands (\! runs a shell) are not interpreted
  no_client_cmds '^[[:space:]]*\\' 'psql backslash'
  # COPY ... TO/FROM PROGRAM runs a shell as postgres: only with write
  [ "$WRITE" = 1 ] || ! query_text | grep -Eiq '(^|[^[:alnum:]_])program([^[:alnum:]_]|$)' || die "query: COPY ... PROGRAM runs a program in the guest: give write: true"
  runuser -u postgres -- env PGOPTIONS="$ro" psql -X -v ON_ERROR_STOP=1 -p "$CP" -d "${DB:-postgres}" -A -F'	' --pset footer=off -c "$(query_text)" > "$o" 2>&1; rc=$?
  cap "$o"; rm -f "$o"; return $rc
}
e_logs() { tail -n "$LINES" "/var/log/postgresql/postgresql-$CV-$CN.log" 2>/dev/null || journalctl -u "$UNIT" -n "$LINES" --no-pager; }
e_upgrade() { need_apt; apt_get update && apt_get install -y --only-upgrade "postgresql-$CV" "postgresql-client-$CV" && echo "PostgreSQL $CV: $(dpkg-query -W -f='${Version}' "postgresql-$CV")"; }
e_uninstall() { need_apt; systemctl stop "$UNIT"; apt_get remove -y "postgresql-$CV" && echo "removed PostgreSQL $CV; its data stays in /var/lib/postgresql/$CV"; }
e_db_exists() { psql_ -tAc "SELECT 1 FROM pg_database WHERE datname = '$DB'" | grep -q 1; }
e_import() {
  [ "$REPLACE" = 1 ] && psql_ -c "DROP DATABASE IF EXISTS \"$DB\" WITH (FORCE)"
  psql_ -c "CREATE DATABASE \"$DB\"${U:+ OWNER \"$U\"}" || return 1
  case "$FMT" in
    custom|tar) runuser -u postgres -- pg_restore -p "$CP" --no-owner ${U:+--role="$U"} -d "$DB" < "$BK/$FILE" || return 1 ;;
    sql|sql.gz|sql.zip)
      # psql meta-commands that run programs or touch files (\! \o \w \copy \i ...) are refused; pg_dump's own
      # (\connect, \restrict, \. after COPY data) pass. Even-numbered backslashes (\\!) are escaped literals.
      t=$(mktemp); chmod 600 "$t"; chown postgres "$t"
      cat_src > "$t" || { rm -f "$t"; return 1; }
      if grep -Eq '(^|[^\\])(\\\\)*\\(!|(o|out|w|write|g|gx|copy|i|ir|include|include_relative|setenv|e|edit|ef|ev|lo_export|lo_import)([^[:alnum:]_]|$))' "$t" || awk '{ c = tolower($0); s = p " " c; if (s ~ /(^|[^[:alnum:]_])(from|to)[[:space:]]+program([^[:alnum:]_]|$)/) f = 1; p = c } END { exit !f }' "$t"; then rm -f "$t"; die "the file holds psql meta-commands (\\!, \\o, \\copy, \\i ...) or COPY PROGRAM that run programs or touch files in the guest"; fi
      runuser -u postgres -- psql -X -q -v ON_ERROR_STOP=1 -p "$CP" -d "$DB" < "$t" >/dev/null; rc=$?; rm -f "$t"; [ $rc -eq 0 ] || return 1 ;;
    *) die "PostgreSQL imports .sql (also .gz/.zip) and pg_dump custom or tar archives, not $FMT" ;;
  esac
  [ -z "$U" ] || psql_ -d "$DB" -c "GRANT ALL ON SCHEMA public TO \"$U\"; GRANT ALL ON ALL TABLES IN SCHEMA public TO \"$U\"; GRANT ALL ON ALL SEQUENCES IN SCHEMA public TO \"$U\""
  echo "imported $FILE ($FMT) into $DB"
}
e_verify() {
  psql_ -d "$DB" -c 'ANALYZE' >/dev/null
  psql_ -d "$DB" -tA -c "SELECT 'verify: ' || count(*) || ' tables, ' || COALESCE(sum(n_live_tup), 0) || ' rows' FROM pg_stat_user_tables"
}

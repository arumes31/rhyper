# Redis from Redis's own apt repository (packages.redis.io). Its "databases" are the numbered DBs (db0, db1, ...).
# rhyper manages it as the ACL user rhyper, whose random password RHP is sealed on the host (never in the guest in clear).
BK=/var/backups/rhyper/redis
CONF=/etc/redis/redis.conf
UNIT=redis-server; systemctl cat redis-server >/dev/null 2>&1 || UNIT=redis
rport() { p=$(ss -Hltnp 2>/dev/null | grep '"redis-server"' | awk '{print $4}' | sed 's/.*://' | head -1); [ -n "$p" ] || p=$(sed -n 's/^port  *//p' "$CONF" 2>/dev/null | tail -1); echo "${p:-6379}"; }
setconf() { sed -i "/^$1 /d" "$CONF"; echo "$1 $2" >> "$CONF"; }
# R runs redis-cli as rhyper; RU/RA pick a login that works (rhyper, the caller's, requirepass, or none)
R() { if [ -n "$RA" ]; then REDISCLI_AUTH="$RA" redis-cli --no-auth-warning -p "$(rport)" ${RU:+--user "$RU"} "$@"; else redis-cli -p "$(rport)" "$@"; fi; }
# Rin: one command on redis-cli's stdin, for those holding a password (argv shows in the process list)
Rin() { printf '%s\n' "$1" | R; }
# redis-cli goes on as the default user when AUTH fails: check who we are
ok() { [ "$(R ACL WHOAMI 2>/dev/null)" = "${RU:-default}" ]; }
login() {
  RU=rhyper RA=$RHP; ok && return 0
  if [ -n "$AP" ]; then RU=${AU:-default} RA=$AP; ok && return 0; fi
  RU= RA=$(sed -n 's/^requirepass  *//p' "$CONF" 2>/dev/null | tail -1 | tr -d '"'); ok && return 0
  RU= RA=; ok && return 0
  die "cannot log in to Redis: give admin_user and admin_password once (rhyper then adds its own ACL user)"
}
e_access() {
  if [ "$OP" = revoke ]; then login; R ACL DELUSER rhyper >/dev/null; save; echo "rhyper admin access: removed (ACL user rhyper deleted)"; return 0; fi
  RU=rhyper RA=$RHP; ok && { echo "rhyper admin access: ACL user rhyper"; return 0; }
  login || return 1
  Rin "ACL SETUSER rhyper on >$RHP ~* &* +@all" | grep -qx OK || die "cannot add the ACL user rhyper"
  save; echo "rhyper admin access: granted (added ACL user rhyper)"
}
# persist ACL changes in an ACL file (redis.conf is not writable by the redis user); the first time, the current users
# move from redis.conf (user/requirepass lines) to /etc/redis/users.acl and Redis restarts
save() {
  if [ -n "$(R CONFIG GET aclfile | sed -n 2p)" ]; then R ACL SAVE >/dev/null || return 1; return 0; fi
  t=$(umask 027; mktemp /etc/redis/.users.acl.XXXXXX) || return 1
  R ACL LIST > "$t" && [ -s "$t" ] && chown redis:redis "$t" && chmod 640 "$t" && mv -f "$t" /etc/redis/users.acl || { rm -f "$t"; return 1; }
  sed -i '/^user /d; /^requirepass /d' "$CONF"; setconf aclfile /etc/redis/users.acl
  systemctl restart "$UNIT" && sleep 1 && echo "redis: ACL users now persist in /etc/redis/users.acl (restarted)"
}
case "$ACTION" in install|detect|access|service|logs|backups|upgrade|uninstall) ;; *) login && e_access ;; esac
e_install() {
  need_apt
  if command -v redis-server >/dev/null; then echo "Redis already installed: $(redis-server --version)"; return 0; fi
  [ -z "$V" ] || die "Redis installs the newest release from packages.redis.io: leave version out"
  apt_get update && apt_get install -y curl ca-certificates gpg lsb-release || return 1
  curl -fsSL https://packages.redis.io/gpg | gpg --batch --yes --dearmor -o /usr/share/keyrings/redis-archive-keyring.gpg || return 1
  echo "deb [signed-by=/usr/share/keyrings/redis-archive-keyring.gpg] https://packages.redis.io/deb $(lsb_release -cs) main" > /etc/apt/sources.list.d/redis.list
  apt_get update && apt_get install -y redis || return 1
  UNIT=redis-server
  systemctl enable -q "$UNIT"; systemctl start "$UNIT"
}
e_configure() {
  login || return 1
  e_access || return 1
  RU=rhyper RA=$RHP
  [ -n "$PORT" ] && setconf port "$PORT"
  case "$LISTEN" in all) setconf bind "0.0.0.0 -::*" ;; localhost) setconf bind "127.0.0.1 -::1" ;; esac
  setconf protected-mode yes
  [ -n "$MEM" ] && setconf maxmemory "${MEM}mb"
  systemctl enable -q "$UNIT"; systemctl restart "$UNIT" || return 1
  sleep 1; PORT=$(rport) fw_open
  echo "Redis listening on port $(rport) ($(sed -n 's/^bind  *//p' "$CONF" | tail -1))"
}
e_user_set() {
  [ -n "$U" ] && [ -n "$P" ] || die "user and password are needed"
  login || return 1
  e="ACL SETUSER for $U failed"
  if [ "$U" = default ]; then Rin "ACL SETUSER default on resetpass >$P ~* &* +@all" | grep -qx OK || die "$e"
  elif [ "$1" = admin ]; then
    Rin "ACL SETUSER $U on resetpass >$P ~* &* +@all" | grep -qx OK || die "$e"
    # no anonymous logins: the default user gets the same password (requirepass)
    Rin "ACL SETUSER default on resetpass >$P" | grep -qx OK || die "ACL SETUSER for default failed"
  else Rin "ACL SETUSER $U on resetpass >$P" | grep -qx OK || die "$e"; fi
  save; echo "user $U set"
}
e_health() {
  login || return 1
  [ "$(R PING)" = PONG ] || die "health: no PONG"
  if [ -n "$U" ] && [ -n "$P" ]; then
    r=$(REDISCLI_AUTH="$P" redis-cli --no-auth-warning -h 127.0.0.1 -p "$(rport)" --user "$U" PING)
    [ "$r" = PONG ] || die "health: login as $U failed ($r)"
    redis-cli -h 127.0.0.1 -p "$(rport)" GET x 2>&1 | grep -q NOAUTH || die "health: Redis answers without a password"
    echo "health: ok (PING as $U = $r; no-password command refused)"
  else echo "health: ok (PING = PONG)"; fi
}
e_databases() { n=$(R CONFIG GET databases | sed -n 2p); R INFO keyspace | tr -d '\r' | sed -n 's/^db\([0-9]*\):keys=\([0-9]*\).*/db\1|\2|keys/p'; echo "(of ${n:-16} numbered databases)" >&2; }
e_db_create() { echo "Redis databases are numbered (db0-db15) and always exist"; }
e_db_drop() { [ -n "$DB" ] || die "database is needed"; n=${DB#db}; R -n "$n" FLUSHDB && echo "flushed $DB"; }
e_users() { R ACL LIST | awk '{print $2 "|" $3}'; }
e_user_drop() { login && R ACL DELUSER "$U" >/dev/null && save && echo "dropped user $U"; }
e_grant() {
  case "$PRIV" in read) c="-@all +@read +@connection" ;; *) c="+@all" ;; esac
  # shellcheck disable=SC2086
  R ACL SETUSER "$U" on '~*' '&*' $c >/dev/null && save && echo "granted $PRIV to $U (Redis ACLs cover every numbered database)"
}
e_revoke() { R ACL SETUSER "$U" -@all >/dev/null && save && echo "revoked all commands of $U"; }
e_backup() {
  f=$(backup_path .rdb)
  case "$(R BGSAVE)" in *"Background saving"*) ;; *) die "BGSAVE failed" ;; esac
  i=0; while :; do
    info=$(R INFO persistence | tr -d '\r')
    printf '%s\n' "$info" | grep -q '^rdb_bgsave_in_progress:0$' && break
    i=$((i + 1)); [ $i -lt 600 ] || die "BGSAVE timed out"
    sleep 1
  done
  printf '%s\n' "$info" | grep -q '^rdb_last_bgsave_status:ok$' || die "BGSAVE failed"
  cp "$(R CONFIG GET dir | sed -n 2p)/$(R CONFIG GET dbfilename | sed -n 2p)" "$f" && echo "$f"
}
e_restore() {
  d=$(R CONFIG GET dir | sed -n 2p); n=$(R CONFIG GET dbfilename | sed -n 2p)
  [ -n "$d" ] && [ -n "$n" ] || die "cannot determine Redis dir/dbfilename"
  [ "$(R CONFIG GET appendonly | sed -n 2p)" = yes ] && die "appendonly is on: Redis would load the AOF, not the backup"
  systemctl stop "$UNIT" && install -o redis -g redis -m 660 "$BK/$FILE" "$d/$n" && systemctl start "$UNIT" && echo "restored $FILE"
}
e_query() {
  o=$(mktemp)
  if [ "$WRITE" != 1 ]; then
    bad=$(query_text | tr -d '\r' | while read -r c rest || [ -n "$c" ]; do
      case "$(echo "$c" | tr a-z A-Z)" in ''|GET|MGET|EXISTS|TYPE|TTL|PTTL|KEYS|SCAN|DBSIZE|INFO|PING|HGET|HGETALL|HKEYS|HLEN|LRANGE|LLEN|SMEMBERS|SCARD|ZRANGE|ZCARD|STRLEN|XLEN|XRANGE|MEMORY|OBJECT|TIME|ECHO) ;; *) echo "$c" ;; esac
    done | head -1)
    [ -z "$bad" ] || { rm -f "$o"; die "$bad is not a read-only command: give write: true"; }
  fi
  query_text | R -n "$(n=${DB#db}; echo ${n:-0})" > "$o" 2>&1; rc=$?
  cap "$o"; rm -f "$o"; return $rc
}
e_logs() { tail -n "$LINES" /var/log/redis/redis-server.log 2>/dev/null || journalctl -u "$UNIT" -n "$LINES" --no-pager; }
e_upgrade() { need_apt; apt_get update && apt_get install -y --only-upgrade redis redis-server redis-tools && redis-server --version; }
e_uninstall() { need_apt; systemctl stop "$UNIT"; apt_get remove -y redis redis-server && echo "removed Redis; its data stays in /var/lib/redis"; }
e_db_exists() { [ "$(R -n "$(n=${DB#db}; echo ${n:-0})" DBSIZE)" -gt 0 ] 2>/dev/null; }
e_import() {
  case "$FMT" in
    rdb) # a snapshot replaces every numbered database, not only the target; no answer must not pass as "empty"
      R INFO keyspace | grep -q '^# Keyspace' || die "cannot read Redis's keyspace (INFO keyspace failed)"
      [ "$REPLACE" = 1 ] || ! R INFO keyspace | grep -q '^db' || die "an RDB snapshot replaces every Redis database and some hold keys: give replace: true and confirm: true"
      e_restore || return 1; sleep 1 ;;
    aof|aof.gz) k=$(R -n "$(n=${DB#db}; echo ${n:-0})" DBSIZE | tr -d '\r')
      case "$k" in ''|*[!0-9]*) die "cannot read the target database's size (DBSIZE failed)" ;; esac
      [ "$REPLACE" = 1 ] || [ "$k" = 0 ] || die "the target database holds $k keys: give replace: true and confirm: true"
      [ "$REPLACE" = 1 ] && R -n "$(n=${DB#db}; echo ${n:-0})" FLUSHDB >/dev/null
      # an AOF is Redis commands in RESP: stage first so decompression errors are not lost in a pipe
      t=$(mktemp); cat_src > "$t" || { rm -f "$t"; return 1; }
      R -n "$(n=${DB#db}; echo ${n:-0})" --pipe < "$t"; rc=$?; rm -f "$t"; [ $rc -eq 0 ] || return 1 ;;
    *) die "Redis imports an RDB snapshot or an AOF, not $FMT" ;;
  esac
  echo "imported $FILE ($FMT)"
}
e_verify() { for n in $(R INFO keyspace | tr -d '\r' | sed -n 's/^db\([0-9]*\):.*/\1/p'); do echo "verify: db$n DBSIZE $(R -n "$n" DBSIZE)"; done; echo "verify: done"; }

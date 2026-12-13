# Databases in VMs

rhyper runs database servers **inside VMs**, never on the host. The `vm_database` MCP tool and the desktop app's
**Databases** view install, detect and manage them through the guest agent (signed requests over the VM's serial
port; no SSH, no open management port). `vm_databases` lists every server it found.

| Engine | Linux guests (Ubuntu, Debian) | Windows guests | Default port |
|---|---|---|---|
| PostgreSQL | PGDG repository (`apt.postgresql.org`); default: the newest major PGDG ships, `version` picks one | not managed | 5432 |
| MariaDB | the distro's packages; `version` (e.g. `11.4`) uses MariaDB's repository (`mariadb_repo_setup`) | not managed | 3306 |
| Redis | `packages.redis.io` (newest release only) | not managed | 6379 |
| SQL Server | `packages.microsoft.com`: 2022 on Ubuntu 22.04, 2025 on Ubuntu 24.04 | SQL Server 2025 (Enterprise Developer or Express) from Microsoft's bootstrapper | 1433 |

Fedora and Rocky guests are not supported yet; PostgreSQL, MariaDB and Redis on Windows are detected but not
managed: run them in a Linux VM.

## Licences

- **SQL Server Developer** (the default) is free for **development and test only**, never production. On SQL
  Server 2025 it maps to Enterprise Developer (`edition: standard_developer` gives Standard Developer).
- **SQL Server Express** is free for production with limits: 10 GB per database and capped memory and cores
  (see Microsoft's editions page for the current figures).
- Standard or Enterprise: give your own `product_key`.
- Installing SQL Server (and `mssql-tools18` for `sqlcmd`) needs `accept_eula: true`; rhyper refuses otherwise.
- PostgreSQL (PostgreSQL License), MariaDB (GPL v2) and Redis (RSALv2/SSPLv1/AGPLv3 since Redis 8) are installed
  as their vendors ship them.

## Security defaults

- **Passwords** go only into the signed agent request. They are never written to `vm.json`, logs or the host's
  disk, and are masked (`********`) in what the tool returns. The agent hands the script to the guest's shell on
  stdin (op `exec_stdin`), so passwords never show in the guest's process list; agents older than this refuse the
  op and rhyper asks you to update them with `vm_agent_install`. Inside the script, tools get passwords through the
  environment (`PGPASSWORD`, `MYSQL_PWD`, `REDISCLI_AUTH`, `SQLCMDPASSWORD`) or stdin (SQL with `PASSWORD`, Redis
  `ACL SETUSER`), never as arguments. Every password (`password`, `admin_password`) is 8-128 printable ASCII
  characters without spaces, quotes, `\`, `` ` `` or `$`: PowerShell also ends a quoted string at the typographic
  quotes U+2018-U+201B, so nothing outside ASCII is accepted. SQL Server also applies its password policy (three of
  upper, lower, digit, symbol; not containing the login name).
- **Authentication is always on**: PostgreSQL adds `scram-sha-256` lines for network logins (local socket logins
  stay `peer`), MariaDB users need a password over TCP, Redis gets a default-user password (requirepass) and ACL
  users with `protected-mode yes`, SQL Server uses SQL logins. Every install ends with a health check over TCP with
  the password **and** a check that a login without one is refused.
- **Listening**: `listen: all` (default, needed for port forwards) or `localhost`. The engine's port is opened in
  ufw, firewalld or Windows Firewall only when that firewall is already on; rhyper never turns one on.
- **Services** start at boot.
- TLS is not set up; use the VM's NAT and port forwards, or a private switch.

### rhyper's own admin access

rhyper manages servers with no password prompt by getting admin access through the guest agent (root or SYSTEM),
and reports how in the result's `access` lines (the UI shows them too):

| Engine | Access |
|---|---|
| PostgreSQL | peer auth as the `postgres` OS user over the local socket; if `pg_hba.conf` has no such line, one narrowly scoped line (`local all postgres peer`) is added first and the server reloaded |
| MariaDB/MySQL | `root` over unix_socket (Debian/Ubuntu default); else an account `rhyper@localhost IDENTIFIED VIA unix_socket` for an OS user `rhyper`, added with `admin_user`/`admin_password` or, when nothing else works, MariaDB's documented recovery (restart with `--skip-grant-tables --skip-networking`, add the account, restart normally; reported) |
| Redis | an ACL user `rhyper` with a random password **sealed with DPAPI in the VM's folder on the host that owns the VM** (`db-redis.key`, like `agent.key`); bootstrapped with requirepass read from `redis.conf`, or `admin_user`/`admin_password` once. ACL users then persist in `/etc/redis/users.acl` |
| SQL Server (Linux) | a SQL login `rhyper` (sysadmin) with a sealed random password (`db-mssql.key`); bootstrapped with `admin_user`/`admin_password` once, or `reset_sa: true` (Microsoft's `mssql-conf set-sa-password`, which sets sa to rhyper's secret; reported) |
| SQL Server (Windows) | Windows auth as `NT AUTHORITY\SYSTEM`; when SYSTEM is not sysadmin, Microsoft's single-user-mode recovery (`net start MSSQLSERVER /mSQLCMD`, add SYSTEM to sysadmin, restart; reported) |

`action: access, op: revoke` removes what rhyper added (the pg_hba line, `rhyper@localhost`, the ACL user or SQL
login, SYSTEM's sysadmin membership) and deletes the sealed secret.

## Actions

| Action | What it does |
|---|---|
| `install` | packages, config, admin `user`/`password` (default user: `rhyper_admin`; Redis `default`; SQL Server `sa`), optional `database`, health check. Idempotent |
| `detect` / `vm_databases` | engines found by units/services, binaries and listening ports: version, port, state, data folder, size, host forward. Cached, refreshed in the background; `rescan: true` scans now |
| `service` | `op`: start, stop, restart, status |
| `health` | `SELECT 1` / `PING` (with `user`/`password`: over TCP as that user) |
| `databases`, `create_database`, `drop_database` | Redis: the numbered databases (`db0`...), drop flushes one. Drop needs `confirm: true` |
| `users`, `create_user`, `set_password`, `drop_user`, `grant`, `revoke` | `privileges`: read, write or all on `database` |
| `backup`, `backups`, `restore` | files in the guest: `/var/backups/rhyper/<engine>`, `/var/opt/mssql/backup`, `C:\rhyper\db-backups`. Restore needs `confirm: true` |
| `download`, `upload` | a backup file to or from the host (`host_path`, up to 24 MB through the agent). Never a path in the VM store or the `vm_dir` host setting; download only creates a new file |
| `import` | from a guest file, a host file (`host_path`) or a URL; see below. Background job: `import_status` |
| `copy` | backup here, import into `target_vm` (same host) as `target_database` |
| `query` | `sql` (Redis: commands one per line), `max_rows`; read-only unless `write: true` (a read-only transaction or a rolled-back one: a guard against mistakes, not a security boundary). SQL only: client commands that run programs or touch files are refused (psql `\` meta-commands, mysql `system`/`\!`/`tee`/`source`/`pager`, sqlcmd `!!` and `:` commands; sqlcmd runs with `-X -x`, so `$(...)` variables are not substituted). PostgreSQL `COPY ... PROGRAM` runs a program and needs `write: true` |
| `config` | `port`, `listen`, `memory_mb`; `forward: add/remove` with `host_port` changes the VM's port forward (VM stopped) |
| `logs` | the engine log's tail (`lines`) |
| `upgrade` | the newest packages of the installed major version (Linux) |
| `uninstall` | removes the packages (`confirm: true`); data folders stay |

### Imports

| Engine | Formats |
|---|---|
| PostgreSQL | plain `.sql` (psql), `pg_dump` custom or tar (`pg_restore --no-owner`) |
| MariaDB/MySQL | `.sql` |
| Redis | RDB (service stopped, `dump.rdb` replaced, started; it replaces every numbered database, so it needs `replace` and `confirm` when any holds keys) or AOF (replayed with `redis-cli --pipe`) |
| SQL Server | `.bak` (`RESTORE FILELISTONLY`, then `RESTORE ... WITH MOVE` to the instance's data and log folders) or a `.sql` script; `.bacpac` needs sqlpackage and is refused |

`.gz` and `.zip` are unpacked. The format comes from the file name and its first bytes. The target database is
created; an existing one is refused unless `replace: true` and `confirm: true`. `user` becomes its owner or gets
full rights. A `.sql` file runs SQL only: client commands that run programs or write files (psql `\!`, `\o`, `\copy`, `\i`; mysql `system`, `\!`, `tee`; sqlcmd `!!`, `:r`, `:out`) are refused, MariaDB runs it with `--skip-system-command` where the client has it and sqlcmd with `-X -x`. Afterwards rhyper verifies: tables and rows (PostgreSQL, MariaDB, SQL Server) or `DBSIZE` (Redis).
pg_dump archives restore into the same or a newer PostgreSQL major only.

## Port forwards

Port forwards are VM settings that apply when the VM starts, so a running VM cannot get one. Either create the VM
with them, or stop it and use `config` with `forward: add`.

## Examples

A new database VM, in two calls:

```json
{ "name": "vm_install_linux", "arguments": { "name": "pg1", "image": "C:\\images\\noble-server-cloudimg-amd64.img",
  "password": "Vm-pass-1234", "memory_mb": 4096, "network": true, "port_forwards": ["tcp::15432-:5432"] } }
{ "name": "vm_database", "arguments": { "name": "pg1", "action": "install", "engine": "postgresql",
  "user": "app", "password": "App-pass-1234", "database": "shop" } }
```

Then from the host: `psql -h 127.0.0.1 -p 15432 -U app shop`.

SQL Server Developer on Ubuntu 24.04 (2025), and an import of a `.bak` from the host:

```json
{ "name": "vm_database", "arguments": { "name": "sql1", "action": "install", "engine": "mssql",
  "password": "Sa-Pass-12345", "accept_eula": true } }
{ "name": "vm_database", "arguments": { "name": "sql1", "action": "import", "engine": "mssql",
  "database": "parts", "host_path": "C:\\dumps\\parts.bak" } }
{ "name": "vm_database", "arguments": { "name": "sql1", "action": "import_status", "engine": "mssql" } }
```

A database on a node: add `"node": "<node>"` to any call; the node's daemon runs it and keeps the sealed secrets.
Host paths there must be inside that node's store or its `remote_roots`.

## Desktop app

**Databases** lists every server on this computer and its nodes (Rescan scans now). Selecting one shows its
actions: start/stop/restart, health, databases (backup, copy, drop), users (password, grant, revoke, drop), backups
(restore, download), new user, config, host forward, upgrade, uninstall, remove rhyper access, and a query box.
**New database…** and **Import…** pick the target from a list grouped by node and VM: an existing server, a new
server on a running VM, or a new Ubuntu 24.04 VM (cloud image) created first. A running VM's menu in Machines has
**Add database…**. A new Windows Server VM for SQL Server is made with the New VM wizard first.

## Tests

- Unit tests (`cargo test --lib database`): argument validation, EULA and confirm gating, port defaults, no
  password in the generated scripts beyond its one prelude assignment, import format detection, detection parsing.
- `cargo test --test mcp_e2e databases -- --ignored --nocapture` (needs Docker and
  `%TEMP%\rhyper-linux-guest\noble.img`): two Ubuntu 24.04 VMs in a temp store; all four engines installed and
  reached from the host through port forwards with the official client images; management of PostgreSQL and SQL
  Server; imports of a PostgreSQL `.sql`, a MariaDB `.sql.gz` and a SQL Server `.bak` into a new server; PostgreSQL
  and MariaDB installed by hand detected and managed without a password; a SQL Server copy between the VMs.
- `ui/tests/uitest-databases.mjs`: the view, a server's actions, New database and Import dialogs.

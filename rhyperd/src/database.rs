//! Databases inside VMs (vm_database, vm_databases): PostgreSQL, MariaDB, Redis and SQL Server, installed,
//! detected and managed through the guest agent. Scripts live in src/db; the host sends one per call with a prelude
//! of validated option variables. Passwords travel only in the signed agent request: they are never stored in
//! vm.json or logs, and are masked in what the tool returns. rhyper's own admin logins for Redis and SQL Server on
//! Linux use a random password sealed (DPAPI) in the VM's folder, like agent.key.

use crate::vm::Store;
use base64::Engine;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const COMMON: &str = include_str!("db/common.sh");
const WINDOWS: &str = include_str!("db/mssql.ps1");
pub const ENGINES: [&str; 4] = ["postgresql", "mariadb", "redis", "mssql"];
const ACTIONS: [&str; 26] = ["import", "import_status", "copy", "verify", "install", "detect", "access", "config", "service", "health", "databases", "create_database", "drop_database", "users", "create_user", "set_password", "drop_user", "grant", "revoke", "backup", "backups", "restore", "download", "upload", "query", "logs"];
const MORE: [&str; 2] = ["upgrade", "uninstall"];
/// Actions that destroy data or access: they need confirm: true.
const CONFIRM: [&str; 4] = ["drop_database", "drop_user", "restore", "uninstall"];
/// Background imports and copies per "vm/engine": (done, ok, message).
static IMPORTS: Mutex<Option<HashMap<String, (bool, bool, Value)>>> = Mutex::new(None);

/// An import file's format from its name and first 512 bytes: custom, tar (pg_dump), rdb, aof, bak, sql, with .gz or .zip.
pub(crate) fn detect_format(name: &str, magic: &[u8]) -> Result<String, String> {
    let n = name.to_ascii_lowercase();
    if n.ends_with(".bacpac") { return Err(".bacpac needs sqlpackage, which rhyper does not install: export a .bak or a .sql script".into()); }
    let inner = |n: &str| if n.ends_with(".aof") { "aof" } else { "sql" };
    Ok(if magic.starts_with(b"PGDMP") { "custom".into() }
    else if magic.len() > 262 && &magic[257..262] == b"ustar" { "tar".into() }
    else if magic.starts_with(&[0x1f, 0x8b]) { format!("{}.gz", inner(n.trim_end_matches(".gz"))) }
    else if magic.starts_with(b"PK\x03\x04") { "sql.zip".into() }
    else if magic.starts_with(b"TAPE") { "bak".into() }
    else if n.ends_with(".aof") || magic.starts_with(b"*") { "aof".into() }
    else if magic.starts_with(b"REDIS") || n.ends_with(".rdb") { "rdb".into() }
    else if n.ends_with(".bak") { "bak".into() }
    else if {
        if magic.is_empty() { false }
        else {
            let sample = &magic[..magic.len().min(512)];
            let utf8_ok = match std::str::from_utf8(sample) {
                Ok(_) => true,
                Err(e) => e.error_len().is_none(), // truncated trailing multi-byte char at byte 512 is fine
            };
            utf8_ok && sample.iter().all(|&b| b >= 0x20 || b >= 0x80 || b"\t\r\n".contains(&b))
        }
    } || magic.starts_with(&[0xef, 0xbb, 0xbf]) { "sql".into() }
    else { return Err(format!("{name}: unknown format (PostgreSQL .sql/custom/tar, MariaDB .sql, Redis .rdb/.aof, SQL Server .bak/.sql; .gz or .zip)")); })
}

fn engine_lib(e: &str) -> &'static str {
    match e {
        "postgresql" => include_str!("db/postgresql.sh"),
        "mariadb" => include_str!("db/mariadb.sh"),
        "redis" => include_str!("db/redis.sh"),
        _ => include_str!("db/mssql.sh"),
    }
}

pub fn default_port(e: &str) -> u16 { match e { "postgresql" => 5432, "mariadb" => 3306, "redis" => 6379, _ => 1433 } }

/// Guest folder of an engine's backups (as the scripts' BK).
fn backup_dir(e: &str, windows: bool) -> &'static str {
    if windows { return r"C:\rhyper\db-backups"; }
    match e { "postgresql" => "/var/backups/rhyper/postgresql", "mariadb" => "/var/backups/rhyper/mariadb", "redis" => "/var/backups/rhyper/redis", _ => "/var/opt/mssql/backup" }
}

pub fn tools(name: &Value) -> Value {
    let s = |d: &str| json!({ "type": "string", "description": d });
    let all: Vec<&str> = ACTIONS.iter().chain(MORE.iter()).copied().collect();
    json!([
        { "name": "vm_database", "description": "Install, detect and manage a database engine in a running VM through the guest agent: PostgreSQL (PGDG repo), MariaDB (distro or MariaDB's repo), Redis (packages.redis.io) and SQL Server (packages.microsoft.com on Ubuntu 22.04/24.04; Microsoft's signed installer on Windows guests, which support SQL Server only). Linux guests: Ubuntu or Debian. Every action is idempotent where it can be. rhyper gets admin access by itself (peer auth as postgres, MariaDB root or rhyper@localhost over unix_socket, an ACL user / SQL login rhyper whose random password is sealed on the host, SYSTEM on Windows) and reports how in `access`; action access with op revoke removes it. Passwords go only into the signed agent request, are never stored or logged and are masked in results. install: packages, config (service at boot, listen address, port, firewall port when ufw/firewalld/Windows Firewall is on), the admin user, an optional database, and a health check over TCP with the password (plus a refused no-password login). SQL Server needs accept_eula: true. Port forwards to the host are VM settings that apply at start: config with forward add/remove changes them while the VM is stopped. drop_database, drop_user, restore and uninstall need confirm: true. query is read-only unless write: true (a guard against mistakes, not a security boundary). import loads a file from the guest backup folder (file), the host (host_path, uploaded) or a URL into database: PostgreSQL .sql and pg_dump custom/tar, MariaDB .sql, Redis RDB/AOF, SQL Server .bak (RESTORE WITH MOVE) or .sql; .gz and .zip unpacked; format detected from name and content; then verified (tables/rows, DBSIZE). copy backs a database up and imports it into target_vm on the same host. import and copy run in the background: poll import_status. A new server: vm_install_linux (Ubuntu 24.04 cloud image, with network and port_forwards) and then install here.",
          "inputSchema": { "type": "object", "required": ["name", "action"], "properties": { "name": name,
            "action": { "type": "string", "enum": all },
            "engine": { "type": "string", "enum": ENGINES, "description": "Needed by every action but detect" },
            "version": s("install: PostgreSQL major (default: newest PGDG), MariaDB series like 11.4 (default: the distro's), SQL Server 2022 or 2025 (default: what Microsoft ships for the Ubuntu release); Redis: newest only"),
            "edition": { "type": "string", "enum": ["developer", "express", "evaluation", "standard_developer", "enterprise_developer"], "default": "developer", "description": "SQL Server edition. Developer is free for development and test only; Express is free with limits (10 GB per database, limited memory and cores)" },
            "product_key": s("SQL Server product key (Standard/Enterprise) instead of a free edition: XXXXX-XXXXX-XXXXX-XXXXX-XXXXX"),
            "accept_eula": { "type": "boolean", "description": "SQL Server install: you accept Microsoft's licence terms (also for mssql-tools18). Refused without it" },
            "user": s("install: admin user (default postgres-style: rhyper_admin; SQL Server: sa). create_user, set_password, drop_user, grant, revoke: the user"),
            "password": s("Password of user (install, create_user, set_password): 8-128 printable ASCII characters without spaces, quotes, \\, ` or $. Never stored"),
            "admin_user": s("An existing admin login, once, when rhyper cannot get access by itself (Redis without readable requirepass, SQL Server on Linux)"),
            "admin_password": s("Its password; used for this call only"),
            "reset_sa": { "type": "boolean", "description": "SQL Server on Linux, access: reset the sa password (mssql-conf set-sa-password, service restart) to rhyper's sealed secret when no login is known" },
            "database": s("Database name (Redis: db0-db15). install: an initial database"),
            "privileges": { "type": "string", "enum": ["read", "write", "all"], "default": "all", "description": "grant" },
            "listen": { "type": "string", "enum": ["all", "localhost"], "description": "install default: all (needed for port forwards); config: change it" },
            "port": { "type": "integer", "description": "Engine port; default 5432, 3306, 6379 or 1433" },
            "host_port": { "type": "integer", "description": "install: report the forward to this host port; config with forward: add or remove tcp::<host_port>-:<port>" },
            "forward": { "type": "string", "enum": ["add", "remove"], "description": "config: change the VM's port forward (VM stopped)" },
            "memory_mb": { "type": "integer", "description": "Memory hint: PostgreSQL shared_buffers 1/4, MariaDB buffer pool 1/2, Redis maxmemory, SQL Server memory limit" },
            "op": { "type": "string", "enum": ["start", "stop", "restart", "status", "grant", "revoke"], "description": "service: start, stop, restart or status; access: grant (default) or revoke" },
            "file": s("Backup file name in the guest's backup folder (backup: default <database>-<time>; restore, download, upload)"),
            "host_path": s("download/upload: a file on the host running the VM"),
            "sql": s("query: SQL (Redis: commands, one per line)"),
            "write": { "type": "boolean", "description": "query: allow writes" },
            "max_rows": { "type": "integer", "default": 200, "description": "query: rows returned (max 10000)" },
            "lines": { "type": "integer", "default": 100, "description": "logs: lines" },
            "confirm": { "type": "boolean", "description": "Needed by drop_database, drop_user, restore, uninstall and replace" },
            "url": s("import: an http(s) URL the guest downloads into its backup folder"),
            "replace": { "type": "boolean", "description": "import: overwrite an existing database (with confirm: true); otherwise import refuses one" },
            "target_vm": s("copy: the VM (on the same host) that gets the database; the same engine must run there"),
            "target_database": s("copy: the database name there (default: database)"),
            "wait": { "type": "boolean", "description": "import, copy: wait for the end instead of running in the background (then poll import_status)" },
            "timeout_s": { "type": "integer", "default": 3600 } } } },
        { "name": "vm_databases", "description": "Databases found in running VMs with a guest agent (installed by rhyper or not): engine, version, port, service state, data folder, unit, size and the host port forward. Results are cached and refreshed in the background (so listing never waits on guests); rescan: true scans now. name: one VM.",
          "inputSchema": { "type": "object", "properties": { "name": name, "rescan": { "type": "boolean" } } } }
    ])
}

fn ident(k: &str, v: &str) -> Result<(), String> {
    let ok = !v.is_empty() && v.len() <= 63 && v.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if ok { Ok(()) } else { Err(format!("{k}: letters, digits and _, starting with a letter or _, at most 63")) }
}

/// A password rhyper puts into SQL: printable ASCII without what would need quoting.
fn password(k: &str, v: &str) -> Result<(), String> {
    let ok = (8..=128).contains(&v.len()) && v.chars().all(|c| c.is_ascii_graphic() && !"'\"\\`$".contains(c));
    if ok { Ok(()) } else { Err(format!("{k}: 8-128 printable ASCII characters without spaces, quotes, \\, ` or $")) }
}

/// The option variables, validated; values never contain a single quote.
pub(crate) fn vars(a: &Value, windows: bool) -> Result<Vec<(&'static str, String)>, String> {
    let s = |k: &str| a.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
    let b = |k: &str| a.get(k).and_then(Value::as_bool).unwrap_or(false);
    let action = s("action").ok_or("missing argument: action")?;
    if !ACTIONS.contains(&action.as_str()) && !MORE.contains(&action.as_str()) { return Err(format!("unknown action {action}")); }
    let engine = s("engine").unwrap_or_default();
    if action != "detect" && !ENGINES.contains(&engine.as_str()) { return Err(format!("engine: one of {}", ENGINES.join(", "))); }
    if windows && action != "detect" && engine != "mssql" { return Err("Windows guests: rhyper manages SQL Server only; run PostgreSQL, MariaDB and Redis in a Linux VM".into()); }
    if CONFIRM.contains(&action.as_str()) && !b("confirm") { return Err(format!("{action} needs confirm: true")); }
    if action == "install" && engine == "mssql" && !b("accept_eula") { return Err("SQL Server: accept Microsoft's licence terms with accept_eula: true (Developer edition is for development and test only)".into()); }
    let mut v: Vec<(&str, String)> = vec![("ACTION", action.clone()), ("ENGINE", engine.clone())];
    let mut user = s("user");
    if action == "install" && user.is_none() { user = Some(if engine == "mssql" { "sa" } else if engine == "redis" { "default" } else { "rhyper_admin" }.into()); }
    if let Some(u) = &user { ident("user", u)?; v.push(("U", u.clone())); }
    if let Some(u) = s("admin_user") { ident("admin_user", &u)?; v.push(("AU", u)); }
    match s("password") {
        Some(p) => { password("password", &p)?; v.push(("P", p)); }
        None if matches!(action.as_str(), "install" | "create_user" | "set_password") => return Err(format!("{action} needs password")),
        None => {}
    }
    if let Some(p) = s("admin_password") {
        password("admin_password", &p)?;
        v.push(("AP", p));
    }
    if let Some(d) = s("database") {
        ident("database", &d)?;
        // redis-cli reads any other name as 0: "drop_database cache" would flush db0
        if engine == "redis" && !d.strip_prefix("db").and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| n < 16 && d == format!("db{n}")) { return Err("database: Redis databases are db0 to db15".into()); }
        v.push(("DB", d));
    }
    else if action == "drop_database" || (matches!(action.as_str(), "create_database" | "grant" | "revoke" | "backup" | "restore" | "import" | "copy" | "verify") && engine != "redis") { return Err(format!("{action} needs database")); }
    if matches!(action.as_str(), "drop_user" | "grant" | "revoke") && user.is_none() { return Err(format!("{action} needs user")); }
    if let Some(x) = s("version") {
        if x.len() > 12 || !x.chars().all(|c| c.is_ascii_digit() || c == '.') { return Err("version: digits and dots, like 17 or 11.4".into()); }
        v.push(("V", x));
    }
    let key = s("product_key");
    if let Some(k) = &key {
        let ok = k.len() == 29 && k.split('-').count() == 5 && k.split('-').all(|p| p.len() == 5 && p.chars().all(|c| c.is_ascii_alphanumeric()));
        if !ok { return Err("product_key: XXXXX-XXXXX-XXXXX-XXXXX-XXXXX".into()); }
    }
    let ed = match s("edition").as_deref().unwrap_or("developer") {
        "developer" => "Developer", "express" => "Express", "evaluation" => "Evaluation", "standard_developer" => "StandardDeveloper", "enterprise_developer" => "EnterpriseDeveloper",
        e => return Err(format!("edition {e}: developer, express, evaluation, standard_developer or enterprise_developer")),
    };
    v.push(("EDITION", if windows { ed.to_string() } else { key.clone().unwrap_or_else(|| ed.into()) }));
    if let Some(k) = key { v.push(("PRODUCT_KEY", k)); }
    if b("accept_eula") { v.push(("ACCEPT_EULA", "1".into())); }
    let num = |k: &str, lo: u64, hi: u64| -> Result<Option<u64>, String> {
        match a.get(k) { None | Some(Value::Null) => Ok(None), Some(x) => x.as_u64().filter(|n| (lo..=hi).contains(n)).map(Some).ok_or(format!("{k}: {lo}-{hi}")) }
    };
    if let Some(p) = num("port", 1, 65535)? { v.push(("PORT", p.to_string())); }
    else if action == "install" { v.push(("PORT", default_port(&engine).to_string())); }
    if let Some(m) = num("memory_mb", 64, 1_048_576)? { v.push(("MEM", m.to_string())); }
    match s("listen").as_deref() {
        None if action == "install" => v.push(("LISTEN", "all".into())),
        None => {}
        Some(l @ ("all" | "localhost")) => v.push(("LISTEN", l.into())),
        Some(l) => return Err(format!("listen {l}: all or localhost")),
    }
    let op = s("op").unwrap_or_else(|| if action == "service" { "status".into() } else { "grant".into() });
    let ok_op = if action == "service" { ["start", "stop", "restart", "status"].contains(&op.as_str()) } else { ["grant", "revoke"].contains(&op.as_str()) };
    if !ok_op { return Err(format!("op {op}: service takes start, stop, restart or status; access takes grant or revoke")); }
    v.push(("OP", op));
    let privs = s("privileges").unwrap_or("all".into());
    if !["read", "write", "all"].contains(&privs.as_str()) { return Err("privileges: read, write or all".into()); }
    v.push(("PRIV", privs));
    if let Some(f) = s("file") {
        if f.len() > 128 || f.starts_with('.') || !f.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) { return Err("file: a file name of letters, digits, '.', '_' or '-'".into()); }
        v.push(("FILE", f));
    } else if matches!(action.as_str(), "restore" | "download" | "upload") { return Err(format!("{action} needs file")); }
    if action == "query" {
        let q = s("sql").ok_or("query needs sql")?;
        v.push(("Q64", base64::engine::general_purpose::STANDARD.encode(q)));
    }
    v.push(("WRITE", if b("write") { "1" } else { "0" }.into()));
    v.push(("ROWS", num("max_rows", 1, 10_000)?.unwrap_or(200).to_string()));
    v.push(("LINES", num("lines", 1, 5000)?.unwrap_or(100).to_string()));
    if b("reset_sa") { v.push(("RESET_SA", "1".into())); }
    if b("replace") {
        if !b("confirm") { return Err("replace overwrites a database: give confirm: true too".into()); }
        v.push(("REPLACE", "1".into()));
    }
    if let Some(f) = s("fmt") {
        if !["custom", "tar", "rdb", "aof", "aof.gz", "bak", "sql", "sql.gz", "sql.zip"].contains(&f.as_str()) { return Err(format!("unknown import format {f}")); }
        v.push(("FMT", f));
    }
    // every value goes into a quoted script string ('...' in sh and PowerShell): PowerShell also ends such a string
    // at the typographic quotes U+2018-U+201B, so only ASCII without ' passes, whatever check made the value
    if let Some((k, _)) = v.iter().find(|(_, x)| !x.is_ascii() || x.contains('\'') || x.chars().any(|c| c.is_ascii_control())) { return Err(format!("{k}: printable ASCII only, without '")); }
    Ok(v)
}

/// Runs a script in the guest with the script on the shell's stdin (agent op exec_stdin), so the passwords in its
/// prelude never show in the guest's process list.
fn exec_in(store: &Store, vm: &str, sh: &str, t: Duration) -> Result<(i64, String, String), String> {
    store.agent_call(vm, "exec_stdin", sh, "", t).map_err(|e| if e.contains("unknown op") {
        format!("{vm}: its guest agent is too old to take scripts on stdin (rhyper does not put passwords on a command line); update it with vm_agent_install")
    } else { e })
}

/// The whole script: prelude, shared library, engine library, main (Linux); or the PowerShell library (Windows).
pub(crate) fn script(vars: &[(&str, String)], engine: &str, windows: bool) -> String {
    if windows {
        let pre: String = vars.iter().map(|(k, v)| format!("${k} = '{v}'\n")).collect();
        return format!("{pre}{WINDOWS}");
    }
    let pre: String = vars.iter().map(|(k, v)| format!("{k}='{v}'\n")).collect();
    let lib = if ENGINES.contains(&engine) { engine_lib(engine) } else { "" };
    format!("{pre}{COMMON}\n{lib}\nmain\n")
}

/// Masks every secret in text the tool returns.
fn mask(mut t: String, secrets: &[&str]) -> String {
    for s in secrets.iter().filter(|s| s.len() >= 4) { t = t.replace(s, "********"); }
    t
}

/// rhyper's own admin password for an engine in a VM: random, sealed in the VM's folder (created on first use).
fn sealed_secret(store: &Store, vm: &str, engine: &str) -> Result<zeroize::Zeroizing<String>, String> {
    let p = store.vm_dir(vm).join(format!("db-{engine}.key"));
    match crate::secret::read(&p) {
        Ok(b) => return String::from_utf8(b.to_vec()).map(zeroize::Zeroizing::new).map_err(|_| format!("{} is corrupt", p.display())),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("cannot unseal {}: {e}", p.display())),
        Err(_) => {}
    }
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    // upper, lower, digit and symbol: SQL Server's password policy
    let pw = zeroize::Zeroizing::new(format!("Rh-{}x", crate::secret::hex(&b)));
    crate::secret::write(&p, pw.as_bytes())?;
    Ok(pw)
}

/// Whether the VM runs Windows (its agent answers the info op).
fn is_windows(store: &Store, vm: &str) -> Result<bool, String> {
    match store.agent_call(vm, "info", "", "", Duration::from_secs(60)) {
        Ok(_) => Ok(true),
        Err(e) if e.contains("unknown op") => Ok(false),
        Err(e) => Err(e),
    }
}

/// `a|b|c` lines as objects with these field names.
fn rows(out: &str, fields: &[&str]) -> Value {
    out.lines().filter(|l| l.contains('|')).map(|l| {
        let mut o = serde_json::Map::new();
        for (k, v) in fields.iter().zip(l.split('|')) {
            let v = v.trim();
            o.insert(k.to_string(), v.parse::<u64>().map(Value::from).unwrap_or_else(|_| json!(v)));
        }
        Value::Object(o)
    }).collect()
}

/// The detect script's lines: engine|version|port|state|datadir|unit|size_bytes.
pub(crate) fn parse_detect(out: &str) -> Vec<Value> {
    rows(out, &["engine", "version", "port", "state", "datadir", "unit", "size_bytes"]).as_array().cloned().unwrap_or_default().into_iter()
        .filter(|r| ENGINES.contains(&r["engine"].as_str().unwrap_or("")))
        .map(|mut r| { r["healthy"] = json!(r["state"] == "active"); r }).collect()
}

fn forward_for(store: &Store, vm: &str, guest_port: u64) -> Option<String> {
    store.load(vm).ok()?.settings.port_forwards.into_iter().find(|f| f.starts_with("tcp:") && f.rsplit(':').next().and_then(|p| p.parse::<u64>().ok()) == Some(guest_port))
}

/// Runs one action's script in the guest. Returns (exit code, output with secrets masked).
fn run(store: &Store, vm: &str, a: &Value, windows: bool) -> Result<(i64, String, Vec<(&'static str, String)>), String> {
    let mut v = vars(a, windows)?;
    let engine = a.get("engine").and_then(Value::as_str).unwrap_or("");
    let mut sealed = None;
    if !windows && matches!(engine, "redis" | "mssql") && v.iter().any(|(k, x)| *k == "ACTION" && x != "detect") {
        let s = sealed_secret(store, vm, engine)?;
        v.push(("RHP", s.to_string()));
        sealed = Some(s);
    }
    let t = Duration::from_secs(a.get("timeout_s").and_then(Value::as_u64).unwrap_or(3600).clamp(10, 7200));
    let sh = script(&v, engine, windows);
    let (code, so, se) = exec_in(store, vm, &sh, t)?;
    let secrets: Vec<&str> = v.iter().filter(|(k, _)| ["P", "AP", "RHP"].contains(k)).map(|(_, x)| x.as_str()).collect();
    let out = mask(format!("{so}{se}"), &secrets);
    drop(sealed);
    Ok((code, out, v))
}

pub fn call(store: &Store, a: &Value) -> Result<String, String> {
    let vm = a.get("name").and_then(Value::as_str).ok_or("missing argument: name")?;
    let action = a.get("action").and_then(Value::as_str).unwrap_or("");
    let engine = a.get("engine").and_then(Value::as_str).unwrap_or("");
    let gport = a.get("port").and_then(Value::as_u64).unwrap_or_else(|| default_port(engine) as u64);
    // port forwards are VM settings: they change while the VM is stopped and apply at its next start
    if action == "config" && a.get("forward").is_some_and(|f| !f.is_null()) {
        if !(1..=65535).contains(&gport) { return Err("port must be 1-65535".into()); }
        let hp = a.get("host_port").and_then(Value::as_u64).filter(|p| (1..=65535).contains(p)).ok_or("forward needs host_port")?;
        if !ENGINES.contains(&engine) { return Err(format!("engine: one of {}", ENGINES.join(", "))); }
        let f = format!("tcp::{hp}-:{gport}");
        let op = crate::vm::op_lock(vm);
        let _op = crate::vm::lock(&op);
        let mut st = store.load(vm)?.settings;
        match a["forward"].as_str() {
            Some("add") => { if !st.port_forwards.contains(&f) { st.port_forwards.push(f.clone()); } st.network = true; }
            Some("remove") => st.port_forwards.retain(|x| x != &f),
            _ => return Err("forward: add or remove".into()),
        }
        if crate::vm::running(vm) { return Err(format!("{vm} is running: stop it to change port forwards (they apply at start)")); }
        store.configure(vm, st, None, None)?;
        return Ok(serde_json::to_string_pretty(&json!({ "ok": true, "forward": a["forward"], "port_forward": f, "note": "applies when the VM starts" })).unwrap());
    }
    if action == "import_status" {
        let k = format!("{vm}/{engine}");
        return crate::vm::lock(&IMPORTS).get_or_insert_with(HashMap::new).get(&k).map(|j| serde_json::to_string_pretty(&j.2).unwrap()).ok_or(format!("no import or copy for {engine} in {vm} since the daemon started"));
    }
    if action == "import" || action == "copy" {
        vars(a, false)?; // checks the arguments before anything runs
        let k = format!("{}/{engine}", if action == "copy" { a.get("target_vm").and_then(Value::as_str).unwrap_or(vm) } else { vm });
        {
            let mut g = crate::vm::lock(&IMPORTS);
            let m = g.get_or_insert_with(HashMap::new);
            if m.get(&k).is_some_and(|j| !j.0) { return Err(format!("an import into {k} is running: see import_status")); }
            m.insert(k.clone(), (false, false, json!({ "state": "running", "action": action, "started": now() })));
        }
        let wait = a.get("wait").and_then(Value::as_bool).unwrap_or(false);
        let (st, vm, a, k2) = (Store { root: store.root.clone(), openvmm: store.openvmm.clone() }, vm.to_string(), a.clone(), k.clone());
        let work = move || {
            let r = if a["action"] == "copy" { copy_db(&st, &vm, &a) } else { import(&st, &vm, &a) };
            let (ok, v) = match r { Ok(v) => (true, v), Err(e) => (false, json!({ "error": e })) };
            let mut v = v;
            v["state"] = json!(if ok { "done" } else { "failed" });
            v["finished"] = json!(now());
            crate::vm::lock(&IMPORTS).get_or_insert_with(HashMap::new).insert(k2, (true, ok, v));
        };
        if wait {
            work();
            let j = crate::vm::lock(&IMPORTS).get_or_insert_with(HashMap::new).get(&k).cloned().unwrap();
            let t = serde_json::to_string_pretty(&j.2).unwrap();
            return if j.1 { Ok(t) } else { Err(t) };
        }
        std::thread::spawn(work);
        return Ok(format!("{action} into {k} started; poll action import_status"));
    }
    if action == "download" || action == "upload" { return copy(store, vm, a); }
    let windows = is_windows(store, vm)?;
    let (code, out, _) = run(store, vm, a, windows)?;
    if action == "access" && a.get("op").and_then(Value::as_str) == Some("revoke") && code == 0 {
        let _ = std::fs::remove_file(store.vm_dir(vm).join(format!("db-{engine}.key")));
    }
    if action != "detect" { forget(vm); } // installs, config and service changes show in the next list
    let access: Vec<&str> = out.lines().filter(|l| l.starts_with("rhyper admin access:")).collect();
    let body: String = out.lines().filter(|l| !l.starts_with("rhyper admin access:")).collect::<Vec<_>>().join("\n");
    let mut r = json!({ "ok": code == 0, "exit_code": code, "vm": vm, "engine": engine, "action": action });
    if !access.is_empty() { r["access"] = json!(access); }
    match action {
        "detect" => r["databases"] = json!(parse_detect(&body)),
        "databases" => r["databases"] = rows(&body, &["name", "size_bytes", "owner"]),
        "users" => r["users"] = rows(&body, &["name", "attributes"]),
        "backups" => r["backups"] = rows(&body, &["file", "size_bytes", "modified"]),
        _ => {}
    }
    let tail: Vec<&str> = body.lines().rev().take(if action == "query" || action == "logs" { 12_000 } else { 40 }).collect();
    r["output"] = json!(tail.into_iter().rev().collect::<Vec<_>>().join("\n"));
    if action == "install" {
        r["port"] = json!(gport);
        r["host_forward"] = match forward_for(store, vm, gport) {
            Some(f) => json!(f),
            None => json!(format!("none: stop the VM and run config with forward: add, host_port: {}, to reach it from the host", a.get("host_port").and_then(Value::as_u64).unwrap_or(gport + 10000))),
        };
    }
    let text = serde_json::to_string_pretty(&r).unwrap();
    if code == 0 { Ok(text) } else { Err(text) }
}

fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

/// A guest command's stdout, or the error.
fn guest(store: &Store, vm: &str, sh: &str, t: Duration) -> Result<String, String> {
    let (code, so, se) = exec_in(store, vm, sh, t)?;
    if code != 0 { return Err(format!("{vm}: {se}{so}")); }
    Ok(so)
}

/// Truncates a derived filename to at most 128 bytes while preserving any short extension.
fn cap_filename(base: &str) -> String {
    if base.len() <= 128 { return base.to_string(); }
    match base.rfind('.') {
        Some(dot) if base.len() - dot <= 16 && dot > 0 => format!("{}{}", &base[..128 - (base.len() - dot)], &base[dot..]),
        _ => base[..128].to_string(),
    }
}

/// import: a file already in the guest's backup folder, a host file (host_path, uploaded first) or a URL (fetched in
/// the guest), loaded into database (created; an existing one only with replace), then verified.
fn import(store: &Store, vm: &str, a: &Value) -> Result<Value, String> {
    let windows = is_windows(store, vm)?;
    let engine = a["engine"].as_str().unwrap_or("");
    let mut a = a.clone();
    let dir = backup_dir(engine, windows);
    if let Some(url) = a.get("url").and_then(Value::as_str).filter(|u| !u.is_empty()).map(str::to_string) {
        let ok = (url.starts_with("https://") || url.starts_with("http://")) && url.len() < 2000 && url.chars().all(|c| c.is_ascii_graphic() && !"'\"`$\\".contains(c));
        if !ok { return Err("url: an http(s) URL without quotes, $, ` or \\".into()); }
        if a.get("file").and_then(Value::as_str).filter(|s| !s.is_empty()).is_none() {
            let base: String = url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c)).collect();
            a["file"] = json!(if base.is_empty() || base.starts_with('.') { "import.dat".to_string() } else { cap_filename(&base) });
        }
        vars(&a, windows)?;
        let f = a["file"].as_str().ok_or("file must be a string")?;
        let sh = if windows { format!("[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; New-Item -ItemType Directory -Force '{dir}' | Out-Null; $ProgressPreference = 'SilentlyContinue'; Invoke-WebRequest -UseBasicParsing '{url}' -OutFile '{dir}\\{f}'") }
            else { format!("mkdir -p '{dir}' && curl -fsSL --retry 3 -o '{dir}/{f}' '{url}' && {{ [ '{engine}' != mssql ] || chown mssql '{dir}/{f}'; }}") };
        guest(store, vm, &sh, Duration::from_secs(3600))?;
    } else if a.get("host_path").and_then(Value::as_str).is_some_and(|p| !p.is_empty()) {
        if a.get("file").and_then(Value::as_str).filter(|s| !s.is_empty()).is_none() {
            let p = a["host_path"].as_str().unwrap();
            let base: String = std::path::Path::new(p).file_name().map(|f| f.to_string_lossy().chars().filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c)).collect()).unwrap_or_default();
            a["file"] = json!(if base.is_empty() || base.starts_with('.') { "import.dat".to_string() } else { cap_filename(&base) });
        }
        let mut up = a.clone();
        up["action"] = json!("upload");
        copy(store, vm, &up)?;
    }
    let file = a.get("file").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("import needs file, host_path or url")?.to_string();
    let head = if windows { guest(store, vm, &format!("$b = New-Object byte[] 512; $s = [IO.File]::OpenRead('{dir}\\{file}'); $n = $s.Read($b, 0, 512); $s.Close(); [Convert]::ToBase64String($b, 0, $n)"), Duration::from_secs(60))? }
        else { guest(store, vm, &format!("head -c 512 '{dir}/{file}' | base64 -w0"), Duration::from_secs(60))? };
    let magic = base64::engine::general_purpose::STANDARD.decode(head.trim()).map_err(|e| e.to_string())?;
    let fmt = detect_format(&file, &magic)?;
    let mut a2 = a.clone();
    a2["fmt"] = json!(fmt);
    let (code, out, _) = run(store, vm, &a2, windows)?;
    forget(vm);
    let verify: Vec<&str> = out.lines().filter(|l| l.starts_with("verify: ")).map(|l| &l[8..]).collect();
    let tail: Vec<&str> = out.lines().filter(|l| !l.starts_with("verify: ")).rev().take(20).collect();
    let r = json!({ "vm": vm, "engine": engine, "database": a.get("database"), "file": file, "format": fmt, "verify": verify, "output": tail.into_iter().rev().collect::<Vec<_>>().join("\n") });
    if code == 0 { Ok(r) } else { Err(serde_json::to_string(&r).unwrap()) }
}

/// copy: backs up database on this VM, brings the file to target_vm (same host) and imports it as target_database.
fn copy_db(store: &Store, vm: &str, a: &Value) -> Result<Value, String> {
    let engine = a["engine"].as_str().unwrap_or("");
    let target = a.get("target_vm").and_then(Value::as_str).ok_or("copy needs target_vm (a VM on the same host; across nodes, download and import there)")?;
    let tdb = a.get("target_database").and_then(Value::as_str).or(a.get("database").and_then(Value::as_str)).unwrap_or("db0");
    let ext = match engine { "postgresql" => "dump", "mariadb" => "sql", "redis" => "rdb", _ => "bak" };
    let file = format!("copy-{}-{}.{ext}", a.get("database").and_then(Value::as_str).unwrap_or("all"), now());
    let mut b = a.clone();
    b["action"] = json!("backup");
    b["file"] = json!(file);
    let windows = is_windows(store, vm)?;
    let (code, out, _) = run(store, vm, &b, windows)?;
    if code != 0 { return Err(format!("backup on {vm}: {out}")); }
    let mut rnd = [0u8; 8];
    getrandom::fill(&mut rnd).map_err(|e| e.to_string())?;
    let stage = std::env::temp_dir().join(format!("rhyper-dbcopy-{}-{}", std::process::id(), crate::secret::hex(&rnd)));
    std::fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
    let tmp = stage.join(&file);
    let host = tmp.display().to_string();
    let r = (|| {
        crate::agent_media::private(&stage)?;
        copy(store, vm, &json!({ "action": "download", "engine": engine, "file": file, "host_path": host }))?;
        let mut i = a.clone();
        for k in ["target_vm", "target_database", "url"] { i.as_object_mut().unwrap().remove(k); }
        i["action"] = json!("import");
        i["database"] = json!(tdb);
        i["host_path"] = json!(host);
        i["file"] = json!(file);
        import(store, target, &i)
    })();
    let _ = std::fs::remove_dir_all(&stage);
    r.map(|mut v| { v["source"] = json!(format!("{vm}/{}", a.get("database").and_then(Value::as_str).unwrap_or(""))); v })
}

/// download and upload never touch the VM store or vm_dir (vm.json, agent and database keys): a host_path there is refused,
/// with links resolved, for every client.
fn outside_store(store: &Store, host: &str) -> Result<(), String> { outside_roots(host, &store.roots()) }

fn norm_win_path(p: &std::path::Path) -> String {
    let s = p.to_string_lossy();
    let s = s.strip_prefix(r"\\?\UNC\").map(|u| format!(r"\\{u}")).or_else(|| s.strip_prefix(r"\\?\").map(str::to_string)).unwrap_or_else(|| s.into_owned());
    s.replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase()
}

fn outside_roots(host: &str, roots: &[std::path::PathBuf]) -> Result<(), String> {
    let p = std::path::Path::new(host);
    let canon = std::fs::canonicalize(p).or_else(|_| {
        let parent = p.parent().filter(|d| !d.as_os_str().is_empty())
            .map(std::fs::canonicalize)
            .unwrap_or_else(|| std::env::current_dir().and_then(std::fs::canonicalize));
        parent.map(|d| d.join(p.file_name().unwrap_or_default()))
    });
    let c = norm_win_path(&canon.map_err(|e| format!("{host}: {e}"))?);
    // every folder VMs live in: the store and the vm_dir host setting
    for r in roots {
        let rn = norm_win_path(&std::fs::canonicalize(r).unwrap_or_else(|_| r.clone()));
        if c == rn || c.starts_with(&format!("{rn}\\")) {
            return Err(format!("{host}: download and upload do not use the VM store or vm_dir ({}); pick another folder", r.display()));
        }
    }
    Ok(())
}

/// Max bytes download and upload move (base64 through the agent).
const COPY_MAX: u64 = 24 << 20;

/// download: a backup file from the guest to host_path; upload: host_path into the guest's backup folder.
fn copy(store: &Store, vm: &str, a: &Value) -> Result<String, String> {
    let host = a.get("host_path").and_then(Value::as_str).filter(|p| !p.is_empty()).ok_or("missing argument: host_path")?;
    outside_store(store, host)?;
    let windows = is_windows(store, vm)?;
    let v = vars(a, windows)?;
    let file = v.iter().find(|(k, _)| *k == "FILE").map(|x| x.1.clone()).ok_or("missing argument: file")?;
    let engine = a["engine"].as_str().unwrap_or("");
    let dir = backup_dir(engine, windows);
    let t = Duration::from_secs(600);
    let ex = |sh: &str| -> Result<String, String> {
        let (code, so, se) = exec_in(store, vm, sh, t)?;
        if code != 0 { return Err(format!("guest: {se}{so}")); }
        Ok(so)
    };
    let b64 = base64::engine::general_purpose::STANDARD;
    if a["action"] == "download" {
        if std::path::Path::new(host).exists() { return Err(format!("{host} exists: download only creates a new file")); }
        let size = if windows { ex(&format!("(Get-Item '{dir}\\{file}').Length"))? } else { ex(&format!("stat -c %s '{dir}/{file}'"))? };
        let size: u64 = size.trim().parse().map_err(|_| format!("no backup {file} in {dir}"))?;
        if size > COPY_MAX { return Err(format!("{file} is {size} bytes; download copies up to {COPY_MAX}")); }
        let data = if windows { ex(&format!("[Convert]::ToBase64String([IO.File]::ReadAllBytes('{dir}\\{file}'))"))? } else { ex(&format!("base64 -w0 '{dir}/{file}'"))? };
        let bytes = b64.decode(data.trim()).map_err(|e| e.to_string())?;
        // a new file only: download never overwrites what is there
        std::fs::OpenOptions::new().write(true).create_new(true).open(host).and_then(|mut f| std::io::Write::write_all(&mut f, &bytes)).map_err(|e| format!("{host}: {e}"))?;
        return Ok(format!("copied {dir}/{file} ({} bytes) to {host}", bytes.len()));
    }
    let len = std::fs::metadata(host).map_err(|e| format!("{host}: {e}"))?.len();
    if len > COPY_MAX { return Err(format!("{host} is {len} bytes; upload copies up to {COPY_MAX}")); }
    let bytes = std::fs::read(host).map_err(|e| format!("{host}: {e}"))?;
    let part = if windows { format!("{dir}\\{file}.part") } else { format!("{dir}/{file}.part") };
    ex(&if windows { format!("New-Item -ItemType Directory -Force '{dir}' | Out-Null; Set-Content -LiteralPath '{part}' -Value $null") } else { format!("mkdir -p '{dir}' && : > '{part}'") })?;
    // small requests: the serial channel is slow, and each request must finish within the call's deadline
    let up = (|| -> Result<String, String> {
        for c in bytes.chunks(64_000) {
            let e = b64.encode(c);
            ex(&if windows { format!("$f = [IO.File]::Open('{part}', 'Append'); $b = [Convert]::FromBase64String('{e}'); $f.Write($b, 0, $b.Length); $f.Close()") } else { format!("printf %s '{e}' | base64 -d >> '{part}'") })?;
        }
        let dest = if windows { format!("{dir}\\{file}") } else { format!("{dir}/{file}") };
        ex(&if windows { format!("Move-Item -Force '{part}' '{dest}'") } else { format!("mv -f '{part}' '{dest}' && {{ [ '{engine}' != mssql ] || chown mssql '{dest}'; }}") })?;
        Ok(format!("copied {host} ({} bytes) to {dest}", bytes.len()))
    })();
    if up.is_err() {
        let rm = if windows { format!("Remove-Item -LiteralPath '{part}' -Force -ErrorAction SilentlyContinue") } else { format!("rm -f '{part}'") };
        let _ = ex(&rm);
    }
    up
}

/// Detection results per VM: (scanned at, databases, scan running).
static SCANS: Mutex<Option<HashMap<String, (Option<Instant>, Vec<Value>, bool)>>> = Mutex::new(None);
fn forget(vm: &str) { if let Some(e) = crate::vm::lock(&SCANS).get_or_insert_with(HashMap::new).get_mut(vm) { e.0 = None; } }

/// Drops cached scans and imports for a deleted VM.
pub(crate) fn forget_vm(vm: &str) {
    crate::vm::lock(&SCANS).get_or_insert_with(HashMap::new).remove(vm);
    let prefix = format!("{vm}/");
    crate::vm::lock(&IMPORTS).get_or_insert_with(HashMap::new).retain(|k, _| !k.starts_with(&prefix));
}

fn scan_now(store: &Store, vm: &str) -> Vec<Value> {
    struct Reset<'a>(&'a str);
    impl Drop for Reset<'_> {
        fn drop(&mut self) {
            if let Some(e) = crate::vm::lock(&SCANS).get_or_insert_with(HashMap::new).get_mut(self.0) { e.2 = false; }
        }
    }
    let _reset = Reset(vm);
    let a = json!({ "action": "detect", "timeout_s": 30 });
    let r = is_windows(store, vm).and_then(|w| run(store, vm, &a, w));
    let list = match r { Ok((_, out, _)) => parse_detect(&out), Err(_) => Vec::new() };
    crate::vm::lock(&SCANS).get_or_insert_with(HashMap::new).insert(vm.to_string(), (Some(Instant::now()), list.clone(), false));
    list
}

/// vm_databases: the cached detections of running agent VMs, refreshed in the background (now with rescan).
pub fn list(store: &Store, a: &Value) -> Result<String, String> {
    let only = a.get("name").and_then(Value::as_str);
    if let Some(n) = only { store.load(n)?; }
    let rescan = a.get("rescan").and_then(Value::as_bool).unwrap_or(false);
    let mut out = Vec::new();
    for (vm, running) in store.list() {
        if !running || !vm.agent || only.is_some_and(|n| n != vm.name) || crate::vm::paused(&vm.name) { continue; }
        let list = if rescan { scan_now(store, &vm.name) } else {
            let mut g = crate::vm::lock(&SCANS);
            let e = g.get_or_insert_with(HashMap::new).entry(vm.name.clone()).or_insert((None, Vec::new(), false));
            if !e.2 && e.0.is_none_or(|t| t.elapsed() > Duration::from_secs(120)) {
                e.2 = true;
                let (st, n) = (Store { root: store.root.clone(), openvmm: store.openvmm.clone() }, vm.name.clone());
                std::thread::spawn(move || { scan_now(&st, &n); });
            }
            e.1.clone()
        };
        for mut d in list {
            d["vm"] = json!(vm.name);
            d["host_forward"] = json!(forward_for(store, &vm.name, d["port"].as_u64().unwrap_or(0)));
            out.push(d);
        }
    }
    Ok(serde_json::to_string_pretty(&out).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_and_eula() {
        let ok = |a: Value| vars(&a, false);
        assert!(ok(json!({ "action": "install", "engine": "mssql", "password": "Str0ng-pw!" })).unwrap_err().contains("accept_eula"));
        let v = ok(json!({ "action": "install", "engine": "mssql", "password": "Str0ng-pw!", "accept_eula": true })).unwrap();
        let get = |v: &[(&str, String)], k: &str| v.iter().find(|x| x.0 == k).map(|x| x.1.clone());
        assert_eq!(get(&v, "PORT").as_deref(), Some("1433"));
        assert_eq!(get(&v, "EDITION").as_deref(), Some("Developer"));
        assert_eq!(get(&v, "U").as_deref(), Some("sa"));
        assert_eq!(get(&v, "LISTEN").as_deref(), Some("all"));
        let v = ok(json!({ "action": "install", "engine": "mssql", "password": "Str0ng-pw!", "accept_eula": true, "product_key": "ABCDE-12345-ABCDE-12345-ABCDE" })).unwrap();
        assert_eq!(get(&v, "EDITION").as_deref(), Some("ABCDE-12345-ABCDE-12345-ABCDE"));
        for (e, p) in [("postgresql", "5432"), ("mariadb", "3306"), ("redis", "6379")] {
            assert_eq!(get(&ok(json!({ "action": "install", "engine": e, "password": "Str0ng-pw!" })).unwrap(), "PORT").as_deref(), Some(p));
        }
        // hostile input never reaches the script
        for bad in [json!({ "user": "x'; DROP" }), json!({ "user": "a b" }), json!({ "database": "x;rm" }), json!({ "password": "has'quote1" }),
                    json!({ "password": "short" }), json!({ "password": "dollar$sign1" }), json!({ "version": "1;rm" }), json!({ "port": 70000 }),
                    json!({ "listen": "0.0.0.0" }), json!({ "product_key": "x" }), json!({ "admin_password": "a'b" })] {
            let mut a = json!({ "action": "install", "engine": "postgresql", "password": "Str0ng-pw!" });
            for (k, v) in bad.as_object().unwrap() { a[k] = v.clone(); }
            assert!(ok(a.clone()).is_err(), "{a}");
        }
        assert!(ok(json!({ "action": "drop_database", "engine": "postgresql", "database": "x" })).unwrap_err().contains("confirm"));
        assert!(ok(json!({ "action": "uninstall", "engine": "redis" })).is_err());
        assert!(ok(json!({ "action": "drop_database", "engine": "postgresql", "database": "x", "confirm": true })).is_ok());
        assert!(ok(json!({ "action": "drop_database", "engine": "redis", "confirm": true })).unwrap_err().contains("database"));
        assert!(ok(json!({ "action": "drop_database", "engine": "redis", "database": "db1", "confirm": true })).is_ok());
        assert!(vars(&json!({ "action": "install", "engine": "postgresql", "password": "Str0ng-pw!" }), true).unwrap_err().contains("SQL Server only"));
        assert!(ok(json!({ "action": "service", "engine": "redis", "op": "explode" })).is_err());
        assert!(ok(json!({ "action": "detect" })).is_ok());
    }

    #[test]
    fn scripts_hold_no_secret_but_the_prelude() {
        let a = json!({ "action": "install", "engine": "postgresql", "user": "app", "password": "Secret-pw-123", "database": "appdb" });
        for engine in ENGINES {
            let mut a = a.clone();
            a["engine"] = json!(engine);
            a["accept_eula"] = json!(true);
            for windows in [false, true] {
                let Ok(v) = vars(&a, windows) else { continue };
                let s = script(&v, engine, windows);
                // the password appears once: in its prelude assignment
                assert_eq!(s.matches("Secret-pw-123").count(), 1, "{engine} windows={windows}");
                assert!(s.contains(if windows { "$P = 'Secret-pw-123'" } else { "P='Secret-pw-123'" }));
                assert!(!s.contains('\r'));
                assert!(!s.contains("set -x") && !s.contains("Set-PSDebug"));
            }
        }
        // the script goes to the guest on stdin (agent op exec_stdin): the shell's real command line is the agent's
        // fixed reader (agent/src tests check /proc/<pid>/cmdline and Win32_Process.CommandLine), and inside the
        // script a password reaches a program only through stdin (heredoc, Rin, sqt) or its environment
        let src = include_str!("database.rs");
        assert!(src.matches("\"exec_stdin\"").count() == 1 && !src.contains(&["agent_call(vm, \"ex", "ec\""].concat()) && !src.contains(&["store", ".exec("].concat()));
        let secret = |l: &str| ["$P", "$AP", "$RHP", "$SP"].iter().any(|v| l.match_indices(v).any(|(i, _)| !l[i + v.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')));
        // libraries never echo the password variables or pass them as arguments
        for lib in [COMMON, engine_lib("postgresql"), engine_lib("mariadb"), engine_lib("redis"), engine_lib("mssql")] {
            let mut heredoc = false;
            for l in lib.lines() {
                if heredoc { heredoc = l != "SQL"; continue; }
                if l.contains("<<SQL") { heredoc = true; }
                if secret(l) && !l.contains("<<SQL") {
                    // where a password may stand: an env assignment, a validity check, a sealed-login check, or stdin
                    let safe = ["PASSWORD=\"$", "PWD=\"$", "AUTH=\"$", "RA=$", "SP=$", "AP=$P", "[ -n \"$P\" ]", "[ -n \"$AP\" ]", "can ", "Rin \"", "sqt \""];
                    assert!(safe.iter().any(|x| l.contains(x)), "a password may reach a command line: {l}");
                    assert!(!l.contains("R ACL") && !l.contains("-Q \""), "{l}");
                }
                assert!(!l.contains("echo \"$P") && !l.contains("echo \"$AP") && !l.contains("echo \"$RHP"), "{l}");
                assert!(!l.contains("-p\"$P") && !l.contains("-a \"$") && !l.contains("-P \"$P"), "{l}");
            }
        }
        assert_eq!(mask("pw Secret-pw-123 x".into(), &["Secret-pw-123"]), "pw ******** x");
        // PowerShell ends a '...' string at U+2018-U+201B too: every secret is ASCII without quotes
        for p in ["x\u{2019}; Start-Process calc; #", "x\u{2018}y-long-pw", "x\u{201A}y-long-pw", "x\u{201B}y-long-pw", "pässwort-123", "a'b-long-pw"] {
            for k in ["password", "admin_password"] {
                let mut a = json!({ "action": "create_user", "engine": "mssql", "user": "u", "password": "Fine-pw-123" });
                a[k] = json!(p);
                assert!(vars(&a, true).is_err(), "{k}={p}");
            }
        }
        let q = vars(&json!({ "action": "query", "engine": "postgresql", "sql": "SELECT 'it''s'; DROP" }), false).unwrap();
        assert!(q.iter().all(|(_, v)| !v.contains('\'')), "sql goes base64");
    }

    #[test]
    fn copy_stays_out_of_the_store_and_never_overwrites() {
        let base = std::env::temp_dir().join(format!("rhyper-dbcopy-test-{}", std::process::id()));
        let root = base.join("vms");
        std::fs::create_dir_all(root.join("v1")).unwrap();
        std::fs::write(root.join("v1").join("vm.json"), "{}").unwrap();
        let store = Store { root: root.clone(), openvmm: "openvmm.exe".into() };
        for p in [root.join("v1").join("vm.json"), root.join("v1").join("agent.key"), root.join("v1").join("db-redis.key"), root.join("x.bak")] {
            assert!(outside_store(&store, &p.display().to_string()).unwrap_err().contains("VM store"), "{}", p.display());
        }
        // a path that walks back in with .. resolves into the store too
        let sneaky = base.join("out").join("..").join("vms").join("v1").join("vm.json");
        std::fs::create_dir_all(base.join("out")).unwrap();
        assert!(outside_store(&store, &sneaky.display().to_string()).is_err());
        assert!(outside_store(&store, &base.join("out").join("db.bak").display().to_string()).is_ok());
        // VMs in the vm_dir host setting (Store::roots) are refused too
        let vmdir = base.join("vmdir");
        std::fs::create_dir_all(vmdir.join("vm2")).unwrap();
        std::fs::write(vmdir.join("vm2").join("vm.json"), "{}").unwrap();
        let roots = [root.clone(), vmdir.clone()];
        for p in [vmdir.join("vm2").join("vm.json"), vmdir.join("vm2").join("agent.key"), root.join("v1").join("vm.json")] {
            assert!(outside_roots(&p.display().to_string(), &roots).unwrap_err().contains("vm_dir"), "{}", p.display());
        }
        assert!(outside_roots(&base.join("out").join("db.bak").display().to_string(), &roots).is_ok());
        // download refuses before it talks to any guest
        let e = copy(&store, "v1", &json!({ "action": "download", "engine": "postgresql", "file": "x.dump", "host_path": root.join("v1").join("vm.json").display().to_string() }));
        assert!(e.is_err());
        assert_eq!(std::fs::read_to_string(root.join("v1").join("vm.json")).unwrap(), "{}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn import_formats() {
        let mut tar = vec![0u8; 512];
        tar[257..262].copy_from_slice(b"ustar");
        for (name, magic, want) in [("a.dump", b"PGDMP\x01".to_vec(), "custom"), ("a.tar", tar, "tar"), ("x.sql", b"-- dump\nCREATE TABLE t (i int);\n".to_vec(), "sql"),
            ("x.sql.gz", vec![0x1f, 0x8b, 8, 0], "sql.gz"), ("x.zip", b"PK\x03\x04rest".to_vec(), "sql.zip"), ("dump.rdb", b"REDIS0011".to_vec(), "rdb"),
            ("a.aof", b"*2\r\n$6\r\nSELECT\r\n".to_vec(), "aof"), ("a.aof.gz", vec![0x1f, 0x8b], "aof.gz"), ("db.bak", b"TAPE\0\0".to_vec(), "bak")] {
            assert_eq!(detect_format(name, &magic).unwrap(), want, "{name}");
        }
        assert!(detect_format("x.bacpac", b"PK\x03\x04").unwrap_err().contains("sqlpackage"));
        assert!(detect_format("x.bin", &[0, 1, 2, 0xff]).is_err());
        assert!(detect_format("empty.sql", &[]).is_err());
        assert_eq!(detect_format("utf8.sql", "-- Café\nSELECT 'Müller';\n".as_bytes()).unwrap(), "sql");
        // case-insensitive/prefix relative path check inside VM store
        let tmp_root = std::env::temp_dir().join(format!("rhyper-db-rel-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp_root);
        let rel_dir = tmp_root.to_string_lossy().to_uppercase();
        assert!(outside_roots(&tmp_root.join("x.bak").display().to_string(), &[std::path::PathBuf::from(rel_dir)]).is_err());
        let _ = std::fs::remove_dir_all(&tmp_root);
        // the format only ever comes from the list the scripts know
        assert!(vars(&json!({ "action": "import", "engine": "postgresql", "database": "d", "fmt": "sql';rm" }), false).is_err());
        assert!(vars(&json!({ "action": "import", "engine": "postgresql", "database": "d", "replace": true }), false).unwrap_err().contains("confirm"));
        let v = vars(&json!({ "action": "import", "engine": "mssql", "database": "d", "fmt": "bak", "file": "x.bak" }), false).unwrap();
        let s = script(&v, "mssql", false);
        assert!(s.contains("FMT='bak'") && s.contains("RESTORE FILELISTONLY") && s.contains("MOVE"));
    }

    #[test]
    fn detection_parsing() {
        let out = "postgresql|17|5432|active|/var/lib/postgresql/17/main|postgresql@17-main|31457280\nmariadb|10.11.14|3306|inactive|/var/lib/mysql|mariadb|\nnoise line\nmssql|17.0.1000.7-1|1433|active|/var/opt/mssql/data|mssql-server|90000000\nfoo|1|2|x|y|z|3\n";
        let d = parse_detect(out);
        assert_eq!(d.len(), 3);
        assert_eq!(d[0]["engine"], "postgresql");
        assert_eq!(d[0]["port"], 5432);
        assert_eq!(d[0]["size_bytes"], 31457280);
        assert_eq!(d[0]["healthy"], true);
        assert_eq!(d[1]["healthy"], false);
        assert_eq!(d[1]["version"], "10.11.14");
        assert_eq!(d[2]["unit"], "mssql-server");
        // Windows detect lines (no data dir or size)
        let w = parse_detect("mssql|2022.160.1000.6|1433|active||MSSQLSERVER|\r\n");
        assert_eq!(w[0]["unit"], "MSSQLSERVER");
        assert_eq!(w[0]["port"], 1433);
    }

    #[test]
    fn db_shell_guards() {
        let sh = if std::path::Path::new(r"C:\Program Files\Git\bin\sh.exe").exists() { r"C:\Program Files\Git\bin\sh.exe" } else { "sh" };
        if std::process::Command::new(sh).args(["-c", "true"]).status().is_err() { return; }
        let run_sh = |body: &str| {
            std::process::Command::new(sh).args(["-c", body]).output().unwrap()
        };
        let b64 = base64::engine::general_purpose::STANDARD;
        let td = std::env::temp_dir().join(format!("rhyper-dbsh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&td);
        std::fs::create_dir_all(&td).unwrap();
        let common = td.join("common.sh");
        let redis = td.join("redis.sh");
        let pg = td.join("postgresql.sh");
        let my = td.join("mariadb.sh");
        std::fs::write(&common, COMMON).unwrap();
        std::fs::write(&redis, engine_lib("redis")).unwrap();
        std::fs::write(&pg, engine_lib("postgresql")).unwrap();
        std::fs::write(&my, engine_lib("mariadb")).unwrap();
        let p = |f: &std::path::Path| f.display().to_string().replace('\\', "/");

        // common.sh svc propagates non-zero systemctl exit
        let o = run_sh(&format!(". '{}'; systemctl() {{ return 5; }}; OP=restart UNIT=x svc", p(&common)));
        assert_eq!(o.status.code(), Some(5), "{}", String::from_utf8_lossy(&o.stderr));

        // redis.sh e_query rejects FLUSHALL without trailing newline and with CR
        let q = b64.encode("GET a\r\nFLUSHALL");
        let o = run_sh(&format!("ACTION=detect; . '{}'; . '{}'; WRITE=0 DB=db0 Q64='{}'; R() {{ exit 9; }}; e_query", p(&common), p(&redis), q));
        assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("not a read-only command"), "{:?} {}", o.status, String::from_utf8_lossy(&o.stderr));

        // postgresql.sh e_import blocks meta-commands and COPY PROGRAM, allows escaped \\! and \connect
        let inp = td.join("in.sql");
        for bad in ["\\!id\n", "\\\\\\!id\n", "\\g/tmp/x\n", "COPY t\nFROM PROGRAM 'id';\n"] {
            std::fs::write(&inp, bad).unwrap();
            let o = run_sh(&format!("ACTION=detect; . '{}'; . '{}'; FMT=sql DB=d REPLACE=0; chmod() {{ :; }}; chown() {{ :; }}; psql_() {{ :; }}; runuser() {{ :; }}; cat_src() {{ cat '{}'; }}; e_import", p(&common), p(&pg), p(&inp)));
            assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("psql meta-commands"), "expected reject for {bad:?}: {}", String::from_utf8_lossy(&o.stderr));
        }
        for good in ["\\\\!id\n", "\\connect postgres\n"] {
            std::fs::write(&inp, good).unwrap();
            let o = run_sh(&format!("ACTION=detect; . '{}'; . '{}'; FMT=sql DB=d REPLACE=0; chmod() {{ :; }}; chown() {{ :; }}; psql_() {{ :; }}; runuser() {{ :; }}; cat_src() {{ cat '{}'; }}; e_import", p(&common), p(&pg), p(&inp)));
            assert!(o.status.success(), "expected allow for {good:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        }

        // mariadb.sh my_file rejects \!, \T, \P, \., \e while allowing \t
        for bad in ["\\!id\n", "\\T /tmp/x\n", "\\P cat\n", "\\. /etc/passwd\n", "\\e\n", "\\\\\\!id\n"] {
            std::fs::write(&inp, bad).unwrap();
            let o = run_sh(&format!("ACTION=detect; . '{}'; . '{}'; cli() {{ echo false; }}; my_() {{ :; }}; my_file d < '{}'", p(&common), p(&my), p(&inp)));
            assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("mysql client commands"), "expected reject for {bad:?}: {}", String::from_utf8_lossy(&o.stderr));
        }
        std::fs::write(&inp, "SELECT \"a\\tb\";\n").unwrap();
        let o = run_sh(&format!("ACTION=detect; . '{}'; . '{}'; cli() {{ echo false; }}; my_() {{ :; }}; my_file d < '{}'", p(&common), p(&my), p(&inp)));
        assert!(o.status.success(), "expected allow for \\t: {}", String::from_utf8_lossy(&o.stderr));

        let _ = std::fs::remove_dir_all(&td);
    }
}

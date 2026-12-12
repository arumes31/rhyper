//! MCP server over stdio: newline-delimited JSON-RPC 2.0.

use crate::vm::{Store, VmConfig};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

fn tools() -> Value {
    let name = json!({ "type": "string", "description": "VM name: letters, digits, '-' or '_'" });
    let mut list = vm_tools(&name);
    // every VM tool can run on another rhyper node
    for t in list.as_array_mut().unwrap() {
        t["inputSchema"]["properties"]["node"] = json!({ "type": "string", "description": "Run on this rhyper node (see node_list); omit for this machine" });
    }
    let s = json!({ "type": "string" });
    list.as_array_mut().unwrap().extend(json!([
        { "name": "node_info", "description": "This machine's node identity for pairing: TLS certificate fingerprint and remote token (secret). Remote access is on only when the daemon runs with --listen.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "node_add", "description": "Add another rhyper node. Connects over TLS, checks the certificate fingerprint and the token, then saves it.",
          "inputSchema": { "type": "object", "required": ["name", "address", "fingerprint", "token"], "properties": { "name": name, "address": { "type": "string", "description": "host:port" }, "fingerprint": s, "token": s } } },
        { "name": "node_list", "description": "List added nodes and whether each is reachable.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "node_remove", "description": "Forget a node.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } }
    ]).as_array().unwrap().iter().cloned());
    list
}

fn vm_tools(name: &Value) -> Value {
    let fmt = json!({ "type": "string", "enum": crate::disk::FORMATS.map(|(n, _)| n), "default": "vhd" });
    json!([
        { "name": "vm_list", "description": "List rhyper VMs with their configuration and running state.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "vm_create", "description": "Define a new VM. Give kernel (+ initrd) for Linux direct boot, or disk for UEFI boot; with both, the disk is attached to the Linux VM. The disk may be raw, VHD, VHDX, VMDK, QCOW2, VDI or Parallels: anything but raw or fixed VHD is converted into the VM's folder first.",
          "inputSchema": { "type": "object", "required": ["name"], "properties": {
            "name": name, "cpus": { "type": "integer", "default": 2 }, "memory_mb": { "type": "integer", "default": 1024 },
            "kernel": { "type": "string" }, "initrd": { "type": "string" }, "cmdline": { "type": "string" }, "disk": { "type": "string" },
            "agent": { "type": "boolean", "default": false, "description": "Inject the rhyper guest agent so vm_exec works (needs kernel + initrd)" } } } },
        { "name": "vm_start", "description": "Start a VM.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } },
        { "name": "vm_stop", "description": "Turn off a VM immediately (like pulling the power).", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } },
        { "name": "vm_shutdown", "description": "Shut down a VM cleanly from inside (needs the guest agent). Waits until it has powered off.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name, "timeout_s": { "type": "integer", "default": 60 } } } },
        { "name": "disk_create", "description": "Create an empty virtual disk. VHD is created fixed-size, which VMs boot directly.",
          "inputSchema": { "type": "object", "required": ["path", "size_gb"], "properties": { "path": { "type": "string" }, "size_gb": { "type": "integer" }, "format": fmt } } },
        { "name": "disk_convert", "description": "Convert a disk between formats (raw, vhd, vhdx, vmdk, qcow2, vdi, parallels), e.g. import a VMware VMDK or export to QCOW2. vm_create also converts a non-native disk automatically.",
          "inputSchema": { "type": "object", "required": ["source", "dest", "format"], "properties": { "source": { "type": "string" }, "dest": { "type": "string" }, "format": fmt } } },
        { "name": "disk_info", "description": "Format, virtual size and allocation of a disk file.", "inputSchema": { "type": "object", "required": ["path"], "properties": { "path": { "type": "string" } } } },
        { "name": "vm_checkpoint", "description": "Checkpoints of a stopped VM's disk: op create, restore, delete or list. Restore replaces the VM's current disk contents.",
          "inputSchema": { "type": "object", "required": ["name", "op"], "properties": { "name": name, "op": { "type": "string", "enum": ["create", "restore", "delete", "list"] }, "checkpoint": { "type": "string" } } } },
        { "name": "vm_delete", "description": "Delete a stopped VM's definition and logs. Disk files given at create time are kept.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } },
        { "name": "vm_exec", "description": "Run a shell command inside a running VM through the rhyper guest agent (commands are signed with this host's key). Returns exit code, stdout and stderr.",
          "inputSchema": { "type": "object", "required": ["name", "command"], "properties": { "name": name, "command": { "type": "string" }, "timeout_s": { "type": "integer", "default": 60 } } } },
        { "name": "vm_serial", "description": "Read the last lines of a VM's serial console.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name, "lines": { "type": "integer", "default": 50 } } } }
    ])
}

fn call(store: &Store, tool: &str, a: &Value) -> Result<String, String> {
    let s = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_string);
    let name = || s("name").ok_or_else(|| "missing argument: name".to_string());
    match tool {
        "vm_list" => Ok(serde_json::to_string_pretty(&store.list().into_iter().map(|(vm, r)| json!({ "vm": vm, "running": r })).collect::<Vec<_>>()).unwrap()),
        "vm_create" => {
            let vm = VmConfig {
                name: name()?,
                cpus: a.get("cpus").and_then(Value::as_u64).unwrap_or(2) as u32,
                memory_mb: a.get("memory_mb").and_then(Value::as_u64).unwrap_or(1024) as u32,
                kernel: s("kernel"), initrd: s("initrd"), cmdline: s("cmdline").unwrap_or_default(), disk: s("disk"), pid: None,
                agent: a.get("agent").and_then(Value::as_bool).unwrap_or(false),
            };
            let n = vm.name.clone();
            store.create(vm).map(|_| format!("created {n}"))
        }
        "vm_start" => store.start(&name()?).map(|pid| format!("started (openvmm pid {pid})")),
        "vm_stop" => store.stop(&name()?).map(|_| "stopped".into()),
        "vm_shutdown" => store.shutdown(&name()?, std::time::Duration::from_secs(a.get("timeout_s").and_then(Value::as_u64).unwrap_or(60).clamp(1, 3600))).map(|_| "shut down".into()),
        "disk_create" => {
            let p = s("path").ok_or("missing argument: path")?;
            crate::disk::create(&p, a.get("size_gb").and_then(Value::as_u64).unwrap_or(0), &s("format").unwrap_or("vhd".into())).map(|_| format!("created {p}"))
        }
        "disk_convert" => {
            let (src, dest) = (s("source").ok_or("missing argument: source")?, s("dest").ok_or("missing argument: dest")?);
            crate::disk::convert(&src, &dest, &s("format").ok_or("missing argument: format")?).map(|_| format!("converted to {dest}"))
        }
        "disk_info" => crate::disk::info(&s("path").ok_or("missing argument: path")?).map(|v| serde_json::to_string_pretty(&v).unwrap()),
        "vm_checkpoint" => store.checkpoint(&name()?, &s("op").ok_or("missing argument: op")?, s("checkpoint").as_deref()),
        "vm_delete" => store.delete(&name()?).map(|_| "deleted".into()),
        "vm_exec" => {
            let cmd = s("command").ok_or("missing argument: command")?;
            let t = a.get("timeout_s").and_then(Value::as_u64).unwrap_or(60).clamp(1, 3600);
            store.exec(&name()?, &cmd, std::time::Duration::from_secs(t))
                .map(|(code, out, err)| serde_json::to_string_pretty(&json!({ "exit_code": code, "stdout": out, "stderr": err })).unwrap())
        }
        "vm_serial" => store.serial(&name()?, a.get("lines").and_then(Value::as_u64).unwrap_or(50) as usize),
        _ => Err(format!("unknown tool: {tool}")),
    }
}

/// `local`: the caller is on this machine, so node tools and forwarding to nodes are allowed.
pub fn handle(store: &Store, req: &Value, local: bool) -> Option<Value> {
    let id = req.get("id")?.clone(); // notifications get no reply
    let params = req.get("params").cloned().unwrap_or(Value::Null);
    let result = match req.get("method").and_then(Value::as_str).unwrap_or("") {
        "initialize" => json!({
            "protocolVersion": params.get("protocolVersion").cloned().unwrap_or(json!("2026-07-28")),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "rhyperd", "version": env!("CARGO_PKG_VERSION") }
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "resultType": "complete", "tools": tools() }),
        "tools/call" => {
            let tool = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let result = match (local, args.get("node").and_then(Value::as_str)) {
                (true, Some(node)) if !tool.starts_with("node_") => crate::node::forward(node, tool, &args),
                (false, Some(_)) => Err("node argument is not allowed on a remote connection".into()),
                (true, _) => crate::node::call(tool, &args).unwrap_or_else(|| call(store, tool, &args)),
                (false, None) if tool.starts_with("node_") => Err(format!("{tool} is only available locally")),
                (false, None) => call(store, tool, &args),
            };
            let (text, err) = match result { Ok(t) => (t, false), Err(e) => (e, true) };
            json!({ "resultType": "complete", "content": [{ "type": "text", "text": text }], "isError": err })
        }
        m => return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("method not found: {m}") } })),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// `rhyperd mcp`: relays MCP stdio to the daemon, starting it if needed, so VMs outlive this process.
pub fn relay() {
    let exe = std::env::current_exe().expect("current exe");
    let mut client = match crate::daemon::Client::connect_or_start(&exe) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rhyperd mcp: {e}");
            std::process::exit(1);
        }
    };
    let stdout = std::io::stdout();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        if line.trim().is_empty() { continue; }
        match client.raw(&line) {
            Ok(Some(reply)) => {
                let mut out = stdout.lock();
                let _ = writeln!(out, "{reply}");
                let _ = out.flush();
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("rhyperd mcp: daemon connection lost: {e}");
                std::process::exit(1);
            }
        }
    }
}

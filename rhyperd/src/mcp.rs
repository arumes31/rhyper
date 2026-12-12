//! MCP server over stdio: newline-delimited JSON-RPC 2.0.

use crate::vm::{Store, VmConfig};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

fn tools() -> Value {
    let name = json!({ "type": "string", "description": "VM name: letters, digits, '-' or '_'" });
    json!([
        { "name": "vm_list", "description": "List rhyper VMs with their configuration and running state.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "vm_create", "description": "Define a new VM. Give kernel (+ initrd) for Linux direct boot, or disk (VHD/VHDX) for UEFI boot.",
          "inputSchema": { "type": "object", "required": ["name"], "properties": {
            "name": name, "cpus": { "type": "integer", "default": 2 }, "memory_mb": { "type": "integer", "default": 1024 },
            "kernel": { "type": "string" }, "initrd": { "type": "string" }, "cmdline": { "type": "string" }, "disk": { "type": "string" } } } },
        { "name": "vm_start", "description": "Start a VM.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } },
        { "name": "vm_stop", "description": "Turn off a VM immediately (like pulling the power).", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } },
        { "name": "vm_delete", "description": "Delete a stopped VM's definition and logs. Disk files given at create time are kept.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name } } },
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
            };
            let n = vm.name.clone();
            store.create(vm).map(|_| format!("created {n}"))
        }
        "vm_start" => store.start(&name()?).map(|pid| format!("started (openvmm pid {pid})")),
        "vm_stop" => store.stop(&name()?).map(|_| "stopped".into()),
        "vm_delete" => store.delete(&name()?).map(|_| "deleted".into()),
        "vm_serial" => store.serial(&name()?, a.get("lines").and_then(Value::as_u64).unwrap_or(50) as usize),
        _ => Err(format!("unknown tool: {tool}")),
    }
}

pub fn handle(store: &Store, req: &Value) -> Option<Value> {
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
            let (text, err) = match call(store, tool, params.get("arguments").unwrap_or(&json!({}))) { Ok(t) => (t, false), Err(e) => (e, true) };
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

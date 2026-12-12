fn main() {
    // OpenSSH asks for the vm_agent_install SSH password through SSH_ASKPASS = this program
    if let (Ok(p), Some(a)) = (std::env::var("RHYPER_ASKPASS"), std::env::args().nth(1)) {
        if a != "serve" && a != "mcp" { println!("{p}"); return; }
    }
    match std::env::args().nth(1).as_deref() {
        Some("serve") => {
            // --listen ADDR (or RHYPER_LISTEN): accept other rhyper nodes' clients over TLS
            let a: Vec<String> = std::env::args().collect();
            let listen = a.iter().position(|x| x == "--listen").and_then(|i| a.get(i + 1).cloned()).or_else(|| std::env::var("RHYPER_LISTEN").ok());
            if let Some(l) = &listen { std::env::set_var("RHYPER_LISTEN", l); }
            rhyperd::daemon::serve(rhyperd::store_from_env(), listen)
        }
        Some("mcp") => rhyperd::mcp::relay(),
        // the Windows service "rhyper" (see scripts/service.ps1)
        Some("service") => if let Err(e) = rhyperd::service::run() { eprintln!("{e}"); std::process::exit(1) },
        // copy the per-user runtime folder (host settings, keys, nodes) into the service's, re-sealing secrets machine-wide
        Some("migrate-runtime") => {
            let a: Vec<String> = std::env::args().collect();
            match (a.get(2), a.get(3)) {
                (Some(from), Some(to)) => if let Err(e) = rhyperd::secret::migrate(from.as_ref(), to.as_ref()) { eprintln!("{e}"); std::process::exit(1) },
                _ => { eprintln!("usage: rhyperd migrate-runtime FROM TO"); std::process::exit(2) }
            }
        }
        // ssh runs rhyperd as SSH_ASKPASS for vm_exec over SSH: print the password it was given
        _ if std::env::var_os("RHYPER_ASKPASS").is_some() => println!("{}", std::env::var("RHYPER_ASKPASS").unwrap_or_default()),
        _ => {
            eprintln!("usage: rhyperd serve [--listen ADDR] | rhyperd mcp | rhyperd service | rhyperd migrate-runtime FROM TO");
            std::process::exit(2);
        }
    }
}

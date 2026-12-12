fn main() {
    // ssh runs us as its SSH_ASKPASS helper for vm_install_apps: answer with the password from our environment
    if let Ok(p) = std::env::var("RHYPER_ASKPASS") { println!("{p}"); return; }
    match std::env::args().nth(1).as_deref() {
        Some("serve") => {
            // --listen ADDR (or RHYPER_LISTEN): accept other rhyper nodes' clients over TLS
            let a: Vec<String> = std::env::args().collect();
            let listen = a.iter().position(|x| x == "--listen").and_then(|i| a.get(i + 1).cloned()).or_else(|| std::env::var("RHYPER_LISTEN").ok());
            if let Some(l) = &listen { std::env::set_var("RHYPER_LISTEN", l); }
            rhyperd::daemon::serve(rhyperd::store_from_env(), listen)
        }
        Some("mcp") => rhyperd::mcp::relay(),
        _ => {
            eprintln!("usage: rhyperd serve [--listen ADDR] | rhyperd mcp");
            std::process::exit(2);
        }
    }
}

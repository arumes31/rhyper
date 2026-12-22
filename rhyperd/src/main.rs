fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("serve") => {
            // --listen ADDR (or RHYPER_LISTEN): accept other rhyper nodes' clients over TLS
            let a: Vec<String> = std::env::args().collect();
            let flag = a.iter().position(|x| x == "--listen");
            let listen = match flag {
                Some(i) => match a.get(i + 1).filter(|l| !l.is_empty() && !l.starts_with('-')) {
                    Some(addr) => Some(addr.clone()),
                    None => { eprintln!("usage: rhyperd serve [--listen ADDR]"); std::process::exit(2) }
                },
                None => std::env::var("RHYPER_LISTEN").ok().filter(|s| !s.is_empty()),
            };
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
        // re-seal VM agent keys machine-wide so the service can sign for VMs a user-mode daemon created
        Some("migrate-store") => {
            let dirs: Vec<String> = std::env::args().skip(2).collect();
            if dirs.is_empty() { eprintln!("usage: rhyperd migrate-store DIR..."); std::process::exit(2) }
            for d in dirs {
                match rhyperd::secret::reseal_store(d.as_ref()) { Ok(n) => println!("{d}: {n} agent key(s) sealed for the service"), Err(e) => { eprintln!("{e}"); std::process::exit(1) } }
                // install media made private by a user-mode daemon (seeds, answer ISOs): the service must read it too
                // /C goes on past files we may not change (e.g. owned by the service, which can read them anyway)
                let ok = std::process::Command::new(rhyperd::system32("icacls.exe")).args([d.as_str(), "/grant", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F", "/T", "/C", "/Q"])
                    .status().is_ok_and(|s| s.success());
                if !ok { eprintln!("{d}: SYSTEM and Administrators could not be granted access to some files (run elevated to cover all)"); }
            }
        }
        // ssh runs rhyperd as SSH_ASKPASS (its argument is the prompt): print the password it was given. Only
        // when no subcommand matched, so an inherited RHYPER_ASKPASS never shadows serve, service or migrate-runtime
        _ if std::env::var_os("RHYPER_ASKPASS").is_some() => println!("{}", std::env::var("RHYPER_ASKPASS").unwrap_or_default()),
        _ => {
            eprintln!("usage: rhyperd serve [--listen ADDR] | rhyperd mcp | rhyperd service | rhyperd migrate-runtime FROM TO | rhyperd migrate-store DIR...");
            std::process::exit(2);
        }
    }
}

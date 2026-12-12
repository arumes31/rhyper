fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("serve") => rhyperd::daemon::serve(rhyperd::store_from_env()),
        Some("mcp") => rhyperd::mcp::relay(),
        _ => {
            eprintln!("usage: rhyperd serve | rhyperd mcp");
            std::process::exit(2);
        }
    }
}

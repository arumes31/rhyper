//! rhyper nodes: other machines' daemons, reached over TLS.
//! A daemon accepts remote clients only when started with `--listen ADDR`. Clients pin the node's
//! self-signed certificate by its SHA-256 fingerprint and then send the node's remote token.

use crate::daemon::{runtime_dir, Client};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::{TcpStream, ToSocketAddrs};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

// ring: aws-lc-rs (the post-quantum default) needs CMake and NASM to build on Windows.
#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub fn fingerprint(der: &[u8]) -> String {
    crate::secret::hex(ring::digest::digest(&ring::digest::SHA256, der).as_ref())
}

fn read_or_create(name: &str, make: impl FnOnce() -> Result<Vec<u8>, String>) -> Result<zeroize::Zeroizing<Vec<u8>>, String> {
    let p = runtime_dir().join(name);
    match crate::secret::read(&p) {
        Ok(v) => Ok(v),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let v = zeroize::Zeroizing::new(make()?);
            std::fs::create_dir_all(runtime_dir()).map_err(|e| format!("{}: {e}", runtime_dir().display()))?;
            crate::secret::write(&p, &v)?;
            Ok(v)
        }
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// This node's TLS certificate and key (DER) and remote token, created on first use.
// The key and token are DPAPI-protected for the daemon's user: a daemon running as another user (a service) creates its own.
pub fn identity() -> Result<(Vec<u8>, zeroize::Zeroizing<Vec<u8>>, String), String> {
    let cert_path = runtime_dir().join("tls_cert.der");
    let key_path = runtime_dir().join("tls_key.der");
    if !cert_path.exists() || !key_path.exists() {
        let c = rcgen::generate_simple_self_signed(vec!["rhyper".to_string()]).map_err(|e| format!("generating the TLS certificate: {e}"))?;
        std::fs::create_dir_all(runtime_dir()).map_err(|e| e.to_string())?;
        crate::secret::write(&key_path, &zeroize::Zeroizing::new(c.signing_key.serialize_der()))?;
        std::fs::write(&cert_path, c.cert.der()).map_err(|e| format!("{}: {e}", cert_path.display()))?;
    }
    let token = read_or_create("remote_token", || {
        let mut b = [0u8; 32];
        getrandom::fill(&mut b).map_err(|e| e.to_string())?;
        Ok(crate::secret::hex(&b).into_bytes())
    })?;
    let cert = std::fs::read(&cert_path).map_err(|e| format!("{}: {e}", cert_path.display()))?;
    let key = crate::secret::read(&key_path).map_err(|e| format!("TLS key: {e}"))?;
    let token = String::from_utf8(token.to_vec()).ok().filter(|t| t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("remote_token is corrupt: delete it to make a new one (paired nodes then need the new token)")?;
    Ok((cert, key, token))
}

pub fn server_config() -> Result<Arc<rustls::ServerConfig>, String> {
    let (cert, key, _) = identity()?;
    Ok(Arc::new(
        rustls::ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13]).map_err(|e| e.to_string())?
            .with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(cert)], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.to_vec())))
            .map_err(|e| format!("TLS server config: {e}"))?,
    ))
}

/// Accepts exactly the certificate with the pinned fingerprint; handshake signatures are still verified.
#[derive(Debug)]
struct Pinned(String, Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, end_entity: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        if fingerprint(end_entity).eq_ignore_ascii_case(&self.0) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("node certificate does not match the pinned fingerprint".into()))
        }
    }
    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.1.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.1.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.1.signature_verification_algorithms.supported_schemes()
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Node {
    pub name: String,
    pub address: String,
    pub fingerprint: String,
    pub token: String,
}

/// Opens an authenticated TLS connection to a node.
pub fn connect(n: &Node) -> Result<Client, String> { connect_sock(n).map(|(c, _)| c) }

/// connect(), with the connection's socket (to set how long a reply may take).
fn connect_sock(n: &Node) -> Result<(Client, TcpStream), String> {
    let p = provider();
    let cfg = rustls::ClientConfig::builder_with_provider(p.clone())
        .with_protocol_versions(&[&rustls::version::TLS13]).map_err(|e| e.to_string())?
        .dangerous().with_custom_certificate_verifier(Arc::new(Pinned(n.fingerprint.clone(), p)))
        .with_no_client_auth();
    let addr = n.address.to_socket_addrs().map_err(|e| format!("{}: {e}", n.address))?.next().ok_or("address did not resolve")?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| format!("{UNREACHABLE} {}: {e}", n.address))?;
    tcp.set_read_timeout(Some(Duration::from_secs(120))).ok();
    let sock = tcp.try_clone().map_err(|e| e.to_string())?;
    let conn = rustls::ClientConnection::new(Arc::new(cfg), ServerName::try_from("rhyper").map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let mut c = Client::over(Box::new(rustls::StreamOwned::new(conn, tcp)), &n.token).map_err(|e| format!("{}: {e}", n.address))?;
    c.request("ping", json!({})).map_err(|e| format!("node {}: {e}", n.name))?;
    Ok((c, sock))
}

fn registry() -> std::path::PathBuf { runtime_dir().join("nodes.json") }

/// Serializes read-modify-write of nodes.json.
static REGISTRY: Mutex<()> = Mutex::new(());

/// The added nodes. nodes.json holds their tokens, so it is sealed like the other secrets (older plaintext files are sealed on read).
pub fn list() -> Vec<Node> {
    crate::secret::read(&registry()).ok().and_then(|s| serde_json::from_slice(&s).ok()).unwrap_or_default()
}

fn save(nodes: &[Node]) -> Result<(), String> {
    std::fs::create_dir_all(runtime_dir()).map_err(|e| e.to_string())?;
    crate::secret::write(&registry(), &zeroize::Zeroizing::new(serde_json::to_vec_pretty(nodes).map_err(|e| e.to_string())?))
}

pub fn get(name: &str) -> Result<Node, String> {
    list().into_iter().find(|n| n.name == name).ok_or_else(|| format!("unknown node: {name}"))
}

/// Node tools, handled by the local daemon only.
pub fn call(tool: &str, a: &Value) -> Option<Result<String, String>> {
    let s = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_string).ok_or(format!("missing argument: {k}"));
    Some(match tool {
        "node_add" => (|| {
            let n = Node { name: s("name")?, address: s("address")?, fingerprint: s("fingerprint")?.to_lowercase(), token: s("token")? };
            crate::vm::valid_name(&n.name)?;
            if list().iter().any(|x| x.name == n.name) { return Err(format!("node {} already exists", n.name)); }
            connect(&n)?; // only reachable, authenticated nodes are saved
            let _g = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
            let mut all = list();
            if all.iter().any(|x| x.name == n.name) { return Err(format!("node {} already exists", n.name)); }
            all.push(n.clone());
            save(&all).map(|_| format!("added node {}", n.name))
        })(),
        "node_remove" => (|| {
            let name = s("name")?;
            let _g = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
            let mut all = list();
            let before = all.len();
            all.retain(|x| x.name != name);
            if all.len() == before { return Err(format!("unknown node: {name}")); }
            POOL.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).remove(&name);
            save(&all).map(|_| format!("removed node {name}"))
        })(),
        // probed in parallel: an offline node costs its connect timeout once, not once per node
        "node_list" => Ok(serde_json::to_string_pretty(&std::thread::scope(|sc| {
            let probes: Vec<_> = list().into_iter().map(|n| sc.spawn(move || {
                let t = std::time::Instant::now();
                let err = connect(&n).err();
                let ms = err.is_none().then(|| t.elapsed().as_millis() as u64);
                json!({ "name": n.name, "address": n.address, "fingerprint": n.fingerprint, "online": err.is_none(), "latency_ms": ms, "error": err })
            })).collect();
            probes.into_iter().filter_map(|h| h.join().ok()).collect::<Vec<_>>()
        })).unwrap_or_default()),
        "node_info" => identity().map(|(cert, _, token)| serde_json::to_string_pretty(&json!({ "fingerprint": fingerprint(&cert), "token": token, "listen": crate::daemon::LISTEN.get() })).unwrap_or_default()),
        _ => return None,
    })
}

/// Open connections to nodes, reused by forward(): a TLS handshake and token check per call is slow.
static POOL: Mutex<Option<HashMap<String, (Client, TcpStream)>>> = Mutex::new(None);

/// How long a node may take to answer a tool: listings and status are polled and must not hang on a dead node;
/// tools that copy disks, install or wait for a guest run for as long as they need.
fn reply_timeout(tool: &str, args: &Value) -> Duration {
    let reads = crate::daemon::quiet(tool) && (tool != "vm_checkpoint" || args["op"] == "list");
    Duration::from_secs(if reads { 120 } else { 6 * 3600 })
}

/// Runs a VM tool on a node, over a pooled connection when one is open and still answers.
pub fn forward(node: &str, tool: &str, args: &Value) -> Result<String, String> {
    let mut args = args.clone();
    if let Some(o) = args.as_object_mut() { o.remove("node"); }
    let n = get(node)?;
    let pooled = POOL.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).remove(node);
    // a connection that does not answer a ping is dropped, so the call itself is never sent twice
    let (mut c, sock) = match pooled.and_then(|(mut c, s)| { s.set_read_timeout(Some(Duration::from_secs(120))).ok()?; c.request("ping", json!({})).ok().map(|_| (c, s)) }) {
        Some(c) => c,
        None => connect_retry(&n)?,
    };
    let wait = reply_timeout(tool, &args);
    sock.set_read_timeout(Some(wait)).map_err(|e| e.to_string())?;
    let r = c.tool(tool, args);
    match r {
        // the reply may still come: this connection is out of step and is dropped, never reused
        Err(e) if e.starts_with(crate::daemon::CONNECTION) => Err(format!("node {node} did not answer {tool} within {} s, or the connection broke; the tool may still be running there ({})", wait.as_secs(), &e[crate::daemon::CONNECTION.len()..])),
        r => {
            POOL.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(node.to_string(), (c, sock));
            r
        }
    }
}

const UNREACHABLE: &str = "unreachable:";

/// Connects, retrying after 0.5, 1 and 2 s when the node cannot be reached
/// (not on fingerprint or token failures, which a retry cannot fix).
fn connect_retry(n: &Node) -> Result<(Client, TcpStream), String> {
    let mut r = connect_sock(n);
    for ms in [500, 1000, 2000] {
        if !r.as_ref().is_err_and(|e| e.starts_with(UNREACHABLE)) { break; }
        std::thread::sleep(Duration::from_millis(ms));
        r = connect_sock(n);
    }
    r
}

#[cfg(test)]
mod tests {
    #[test]
    fn polled_tools_get_a_short_wait() {
        use serde_json::json;
        let secs = |t: &str, a| super::reply_timeout(t, &a).as_secs();
        assert_eq!((secs("vm_list", json!({})), secs("vm_checkpoint", json!({ "op": "list" }))), (120, 120));
        assert!(secs("vm_checkpoint", json!({ "op": "create" })) > 3600 && secs("disk_convert", json!({})) > 3600);
    }

    #[test]
    fn fingerprint_is_sha256_hex() {
        assert_eq!(super::fingerprint(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}

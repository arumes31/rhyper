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
use std::sync::Arc;
use std::time::Duration;

// ring: aws-lc-rs (the post-quantum default) needs CMake and NASM to build on Windows.
#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub fn fingerprint(der: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, der).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn read_or_create(name: &str, make: impl FnOnce() -> Vec<u8>) -> Vec<u8> {
    let p = runtime_dir().join(name);
    crate::secret::read(&p).unwrap_or_else(|_| {
        let v = make();
        std::fs::create_dir_all(runtime_dir()).expect("create runtime dir");
        crate::secret::write(&p, &v).expect("write identity file");
        v
    })
}

/// This node's TLS certificate and key (DER) and remote token, created on first use.
// The key and token are DPAPI-protected for the daemon's user: a daemon running as another user (a service) creates its own.
pub fn identity() -> (Vec<u8>, Vec<u8>, String) {
    let pair = || {
        let c = rcgen::generate_simple_self_signed(vec!["rhyper".to_string()]).expect("generate certificate");
        (c.cert.der().to_vec(), c.key_pair.serialize_der())
    };
    let cert_path = runtime_dir().join("tls_cert.der");
    if !cert_path.exists() {
        let (c, k) = pair();
        std::fs::create_dir_all(runtime_dir()).expect("create runtime dir");
        crate::secret::write(&runtime_dir().join("tls_key.der"), &k).expect("write key");
        std::fs::write(&cert_path, c).expect("write cert");
    }
    let token = read_or_create("remote_token", || {
        let mut b = [0u8; 32];
        getrandom::fill(&mut b).expect("OS random generator");
        b.iter().map(|x| format!("{x:02x}")).collect::<String>().into_bytes()
    });
    (std::fs::read(cert_path).unwrap(), crate::secret::read(&runtime_dir().join("tls_key.der")).expect("read TLS key"), String::from_utf8(token).unwrap())
}

pub fn server_config() -> Arc<rustls::ServerConfig> {
    let (cert, key, _) = identity();
    Arc::new(
        rustls::ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions().unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(cert)], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)))
            .expect("TLS server config"),
    )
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
pub fn connect(n: &Node) -> Result<Client, String> {
    let p = provider();
    let cfg = rustls::ClientConfig::builder_with_provider(p.clone())
        .with_safe_default_protocol_versions().unwrap()
        .dangerous().with_custom_certificate_verifier(Arc::new(Pinned(n.fingerprint.clone(), p)))
        .with_no_client_auth();
    let addr = n.address.to_socket_addrs().map_err(|e| format!("{}: {e}", n.address))?.next().ok_or("address did not resolve")?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| format!("{UNREACHABLE} {}: {e}", n.address))?;
    tcp.set_read_timeout(Some(Duration::from_secs(120))).ok();
    let conn = rustls::ClientConnection::new(Arc::new(cfg), ServerName::try_from("rhyper").unwrap()).map_err(|e| e.to_string())?;
    let mut c = Client::over(Box::new(rustls::StreamOwned::new(conn, tcp)), &n.token).map_err(|e| format!("{}: {e}", n.address))?;
    c.request("ping", json!({})).map_err(|e| format!("node {}: {e}", n.name))?;
    Ok(c)
}

fn registry() -> std::path::PathBuf { runtime_dir().join("nodes.json") }

pub fn list() -> Vec<Node> {
    std::fs::read_to_string(registry()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save(nodes: &[Node]) -> Result<(), String> {
    std::fs::create_dir_all(runtime_dir()).map_err(|e| e.to_string())?;
    std::fs::write(registry(), serde_json::to_string_pretty(nodes).unwrap()).map_err(|e| e.to_string())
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
            let mut all = list();
            if all.iter().any(|x| x.name == n.name) { return Err(format!("node {} already exists", n.name)); }
            connect(&n)?; // only reachable, authenticated nodes are saved
            all.push(n.clone());
            save(&all).map(|_| format!("added node {}", n.name))
        })(),
        "node_remove" => (|| {
            let name = s("name")?;
            let mut all = list();
            let before = all.len();
            all.retain(|x| x.name != name);
            if all.len() == before { return Err(format!("unknown node: {name}")); }
            save(&all).map(|_| format!("removed node {name}"))
        })(),
        "node_list" => Ok(serde_json::to_string_pretty(&list().into_iter().map(|n| {
            let t = std::time::Instant::now();
            let err = connect(&n).err();
            let ms = err.is_none().then(|| t.elapsed().as_millis() as u64);
            json!({ "name": n.name, "address": n.address, "fingerprint": n.fingerprint, "online": err.is_none(), "latency_ms": ms, "error": err })
        }).collect::<Vec<_>>()).unwrap()),
        "node_info" => {
            let (cert, _, token) = identity();
            Ok(serde_json::to_string_pretty(&json!({ "fingerprint": fingerprint(&cert), "token": token, "listen": std::env::var("RHYPER_LISTEN").ok() })).unwrap())
        }
        _ => return None,
    })
}

/// Runs a VM tool on a node.
// shortcut: one TLS connection per call; keep connections open if per-call latency matters.
pub fn forward(node: &str, tool: &str, args: &Value) -> Result<String, String> {
    let mut args = args.clone();
    if let Some(o) = args.as_object_mut() { o.remove("node"); }
    connect_retry(&get(node)?)?.tool(tool, args)
}

const UNREACHABLE: &str = "unreachable:";

/// Connects, retrying after 0.5, 1 and 2 s when the node cannot be reached
/// (not on fingerprint or token failures, which a retry cannot fix).
fn connect_retry(n: &Node) -> Result<Client, String> {
    let mut r = connect(n);
    for ms in [500, 1000, 2000] {
        if !r.as_ref().is_err_and(|e| e.starts_with(UNREACHABLE)) { break; }
        std::thread::sleep(Duration::from_millis(ms));
        r = connect(n);
    }
    r
}

#[cfg(test)]
mod tests {
    #[test]
    fn fingerprint_is_sha256_hex() {
        assert_eq!(super::fingerprint(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}

//! Connection setup: plain TCP, TLS with fingerprint pinning, trust and ticket
//! stores.
//!
//! Trust is trust-on-first-use, like the reference client: `fcc trust -y`
//! records the SHA-256 fingerprint of the server certificate, and later
//! connections refuse a different certificate. `--insecure` bypasses the pin
//! for throwaway test servers.

use crate::protocol::{decode, encode, Message};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

/// The single message a cancelled session returns. It is intentionally short
/// and stable so the GUI can distinguish a real cancellation from a transport
/// failure when it updates the activity entry.
pub const CANCELLED: &str = "Operation cancelled";

pub fn cancelled_message() -> String {
    CANCELLED.to_string()
}

/// A handle the front end can keep while a command runs. Cancelling sets the
/// flag and shuts down the registered socket, which wakes a blocked protocol
/// read instead of leaving the worker waiting for the server or the timeout.
#[derive(Clone, Default)]
pub struct CancelToken {
    inner: Arc<CancelState>,
}

#[derive(Default)]
struct CancelState {
    cancelled: AtomicBool,
    socket: Mutex<Option<TcpStream>>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::SeqCst)
    }

    /// Set the flag and shut down the active socket. Shutting down a cloned
    /// handle closes the same connection, so a read on the original stream
    /// returns immediately.
    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut slot) = self.inner.socket.lock() {
            if let Some(stream) = slot.take() {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
    }

    /// Replace the registered socket. Only one session runs per token at a
    /// time, so the newest registration is the one a cancel must interrupt.
    pub(crate) fn register(&self, stream: &TcpStream) -> Result<(), String> {
        let clone = stream
            .try_clone()
            .map_err(|error| format!("register cancel socket: {error}"))?;
        let mut slot = self
            .inner
            .socket
            .lock()
            .map_err(|_| "cancellation state is unavailable".to_string())?;
        // Check while holding the slot lock: cancel() takes the same lock, so
        // a socket registered after cancellation is caught and never left
        // blocking.
        if self.is_cancelled() {
            return Err(cancelled_message());
        }
        *slot = Some(clone);
        if self.is_cancelled() {
            if let Some(stream) = slot.take() {
                let _ = stream.shutdown(Shutdown::Both);
            }
            return Err(cancelled_message());
        }
        Ok(())
    }
}

/// A parsed `P4PORT`-style address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerAddr {
    pub host: String,
    pub port: u16,
    pub tls: bool,
}

impl ServerAddr {
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let (tls, rest) = if let Some(rest) = s.strip_prefix("ssl:") {
            (true, rest)
        } else if let Some(rest) = s.strip_prefix("tcp:") {
            (false, rest)
        } else {
            (false, s)
        };

        let (host, port) = if let Some(rest) = rest.strip_prefix('[') {
            let Some((host, tail)) = rest.split_once(']') else {
                return Err(format!(
                    "invalid server address '{s}' (missing ']' in IPv6 host)"
                ));
            };
            let Some(port) = tail.strip_prefix(':') else {
                return Err(format!(
                    "invalid server address '{s}' (expected [ipv6]:port)"
                ));
            };
            (host, port)
        } else {
            match rest.rsplit_once(':') {
                Some((h, p)) if !h.is_empty() && !p.is_empty() && !h.contains(':') => (h, p),
                _ => return Err(format!("invalid server address '{s}' (expected host:port)")),
            }
        };
        let port: u16 = port
            .parse()
            .map_err(|_| format!("invalid port in server address '{s}'"))?;
        Ok(Self {
            host: host.to_string(),
            port,
            tls,
        })
    }

    /// Stable key used in trust and ticket files.
    pub fn key(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

pub fn home_file(name: &str) -> PathBuf {
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        PathBuf::from(home).join(name)
    } else {
        PathBuf::from(name)
    }
}

pub fn trust_path() -> PathBuf {
    std::env::var_os("FORCECRAFT_TRUST")
        .map(PathBuf::from)
        .or_else(|| crate::config::env_p4("P4TRUST").map(PathBuf::from))
        .unwrap_or_else(|| home_file(".forcecraft_trust"))
}

pub fn tickets_path() -> PathBuf {
    crate::config::env_p4("P4TICKETS")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("FORCECRAFT_TICKETS").map(PathBuf::from))
        .unwrap_or_else(|| home_file(".forcecraft_tickets"))
}

pub fn fingerprint(der: &[u8]) -> String {
    Sha256::digest(der)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

fn normalise(fp: &str) -> String {
    fp.chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect::<String>()
        .to_ascii_lowercase()
}

/// The trust-on-first-use store: one `host:port fingerprint` line per server.
pub struct TrustStore {
    path: PathBuf,
    entries: Vec<(String, String)>,
}

impl TrustStore {
    pub fn load_from(path: &Path) -> Self {
        let path = path.to_path_buf();
        let mut entries = Vec::new();
        if let Ok(text) = fs::read_to_string(&path) {
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some((key, fp)) = line.split_once(char::is_whitespace) {
                    entries.push((key.to_string(), normalise(fp)));
                }
            }
        }
        Self { path, entries }
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }

    pub fn set(&mut self, key: &str, fp: &str) {
        let fp = normalise(fp);
        if let Some(slot) = self.entries.iter_mut().find(|(k, _)| k == key) {
            slot.1 = fp;
        } else {
            self.entries.push((key.to_string(), fp));
        }
        self.save();
    }

    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|(k, _)| k != key);
        let removed = self.entries.len() != before;
        if removed {
            self.save();
        }
        removed
    }

    pub fn entries(&self) -> &[(String, String)] {
        &self.entries
    }

    fn save(&self) {
        let mut text = String::from("# forcecraft trust store v1\n");
        for (key, fp) in &self.entries {
            text.push_str(key);
            text.push(' ');
            text.push_str(fp);
            text.push('\n');
        }
        let _ = write_private(&self.path, text.as_bytes());
    }
}

/// Ticket store in the familiar `host:port=user:ticket` line format.
pub struct TicketStore {
    path: PathBuf,
    entries: Vec<(String, String, String)>, // server, user, ticket
}

impl TicketStore {
    pub fn load_from(path: &Path) -> Self {
        let path = path.to_path_buf();
        let mut entries = Vec::new();
        if let Ok(text) = fs::read_to_string(&path) {
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let Some((server, rest)) = line.split_once('=') else {
                    continue;
                };
                let Some((user, ticket)) = rest.split_once(':') else {
                    continue;
                };
                entries.push((server.to_string(), user.to_string(), ticket.to_string()));
            }
        }
        Self { path, entries }
    }

    pub fn get(&self, server: &str, user: &str) -> Option<String> {
        self.entries
            .iter()
            .find(|(s, u, _)| s == server && u == user)
            .map(|(_, _, t)| t.clone())
    }

    pub fn set(&mut self, server: &str, user: &str, ticket: &str) {
        if let Some(slot) = self
            .entries
            .iter_mut()
            .find(|(s, u, _)| s == server && u == user)
        {
            slot.2 = ticket.to_string();
        } else {
            self.entries
                .push((server.to_string(), user.to_string(), ticket.to_string()));
        }
        self.save();
    }

    pub fn remove(&mut self, server: &str, user: &str) {
        self.entries
            .retain(|(s, u, _)| !(s == server && u == user));
        self.save();
    }

    fn save(&self) {
        let mut text = String::new();
        for (server, user, ticket) in &self.entries {
            text.push_str(server);
            text.push('=');
            text.push_str(user);
            text.push(':');
            text.push_str(ticket);
            text.push('\n');
        }
        let _ = write_private(&self.path, text.as_bytes());
    }
}

fn write_private(path: &PathBuf, data: &[u8]) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        // Create the file already private so there is no readable window.
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(data)?;
        // Tighten an existing file that predates this code.
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, data)
    }
}

pub enum TrustPolicy {
    /// Accept and record whatever certificate is presented (`fcc trust`).
    AcceptAny,
    /// Require the pinned fingerprint, or any certificate with `--insecure`.
    Verify { pinned: Option<String>, insecure: bool },
}

struct FingerprintVerifier {
    expected: Option<String>,
    accept_any: bool,
}

impl std::fmt::Debug for FingerprintVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FingerprintVerifier")
    }
}

impl ServerCertVerifier for FingerprintVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if self.accept_any {
            return Ok(ServerCertVerified::assertion());
        }
        let got = normalise(&fingerprint(end_entity.as_ref()));
        match &self.expected {
            Some(want) if normalise(want) == got => Ok(ServerCertVerified::assertion()),
            Some(want) => Err(rustls::Error::General(format!(
                "server certificate fingerprint changed (expected {}, got {}); \
                 remove the old pin with `fcc trust -d` only if this is intentional",
                want, got
            ))),
            None => Err(rustls::Error::General(format!(
                "unknown server certificate {}; run `fcc trust -y` to accept it",
                fingerprint(end_entity.as_ref())
            ))),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        // The fingerprint pins the exact certificate, but the CertificateVerify
        // signature still has to prove possession of its private key; skipping
        // this would let anyone replay a public certificate.
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        use rustls::crypto::ring::default_provider;
        default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn ensure_provider() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

pub enum Conn {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(s) => s.read(buf),
            Conn::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(s) => s.write(buf),
            Conn::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Conn::Plain(s) => s.flush(),
            Conn::Tls(s) => s.flush(),
        }
    }
}

pub struct Link {
    pub conn: Conn,
    pub cert: Option<Vec<u8>>,
}

pub fn connect(addr: &ServerAddr, policy: TrustPolicy) -> Result<Link, String> {
    connect_with_cancel(addr, policy, None)
}

pub fn connect_with_cancel(
    addr: &ServerAddr,
    policy: TrustPolicy,
    cancel: Option<&CancelToken>,
) -> Result<Link, String> {
    if let Some(token) = cancel {
        if token.is_cancelled() {
            return Err(cancelled_message());
        }
    }
    if addr.tls {
        connect_tls(addr, policy, cancel)
    } else {
        let tcp = TcpStream::connect((addr.host.as_str(), addr.port))
            .map_err(|e| format!("connect {}:{}: {e}", addr.host, addr.port))?;
        tcp.set_nodelay(true).ok();
        tcp.set_read_timeout(Some(Duration::from_secs(120))).ok();
        tcp.set_write_timeout(Some(Duration::from_secs(120))).ok();
        if let Some(token) = cancel {
            token.register(&tcp)?;
        }
        Ok(Link {
            conn: Conn::Plain(tcp),
            cert: None,
        })
    }
}

fn connect_tls(
    addr: &ServerAddr,
    policy: TrustPolicy,
    cancel: Option<&CancelToken>,
) -> Result<Link, String> {
    ensure_provider();

    let (expected, accept_any) = match policy {
        TrustPolicy::AcceptAny => (None, true),
        TrustPolicy::Verify { pinned, insecure } => (pinned, insecure),
    };
    let verifier = Arc::new(FingerprintVerifier {
        expected,
        accept_any,
    });
    let builder = ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(verifier);
    let client_cert = std::env::var_os("FORCECRAFT_TLS_CLIENT_CERT").map(std::path::PathBuf::from);
    let client_key = std::env::var_os("FORCECRAFT_TLS_CLIENT_KEY").map(std::path::PathBuf::from);
    let config = match (client_cert, client_key) {
        (Some(cert_path), Some(key_path)) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = fs::metadata(&key_path) {
                    if meta.permissions().mode() & 0o077 != 0 {
                        eprintln!(
                            "fcc: warning: client private key {} is readable by other users",
                            key_path.display()
                        );
                    }
                }
            }
            let certs = rustls_pemfile::certs(&mut std::io::BufReader::new(
                fs::File::open(&cert_path)
                    .map_err(|e| format!("open {}: {e}", cert_path.display()))?,
            ))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("read client certificate: {e}"))?;
            let key = rustls_pemfile::private_key(&mut std::io::BufReader::new(
                fs::File::open(&key_path)
                    .map_err(|e| format!("open {}: {e}", key_path.display()))?,
            ))
            .map_err(|e| format!("read client key: {e}"))?
            .ok_or_else(|| format!("no private key in {}", key_path.display()))?;
            builder
                .with_client_auth_cert(certs, key)
                .map_err(|e| format!("client certificate: {e}"))?
        }
        (None, None) => builder.with_no_client_auth(),
        _ => {
            return Err(
                "set both FORCECRAFT_TLS_CLIENT_CERT and FORCECRAFT_TLS_CLIENT_KEY".to_string(),
            )
        }
    };

    let name = ServerName::try_from(addr.host.clone())
        .map_err(|_| format!("invalid TLS server name '{}'", addr.host))?;
    let conn = ClientConnection::new(Arc::new(config), name)
        .map_err(|e| format!("TLS setup failed: {e}"))?;

    let tcp = TcpStream::connect((addr.host.as_str(), addr.port))
        .map_err(|e| format!("connect {}:{}: {e}", addr.host, addr.port))?;
    tcp.set_nodelay(true).ok();
    tcp.set_read_timeout(Some(Duration::from_secs(120))).ok();
    tcp.set_write_timeout(Some(Duration::from_secs(120))).ok();
    if let Some(token) = cancel {
        // Register the raw socket before the handshake so a cancel also wakes
        // a TLS read, not just a plain one.
        token.register(&tcp)?;
    }

    let mut stream = rustls::StreamOwned::new(conn, tcp);
    // Drive the handshake now so certificate errors name the right step.
    stream
        .flush()
        .map_err(|e| format!("TLS handshake with {}:{} failed: {e}", addr.host, addr.port))?;
    if let Some(token) = cancel {
        if token.is_cancelled() {
            return Err(cancelled_message());
        }
    }
    let cert = stream
        .conn
        .peer_certificates()
        .and_then(|certs| certs.first().map(|c| c.as_ref().to_vec()));

    Ok(Link {
        conn: Conn::Tls(Box::new(stream)),
        cert,
    })
}

/// Perform the protocol greeting and return the server's capabilities.
pub fn greet(conn: &mut Conn, addr: &ServerAddr, user: &str, client: &str, cwd: &str) -> Result<Message, String> {
    let mut hello = Message::new();
    hello
        .put("cmpfile", "")
        .put("altSync", "")
        .put("client", client)
        .put("api", "99999")
        .put("enableStreams", "")
        .put("enableGraph", "")
        .put("expandAndmaps", "")
        .put("chunking", "")
        .put("host", hostname())
        .put("port", addr.key())
        .put("sndbuf", "0")
        .put("rcvbuf", "0")
        .put("autoTune", "1");
    let _ = (user, cwd);
    hello.put("func", "protocol");
    conn.write_all(&encode(&hello))
        .map_err(|e| format!("send protocol greeting: {e}"))?;
    conn.flush().ok();

    let reply = decode(conn)
        .map_err(|e| format!("read protocol greeting: {e}"))?
        .ok_or("server closed the connection during the handshake")?;
    if reply.func() != Some("protocol") {
        return Err(format!(
            "unexpected handshake reply '{}'",
            reply.func().unwrap_or("(none)")
        ));
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ipv4_and_ipv6() {
        let a = ServerAddr::parse("ssl:example.com:1666").unwrap();
        assert_eq!((a.host.as_str(), a.port, a.tls), ("example.com", 1666, true));
        assert_eq!(a.key(), "example.com:1666");

        let b = ServerAddr::parse("[::1]:1666").unwrap();
        assert_eq!((b.host.as_str(), b.port, b.tls), ("::1", 1666, false));
        assert_eq!(b.key(), "[::1]:1666");

        let c = ServerAddr::parse("ssl:[2001:db8::1]:1666").unwrap();
        assert!(c.tls);
        assert_eq!(c.host, "2001:db8::1");
        assert_eq!(c.key(), "[2001:db8::1]:1666");

        assert!(ServerAddr::parse("2001:db8::1").is_err());
        assert!(ServerAddr::parse("[::1]1666").is_err());
    }
}

pub fn hostname() -> String {
    if let Ok(h) = std::env::var("HOSTNAME") {
        if !h.is_empty() {
            return h;
        }
    }
    if let Ok(h) = fs::read_to_string("/proc/sys/kernel/hostname") {
        let h = h.trim();
        if !h.is_empty() {
            return h.to_string();
        }
    }
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "localhost".to_string())
}

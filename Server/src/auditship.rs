//! Non-blocking delivery of audit JSON lines to an external collector.
//!
//! Set `FORCECRAFT_AUDIT_SHIP` to `udp://host:port`, `tcp://host:port` or
//! `tls://host:port` (IPv4, bracketed IPv6 or a hostname). The local
//! `FORCECRAFT_AUDIT_LOG` file and the network collector are independent;
//! either or both can be enabled.
//!
//! Delivery is best effort. Request threads only call [`Shipper::enqueue`],
//! which uses a bounded queue (`FORCECRAFT_AUDIT_SHIP_QUEUE`, default 8192) and
//! never waits: a full queue drops the line and counts it. A background thread
//! performs the network I/O. UDP sends one datagram per line; TCP sends
//! newline-delimited lines, connects lazily and reconnects with a short bounded
//! backoff. Because the queue lives in memory, process exit (including a crash)
//! can drop lines that were queued but not yet sent.
//!
//! `tls://` is an explicit opt-in that requires exactly one trust setting:
//! `FORCECRAFT_AUDIT_SHIP_CA=<ca.pem>` validates the chain and the collector
//! name, while `FORCECRAFT_AUDIT_SHIP_PIN=<sha256>` pins the leaf certificate
//! fingerprint. A missing, unreadable or malformed setting disables shipping
//! instead of sending plaintext. A handshake or verification failure drops the
//! line, counts an error and retries the connection with the same bounded
//! backoff; it never falls back to `tcp://`. TLS options set without `tls://`,
//! or both at once, are rejected for the same reason. UDP is unchanged.
//!
//! The lines carry exactly what the local audit record already carries; the
//! shipper adds no field values or secrets. An invalid or missing
//! `FORCECRAFT_AUDIT_SHIP` disables shipping and, when invalid, logs the parse
//! error once; local file auditing is unaffected. Configuration is read once,
//! on the first audited request.

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use std::io::{BufReader, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const SHIP_ENV: &str = "FORCECRAFT_AUDIT_SHIP";
const QUEUE_ENV: &str = "FORCECRAFT_AUDIT_SHIP_QUEUE";
const CA_ENV: &str = "FORCECRAFT_AUDIT_SHIP_CA";
const PIN_ENV: &str = "FORCECRAFT_AUDIT_SHIP_PIN";
const DEFAULT_QUEUE: usize = 8192;
const MIN_BACKOFF: Duration = Duration::from_millis(100);
const MAX_BACKOFF: Duration = Duration::from_secs(2);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
/// Connection and handshake attempts per queued line before it is dropped.
/// The worker keeps running, so the next line starts a fresh bounded attempt.
const TLS_CONNECT_ATTEMPTS: usize = 3;

static SHIPPER: OnceLock<Option<Shipper>> = OnceLock::new();

/// The process-wide shipper, initialized from the environment on first use.
///
/// Returns `None` when `FORCECRAFT_AUDIT_SHIP` is absent, empty or invalid.
pub fn shipper() -> Option<&'static Shipper> {
    SHIPPER.get_or_init(Shipper::from_env).as_ref()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Protocol {
    Udp,
    Tcp,
    Tls,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Endpoint {
    protocol: Protocol,
    target: String,
}

impl Endpoint {
    /// Parse `udp://host:port`, `tcp://host:port` or `tls://host:port` without
    /// resolving the hostname; resolution belongs to the sender thread so the
    /// request path never performs DNS work.
    fn parse(spec: &str) -> Result<Self, String> {
        let spec = spec.trim();
        let (protocol, target) = if let Some(target) = spec.strip_prefix("udp://") {
            (Protocol::Udp, target)
        } else if let Some(target) = spec.strip_prefix("tcp://") {
            (Protocol::Tcp, target)
        } else if let Some(target) = spec.strip_prefix("tls://") {
            (Protocol::Tls, target)
        } else {
            return Err("expected udp://, tcp:// or tls:// host:port".to_string());
        };
        let target = target.trim_end_matches('/');
        if target.is_empty() {
            return Err("missing host:port".to_string());
        }
        validate_host_port(target)?;
        Ok(Self {
            protocol,
            target: target.to_string(),
        })
    }
}

/// Syntactic `host:port` validation. Hostnames are not resolved here.
fn validate_host_port(target: &str) -> Result<(), String> {
    let (host, port, bracketed) = if let Some(rest) = target.strip_prefix('[') {
        let end = rest
            .find(']')
            .ok_or_else(|| "unclosed IPv6 bracket".to_string())?;
        let host = &rest[..end];
        let port = rest[end + 1..]
            .strip_prefix(':')
            .ok_or_else(|| "missing port".to_string())?;
        (host, port, true)
    } else {
        let (host, port) = target
            .rsplit_once(':')
            .ok_or_else(|| "missing port".to_string())?;
        (host, port, false)
    };
    if host.is_empty() {
        return Err("missing host".to_string());
    }
    if !bracketed && host.contains(':') {
        return Err("IPv6 addresses must be bracketed".to_string());
    }
    let port: u16 = port
        .parse()
        .map_err(|_| format!("invalid port {port:?}"))?;
    if port == 0 {
        return Err("port 0 is not usable".to_string());
    }
    Ok(())
}

/// TLS trust and identity for a `tls://` collector, resolved once at startup.
///
/// The plan owns the rustls configuration and the name presented for chain
/// verification. It is built before the worker starts, so a bad CA file or pin
/// disables shipping instead of surfacing after the first handshake.
struct TlsPlan {
    config: Arc<rustls::ClientConfig>,
    server_name: ServerName<'static>,
}

/// Pin the exact leaf certificate by SHA-256 fingerprint.
///
/// The fingerprint is an explicit out-of-band pin, not a CA fallback: any other
/// certificate is rejected even if a public CA could have signed it. Signature
/// checks still run, so a copied public certificate cannot stand in for the
/// collector's key.
struct PinVerifier {
    expected: String,
}

impl std::fmt::Debug for PinVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PinVerifier")
    }
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let got = cert_fingerprint(end_entity.as_ref());
        if got == self.expected {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(format!(
                "audit collector certificate fingerprint changed (expected {}, got {})",
                self.expected, got
            )))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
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
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// SHA-256 of a DER certificate as 64 lowercase hex characters.
fn cert_fingerprint(der: &[u8]) -> String {
    Sha256::digest(der)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Return the lowercase, separator-free form of a configured pin.
///
/// Only a complete 32-byte digest is a pin. Short, long or non-hex values are
/// rejected at configuration time instead of being truncated into something
/// that can never match.
fn canonical_pin(value: &str) -> Option<String> {
    let hex: String = value
        .chars()
        .filter(|c| !matches!(c, ':' | '-' | ' ' | '\t'))
        .collect();
    if hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(hex.to_ascii_lowercase())
    } else {
        None
    }
}

/// Extract the host portion of an already validated `host:port` target.
fn target_host(target: &str) -> Result<&str, String> {
    if let Some(rest) = target.strip_prefix('[') {
        rest.find(']')
            .map(|end| &rest[..end])
            .ok_or_else(|| "unclosed IPv6 bracket".to_string())
    } else {
        target
            .rsplit_once(':')
            .map(|(host, _)| host)
            .ok_or_else(|| "missing port".to_string())
    }
}

/// Load every certificate in `path` as a trust anchor. An absent, unreadable,
/// malformed or empty file is an error, never an empty trust store that would
/// fail later with a less specific message.
fn load_ca_roots(path: &str) -> Result<rustls::RootCertStore, String> {
    let file = std::fs::File::open(path).map_err(|error| format!("{CA_ENV} {path}: {error}"))?;
    let mut roots = rustls::RootCertStore::empty();
    let mut count = 0usize;
    for cert in rustls_pemfile::certs(&mut BufReader::new(file)) {
        let cert = cert.map_err(|error| format!("{CA_ENV} {path}: {error}"))?;
        roots
            .add(cert)
            .map_err(|error| format!("{CA_ENV} {path}: {error}"))?;
        count += 1;
    }
    if count == 0 {
        return Err(format!("{CA_ENV} {path} contains no certificates"));
    }
    Ok(roots)
}

/// Build the TLS plan for `tls://`. Exactly one of a CA file or a pin is
/// required; both together are ambiguous and rejected rather than ranked.
fn tls_plan(ca: Option<&str>, pin: Option<&str>, target: &str) -> Result<TlsPlan, String> {
    crate::relay::install_crypto();
    let ca = ca.map(str::trim).filter(|value| !value.is_empty());
    let pin = pin.map(str::trim).filter(|value| !value.is_empty());
    let host = target_host(target)?;
    let server_name = ServerName::try_from(host.to_string())
        .map_err(|_| format!("invalid TLS server name {host:?}"))?;
    match (ca, pin) {
        (Some(_), Some(_)) => Err(format!(
            "set only one of {CA_ENV} or {PIN_ENV} for tls://"
        )),
        (None, None) => Err(format!(
            "tls:// requires {CA_ENV}=<ca.pem> or {PIN_ENV}=<sha256 fingerprint>"
        )),
        (Some(path), None) => {
            let roots = load_ca_roots(path)?;
            let config = rustls::ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth();
            Ok(TlsPlan {
                config: Arc::new(config),
                server_name,
            })
        }
        (None, Some(value)) => {
            let expected = canonical_pin(value)
                .ok_or_else(|| format!("{PIN_ENV} is not a SHA-256 fingerprint"))?;
            let config = rustls::ClientConfig::builder()
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(PinVerifier { expected }))
                .with_no_client_auth();
            Ok(TlsPlan {
                config: Arc::new(config),
                server_name,
            })
        }
    }
}

#[derive(Debug, Default)]
struct Counters {
    enqueued: AtomicU64,
    sent: AtomicU64,
    dropped: AtomicU64,
    errors: AtomicU64,
}

/// Snapshot of a shipper's counters.
///
/// `dropped` counts lines lost either because the bounded queue was full or
/// because the sender could not deliver them. `errors` counts delivery
/// failures (connect or write); one line can be dropped per failure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShipStats {
    pub enqueued: u64,
    pub sent: u64,
    pub dropped: u64,
    pub errors: u64,
}

/// A bounded, non-blocking audit-line queue with a background sender.
pub struct Shipper {
    sender: SyncSender<String>,
    counters: Arc<Counters>,
}

impl Shipper {
    fn from_env() -> Option<Self> {
        let spec = std::env::var(SHIP_ENV).ok();
        let queue = std::env::var(QUEUE_ENV).ok();
        let ca = std::env::var(CA_ENV).ok();
        let pin = std::env::var(PIN_ENV).ok();
        Self::from_spec_with_tls(
            spec.as_deref(),
            queue.as_deref(),
            ca.as_deref(),
            pin.as_deref(),
        )
    }

    /// Build a shipper from explicit settings. Split out from [`Self::from_env`]
    /// so tests can configure a collector without touching process env.
    #[cfg(test)]
    fn from_spec(spec: Option<&str>, queue: Option<&str>) -> Option<Self> {
        Self::from_spec_with_tls(spec, queue, None, None)
    }

    /// Build a shipper with explicit TLS trust. A TLS setting with a non-TLS
    /// scheme is a misconfiguration: refusing to start is the only way to keep
    /// a configured CA or pin from silently degrading to plaintext.
    fn from_spec_with_tls(
        spec: Option<&str>,
        queue: Option<&str>,
        ca: Option<&str>,
        pin: Option<&str>,
    ) -> Option<Self> {
        let spec = spec?.trim();
        if spec.is_empty() {
            return None;
        }
        let endpoint = match Endpoint::parse(spec) {
            Ok(endpoint) => endpoint,
            Err(error) => {
                crate::safe_eprintln!("forcecraft: {SHIP_ENV} ignored: {error}");
                return None;
            }
        };
        let tls_options = [ca, pin]
            .into_iter()
            .flatten()
            .any(|value| !value.trim().is_empty());
        let tls = if endpoint.protocol == Protocol::Tls {
            match tls_plan(ca, pin, &endpoint.target) {
                Ok(plan) => Some(plan),
                Err(error) => {
                    crate::safe_eprintln!("forcecraft: {SHIP_ENV} ignored: {error}");
                    return None;
                }
            }
        } else {
            if tls_options {
                crate::safe_eprintln!(
                    "forcecraft: {SHIP_ENV} ignored: {CA_ENV}/{PIN_ENV} require a tls:// collector"
                );
                return None;
            }
            None
        };
        let capacity = queue
            .and_then(|value| value.trim().parse::<usize>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(DEFAULT_QUEUE);
        Self::start(endpoint, capacity, tls)
    }

    fn start(endpoint: Endpoint, capacity: usize, tls: Option<TlsPlan>) -> Option<Self> {
        let (sender, receiver) = sync_channel(capacity);
        let counters = Arc::new(Counters::default());
        let worker_counters = counters.clone();
        let spawned = std::thread::Builder::new()
            .name("forcecraft-audit-ship".to_string())
            .spawn(move || run_sender(endpoint, tls, receiver, worker_counters));
        match spawned {
            Ok(_) => Some(Self { sender, counters }),
            Err(error) => {
                crate::safe_eprintln!("forcecraft: cannot start audit shipper: {error}");
                None
            }
        }
    }

    /// Queue one JSON line. Never waits: a full or closed queue drops the line.
    pub fn enqueue(&self, line: &str) {
        match self.sender.try_send(line.to_string()) {
            Ok(()) => {
                self.counters.enqueued.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.counters.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn stats(&self) -> ShipStats {
        ShipStats {
            enqueued: self.counters.enqueued.load(Ordering::Relaxed),
            sent: self.counters.sent.load(Ordering::Relaxed),
            dropped: self.counters.dropped.load(Ordering::Relaxed),
            errors: self.counters.errors.load(Ordering::Relaxed),
        }
    }

    /// A sender with a live queue but no worker, used to observe overflow.
    #[cfg(test)]
    fn detached(capacity: usize) -> (Self, Receiver<String>) {
        let (sender, receiver) = sync_channel(capacity);
        (
            Self {
                sender,
                counters: Arc::new(Counters::default()),
            },
            receiver,
        )
    }
}

fn run_sender(
    endpoint: Endpoint,
    tls: Option<TlsPlan>,
    receiver: Receiver<String>,
    counters: Arc<Counters>,
) {
    match endpoint.protocol {
        Protocol::Udp => run_udp(&endpoint.target, &receiver, &counters),
        Protocol::Tcp | Protocol::Tls => run_tcp(&endpoint, tls.as_ref(), &receiver, &counters),
    }
}

fn grow_backoff(backoff: Duration) -> Duration {
    (backoff * 2).min(MAX_BACKOFF)
}

fn run_udp(target: &str, receiver: &Receiver<String>, counters: &Counters) {
    let mut destination: Option<(UdpSocket, SocketAddr)> = None;
    let mut backoff = MIN_BACKOFF;
    let mut reported = false;
    while let Ok(line) = receiver.recv() {
        if destination.is_none() {
            match open_udp(target) {
                Ok(pair) => {
                    destination = Some(pair);
                    backoff = MIN_BACKOFF;
                    if reported {
                        crate::safe_eprintln!("forcecraft: audit shipper reached {target}");
                        reported = false;
                    }
                }
                Err(error) => {
                    if !reported {
                        crate::safe_eprintln!(
                            "forcecraft: audit shipper cannot resolve {target}: {error}"
                        );
                        reported = true;
                    }
                    counters.errors.fetch_add(1, Ordering::Relaxed);
                    counters.dropped.fetch_add(1, Ordering::Relaxed);
                    std::thread::sleep(backoff);
                    backoff = grow_backoff(backoff);
                    continue;
                }
            }
        }
        let Some((socket, address)) = destination.as_ref() else {
            continue;
        };
        match socket.send_to(line.as_bytes(), *address) {
            Ok(_) => {
                counters.sent.fetch_add(1, Ordering::Relaxed);
            }
            Err(error) => {
                if !reported {
                    crate::safe_eprintln!(
                        "forcecraft: audit shipper cannot send to {target}: {error}"
                    );
                    reported = true;
                }
                counters.errors.fetch_add(1, Ordering::Relaxed);
                counters.dropped.fetch_add(1, Ordering::Relaxed);
                destination = None;
                std::thread::sleep(backoff);
                backoff = grow_backoff(backoff);
            }
        }
    }
}

fn open_udp(target: &str) -> std::io::Result<(UdpSocket, SocketAddr)> {
    let address = resolve_first(target)?;
    let bind = if address.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(bind)?;
    Ok((socket, address))
}

fn resolve_first(target: &str) -> std::io::Result<SocketAddr> {
    target.to_socket_addrs()?.next().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            "name resolved to no addresses",
        )
    })
}

/// A plain or TLS connection used by the TCP/TLS sender.
enum ShipStream {
    Plain(TcpStream),
    Tls(rustls::StreamOwned<rustls::ClientConnection, TcpStream>),
}

impl Write for ShipStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            ShipStream::Plain(stream) => stream.write(buf),
            ShipStream::Tls(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            ShipStream::Plain(stream) => stream.flush(),
            ShipStream::Tls(stream) => stream.flush(),
        }
    }
}

fn run_tcp(
    endpoint: &Endpoint,
    tls: Option<&TlsPlan>,
    receiver: &Receiver<String>,
    counters: &Counters,
) {
    let target = endpoint.target.as_str();
    let mut stream: Option<ShipStream> = None;
    let mut backoff = MIN_BACKOFF;
    let mut reported = false;
    while let Ok(line) = receiver.recv() {
        if stream.is_none() {
            match open_ship_stream(endpoint, tls) {
                Ok(connected) => {
                    stream = Some(connected);
                    backoff = MIN_BACKOFF;
                    if reported {
                        crate::safe_eprintln!("forcecraft: audit shipper reconnected to {target}");
                        reported = false;
                    }
                }
                Err(error) => {
                    if !reported {
                        crate::safe_eprintln!(
                            "forcecraft: audit shipper cannot connect to {target}: {error}"
                        );
                        reported = true;
                    }
                    counters.errors.fetch_add(1, Ordering::Relaxed);
                    counters.dropped.fetch_add(1, Ordering::Relaxed);
                    std::thread::sleep(backoff);
                    backoff = grow_backoff(backoff);
                    continue;
                }
            }
        }
        let mut bytes = line.into_bytes();
        bytes.push(b'\n');
        let written = match stream.as_mut() {
            Some(connection) => connection.write_all(&bytes).and_then(|()| connection.flush()),
            None => Ok(()),
        };
        match written {
            Ok(()) => {
                counters.sent.fetch_add(1, Ordering::Relaxed);
            }
            Err(error) => {
                if !reported {
                    crate::safe_eprintln!(
                        "forcecraft: audit shipper lost connection to {target}: {error}"
                    );
                    reported = true;
                }
                counters.errors.fetch_add(1, Ordering::Relaxed);
                counters.dropped.fetch_add(1, Ordering::Relaxed);
                stream = None;
                std::thread::sleep(backoff);
                backoff = grow_backoff(backoff);
            }
        }
    }
}

/// Open the stream transport for one queued line. TLS never falls back to
/// plaintext: a failed handshake returns an error and the line is dropped.
fn open_ship_stream(endpoint: &Endpoint, tls: Option<&TlsPlan>) -> Result<ShipStream, String> {
    match endpoint.protocol {
        Protocol::Tcp => connect_tcp(&endpoint.target)
            .map(ShipStream::Plain)
            .map_err(|error| error.to_string()),
        Protocol::Tls => {
            let plan = tls.ok_or_else(|| "missing TLS configuration".to_string())?;
            connect_tls_bounded(&endpoint.target, plan).map(ShipStream::Tls)
        }
        Protocol::Udp => Err("udp is not a stream transport".to_string()),
    }
}

/// Retry a TLS connection a bounded number of times, then give the line up.
/// The retries cover a transient accept/DNS race, not a wrong CA or pin; a
/// verification failure repeats and exhausts the budget without downgrading.
fn connect_tls_bounded(
    target: &str,
    plan: &TlsPlan,
) -> Result<rustls::StreamOwned<rustls::ClientConnection, TcpStream>, String> {
    let mut first = None;
    for attempt in 0..TLS_CONNECT_ATTEMPTS {
        match connect_tls_once(target, plan) {
            Ok(stream) => return Ok(stream),
            Err(error) => {
                // Keep the first failure: it is the one that explains why the
                // collector is unreachable, while later attempts may only see
                // a closed port. A successful retry still returns the stream.
                first.get_or_insert(error);
                if attempt + 1 < TLS_CONNECT_ATTEMPTS {
                    std::thread::sleep(MIN_BACKOFF * (attempt as u32 + 1));
                }
            }
        }
    }
    Err(first.unwrap_or_else(|| "TLS connection failed".to_string()))
}

fn connect_tls_once(
    target: &str,
    plan: &TlsPlan,
) -> Result<rustls::StreamOwned<rustls::ClientConnection, TcpStream>, String> {
    let mut tcp = connect_tcp(target).map_err(|error| error.to_string())?;
    tcp.set_read_timeout(Some(WRITE_TIMEOUT)).ok();
    let mut connection =
        rustls::ClientConnection::new(plan.config.clone(), plan.server_name.clone())
            .map_err(|error| format!("TLS setup failed: {error}"))?;
    // Drive the handshake explicitly so a certificate or name failure is
    // attributed to the connection, before any audit line is written.
    while connection.is_handshaking() {
        let (read, written) = connection
            .complete_io(&mut tcp)
            .map_err(|error| format!("TLS handshake failed: {error}"))?;
        if read == 0 && written == 0 {
            return Err("TLS handshake timed out".to_string());
        }
    }
    let _ = tcp.set_read_timeout(None);
    Ok(rustls::StreamOwned::new(connection, tcp))
}

fn connect_tcp(target: &str) -> std::io::Result<TcpStream> {
    let mut last = None;
    for address in target.to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
                return Ok(stream);
            }
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            "name resolved to no addresses",
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::sync::Mutex;
    use std::thread;
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    /// The environment is process-wide, so env-based tests run one at a time.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// Upper bound for every collector handshake and counter wait.
    const TEST_TIMEOUT: Duration = Duration::from_secs(5);

    /// Accept one connection without letting a broken test block forever.
    fn accept_with_deadline(listener: &TcpListener, deadline: Instant) -> Option<TcpStream> {
        listener.set_nonblocking(true).ok()?;
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).ok()?;
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    return Some(stream);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return None;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return None,
            }
        }
    }

    fn endpoint(protocol: Protocol, target: &str) -> Endpoint {
        Endpoint {
            protocol,
            target: target.to_string(),
        }
    }

    #[test]
    fn parses_udp_and_tcp_endpoints_with_hosts_and_ipv6() {
        assert_eq!(
            Endpoint::parse("udp://127.0.0.1:9000").unwrap(),
            endpoint(Protocol::Udp, "127.0.0.1:9000")
        );
        assert_eq!(
            Endpoint::parse("tcp://collector.example:514").unwrap(),
            endpoint(Protocol::Tcp, "collector.example:514")
        );
        assert_eq!(
            Endpoint::parse("udp://[::1]:9000").unwrap(),
            endpoint(Protocol::Udp, "[::1]:9000")
        );
        assert_eq!(
            Endpoint::parse(" tcp://host:1234/ ").unwrap(),
            endpoint(Protocol::Tcp, "host:1234")
        );
    }

    #[test]
    fn invalid_endpoints_disable_shipping() {
        for spec in [
            "",
            "collector:9000",
            "udp://",
            "udp:///",
            "udp://host",
            "udp://host:",
            "udp://:9000",
            "udp://host:0",
            "udp://host:notaport",
            "http://host:9000",
            "udp://::1:9000",
            "udp://[::1:9000",
        ] {
            assert!(Endpoint::parse(spec).is_err(), "{spec}");
            assert!(
                Shipper::from_spec(Some(spec), None).is_none(),
                "{spec} should not enable shipping"
            );
        }
        assert!(Shipper::from_spec(None, None).is_none());
        assert!(Shipper::from_spec(Some("   "), None).is_none());
    }

    #[test]
    fn env_settings_configure_or_disable_shipping() {
        let _serial = ENV_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        std::env::remove_var(SHIP_ENV);
        std::env::remove_var(QUEUE_ENV);
        std::env::remove_var(CA_ENV);
        std::env::remove_var(PIN_ENV);
        assert!(Shipper::from_env().is_none());

        std::env::set_var(SHIP_ENV, "udp://127.0.0.1:9");
        std::env::set_var(QUEUE_ENV, "4");
        assert!(Shipper::from_env().is_some());

        std::env::set_var(SHIP_ENV, "nonsense");
        assert!(Shipper::from_env().is_none());

        std::env::remove_var(SHIP_ENV);
        std::env::remove_var(QUEUE_ENV);
        std::env::remove_var(CA_ENV);
        std::env::remove_var(PIN_ENV);
    }

    #[test]
    fn udp_ships_one_datagram_per_line() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let address = socket.local_addr().unwrap();
        let shipper = Shipper::from_spec(Some(&format!("udp://{address}")), Some("16"))
            .expect("udp shipper");

        shipper.enqueue("{\"first\":1}");
        shipper.enqueue("{\"second\":2}");

        let mut buffer = [0u8; 1024];
        let mut received = Vec::new();
        for _ in 0..2 {
            let (size, _) = socket.recv_from(&mut buffer).unwrap();
            received.push(String::from_utf8(buffer[..size].to_vec()).unwrap());
        }
        assert_eq!(
            received,
            vec!["{\"first\":1}".to_string(), "{\"second\":2}".to_string()]
        );
        // The send counter is updated after the datagram is handed to the OS;
        // the receiver can observe it first. Wait briefly, but still require 2.
        let deadline = Instant::now() + Duration::from_secs(2);
        while shipper.stats().sent < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(shipper.stats().sent, 2);
    }

    #[test]
    fn full_queue_drops_without_blocking() {
        let (shipper, _receiver) = Shipper::detached(2);
        let started = Instant::now();
        for index in 0..10 {
            shipper.enqueue(&format!("line-{index}"));
        }
        assert!(started.elapsed() < Duration::from_secs(1));

        let stats = shipper.stats();
        assert_eq!(stats.enqueued, 2);
        assert_eq!(stats.dropped, 8);
    }

    #[test]
    fn tcp_ships_newline_delimited_lines() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (lines, received) = mpsc::channel();
        let collector = thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                let _ = lines.send(line.clone());
                line.clear();
            }
        });

        let shipper = Shipper::from_spec(Some(&format!("tcp://{address}")), Some("16"))
            .expect("tcp shipper");
        // The connection is lazy: it is made by the sender when the first line
        // arrives, not here.
        shipper.enqueue("{\"first\":1}");
        shipper.enqueue("{\"second\":2}");

        assert_eq!(
            received.recv_timeout(Duration::from_secs(5)).unwrap(),
            "{\"first\":1}\n"
        );
        assert_eq!(
            received.recv_timeout(Duration::from_secs(5)).unwrap(),
            "{\"second\":2}\n"
        );

        drop(shipper);
        collector.join().unwrap();
    }

    #[test]
    fn tcp_reconnects_after_the_collector_closes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (lines, received) = mpsc::channel();
        let collector = thread::spawn(move || {
            // Read one line from each of two connections, dropping the first so
            // the shipper must reconnect for later lines.
            for _ in 0..2 {
                let Ok((stream, _)) = listener.accept() else {
                    return;
                };
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) > 0 {
                    let _ = lines.send(line);
                }
            }
        });

        let shipper = Shipper::from_spec(Some(&format!("tcp://{address}")), Some("64"))
            .expect("tcp shipper");
        shipper.enqueue("before-close");
        let first = received
            .recv_timeout(Duration::from_secs(5))
            .expect("first connection line");
        assert_eq!(first, "before-close\n");

        // The collector has dropped the first connection. Feed lines slowly so
        // a failed write is noticed and a second connection is made.
        for index in 0..20 {
            shipper.enqueue(&format!("after-close-{index}"));
            thread::sleep(Duration::from_millis(25));
        }
        let second = received
            .recv_timeout(Duration::from_secs(5))
            .expect("line on the reconnected stream");
        assert!(second.starts_with("after-close-"), "{second:?}");

        drop(shipper);
        collector.join().unwrap();
    }

    #[test]
    fn slow_tcp_collector_backpressures_without_blocking_enqueue() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (accepted_tx, accepted_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (lines_tx, lines_rx) = mpsc::channel();
        let collector = thread::spawn(move || {
            let Some(stream) = accept_with_deadline(&listener, Instant::now() + TEST_TIMEOUT)
            else {
                return;
            };
            let _ = accepted_tx.send(());
            // Hold the connection open but stop reading, so the sender fills
            // the socket buffer and the in-process queue.
            let _ = release_rx.recv_timeout(TEST_TIMEOUT);
            let mut reader = BufReader::new(stream);
            let mut line = Vec::new();
            loop {
                line.clear();
                match reader.read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        // The bulk line only exists to make the sender block;
                        // forward the short follow-up lines.
                        if line.len() <= 64
                            && lines_tx
                                .send(String::from_utf8_lossy(&line).into_owned())
                                .is_err()
                        {
                            break;
                        }
                    }
                }
            }
        });

        let shipper = Shipper::from_spec(Some(&format!("tcp://{address}")), Some("8"))
            .expect("tcp shipper");

        // A large first line keeps the worker busy once its socket buffer is
        // full. The collector has accepted but is not reading yet.
        let bulk = "x".repeat(4 * 1024 * 1024);
        shipper.enqueue(&bulk);
        drop(bulk);
        accepted_rx
            .recv_timeout(TEST_TIMEOUT)
            .expect("collector accepted the connection");
        thread::sleep(Duration::from_millis(100));

        let started = Instant::now();
        for index in 0..500 {
            shipper.enqueue(&format!("queued-{index}"));
        }
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "enqueue blocked behind a slow collector"
        );

        let during = shipper.stats();
        assert!(during.dropped > 0, "queue never reported a drop: {during:?}");
        // Each call is either accepted or dropped by the full queue. Worker
        // delivery drops, if any, add to `dropped` on top of that total.
        assert!(
            during.enqueued + during.dropped >= 501,
            "every call must be accounted for: {during:?}"
        );

        // Let the collector drain. The worker must finish the blocked write and
        // deliver lines that were queued while it was stuck.
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + TEST_TIMEOUT;
        let mut resumed = None;
        while Instant::now() < deadline {
            match lines_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(line) if line.starts_with("queued-") => {
                    resumed = Some(line);
                    break;
                }
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(
            resumed.is_some(),
            "worker did not resume after the collector drained: {:?}",
            shipper.stats()
        );

        drop(shipper);
        collector.join().unwrap();
    }

    #[test]
    fn tcp_reconnect_mid_stream_delivers_following_lines() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (lines_tx, lines_rx) = mpsc::channel();
        let (closed_tx, closed_rx) = mpsc::channel();
        let collector = thread::spawn(move || {
            let deadline = Instant::now() + TEST_TIMEOUT;
            let Some(stream) = accept_with_deadline(&listener, deadline) else {
                return;
            };
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) > 0 {
                let _ = lines_tx.send(line.clone());
            }
            // Drop the first connection while the shipper still has lines to
            // write, then accept the replacement connection.
            drop(reader);
            let _ = closed_tx.send(());

            let Some(stream) = accept_with_deadline(&listener, deadline) else {
                return;
            };
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if lines_tx.send(line.clone()).is_err() {
                            break;
                        }
                    }
                }
            }
        });

        let shipper = Shipper::from_spec(Some(&format!("tcp://{address}")), Some("64"))
            .expect("tcp shipper");
        shipper.enqueue("before-close");
        assert_eq!(
            lines_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            "before-close\n"
        );
        closed_rx
            .recv_timeout(TEST_TIMEOUT)
            .expect("collector closed the first connection");
        thread::sleep(Duration::from_millis(50));

        // Feed lines slowly so the worker notices the closed socket, drops the
        // failed write and opens a second connection.
        let mut reconnected = None;
        for index in 0..50 {
            shipper.enqueue(&format!("after-close-{index}"));
            thread::sleep(Duration::from_millis(20));
            match lines_rx.try_recv() {
                Ok(line) if line.starts_with("after-close-") => {
                    reconnected = Some(line);
                    break;
                }
                Ok(_) => {}
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        assert!(
            reconnected.is_some(),
            "no follow-up line arrived after the reconnect: {:?}",
            shipper.stats()
        );

        // Once the queue is empty every accepted line is either sent or lost
        // to a delivery error; each error accounts for one dropped line.
        let deadline = Instant::now() + TEST_TIMEOUT;
        loop {
            let stats = shipper.stats();
            if stats.enqueued == stats.sent + stats.errors && stats.errors >= 1 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "counters never settled: {stats:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(50));
        let stats = shipper.stats();
        assert_eq!(stats.enqueued, stats.sent + stats.errors, "{stats:?}");
        assert!(stats.errors >= 1, "{stats:?}");
        assert!(stats.sent >= 1, "{stats:?}");
        assert!(stats.dropped >= stats.errors, "{stats:?}");

        drop(shipper);
        collector.join().unwrap();
    }

    #[test]
    fn udp_send_error_is_counted_and_worker_recovers() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        let shipper = Shipper::from_spec(Some(&format!("udp://{address}")), Some("64"))
            .expect("udp shipper");

        // A datagram above the UDP payload limit fails in send_to.
        let oversized = "x".repeat(70_000);
        shipper.enqueue(&oversized);
        drop(oversized);

        let deadline = Instant::now() + TEST_TIMEOUT;
        while shipper.stats().errors == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(shipper.stats().errors, 1, "{:?}", shipper.stats());

        // The worker reopens the socket and the queue keeps the follow-up
        // lines, so nothing else is lost or retained without bound.
        for index in 0..20 {
            shipper.enqueue(&format!("small-{index}"));
        }
        let deadline = Instant::now() + TEST_TIMEOUT;
        loop {
            let stats = shipper.stats();
            if stats.sent == 20 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "worker did not recover from the send error: {stats:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            shipper.stats(),
            ShipStats {
                enqueued: 21,
                sent: 20,
                dropped: 1,
                errors: 1,
            }
        );

        drop(shipper);
    }

    #[test]
    fn tcp_connect_errors_do_not_block_enqueue_or_panic() {
        // Bind and release a port so the shipper has a refused target.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);

        let shipper = Shipper::from_spec(Some(&format!("tcp://{address}")), Some("4"))
            .expect("tcp shipper");
        let started = Instant::now();
        for index in 0..100 {
            shipper.enqueue(&format!("line-{index}"));
        }
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "enqueue blocked while the target refused connections"
        );
        let stats = shipper.stats();
        assert!(stats.enqueued <= 100, "{stats:?}");
        assert!(stats.dropped > 0, "{stats:?}");
        // Queue drops plus accepted lines cover every call; worker drops add
        // one more `dropped` per failed connection.
        assert!(stats.enqueued + stats.dropped >= 100, "{stats:?}");

        let deadline = Instant::now() + TEST_TIMEOUT;
        loop {
            let stats = shipper.stats();
            if stats.errors >= 1 && stats.enqueued == stats.sent + stats.errors {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "worker never settled: {stats:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(50));
        let stats = shipper.stats();
        assert!(stats.errors >= 1, "{stats:?}");
        assert_eq!(stats.enqueued, stats.sent + stats.errors, "{stats:?}");
        assert_eq!(
            stats.enqueued + stats.dropped - stats.errors,
            100,
            "every call must be accounted for: {stats:?}"
        );
        assert!(
            stats.dropped > stats.errors,
            "expected queue drops: {stats:?}"
        );

        drop(shipper);
    }

    #[test]
    fn stats_start_at_zero() {
        let (shipper, _receiver) = Shipper::detached(1);
        assert_eq!(shipper.stats(), ShipStats::default());
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "fc-auditship-{tag}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn openssl_available() -> bool {
        std::process::Command::new("openssl")
            .arg("version")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }

    /// A throwaway local CA and leaf certificates, built with the OpenSSL
    /// command-line tool. Tests skip when the tool is absent; no key material
    /// is stored in the repository.
    struct TestPki {
        dir: PathBuf,
    }

    struct TestLeaf {
        cert: PathBuf,
        key: PathBuf,
    }

    impl Drop for TestPki {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    impl TestPki {
        fn new(tag: &str) -> Option<Self> {
            if !openssl_available() {
                eprintln!("skipping TLS audit test {tag}: openssl is not available on PATH");
                return None;
            }
            let pki = Self {
                dir: temp_dir(&format!("pki-{tag}")),
            };
            pki.run(&[
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-keyout",
                "ca.key",
                "-out",
                "ca.pem",
                "-days",
                "2",
                "-subj",
                &format!("/CN=ForceCraft audit test CA {tag}"),
            ])
            .unwrap_or_else(|error| panic!("{tag}: CA setup failed: {error}"));
            Some(pki)
        }

        fn ca_path(&self) -> PathBuf {
            self.dir.join("ca.pem")
        }

        fn leaf(&self, name: &str, sans: &str) -> TestLeaf {
            let ext = format!("{name}.ext");
            fs::write(
                self.dir.join(&ext),
                format!(
                    "basicConstraints=CA:FALSE\n\
                     keyUsage=digitalSignature,keyEncipherment\n\
                     extendedKeyUsage=serverAuth\n\
                     subjectAltName={sans}\n"
                ),
            )
            .unwrap();
            self.run(&[
                "req",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-keyout",
                &format!("{name}.key"),
                "-out",
                &format!("{name}.csr"),
                "-subj",
                &format!("/CN={name}"),
            ])
            .unwrap_or_else(|error| panic!("{name}: leaf request failed: {error}"));
            self.run(&[
                "x509",
                "-req",
                "-in",
                &format!("{name}.csr"),
                "-CA",
                "ca.pem",
                "-CAkey",
                "ca.key",
                "-CAcreateserial",
                "-days",
                "2",
                "-out",
                &format!("{name}.pem"),
                "-extfile",
                &ext,
            ])
            .unwrap_or_else(|error| panic!("{name}: leaf signing failed: {error}"));
            TestLeaf {
                cert: self.dir.join(format!("{name}.pem")),
                key: self.dir.join(format!("{name}.key")),
            }
        }

        fn run(&self, args: &[&str]) -> Result<(), String> {
            let output = std::process::Command::new("openssl")
                .args(args)
                .current_dir(&self.dir)
                .output()
                .map_err(|error| format!("run openssl: {error}"))?;
            if output.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "openssl {} failed: {}",
                    args.join(" "),
                    String::from_utf8_lossy(&output.stderr).trim()
                ))
            }
        }
    }

    fn server_tls_config(leaf: &TestLeaf) -> Arc<rustls::ServerConfig> {
        crate::relay::install_crypto();
        let certs = rustls_pemfile::certs(&mut BufReader::new(
            fs::File::open(&leaf.cert).expect("open test leaf certificate"),
        ))
        .collect::<Result<Vec<_>, _>>()
        .expect("parse test leaf certificate");
        let key = rustls_pemfile::private_key(&mut BufReader::new(
            fs::File::open(&leaf.key).expect("open test leaf key"),
        ))
        .expect("read test leaf key")
        .expect("test leaf key present");
        Arc::new(
            rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(certs, key)
                .expect("server TLS configuration"),
        )
    }

    /// Accept one TLS client, then forward each newline-terminated line.
    fn spawn_tls_collector(
        listener: TcpListener,
        config: Arc<rustls::ServerConfig>,
        lines: mpsc::Sender<String>,
    ) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            let Some(tcp) = accept_with_deadline(&listener, Instant::now() + TEST_TIMEOUT) else {
                return;
            };
            let Ok(connection) = rustls::ServerConnection::new(config) else {
                return;
            };
            let mut reader = BufReader::new(rustls::StreamOwned::new(connection, tcp));
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if lines.send(line.clone()).is_err() {
                            break;
                        }
                    }
                }
            }
        })
    }

    fn pem_fingerprint(path: &Path) -> String {
        let certs = rustls_pemfile::certs(&mut BufReader::new(
            fs::File::open(path).expect("open certificate"),
        ))
        .collect::<Result<Vec<_>, _>>()
        .expect("parse certificate");
        cert_fingerprint(certs[0].as_ref())
    }

    fn colon_pin(compact: &str) -> String {
        compact
            .as_bytes()
            .chunks(2)
            .map(|pair| std::str::from_utf8(pair).unwrap().to_ascii_uppercase())
            .collect::<Vec<_>>()
            .join(":")
    }

    fn wait_for(
        shipper: &Shipper,
        what: &str,
        predicate: impl Fn(ShipStats) -> bool,
    ) -> ShipStats {
        let deadline = Instant::now() + TEST_TIMEOUT;
        loop {
            let stats = shipper.stats();
            if predicate(stats) {
                return stats;
            }
            assert!(Instant::now() < deadline, "{what}: {stats:?}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn parses_tls_endpoints_and_rejects_invalid_ones() {
        assert_eq!(
            Endpoint::parse("tls://127.0.0.1:6514").unwrap(),
            endpoint(Protocol::Tls, "127.0.0.1:6514")
        );
        assert_eq!(
            Endpoint::parse("tls://[::1]:6514/").unwrap(),
            endpoint(Protocol::Tls, "[::1]:6514")
        );
        for spec in ["tls://", "tls:///", "tls://host", "tls://host:0", "tls://::1:1"] {
            assert!(Endpoint::parse(spec).is_err(), "{spec}");
        }
    }

    #[test]
    fn pins_accept_only_complete_sha256_digests() {
        let compact = "a".repeat(64);
        assert_eq!(canonical_pin(&compact), Some(compact.clone()));
        let colon = colon_pin(&compact);
        assert_eq!(canonical_pin(&colon), Some(compact));
        for bad in [
            String::new(),
            "zz".repeat(32),
            "a".repeat(63),
            "a".repeat(65),
        ] {
            assert!(canonical_pin(&bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn tls_requires_exactly_one_of_ca_or_pin() {
        let pin = "00".repeat(32);
        assert!(tls_plan(None, None, "127.0.0.1:6514").is_err());
        assert!(tls_plan(Some("ca.pem"), Some(&pin), "127.0.0.1:6514").is_err());
        assert!(tls_plan(None, Some(&pin), "127.0.0.1:6514").is_ok());
    }

    #[test]
    fn malformed_tls_settings_disable_shipping_instead_of_plaintext() {
        let dir = temp_dir("bad-tls-config");
        let missing = dir.join("missing.pem");
        let empty = dir.join("empty.pem");
        fs::write(&empty, "").unwrap();
        let garbage = dir.join("garbage.pem");
        fs::write(&garbage, "not a certificate\n").unwrap();

        for ca in [&missing, &empty, &garbage] {
            let ca = ca.to_str().unwrap();
            assert!(
                Shipper::from_spec_with_tls(Some("tls://127.0.0.1:6514"), None, Some(ca), None)
                    .is_none(),
                "{ca} must not enable a plaintext or partially configured shipper"
            );
        }
        for pin in ["", "abc", &"z".repeat(64)] {
            assert!(
                Shipper::from_spec_with_tls(Some("tls://127.0.0.1:6514"), None, None, Some(pin))
                    .is_none(),
                "{pin:?} must not enable a shipper"
            );
        }
        // A configured TLS setting with a plaintext scheme is ambiguous. It is
        // refused rather than silently sending the lines unencrypted.
        assert!(
            Shipper::from_spec_with_tls(
                Some("tcp://127.0.0.1:6514"),
                None,
                Some(missing.to_str().unwrap()),
                None
            )
            .is_none()
        );
        assert!(
            Shipper::from_spec_with_tls(
                Some("udp://127.0.0.1:6514"),
                None,
                None,
                Some(&"0".repeat(64))
            )
            .is_none()
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn tls_ca_ships_lines_to_a_local_collector() {
        let Some(pki) = TestPki::new("ca-ok") else {
            return;
        };
        let leaf = pki.leaf("collector", "IP:127.0.0.1,DNS:localhost");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (lines, received) = mpsc::channel();
        let collector = spawn_tls_collector(listener, server_tls_config(&leaf), lines);

        let shipper = Shipper::from_spec_with_tls(
            Some(&format!("tls://{address}")),
            Some("16"),
            Some(pki.ca_path().to_str().unwrap()),
            None,
        )
        .expect("tls shipper with CA");

        shipper.enqueue("{\"first\":1}");
        shipper.enqueue("{\"second\":2}");
        assert_eq!(
            received.recv_timeout(TEST_TIMEOUT).unwrap(),
            "{\"first\":1}\n"
        );
        assert_eq!(
            received.recv_timeout(TEST_TIMEOUT).unwrap(),
            "{\"second\":2}\n"
        );
        wait_for(&shipper, "two lines sent over TLS", |stats| {
            stats.sent == 2
        });

        drop(shipper);
        collector.join().unwrap();
    }

    #[test]
    fn tls_pin_ships_lines_to_a_local_collector() {
        let Some(pki) = TestPki::new("pin-ok") else {
            return;
        };
        let leaf = pki.leaf("collector", "IP:127.0.0.1,DNS:localhost");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (lines, received) = mpsc::channel();
        let collector = spawn_tls_collector(listener, server_tls_config(&leaf), lines);
        let pin = colon_pin(&pem_fingerprint(&leaf.cert));

        let shipper = Shipper::from_spec_with_tls(
            Some(&format!("tls://{address}")),
            Some("16"),
            None,
            Some(&pin),
        )
        .expect("tls shipper with pin");

        shipper.enqueue("{\"pinned\":true}");
        assert_eq!(
            received.recv_timeout(TEST_TIMEOUT).unwrap(),
            "{\"pinned\":true}\n"
        );
        wait_for(&shipper, "one line sent over pinned TLS", |stats| {
            stats.sent == 1
        });

        drop(shipper);
        collector.join().unwrap();
    }

    #[test]
    fn tls_rejects_a_collector_signed_by_another_ca() {
        let Some(trusted) = TestPki::new("trusted") else {
            return;
        };
        let Some(other) = TestPki::new("other") else {
            return;
        };
        let leaf = other.leaf("collector", "IP:127.0.0.1,DNS:localhost");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (lines, received) = mpsc::channel();
        let collector = spawn_tls_collector(listener, server_tls_config(&leaf), lines);

        let shipper = Shipper::from_spec_with_tls(
            Some(&format!("tls://{address}")),
            Some("4"),
            Some(trusted.ca_path().to_str().unwrap()),
            None,
        )
        .expect("tls shipper with the wrong-but-valid CA");

        shipper.enqueue("secret-audit-line");
        let stats = wait_for(&shipper, "CA mismatch reported", |stats| {
            stats.errors >= 1
        });
        assert_eq!(stats.sent, 0, "{stats:?}");
        assert!(stats.dropped >= 1, "{stats:?}");
        assert!(
            received.recv_timeout(Duration::from_millis(200)).is_err(),
            "collector received a line despite the CA mismatch"
        );

        drop(shipper);
        collector.join().unwrap();
    }

    #[test]
    fn ca_verification_failure_names_a_certificate_error() {
        let Some(trusted) = TestPki::new("verify-trusted") else {
            return;
        };
        let Some(other) = TestPki::new("verify-other") else {
            return;
        };
        let leaf = other.leaf("collector", "IP:127.0.0.1,DNS:localhost");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (lines, _received) = mpsc::channel();
        let collector = spawn_tls_collector(listener, server_tls_config(&leaf), lines);

        let plan = tls_plan(
            Some(trusted.ca_path().to_str().unwrap()),
            None,
            &address.to_string(),
        )
        .expect("CA plan");
        let error = connect_tls_once(&address.to_string(), &plan)
            .err()
            .expect("a leaf from another CA must be rejected");
        assert!(
            error.to_ascii_lowercase().contains("certificate"),
            "verification failure should name a certificate problem: {error}"
        );

        collector.join().unwrap();
    }

    #[test]
    fn tls_handshake_failures_are_bounded_and_never_send_plaintext() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let collector = thread::spawn(move || {
            // Read the first bytes of each connection, then close so the
            // client cannot finish a handshake.
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut seen = Vec::new();
            while seen.len() < TLS_CONNECT_ATTEMPTS {
                let Some(mut stream) = accept_with_deadline(&listener, deadline) else {
                    break;
                };
                let mut buffer = [0u8; 4096];
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => {}
                    Ok(size) => seen.push(buffer[..size].to_vec()),
                }
            }
            seen
        });

        let shipper = Shipper::from_spec_with_tls(
            Some(&format!("tls://{address}")),
            Some("4"),
            None,
            Some(&"0".repeat(64)),
        )
        .expect("tls shipper with a pin");

        shipper.enqueue("plaintext-marker");
        let stats = wait_for(&shipper, "handshake failure reported", |stats| {
            stats.errors >= 1
        });
        assert_eq!(stats.sent, 0, "{stats:?}");
        assert!(stats.dropped >= 1, "{stats:?}");

        let seen = collector.join().unwrap();
        assert!(!seen.is_empty(), "the shipper never connected");
        assert!(
            seen.len() <= TLS_CONNECT_ATTEMPTS,
            "connection attempts were not bounded: {}",
            seen.len()
        );
        for record in &seen {
            assert!(
                record.len() >= 2 && record[0] == 0x16 && record[1] == 0x03,
                "first bytes are not a TLS handshake record: {record:02x?}"
            );
            assert!(
                !record
                    .windows(b"plaintext-marker".len())
                    .any(|window| window == b"plaintext-marker"),
                "the shipper sent the audit line in plaintext"
            );
        }

        drop(shipper);
    }
}

//! Shared transport helpers for the server, proxy, and broker.
//!
//! Both companion daemons speak the same p4 frame protocol as the server. This
//! module keeps endpoint parsing, plain/TLS connections, frame I/O, and process
//! daemonisation in one place.

use crate::protocol::{decode, encode, parse_body, Message, MAX_FRAME_SIZE};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::client::WebPkiServerVerifier;
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Once};
use std::time::Duration;

/// A parsed `host:port` or `ssl:host:port` endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub tls: bool,
}

impl Endpoint {
    pub fn parse(input: &str) -> Result<Self, String> {
        let input = input.trim();
        if input.is_empty() {
            return Err("empty endpoint".to_string());
        }
        let (tls, rest) = if let Some(rest) = input.strip_prefix("ssl:") {
            (true, rest)
        } else if let Some(rest) = input.strip_prefix("tcp:") {
            (false, rest)
        } else {
            (false, input)
        };
        let (host, port) = match rest.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() && !port.is_empty() => (host, port),
            _ => {
                return Err(format!(
                    "invalid endpoint '{input}' (expected host:port or ssl:host:port)"
                ))
            }
        };
        let port: u16 = port
            .parse()
            .map_err(|_| format!("invalid port in endpoint '{input}'"))?;
        Ok(Self {
            host: host.to_string(),
            port,
            tls,
        })
    }

    pub fn authority(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    pub fn display(&self) -> String {
        if self.tls {
            format!("ssl:{}", self.authority())
        } else {
            self.authority()
        }
    }
}

/// TLS policy for an upstream (`target`/`altserver`) connection.
#[derive(Debug, Clone, Default)]
pub struct UpstreamTls {
    /// PEM file containing the CA (or a self-signed server certificate) to trust.
    pub ca: Option<String>,
    /// Accept any server certificate. Intended for lab/test deployments only.
    pub insecure: bool,
}

static CRYPTO: Once = Once::new();

pub fn install_crypto() {
    CRYPTO.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// One live connection used by a proxy or broker.
pub enum Connection {
    Plain(TcpStream),
    ServerTls(Box<rustls::StreamOwned<rustls::ServerConnection, TcpStream>>),
    ClientTls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
    Stdio {
        input: io::Stdin,
        output: io::Stdout,
    },
}

impl Connection {
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match self {
            Connection::Plain(s) => s.set_read_timeout(timeout),
            Connection::ServerTls(s) => s.sock.set_read_timeout(timeout),
            Connection::ClientTls(s) => s.sock.set_read_timeout(timeout),
            Connection::Stdio { .. } => Ok(()),
        }
    }

    pub fn set_nodelay(&self, value: bool) -> io::Result<()> {
        match self {
            Connection::Plain(s) => s.set_nodelay(value),
            Connection::ServerTls(s) => s.sock.set_nodelay(value),
            Connection::ClientTls(s) => s.sock.set_nodelay(value),
            Connection::Stdio { .. } => Ok(()),
        }
    }

    /// A clone of the underlying socket, if this is a network connection.
    /// The clone is used only to shutdown both directions when one relay thread
    /// finishes.
    pub fn socket_clone(&self) -> Option<TcpStream> {
        match self {
            Connection::Plain(s) => s.try_clone().ok(),
            Connection::ServerTls(s) => s.sock.try_clone().ok(),
            Connection::ClientTls(s) => s.sock.try_clone().ok(),
            Connection::Stdio { .. } => None,
        }
    }
}

impl Read for Connection {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Connection::Plain(s) => s.read(buf),
            Connection::ServerTls(s) => s.read(buf),
            Connection::ClientTls(s) => s.read(buf),
            Connection::Stdio { input, .. } => input.read(buf),
        }
    }
}

impl Write for Connection {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Connection::Plain(s) => s.write(buf),
            Connection::ServerTls(s) => s.write(buf),
            Connection::ClientTls(s) => s.write(buf),
            Connection::Stdio { output, .. } => output.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Connection::Plain(s) => s.flush(),
            Connection::ServerTls(s) => s.flush(),
            Connection::ClientTls(s) => s.flush(),
            Connection::Stdio { output, .. } => output.flush(),
        }
    }
}

/// Read exactly one frame. `Ok(None)` means a clean close.
pub fn read_frame(stream: &mut impl Read) -> io::Result<Option<Message>> {
    decode(stream)
}

/// Result of polling one frame from a [`FrameStream`].
#[derive(Debug)]
pub enum Poll {
    Frame(Message),
    /// No complete frame is available yet; the stream is still open.
    Idle,
    Closed,
}

/// Buffered frame reader that survives short read timeouts.
///
/// A proxy must watch both directions at once. Using tiny read timeouts plus a
/// persistent byte buffer gives a small event loop without threads, and keeps
/// TLS connections on a single `rustls` state machine.
pub struct FrameStream {
    conn: Connection,
    buffer: Vec<u8>,
    closed: bool,
}

impl FrameStream {
    pub fn new(conn: Connection) -> Self {
        Self {
            conn,
            buffer: Vec::new(),
            closed: false,
        }
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.conn.set_read_timeout(timeout)
    }

    pub fn write(&mut self, msg: &Message) -> io::Result<()> {
        write_frame(&mut self.conn, msg)
    }

    /// Read one frame if enough bytes are available. On a timeout this returns
    /// [`Poll::Idle`] without discarding a partial frame.
    pub fn poll(&mut self) -> io::Result<Poll> {
        loop {
            if let Some(frame) = self.frame_from_buffer()? {
                return Ok(Poll::Frame(frame));
            }
            if self.closed {
                if self.buffer.is_empty() {
                    return Ok(Poll::Closed);
                }
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "peer closed in the middle of a frame",
                ));
            }
            let mut chunk = [0u8; 64 * 1024];
            match self.conn.read(&mut chunk) {
                Ok(0) => {
                    self.closed = true;
                }
                Ok(n) => self.buffer.extend_from_slice(&chunk[..n]),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(Poll::Idle)
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }

    /// Block until a frame arrives or the peer closes.
    pub fn next_blocking(&mut self) -> io::Result<Option<Message>> {
        loop {
            match self.poll()? {
                Poll::Frame(frame) => return Ok(Some(frame)),
                Poll::Idle => continue,
                Poll::Closed => return Ok(None),
            }
        }
    }

    fn frame_from_buffer(&mut self) -> io::Result<Option<Message>> {
        if self.buffer.len() < 5 {
            return Ok(None);
        }
        let header = &self.buffer[..5];
        let checksum = header[1] ^ header[2] ^ header[3] ^ header[4];
        if checksum != header[0] {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "packet checksum mismatch",
            ));
        }
        let len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
        if len > MAX_FRAME_SIZE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "wire frame exceeds the maximum permitted size",
            ));
        }
        if self.buffer.len() < 5 + len {
            return Ok(None);
        }
        let body = self.buffer[5..5 + len].to_vec();
        self.buffer.drain(..5 + len);
        Ok(Some(parse_body(&body)))
    }
}

/// Write one frame and flush it.
pub fn write_frame(stream: &mut impl Write, msg: &Message) -> io::Result<()> {
    stream.write_all(&encode(msg))?;
    stream.flush()
}

/// Shutdown helper shared by both directions of a relayed connection.
#[derive(Default)]
pub struct SocketCloser {
    sockets: Vec<TcpStream>,
}

impl Clone for SocketCloser {
    fn clone(&self) -> Self {
        Self {
            sockets: self.sockets.iter().filter_map(|s| s.try_clone().ok()).collect(),
        }
    }
}

impl SocketCloser {
    pub fn new(sockets: impl IntoIterator<Item = TcpStream>) -> Self {
        Self {
            sockets: sockets.into_iter().collect(),
        }
    }

    pub fn close(&self) {
        for socket in &self.sockets {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

pub fn connect_endpoint(endpoint: &Endpoint, tls: &UpstreamTls) -> Result<Connection, String> {
    install_crypto();
    let tcp = TcpStream::connect((endpoint.host.as_str(), endpoint.port))
        .map_err(|e| format!("connect {}: {e}", endpoint.display()))?;
    tcp.set_nodelay(true).ok();
    tcp.set_read_timeout(Some(Duration::from_secs(120))).ok();
    tcp.set_write_timeout(Some(Duration::from_secs(120))).ok();

    if !endpoint.tls {
        return Ok(Connection::Plain(tcp));
    }

    let config = client_tls_config(tls)?;
    let server_name = ServerName::try_from(endpoint.host.clone())
        .map_err(|_| format!("invalid TLS server name '{}'", endpoint.host))?;
    let connection = ClientConnection::new(Arc::new(config), server_name)
        .map_err(|e| format!("TLS setup failed: {e}"))?;
    let mut stream = rustls::StreamOwned::new(connection, tcp);
    stream
        .flush()
        .map_err(|e| format!("TLS handshake with {} failed: {e}", endpoint.display()))?;
    Ok(Connection::ClientTls(Box::new(stream)))
}

fn client_tls_config(tls: &UpstreamTls) -> Result<ClientConfig, String> {
    if let Some(ca_path) = &tls.ca {
        let certs = load_certs(ca_path)?;
        let mut roots = RootCertStore::empty();
        let (added, _) = roots.add_parsable_certificates(certs.clone());
        if added == 0 {
            return Err(format!("no usable CA certificates in {ca_path}"));
        }
        let inner = WebPkiServerVerifier::builder(Arc::new(roots))
            .build()
            .map_err(|e| format!("build upstream certificate verifier: {e}"))?;
        return Ok(ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(TrustedOrPinned {
                inner,
                pinned: certs,
            }))
            .with_no_client_auth());
    }
    if tls.insecure {
        return Ok(ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyCert))
            .with_no_client_auth());
    }
    Err("ssl: upstream requires --ssl-ca <pem> (or --ssl-insecure for a test server)"
        .to_string())
}

#[derive(Debug)]
struct AcceptAnyCert;

impl ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Trust a normal CA-signed chain, but also allow an exact self-signed
/// certificate supplied with `--ssl-ca`. The reference p4 client pins
/// self-signed certificates by fingerprint rather than requiring a CA bit and
/// a matching DNS/IP SAN, so this keeps CA mode usable with a local server.
#[derive(Debug)]
struct TrustedOrPinned {
    inner: Arc<WebPkiServerVerifier>,
    pinned: Vec<CertificateDer<'static>>,
}

impl ServerCertVerifier for TrustedOrPinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
            Ok(verified) => Ok(verified),
            Err(error) => {
                if self
                    .pinned
                    .iter()
                    .any(|cert| cert.as_ref() == end_entity.as_ref())
                {
                    Ok(ServerCertVerified::assertion())
                } else {
                    Err(error)
                }
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

fn load_certs(path: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    let file = File::open(path).map_err(|e| format!("open {path}: {e}"))?;
    let certs = rustls_pemfile::certs(&mut BufReader::new(file))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("read certificates from {path}: {e}"))?;
    if certs.is_empty() {
        return Err(format!("no certificates found in {path}"));
    }
    Ok(certs)
}

/// Load the inbound TLS certificate/key pair used when clients connect with
/// `ssl:host:port` to the proxy or broker.
pub fn load_server_tls(
    cert_path: &str,
    key_path: &str,
) -> Result<Arc<rustls::ServerConfig>, String> {
    install_crypto();
    let certs = load_certs(cert_path)?;
    let key = rustls_pemfile::private_key(&mut BufReader::new(
        File::open(key_path).map_err(|e| format!("open {key_path}: {e}"))?,
    ))
    .map_err(|e| format!("read private key from {key_path}: {e}"))?
    .ok_or_else(|| format!("no private key found in {key_path}"))?;
    let config = rustls::ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS12])
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("TLS configuration: {e}"))?;
    Ok(Arc::new(config))
}

/// Wrap an accepted TCP socket in server-side TLS.
pub fn accept_tls(
    stream: TcpStream,
    config: Arc<rustls::ServerConfig>,
) -> Result<Connection, String> {
    install_crypto();
    let connection = rustls::ServerConnection::new(config)
        .map_err(|e| format!("TLS setup failed: {e}"))?;
    Ok(Connection::ServerTls(Box::new(rustls::StreamOwned::new(
        connection, stream,
    ))))
}

/// SHA-256 fingerprint of a DER certificate, in the familiar colon-hex form.
pub fn fingerprint(der: &[u8]) -> String {
    Sha256::digest(der)
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Read the first certificate from a PEM file and return its fingerprint.
pub fn pem_fingerprint(path: &str) -> Result<String, String> {
    let certs = load_certs(path)?;
    Ok(fingerprint(certs[0].as_ref()))
}

/// Re-exec the current binary detached. The caller must remove `-d` from the
/// child arguments; `FORCECRAFT_DAEMONIZED` prevents a fork bomb.
pub fn daemonize(args: &[String]) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut command = Command::new(exe);
    command
        .args(args)
        .env("FORCECRAFT_DAEMONIZED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.spawn()?;
    Ok(())
}

pub fn daemonized() -> bool {
    std::env::var("FORCECRAFT_DAEMONIZED").is_ok()
}

/// Resolve an environment variable that follows the p4 `P4...` naming.
///
/// The clean-room `FCC...` spelling takes precedence, so `env_p4("P4PORT")`
/// reads `FCCPORT` first and falls back to `P4PORT`. This keeps every
/// documented p4 variable interchangeable with its FCC variant while leaving
/// existing p4 setups untouched.
pub fn env_p4(name: &str) -> Option<String> {
    let suffix = name.strip_prefix("P4").unwrap_or(name);
    let fcc = format!("FCC{suffix}");
    for key in [&fcc, name] {
        if let Ok(value) = std::env::var(key) {
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

/// Simple shell-like splitter for `P4POPTIONS` / `P4BROKEROPTIONS`.
pub fn split_options(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            c if c.is_whitespace() => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Read a PEM private key/cert pair and print the certificate fingerprint.
pub fn print_cert_fingerprint(path: &str) -> Result<(), String> {
    let fp = pem_fingerprint(path)?;
    println!("{fp}");
    Ok(())
}

/// Ensure a directory exists and is private on Unix.
pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(path)?.permissions();
        permissions.set_mode(0o700);
        let _ = std::fs::set_permissions(path, permissions);
    }
    Ok(())
}

pub fn hostname() -> String {
    if let Ok(host) = std::env::var("HOSTNAME") {
        if !host.is_empty() {
            return host;
        }
    }
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "localhost".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fcc_env_alias_wins_over_p4() {
        let p4 = "P4FCCTESTVALUE";
        let fcc = "FCCFCCTESTVALUE";
        std::env::set_var(p4, "from-p4");
        std::env::set_var(fcc, "from-fcc");
        assert_eq!(env_p4(p4).as_deref(), Some("from-fcc"));
        std::env::remove_var(fcc);
        assert_eq!(env_p4(p4).as_deref(), Some("from-p4"));
        std::env::remove_var(p4);
        assert_eq!(env_p4(p4), None);
    }

    #[test]
    fn parses_plain_and_tls_endpoints() {
        assert_eq!(
            Endpoint::parse("localhost:1666").unwrap(),
            Endpoint {
                host: "localhost".to_string(),
                port: 1666,
                tls: false
            }
        );
        assert_eq!(
            Endpoint::parse("ssl:perforce.example.com:1667").unwrap(),
            Endpoint {
                host: "perforce.example.com".to_string(),
                port: 1667,
                tls: true
            }
        );
        assert!(Endpoint::parse("localhost").is_err());
        assert!(Endpoint::parse("host:not-a-port").is_err());
    }

    #[test]
    fn splits_quoted_options() {
        assert_eq!(
            split_options("-p 1667 -v 'server=1' -L \"a b.log\""),
            vec!["-p", "1667", "-v", "server=1", "-L", "a b.log"]
        );
    }

    #[test]
    fn frame_stream_survives_split_reads() {
        use crate::protocol::encode;

        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let mut message = Message::new();
        message
            .put("", "//depot/file")
            .put("user", "alice")
            .put("func", "user-files");
        let bytes = encode(&message);

        let emitter = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.write_all(&bytes[..3]).unwrap();
            stream.flush().unwrap();
            std::thread::sleep(Duration::from_millis(20));
            stream.write_all(&bytes[3..]).unwrap();
        });

        let stream = std::net::TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        let mut frames = FrameStream::new(Connection::Plain(stream));
        let received = loop {
            match frames.poll().unwrap() {
                Poll::Frame(message) => break message,
                Poll::Idle => continue,
                Poll::Closed => panic!("closed before a frame arrived"),
            }
        };
        assert_eq!(received, message);
        emitter.join().unwrap();
    }
}

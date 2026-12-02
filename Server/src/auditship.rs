//! Non-blocking delivery of audit JSON lines to an external collector.
//!
//! Set `FORCECRAFT_AUDIT_SHIP` to `udp://host:port` or `tcp://host:port`
//! (IPv4, bracketed IPv6 or a hostname). The local `FORCECRAFT_AUDIT_LOG` file
//! and the network collector are independent; either or both can be enabled.
//!
//! Delivery is best effort. Request threads only call [`Shipper::enqueue`],
//! which uses a bounded queue (`FORCECRAFT_AUDIT_SHIP_QUEUE`, default 8192) and
//! never waits: a full queue drops the line and counts it. A background thread
//! performs the network I/O. UDP sends one datagram per line; TCP sends
//! newline-delimited lines, connects lazily and reconnects with a short bounded
//! backoff. Because the queue lives in memory, process exit (including a crash)
//! can drop lines that were queued but not yet sent.
//!
//! The lines carry exactly what the local audit record already carries; the
//! shipper adds no field values or secrets. An invalid or missing
//! `FORCECRAFT_AUDIT_SHIP` disables shipping and, when invalid, logs the parse
//! error once; local file auditing is unaffected. Configuration is read once,
//! on the first audited request.

use std::io::Write;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const SHIP_ENV: &str = "FORCECRAFT_AUDIT_SHIP";
const QUEUE_ENV: &str = "FORCECRAFT_AUDIT_SHIP_QUEUE";
const DEFAULT_QUEUE: usize = 8192;
const MIN_BACKOFF: Duration = Duration::from_millis(100);
const MAX_BACKOFF: Duration = Duration::from_secs(2);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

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
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Endpoint {
    protocol: Protocol,
    target: String,
}

impl Endpoint {
    /// Parse `udp://host:port` or `tcp://host:port` without resolving the
    /// hostname; resolution belongs to the sender thread so the request path
    /// never performs DNS work.
    fn parse(spec: &str) -> Result<Self, String> {
        let spec = spec.trim();
        let (protocol, target) = if let Some(target) = spec.strip_prefix("udp://") {
            (Protocol::Udp, target)
        } else if let Some(target) = spec.strip_prefix("tcp://") {
            (Protocol::Tcp, target)
        } else {
            return Err("expected udp://host:port or tcp://host:port".to_string());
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
        Self::from_spec(spec.as_deref(), queue.as_deref())
    }

    /// Build a shipper from explicit settings. Split out from [`Self::from_env`]
    /// so tests can configure a collector without touching process env.
    fn from_spec(spec: Option<&str>, queue: Option<&str>) -> Option<Self> {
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
        let capacity = queue
            .and_then(|value| value.trim().parse::<usize>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(DEFAULT_QUEUE);
        Self::start(endpoint, capacity)
    }

    fn start(endpoint: Endpoint, capacity: usize) -> Option<Self> {
        let (sender, receiver) = sync_channel(capacity);
        let counters = Arc::new(Counters::default());
        let worker_counters = counters.clone();
        let spawned = std::thread::Builder::new()
            .name("forcecraft-audit-ship".to_string())
            .spawn(move || run_sender(endpoint, receiver, worker_counters));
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

fn run_sender(endpoint: Endpoint, receiver: Receiver<String>, counters: Arc<Counters>) {
    match endpoint.protocol {
        Protocol::Udp => run_udp(&endpoint.target, &receiver, &counters),
        Protocol::Tcp => run_tcp(&endpoint.target, &receiver, &counters),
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

fn run_tcp(target: &str, receiver: &Receiver<String>, counters: &Counters) {
    let mut stream: Option<TcpStream> = None;
    let mut backoff = MIN_BACKOFF;
    let mut reported = false;
    while let Ok(line) = receiver.recv() {
        if stream.is_none() {
            match connect_tcp(target) {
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
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::sync::Mutex;
    use std::thread;
    use std::time::Instant;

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
        assert!(Shipper::from_env().is_none());

        std::env::set_var(SHIP_ENV, "udp://127.0.0.1:9");
        std::env::set_var(QUEUE_ENV, "4");
        assert!(Shipper::from_env().is_some());

        std::env::set_var(SHIP_ENV, "nonsense");
        assert!(Shipper::from_env().is_none());

        std::env::remove_var(SHIP_ENV);
        std::env::remove_var(QUEUE_ENV);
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
}

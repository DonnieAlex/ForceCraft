//! `forcecraft-p4p` — a clean-room Perforce file proxy.
//!
//! The proxy accepts ordinary p4 client connections, relays the wire protocol
//! to an upstream server, and caches file bodies by their p4 digest. It is
//! deliberately independent of the ForceCraft server: it can sit in front of
//! the official `p4d` as well.

use crate::cache::{Cache, GateGuard};
use crate::protocol::Message;
use crate::relay::{
    self, accept_tls, connect_endpoint, daemonize, daemonized, ensure_private_dir,
    split_options, Connection, Endpoint, FrameStream, Poll, SocketCloser, UpstreamTls,
};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use std::process::Command;

const PROXY_VERSION: &str = "ForceCraft-P4P/LINUX26X86_64/0.1.0";
const PROXY_VERSION_DATE: &str = "2026/11/23";
const IDLE_POLL: Duration = Duration::from_millis(5);

/// Parsed `p4p` command line and environment.
#[derive(Debug, Clone)]
pub struct ProxyConfig {
    pub listen: String,
    pub target: String,
    pub cache: Option<String>,
    pub root: Option<String>,
    pub min_size: u64,
    pub max_size: Option<u64>,
    pub no_compression: bool,
    pub daemon: bool,
    pub single_threaded: bool,
    pub inetd: bool,
    pub quiet: bool,
    pub log: Option<String>,
    pub debug: Vec<String>,
    pub service_user: Option<String>,
    pub monitor: bool,
    pub monitor_detail: Option<u8>,
    pub monitor_interval: u64,
    pub disable_coordination: bool,
    pub server_id: Option<Option<String>>,
    pub cache_purge: Option<Option<u64>>,
    pub generate_cert: bool,
    pub fingerprint: bool,
    pub tls_cert: Option<String>,
    pub tls_key: Option<String>,
    pub tls_ca: Option<String>,
    pub tls_insecure: bool,
    pub help: bool,
    pub version: bool,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            listen: std::env::var("P4PORT").unwrap_or_else(|_| "1666".to_string()),
            target: std::env::var("P4TARGET").unwrap_or_else(|_| "perforce:1666".to_string()),
            cache: std::env::var("P4PCACHE").ok(),
            root: std::env::var("P4PROOT").ok(),
            min_size: 0,
            max_size: std::env::var("P4PFSIZE").ok().and_then(|v| parse_size(&v).ok()),
            no_compression: false,
            daemon: false,
            single_threaded: false,
            inetd: false,
            quiet: false,
            log: std::env::var("P4LOG").ok(),
            debug: std::env::var("P4DEBUG")
                .ok()
                .map(|v| vec![v])
                .unwrap_or_default(),
            service_user: None,
            monitor: false,
            monitor_detail: None,
            monitor_interval: 10,
            disable_coordination: false,
            server_id: None,
            cache_purge: None,
            generate_cert: false,
            fingerprint: false,
            tls_cert: std::env::var("FORCECRAFT_SSL_CERT")
                .ok()
                .or_else(|| std::env::var("P4P_SSL_CERT").ok()),
            tls_key: std::env::var("FORCECRAFT_SSL_KEY")
                .ok()
                .or_else(|| std::env::var("P4P_SSL_KEY").ok()),
            tls_ca: std::env::var("FORCECRAFT_SSL_CA").ok(),
            tls_insecure: false,
            help: false,
            version: false,
        }
    }
}

impl ProxyConfig {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut config = Self::default();
        let mut all = Vec::new();
        if let Ok(options) = std::env::var("P4POPTIONS") {
            all.extend(split_options(&options));
        }
        all.extend(args.iter().cloned());
        config.apply(&all)?;
        Ok(config)
    }

    fn apply(&mut self, args: &[String]) -> Result<(), String> {
        let mut index = 0usize;
        while index < args.len() {
            let arg = &args[index];
            index += 1;
            if arg == "-h" || arg == "-?" || arg == "--help" {
                self.help = true;
                continue;
            }
            if arg == "-V" || arg == "--version" {
                self.version = true;
                continue;
            }
            if arg == "-d" {
                self.daemon = true;
                continue;
            }
            if arg == "-f" {
                self.single_threaded = true;
                continue;
            }
            if arg == "-i" {
                self.inetd = true;
                continue;
            }
            if arg == "-q" {
                self.quiet = true;
                continue;
            }
            if arg == "-c" {
                self.no_compression = true;
                continue;
            }
            if arg == "-S" {
                self.disable_coordination = true;
                continue;
            }
            if arg == "-l" {
                self.monitor = true;
                continue;
            }
            if arg == "-Gc" {
                self.generate_cert = true;
                continue;
            }
            if arg == "-Gf" {
                self.fingerprint = true;
                continue;
            }
            if arg == "--cache-purge" {
                if let Some(next) = args.get(index) {
                    if !next.starts_with('-') {
                        if let Ok(days) = next.parse::<u64>() {
                            self.cache_purge = Some(Some(days));
                            index += 1;
                            continue;
                        }
                    }
                }
                self.cache_purge = Some(None);
                continue;
            }
            if let Some(value) = arg.strip_prefix("--cache-purge=") {
                let days = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --cache-purge value '{value}'"))?;
                self.cache_purge = Some(Some(days));
                continue;
            }
            if arg == "--ssl-insecure" {
                self.tls_insecure = true;
                continue;
            }
            if let Some(value) = arg.strip_prefix("--ssl-cert=") {
                self.tls_cert = Some(value.to_string());
                continue;
            }
            if let Some(value) = arg.strip_prefix("--ssl-key=") {
                self.tls_key = Some(value.to_string());
                continue;
            }
            if let Some(value) = arg.strip_prefix("--ssl-ca=") {
                self.tls_ca = Some(value.to_string());
                continue;
            }
            if let Some(value) = arg.strip_prefix("--monitor-interval=") {
                self.monitor_interval = value
                    .parse()
                    .map_err(|_| format!("invalid --monitor-interval '{value}'"))?;
                continue;
            }

            let (flag, attached) = split_flag(arg);
            let mut value = || -> Result<String, String> {
                if let Some(v) = attached {
                    return Ok(v.to_string());
                }
                let Some(v) = args.get(index) else {
                    return Err(format!("{flag} requires a value"));
                };
                index += 1;
                Ok(v.clone())
            };

            match flag {
                "-p" => self.listen = value()?,
                "-t" => self.target = value()?,
                "-r" => self.cache = Some(value()?),
                "-R" => self.root = Some(value()?),
                "-e" => self.min_size = parse_size(&value()?)?,
                "-L" => self.log = Some(value()?),
                "-u" => self.service_user = Some(value()?),
                "-v" => {
                    let setting = value()?;
                    if let Some(days) = setting.strip_prefix("proxy.clearcachethresh=") {
                        self.cache_purge = Some(Some(days.parse().map_err(|_| {
                            format!("invalid proxy.clearcachethresh '{days}'")
                        })?));
                    }
                    if let Some(interval) = setting.strip_prefix("proxy.monitor.interval=") {
                        self.monitor_interval = interval.parse().map_err(|_| {
                            format!("invalid proxy.monitor.interval '{interval}'")
                        })?;
                    }
                    self.debug.push(setting);
                }
                "-m" => {
                    let detail = value()?;
                    let level = detail.parse::<u8>().unwrap_or(1).clamp(1, 3);
                    self.monitor_detail = Some(level);
                }
                "-xD" => {
                    if let Some(next) = args.get(index) {
                        if !next.starts_with('-') {
                            self.server_id = Some(Some(next.clone()));
                            index += 1;
                        } else {
                            self.server_id = Some(None);
                        }
                    } else {
                        self.server_id = Some(None);
                    }
                }
                "--ssl-cert" => self.tls_cert = Some(value()?),
                "--ssl-key" => self.tls_key = Some(value()?),
                "--ssl-ca" => self.tls_ca = Some(value()?),
                other => return Err(format!("unknown p4p option '{other}' (try -h)")),
            }
        }
        Ok(())
    }

    fn cache_root(&self) -> PathBuf {
        PathBuf::from(
            self.cache
                .clone()
                .or_else(|| self.root.clone())
                .unwrap_or_else(|| "./p4p-cache".to_string()),
        )
    }

    fn database_root(&self) -> PathBuf {
        PathBuf::from(
            self.root
                .clone()
                .or_else(|| self.cache.clone())
                .unwrap_or_else(|| "./p4p-cache".to_string()),
        )
    }
}

fn split_flag(arg: &str) -> (&str, Option<&str>) {
    // Long options are handled above. For short options such as -p1666,
    // -vproxy.monitor.level=1, and -m3, split the flag from its attached value.
    if arg.starts_with("--") || arg.len() <= 2 {
        return (arg, None);
    }
    let flag = &arg[..2];
    let attached = &arg[2..];
    if matches!(flag, "-p" | "-t" | "-r" | "-R" | "-e" | "-L" | "-u" | "-v" | "-m") {
        (flag, Some(attached))
    } else {
        (arg, None)
    }
}

fn parse_size(value: &str) -> Result<u64, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("empty size".to_string());
    }
    let (number, multiplier) = match value.chars().last().unwrap().to_ascii_lowercase() {
        'k' => (&value[..value.len() - 1], 1024u64),
        'm' => (&value[..value.len() - 1], 1024u64 * 1024),
        'g' => (&value[..value.len() - 1], 1024u64 * 1024 * 1024),
        _ => (value, 1u64),
    };
    let number: u64 = number
        .parse()
        .map_err(|_| format!("invalid size '{value}'"))?;
    number
        .checked_mul(multiplier)
        .ok_or_else(|| format!("size '{value}' is too large"))
}

fn parse_listen(value: &str) -> Result<Endpoint, String> {
    let value = value.trim();
    if let Ok(port) = value.parse::<u16>() {
        return Ok(Endpoint {
            host: "0.0.0.0".to_string(),
            port,
            tls: false,
        });
    }
    if let Some(rest) = value.strip_prefix("ssl:") {
        if let Ok(port) = rest.parse::<u16>() {
            return Ok(Endpoint {
                host: "0.0.0.0".to_string(),
                port,
                tls: true,
            });
        }
    }
    if let Some(rest) = value.strip_prefix("tcp:") {
        if let Ok(port) = rest.parse::<u16>() {
            return Ok(Endpoint {
                host: "0.0.0.0".to_string(),
                port,
                tls: false,
            });
        }
    }
    Endpoint::parse(value)
}

struct ProxyState {
    cache: Arc<Cache>,
    config: ProxyConfig,
    active: AtomicU64,
    connections: AtomicU64,
    started: Instant,
    log: Mutex<Option<std::fs::File>>,
    server_id: String,
}

impl ProxyState {
    fn log(&self, message: &str) {
        if let Ok(mut slot) = self.log.lock() {
            if let Some(file) = slot.as_mut() {
                let _ = writeln!(file, "{} {message}", unix_timestamp());
                let _ = file.flush();
            }
        }
        if !self.config.quiet && self.config.debug.iter().any(|d| d != "0") {
            crate::safe_eprintln!("forcecraft-p4p: {message}");
        }
    }
}

struct ActiveGuard<'a>(&'a AtomicU64);
impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Proxy entry point used by the `forcecraft-p4p` binary.
pub fn main() -> i32 {
    match run() {
        Ok(()) => 0,
        Err(error) => {
            crate::safe_eprintln!("forcecraft-p4p: {error}");
            1
        }
    }
}

pub fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run_with_args(args)
}

pub fn run_with_args(args: Vec<String>) -> Result<(), String> {
    let config = ProxyConfig::parse(&args)?;
    if config.help {
        print_usage();
        return Ok(());
    }
    if config.version {
        println!("{PROXY_VERSION}");
        return Ok(());
    }

    let cache_root = config.cache_root();
    let database_root = config.database_root();

    if let Some(purge) = &config.cache_purge {
        let days = purge.unwrap_or(0);
        if days == 0 {
            return Err(
                "--cache-purge requires proxy.clearcachethresh=N (N > 0) or --cache-purge=DAYS"
                    .to_string(),
            );
        }
        let cache = Cache::open(&cache_root, 0, None).map_err(|e| e.to_string())?;
        let removed = cache.purge(days).map_err(|e| e.to_string())?;
        println!("purged {removed} cached object(s) older than {days} day(s)");
        return Ok(());
    }

    if config.fingerprint {
        let cert = config
            .tls_cert
            .as_deref()
            .ok_or("--ssl-cert is required with -Gf")?;
        relay::print_cert_fingerprint(cert)?;
        return Ok(());
    }
    if config.generate_cert {
        generate_certificate(&config, &database_root)?;
        return Ok(());
    }
    if let Some(server_id) = &config.server_id {
        ensure_private_dir(&database_root).map_err(|e| e.to_string())?;
        let path = database_root.join("serverid");
        match server_id {
            Some(value) => {
                fs::write(&path, format!("{value}\n")).map_err(|e| e.to_string())?;
                println!("proxy serverID set to {value}");
            }
            None => match fs::read_to_string(&path) {
                Ok(value) => println!("{}", value.trim()),
                Err(_) => println!("(no proxy serverID set)"),
            },
        }
        return Ok(());
    }

    if config.daemon && !daemonized() {
        let child_args: Vec<String> = args.iter().filter(|arg| *arg != "-d").cloned().collect();
        daemonize(&child_args).map_err(|e| e.to_string())?;
        return Ok(());
    }

    let listen = parse_listen(&config.listen)?;
    let target = Endpoint::parse(&config.target)?;
    let upstream_tls = UpstreamTls {
        ca: config.tls_ca.clone(),
        insecure: config.tls_insecure,
    };

    let inbound_tls = match (&config.tls_cert, &config.tls_key) {
        (Some(cert), Some(key)) => {
            Some(relay::load_server_tls(cert, key)?)
        }
        (None, None) if listen.tls => {
            return Err("ssl: listen endpoint requires --ssl-cert and --ssl-key".to_string())
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err("both --ssl-cert and --ssl-key are required".to_string())
        }
        _ => None,
    };

    let cache = Arc::new(
        Cache::open(&cache_root, config.min_size, config.max_size)
            .map_err(|e| format!("open cache {}: {e}", cache_root.display()))?,
    );
    let server_id = fs::read_to_string(database_root.join("serverid"))
        .map(|v| v.trim().to_string())
        .unwrap_or_default();
    let log = match &config.log {
        Some(path) => Some(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|e| format!("open log {path}: {e}"))?,
        ),
        None => None,
    };
    let state = Arc::new(ProxyState {
        cache,
        config: config.clone(),
        active: AtomicU64::new(0),
        connections: AtomicU64::new(0),
        started: Instant::now(),
        log: Mutex::new(log),
        server_id,
    });

    if !config.quiet {
        crate::safe_eprintln!(
            "forcecraft-p4p: listening on {} -> {} (cache {})",
            listen.display(),
            target.display(),
            cache_root.display()
        );
    }
    if config.no_compression {
        state.log("compression between proxy and server disabled (-c)");
    }
    if let Some(user) = &config.service_user {
        state.log(&format!("proxy service user configured: {user}"));
    }

    if config.monitor || config.monitor_detail.is_some() {
        start_monitor(Arc::clone(&state));
    }

    if config.inetd {
        let client = Connection::Stdio {
            input: io::stdin(),
            output: io::stdout(),
        };
        handle_connection(client, &target, &upstream_tls, &state)?;
        return Ok(());
    }

    let listener = TcpListener::bind((listen.host.as_str(), listen.port))
        .map_err(|e| format!("bind {}: {e}", listen.display()))?;
    if config.single_threaded {
        for stream in listener.incoming() {
            match stream {
                Ok(stream) => {
                    if let Err(error) =
                        accept_and_run(stream, inbound_tls.clone(), &target, &upstream_tls, &state)
                    {
                        state.log(&format!("connection error: {error}"));
                    }
                }
                Err(error) => state.log(&format!("accept error: {error}")),
            }
        }
        return Ok(());
    }

    for stream in listener.incoming() {
        let stream = match stream {
            Ok(stream) => stream,
            Err(error) => {
                state.log(&format!("accept error: {error}"));
                continue;
            }
        };
        let state = Arc::clone(&state);
        let target = target.clone();
        let upstream_tls = upstream_tls.clone();
        let inbound_tls = inbound_tls.clone();
        std::thread::spawn(move || {
            if let Err(error) =
                accept_and_run(stream, inbound_tls, &target, &upstream_tls, &state)
            {
                state.log(&format!("connection error: {error}"));
            }
        });
    }
    Ok(())
}

fn accept_and_run(
    stream: TcpStream,
    inbound_tls: Option<Arc<rustls::ServerConfig>>,
    target: &Endpoint,
    upstream_tls: &UpstreamTls,
    state: &Arc<ProxyState>,
) -> Result<(), String> {
    stream.set_nodelay(true).ok();
    let client = match inbound_tls {
        Some(config) => accept_tls(stream, config)?,
        None => Connection::Plain(stream),
    };
    handle_connection(client, target, upstream_tls, state)
}

fn handle_connection(
    client: Connection,
    target: &Endpoint,
    upstream_tls: &UpstreamTls,
    state: &Arc<ProxyState>,
) -> Result<(), String> {
    state.connections.fetch_add(1, Ordering::Relaxed);
    state.active.fetch_add(1, Ordering::Relaxed);
    let _active = ActiveGuard(&state.active);
    if state.config.debug.iter().any(|d| d != "0") {
        crate::safe_eprintln!("forcecraft-p4p: connection accepted");
    }

    client
        .set_read_timeout(Some(IDLE_POLL))
        .map_err(|e| e.to_string())?;
    let upstream = connect_endpoint(target, upstream_tls)?;
    upstream
        .set_read_timeout(Some(IDLE_POLL))
        .map_err(|e| e.to_string())?;
    let closer = SocketCloser::new(
        client
            .socket_clone()
            .into_iter()
            .chain(upstream.socket_clone()),
    );

    let mut client = FrameStream::new(client);
    let mut upstream = FrameStream::new(upstream);

    // Relay from the very first frame. Do not wait for a protocol reply here:
    // the reference server may batch its handshake reply until the client
    // sends the next frame (for example the pipelined `user-discover`).
    let mut pending: HashMap<String, Pending<'_>> = HashMap::new();
    loop {
        let mut saw_frame = false;
        match client.poll().map_err(|e| e.to_string())? {
            Poll::Frame(frame) => {
                saw_frame = true;
                if state.config.debug.iter().any(|d| d != "0") {
                    crate::safe_eprintln!(
                        "forcecraft-p4p: client -> upstream {}",
                        frame.func().unwrap_or("(none)")
                    );
                }
                upstream
                    .write(&frame)
                    .map_err(|e| format!("client -> upstream: {e}"))?;
            }
            Poll::Idle => {}
            Poll::Closed => break,
        }
        match upstream.poll().map_err(|e| e.to_string())? {
            Poll::Frame(frame) => {
                saw_frame = true;
                if state.config.debug.iter().any(|d| d != "0") {
                    crate::safe_eprintln!(
                        "forcecraft-p4p: upstream -> client {}",
                        frame.func().unwrap_or("(none)")
                    );
                }
                handle_server_frame(
                    frame,
                    &mut client,
                    &state.cache,
                    &mut pending,
                    &state.config,
                    &state.cache.stats,
                )?;
            }
            Poll::Idle => {}
            Poll::Closed => break,
        }
        let _ = saw_frame;
    }
    drop(pending);
    closer.close();
    Ok(())
}

enum PendingKind {
    Hit,
    Miss { digest: String, data: Vec<u8>, size: u64 },
    Ignore,
}

struct Pending<'a> {
    kind: PendingKind,
    _gate: Option<GateGuard<'a>>,
}

fn handle_server_frame<'a>(
    frame: Message,
    client: &mut FrameStream,
    cache: &'a Cache,
    pending: &mut HashMap<String, Pending<'a>>,
    config: &ProxyConfig,
    stats: &crate::cache::CacheStats,
) -> Result<(), String> {
    let func = frame.func().unwrap_or("").to_string();
    if func == "client-OpenFile" {
        let handle = frame.get_str("handle").unwrap_or("").to_string();
        if handle.is_empty() {
            return write_to_client(client, &frame);
        }
        let digest = frame
            .get_str("digest")
            .map(|d| d.to_ascii_lowercase())
            .unwrap_or_default();
        let size = frame
            .get_str("serverSize")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);

        // A cache hit is decided before forwarding OpenFile so the client sees a
        // normal OpenFile followed by local WriteFile/CloseFile frames.
        let cached = if digest.is_empty() {
            None
        } else {
            cache
                .get(&digest)
                .map_err(|e| format!("read cache {digest}: {e}"))?
        };
        if let Some(data) = cached {
            if config.debug.iter().any(|d| d != "0") {
                crate::safe_eprintln!("forcecraft-p4p: cache hit {digest} ({} bytes)", data.len());
            }
            write_to_client(client, &frame)?;
            send_cached_body(client, &handle, &data)?;
            stats.hits.fetch_add(1, Ordering::Relaxed);
            stats
                .bytes_served
                .fetch_add(data.len() as u64, Ordering::Relaxed);
            pending.insert(
                handle,
                Pending {
                    kind: PendingKind::Hit,
                    _gate: None,
                },
            );
            return Ok(());
        }

        if digest.is_empty() || !cache.should_cache_size(size) {
            write_to_client(client, &frame)?;
            pending.insert(
                handle,
                Pending {
                    kind: PendingKind::Ignore,
                    _gate: None,
                },
            );
            return Ok(());
        }

        // Coordinate concurrent misses for the same digest. While waiting for
        // another connection to finish, the upstream transfer is backpressured
        // by TCP, not lost.
        let gate = if config.disable_coordination {
            None
        } else {
            Some(cache.acquire(&digest))
        };
        if let Some(again) = cache
            .get(&digest)
            .map_err(|e| format!("read cache {digest}: {e}"))?
        {
            write_to_client(client, &frame)?;
            send_cached_body(client, &handle, &again)?;
            stats.hits.fetch_add(1, Ordering::Relaxed);
            stats
                .bytes_served
                .fetch_add(again.len() as u64, Ordering::Relaxed);
            drop(gate);
            pending.insert(
                handle,
                Pending {
                    kind: PendingKind::Hit,
                    _gate: None,
                },
            );
            return Ok(());
        }
        stats.misses.fetch_add(1, Ordering::Relaxed);
        write_to_client(client, &frame)?;
        pending.insert(
            handle,
            Pending {
                kind: PendingKind::Miss {
                    digest,
                    data: Vec::new(),
                    size,
                },
                _gate: gate,
            },
        );
        return Ok(());
    }

    if func == "client-WriteFile" {
        let handle = frame.get_str("handle").unwrap_or("").to_string();
        if let Some(entry) = pending.get_mut(&handle) {
            match &mut entry.kind {
                PendingKind::Hit => {
                    // This body was served from the local cache.
                    return Ok(());
                }
                PendingKind::Miss { data, size, .. } => {
                    if let Some(chunk) = frame.get(b"data") {
                        // Bound memory to the advertised size when possible; if
                        // the server did not advertise a size, allow up to the
                        // wire-frame cap and let the final size policy decide.
                        let cap = if *size > 0 {
                            *size as usize
                        } else {
                            crate::protocol::MAX_FRAME_SIZE
                        };
                        if data.len() + chunk.len() <= cap {
                            data.extend_from_slice(chunk);
                        } else {
                            entry.kind = PendingKind::Ignore;
                        }
                    }
                }
                PendingKind::Ignore => {}
            }
        }
        return write_to_client(client, &frame);
    }

    if func == "client-CloseFile" {
        let handle = frame.get_str("handle").unwrap_or("").to_string();
        if let Some(entry) = pending.remove(&handle) {
            match entry.kind {
                PendingKind::Hit => {
                    // Keep the server's CloseFile metadata (commit, handle,
                    // type fields) while the body itself came from cache.
                    return write_to_client(client, &frame);
                }
                PendingKind::Miss { digest, data, .. } => {
                    if !data.is_empty() {
                        match cache.put(&digest, &data) {
                            Ok(true) => {
                                if config.debug.iter().any(|d| d != "0") {
                                    crate::safe_eprintln!(
                                        "forcecraft-p4p: cached {digest} ({} bytes)",
                                        data.len()
                                    );
                                }
                            }
                            Ok(false) => {}
                            Err(error) => {
                                stats.errors.fetch_add(1, Ordering::Relaxed);
                                let _ = error;
                            }
                        }
                    }
                    // Drop the gate before forwarding CloseFile so waiters can
                    // immediately read the completed object.
                    drop(entry._gate);
                    return write_to_client(client, &frame);
                }
                PendingKind::Ignore => {
                    drop(entry._gate);
                    return write_to_client(client, &frame);
                }
            }
        }
        return write_to_client(client, &frame);
    }

    write_to_client(client, &frame)
}

fn write_to_client(client: &mut FrameStream, frame: &Message) -> Result<(), String> {
    client
        .write(frame)
        .map_err(|e| format!("upstream -> client: {e}"))
}

fn send_cached_body(client: &mut FrameStream, handle: &str, data: &[u8]) -> Result<(), String> {
    // Keep frames well below the protocol's 256 MiB limit. Real p4 transfers
    // are chunked too, so clients already handle multiple WriteFile frames.
    const CHUNK: usize = 1024 * 1024;
    if data.is_empty() {
        let mut write = Message::new();
        write
            .put("data", data)
            .put("handle", handle)
            .put("func", "client-WriteFile");
        client
            .write(&write)
            .map_err(|e| format!("write cached body: {e}"))?;
    } else {
        for chunk in data.chunks(CHUNK) {
            let mut write = Message::new();
            write
                .put("data", chunk)
                .put("handle", handle)
                .put("func", "client-WriteFile");
            client
                .write(&write)
                .map_err(|e| format!("write cached body: {e}"))?;
        }
    }
    Ok(())
}

fn start_monitor(state: Arc<ProxyState>) {
    let interval = state.config.monitor_interval.max(1);
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(interval));
        let stats = state.cache.stats();
        let snapshot = stats.snapshot();
        let uptime = state.started.elapsed().as_secs();
        crate::safe_eprintln!(
            "forcecraft-p4p: {} active={} total={} cache hits={} misses={} stored={} served={}B errors={} uptime={}s",
            state.server_id,
            state.active.load(Ordering::Relaxed),
            state.connections.load(Ordering::Relaxed),
            snapshot.hits,
            snapshot.misses,
            snapshot.files_stored,
            snapshot.bytes_served,
            snapshot.errors,
            uptime
        );
    });
}

fn generate_certificate(config: &ProxyConfig, root: &std::path::Path) -> Result<(), String> {
    let cert = config
        .tls_cert
        .clone()
        .unwrap_or_else(|| root.join("ssl-cert.pem").to_string_lossy().into_owned());
    let key = config
        .tls_key
        .clone()
        .unwrap_or_else(|| root.join("ssl-key.pem").to_string_lossy().into_owned());
    ensure_private_dir(root).map_err(|e| e.to_string())?;
    let status = Command::new("openssl")
        .args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-sha256",
            "-days",
            "3650",
            "-subj",
            "/CN=ForceCraft P4 Proxy",
            "-addext",
            "subjectAltName=DNS:localhost,IP:127.0.0.1",
            "-keyout",
            &key,
            "-out",
            &cert,
        ])
        .status()
        .map_err(|e| format!("run openssl: {e}"))?;
    if !status.success() {
        return Err("openssl failed to generate a certificate".to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&key)
            .map_err(|e| e.to_string())?
            .permissions();
        permissions.set_mode(0o600);
        let _ = fs::set_permissions(&key, permissions);
    }
    println!("generated certificate {cert} and key {key}");
    println!("fingerprint: {}", relay::pem_fingerprint(&cert)?);
    Ok(())
}

fn unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn print_usage() {
    println!(
        "forcecraft-p4p {PROXY_VERSION_DATE}\n\n\
Usage: forcecraft-p4p [options]\n\n\
    Proxy options:\n\
\t-d              run as a daemon (re-exec detached)\n\
\t-f              run single-threaded\n\
\t-i              run for inetd (socket on stdin/stdout)\n\
\t-q              suppress startup messages\n\
\t-c              do not compress proxy <-> server (accepted; frames are uncompressed)\n\
\t-R root         proxy database root (default $P4PROOT)\n\n\
    General options:\n\
\t-h -?           print this message\n\
\t-V              print version\n\
\t-r cache        cache directory (default $P4PCACHE)\n\
\t-p port         port the proxy serves (default $P4PORT, 1666)\n\
\t-t target       upstream server (default $P4TARGET, perforce:1666)\n\
\t-e size         only cache files at least this large (K/M/G suffix accepted)\n\
\t-v level        debug/tunable setting (repeatable)\n\
\t-L log          error log (default $P4LOG)\n\
\t-u service      Perforce user used to authorize the proxy\n\n\
    Proxy monitoring options:\n\
\t-l              periodically print cache/connection statistics\n\
\t-mN             print monitor detail level (1-3)\n\
\t--monitor-interval=N  seconds between monitor lines (default 10)\n\n\
    Cache options:\n\
\t-S              disable cache fault coordination\n\
\t--cache-purge[=N]  purge objects inactive for N days\n\
\t-v proxy.clearcachethresh=N  cache purge threshold\n\n\
    TLS options:\n\
\t--ssl-cert FILE / --ssl-key FILE  serve and use TLS\n\
\t--ssl-ca FILE                     CA for an ssl: upstream\n\
\t--ssl-insecure                    accept any upstream certificate (test only)\n\
\t-Gc             generate a self-signed cert/key with openssl\n\
\t-Gf             print the configured certificate fingerprint\n\n\
    Identity:\n\
\t-xD [svrID]     display or set this proxy's serverID and quit\n"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sizes() {
        assert_eq!(parse_size("10").unwrap(), 10);
        assert_eq!(parse_size("1K").unwrap(), 1024);
        assert_eq!(parse_size("2m").unwrap(), 2 * 1024 * 1024);
        assert!(parse_size("nope").is_err());
    }

    #[test]
    fn parses_attached_short_options() {
        let config = ProxyConfig::parse(&[
            "-p1667".to_string(),
            "-t".to_string(),
            "localhost:1666".to_string(),
            "-m2".to_string(),
            "-e1M".to_string(),
        ])
        .unwrap();
        assert_eq!(config.listen, "1667");
        assert_eq!(config.target, "localhost:1666");
        assert_eq!(config.monitor_detail, Some(2));
        assert_eq!(config.min_size, 1024 * 1024);
    }

    #[test]
    fn parses_listen_forms() {
        assert_eq!(parse_listen("1666").unwrap().port, 1666);
        assert!(parse_listen("ssl:1667").unwrap().tls);
        assert!(parse_listen("ssl:127.0.0.1:1668").unwrap().tls);
    }

    #[test]
    fn splits_short_flags() {
        assert_eq!(split_flag("-p1666"), ("-p", Some("1666")));
        assert_eq!(
            split_flag("-vproxy.monitor.level=1"),
            ("-v", Some("proxy.monitor.level=1"))
        );
        assert_eq!(split_flag("-h"), ("-h", None));
    }
}

//! `forcecraft-proxy` — a clean-room reference software file proxy.
//!
//! The proxy accepts ordinary p4 client connections, relays the wire protocol
//! to an upstream server, and caches file bodies by their p4 digest. It is
//! deliberately independent of the ForceCraft server: it can sit in front of
//! the official `p4d` as well.
//!
//! Reference behavior was established from the 2025.2 reference proxy embedded help,
//! black-box wire capture against official `p4`/`p4d`, and Ghidra confirmation
//! of non-obvious paths in the shipped reference proxy (see `SERVER_PROXY.md`).

use crate::cache::{AnonymousCacheWriter, Cache, CacheStats, CacheWriter, GateGuard};
use crate::limits::IpLimiter;
use crate::protocol::Message;
use crate::relay::{
    self, accept_tls, connect_endpoint, daemonize, daemonized, ensure_private_dir,
    split_options, Connection, Endpoint, FrameStream, Poll, SocketCloser, UpstreamTls,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const PROXY_VERSION: &str = concat!("ForceCraft-Proxy/LINUX26X86_64/", env!("CARGO_PKG_VERSION"));
const PROXY_VERSION_DATE: &str = "2026/11/23";
const IDLE_POLL: Duration = Duration::from_millis(5);
const DEFAULT_MAX_FAULT_PUB_MB: u64 = 100;
/// The reference proxy documents `proxy.monitor.interval` as 1..=999 seconds.
const MAX_MONITOR_INTERVAL: u64 = 999;

/// Parsed reference-proxy command line and environment.
#[derive(Debug, Clone)]
pub struct ProxyConfig {
    pub listen: String,
    pub target: String,
    pub cache: Option<String>,
    pub root: Option<String>,
    pub min_size: u64,
    pub max_size: Option<u64>,
    pub max_cache_size: Option<u64>,
    pub no_compression: bool,
    /// ForceCraft extension: compress the proxy <-> server link like the
    /// reference proxy does by default. Disabled by default because the
    /// ForceCraft server does not implement `compress1` and the relay must not
    /// wait for a capability probe. `-c` always wins.
    pub compress_server: bool,
    pub daemon: bool,
    pub single_threaded: bool,
    pub inetd: bool,
    pub quiet: bool,
    pub log: Option<String>,
    pub debug: Vec<String>,
    pub service_user: Option<String>,
    pub monitor: bool,
    pub monitor_summary: bool,
    pub monitor_detail: Option<u8>,
    /// ForceCraft extension: cache raw submitted bodies. Off by default because
    /// the upstream transfer representation may differ (gzip/framing), which
    /// can poison cache hits.
    pub submit_cache: bool,
    pub monitor_level: u8,
    pub monitor_interval: u64,
    pub stat_interval: u64,
    pub disable_coordination: bool,
    pub max_fault_pub_mb: u64,
    pub clear_cache_thresh: u64,
    pub case_mode: u8,
    pub case_mode_set: bool,
    pub server_id: Option<Option<String>>,
    pub cache_purge: Option<Option<u64>>,
    pub generate_cert: bool,
    pub fingerprint: bool,
    pub tls_cert: Option<String>,
    pub tls_key: Option<String>,
    pub tls_ca: Option<String>,
    /// Local CRL enforced against the upstream certificate.
    pub tls_crl: Option<String>,
    /// Log and allow an absent, stale or unusable upstream CRL.
    pub tls_crl_optional: bool,
    pub tls_insecure: bool,
    pub help: bool,
    pub version: bool,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            listen: relay::env_p4("P4PORT").unwrap_or_else(|| "1666".to_string()),
            target: relay::env_p4("P4TARGET").unwrap_or_else(|| "reference:1666".to_string()),
            cache: relay::env_p4("P4PCACHE"),
            root: relay::env_p4("P4PROOT"),
            // Reference proxy: `-e` defaults to P4PFSIZE, or zero (cache
            // everything) when P4PFSIZE is unset.
            min_size: relay::env_p4("P4PFSIZE")
                .and_then(|value| parse_size(&value).ok())
                .unwrap_or(0),
            max_size: None,
            max_cache_size: match relay::env_p4("P4PCACHEMAX") {
                Some(value) => parse_cache_budget(&value).unwrap_or(Some(DEFAULT_CACHE_BUDGET)),
                None => Some(DEFAULT_CACHE_BUDGET),
            },
            no_compression: false,
            compress_server: relay::env_p4("P4PCOMPRESS")
                .map(|value| parse_bool(&value).unwrap_or(false))
                .unwrap_or(false),
            daemon: false,
            single_threaded: false,
            inetd: false,
            quiet: false,
            log: relay::env_p4("P4LOG"),
            debug: relay::env_p4("P4DEBUG")
                .map(|v| vec![v])
                .unwrap_or_default(),
            service_user: None,
            monitor: false,
            monitor_summary: false,
            monitor_detail: None,
            submit_cache: false,
            monitor_level: 0,
            monitor_interval: 10,
            stat_interval: 10,
            disable_coordination: false,
            max_fault_pub_mb: DEFAULT_MAX_FAULT_PUB_MB,
            clear_cache_thresh: 0,
            case_mode: 1,
            case_mode_set: false,
            server_id: None,
            cache_purge: None,
            generate_cert: false,
            fingerprint: false,
            tls_cert: std::env::var("FORCECRAFT_SSL_CERT")
                .ok()
                .or_else(|| relay::env_p4("P4P_SSL_CERT")),
            tls_key: std::env::var("FORCECRAFT_SSL_KEY")
                .ok()
                .or_else(|| relay::env_p4("P4P_SSL_KEY")),
            tls_ca: std::env::var("FORCECRAFT_SSL_CA").ok(),
            tls_crl: std::env::var("FORCECRAFT_SSL_CRL").ok(),
            tls_crl_optional: crate::tls_revocation::env_flag(
                crate::tls_revocation::UPSTREAM_CRL_OPTIONAL_ENV,
            ),
            tls_insecure: false,
            help: false,
            version: false,
        }
    }
}

impl ProxyConfig {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        Self::parse_with_options(args, relay::env_p4("P4POPTIONS").as_deref())
    }

    /// Parse a command line with an explicit `P4POPTIONS` value. The separate
    /// entry point lets the option matrix be tested without mutating
    /// process-wide environment in a parallel test run.
    pub fn parse_with_options(args: &[String], proxy_options: Option<&str>) -> Result<Self, String> {
        let mut config = Self::default();
        let mut all = Vec::new();
        if let Some(options) = proxy_options {
            all.extend(split_options(options));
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
            if arg == "-s" {
                self.monitor_summary = true;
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
            if arg == "--ssl-crl-optional" {
                self.tls_crl_optional = true;
                continue;
            }
            if let Some(value) = arg.strip_prefix("--ssl-crl=") {
                self.tls_crl = Some(value.to_string());
                continue;
            }
            if let Some(value) = arg.strip_prefix("--monitor-interval=") {
                self.monitor_interval = parse_monitor_interval(value)?;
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
                    self.apply_tunable(&setting)?;
                }
                "-m" => {
                    let detail = value()?;
                    let level = detail
                        .parse::<u8>()
                        .map_err(|_| format!("invalid -m level '{detail}'"))?;
                    if !(1..=3).contains(&level) {
                        return Err(format!("invalid -m level '{detail}' (expected 1, 2, or 3)"));
                    }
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
                "--ssl-crl" => self.tls_crl = Some(value()?),
                "--ssl-crl-optional" => self.tls_crl_optional = true,
                other => return Err(format!("unknown proxy option '{other}' (try -h)")),
            }
        }
        Ok(())
    }

    fn apply_tunable(&mut self, setting: &str) -> Result<(), String> {
        let Some((name, value)) = setting.split_once('=') else {
            self.debug.push(setting.to_string());
            return Ok(());
        };
        let value = value.trim();
        match name {
            "proxy.submitcache" => {
                self.submit_cache = matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "yes");
            }
            "proxy.clearcachethresh" => {
                self.clear_cache_thresh = value
                    .parse()
                    .map_err(|_| format!("invalid proxy.clearcachethresh '{value}'"))?;
            }
            "proxy.monitor.level" => {
                let level: u8 = value
                    .parse()
                    .map_err(|_| format!("invalid proxy.monitor.level '{value}'"))?;
                if level > 3 {
                    return Err(format!(
                        "invalid proxy.monitor.level '{value}' (expected 0-3)"
                    ));
                }
                self.monitor_level = level;
            }
            "proxy.monitor.interval" => {
                self.monitor_interval = parse_monitor_interval(value)?;
            }
            "lbr.stat.interval" => {
                let interval: u64 = value
                    .parse()
                    .map_err(|_| format!("invalid lbr.stat.interval '{value}'"))?;
                if interval == 0 {
                    return Err("lbr.stat.interval must be at least 1 second".to_string());
                }
                self.stat_interval = interval;
            }
            "lbr.proxy.case" => {
                let mode: u8 = value
                    .parse()
                    .map_err(|_| format!("invalid lbr.proxy.case '{value}'"))?;
                if !(1..=3).contains(&mode) {
                    return Err(format!(
                        "invalid lbr.proxy.case '{value}' (expected 1, 2, or 3)"
                    ));
                }
                self.case_mode = mode;
                self.case_mode_set = true;
            }
            "net.maxfaultpub" => {
                self.max_fault_pub_mb = value
                    .parse()
                    .map_err(|_| format!("invalid net.maxfaultpub '{value}'"))?;
            }
            "proxy.maxcachesize" => {
                self.max_cache_size = parse_cache_budget(value)?;
            }
            "proxy.maxfilesize" => {
                self.max_size = Some(parse_size(value)?);
            }
            "proxy.compress" | "proxy.compress.server" => {
                self.compress_server = parse_bool(value)?;
            }
            _ => self.debug.push(setting.to_string()),
        }
        Ok(())
    }

    fn debug_enabled(&self) -> bool {
        self.debug.iter().any(|value| value != "0")
    }

    fn cache_root(&self) -> PathBuf {
        PathBuf::from(
            self.cache
                .clone()
                .or_else(|| self.root.clone())
                .unwrap_or_else(|| "./forcecraft-proxy-cache".to_string()),
        )
    }

    fn database_root(&self) -> PathBuf {
        PathBuf::from(
            self.root
                .clone()
                .or_else(|| self.cache.clone())
                .unwrap_or_else(|| "./forcecraft-proxy-cache".to_string()),
        )
    }

    fn effective_case_insensitive(&self, server_case_insensitive: &AtomicU64) -> bool {
        match self.case_mode {
            1 => true,
            3 => false,
            // Mode 2 follows the upstream server. The p4 handshake does not
            // carry case handling, so the relay learns it from `caseHandling`
            // fields seen in `p4 info` output; until then the conservative
            // default is case-sensitive (the p4d default).
            _ => server_case_insensitive.load(Ordering::Relaxed) != 0,
        }
    }
}

fn split_flag(arg: &str) -> (&str, Option<&str>) {
    // Long options are handled above. For short options such as -p1666,
    // -vproxy.monitor.level=1, and -m3, split the flag from its attached value.
    if arg.starts_with("--") || arg.len() <= 2 || !arg.is_ascii() {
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

/// Byte budget for the proxy cache when none is configured. Eviction removes the
/// oldest objects once the cache is over the budget. `proxy.maxcachesize` and
/// `P4PCACHEMAX` override it; `unlimited` turns the budget off, and an explicit
/// `0` keeps its existing meaning (evict everything beyond zero bytes).
const DEFAULT_CACHE_BUDGET: u64 = 10 * 1024 * 1024 * 1024;

fn parse_cache_budget(value: &str) -> Result<Option<u64>, String> {
    if value.trim().eq_ignore_ascii_case("unlimited") {
        return Ok(None);
    }
    parse_size(value).map(Some)
}

fn parse_bool(value: &str) -> Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(format!("invalid boolean '{value}'")),
    }
}

/// Parse `proxy.monitor.interval`. The value is whole seconds in the range the
/// reference proxy documents, so a query never waits on a zero or absurdly
/// large refresh interval.
fn parse_monitor_interval(value: &str) -> Result<u64, String> {
    let interval: u64 = value
        .parse()
        .map_err(|_| format!("invalid proxy.monitor.interval '{value}'"))?;
    if !(1..=MAX_MONITOR_INTERVAL).contains(&interval) {
        return Err(format!(
            "proxy.monitor.interval must be between 1 and {MAX_MONITOR_INTERVAL} seconds"
        ));
    }
    Ok(interval)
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

// ---------------------------------------------------------------------------
// Monitoring
//
// The reference proxy does not print periodic monitor lines. It records file
// transfers and connections in its database (`pdb.monitor`) and the `-l` /
// `-m1..-m3` invocations are one-shot queries that read that state and exit.
// The relay reproduces that model with a small JSON snapshot under the proxy
// database root; the daemon refreshes it every `proxy.monitor.interval`
// seconds and `lbr.stat.interval` throttles per-file status updates.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct MonitorFile {
    pid: u32,
    level: u8,
    updated: u64,
    transfers_total: u64,
    bytes_total: u64,
    connections: Vec<ConnectionRecord>,
    transfers: Vec<TransferRecord>,
    #[serde(default)]
    cache_hits: u64,
    #[serde(default)]
    cache_misses: u64,
    #[serde(default)]
    cache_bytes_served: u64,
    #[serde(default)]
    cache_bytes_stored: u64,
    #[serde(default)]
    cache_bytes_on_disk: u64,
    #[serde(default)]
    cache_files_on_disk: u64,
    #[serde(default)]
    cache_files_evicted: u64,
    #[serde(default)]
    cache_bytes_evicted: u64,
    #[serde(default)]
    cache_errors: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ConnectionRecord {
    id: u64,
    addr: String,
    started: u64,
    func: String,
    sent_to_client: u64,
    recvd_from_client: u64,
    sent_to_server: u64,
    recvd_from_server: u64,
    faults: u64,
    fault_bytes: u64,
    cur_file: String,
    last_update: u64,
    // Live totals accumulated on every frame; copied to the reported fields
    // above at `lbr.stat.interval` boundaries.
    #[serde(skip)]
    live_sent_to_client: u64,
    #[serde(skip)]
    live_recvd_from_client: u64,
    #[serde(skip)]
    live_sent_to_server: u64,
    #[serde(skip)]
    live_recvd_from_server: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct TransferRecord {
    file: String,
    rev: String,
    type_name: String,
    type_code: u32,
    state: String,
    process: String,
    digest: String,
    file_size: u64,
    server_size: u64,
    mtime: u64,
    pid: u32,
    updated: u64,
    handle: String,
    conn_id: u64,
    /// Bytes reported at the last `lbr.stat.interval` boundary.
    bytes: u64,
    // Live byte total accumulated from every body frame; copied into `bytes`
    // at `lbr.stat.interval` boundaries.
    #[serde(skip)]
    live_bytes: u64,
}

struct Monitor {
    level: u8,
    interval: u64,
    stat_interval: u64,
    path: PathBuf,
    state: Mutex<MonitorFile>,
}

impl Monitor {
    fn new(root: &Path, level: u8, interval: u64, stat_interval: u64) -> Self {
        Self {
            level,
            interval: interval.max(1),
            stat_interval: stat_interval.max(1),
            path: root.join("monitor.json"),
            state: Mutex::new(MonitorFile {
                pid: std::process::id(),
                level,
                ..MonitorFile::default()
            }),
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn register(&self, id: u64, addr: &str) {
        if self.level < 2 {
            return;
        }
        if let Ok(mut state) = self.state.lock() {
            let now = now_epoch();
            state.connections.push(ConnectionRecord {
                id,
                addr: addr.to_string(),
                started: now,
                last_update: now,
                ..ConnectionRecord::default()
            });
        }
    }

    fn unregister(&self, id: u64) {
        if let Ok(mut state) = self.state.lock() {
            if self.level >= 2 {
                state.connections.retain(|record| record.id != id);
            }
            // Interrupted transfers must not remain visible as forever-active.
            state.transfers.retain(|record| record.conn_id != id);
        }
    }

    fn set_func(&self, id: u64, func: &str) {
        if self.level < 2 {
            return;
        }
        let func = sanitize_field(func);
        if let Ok(mut state) = self.state.lock() {
            if let Some(record) = state.connections.iter_mut().find(|record| record.id == id) {
                record.func = command_name(&func).to_string();
            }
        }
    }

    fn count_client_frame(&self, id: u64, bytes: u64, to_server: bool) {
        if self.level < 3 {
            return;
        }
        if let Ok(mut state) = self.state.lock() {
            if let Some(record) = state.connections.iter_mut().find(|record| record.id == id) {
                sample_client_counters(record, bytes, to_server, now_epoch(), self.stat_interval);
            }
        }
    }

    fn count_server_frame(&self, id: u64, bytes: u64) {
        if self.level < 3 {
            return;
        }
        if let Ok(mut state) = self.state.lock() {
            if let Some(record) = state.connections.iter_mut().find(|record| record.id == id) {
                sample_server_counters(record, bytes, now_epoch(), self.stat_interval);
            }
        }
    }

    fn transfer_start(&self, mut record: TransferRecord) {
        if self.level < 1 {
            return;
        }
        record.file = sanitize_field(&record.file);
        record.rev = sanitize_field(&record.rev);
        record.type_name = sanitize_field(&record.type_name);
        record.state = sanitize_field(&record.state);
        record.process = sanitize_field(&record.process);
        record.digest = sanitize_field(&record.digest);
        record.handle = sanitize_field(&record.handle);
        if let Ok(mut state) = self.state.lock() {
            if let Some(conn) = state
                .connections
                .iter_mut()
                .find(|conn| conn.id == record.conn_id)
            {
                conn.faults += 1;
                conn.fault_bytes += record.server_size;
                conn.cur_file = record.file.clone();
            }
            state.transfers.push(record);
        }
    }

    fn transfer_progress(&self, handle: &str, bytes: u64) {
        if self.level < 1 {
            return;
        }
        if let Ok(mut state) = self.state.lock() {
            if let Some(record) = state
                .transfers
                .iter_mut()
                .find(|record| record.handle == handle)
            {
                sample_transfer_progress(record, bytes, now_epoch(), self.stat_interval);
            }
        }
    }

    fn transfer_done(&self, handle: &str) {
        if self.level < 1 {
            return;
        }
        if let Ok(mut state) = self.state.lock() {
            if let Some(position) = state
                .transfers
                .iter()
                .position(|record| record.handle == handle)
            {
                let record = state.transfers.remove(position);
                state.transfers_total += 1;
                state.bytes_total += record
                    .server_size
                    .max(record.bytes)
                    .max(record.live_bytes);
                if let Some(conn) = state
                    .connections
                    .iter_mut()
                    .find(|conn| conn.id == record.conn_id)
                {
                    if conn.cur_file == record.file {
                        conn.cur_file.clear();
                    }
                }
            }
        }
    }

    fn write_snapshot(&self, stats: &CacheStats) {
        let cache = stats.snapshot();
        let snapshot = match self.state.lock() {
            Ok(mut state) => {
                state.updated = now_epoch();
                state.cache_hits = cache.hits;
                state.cache_misses = cache.misses;
                state.cache_bytes_served = cache.bytes_served;
                state.cache_bytes_stored = cache.bytes_stored;
                state.cache_bytes_on_disk = cache.bytes_on_disk;
                state.cache_files_on_disk = cache.files_on_disk;
                state.cache_files_evicted = cache.files_evicted;
                state.cache_bytes_evicted = cache.bytes_evicted;
                state.cache_errors = cache.errors;
                state.clone()
            }
            Err(_) => return,
        };
        let Ok(json) = serde_json::to_vec_pretty(&snapshot) else {
            return;
        };
        let Some(parent) = self.path.parent() else {
            return;
        };
        if crate::relay::ensure_private_dir(parent).is_err() {
            return;
        }
        let tmp = parent.join(format!(
            ".monitor.{}.{}.tmp",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let write = (|| -> io::Result<()> {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            file.write_all(&json)?;
            file.flush()?;
            fs::rename(&tmp, &self.path)
        })();
        if write.is_err() {
            let _ = fs::remove_file(&tmp);
        }
    }
}

fn read_monitor(root: &Path) -> MonitorFile {
    let path = root.join("monitor.json");
    let Ok(bytes) = fs::read(path) else {
        return MonitorFile::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// Prepare the monitor for a serving process. A snapshot describes live
/// transfers and connections, so state left by an earlier process must not be
/// reported as active. Monitoring level 0 has no snapshot at all.
fn prepare_monitor(config: &ProxyConfig, database_root: &Path) -> Option<Arc<Monitor>> {
    let _ = fs::remove_file(database_root.join("monitor.json"));
    if config.monitor_level == 0 {
        return None;
    }
    Some(Arc::new(Monitor::new(
        database_root,
        config.monitor_level,
        config.monitor_interval,
        config.stat_interval,
    )))
}

/// True when `lbr.stat.interval` has elapsed since the last sample.
fn stat_window_elapsed(now: u64, last: u64, interval: u64) -> bool {
    now.saturating_sub(last) >= interval.max(1)
}

/// Accumulate a client frame into the live totals and publish them once per
/// stat window. Calling this for every frame would make the reported counters
/// advance at wire speed instead of at `lbr.stat.interval`.
fn sample_client_counters(
    record: &mut ConnectionRecord,
    bytes: u64,
    to_server: bool,
    now: u64,
    interval: u64,
) {
    record.live_recvd_from_client = record.live_recvd_from_client.saturating_add(bytes);
    if to_server {
        record.live_sent_to_server = record.live_sent_to_server.saturating_add(bytes);
    }
    if stat_window_elapsed(now, record.last_update, interval) {
        record.recvd_from_client = record.live_recvd_from_client;
        record.sent_to_server = record.live_sent_to_server;
        record.last_update = now;
    }
}

fn sample_server_counters(record: &mut ConnectionRecord, bytes: u64, now: u64, interval: u64) {
    record.live_recvd_from_server = record.live_recvd_from_server.saturating_add(bytes);
    record.live_sent_to_client = record.live_sent_to_client.saturating_add(bytes);
    if stat_window_elapsed(now, record.last_update, interval) {
        record.recvd_from_server = record.live_recvd_from_server;
        record.sent_to_client = record.live_sent_to_client;
        record.last_update = now;
    }
}

fn sample_transfer_progress(record: &mut TransferRecord, bytes: u64, now: u64, interval: u64) {
    record.live_bytes = record.live_bytes.saturating_add(bytes);
    if stat_window_elapsed(now, record.updated, interval) {
        record.bytes = record.live_bytes;
        record.updated = now;
    }
}

/// Active and total transfer counts/bytes for a `-l -s` summary. A live
/// transfer contributes to the active side; a completed one only to the
/// persisted totals.
fn transfer_totals(state: &MonitorFile) -> (u64, u64, u64, u64) {
    let active_count = state.transfers.len() as u64;
    let active_bytes: u64 = state
        .transfers
        .iter()
        .map(|record| record.server_size)
        .sum();
    if state.transfers_total >= active_count {
        (
            active_count,
            state.transfers_total,
            active_bytes,
            state.bytes_total,
        )
    } else {
        (active_count, active_count, active_bytes, active_bytes)
    }
}

fn command_name(func: &str) -> &str {
    func.strip_prefix("user-").unwrap_or(func)
}

/// Replace control characters before they reach monitor output or logs.
fn sanitize_field(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { '?' } else { ch })
        .collect()
}

/// Render the `-l` / `-l -s` query. Kept separate from the printing wrapper so
/// the field order and values can be asserted in unit tests.
fn format_monitor_transfers(state: &MonitorFile, summary: bool, now: u64) -> String {
    let mut output = String::new();
    if summary {
        let (active_count, total_count, active_bytes, total_bytes) = transfer_totals(state);
        output.push_str(&format!(
            "File transfers: {active_count} active/{total_count} total, bytes: {active_bytes} active/{total_bytes} total.\n"
        ));
        output.push_str(&format!(
            "Cache: {} hits/{} misses, {} bytes served, {} bytes stored, {} bytes on disk in {} files.\n",
            state.cache_hits,
            state.cache_misses,
            state.cache_bytes_served,
            state.cache_bytes_stored,
            state.cache_bytes_on_disk,
            state.cache_files_on_disk
        ));
        // The eviction line is additive: an empty cache keeps the exact
        // two-line summary clients already parse.
        if state.cache_files_evicted > 0
            || state.cache_bytes_evicted > 0
            || state.cache_errors > 0
        {
            output.push_str(&format!(
                "Eviction: {} files/{} bytes removed, {} cache errors.\n",
                state.cache_files_evicted, state.cache_bytes_evicted, state.cache_errors
            ));
        }
        return output;
    }
    for record in &state.transfers {
        let mtime = format_timestamp(if record.mtime > 0 { record.mtime } else { now });
        let rev = if record.rev.is_empty() {
            "1"
        } else {
            record.rev.as_str()
        };
        output.push_str(&format!(
            "{} {}.{} {} {} {} {} {} {} {} {} {} {}  0 0 0 \n",
            record.file,
            rev,
            record.type_code,
            record.type_name,
            record.state,
            record.process,
            record.digest,
            record.file_size,
            record.type_code,
            mtime,
            mtime,
            state.pid,
            format_timestamp(now)
        ));
    }
    output
}

fn print_monitor_transfers(state: &MonitorFile, summary: bool) {
    let output = format_monitor_transfers(state, summary, now_epoch());
    if !output.is_empty() {
        print!("{output}");
    }
}

/// Render the `-m1`..`-m3` query. As in the reference output, an empty
/// connection table prints nothing at all, including no header.
fn format_monitor_connections(state: &MonitorFile, detail: u8, now: u64) -> String {
    let mut output = String::new();
    if state.connections.is_empty() {
        return output;
    }
    match detail {
        1 => {
            output.push_str(&format!(
                "{:>8} {:>8} {:<12}\n",
                "pid/thd", "start_tm", "func"
            ));
            for record in &state.connections {
                output.push_str(&format!(
                    "{:>8} {:>8} {:<12}\n",
                    state.pid,
                    format_elapsed(now.saturating_sub(record.started)),
                    record.func
                ));
            }
        }
        2 => {
            output.push_str(&format!(
                "{:>8} {:<15} {:>8} {:<12} {:>8} {:>8} {:>8} {:>8}\n",
                "pid/thd", "client_addr", "start_tm", "func", "snd2clnt", "rcvfrmc", "snd2svr",
                "rcvfrms"
            ));
            for record in &state.connections {
                output.push_str(&format!(
                    "{:>8} {:<15} {:>8} {:<12} {:>8} {:>8} {:>8} {:>8}\n",
                    state.pid,
                    record.addr,
                    format_elapsed(now.saturating_sub(record.started)),
                    record.func,
                    record.sent_to_client,
                    record.recvd_from_client,
                    record.sent_to_server,
                    record.recvd_from_server
                ));
            }
        }
        _ => {
            output.push_str(&format!(
                "{:>8} {:<15} {:>8} {:<12} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8} {:>40}\n",
                "pid/thd", "client_addr", "start_tm", "func", "faults", "faultsmb", "snd2clnt",
                "rcvfrmc", "snd2svr", "rcvfrms", "last_upd", "file"
            ));
            for record in &state.connections {
                output.push_str(&format!(
                    "{:>8} {:<15} {:>8} {:<12} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8} {:>40}\n",
                    state.pid,
                    record.addr,
                    format_elapsed(now.saturating_sub(record.started)),
                    record.func,
                    record.faults,
                    record.fault_bytes.div_ceil(1024 * 1024),
                    record.sent_to_client,
                    record.recvd_from_client,
                    record.sent_to_server,
                    record.recvd_from_server,
                    format_elapsed(now.saturating_sub(record.last_update)),
                    record.cur_file
                ));
            }
        }
    }
    output
}

fn print_monitor_connections(state: &MonitorFile, detail: u8) {
    let output = format_monitor_connections(state, detail, now_epoch());
    if !output.is_empty() {
        print!("{output}");
    }
}

fn start_monitor_writer(state: Arc<ProxyState>) {
    let Some(monitor) = state.monitor.clone() else {
        return;
    };
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(monitor.interval));
        monitor.write_snapshot(&state.cache.stats);
    });
}

struct ProxyState {
    cache: Arc<Cache>,
    config: ProxyConfig,
    active: AtomicU64,
    connections: AtomicU64,
    log: Mutex<Option<std::fs::File>>,
    monitor: Option<Arc<Monitor>>,
    /// 0 = case-sensitive (default), 1 = case-insensitive. Learned from
    /// `caseHandling` fields relayed through this proxy.
    server_case_insensitive: AtomicU64,
}

impl ProxyState {
    fn log(&self, message: &str) {
        if let Ok(mut slot) = self.log.lock() {
            if let Some(file) = slot.as_mut() {
                let _ = writeln!(file, "{} {message}", unix_timestamp());
                let _ = file.flush();
            }
        }
        if self.config.debug_enabled() {
            crate::safe_eprintln!("forcecraft-proxy: {message}");
        }
    }
}

struct ActiveGuard<'a>(&'a AtomicU64);
impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Proxy entry point used by the `forcecraft-proxy` binary.
pub fn main() -> i32 {
    crate::relay::reset_sigpipe();
    match run() {
        Ok(()) => 0,
        Err(error) => {
            crate::safe_eprintln!("forcecraft-proxy: {error}");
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

    // `-l` and `-mN` are one-shot monitor queries, matching the reference
    // proxy: they read the daemon's recorded state and exit.
    if config.monitor || config.monitor_detail.is_some() {
        let snapshot = read_monitor(&database_root);
        if config.monitor {
            print_monitor_transfers(&snapshot, config.monitor_summary);
        }
        if let Some(detail) = config.monitor_detail {
            print_monitor_connections(&snapshot, detail);
        }
        return Ok(());
    }

    if let Some(purge) = &config.cache_purge {
        let days = purge.unwrap_or(config.clear_cache_thresh);
        if days == 0 {
            // Same guidance as the reference proxy.
            println!("reference software proxy info:");
            println!(
                "\tProxy cache-purge needs configurable 'proxy.clearcachethresh'. Please set it and try again."
            );
            return Ok(());
        }
        let cache = Cache::open(&cache_root, 0, None, None).map_err(|e| e.to_string())?;
        let removed = cache.purge(days).map_err(|e| e.to_string())?;
        println!("purged {removed} cached object(s) inactive for {days} day(s)");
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
        crl: crate::tls_revocation::load_upstream_crl(
            config.tls_crl.as_deref(),
            config.tls_crl_optional,
        )?,
    };

    let inbound_tls = match (&config.tls_cert, &config.tls_key) {
        (Some(cert), Some(key)) => Some(relay::load_server_tls(cert, key)?),
        (None, None) if listen.tls => {
            return Err("ssl: listen endpoint requires --ssl-cert and --ssl-key".to_string())
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err("both --ssl-cert and --ssl-key are required".to_string())
        }
        _ => None,
    };

    let cache = Arc::new(
        Cache::open(
            &cache_root,
            config.min_size,
            config.max_size,
            config.max_cache_size,
        )
        .map_err(|e| format!("open cache {}: {e}", cache_root.display()))?,
    );
    let log = match &config.log {
        Some(path) => Some({
            let mut options = OpenOptions::new();
            options.create(true).append(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let file = options
                .open(path)
                .map_err(|e| format!("open log {path}: {e}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
            }
            file
        }),
        None => None,
    };
    let monitor = prepare_monitor(&config, &database_root);
    let state = Arc::new(ProxyState {
        cache,
        config: config.clone(),
        active: AtomicU64::new(0),
        connections: AtomicU64::new(0),
        log: Mutex::new(log),
        monitor,
        server_case_insensitive: AtomicU64::new(0),
    });
    let ip_limiter = IpLimiter::from_env();

    // Case-folding mode applies to cache keys. The reference proxy warns that
    // changing it requires clearing the cache; detect the change across runs.
    if let Err(error) = prepare_case_mode(&state, &database_root) {
        state.log(&format!("case mode: {error}"));
    }
    state
        .cache
        .set_case_insensitive(config.effective_case_insensitive(&state.server_case_insensitive));

    if !config.quiet {
        crate::safe_eprintln!(
            "{}",
            startup_banner(listen.display(), target.display(), cache_root.display())
        );
    }
    if config.no_compression {
        state.log("compression between proxy and server disabled (-c)");
    } else if config.compress_server {
        state.log("proxy <-> server compression enabled (proxy.compress)");
    }
    if let Some(user) = &config.service_user {
        state.log(&format!("proxy service user configured: {user}"));
    }
    if config.monitor_level > 0 {
        state.log(&format!(
            "monitoring level {} interval {}s (state {})",
            config.monitor_level,
            config.monitor_interval,
            state
                .monitor
                .as_ref()
                .map(|monitor| monitor.path().display().to_string())
                .unwrap_or_default()
        ));
        start_monitor_writer(Arc::clone(&state));
    }

    if config.tls_cert.is_some() || config.tls_key.is_some() {
        state.log("inbound TLS enabled for accepted proxy connections");
    }

    if config.inetd {
        crate::relay::set_stdin_nonblocking();
        let client = Connection::Stdio {
            input: io::stdin(),
            output: io::stdout(),
        };
        handle_connection(client, "stdio", &target, &upstream_tls, &state)?;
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
        if state.active.load(Ordering::Relaxed) >= max_connections() {
            state.log("connection limit reached; rejecting client");
            continue;
        }
        let ip_guard = match stream.peer_addr() {
            Ok(addr) => match ip_limiter.acquire(addr.ip()) {
                Some(guard) => Some(guard),
                None => {
                    state.log(&format!(
                        "per-IP connection limit {} reached; rejecting {}",
                        ip_limiter.limit(),
                        addr.ip()
                    ));
                    continue;
                }
            },
            Err(_) => None,
        };
        let state = Arc::clone(&state);
        let log_state = Arc::clone(&state);
        let target = target.clone();
        let upstream_tls = upstream_tls.clone();
        let inbound_tls = inbound_tls.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("forcecraft-proxy-conn".to_string())
            .stack_size(1024 * 1024)
            .spawn(move || {
                let _ip_guard = ip_guard;
                if let Err(error) =
                    accept_and_run(stream, inbound_tls, &target, &upstream_tls, &state)
                {
                    state.log(&format!("connection error: {error}"));
                }
            })
        {
            log_state.log(&format!("cannot spawn connection thread: {error}"));
        }
    }
    Ok(())
}

/// Persist the selected `lbr.proxy.case` mode and warn when it changes between
/// runs, matching the reference documentation's "clear the cache" advice.
fn prepare_case_mode(state: &ProxyState, database_root: &Path) -> io::Result<()> {
    if !state.config.case_mode_set {
        return Ok(());
    }
    ensure_private_dir(database_root)?;
    let path = database_root.join("case-mode");
    let previous = fs::read_to_string(&path)
        .ok()
        .and_then(|value| value.trim().parse::<u8>().ok());
    if let Some(previous) = previous {
        if previous != state.config.case_mode {
            let warning = format!(
                "lbr.proxy.case changed from {previous} to {}; remove the proxy cache \
                 ({}) to ensure all cached contents obey the new setting",
                state.config.case_mode,
                state.cache.root().display()
            );
            crate::safe_eprintln!("forcecraft-proxy: warning: {warning}");
            state.log(&warning);
        }
    }
    fs::write(&path, format!("{}\n", state.config.case_mode))?;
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
    let peer = stream
        .peer_addr()
        .map(|addr| addr.ip().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    let client = match inbound_tls {
        Some(config) => accept_tls(stream, config)?,
        None => Connection::Plain(stream),
    };
    handle_connection(client, &peer, target, upstream_tls, state)
}

/// Per-connection relay context shared by the client/upstream handling.
struct RelayState<'a> {
    cache: &'a Cache,
    config: &'a ProxyConfig,
    stats: &'a crate::cache::CacheStats,
    monitor: Option<&'a Arc<Monitor>>,
    server_case_insensitive: &'a AtomicU64,
    conn_id: u64,
    /// Remaining `net.maxfaultpub` budget in bytes. `None` means the limit is
    /// disabled (0 MB was configured).
    fault_remaining: Option<u64>,
}

fn max_connections() -> u64 {
    std::env::var("FORCECRAFT_MAX_CONNECTIONS")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > 0)
        .unwrap_or(4096)
}

fn try_active<'a>(active: &'a AtomicU64) -> Option<ActiveGuard<'a>> {
    if active.fetch_add(1, Ordering::Relaxed) >= max_connections() {
        active.fetch_sub(1, Ordering::Relaxed);
        return None;
    }
    Some(ActiveGuard(active))
}

fn handle_connection(
    client: Connection,
    peer: &str,
    target: &Endpoint,
    upstream_tls: &UpstreamTls,
    state: &Arc<ProxyState>,
) -> Result<(), String> {
    let Some(_active) = try_active(&state.active) else {
        return Err("connection limit reached".to_string());
    };
    let conn_id = state.connections.fetch_add(1, Ordering::Relaxed) + 1;
    if state.config.debug_enabled() {
        crate::safe_eprintln!("forcecraft-proxy: connection accepted");
    }
    if let Some(monitor) = &state.monitor {
        monitor.register(conn_id, peer);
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
    let mut relay = RelayState {
        cache: &state.cache,
        config: &state.config,
        stats: &state.cache.stats,
        monitor: state.monitor.as_ref(),
        server_case_insensitive: &state.server_case_insensitive,
        conn_id,
        fault_remaining: fault_budget(state.config.max_fault_pub_mb),
    };
    let mut submit_body = SubmitBody::default();

    // Transport compression is negotiated separately per direction. We decode
    // any incoming compressed stream and, when the peer asked for it, compress
    // our own outbound stream. The client only expects compressed data after
    // it has sent `user-discover`; the reference server answers that handshake
    // with a `release` frame and then switches to `compress1`.
    let mut client_sent_discover = false;
    let mut client_compression_enabled = false;
    let mut upstream_compression_enabled = false;
    let mut client_closed = false;

    loop {
        match client.poll().map_err(|e| e.to_string())? {
            Poll::Frame(frame) => {
                let func = frame.func().unwrap_or("").to_string();
                if state.config.debug_enabled() {
                    crate::safe_eprintln!(
                        "forcecraft-proxy: client -> upstream {}",
                        if func.is_empty() {
                            "(none)".to_string()
                        } else {
                            sanitize_field(&func)
                        }
                    );
                }
                if let Some(monitor) = &relay.monitor {
                    monitor.count_client_frame(conn_id, frame_size(&frame), true);
                }

                if is_compress_marker(&func) {
                    // The client switches its own stream to compression. We
                    // terminate that layer and re-encode toward the server.
                    client.enable_decompression().map_err(|e| e.to_string())?;
                    if should_compress_upstream(&relay.config, upstream_compression_enabled) {
                        upstream.enable_compression().map_err(|e| e.to_string())?;
                        upstream_compression_enabled = true;
                    }
                    continue;
                }

                if func == "client-ResumeFile" {
                    let handle = frame.get_str("handle").unwrap_or("").to_string();
                    let hit = pending.get(&handle).and_then(|entry| match &entry.kind {
                        PendingKind::Hit {
                            path,
                            size,
                            digest,
                            body_sent: false,
                        } => Some((path.clone(), *size, digest.clone())),
                        _ => None,
                    });
                    if relay.config.debug_enabled() {
                        crate::safe_eprintln!(
                            "forcecraft-proxy: resume intercept handle={handle} hit={}",
                            hit.is_some()
                        );
                    }
                    if let Some((path, size, digest)) = hit {
                        let requested = frame
                            .get_str("offset")
                            .and_then(|value| value.parse::<u64>().ok())
                            .unwrap_or(0)
                            .min(size);
                        let requested_size = frame
                            .get_str("fileSize")
                            .and_then(|value| value.parse::<u64>().ok());
                        let requested_digest = frame.get_str("digest").unwrap_or("");
                        let offset = if requested_size == Some(size)
                            && requested_digest.eq_ignore_ascii_case(&digest)
                        {
                            requested
                        } else {
                            0
                        };
                        let mut reply = Message::new();
                        reply
                            .put("handle", handle.as_str())
                            .put("offset", offset.to_string())
                            .put("fileSize", size.to_string())
                            .put("digest", digest.as_str())
                            .put("status", if offset > 0 { "resume" } else { "restart" })
                            .put("func", "dm-OpenFile");
                        client
                            .write(&reply)
                            .map_err(|e| format!("cache hit resume reply: {e}"))?;
                        send_cached_body_file(&mut client, &handle, &path, size, offset)?;
                        relay
                            .stats
                            .bytes_served
                            .fetch_add(size.saturating_sub(offset), Ordering::Relaxed);
                        if relay.config.debug_enabled() {
                            crate::safe_eprintln!(
                                "forcecraft-proxy: cache-hit resume served handle={handle} offset={offset} size={size}"
                            );
                        }
                        if let Some(entry) = pending.get_mut(&handle) {
                            if let PendingKind::Hit { body_sent, .. } = &mut entry.kind {
                                *body_sent = true;
                            }
                        }
                        // The client already has the whole (or remaining) body.
                        // Tell the upstream the transfer is complete so it emits
                        // the CloseFile/Ack/release frames without streaming the
                        // body again; the proxy swallows its dm-OpenFile reply.
                        let mut done = Message::new();
                        done.put("handle", handle.as_str())
                            .put("offset", size.to_string())
                            .put("fileSize", size.to_string())
                            .put("digest", digest.as_str())
                            .put("func", "client-ResumeFile");
                        upstream
                            .write(&done)
                            .map_err(|e| format!("cache hit resume completion: {e}"))?;
                        continue;
                    }
                    // A hit that already sent its body gets no second reply.
                    if matches!(
                        pending.get(&handle).map(|entry| &entry.kind),
                        Some(PendingKind::Hit { body_sent: true, .. })
                    ) {
                        continue;
                    }
                }
                if func == "user-discover" {
                    client_sent_discover = true;
                }
                if let Some(monitor) = &relay.monitor {
                    if func.starts_with("user-") {
                        monitor.set_func(conn_id, &func);
                    }
                }
                if relay.config.submit_cache {
                    observe_submit(&frame, &mut submit_body, relay.cache, relay.stats);
                }
                upstream
                    .write(&frame)
                    .map_err(|e| format!("client -> upstream: {e}"))?;

                if func == "protocol"
                    && should_compress_upstream(&relay.config, upstream_compression_enabled)
                {
                    // Reference proxy behavior: send `compress1` right after
                    // the protocol request and compress the server link.
                    upstream.enable_compression().map_err(|e| e.to_string())?;
                    upstream_compression_enabled = true;
                }
            }
            Poll::Idle => {}
            Poll::Closed => {
                // A client that only shuts down its write side still needs the
                // upstream response. Half-close downstream and keep reading.
                if !client_closed {
                    client_closed = true;
                    if !upstream.half_close_write() {
                        break;
                    }
                }
            }
        }

        match upstream.poll().map_err(|e| e.to_string())? {
            Poll::Frame(frame) => {
                let func = frame.func().unwrap_or("").to_string();
                if state.config.debug_enabled() {
                    crate::safe_eprintln!(
                        "forcecraft-proxy: upstream -> client {}",
                        if func.is_empty() {
                            "(none)".to_string()
                        } else {
                            sanitize_field(&func)
                        }
                    );
                }
                if let Some(monitor) = &relay.monitor {
                    monitor.count_server_frame(conn_id, frame_size(&frame));
                }

                if is_compress_marker(&func) {
                    upstream.enable_decompression().map_err(|e| e.to_string())?;
                    if !client_compression_enabled && client_sent_discover {
                        client.enable_compression().map_err(|e| e.to_string())?;
                        client_compression_enabled = true;
                    }
                    continue;
                }
                if func.starts_with("px-") {
                    // Proxy-private server messages (e.g. px-ClientCompress)
                    // are not part of the client protocol.
                    continue;
                }
                if func == "release" && client_sent_discover && !client_compression_enabled {
                    handle_server_frame(frame, &mut client, &mut relay, &mut pending)?;
                    client.enable_compression().map_err(|e| e.to_string())?;
                    client_compression_enabled = true;
                    continue;
                }
                handle_server_frame(frame, &mut client, &mut relay, &mut pending)?;
            }
            Poll::Idle => {}
            Poll::Closed => break,
        }
    }
    drop(pending);
    if let Some(monitor) = &state.monitor {
        monitor.unregister(conn_id);
    }
    closer.close();
    Ok(())
}

fn frame_size(frame: &Message) -> u64 {
    crate::protocol::encode(frame).len() as u64
}

fn is_compress_marker(func: &str) -> bool {
    func == "compress1" || func == "compress2"
}

/// The proxy compresses its link to the server only when the operator asked
/// for it, the global disable is off, and the link is not already compressed.
/// Keeping the decision in one helper prevents the client-marker and protocol
/// paths from drifting apart.
fn should_compress_upstream(config: &ProxyConfig, already_enabled: bool) -> bool {
    !already_enabled && config.compress_server && !config.no_compression
}

fn fault_budget(max_mb: u64) -> Option<u64> {
    if max_mb == 0 {
        return None;
    }
    max_mb.checked_mul(1024 * 1024)
}

/// Cache-on-submit body state for one connection.
///
/// A submitted file is streamed straight into a temporary cache object as
/// `lbr-WriteFile`/`client-WriteFile` frames arrive. The digest and final size
/// only arrive on the closing frame, so the object is published then. No
/// body-sized buffer is kept in proxy memory; a body that overflows the cache
/// limit stops being cached while its frames keep flowing upstream.
struct SubmitBody<'a> {
    /// Writer for the file currently being streamed, started lazily on the
    /// first body chunk.
    writer: Option<AnonymousCacheWriter<'a>>,
    /// Set when the current body exceeded the cache limit or failed a write;
    /// the rest of that body is relayed without caching.
    disabled: bool,
}

impl Default for SubmitBody<'_> {
    fn default() -> Self {
        Self {
            writer: None,
            disabled: false,
        }
    }
}

/// Observe one client->server frame and stream submitted bodies into the
/// cache.
///
/// `user-submit` starts a new body. Frames whose handle is `submit` append to
/// it. The frame that advertises `digest` + `fileSize` closes it: the
/// temporary object is verified against the advertised size and P4 MD5 and
/// published only when it matches.
fn observe_submit<'a>(
    frame: &Message,
    submit: &mut SubmitBody<'a>,
    cache: &'a Cache,
    stats: &crate::cache::CacheStats,
) {
    let func = frame.func().unwrap_or("");
    if func == "user-submit" {
        submit.writer = None;
        submit.disabled = false;
        return;
    }
    let handle = frame.get_str("handle").unwrap_or("");
    if (func == "lbr-WriteFile" || func == "client-WriteFile") && handle == "submit" {
        let Some(chunk) = frame.get(b"data") else {
            return;
        };
        if submit.disabled {
            return;
        }
        if submit.writer.is_none() {
            match cache.begin_anonymous() {
                Ok(writer) => submit.writer = Some(writer),
                Err(error) => {
                    stats.errors.fetch_add(1, Ordering::Relaxed);
                    crate::safe_eprintln!(
                        "forcecraft-proxy: cannot start submit cache writer: {error}"
                    );
                    submit.disabled = true;
                    return;
                }
            }
        }
        let mut keep = true;
        if let Some(writer) = submit.writer.as_mut() {
            match writer.append(chunk) {
                Ok(true) => {}
                Ok(false) => keep = false,
                Err(error) => {
                    stats.errors.fetch_add(1, Ordering::Relaxed);
                    crate::safe_eprintln!(
                        "forcecraft-proxy: submit cache append failed: {error}"
                    );
                    keep = false;
                }
            }
        }
        if !keep {
            // Drop the writer (discarding the temporary object) and keep
            // relaying the remaining frames unchanged.
            submit.writer = None;
            submit.disabled = true;
        }
        return;
    }
    let Some(digest) = frame.get_str("digest") else {
        return;
    };
    let Some(file_size) = frame
        .get_str("fileSize")
        .and_then(|value| value.parse::<u64>().ok())
    else {
        return;
    };
    // A new file may follow this one in the same submit.
    submit.disabled = false;
    let Some(writer) = submit.writer.take() else {
        return;
    };
    if file_size == 0 {
        // Dropping the writer discards the temporary object.
        return;
    }
    match writer.commit_as(digest, file_size) {
        Ok(true) => {}
        Ok(false) => {}
        Err(error) => {
            stats.errors.fetch_add(1, Ordering::Relaxed);
            crate::safe_eprintln!("forcecraft-proxy: submit cache commit failed: {error}");
        }
    }
}

enum PendingKind<'a> {
    Hit {
        path: PathBuf,
        size: u64,
        digest: String,
        body_sent: bool,
    },
    /// A cache miss streamed straight to a temporary cache object. The body is
    /// never buffered in proxy memory.
    Stream {
        digest: String,
        writer: Option<CacheWriter<'a>>,
        size: u64,
    },
    Ignore,
}

struct Pending<'a> {
    kind: PendingKind<'a>,
    _gate: Option<GateGuard<'a>>,
}

fn handle_server_frame<'a>(
    frame: Message,
    client: &mut FrameStream,
    relay: &mut RelayState<'a>,
    pending: &mut HashMap<String, Pending<'a>>,
) -> Result<(), String> {
    // Learn the server's case handling from `p4 info` output when mode 2 is in
    // effect. The string is `sensitive` or `insensitive`.
    if relay.config.case_mode == 2 {
        if let Some(value) = frame.get_str("caseHandling") {
            let insensitive = value.eq_ignore_ascii_case("insensitive");
            relay
                .server_case_insensitive
                .store(insensitive as u64, Ordering::Relaxed);
            relay.cache.set_case_insensitive(insensitive);
        }
    }

    let func = frame.func().unwrap_or("").to_string();
    if func == "dm-OpenFile" {
        let handle = frame.get_str("handle").unwrap_or("").to_string();
        if matches!(
            pending.get(&handle).map(|entry| &entry.kind),
            Some(PendingKind::Hit { body_sent: true, .. })
        ) {
            // The client already received the proxy's cache-hit dm-OpenFile.
            return Ok(());
        }
    }
    if func == "client-OpenFile" {
        let handle = frame.get_str("handle").unwrap_or("").to_string();
        if handle.is_empty() {
            return write_to_client(client, &frame);
        }
        let digest = frame
            .get_str("digest")
            .map(|d| d.to_string())
            .unwrap_or_default();
        let size = frame
            .get_str("serverSize")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);

        // A cache hit is decided before forwarding OpenFile so the client sees
        // a normal OpenFile followed by local WriteFile frames.
        let max_object = relay.config.max_size.unwrap_or(crate::cache::max_cache_object());
        let cached = if digest.is_empty() {
            None
        } else if relay
            .cache
            .object_size(&digest)
            .map_or(false, |bytes| bytes > max_object)
        {
            let _ = relay.cache.discard(&digest);
            None
        } else {
            relay.cache.lookup(&digest)
        };
        if let Some((path, length)) = cached {
            let mismatched = size > 0 && length != size;
            if mismatched {
                // Never serve a partial, stale, or representation-mismatched
                // entry. Drop it and fall through to an upstream miss.
                let _ = relay.cache.discard(&digest);
                relay
                    .config
                    .debug_enabled()
                    .then(|| crate::safe_eprintln!("forcecraft-proxy: dropped mismatched cache entry {digest}"));
            } else {
                if relay.config.debug_enabled() {
                    crate::safe_eprintln!(
                        "forcecraft-proxy: cache hit {digest} ({length} bytes)"
                    );
                }
                write_to_client(client, &frame)?;
                let resume = frame.get_str("resumeSupported") == Some("1");
                if resume {
                    // fcc waits for dm-OpenFile before writing. Defer the body
                    // until its client-ResumeFile so the requested offset can
                    // be honoured from the cached object.
                    pending.insert(
                        handle,
                        Pending {
                            kind: PendingKind::Hit {
                                path,
                                size: length,
                                digest: digest.clone(),
                                body_sent: false,
                            },
                            _gate: None,
                        },
                    );
                } else {
                    send_cached_body_file(client, &handle, &path, length, 0)?;
                    pending.insert(
                        handle,
                        Pending {
                            kind: PendingKind::Hit {
                                path,
                                size: length,
                                digest: digest.clone(),
                                body_sent: true,
                            },
                            _gate: None,
                        },
                    );
                }
                relay.stats.hits.fetch_add(1, Ordering::Relaxed);
                if !resume {
                    relay
                        .stats
                        .bytes_served
                        .fetch_add(length, Ordering::Relaxed);
                }
                return Ok(());
            }
        }

        if digest.is_empty() || !relay.cache.should_cache_size(size) {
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

        // Coordinate concurrent misses for the same digest, subject to the
        // net.maxfaultpub budget. While waiting for another connection to
        // finish, the upstream transfer is backpressured by TCP, not lost.
        let publish = relay.fault_remaining.map_or(true, |remaining| {
            remaining >= size || size == 0
        });
        // Never wait on ourselves: a second OpenFile for the same digest on
        // this connection would block the CloseFile that releases the gate.
        let same_connection = pending.values().any(|entry| {
            matches!(&entry.kind, PendingKind::Stream { digest: other, .. } if other == &digest)
        });
        let gate = if relay.config.disable_coordination || !publish || same_connection {
            None
        } else {
            // A stalled fetch must not wedge this connection (or every other
            // client waiting on the digest) forever.
            relay
                .cache
                .acquire_timeout(&digest, std::time::Duration::from_secs(10))
        };
        let max_object = relay.config.max_size.unwrap_or(crate::cache::max_cache_object());
        if relay.cache.object_size(&digest).map_or(false, |size| size > max_object) {
            let _ = relay.cache.discard(&digest);
        }
        if let Some((path, length)) = relay.cache.lookup(&digest) {
            let mismatched = size > 0 && length != size;
            if !mismatched {
                write_to_client(client, &frame)?;
                let resume = frame.get_str("resumeSupported") == Some("1");
                if resume {
                    pending.insert(
                        handle,
                        Pending {
                            kind: PendingKind::Hit {
                                path,
                                size: length,
                                digest: digest.clone(),
                                body_sent: false,
                            },
                            _gate: None,
                        },
                    );
                } else {
                    send_cached_body_file(client, &handle, &path, length, 0)?;
                    pending.insert(
                        handle,
                        Pending {
                            kind: PendingKind::Hit {
                                path,
                                size: length,
                                digest: digest.clone(),
                                body_sent: true,
                            },
                            _gate: None,
                        },
                    );
                }
                relay.stats.hits.fetch_add(1, Ordering::Relaxed);
                if !resume {
                    relay
                        .stats
                        .bytes_served
                        .fetch_add(length, Ordering::Relaxed);
                }
                drop(gate);
                return Ok(());
            }
            let _ = relay.cache.discard(&digest);
        }
        if let Some(remaining) = relay.fault_remaining.as_mut() {
            *remaining = remaining.saturating_sub(size);
        }
        relay.stats.misses.fetch_add(1, Ordering::Relaxed);

        if let Some(monitor) = &relay.monitor {
            monitor.transfer_start(TransferRecord {
                file: depot_path(&frame),
                rev: revision(&frame),
                type_name: type_name(&frame).0,
                type_code: type_name(&frame).1,
                state: "active".to_string(),
                process: "add".to_string(),
                digest: digest.clone(),
                file_size: frame
                    .get_str("fileSize")
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(size),
                server_size: size,
                mtime: frame
                    .get_str("revtime")
                    .or_else(|| frame.get_str("time"))
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or_else(now_epoch),
                pid: std::process::id(),
                updated: now_epoch(),
                handle: handle.clone(),
                conn_id: relay.conn_id,
                bytes: 0,
                live_bytes: 0,
            });
        }

        write_to_client(client, &frame)?;
        let kind = match relay.cache.begin(&digest) {
            Ok(Some(writer)) => PendingKind::Stream {
                digest,
                writer: Some(writer),
                size,
            },
            Ok(None) => PendingKind::Ignore,
            Err(error) => {
                relay.stats.errors.fetch_add(1, Ordering::Relaxed);
                crate::safe_eprintln!(
                    "forcecraft-proxy: cannot start cache writer for {digest}: {error}"
                );
                PendingKind::Ignore
            }
        };
        pending.insert(
            handle,
            Pending {
                kind,
                _gate: gate,
            },
        );
        return Ok(());
    }

    if func == "client-WriteFile" {
        let handle = frame.get_str("handle").unwrap_or("").to_string();
        if let Some(entry) = pending.get_mut(&handle) {
            match &mut entry.kind {
                PendingKind::Hit { .. } => {
                    // This body was served from the local cache.
                    return Ok(());
                }
                PendingKind::Stream { writer, .. } => {
                    if let Some(chunk) = frame.get(b"data") {
                        let keep = match writer.as_mut() {
                            Some(sink) => match sink.append(chunk) {
                                Ok(keep) => keep,
                                Err(error) => {
                                    relay.stats.errors.fetch_add(1, Ordering::Relaxed);
                                    crate::safe_eprintln!(
                                        "forcecraft-proxy: cache append failed: {error}"
                                    );
                                    false
                                }
                            },
                            None => false,
                        };
                        if keep {
                            if let Some(monitor) = &relay.monitor {
                                monitor.transfer_progress(&handle, chunk.len() as u64);
                            }
                        } else {
                            *writer = None;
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
                PendingKind::Hit { .. } => {
                    // Keep the server's CloseFile metadata (commit, handle,
                    // type fields) while the body itself came from cache.
                    return write_to_client(client, &frame);
                }
                PendingKind::Stream { digest, writer, size } => {
                    if let Some(sink) = writer {
                        match sink.commit(&digest, size) {
                            Ok(true) => {
                                if relay.config.debug_enabled() {
                                    crate::safe_eprintln!(
                                        "forcecraft-proxy: cached {digest}"
                                    );
                                }
                            }
                            Ok(false) => {}
                            Err(error) => {
                                relay.stats.errors.fetch_add(1, Ordering::Relaxed);
                                crate::safe_eprintln!(
                                    "forcecraft-proxy: cache commit failed: {error}"
                                );
                            }
                        }
                    }
                    if let Some(monitor) = &relay.monitor {
                        monitor.transfer_done(&handle);
                    }
                    // Drop the gate before forwarding CloseFile so waiters can
                    // immediately read the completed object.
                    drop(entry._gate);
                    return write_to_client(client, &frame);
                }
                PendingKind::Ignore => {
                    if let Some(monitor) = &relay.monitor {
                        monitor.transfer_done(&handle);
                    }
                    drop(entry._gate);
                    return write_to_client(client, &frame);
                }
            }
        }
        return write_to_client(client, &frame);
    }

    write_to_client(client, &frame)
}

fn depot_path(frame: &Message) -> String {
    if let Some(value) = frame.get_str("depotFile") {
        return value.to_string();
    }
    if let Some(have) = frame.get(b"haveRec") {
        if let Some((_client, depot, _rest)) = split_have_record(have) {
            if !depot.is_empty() {
                return String::from_utf8_lossy(depot).into_owned();
            }
        }
    }
    frame.get_str("path").unwrap_or("").to_string()
}

fn revision(frame: &Message) -> String {
    if let Some(value) = frame.get_str("rev") {
        return value.to_string();
    }
    if let Some(have) = frame.get(b"haveRec") {
        if let Some((_client, _depot, rest)) = split_have_record(have) {
            if rest.len() >= 4 {
                let value = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]);
                return value.to_string();
            }
        }
    }
    "1".to_string()
}

/// Split a `haveRec`: client path, NUL, depot path, NUL, binary record data.
/// The record data is not NUL-separated (it contains revision bytes), so a
/// simple split on NUL is not sufficient.
fn split_have_record(have: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let first = have.iter().position(|byte| *byte == 0)?;
    let rest = &have[first + 1..];
    let second = rest.iter().position(|byte| *byte == 0)?;
    Some((&have[..first], &rest[..second], &rest[second + 1..]))
}

fn type_name(frame: &Message) -> (String, u32) {
    // The wire `type` is the numeric file-type bitmask rendered as three
    // decimal digits. Observed p4d values: text = 001, binary = 101. The
    // reference monitor prints a compact index (text 5, binary 4).
    match frame.get_str("type").unwrap_or("") {
        "001" => ("text".to_string(), 5),
        "101" => ("binary".to_string(), 4),
        other if !other.is_empty() => (other.to_string(), 0),
        _ => ("unknown".to_string(), 0),
    }
}

fn write_to_client(client: &mut FrameStream, frame: &Message) -> Result<(), String> {
    client
        .write(frame)
        .map_err(|e| format!("upstream -> client: {e}"))
}

/// Stream a cached object from disk without materializing it in memory.
fn send_cached_body_file(
    client: &mut FrameStream,
    handle: &str,
    path: &std::path::Path,
    size: u64,
    offset: u64,
) -> Result<(), String> {
    const CHUNK: usize = 1024 * 1024;
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("open cached body {path:?}: {e}"))?;
    if offset > 0 {
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("seek cached body {path:?}: {e}"))?;
    }
    let mut buffer = vec![0u8; CHUNK];
    let mut total = 0u64;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| format!("read cached body {path:?}: {e}"))?;
        if read == 0 {
            break;
        }
        total += read as u64;
        let mut write = Message::new();
        write
            .put("data", &buffer[..read])
            .put("handle", handle)
            .put("func", "client-WriteFile");
        client
            .write(&write)
            .map_err(|e| format!("write cached body: {e}"))?;
    }
    if total != size.saturating_sub(offset) {
        return Err(format!(
            "cached body {path:?} changed size while serving ({} != {})",
            total,
            size.saturating_sub(offset)
        ));
    }
    Ok(())
}


fn generate_certificate(config: &ProxyConfig, root: &Path) -> Result<(), String> {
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
            "/CN=ForceCraft Proxy",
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
    now_epoch()
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn format_elapsed(seconds: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        (seconds / 60) % 60,
        seconds % 60
    )
}

fn format_timestamp(epoch: u64) -> String {
    let days = (epoch / 86_400) as i64;
    let seconds = epoch % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}/{month:02}/{day:02} {:02}:{:02}:{:02}",
        seconds / 3600,
        (seconds / 60) % 60,
        seconds % 60
    )
}

/// Howard Hinnant's civil-from-days algorithm (UTC).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// One-line startup notice. The shipped compatibility surface prints a name
/// followed by a single `starting` notice; this implementation reports the
/// bound endpoint, the upstream and the cache root instead, keeping the notice
/// on one stream and one line.
fn startup_banner(
    listen: impl std::fmt::Display,
    target: impl std::fmt::Display,
    cache_root: impl std::fmt::Display,
) -> String {
    format!(
        "forcecraft-proxy: listening on {listen} -> {target} (cache {cache_root})"
    )
}

fn print_usage() {
    println!(
        "forcecraft-proxy {PROXY_VERSION_DATE}\n\n\
Usage: forcecraft-proxy [options]\n\n\
    Proxy options:\n\
\t-d              run as a daemon (re-exec detached)\n\
\t-f              run single-threaded\n\
\t-i              run for inetd (socket on stdin/stdout)\n\
\t-q              suppress startup messages\n\
\t-c              do not compress the proxy <-> server link\n\
\t-R root         proxy database root (default $P4PROOT)\n\n\
    General options:\n\
\t-h -?           print this message\n\
\t-V              print version\n\
\t-r cache        cache directory (default $P4PCACHE)\n\
\t-p port         port the proxy serves (default $P4PORT, 1666)\n\
\t-t target       upstream server (default $P4TARGET, reference:1666)\n\
\t-e size         only cache files at least this large (default $P4PFSIZE)\n\
\t-v level        debug/tunable setting (repeatable)\n\
\t-L log          error log (default $P4LOG)\n\
\t-u service      reference software user used to authorize the proxy\n\n\
    Proxy monitoring options:\n\
\t-l [-s]         list pending archive transfers (-s: summary incl. evictions) and quit\n\
\t-mN             show active connections at detail level 1-3 and quit\n\
\t-v lbr.stat.interval=N        file status interval (default 10)\n\
\t-v proxy.monitor.level=N      0-3 (default 0)\n\
\t-v proxy.monitor.interval=N   monitor refresh interval (default 10)\n\n\
    Cache options:\n\
\t-S              disable cache fault coordination\n\
\t--cache-purge   purge files inactive beyond proxy.clearcachethresh and quit\n\
\t-v proxy.clearcachethresh=N   cache purge threshold in days (0 disables)\n\
\t-v net.maxfaultpub=N          MB of coordinated faults per sync (default 100)\n\
\t-v lbr.proxy.case=N           1 fold always, 2 follow server, 3 never fold\n\
\t-v proxy.maxcachesize=SIZE    evict oldest objects beyond SIZE (default 10G; unlimited disables) (extension)\n\
\t-v proxy.maxfilesize=SIZE     largest file to store (extension)\n\n\
    Compression:\n\
\t-v proxy.compress=1           compress the proxy <-> server link (extension;\n\
\t                              requires an upstream that understands compress1)\n\n\
    TLS options:\n\
\t--ssl-cert FILE / --ssl-key FILE  serve and use TLS\n\
\t--ssl-ca FILE                     CA for an ssl: upstream\n\
\t--ssl-crl FILE                    CRL for an ssl: upstream (fail closed)\n\
\t--ssl-crl-optional                allow an absent/stale CRL with a warning\n\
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
    fn cache_budget_defaults_to_ten_gigabytes_and_unlimited_disables_it() {
        assert_eq!(DEFAULT_CACHE_BUDGET, 10 * 1024 * 1024 * 1024);
        assert_eq!(parse_cache_budget("unlimited"), Ok(None));
        assert_eq!(parse_cache_budget(" UNLIMITED "), Ok(None));
        assert_eq!(parse_cache_budget("64M"), Ok(Some(64 * 1024 * 1024)));
        assert_eq!(parse_cache_budget("0"), Ok(Some(0)));
        assert!(parse_cache_budget("ten").is_err());
    }

    #[test]
    fn startup_banner_names_the_bound_endpoint_and_cache() {
        let banner = startup_banner("127.0.0.1:1666", "127.0.0.1:1667", "/cache/root");
        assert_eq!(
            banner,
            "forcecraft-proxy: listening on 127.0.0.1:1666 -> 127.0.0.1:1667 (cache /cache/root)"
        );
        assert!(!banner.contains('\n'));
    }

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
    fn parses_the_documented_admin_and_monitor_flags() {
        let config = ProxyConfig::parse(&[
            "-u".to_string(),
            "svc-proxy".to_string(),
            "-e".to_string(),
            "1M".to_string(),
            "-xD".to_string(),
            "proxyID".to_string(),
            "-l".to_string(),
            "-s".to_string(),
            "-m3".to_string(),
            "-p1667".to_string(),
            "-q".to_string(),
        ])
        .unwrap();
        assert_eq!(config.service_user.as_deref(), Some("svc-proxy"));
        assert_eq!(config.min_size, 1024 * 1024);
        assert_eq!(config.server_id, Some(Some("proxyID".to_string())));
        assert!(config.monitor && config.monitor_summary);
        assert_eq!(config.monitor_detail, Some(3));
        assert_eq!(config.listen, "1667");
        assert!(config.quiet);

        let display_only = ProxyConfig::parse(&[
            "-xD".to_string(),
            "-m2".to_string(),
        ])
        .unwrap();
        assert_eq!(display_only.server_id, Some(None));
        assert_eq!(display_only.monitor_detail, Some(2));

        for bad in ["-m0", "-m4", "-Z"] {
            assert!(
                ProxyConfig::parse(&[bad.to_string()]).is_err(),
                "{bad} must be refused"
            );
        }
    }

    #[test]
    fn proxy_options_apply_before_the_command_line() {
        let config = ProxyConfig::parse_with_options(
            &["-p1668".to_string(), "-u".to_string(), "cli".to_string()],
            Some("-p1667 -e2M -l -s -xD envID"),
        )
        .unwrap();
        assert_eq!(config.listen, "1668", "the command line wins");
        assert_eq!(config.service_user.as_deref(), Some("cli"));
        assert_eq!(config.min_size, 2 * 1024 * 1024);
        assert!(config.monitor && config.monitor_summary);
        assert_eq!(config.server_id, Some(Some("envID".to_string())));
        assert!(ProxyConfig::parse_with_options(&[], Some("-Z")).is_err());
    }

    #[test]
    fn submit_cache_is_opt_in_and_tunables_are_validated() {
        assert!(!ProxyConfig::parse(&[]).unwrap().submit_cache);
        assert!(ProxyConfig::parse(&["-vproxy.submitcache=1".to_string()])
            .unwrap()
            .submit_cache);
        assert!(!ProxyConfig::parse(&["-vproxy.submitcache=0".to_string()])
            .unwrap()
            .submit_cache);
    }

    #[test]
    fn parses_upstream_crl_options() {
        let attached = ProxyConfig::parse(&[
            "--ssl-crl=/tmp/upstream.crl".to_string(),
            "--ssl-crl-optional".to_string(),
        ])
        .unwrap();
        assert_eq!(attached.tls_crl.as_deref(), Some("/tmp/upstream.crl"));
        assert!(attached.tls_crl_optional);

        let separated = ProxyConfig::parse(&[
            "--ssl-crl".to_string(),
            "/tmp/other.crl".to_string(),
        ])
        .unwrap();
        assert_eq!(separated.tls_crl.as_deref(), Some("/tmp/other.crl"));
        assert!(!separated.tls_crl_optional);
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

    #[test]
    fn parses_monitor_and_cache_tunables() {
        let config = ProxyConfig::parse(&[
            "-vproxy.monitor.level=3".to_string(),
            "-vproxy.monitor.interval=2".to_string(),
            "-vlbr.stat.interval=5".to_string(),
            "-vlbr.proxy.case=3".to_string(),
            "-vnet.maxfaultpub=7".to_string(),
            "-vproxy.clearcachethresh=14".to_string(),
        ])
        .unwrap();
        assert_eq!(config.monitor_level, 3);
        assert_eq!(config.monitor_interval, 2);
        assert_eq!(config.stat_interval, 5);
        assert_eq!(config.case_mode, 3);
        assert_eq!(config.max_fault_pub_mb, 7);
        assert_eq!(config.clear_cache_thresh, 14);
    }

    #[test]
    fn monitor_and_stat_intervals_are_bounded_and_default_to_ten() {
        let defaults = ProxyConfig::parse(&[]).unwrap();
        assert_eq!(defaults.monitor_interval, 10);
        assert_eq!(defaults.stat_interval, 10);

        let bounds = ProxyConfig::parse(&[
            "-vproxy.monitor.interval=1".to_string(),
            "-vlbr.stat.interval=999".to_string(),
        ])
        .unwrap();
        assert_eq!(bounds.monitor_interval, 1);
        assert_eq!(bounds.stat_interval, 999);

        for value in ["0", "1000", "nope"] {
            assert!(
                ProxyConfig::parse(&[format!("-vproxy.monitor.interval={value}")]).is_err(),
                "monitor interval {value} must be rejected"
            );
            assert!(
                ProxyConfig::parse(&[format!("--monitor-interval={value}")]).is_err(),
                "long monitor interval {value} must be rejected"
            );
        }
        for value in ["0", "nope"] {
            assert!(
                ProxyConfig::parse(&[format!("-vlbr.stat.interval={value}")]).is_err(),
                "stat interval {value} must be rejected"
            );
        }
        let long_stat = ProxyConfig::parse(&["-vlbr.stat.interval=1000".to_string()]).unwrap();
        assert_eq!(long_stat.stat_interval, 1000);
    }

    #[test]
    fn parses_cache_purge_threshold_and_explicit_days() {
        let config = ProxyConfig::parse(&["-vproxy.clearcachethresh=14".to_string()]).unwrap();
        assert_eq!(config.clear_cache_thresh, 14);
        assert_eq!(config.cache_purge, None);

        let disabled = ProxyConfig::parse(&["-vproxy.clearcachethresh=0".to_string()]).unwrap();
        assert_eq!(disabled.clear_cache_thresh, 0);

        let from_option = ProxyConfig::parse(&["--cache-purge".to_string()]).unwrap();
        assert_eq!(from_option.cache_purge, Some(None));

        let explicit = ProxyConfig::parse(&[
            "--cache-purge".to_string(),
            "7".to_string(),
        ])
        .unwrap();
        assert_eq!(explicit.cache_purge, Some(Some(7)));

        let attached = ProxyConfig::parse(&["--cache-purge=9".to_string()]).unwrap();
        assert_eq!(attached.cache_purge, Some(Some(9)));
        assert!(ProxyConfig::parse(&["--cache-purge=lots".to_string()]).is_err());
    }

    #[test]
    fn rejects_invalid_case_and_monitor_levels() {
        assert!(ProxyConfig::parse(&["-vlbr.proxy.case=4".to_string()]).is_err());
        assert!(ProxyConfig::parse(&["-vproxy.monitor.level=9".to_string()]).is_err());
        assert!(ProxyConfig::parse(&["-m4".to_string()]).is_err());
    }

    #[test]
    fn compression_policy_is_disabled_by_minus_c_and_requires_opt_in() {
        let plain = ProxyConfig::parse(&[]).unwrap();
        assert!(!should_compress_upstream(&plain, false));

        let enabled = ProxyConfig::parse(&["-vproxy.compress=1".to_string()]).unwrap();
        assert!(enabled.compress_server);
        assert!(should_compress_upstream(&enabled, false));
        assert!(
            !should_compress_upstream(&enabled, true),
            "an already compressed link is not compressed twice"
        );

        let disabled = ProxyConfig::parse(&[
            "-vproxy.compress=1".to_string(),
            "-c".to_string(),
        ])
        .unwrap();
        assert!(disabled.no_compression);
        assert!(!should_compress_upstream(&disabled, false));
    }

    #[test]
    fn only_compress1_and_compress2_are_markers() {
        assert!(is_compress_marker("compress1"));
        assert!(is_compress_marker("compress2"));
        assert!(!is_compress_marker("compress"));
        assert!(!is_compress_marker("compress3"));
        assert!(!is_compress_marker("user-discover"));
    }

    #[test]
    fn formats_timestamps_in_utc() {
        assert_eq!(format_timestamp(0), "1970/01/01 00:00:00");
        assert_eq!(format_timestamp(1_700_000_000), "2023/11/14 22:13:20");
    }

    fn submit_cache(name: &str, max_size: Option<u64>) -> (PathBuf, Cache) {
        let root = std::env::temp_dir().join(format!(
            "forcecraft-proxy-test-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let cache = Cache::open(&root, 0, max_size, None).unwrap();
        (root, cache)
    }

    fn leftover_temps(root: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(read) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in read.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.to_string_lossy().ends_with(".part")
                    || path.to_string_lossy().ends_with(".tmp")
                {
                    found.push(path);
                }
            }
        }
        found
    }

    fn cache_soak_fixture(
        name: &str,
        max_object: u64,
        max_total: u64,
    ) -> (PathBuf, Cache, ProxyConfig) {
        let root = std::env::temp_dir().join(format!(
            "forcecraft-proxy-cache-soak-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let cache = Cache::open(&root, 0, Some(max_object), Some(max_total)).unwrap();
        let mut config = ProxyConfig::default();
        config.max_size = Some(max_object);
        (root, cache, config)
    }

    /// Two frame streams over a loopback pair: the test reads what the proxy
    /// writes to the client, the other end is the client side of the relay.
    fn server_frame_pair() -> (FrameStream, FrameStream) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind frame pair");
        let address = listener.local_addr().unwrap();
        let client = TcpStream::connect(address).expect("connect frame pair");
        let (server, _) = listener.accept().expect("accept frame pair");
        client
            .set_read_timeout(Some(Duration::from_millis(10)))
            .unwrap();
        (
            FrameStream::new(Connection::Plain(client)),
            FrameStream::new(Connection::Plain(server)),
        )
    }

    fn next_frame(stream: &mut FrameStream) -> Message {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            match stream.poll().expect("read proxy frame") {
                Poll::Frame(frame) => return frame,
                Poll::Idle => assert!(
                    std::time::Instant::now() < deadline,
                    "timed out waiting for a proxy frame"
                ),
                Poll::Closed => panic!("proxy closed before the expected frame"),
            }
        }
    }

    fn open_frame(handle: &str, digest: &str, size: u64) -> Message {
        let mut frame = Message::new();
        frame
            .put("func", "client-OpenFile")
            .put("handle", handle)
            .put("depotFile", format!("//depot/{handle}"))
            .put("clientFile", format!("/tmp/{handle}"))
            .put("digest", digest)
            .put("serverSize", size.to_string())
            .put("fileSize", size.to_string())
            .put("type", "001");
        frame
    }

    fn write_body_frame(handle: &str, data: &[u8]) -> Message {
        let mut frame = Message::new();
        frame
            .put("func", "client-WriteFile")
            .put("handle", handle)
            .put("data", data);
        frame
    }

    fn close_frame(handle: &str) -> Message {
        let mut frame = Message::new();
        frame.put("func", "client-CloseFile").put("handle", handle);
        frame
    }

    /// Ground truth: every published object under the cache root and the bytes
    /// it occupies. Dot-prefixed names are in-progress temporary files and are
    /// checked separately.
    fn scan_cache_files(root: &Path) -> (u64, u64) {
        let mut bytes = 0u64;
        let mut files = 0u64;
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(read) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in read.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if !path
                    .file_name()
                    .map(|name| name.to_string_lossy().starts_with('.'))
                    .unwrap_or(false)
                {
                    files += 1;
                    bytes += entry.metadata().unwrap().len();
                }
            }
        }
        (bytes, files)
    }

    fn assert_cache_usage(root: &Path, cache: &Cache, limit: u64) {
        let snapshot = cache.stats().snapshot();
        let (bytes, files) = scan_cache_files(root);
        assert_eq!(
            snapshot.bytes_on_disk, bytes,
            "bytes_on_disk must match the object tree"
        );
        assert_eq!(
            snapshot.files_on_disk, files,
            "files_on_disk must match the object tree"
        );
        assert!(
            bytes <= limit,
            "cache holds {bytes} bytes, above the {limit}-byte ceiling"
        );
        let temps = leftover_temps(root);
        assert!(temps.is_empty(), "temporary files left behind: {temps:?}");
    }

    fn set_cache_times(path: &Path, time: SystemTime) {
        let file = OpenOptions::new().write(true).open(path).unwrap();
        let times = std::fs::FileTimes::new()
            .set_accessed(time)
            .set_modified(time);
        file.set_times(times).unwrap();
    }

    #[test]
    fn proxy_cache_soak_stays_bounded_and_counts_hits() {
        let per_object = 96u64;
        let total = 2048u64;
        let (root, cache, config) = cache_soak_fixture("evict", per_object, total);
        let (mut client, mut server) = server_frame_pair();
        let stats = cache.stats();
        let case = AtomicU64::new(0);
        let mut relay = RelayState {
            cache: &cache,
            config: &config,
            stats: &stats,
            monitor: None,
            server_case_insensitive: &case,
            conn_id: 1,
            fault_remaining: None,
        };
        let mut pending: HashMap<String, Pending<'_>> = HashMap::new();
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let count = 320u64;
        let mut inserted: Vec<(String, Vec<u8>)> = Vec::new();

        for i in 0..count {
            let size = 16 + (i % 48) as usize;
            let mut data = vec![(i % 251) as u8; size];
            data[..8].copy_from_slice(&i.to_be_bytes());
            let digest = format!("{:X}", md5::compute(&data));
            let handle = format!("i{i}");

            let before = stats.snapshot();
            handle_server_frame(
                open_frame(&handle, &digest, size as u64),
                &mut server,
                &mut relay,
                &mut pending,
            )
            .unwrap();
            assert_eq!(next_frame(&mut client).func(), Some("client-OpenFile"));
            let after_open = stats.snapshot();
            assert_eq!(after_open.hits, before.hits, "iteration {i}");
            assert_eq!(after_open.misses, before.misses + 1, "iteration {i}");

            handle_server_frame(
                write_body_frame(&handle, &data),
                &mut server,
                &mut relay,
                &mut pending,
            )
            .unwrap();
            assert_eq!(next_frame(&mut client).func(), Some("client-WriteFile"));
            handle_server_frame(
                close_frame(&handle),
                &mut server,
                &mut relay,
                &mut pending,
            )
            .unwrap();
            assert_eq!(next_frame(&mut client).func(), Some("client-CloseFile"));

            // A deterministic age order makes the residency assertions below
            // independent of filesystem timestamp granularity.
            let path = cache.object_path(&digest).expect("object path");
            set_cache_times(&path, base + Duration::from_secs(i));
            assert!(
                cache.lookup(&digest).is_some(),
                "iteration {i} must leave the object resident"
            );
            assert_cache_usage(&root, &cache, total);
            inserted.push((digest, data));
        }

        let after_insert = stats.snapshot();
        assert_eq!(after_insert.hits, 0, "insertions are all misses");
        assert_eq!(after_insert.misses, count);
        assert!(after_insert.files_evicted > 0, "the soak must evict");
        assert!(after_insert.bytes_evicted > 0, "the soak must evict");
        assert_eq!(
            after_insert.bytes_on_disk + after_insert.bytes_evicted,
            after_insert.bytes_stored,
            "every stored byte is either resident or evicted"
        );
        assert_eq!(
            after_insert.files_on_disk + after_insert.files_evicted,
            after_insert.files_stored,
            "every stored file is either resident or evicted"
        );

        let resident: Vec<usize> = inserted
            .iter()
            .enumerate()
            .filter(|(_, (digest, _))| cache.lookup(digest).is_some())
            .map(|(index, _)| index)
            .collect();
        assert!(!resident.is_empty(), "the newest objects must remain");
        assert!(
            resident.len() < inserted.len(),
            "a small ceiling must evict older objects"
        );

        // Proxy-style hits: the handler serves the body from disk and moves the
        // hit/bytes-served counters without touching the cache contents.
        let checked_hits = resident.len().min(24);
        let before_hits = stats.snapshot();
        let mut expected_served = 0u64;
        for &index in &resident[..checked_hits] {
            let (digest, data) = &inserted[index];
            let handle = format!("hit{index}");
            handle_server_frame(
                open_frame(&handle, digest, data.len() as u64),
                &mut server,
                &mut relay,
                &mut pending,
            )
            .unwrap();
            assert_eq!(next_frame(&mut client).func(), Some("client-OpenFile"));
            let body = next_frame(&mut client);
            assert_eq!(body.func(), Some("client-WriteFile"));
            assert_eq!(body.get(b"data"), Some(data.as_slice()));
            handle_server_frame(
                close_frame(&handle),
                &mut server,
                &mut relay,
                &mut pending,
            )
            .unwrap();
            assert_eq!(next_frame(&mut client).func(), Some("client-CloseFile"));
            expected_served += data.len() as u64;
        }
        let after_hits = stats.snapshot();
        assert_eq!(after_hits.hits - before_hits.hits, checked_hits as u64);
        assert_eq!(after_hits.misses, before_hits.misses);
        assert_eq!(
            after_hits.bytes_served - before_hits.bytes_served,
            expected_served
        );
        assert_eq!(after_hits.files_on_disk, before_hits.files_on_disk);
        assert_eq!(after_hits.bytes_on_disk, before_hits.bytes_on_disk);
        assert_cache_usage(&root, &cache, total);

        // Re-request objects that eviction removed: each is a miss that streams
        // a fresh body into the same bounded cache.
        let evicted: Vec<usize> = inserted
            .iter()
            .enumerate()
            .filter(|(_, (digest, _))| cache.lookup(digest).is_none())
            .map(|(index, _)| index)
            .collect();
        assert!(!evicted.is_empty(), "the soak must leave evicted objects");
        let checked_misses = evicted.len().min(24);
        let before_misses = stats.snapshot();
        for &index in &evicted[..checked_misses] {
            let (digest, data) = &inserted[index];
            let handle = format!("miss{index}");
            handle_server_frame(
                open_frame(&handle, digest, data.len() as u64),
                &mut server,
                &mut relay,
                &mut pending,
            )
            .unwrap();
            assert_eq!(next_frame(&mut client).func(), Some("client-OpenFile"));
            handle_server_frame(
                write_body_frame(&handle, data),
                &mut server,
                &mut relay,
                &mut pending,
            )
            .unwrap();
            assert_eq!(next_frame(&mut client).func(), Some("client-WriteFile"));
            handle_server_frame(
                close_frame(&handle),
                &mut server,
                &mut relay,
                &mut pending,
            )
            .unwrap();
            assert_eq!(next_frame(&mut client).func(), Some("client-CloseFile"));
            assert_cache_usage(&root, &cache, total);
        }
        let after_misses = stats.snapshot();
        assert_eq!(
            after_misses.misses - before_misses.misses,
            checked_misses as u64
        );
        assert_eq!(after_misses.hits, before_misses.hits);
        assert!(after_misses.bytes_on_disk <= total);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn proxy_cache_discards_a_size_mismatch_and_removes_its_temp() {
        let per_object = 96u64;
        let total = 1024u64;
        let (root, cache, config) = cache_soak_fixture("discard", per_object, total);
        let (mut client, mut server) = server_frame_pair();
        let stats = cache.stats();
        let case = AtomicU64::new(0);
        let mut relay = RelayState {
            cache: &cache,
            config: &config,
            stats: &stats,
            monitor: None,
            server_case_insensitive: &case,
            conn_id: 1,
            fault_remaining: None,
        };
        let mut pending: HashMap<String, Pending<'_>> = HashMap::new();
        let data = b"discard me".to_vec();
        let digest = format!("{:X}", md5::compute(&data));

        // Seed one resident object through the normal miss path.
        handle_server_frame(
            open_frame("seed", &digest, data.len() as u64),
            &mut server,
            &mut relay,
            &mut pending,
        )
        .unwrap();
        assert_eq!(next_frame(&mut client).func(), Some("client-OpenFile"));
        handle_server_frame(
            write_body_frame("seed", &data),
            &mut server,
            &mut relay,
            &mut pending,
        )
        .unwrap();
        assert_eq!(next_frame(&mut client).func(), Some("client-WriteFile"));
        handle_server_frame(
            close_frame("seed"),
            &mut server,
            &mut relay,
            &mut pending,
        )
        .unwrap();
        assert_eq!(next_frame(&mut client).func(), Some("client-CloseFile"));
        let seeded = stats.snapshot();
        assert_eq!(seeded.files_on_disk, 1);
        assert_eq!(seeded.bytes_on_disk, data.len() as u64);

        // A later OpenFile that advertises a different size must invalidate the
        // entry instead of serving stale bytes.
        handle_server_frame(
            open_frame("stale", &digest, data.len() as u64 + 1),
            &mut server,
            &mut relay,
            &mut pending,
        )
        .unwrap();
        assert_eq!(next_frame(&mut client).func(), Some("client-OpenFile"));
        let discarded = stats.snapshot();
        assert_eq!(
            discarded.files_on_disk, 0,
            "the mismatched object must be removed"
        );
        assert_eq!(discarded.bytes_on_disk, 0);
        assert_eq!(
            discarded.files_evicted, seeded.files_evicted,
            "a discard is not an eviction"
        );
        assert_eq!(discarded.misses, seeded.misses + 1);

        // Complete the now-upstream transfer with the original body. The
        // advertised size still disagrees, so commit must discard its temp.
        handle_server_frame(
            write_body_frame("stale", &data),
            &mut server,
            &mut relay,
            &mut pending,
        )
        .unwrap();
        assert_eq!(next_frame(&mut client).func(), Some("client-WriteFile"));
        handle_server_frame(
            close_frame("stale"),
            &mut server,
            &mut relay,
            &mut pending,
        )
        .unwrap();
        assert_eq!(next_frame(&mut client).func(), Some("client-CloseFile"));
        assert!(cache.lookup(&digest).is_none());
        assert_cache_usage(&root, &cache, total);

        // A correct retry repopulates the cache and is served as a hit.
        handle_server_frame(
            open_frame("retry", &digest, data.len() as u64),
            &mut server,
            &mut relay,
            &mut pending,
        )
        .unwrap();
        assert_eq!(next_frame(&mut client).func(), Some("client-OpenFile"));
        handle_server_frame(
            write_body_frame("retry", &data),
            &mut server,
            &mut relay,
            &mut pending,
        )
        .unwrap();
        assert_eq!(next_frame(&mut client).func(), Some("client-WriteFile"));
        handle_server_frame(
            close_frame("retry"),
            &mut server,
            &mut relay,
            &mut pending,
        )
        .unwrap();
        assert_eq!(next_frame(&mut client).func(), Some("client-CloseFile"));
        assert!(cache.lookup(&digest).is_some());

        let before_hit = stats.snapshot();
        handle_server_frame(
            open_frame("hit", &digest, data.len() as u64),
            &mut server,
            &mut relay,
            &mut pending,
        )
        .unwrap();
        assert_eq!(next_frame(&mut client).func(), Some("client-OpenFile"));
        assert_eq!(next_frame(&mut client).func(), Some("client-WriteFile"));
        handle_server_frame(
            close_frame("hit"),
            &mut server,
            &mut relay,
            &mut pending,
        )
        .unwrap();
        assert_eq!(next_frame(&mut client).func(), Some("client-CloseFile"));
        let after_hit = stats.snapshot();
        assert_eq!(after_hit.hits, before_hit.hits + 1);
        assert_eq!(
            after_hit.bytes_served - before_hit.bytes_served,
            data.len() as u64
        );
        assert_cache_usage(&root, &cache, total);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn observes_a_submitted_file_body() {
        let (root, cache) = submit_cache("submit-body", None);
        let mut submit = SubmitBody::default();
        let mut start = Message::new();
        start.put("func", "user-submit");
        observe_submit(&start, &mut submit, &cache, &cache.stats);

        for chunk in [b"hello ".as_slice(), b"world".as_slice()] {
            let mut write = Message::new();
            write
                .put("func", "lbr-WriteFile")
                .put("handle", "submit")
                .put("data", chunk);
            observe_submit(&write, &mut submit, &cache, &cache.stats);
        }

        let mut close = Message::new();
        close
            // md5("hello world")
            .put("digest", "5EB63BBBE01EEED093CB22BB8F5ACDC3")
            .put("fileSize", "11")
            .put("path", "/tmp/file");
        observe_submit(&close, &mut submit, &cache, &cache.stats);
        assert_eq!(
            cache
                .get("5eb63bbbe01eeed093cb22bb8f5acdc3")
                .unwrap()
                .unwrap(),
            b"hello world"
        );
        assert!(submit.writer.is_none());
        assert!(leftover_temps(&root).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn gzip_submitted_body_is_cached_with_the_advertised_digest() {
        let (root, cache) = submit_cache("submit-gzip", None);
        let mut submit = SubmitBody::default();
        let mut start = Message::new();
        start.put("func", "user-submit");
        observe_submit(&start, &mut submit, &cache, &cache.stats);

        // A gzip representation has a digest of its own. The upstream path
        // already accepts that representation, so the submit path does too.
        let mut body = vec![0x1f, 0x8b];
        body.extend_from_slice(b"compressed bytes");
        let mut write = Message::new();
        write
            .put("func", "client-WriteFile")
            .put("handle", "submit")
            .put("data", body.as_slice());
        observe_submit(&write, &mut submit, &cache, &cache.stats);

        let digest = format!("{:X}", md5::compute(b"decompressed content"));
        let mut close = Message::new();
        close
            .put("digest", digest.as_str())
            .put("fileSize", body.len().to_string());
        observe_submit(&close, &mut submit, &cache, &cache.stats);
        assert_eq!(cache.get(&digest).unwrap().unwrap(), body);
        assert!(submit.writer.is_none());
        assert!(leftover_temps(&root).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_a_submitted_body_that_does_not_match_its_digest() {
        let (root, cache) = submit_cache("submit-bad-digest", None);
        let mut submit = SubmitBody::default();
        let mut write = Message::new();
        write
            .put("func", "lbr-WriteFile")
            .put("handle", "submit")
            .put("data", b"poisoned".as_slice());
        observe_submit(&write, &mut submit, &cache, &cache.stats);
        let mut close = Message::new();
        close
            .put("digest", "5EB63BBBE01EEED093CB22BB8F5ACDC3")
            .put("fileSize", "8");
        observe_submit(&close, &mut submit, &cache, &cache.stats);
        assert!(cache
            .get("5eb63bbbe01eeed093cb22bb8f5acdc3")
            .unwrap()
            .is_none());
        assert!(leftover_temps(&root).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn submitted_body_over_the_limit_is_not_cached() {
        let (root, cache) = submit_cache("submit-over-limit", Some(4));
        let mut submit = SubmitBody::default();
        let mut write = Message::new();
        write
            .put("func", "lbr-WriteFile")
            .put("handle", "submit")
            .put("data", b"0123456789".as_slice());
        observe_submit(&write, &mut submit, &cache, &cache.stats);
        assert!(submit.writer.is_none());
        assert!(leftover_temps(&root).is_empty());

        // Later writes and the closing frame are still observed but ignored.
        let mut close = Message::new();
        close
            .put("digest", "7815696ECBF1C96E6894B779456D330E")
            .put("fileSize", "10");
        observe_submit(&close, &mut submit, &cache, &cache.stats);
        assert!(cache
            .get("7815696ECBF1C96E6894B779456D330E")
            .unwrap()
            .is_none());
        assert!(leftover_temps(&root).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_new_submit_discards_a_partial_body() {
        let (root, cache) = submit_cache("submit-reset", None);
        let mut submit = SubmitBody::default();
        let mut write = Message::new();
        write
            .put("func", "lbr-WriteFile")
            .put("handle", "submit")
            .put("data", b"partial".as_slice());
        observe_submit(&write, &mut submit, &cache, &cache.stats);
        assert!(submit.writer.is_some());

        let mut restart = Message::new();
        restart.put("func", "user-submit");
        observe_submit(&restart, &mut submit, &cache, &cache.stats);
        assert!(submit.writer.is_none());
        assert!(leftover_temps(&root).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn maps_reference_file_type_codes() {
        let mut text = Message::new();
        text.put("type", "001");
        assert_eq!(type_name(&text), ("text".to_string(), 5));
        let mut binary = Message::new();
        binary.put("type", "101");
        assert_eq!(type_name(&binary), ("binary".to_string(), 4));
    }

    #[test]
    fn extracts_revision_and_depot_path_from_have_record() {
        let mut frame = Message::new();
        let mut have = b"//client/file".to_vec();
        have.push(0);
        have.extend_from_slice(b"//depot/file");
        have.push(0);
        have.extend_from_slice(&2u32.to_le_bytes());
        have.extend_from_slice(b"\0\0\0\0");
        have.push(0);
        frame.put("haveRec", have);
        assert_eq!(depot_path(&frame), "//depot/file");
        assert_eq!(revision(&frame), "2");
    }

    #[test]
    fn max_fault_budget_uses_megabytes() {
        assert_eq!(fault_budget(1), Some(1024 * 1024));
        assert_eq!(fault_budget(0), None);
    }

    fn monitor_fixture(name: &str, level: u8, stat_interval: u64) -> (PathBuf, Monitor) {
        let root = std::env::temp_dir().join(format!(
            "forcecraft-proxy-monitor-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let monitor = Monitor::new(&root, level, 10, stat_interval);
        (root, monitor)
    }

    fn transfer(handle: &str, size: u64) -> TransferRecord {
        TransferRecord {
            file: format!("//depot/{handle}"),
            handle: handle.to_string(),
            server_size: size,
            conn_id: 1,
            state: "active".to_string(),
            updated: now_epoch(),
            ..TransferRecord::default()
        }
    }

    #[test]
    fn connection_counters_refresh_at_the_stat_interval() {
        let (root, monitor) = monitor_fixture("connection-throttle", 3, 10);
        monitor.register(1, "127.0.0.1");

        // The first frame only moves the live total; the reported counters
        // wait for the stat window to elapse.
        monitor.count_client_frame(1, 100, true);
        {
            let state = monitor.state.lock().unwrap();
            let record = &state.connections[0];
            assert_eq!(record.recvd_from_client, 0);
            assert_eq!(record.sent_to_server, 0);
            assert_eq!(record.live_recvd_from_client, 100);
        }

        {
            let mut state = monitor.state.lock().unwrap();
            state.connections[0].last_update = now_epoch().saturating_sub(20);
        }
        monitor.count_client_frame(1, 50, true);
        {
            let state = monitor.state.lock().unwrap();
            let record = &state.connections[0];
            assert_eq!(record.recvd_from_client, 150);
            assert_eq!(record.sent_to_server, 150);
        }

        {
            let mut state = monitor.state.lock().unwrap();
            state.connections[0].last_update = now_epoch().saturating_sub(20);
        }
        monitor.count_server_frame(1, 25);
        let state = monitor.state.lock().unwrap();
        let record = &state.connections[0];
        assert_eq!(record.recvd_from_server, 25);
        assert_eq!(record.sent_to_client, 25);
        drop(state);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn transfer_progress_publishes_only_at_the_stat_interval() {
        let (root, monitor) = monitor_fixture("transfer-throttle", 1, 10);
        monitor.transfer_start(transfer("body", 300));

        monitor.transfer_progress("body", 100);
        {
            let state = monitor.state.lock().unwrap();
            let record = &state.transfers[0];
            assert_eq!(record.bytes, 0);
            assert_eq!(record.live_bytes, 100);
        }

        {
            let mut state = monitor.state.lock().unwrap();
            state.transfers[0].updated = now_epoch().saturating_sub(20);
        }
        monitor.transfer_progress("body", 200);
        let state = monitor.state.lock().unwrap();
        let record = &state.transfers[0];
        // The sample reports every byte seen so far, not just the frame that
        // happened to cross the boundary.
        assert_eq!(record.bytes, 300);
        assert_eq!(record.live_bytes, 300);
        drop(state);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn monitor_snapshot_carries_transfer_and_cache_fields() {
        let (root, monitor) = monitor_fixture("snapshot-fields", 2, 10);
        monitor.register(7, "192.0.2.10");
        monitor.transfer_start(transfer("snap", 4096));

        let stats = CacheStats::default();
        stats.hits.store(3, Ordering::Relaxed);
        stats.misses.store(4, Ordering::Relaxed);
        stats.bytes_served.store(500, Ordering::Relaxed);
        stats.bytes_stored.store(600, Ordering::Relaxed);
        stats.bytes_on_disk.store(700, Ordering::Relaxed);
        stats.files_on_disk.store(2, Ordering::Relaxed);
        stats.files_evicted.store(5, Ordering::Relaxed);
        stats.bytes_evicted.store(6000, Ordering::Relaxed);
        stats.errors.store(1, Ordering::Relaxed);
        monitor.write_snapshot(&stats);

        let bytes = fs::read(root.join("monitor.json")).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        for field in [
            "pid",
            "level",
            "updated",
            "transfers_total",
            "bytes_total",
            "connections",
            "transfers",
            "cache_hits",
            "cache_misses",
            "cache_bytes_served",
            "cache_bytes_stored",
            "cache_bytes_on_disk",
            "cache_files_on_disk",
            "cache_files_evicted",
            "cache_bytes_evicted",
            "cache_errors",
        ] {
            assert!(value.get(field).is_some(), "snapshot is missing {field}");
        }
        assert_eq!(value["cache_hits"].as_u64(), Some(3));
        assert_eq!(value["cache_misses"].as_u64(), Some(4));
        assert_eq!(value["cache_bytes_served"].as_u64(), Some(500));
        assert_eq!(value["cache_bytes_stored"].as_u64(), Some(600));
        assert_eq!(value["cache_bytes_on_disk"].as_u64(), Some(700));
        assert_eq!(value["cache_files_on_disk"].as_u64(), Some(2));
        assert_eq!(value["cache_files_evicted"].as_u64(), Some(5));
        assert_eq!(value["cache_bytes_evicted"].as_u64(), Some(6000));
        assert_eq!(value["cache_errors"].as_u64(), Some(1));
        assert_eq!(value["connections"].as_array().unwrap().len(), 1);
        assert_eq!(value["connections"][0]["addr"], "192.0.2.10");
        assert_eq!(value["transfers"].as_array().unwrap().len(), 1);
        assert_eq!(value["transfers"][0]["file"], "//depot/snap");
        assert_eq!(value["transfers"][0]["state"], "active");
        assert!(
            value["transfers"][0].get("live_bytes").is_none(),
            "live-only counters stay out of the snapshot"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn older_monitor_snapshots_load_with_defaults() {
        let (root, _monitor) = monitor_fixture("old-monitor", 0, 10);
        fs::write(
            root.join("monitor.json"),
            br#"{"pid":4242,"level":2,"updated":123,"transfers_total":9,"bytes_total":4096}"#,
        )
        .unwrap();

        let state = read_monitor(&root);
        assert_eq!(state.pid, 4242);
        assert_eq!(state.level, 2);
        assert_eq!(state.updated, 123);
        assert_eq!(state.transfers_total, 9);
        assert_eq!(state.bytes_total, 4096);
        assert!(state.connections.is_empty());
        assert!(state.transfers.is_empty());
        assert_eq!(state.cache_hits, 0);
        assert_eq!(state.cache_misses, 0);
        assert_eq!(state.cache_bytes_served, 0);
        assert_eq!(state.cache_bytes_stored, 0);
        assert_eq!(state.cache_bytes_on_disk, 0);
        assert_eq!(state.cache_files_on_disk, 0);
        assert_eq!(state.cache_files_evicted, 0);
        assert_eq!(state.cache_bytes_evicted, 0);
        assert_eq!(state.cache_errors, 0);

        // Unreadable snapshots still fall back to a clean default.
        fs::write(root.join("monitor.json"), b"not json").unwrap();
        let state = read_monitor(&root);
        assert_eq!(state.pid, 0);
        assert_eq!(state.transfers_total, 0);
        assert!(state.transfers.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn transfer_listing_uses_the_documented_field_order() {
        let state = MonitorFile {
            pid: 4242,
            transfers: vec![TransferRecord {
                file: "//depot/file".to_string(),
                rev: "4".to_string(),
                type_name: "binary".to_string(),
                type_code: 4,
                state: "active".to_string(),
                process: "add".to_string(),
                digest: "ABCD".to_string(),
                file_size: 5_000_000,
                server_size: 5_000_000,
                mtime: 1_700_000_000,
                ..TransferRecord::default()
            }],
            ..MonitorFile::default()
        };

        let output = format_monitor_transfers(&state, false, 1_700_000_100);
        assert_eq!(
            output,
            concat!(
                "//depot/file 4.4 binary active add ABCD 5000000 4 ",
                "2023/11/14 22:13:20 2023/11/14 22:13:20 4242 ",
                "2023/11/14 22:15:00  0 0 0 \n"
            )
        );
        assert_eq!(
            format_monitor_transfers(&MonitorFile::default(), false, 0),
            ""
        );
    }

    #[test]
    fn transfer_summary_reports_active_totals_and_cache_fields() {
        let state = MonitorFile {
            transfers: vec![transfer("live", 300)],
            transfers_total: 7,
            bytes_total: 1_000,
            cache_hits: 3,
            cache_misses: 4,
            cache_bytes_served: 500,
            cache_bytes_stored: 600,
            cache_bytes_on_disk: 700,
            cache_files_on_disk: 2,
            ..MonitorFile::default()
        };

        let output = format_monitor_transfers(&state, true, 0);
        assert_eq!(
            output,
            concat!(
                "File transfers: 1 active/7 total, bytes: 300 active/1000 total.\n",
                "Cache: 3 hits/4 misses, 500 bytes served, 600 bytes stored, ",
                "700 bytes on disk in 2 files.\n"
            )
        );
    }

    #[test]
    fn transfer_summary_reports_eviction_and_error_metrics() {
        let mut state = MonitorFile {
            cache_hits: 3,
            cache_misses: 4,
            cache_bytes_served: 500,
            cache_bytes_stored: 600,
            cache_bytes_on_disk: 700,
            cache_files_on_disk: 2,
            cache_files_evicted: 5,
            cache_bytes_evicted: 6000,
            cache_errors: 1,
            ..MonitorFile::default()
        };
        let output = format_monitor_transfers(&state, true, 0);
        assert!(output.contains(
            "Eviction: 5 files/6000 bytes removed, 1 cache errors.\n"
        ), "{output}");

        // An empty eviction history leaves the established two-line summary
        // byte-for-byte unchanged for scripts that already parse it.
        state.cache_files_evicted = 0;
        state.cache_bytes_evicted = 0;
        state.cache_errors = 0;
        let output = format_monitor_transfers(&state, true, 0);
        assert_eq!(output.lines().count(), 2);
        assert!(!output.contains("Eviction:"));
    }

    #[test]
    fn eviction_counters_flow_from_the_cache_into_the_snapshot() {
        let (root, monitor) = monitor_fixture("eviction-metrics", 1, 10);
        let cache_root = root.join("cache");
        let cache = Cache::open(&cache_root, 0, Some(8), Some(16)).unwrap();
        for i in 0..8u8 {
            let data = vec![i; 8];
            let digest = format!("{:X}", md5::compute(&data));
            cache.put(&digest, &data).unwrap();
        }
        let expected = cache.stats().snapshot();
        assert!(expected.files_evicted > 0);

        let stats = cache.stats();
        monitor.write_snapshot(&stats);
        let bytes = fs::read(root.join("monitor.json")).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["cache_files_evicted"].as_u64(), Some(expected.files_evicted));
        assert_eq!(value["cache_bytes_evicted"].as_u64(), Some(expected.bytes_evicted));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn connection_queries_expose_the_documented_detail_levels() {
        let state = MonitorFile {
            pid: 4242,
            connections: vec![ConnectionRecord {
                id: 7,
                addr: "10.2.0.15".to_string(),
                started: 1_700_000_000,
                func: "sync".to_string(),
                sent_to_client: 2_130,
                recvd_from_client: 84,
                sent_to_server: 420,
                recvd_from_server: 2_466,
                faults: 95,
                fault_bytes: 95 * 1024 * 1024,
                cur_file: "//depot/file".to_string(),
                last_update: 1_700_000_005,
                ..ConnectionRecord::default()
            }],
            ..MonitorFile::default()
        };
        let now = 1_700_000_010;

        let detail1 = format_monitor_connections(&state, 1, now);
        let lines: Vec<&str> = detail1.lines().collect();
        assert_eq!(
            lines[0].split_whitespace().collect::<Vec<_>>(),
            vec!["pid/thd", "start_tm", "func"]
        );
        assert_eq!(
            lines[1].split_whitespace().collect::<Vec<_>>(),
            vec!["4242", "00:00:10", "sync"]
        );

        let detail2 = format_monitor_connections(&state, 2, now);
        let lines: Vec<&str> = detail2.lines().collect();
        assert_eq!(
            lines[0].split_whitespace().collect::<Vec<_>>(),
            vec![
                "pid/thd", "client_addr", "start_tm", "func", "snd2clnt", "rcvfrmc", "snd2svr",
                "rcvfrms"
            ]
        );
        assert_eq!(
            lines[1].split_whitespace().collect::<Vec<_>>(),
            vec![
                "4242",
                "10.2.0.15",
                "00:00:10",
                "sync",
                "2130",
                "84",
                "420",
                "2466"
            ]
        );

        let detail3 = format_monitor_connections(&state, 3, now);
        let lines: Vec<&str> = detail3.lines().collect();
        assert_eq!(
            lines[0].split_whitespace().collect::<Vec<_>>(),
            vec![
                "pid/thd", "client_addr", "start_tm", "func", "faults", "faultsmb", "snd2clnt",
                "rcvfrmc", "snd2svr", "rcvfrms", "last_upd", "file"
            ]
        );
        assert_eq!(
            lines[1].split_whitespace().collect::<Vec<_>>(),
            vec![
                "4242",
                "10.2.0.15",
                "00:00:10",
                "sync",
                "95",
                "95",
                "2130",
                "84",
                "420",
                "2466",
                "00:00:05",
                "//depot/file"
            ]
        );

        assert_eq!(
            format_monitor_connections(&MonitorFile::default(), 1, now),
            ""
        );
        assert_eq!(
            format_monitor_connections(&MonitorFile::default(), 3, now),
            ""
        );
    }

    #[test]
    fn monitor_startup_clears_state_from_an_earlier_process() {
        let root = std::env::temp_dir().join(format!(
            "forcecraft-proxy-monitor-clear-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let stale = br#"{"pid":4242,"level":2,"transfers_total":9,"connections":[{"id":1}]}"#;

        fs::write(root.join("monitor.json"), stale).unwrap();
        let mut config = ProxyConfig::default();
        config.monitor_level = 0;
        assert!(prepare_monitor(&config, &root).is_none());
        assert!(
            !root.join("monitor.json").exists(),
            "disabling monitoring removes the old snapshot"
        );

        fs::write(root.join("monitor.json"), stale).unwrap();
        config.monitor_level = 2;
        config.monitor_interval = 5;
        config.stat_interval = 6;
        let monitor = prepare_monitor(&config, &root).expect("monitor enabled");
        assert_eq!(monitor.level, 2);
        assert_eq!(monitor.interval, 5);
        assert_eq!(monitor.stat_interval, 6);
        assert_eq!(monitor.path(), root.join("monitor.json"));
        assert!(
            !root.join("monitor.json").exists(),
            "a serving process clears the previous process's snapshot"
        );
        let state = read_monitor(&root);
        assert_eq!(state.pid, 0);
        assert!(state.connections.is_empty());
        assert!(state.transfers.is_empty());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn completed_transfers_leave_the_active_set() {
        let (root, monitor) = monitor_fixture("active-cleanup", 1, 10);
        monitor.transfer_start(transfer("done", 100));
        {
            let state = monitor.state.lock().unwrap();
            assert_eq!(transfer_totals(&state), (1, 1, 100, 100));
        }

        monitor.transfer_done("done");
        {
            let state = monitor.state.lock().unwrap();
            assert!(state.transfers.is_empty());
            assert_eq!(state.transfers_total, 1);
            assert_eq!(state.bytes_total, 100);
            assert_eq!(transfer_totals(&state), (0, 1, 0, 100));
        }

        monitor.transfer_start(transfer("live", 50));
        {
            let state = monitor.state.lock().unwrap();
            assert_eq!(transfer_totals(&state), (1, 1, 50, 100));
        }

        // Dropping the connection also clears transfers that never closed.
        monitor.unregister(1);
        let state = monitor.state.lock().unwrap();
        assert!(state.transfers.is_empty());
        assert_eq!(transfer_totals(&state), (0, 1, 0, 100));
        drop(state);
        let _ = fs::remove_dir_all(root);
    }
}

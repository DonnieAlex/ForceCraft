//! `forcecraft-broker` — a clean-room Perforce command broker.
//!
//! The broker accepts p4 client connections and forwards each command to a
//! configured target or alternate server after applying a command policy. It
//! supports the reference configuration shape (`target`, `listen`, `altserver`
//! blocks, `command` rules, `pass`/`reject`/`redirect`/`filter` actions) plus
//! the same TLS, logging, and daemonisation surface as the proxy.

use crate::protocol::Message;
use crate::relay::{
    self, accept_tls, connect_endpoint, daemonize, daemonized, ensure_private_dir, split_options,
    Connection, Endpoint, FrameStream, Poll, UpstreamTls,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const BROKER_VERSION: &str = "ForceCraft-P4BROKER/LINUX26X86_64/0.1.0";
const BROKER_VERSION_DATE: &str = "2026/11/23";
const IDLE_POLL: Duration = Duration::from_millis(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redirection {
    Selective,
    Pedantic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Pass,
    Reject,
    Redirect,
    Filter,
}

impl Action {
    fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "pass" => Ok(Action::Pass),
            "reject" => Ok(Action::Reject),
            "redirect" => Ok(Action::Redirect),
            "filter" => Ok(Action::Filter),
            other => Err(format!("unknown broker action '{other}'")),
        }
    }
}

/// One `command: <regex> { ... }` block.
#[derive(Debug, Clone)]
pub struct Rule {
    pub pattern: Regex,
    pub flags: Option<Regex>,
    pub args: Option<Regex>,
    pub user: Option<Regex>,
    pub workspace: Option<Regex>,
    pub prog: Option<Regex>,
    pub version: Option<Regex>,
    pub action: Action,
    pub destination: Option<String>,
    pub execute: Option<String>,
    pub message: Option<String>,
}

impl Rule {
    fn matches(&self, command: &CommandInfo) -> bool {
        if !self.pattern.is_match(&command.name) {
            return false;
        }
        if let Some(regex) = &self.flags {
            if !regex.is_match(&command.flags) {
                return false;
            }
        }
        if let Some(regex) = &self.args {
            if !regex.is_match(&command.args) {
                return false;
            }
        }
        if let Some(regex) = &self.user {
            if !regex.is_match(&command.user) {
                return false;
            }
        }
        if let Some(regex) = &self.workspace {
            if !regex.is_match(&command.workspace) {
                return false;
            }
        }
        if let Some(regex) = &self.prog {
            if !regex.is_match(&command.prog) {
                return false;
            }
        }
        if let Some(regex) = &self.version {
            if !regex.is_match(&command.version) {
                return false;
            }
        }
        true
    }
}

#[derive(Debug, Clone)]
pub struct BrokerConfig {
    pub target: String,
    pub listen: String,
    pub directory: PathBuf,
    pub logfile: Option<String>,
    pub debug_level: String,
    pub admin_name: Option<String>,
    pub admin_phone: Option<String>,
    pub admin_email: Option<String>,
    pub server_id: Option<String>,
    pub compress: bool,
    pub service_user: Option<String>,
    pub ticket_file: Option<String>,
    pub redirection: Redirection,
    pub checkauth: Option<bool>,
    pub altservers: HashMap<String, String>,
    pub rules: Vec<Rule>,
}

impl Default for BrokerConfig {
    fn default() -> Self {
        Self {
            target: String::new(),
            listen: String::new(),
            directory: PathBuf::from("."),
            logfile: None,
            debug_level: String::new(),
            admin_name: None,
            admin_phone: None,
            admin_email: None,
            server_id: None,
            compress: false,
            service_user: None,
            ticket_file: None,
            redirection: Redirection::Selective,
            checkauth: None,
            altservers: HashMap::new(),
            rules: Vec::new(),
        }
    }
}

impl BrokerConfig {
    pub fn parse_file(path: &str) -> Result<Self, String> {
        let text = fs::read_to_string(path).map_err(|e| format!("read config {path}: {e}"))?;
        Self::parse_str(&text, path)
    }

    pub fn parse_str(text: &str, origin: &str) -> Result<Self, String> {
        let mut config = Self::default();
        let mut saw_directory = false;
        let lines = clean_lines(text);
        let mut index = 0usize;
        while index < lines.len() {
            let line = lines[index].1.trim().to_string();
            if line.is_empty() {
                index += 1;
                continue;
            }
            if line.starts_with("command:") || line.starts_with("altserver:") {
                let header = line.clone();
                let (head, inline_body) = match header.split_once('{') {
                    Some((head, rest)) => (head.to_string(), Some(rest.trim().to_string())),
                    None => (header.clone(), None),
                };
                let mut body = Vec::new();
                let header_line = lines[index].0;
                index += 1;
                if let Some(rest) = inline_body {
                    if !rest.is_empty() && rest != "}" {
                        body.push((header_line, rest));
                    }
                } else {
                    while index < lines.len() && lines[index].1.trim().is_empty() {
                        index += 1;
                    }
                    if index >= lines.len() || lines[index].1.trim() != "{" {
                        return Err(format!(
                            "{origin}:{header_line}: expected '{{' after block header"
                        ));
                    }
                    index += 1;
                }
                while index < lines.len() && lines[index].1.trim() != "}" {
                    body.push((lines[index].0, lines[index].1.clone()));
                    index += 1;
                }
                if index >= lines.len() {
                    return Err(format!("{origin}: unterminated block '{}'", head.trim()));
                }
                index += 1; // consume '}'
                if head.trim_start().starts_with("altserver:") {
                    let name = head
                        .trim_start()
                        .strip_prefix("altserver:")
                        .unwrap()
                        .trim()
                        .trim_matches('"')
                        .to_string();
                    if name.is_empty() {
                        return Err(format!("{origin}: empty altserver name"));
                    }
                    if name.eq_ignore_ascii_case("random") {
                        return Err(format!("{origin}: altserver name 'random' is reserved"));
                    }
                    let values = parse_block(&body, origin)?;
                    let target = values
                        .get("target")
                        .cloned()
                        .ok_or_else(|| format!("{origin}: altserver '{name}' is missing target"))?;
                    Endpoint::parse(&target)
                        .map_err(|e| format!("{origin}: altserver '{name}': {e}"))?;
                    if config.altservers.insert(name.clone(), target).is_some() {
                        return Err(format!("{origin}: duplicate altserver '{name}'"));
                    }
                } else {
                    let pattern = head
                        .trim_start()
                        .strip_prefix("command:")
                        .unwrap()
                        .trim()
                        .to_string();
                    if pattern.is_empty() {
                        return Err(format!("{origin}: empty command pattern"));
                    }
                    let values = parse_block(&body, origin)?;
                    let action = values
                        .get("action")
                        .ok_or_else(|| format!("{origin}: command '{pattern}' is missing action"))
                        .and_then(|value| Action::parse(value))?;
                    let rule = Rule {
                        pattern: compile(&pattern, origin, "command")?,
                        flags: optional_regex(&values, "flags", origin)?,
                        args: optional_regex(&values, "args", origin)?,
                        user: optional_regex(&values, "user", origin)?,
                        workspace: optional_regex(&values, "workspace", origin)?,
                        prog: optional_regex(&values, "prog", origin)?,
                        version: optional_regex(&values, "version", origin)?,
                        action,
                        destination: values.get("destination").cloned(),
                        execute: values.get("execute").cloned(),
                        message: values.get("message").cloned(),
                    };
                    match action {
                        Action::Redirect if rule.destination.is_none() => {
                            return Err(format!(
                                "{origin}: redirect rule '{pattern}' is missing destination"
                            ))
                        }
                        Action::Filter if rule.execute.is_none() => {
                            return Err(format!(
                                "{origin}: filter rule '{pattern}' is missing execute"
                            ))
                        }
                        _ => {}
                    }
                    config.rules.push(rule);
                }
                continue;
            }

            let (key, value) = parse_assignment(&line)
                .ok_or_else(|| format!("{origin}:{}: expected 'key = value;'", lines[index].0))?;
            match key.as_str() {
                "target" => config.target = value,
                "listen" => config.listen = value,
                "directory" => {
                    config.directory = PathBuf::from(value);
                    saw_directory = true;
                }
                "logfile" => config.logfile = Some(value),
                "debug-level" => config.debug_level = value,
                "admin-name" => config.admin_name = Some(value),
                "admin-phone" => config.admin_phone = Some(value),
                "admin-email" => config.admin_email = Some(value),
                "server.id" => config.server_id = Some(value),
                "compress" => config.compress = parse_bool(&value)?,
                "service-user" => config.service_user = Some(value),
                "ticket-file" => config.ticket_file = Some(value),
                "redirection" => {
                    config.redirection = match value.to_ascii_lowercase().as_str() {
                        "selective" => Redirection::Selective,
                        "pedantic" => Redirection::Pedantic,
                        _ => {
                            return Err(format!(
                                "{origin}:{}: redirection must be selective or pedantic",
                                lines[index].0
                            ))
                        }
                    }
                }
                "checkauth" => config.checkauth = Some(parse_bool(&value)?),
                other => {
                    return Err(format!(
                        "{origin}:{}: unknown broker setting '{other}'",
                        lines[index].0
                    ))
                }
            }
            index += 1;
        }

        if config.target.trim().is_empty() {
            return Err(format!("{origin}: target is required"));
        }
        if config.listen.trim().is_empty() {
            return Err(format!("{origin}: listen is required"));
        }
        Endpoint::parse(&config.target).map_err(|e| format!("{origin}: target: {e}"))?;
        parse_listen(&config.listen).map_err(|e| format!("{origin}: listen: {e}"))?;
        if let Some(name) = &config.server_id {
            if name.trim().is_empty() {
                return Err(format!("{origin}: server.id must not be empty"));
            }
        }
        if saw_directory {
            // Relative log/ticket/certificate paths are resolved against this.
        }
        Ok(config)
    }
}

fn clean_lines(text: &str) -> Vec<(usize, String)> {
    let mut lines = Vec::new();
    for (number, raw) in text.lines().enumerate() {
        let mut line = String::new();
        let mut quote: Option<char> = None;
        let mut escaped = false;
        for ch in raw.chars() {
            if escaped {
                line.push(ch);
                escaped = false;
                continue;
            }
            if ch == '\\' && quote != Some('\'') {
                line.push(ch);
                escaped = true;
                continue;
            }
            if let Some(q) = quote {
                line.push(ch);
                if ch == q {
                    quote = None;
                }
                continue;
            }
            if ch == '\'' || ch == '"' {
                quote = Some(ch);
                line.push(ch);
                continue;
            }
            if ch == '#' {
                break;
            }
            line.push(ch);
        }
        lines.push((number + 1, line));
    }
    lines
}

fn parse_block(lines: &[(usize, String)], origin: &str) -> Result<HashMap<String, String>, String> {
    let mut values = HashMap::new();
    for (number, line) in lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (key, value) = parse_assignment(line)
            .ok_or_else(|| format!("{origin}:{number}: expected 'key = value;'"))?;
        values.insert(key, value);
    }
    Ok(values)
}

fn parse_assignment(line: &str) -> Option<(String, String)> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut equals = None;
    for (index, ch) in line.char_indices() {
        if escaped {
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
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            continue;
        }
        if ch == '=' {
            equals = Some(index);
            break;
        }
    }
    let equals = equals?;
    let key = line[..equals].trim().to_string();
    if key.is_empty() {
        return None;
    }
    let value = line[equals + 1..]
        .trim()
        .trim_end_matches(';')
        .trim()
        .to_string();
    Some((key, unquote(&value)))
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        value[1..value.len() - 1].to_string()
    } else {
        value.to_string()
    }
}

fn compile(pattern: &str, origin: &str, field: &str) -> Result<Regex, String> {
    Regex::new(pattern).map_err(|e| format!("{origin}: invalid {field} regex '{pattern}': {e}"))
}

fn optional_regex(
    values: &HashMap<String, String>,
    key: &str,
    origin: &str,
) -> Result<Option<Regex>, String> {
    values
        .get(key)
        .map(|value| compile(value, origin, key))
        .transpose()
}

fn parse_bool(value: &str) -> Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "1" | "on" => Ok(true),
        "false" | "no" | "0" | "off" => Ok(false),
        other => Err(format!("invalid boolean '{other}'")),
    }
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

/// Command metadata extracted from one client frame.
#[derive(Debug, Clone, Default)]
pub struct CommandInfo {
    pub name: String,
    pub flags: String,
    pub args: String,
    pub positional: Vec<String>,
    pub user: String,
    pub workspace: String,
    pub prog: String,
    pub version: String,
    pub func: String,
}

impl CommandInfo {
    pub fn from_frame(frame: &Message) -> Option<Self> {
        let func = frame.func()?.to_string();
        if !func.starts_with("user-") {
            return None;
        }
        let name = func.strip_prefix("user-").unwrap_or(&func).to_string();
        let positional: Vec<String> = frame
            .args()
            .iter()
            .map(|arg| String::from_utf8_lossy(arg).into_owned())
            .collect();
        let flags: Vec<&String> = positional
            .iter()
            .filter(|arg| arg.starts_with('-') && arg.as_str() != "-")
            .collect();
        Some(Self {
            name,
            flags: flags
                .iter()
                .map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            args: positional.join(" "),
            positional,
            user: frame.get_str("user").unwrap_or("").to_string(),
            workspace: frame.get_str("client").unwrap_or("").to_string(),
            prog: frame.get_str("prog").unwrap_or("").to_string(),
            version: frame.get_str("version").unwrap_or("").to_string(),
            func,
        })
    }
}

#[derive(Debug, Clone)]
enum Decision {
    Pass,
    Reject(String),
    Redirect(String),
}

/// Parsed broker command line (distinct from the config file).
#[derive(Debug, Clone, Default)]
pub struct BrokerCli {
    pub config_path: Option<String>,
    pub sample: bool,
    pub help: bool,
    pub version: bool,
    pub daemon: bool,
    pub single_threaded: bool,
    pub quiet: bool,
    pub debug: Vec<String>,
    pub generate_cert: bool,
    pub fingerprint: bool,
    pub tls_cert: Option<String>,
    pub tls_key: Option<String>,
    pub tls_ca: Option<String>,
    pub tls_insecure: bool,
}

impl BrokerCli {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut cli = Self::default();
        let mut all = Vec::new();
        if let Some(options) = relay::env_p4("P4BROKEROPTIONS") {
            all.extend(split_options(&options));
        }
        all.extend(args.iter().cloned());
        let mut index = 0usize;
        while index < all.len() {
            let arg = &all[index];
            index += 1;
            match arg.as_str() {
                "-C" | "--sample" => cli.sample = true,
                "-h" | "--help" => cli.help = true,
                "-V" | "--version" => cli.version = true,
                "-d" => cli.daemon = true,
                "-f" => cli.single_threaded = true,
                "-q" => cli.quiet = true,
                "-Gc" => cli.generate_cert = true,
                "-Gf" => cli.fingerprint = true,
                "--ssl-insecure" => cli.tls_insecure = true,
                "-v" => {
                    let value = all
                        .get(index)
                        .ok_or("-v requires a value")?
                        .clone();
                    index += 1;
                    cli.debug.push(value);
                }
                "-c" => {
                    cli.config_path = Some(
                        all.get(index)
                            .ok_or("-c requires a config file")?
                            .clone(),
                    );
                    index += 1;
                }
                arg if arg.starts_with("--ssl-cert=") => {
                    cli.tls_cert = Some(arg["--ssl-cert=".len()..].to_string())
                }
                arg if arg.starts_with("--ssl-key=") => {
                    cli.tls_key = Some(arg["--ssl-key=".len()..].to_string())
                }
                arg if arg.starts_with("--ssl-ca=") => {
                    cli.tls_ca = Some(arg["--ssl-ca=".len()..].to_string())
                }
                other => return Err(format!("unknown p4broker option '{other}' (try -h)")),
            }
        }
        Ok(cli)
    }
}

struct BrokerState {
    config: BrokerConfig,
    target: Endpoint,
    altservers: HashMap<String, Endpoint>,
    upstream_tls: UpstreamTls,
    active: AtomicU64,
    connections: AtomicU64,
    started: Instant,
    log: Mutex<Option<std::fs::File>>,
    debug: bool,
    quiet: bool,
}

impl BrokerState {
    fn log(&self, message: &str) {
        if let Ok(mut slot) = self.log.lock() {
            if let Some(file) = slot.as_mut() {
                let _ = writeln!(file, "{} {message}", unix_timestamp());
                let _ = file.flush();
            }
        }
        if self.debug || !self.quiet {
            crate::safe_eprintln!("forcecraft-broker: {message}");
        }
    }

    fn audit(&self, info: &CommandInfo, decision: &str) {
        self.log(&format!(
            "command={} user={} client={} prog={} decision={}",
            info.name, info.user, info.workspace, info.prog, decision
        ));
    }
}

/// Broker entry point used by the `forcecraft-broker` binary.
pub fn main() -> i32 {
    match run() {
        Ok(()) => 0,
        Err(error) => {
            crate::safe_eprintln!("forcecraft-broker: {error}");
            1
        }
    }
}

pub fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run_with_args(args)
}

pub fn run_with_args(args: Vec<String>) -> Result<(), String> {
    let cli = BrokerCli::parse(&args)?;
    if cli.help {
        print_usage();
        return Ok(());
    }
    if cli.version {
        println!("{BROKER_VERSION}");
        return Ok(());
    }
    if cli.sample {
        print_sample_config();
        return Ok(());
    }

    if cli.generate_cert || cli.fingerprint {
        let directory = match cli.config_path.as_deref() {
            Some(path) => BrokerConfig::parse_file(path)
                .map(|config| resolve_directory(&config.directory))
                .unwrap_or_else(|_| {
                    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
                }),
            None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        };
        ensure_private_dir(&directory).map_err(|e| e.to_string())?;
        let cert = cli
            .tls_cert
            .clone()
            .or_else(|| std::env::var("FORCECRAFT_SSL_CERT").ok())
            .map(|path| resolve_path(&directory, &path))
            .unwrap_or_else(|| directory.join("ssl-cert.pem").to_string_lossy().into_owned());
        let key = cli
            .tls_key
            .clone()
            .or_else(|| std::env::var("FORCECRAFT_SSL_KEY").ok())
            .map(|path| resolve_path(&directory, &path))
            .unwrap_or_else(|| directory.join("ssl-key.pem").to_string_lossy().into_owned());
        if cli.fingerprint {
            relay::print_cert_fingerprint(&cert)?;
        } else {
            generate_certificate(Some(&cert), Some(&key), &directory)?;
        }
        return Ok(());
    }

    let config_path = cli
        .config_path
        .as_deref()
        .ok_or("a broker configuration file is required (-c FILE)")?;
    let mut config = BrokerConfig::parse_file(config_path)?;
    config.directory = resolve_directory(&config.directory);
    let directory = config.directory.clone();
    ensure_private_dir(&directory).map_err(|e| e.to_string())?;

    let listen = parse_listen(&config.listen)?;
    let target = Endpoint::parse(&config.target)?;
    if listen.authority() == target.authority() {
        return Err("target and listen must be different endpoints".to_string());
    }
    let mut altservers = HashMap::new();
    for (name, value) in &config.altservers {
        let endpoint = Endpoint::parse(value)
            .map_err(|e| format!("altserver '{name}': {e}"))?;
        if endpoint.authority() == listen.authority() {
            return Err(format!(
                "altserver '{name}' uses the broker's own listen endpoint"
            ));
        }
        altservers.insert(name.clone(), endpoint);
    }

    let tls_cert = cli
        .tls_cert
        .clone()
        .or_else(|| std::env::var("FORCECRAFT_SSL_CERT").ok())
        .map(|path| resolve_path(&directory, &path));
    let tls_key = cli
        .tls_key
        .clone()
        .or_else(|| std::env::var("FORCECRAFT_SSL_KEY").ok())
        .map(|path| resolve_path(&directory, &path));
    let tls_ca = cli
        .tls_ca
        .clone()
        .or_else(|| std::env::var("FORCECRAFT_SSL_CA").ok())
        .map(|path| resolve_path(&directory, &path));

    if cli.daemon && !daemonized() {
        let child_args: Vec<String> = args.iter().filter(|arg| *arg != "-d").cloned().collect();
        daemonize(&child_args).map_err(|e| e.to_string())?;
        return Ok(());
    }

    let inbound_tls = match (&tls_cert, &tls_key) {
        (Some(cert), Some(key)) => Some(relay::load_server_tls(cert, key)?),
        (None, None) if listen.tls => {
            return Err("ssl: listen endpoint requires --ssl-cert and --ssl-key".to_string())
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err("both --ssl-cert and --ssl-key are required".to_string())
        }
        _ => None,
    };

    let log_path = config
        .logfile
        .as_deref()
        .map(|path| resolve_path(&directory, path));
    let log = match log_path {
        Some(path) => Some(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .map_err(|e| format!("open logfile {path}: {e}"))?,
        ),
        None => None,
    };
    let upstream_tls = UpstreamTls {
        ca: tls_ca,
        insecure: cli.tls_insecure,
    };
    let state = Arc::new(BrokerState {
        config: config.clone(),
        target,
        altservers,
        upstream_tls,
        active: AtomicU64::new(0),
        connections: AtomicU64::new(0),
        started: Instant::now(),
        log: Mutex::new(log),
        debug: !cli.debug.is_empty() || !config.debug_level.is_empty(),
        quiet: cli.quiet,
    });

    if !cli.quiet {
        crate::safe_eprintln!(
            "forcecraft-broker: listening on {} -> {} ({} rule(s))",
            listen.display(),
            state.target.display(),
            state.config.rules.len()
        );
    }
    state.log(&format!(
        "configuration: server.id={} redirection={:?} compress={} checkauth={:?} started={}",
        state.config.server_id.as_deref().unwrap_or(""),
        state.config.redirection,
        state.config.compress,
        state.config.checkauth,
        state.started.elapsed().as_millis()
    ));
    if let Some(user) = &state.config.service_user {
        state.log(&format!("service-user configured: {user}"));
    }

    let listener = TcpListener::bind((listen.host.as_str(), listen.port))
        .map_err(|e| format!("bind {}: {e}", listen.display()))?;
    if cli.single_threaded {
        for stream in listener.incoming() {
            match stream {
                Ok(stream) => {
                    if let Err(error) =
                        accept_and_run(stream, inbound_tls.clone(), &state)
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
        let inbound_tls = inbound_tls.clone();
        std::thread::spawn(move || {
            if let Err(error) = accept_and_run(stream, inbound_tls, &state) {
                state.log(&format!("connection error: {error}"));
            }
        });
    }
    Ok(())
}

fn accept_and_run(
    stream: TcpStream,
    inbound_tls: Option<Arc<rustls::ServerConfig>>,
    state: &Arc<BrokerState>,
) -> Result<(), String> {
    stream.set_nodelay(true).ok();
    let client = match inbound_tls {
        Some(config) => accept_tls(stream, config)?,
        None => Connection::Plain(stream),
    };
    handle_connection(client, state)
}

struct ActiveGuard<'a>(&'a AtomicU64);
impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn handle_connection(client: Connection, state: &Arc<BrokerState>) -> Result<(), String> {
    state.connections.fetch_add(1, Ordering::Relaxed);
    state.active.fetch_add(1, Ordering::Relaxed);
    let _active = ActiveGuard(&state.active);

    client.set_read_timeout(Some(IDLE_POLL)).map_err(|e| e.to_string())?;
    let mut client = FrameStream::new(client);
    let client_socket = client.connection().socket_clone();
    let closer = relay::SocketCloser::new(client_socket.into_iter());

    // First frame is the client protocol handshake. The reference server often
    // does not answer the handshake until the next client frame, so the broker
    // forwards the handshake together with the first command on the first
    // upstream connection.
    let hello = match client.next_blocking().map_err(|e| e.to_string())? {
        Some(frame) if frame.func() == Some("protocol") => frame,
        Some(frame) => {
            return Err(format!(
                "expected protocol handshake, got '{}'",
                frame.func().unwrap_or("(none)")
            ))
        }
        None => return Ok(()),
    };

    let mut master_executed = false;
    let mut handshake_sent = false;
    loop {
        let frame = match client.next_blocking().map_err(|e| e.to_string())? {
            Some(frame) => frame,
            None => break,
        };
        if frame.func() == Some("protocol") || frame.func() == Some("release2") {
            continue;
        }
        let Some(info) = CommandInfo::from_frame(&frame) else {
            // Follow-up frames outside a command are not expected; ignore them
            // safely rather than corrupting a policy decision.
            continue;
        };
        let (decision, rewrite) = decide(state, &info, master_executed)?;
        let mut frame = frame;
        if let Some(args) = rewrite {
            rewrite_frame_args(&mut frame, &args);
        }
        match decision {
            Decision::Pass => {
                run_remote(
                    state,
                    &state.target,
                    &hello,
                    frame,
                    &mut client,
                    &info,
                    !handshake_sent,
                )?;
                handshake_sent = true;
                if info.name != "discover" {
                    master_executed = true;
                }
                state.audit(&info, "pass");
            }
            Decision::Redirect(destination) => {
                let endpoint = state
                    .altservers
                    .get(&destination)
                    .ok_or_else(|| format!("unknown altserver '{destination}'"))?;
                let forward_protocol = !handshake_sent;
                if state.config.redirection == Redirection::Selective && master_executed {
                    run_remote(
                        state,
                        &state.target,
                        &hello,
                        frame,
                        &mut client,
                        &info,
                        forward_protocol,
                    )?;
                    state.audit(&info, "redirect->master (pinned)");
                } else {
                    run_remote(
                        state,
                        endpoint,
                        &hello,
                        frame,
                        &mut client,
                        &info,
                        forward_protocol,
                    )?;
                    state.audit(&info, &format!("redirect->{destination}"));
                }
                handshake_sent = true;
            }
            Decision::Reject(message) => {
                if !handshake_sent {
                    client
                        .write(&synthetic_protocol_reply())
                        .map_err(|e| format!("send handshake reply: {e}"))?;
                    handshake_sent = true;
                }
                reject_command(&mut client, &message)?;
                state.audit(&info, &format!("reject: {message}"));
            }
        }
    }
    closer.close();
    Ok(())
}

fn synthetic_protocol_reply() -> Message {
    let mut reply = Message::new();
    reply
        .put("xfiles", "7")
        .put("server", "3")
        .put("server2", "61")
        .put("serverID", "")
        .put("revver", "10")
        .put("tzoffset", "0")
        .put("extensionsEnabled", "1")
        .put("clientStatsFunc", "client-Stats")
        .put("func", "protocol");
    reply
}

fn decide(
    state: &BrokerState,
    info: &CommandInfo,
    master_executed: bool,
) -> Result<(Decision, Option<Vec<String>>), String> {
    let Some(rule) = state.config.rules.iter().find(|rule| rule.matches(info)) else {
        return Ok((Decision::Pass, None));
    };
    let mut action = rule.action;
    let mut destination = rule.destination.clone();
    let mut message = rule
        .message
        .clone()
        .unwrap_or_else(|| "Request rejected by broker policy.".to_string());
    let mut frame_args: Option<Vec<String>> = None;

    if action == Action::Filter {
        let execute = rule
            .execute
            .as_deref()
            .ok_or_else(|| "filter rule has no execute path".to_string())?;
        let outcome = run_filter(execute, info, &state.target)?;
        action = outcome.action;
        destination = outcome.destination.or(destination);
        message = outcome.message.unwrap_or(message);
        frame_args = outcome.args;
    }

    match action {
        Action::Pass => Ok((Decision::Pass, frame_args)),
        Action::Reject => Ok((Decision::Reject(message), frame_args)),
        Action::Redirect => {
            let destination = destination
                .ok_or_else(|| "redirect rule has no destination".to_string())?;
            if state.config.redirection == Redirection::Selective && master_executed {
                return Ok((Decision::Pass, frame_args));
            }
            if destination.eq_ignore_ascii_case("random") {
                let names: Vec<&String> = state.altservers.keys().collect();
                if names.is_empty() {
                    return Err("redirect destination is 'random' but no altservers exist".to_string());
                }
                let index = (unix_timestamp() as usize) % names.len();
                return Ok((Decision::Redirect(names[index].clone()), frame_args));
            }
            if !state.altservers.contains_key(&destination) {
                return Err(format!("redirect destination '{destination}' is not configured"));
            }
            Ok((Decision::Redirect(destination), frame_args))
        }
        Action::Filter => Err("filter returned another filter action".to_string()),
    }
}

/// Replace the positional arguments of a command frame while preserving its
/// metadata records.
fn rewrite_frame_args(frame: &mut Message, args: &[String]) {
    let mut next = 0usize;
    let mut fields = Vec::with_capacity(frame.fields.len() + args.len());
    for (key, value) in frame.fields.drain(..) {
        if key.is_empty() {
            if let Some(arg) = args.get(next) {
                fields.push((Vec::new(), arg.as_bytes().to_vec()));
            }
            next += 1;
        } else {
            fields.push((key, value));
        }
    }
    if next < args.len() {
        let insert_at = fields
            .iter()
            .position(|(key, _)| !key.is_empty())
            .unwrap_or(fields.len());
        for arg in &args[next..] {
            fields.insert(insert_at, (Vec::new(), arg.as_bytes().to_vec()));
        }
    }
    frame.fields = fields;
}

fn run_remote(
    state: &BrokerState,
    target: &Endpoint,
    hello: &Message,
    command: Message,
    client: &mut FrameStream,
    info: &CommandInfo,
    forward_protocol: bool,
) -> Result<(), String> {
    let _ = info;
    let upstream = connect_endpoint(target, &state.upstream_tls)?;
    let mut upstream = FrameStream::new(upstream);
    upstream
        .set_read_timeout(Some(IDLE_POLL))
        .map_err(|e| e.to_string())?;
    let server_socket = upstream.connection().socket_clone();
    let closer = relay::SocketCloser::new(server_socket.into_iter());
    // The server batches its protocol reply until it sees the next frame, so
    // send the handshake and the command together.
    upstream
        .write(hello)
        .map_err(|e| format!("handshake {}: {e}", target.display()))?;
    upstream
        .write(&command)
        .map_err(|e| format!("send command to {}: {e}", target.display()))?;

    let mut released = false;
    let mut client_released = false;
    let mut protocol_skipped = false;
    loop {
        match upstream.poll().map_err(|e| e.to_string())? {
            Poll::Frame(frame) => {
                if frame.func() == Some("protocol") && !forward_protocol && !protocol_skipped {
                    // The client already received its handshake from the first
                    // upstream connection; do not send a second one.
                    protocol_skipped = true;
                    continue;
                }
                if frame.func() == Some("release") {
                    released = true;
                }
                client
                    .write(&frame)
                    .map_err(|e| format!("upstream -> client: {e}"))?;
                if released && client_released {
                    break;
                }
            }
            Poll::Idle => {}
            Poll::Closed => break,
        }
        match client.poll().map_err(|e| e.to_string())? {
            Poll::Frame(frame) => {
                if frame.func() == Some("release2") {
                    client_released = true;
                }
                let done = released && client_released;
                upstream
                    .write(&frame)
                    .map_err(|e| format!("client -> upstream: {e}"))?;
                if done {
                    break;
                }
            }
            Poll::Idle => {}
            Poll::Closed => break,
        }
    }
    closer.close();
    Ok(())
}

fn reject_command(client: &mut FrameStream, message: &str) -> Result<(), String> {
    let mut msg = Message::new();
    msg.put("code0", "822220069")
        .put("fmt0", "%message%")
        .put("message", message)
        .put("func", "client-Message");
    client
        .write(&msg)
        .map_err(|e| format!("send reject message: {e}"))?;
    let mut release = Message::new();
    release.put("func", "release");
    client
        .write(&release)
        .map_err(|e| format!("send reject release: {e}"))?;

    // Wait for release2/EOF so the next command starts on a clean boundary.
    loop {
        match client.poll().map_err(|e| e.to_string())? {
            Poll::Frame(frame) if frame.func() == Some("release2") => break,
            Poll::Frame(_) => {}
            Poll::Idle => {}
            Poll::Closed => break,
        }
    }
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
struct FilterInput {
    command: String,
    args: Vec<String>,
    flags: String,
    user: String,
    workspace: String,
    prog: String,
    version: String,
    target: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct FilterOutput {
    action: String,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    destination: Option<String>,
    #[serde(default)]
    args: Option<Vec<String>>,
}

struct FilterDecision {
    action: Action,
    message: Option<String>,
    destination: Option<String>,
    args: Option<Vec<String>>,
}

fn run_filter(execute: &str, info: &CommandInfo, target: &Endpoint) -> Result<FilterDecision, String> {
    let input = FilterInput {
        command: info.name.clone(),
        args: info.positional.clone(),
        flags: info.flags.clone(),
        user: info.user.clone(),
        workspace: info.workspace.clone(),
        prog: info.prog.clone(),
        version: info.version.clone(),
        target: target.display(),
    };
    let payload = serde_json::to_vec(&input).map_err(|e| format!("filter input: {e}"))?;
    let mut child = Command::new(execute)
        .env("P4BROKER_COMMAND", &info.name)
        .env("FCCBROKER_COMMAND", &info.name)
        .env("P4BROKER_USER", &info.user)
        .env("FCCBROKER_USER", &info.user)
        .env("P4BROKER_CLIENT", &info.workspace)
        .env("FCCBROKER_CLIENT", &info.workspace)
        .env("P4BROKER_PROG", &info.prog)
        .env("FCCBROKER_PROG", &info.prog)
        .env("P4BROKER_TARGET", target.display())
        .env("FCCBROKER_TARGET", target.display())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("execute filter {execute}: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(&payload)
            .map_err(|e| format!("write filter input: {e}"))?;
        // Dropping stdin closes the pipe so the filter sees EOF.
    }
    // Drain stdout/stderr concurrently so a chatty filter cannot fill a pipe
    // buffer and deadlock while we wait for it to exit.
    let stdout_reader = child.stdout.take().map(|mut out| {
        std::thread::spawn(move || {
            let mut data = Vec::new();
            let _ = out.read_to_end(&mut data);
            data
        })
    });
    let stderr_reader = child.stderr.take().map(|mut err| {
        std::thread::spawn(move || {
            let mut data = Vec::new();
            let _ = err.read_to_end(&mut data);
            data
        })
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait().map_err(|e| format!("wait for filter: {e}"))? {
            Some(_) => break,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                return Err("filter exceeded the 10 second time limit".to_string());
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    let stdout = stdout_reader
        .map(|reader| reader.join().unwrap_or_default())
        .unwrap_or_default();
    let stderr = stderr_reader
        .map(|reader| reader.join().unwrap_or_default())
        .unwrap_or_default();
    let status = child
        .try_wait()
        .map_err(|e| format!("filter status: {e}"))?
        .ok_or("filter did not exit")?;
    if !status.success() {
        let detail = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!("filter exited with {status}")
        } else {
            format!("filter exited with {status}: {detail}")
        });
    }
    let output: FilterOutput = serde_json::from_slice(&stdout)
        .map_err(|e| format!("filter returned invalid JSON: {e}"))?;
    Ok(FilterDecision {
        action: Action::parse(&output.action)?,
        message: output.message,
        destination: output.destination,
        args: output.args,
    })
}

fn resolve_directory(value: &Path) -> PathBuf {
    if value.is_absolute() {
        value.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(value)
    }
}

fn resolve_path(directory: &Path, value: &str) -> String {
    let path = Path::new(value);
    if path.is_absolute() {
        value.to_string()
    } else {
        directory.join(path).to_string_lossy().into_owned()
    }
}

fn generate_certificate(
    cert: Option<&str>,
    key: Option<&str>,
    directory: &Path,
) -> Result<(), String> {
    let cert = cert
        .map(PathBuf::from)
        .unwrap_or_else(|| directory.join("ssl-cert.pem"));
    let key = key
        .map(PathBuf::from)
        .unwrap_or_else(|| directory.join("ssl-key.pem"));
    ensure_private_dir(directory).map_err(|e| e.to_string())?;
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
            "/CN=ForceCraft P4 Broker",
            "-addext",
            "subjectAltName=DNS:localhost,IP:127.0.0.1",
            "-keyout",
            &key.to_string_lossy(),
            "-out",
            &cert.to_string_lossy(),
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
    println!(
        "generated certificate {} and key {}",
        cert.display(),
        key.display()
    );
    println!("fingerprint: {}", relay::pem_fingerprint(&cert.to_string_lossy())?);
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
        "forcecraft-broker {BROKER_VERSION_DATE}\n\n\
Usage: forcecraft-broker [options]\n\n\
\t-C              print a sample configuration file\n\
\t-c <file>       path to configuration file\n\
\t-d              run as a daemon (re-exec detached)\n\
\t-f              run single-threaded\n\
\t-h              print this message\n\
\t-q              suppress startup messages\n\
\t-V              print version\n\
\t-v level        debug modes\n\n\
TLS:\n\
\t--ssl-cert FILE / --ssl-key FILE  serve TLS (and use TLS to the target)\n\
\t--ssl-ca FILE                     CA for ssl: targets/altservers\n\
\t--ssl-insecure                    accept any upstream certificate (test only)\n\
\t-Gc             generate a self-signed cert/key with openssl\n\
\t-Gf             print the configured certificate fingerprint\n"
    );
}

fn print_sample_config() {
    println!(
        "{}",
        r##"# Sample ForceCraft p4broker configuration file.
#
# With no command rules the broker is a transparent pass-through.
# Paths below are relative to the broker directory.

target      = localhost:1666;
listen      = 1667;
directory   = ./p4broker;
logfile     = broker.log;
debug-level = server=1;
admin-name  = "P4 Admins";
admin-phone = 999/911;
admin-email = p4-admins@example.com;
server.id   = brokerSvrID;
compress    = false;
# service-user = "svc-broker";
# ticket-file  = ".p4tickets";
redirection  = selective;
# checkauth  = false;

# Optional replicas. The target and altservers must share authentication
# (for example with P4AUTH) so login tickets remain valid.
#altserver: replica
#{
#    target = localhost:1669;
#}

# Block all access during maintenance.
#command: .*
#{
#    action  = reject;
#    message = "Server down for maintenance. Back soon";
#}

# Allow one user to run `p4 opened -a`; reject it for everyone else.
#command: opened
#{
#    flags  = -a;
#    user   = tony;
#    action = pass;
#}
#command: opened
#{
#    flags   = -a;
#    action  = reject;
#    message = "You don't need to know that";
#}

# Redirect read-only commands to a replica.
#command: users
#{
#    action      = redirect;
#    destination = replica;
#}

# Filter a command through an external program. The program receives JSON on
# stdin: {command,args,flags,user,workspace,prog,version,target}. It writes
# JSON on stdout: {action,message,destination,args}.
#command: changes
#{
#    action  = filter;
#    execute = ./check_changes.rb;
#}
"##
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
target = localhost:1666;
listen = 1667;
directory = /tmp/p4broker;
redirection = selective;

altserver: replica
{
    target = localhost:1669;
}

command: opened
{
    flags = -a;
    user = tony;
    action = pass;
}
command: opened
{
    flags = -a;
    action = reject;
    message = "no";
}
"#;

    #[test]
    fn parses_a_sample_config() {
        let config = BrokerConfig::parse_str(SAMPLE, "test").unwrap();
        assert_eq!(config.target, "localhost:1666");
        assert_eq!(config.listen, "1667");
        assert_eq!(config.rules.len(), 2);
        assert_eq!(config.altservers.get("replica").unwrap(), "localhost:1669");
        assert_eq!(config.rules[0].action, Action::Pass);
        assert_eq!(config.rules[1].action, Action::Reject);
    }

    #[test]
    fn first_matching_rule_wins() {
        let config = BrokerConfig::parse_str(SAMPLE, "test").unwrap();
        let info = CommandInfo {
            name: "opened".to_string(),
            flags: "-a".to_string(),
            args: "-a".to_string(),
            positional: vec!["-a".to_string()],
            user: "tony".to_string(),
            workspace: "ws".to_string(),
            prog: "p4".to_string(),
            version: "2026.1".to_string(),
            func: "user-opened".to_string(),
        };
        let rule = config.rules.iter().find(|rule| rule.matches(&info)).unwrap();
        assert_eq!(rule.action, Action::Pass);
    }

    #[test]
    fn rejects_malformed_config() {
        let error = BrokerConfig::parse_str("target = localhost:1666;\n", "test").unwrap_err();
        assert!(error.contains("listen"));
    }

    #[test]
    fn extracts_command_metadata() {
        let mut frame = Message::new();
        frame
            .put("", "-a")
            .put("", "//depot/...")
            .put("user", "alice")
            .put("client", "ws")
            .put("prog", "p4")
            .put("version", "2026.1")
            .put("func", "user-opened");
        let info = CommandInfo::from_frame(&frame).unwrap();
        assert_eq!(info.name, "opened");
        assert_eq!(info.flags, "-a");
        assert_eq!(info.args, "-a //depot/...");
        assert_eq!(info.user, "alice");
    }

    #[test]
    fn bools_and_redirection() {
        assert!(parse_bool("true").unwrap());
        assert!(!parse_bool("off").unwrap());
        assert!(parse_bool("maybe").is_err());
    }

    #[test]
    fn rewrites_positional_arguments() {
        let mut frame = Message::new();
        frame
            .put("", "old")
            .put("", "second")
            .put("user", "alice")
            .put("func", "user-changes");
        rewrite_frame_args(&mut frame, &["-m1".to_string()]);
        assert_eq!(frame.get_str("user"), Some("alice"));
        assert_eq!(frame.func(), Some("user-changes"));
        let args: Vec<String> = frame
            .args()
            .iter()
            .map(|value| String::from_utf8_lossy(value).into_owned())
            .collect();
        assert_eq!(args, vec!["-m1"]);
    }

    #[test]
    fn parses_sample_output() {
        // The sample printed by `-C` must itself be loadable.
        let sample = r#"
target = localhost:1666;
listen = 1667;
directory = ./p4broker;
logfile = broker.log;
debug-level = server=1;
admin-name = "P4 Admins";
admin-phone = 999/911;
admin-email = p4-admins@example.com;
server.id = brokerSvrID;
compress = false;
redirection = selective;
"#;
        let config = BrokerConfig::parse_str(sample, "sample").unwrap();
        assert_eq!(config.target, "localhost:1666");
        assert_eq!(config.listen, "1667");
        assert_eq!(config.redirection, Redirection::Selective);
    }

    #[test]
    fn block_brace_on_next_line_is_accepted() {
        let config = BrokerConfig::parse_str(SAMPLE, "test").unwrap();
        assert_eq!(config.altservers.len(), 1);
    }
}

//! Optional LDAP simple-bind authentication.
//!
//! This is deliberately small: an operator points the server at one directory,
//! names a service account that may search the tree, and supplies the search
//! base and an equality filter for the user entry. A login performs that search,
//! then opens a second connection and binds as the returned user DN with the
//! password the client sent. A successful bind is the only success signal.
//!
//! The module has no dependency beyond the standard library and the existing
//! `rustls` graph. It supports `ldap://` (loopback or an explicit opt-in) and
//! `ldaps://` with a private CA file. Empty passwords, unknown result codes,
//! malformed responses, timeouts and unreachable directories all fail closed.

use rustls::pki_types::ServerName;
use std::fmt;
use std::io::{BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

const URL_ENV: &str = "FORCECRAFT_LDAP_URL";
const BIND_DN_ENV: &str = "FORCECRAFT_LDAP_BIND_DN";
const BIND_PASSWORD_ENV: &str = "FORCECRAFT_LDAP_BIND_PASSWORD";
const BASE_DN_ENV: &str = "FORCECRAFT_LDAP_BASE_DN";
const USER_FILTER_ENV: &str = "FORCECRAFT_LDAP_USER_FILTER";
const USER_ATTRIBUTE_ENV: &str = "FORCECRAFT_LDAP_USER_ATTRIBUTE";
const GROUP_ATTRIBUTE_ENV: &str = "FORCECRAFT_LDAP_GROUP_ATTRIBUTE";
const TIMEOUT_ENV: &str = "FORCECRAFT_LDAP_TIMEOUT_SECS";
const CA_ENV: &str = "FORCECRAFT_LDAP_CA";
const PLAINTEXT_ENV: &str = "FORCECRAFT_LDAP_ALLOW_PLAINTEXT";
const DEFAULT_TIMEOUT_SECS: u64 = 10;
const MAX_TIMEOUT_SECS: u64 = 60;
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

/// Authentication reasons the server may log. The client only ever sees a
/// generic denial, so a directory result cannot be used to enumerate accounts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LdapError {
    /// The configuration is incomplete or malformed. Authentication is disabled
    /// rather than half-applied.
    Config(String),
    /// The directory could not be reached or the connection timed out.
    Network(String),
    /// The directory answered, but not with a usable LDAP response.
    Protocol(String),
    /// The directory rejected the user bind, the search was ambiguous, or the
    /// supplied password was empty.
    Denied(String),
}

impl fmt::Display for LdapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LdapError::Config(message)
            | LdapError::Network(message)
            | LdapError::Protocol(message)
            | LdapError::Denied(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for LdapError {}

/// A user entry resolved by the service-account search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LdapIdentity {
    pub dn: String,
    /// Group names derived from the configured group attribute. ForceCraft
    /// group names are the first RDN value for DN-shaped values and the plain
    /// value otherwise.
    pub groups: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Scheme {
    Plain,
    Tls,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DirectoryUrl {
    scheme: Scheme,
    host: String,
    port: u16,
}

impl DirectoryUrl {
    fn parse(raw: &str) -> Result<Self, LdapError> {
        let raw = raw.trim();
        let (scheme, rest) = if let Some(rest) = raw.strip_prefix("ldap://") {
            (Scheme::Plain, rest)
        } else if let Some(rest) = raw.strip_prefix("ldaps://") {
            (Scheme::Tls, rest)
        } else {
            return Err(LdapError::Config(format!(
                "{URL_ENV} must start with ldap:// or ldaps://"
            )));
        };
        if rest.is_empty() {
            return Err(LdapError::Config(format!("{URL_ENV} has no host")));
        }
        let authority = match rest.split_once('/') {
            Some((authority, path)) if path.is_empty() => authority,
            Some(_) => {
                return Err(LdapError::Config(format!(
                    "{URL_ENV} must not include a path"
                )))
            }
            None => rest,
        };
        if authority.contains('@') {
            return Err(LdapError::Config(format!(
                "{URL_ENV} must not include user information"
            )));
        }
        let (host, port) = if let Some(after) = authority.strip_prefix('[') {
            let (host, tail) = after.split_once(']').ok_or_else(|| {
                LdapError::Config(format!("{URL_ENV} has an unterminated IPv6 host"))
            })?;
            let port = match tail {
                "" => default_port(&scheme),
                tail if tail.starts_with(':') => parse_port(&tail[1..])?,
                _ => {
                    return Err(LdapError::Config(format!(
                        "{URL_ENV} has invalid text after the IPv6 host"
                    )))
                }
            };
            (host.to_string(), port)
        } else if let Some((host, port)) = authority.rsplit_once(':') {
            if host.is_empty() || port.is_empty() {
                return Err(LdapError::Config(format!("{URL_ENV} has an invalid host")));
            }
            (host.to_string(), parse_port(port)?)
        } else {
            (authority.to_string(), default_port(&scheme))
        };
        if host.is_empty() {
            return Err(LdapError::Config(format!("{URL_ENV} has no host")));
        }
        Ok(Self { scheme, host, port })
    }
}

fn default_port(scheme: &Scheme) -> u16 {
    match scheme {
        Scheme::Plain => 389,
        Scheme::Tls => 636,
    }
}

fn parse_port(raw: &str) -> Result<u16, LdapError> {
    raw.parse::<u16>()
        .map_err(|_| LdapError::Config(format!("{URL_ENV} has an invalid port")))
}

/// Parsed opt-in configuration. `from_env` returns `Ok(None)` when the feature
/// is not configured at all.
#[derive(Debug, Clone)]
pub struct LdapConfig {
    url: DirectoryUrl,
    bind_dn: String,
    bind_password: String,
    base_dn: String,
    user_filter: UserFilter,
    user_attribute: String,
    group_attribute: Option<String>,
    timeout: Duration,
    ca_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct UserFilter {
    attribute: String,
}

impl UserFilter {
    fn parse(raw: &str) -> Result<Self, LdapError> {
        let raw = raw.trim();
        let inner = raw
            .strip_prefix('(')
            .and_then(|value| value.strip_suffix(')'))
            .ok_or_else(|| {
                LdapError::Config(format!(
                    "{USER_FILTER_ENV} must be one equality filter such as (uid={{user}})"
                ))
            })?;
        let (attribute, value) = inner.split_once('=').ok_or_else(|| {
            LdapError::Config(format!(
                "{USER_FILTER_ENV} must be one equality filter such as (uid={{user}})"
            ))
        })?;
        let attribute = attribute.trim();
        let value = value.trim();
        if attribute.is_empty() || !is_attribute_name(attribute) {
            return Err(LdapError::Config(format!(
                "{USER_FILTER_ENV} has an invalid attribute name"
            )));
        }
        if value != "{user}" {
            return Err(LdapError::Config(format!(
                "{USER_FILTER_ENV} must contain exactly one equality value of {{user}}"
            )));
        }
        Ok(Self {
            attribute: attribute.to_string(),
        })
    }

    fn assertion(&self, user: &str) -> String {
        escape_filter_value(user)
    }
}

fn is_attribute_name(raw: &str) -> bool {
    !raw.is_empty()
        && raw.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | ';' | '.' | '_')
        })
}

impl LdapConfig {
    /// Read the opt-in environment variables.
    ///
    /// No LDAP variable at all means the feature is disabled. A partial set is
    /// an error: a deployment that tried to enable a directory must not fall
    /// back to local passwords because one variable is missing.
    pub fn from_env() -> Result<Option<Self>, LdapError> {
        let url = env_value(URL_ENV);
        if url.is_none() && !any_ldap_variable_set() {
            return Ok(None);
        }
        let url = url.ok_or_else(|| {
            LdapError::Config(format!("{URL_ENV} is required when LDAP is configured"))
        })?;
        let bind_dn = required(BIND_DN_ENV)?;
        let bind_password = std::env::var(BIND_PASSWORD_ENV)
            .ok()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                LdapError::Config(format!(
                    "{BIND_PASSWORD_ENV} is required and must not be empty"
                ))
            })?;
        let base_dn = required(BASE_DN_ENV)?;
        let user_filter = UserFilter::parse(&required(USER_FILTER_ENV)?)?;
        let user_attribute = match env_value(USER_ATTRIBUTE_ENV) {
            Some(value) if is_attribute_name(&value) => value,
            Some(_) => {
                return Err(LdapError::Config(format!(
                    "{USER_ATTRIBUTE_ENV} has an invalid attribute name"
                )))
            }
            None => user_filter.attribute.clone(),
        };
        let group_attribute = match env_value(GROUP_ATTRIBUTE_ENV) {
            Some(value) if is_attribute_name(&value) => Some(value),
            Some(_) => {
                return Err(LdapError::Config(format!(
                    "{GROUP_ATTRIBUTE_ENV} has an invalid attribute name"
                )))
            }
            None => None,
        };
        let timeout = match env_value(TIMEOUT_ENV) {
            None => Duration::from_secs(DEFAULT_TIMEOUT_SECS),
            Some(raw) => {
                let seconds = raw.parse::<u64>().map_err(|_| {
                    LdapError::Config(format!("{TIMEOUT_ENV} must be a positive number"))
                })?;
                if seconds == 0 {
                    return Err(LdapError::Config(format!(
                        "{TIMEOUT_ENV} must be a positive number"
                    )));
                }
                Duration::from_secs(seconds.min(MAX_TIMEOUT_SECS))
            }
        };
        let url = DirectoryUrl::parse(&url)?;
        let ca_file = env_value(CA_ENV);
        if url.scheme == Scheme::Tls && ca_file.is_none() {
            return Err(LdapError::Config(format!(
                "{CA_ENV} is required for ldaps:// so the directory certificate is verified"
            )));
        }
        if url.scheme == Scheme::Plain
            && !host_is_loopback(&url.host)
            && !env_flag(PLAINTEXT_ENV)
        {
            return Err(LdapError::Config(format!(
                "{URL_ENV} uses cleartext ldap:// for a non-loopback host; set \
                 {PLAINTEXT_ENV}=1 only when the network path is trusted"
            )));
        }
        Ok(Some(Self {
            url,
            bind_dn,
            bind_password,
            base_dn,
            user_filter,
            user_attribute,
            group_attribute,
            timeout,
            ca_file,
        }))
    }

    /// Authenticate `user` with `password` against the configured directory.
    pub fn authenticate(&self, user: &str, password: &str) -> Result<LdapIdentity, LdapError> {
        if user.trim().is_empty() {
            return Err(LdapError::Denied("empty user name".to_string()));
        }
        // An empty simple bind is an anonymous/unauthenticated bind. Treat it
        // as a denial before any network traffic.
        if password.is_empty() {
            return Err(LdapError::Denied("empty password".to_string()));
        }
        let entry = self.lookup_user(user)?;
        self.bind_user(&entry.dn, password)?;
        Ok(entry)
    }

    fn lookup_user(&self, user: &str) -> Result<LdapIdentity, LdapError> {
        let mut stream = self.connect()?;
        self.bind(&mut *stream, &self.bind_dn, &self.bind_password)?;
        let assertion = self.user_filter.assertion(user);
        let mut attributes = vec![self.user_attribute.clone()];
        if let Some(group) = &self.group_attribute {
            attributes.push(group.clone());
        }
        let result = self.search(
            &mut *stream,
            &self.base_dn,
            &self.user_filter.attribute,
            &assertion,
            &attributes,
        );
        let _ = self.unbind(&mut *stream);
        let entries = result?;
        if entries.len() != 1 {
            return Err(LdapError::Denied(format!(
                "user search matched {} entries",
                entries.len()
            )));
        }
        let entry = entries.into_iter().next().unwrap();
        let values = entry.get(&self.user_attribute).ok_or_else(|| {
            LdapError::Denied(format!(
                "user entry did not return the configured attribute {}",
                self.user_attribute
            ))
        })?;
        let expected = user.trim();
        if !values
            .iter()
            .any(|value| value.trim().eq_ignore_ascii_case(expected))
        {
            return Err(LdapError::Denied(
                "user attribute does not match the requested account".to_string(),
            ));
        }
        let mut groups = Vec::new();
        if let Some(group_attribute) = &self.group_attribute {
            if let Some(values) = entry.get(group_attribute) {
                groups = group_names(values);
            }
        }
        Ok(LdapIdentity {
            dn: entry.dn,
            groups,
        })
    }

    fn bind_user(&self, dn: &str, password: &str) -> Result<(), LdapError> {
        if dn.trim().is_empty() {
            return Err(LdapError::Denied(
                "directory returned an empty user DN".to_string(),
            ));
        }
        let mut stream = self.connect()?;
        let result = self.bind(&mut *stream, dn, password);
        let _ = self.unbind(&mut *stream);
        match result {
            Ok(_) => Ok(()),
            Err(LdapError::Denied(message)) => Err(LdapError::Denied(message)),
            Err(other) => Err(other),
        }
    }

    fn connect(&self) -> Result<Box<dyn LdapStream>, LdapError> {
        let address = format!("{}:{}", self.url.host, self.url.port);
        let mut last_error = None;
        let mut tcp = None;
        for address in address.to_socket_addrs().map_err(|error| {
            LdapError::Network(format!("cannot resolve {}: {error}", self.url.host))
        })? {
            match TcpStream::connect_timeout(&address, self.timeout) {
                Ok(stream) => {
                    tcp = Some(stream);
                    break;
                }
                Err(error) => last_error = Some(error),
            }
        }
        let tcp = tcp.ok_or_else(|| {
            LdapError::Network(format!(
                "cannot connect to {}: {}",
                self.url.host,
                last_error
                    .map(|error| error.to_string())
                    .unwrap_or_else(|| "no address".to_string())
            ))
        })?;
        tcp.set_read_timeout(Some(self.timeout))
            .map_err(|error| LdapError::Network(error.to_string()))?;
        tcp.set_write_timeout(Some(self.timeout))
            .map_err(|error| LdapError::Network(error.to_string()))?;
        match self.url.scheme {
            Scheme::Plain => Ok(Box::new(tcp)),
            Scheme::Tls => {
                let ca = self.ca_file.as_deref().ok_or_else(|| {
                    LdapError::Config(format!("{CA_ENV} is required for ldaps://"))
                })?;
                tls_stream(tcp, &self.url.host, ca)
            }
        }
    }

    fn bind(&self, stream: &mut dyn LdapStream, dn: &str, password: &str) -> Result<i64, LdapError> {
        let id = 1;
        let mut request = Vec::new();
        request.extend(integer(3));
        request.extend(octet(dn.as_bytes()));
        // simple [0] is primitive tag 0x80.
        request.extend(tlv(0x80, password.as_bytes()));
        let message = ldap_message(id, tlv(0x60, &request));
        write_all(stream, &message)?;
        loop {
            let (response_id, tag, content) = read_response(stream)?;
            if response_id != id {
                return Err(LdapError::Protocol(format!(
                    "unexpected LDAP message id {response_id}"
                )));
            }
            if tag != 0x61 {
                return Err(LdapError::Protocol(format!(
                    "expected BindResponse, got tag 0x{tag:02x}"
                )));
            }
            let (code, diagnostic) = parse_ldap_result(&content)?;
            return match code {
                0 => Ok(id),
                49 | 532 | 533 | 701 | 773 => Err(LdapError::Denied(format!(
                    "bind rejected with LDAP result {code}{}",
                    diagnostic_suffix(&diagnostic)
                ))),
                _ => Err(LdapError::Protocol(format!(
                    "bind failed with LDAP result {code}{}",
                    diagnostic_suffix(&diagnostic)
                ))),
            };
        }
    }

    fn search(
        &self,
        stream: &mut dyn LdapStream,
        base: &str,
        attribute: &str,
        assertion: &str,
        attributes: &[String],
    ) -> Result<Vec<Entry>, LdapError> {
        let id = 2;
        let mut request = Vec::new();
        request.extend(octet(base.as_bytes()));
        request.extend(enumerated(2)); // wholeSubtree
        request.extend(enumerated(0)); // never dereference aliases
        request.extend(integer(2)); // size limit: ambiguous matches are an error
        request.extend(integer(self.timeout.as_secs().min(MAX_TIMEOUT_SECS) as i64));
        request.extend(tlv(0x01, &[0x00])); // typesOnly = false
        let mut equality = Vec::new();
        equality.extend(octet(attribute.as_bytes()));
        equality.extend(octet(assertion.as_bytes()));
        request.extend(tlv(0xa3, &tlv(0x30, &equality)));
        let mut requested = Vec::new();
        for name in attributes {
            requested.extend(octet(name.as_bytes()));
        }
        request.extend(tlv(0x30, &requested));
        let message = ldap_message(id, tlv(0x63, &request));
        write_all(stream, &message)?;
        let mut entries = Vec::new();
        loop {
            let (response_id, tag, content) = read_response(stream)?;
            if response_id != id {
                return Err(LdapError::Protocol(format!(
                    "unexpected LDAP message id {response_id}"
                )));
            }
            match tag {
                0x64 => entries.push(parse_entry(&content)?),
                0x65 => {
                    let (code, diagnostic) = parse_ldap_result(&content)?;
                    return if code == 0 {
                        Ok(entries)
                    } else {
                        Err(LdapError::Protocol(format!(
                            "search failed with LDAP result {code}{}",
                            diagnostic_suffix(&diagnostic)
                        )))
                    };
                }
                other => {
                    return Err(LdapError::Protocol(format!(
                        "unexpected search response tag 0x{other:02x}"
                    )))
                }
            }
        }
    }

    fn unbind(&self, stream: &mut dyn LdapStream) -> Result<(), LdapError> {
        let message = ldap_message(3, tlv(0x42, &[]));
        write_all(stream, &message)
    }
}

fn diagnostic_suffix(diagnostic: &str) -> String {
    let diagnostic = diagnostic.trim();
    if diagnostic.is_empty() {
        String::new()
    } else {
        format!(" ({diagnostic})")
    }
}

fn required(name: &str) -> Result<String, LdapError> {
    env_value(name).ok_or_else(|| LdapError::Config(format!("{name} is required")))
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn any_ldap_variable_set() -> bool {
    [
        BIND_DN_ENV,
        BIND_PASSWORD_ENV,
        BASE_DN_ENV,
        USER_FILTER_ENV,
        USER_ATTRIBUTE_ENV,
        GROUP_ATTRIBUTE_ENV,
        TIMEOUT_ENV,
        CA_ENV,
        PLAINTEXT_ENV,
    ]
    .iter()
    .any(|name| std::env::var(name).is_ok())
}

fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

fn host_is_loopback(host: &str) -> bool {
    let host = host.trim_matches(|c| c == '[' || c == ']');
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<std::net::IpAddr>()
        .map(|address| address.is_loopback())
        .unwrap_or(false)
}

/// Escape a user-supplied value for use in an LDAP search assertion (RFC 4515).
fn escape_filter_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for character in raw.chars() {
        match character {
            '\\' => out.push_str("\\5c"),
            '*' => out.push_str("\\2a"),
            '(' => out.push_str("\\28"),
            ')' => out.push_str("\\29"),
            '\0' => out.push_str("\\00"),
            other => out.push(other),
        }
    }
    out
}

/// Turn directory values into ForceCraft group names. A DN uses its first RDN
/// value (`CN=devs,OU=groups,...` becomes `devs`); a plain value is kept.
fn group_names(values: &[String]) -> Vec<String> {
    let mut names = Vec::new();
    for value in values {
        if let Some(name) = group_name(value) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

fn group_name(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let first = first_rdn(value);
    let name = match first.split_once('=') {
        Some((attribute, raw)) if is_attribute_name(attribute.trim()) => {
            unescape_dn_value(raw.trim())
        }
        _ => first.to_string(),
    };
    let name = name.trim().trim_matches('"').trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return None;
    }
    let mut name: String = name.chars().take(256).collect();
    name = name.trim().to_string();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

fn first_rdn(value: &str) -> &str {
    let bytes = value.as_bytes();
    let mut escaped = false;
    for (index, byte) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match byte {
            b'\\' => escaped = true,
            b',' => return &value[..index],
            _ => {}
        }
    }
    value
}

fn unescape_dn_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        match chars.next() {
            Some(next) => out.push(next),
            None => break,
        }
    }
    out
}

trait LdapStream: Read + Write {}
impl<T: Read + Write> LdapStream for T {}

fn write_all(stream: &mut dyn LdapStream, bytes: &[u8]) -> Result<(), LdapError> {
    stream
        .write_all(bytes)
        .and_then(|_| stream.flush())
        .map_err(|error| LdapError::Network(format!("LDAP write failed: {error}")))
}

fn tls_stream(
    tcp: TcpStream,
    host: &str,
    ca_file: &str,
) -> Result<Box<dyn LdapStream>, LdapError> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let file = std::fs::File::open(ca_file).map_err(|error| {
        LdapError::Config(format!("{CA_ENV} {ca_file}: {error}"))
    })?;
    let mut roots = rustls::RootCertStore::empty();
    let mut count = 0usize;
    for cert in rustls_pemfile::certs(&mut BufReader::new(file)) {
        let cert = cert.map_err(|error| {
            LdapError::Config(format!("{CA_ENV} {ca_file}: {error}"))
        })?;
        roots.add(cert).map_err(|error| {
            LdapError::Config(format!("{CA_ENV} {ca_file}: {error}"))
        })?;
        count += 1;
    }
    if count == 0 {
        return Err(LdapError::Config(format!(
            "{CA_ENV} {ca_file} contains no certificates"
        )));
    }
    let config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let server_name = ServerName::try_from(host.to_string())
        .map_err(|_| LdapError::Config(format!("invalid TLS server name {host:?}")))?;
    let connection = rustls::ClientConnection::new(std::sync::Arc::new(config), server_name)
        .map_err(|error| LdapError::Protocol(format!("LDAP TLS setup failed: {error}")))?;
    let mut stream = rustls::StreamOwned::new(connection, tcp);
    stream
        .flush()
        .map_err(|error| LdapError::Network(format!("LDAP TLS handshake failed: {error}")))?;
    Ok(Box::new(stream))
}

// --- Minimal BER / LDAP encoding and decoding --------------------------------

fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(content.len() + 6);
    out.push(tag);
    encode_length(content.len(), &mut out);
    out.extend_from_slice(content);
    out
}

fn encode_length(length: usize, out: &mut Vec<u8>) {
    if length < 128 {
        out.push(length as u8);
        return;
    }
    let bytes = length.to_be_bytes();
    let first = bytes
        .iter()
        .position(|byte| *byte != 0)
        .unwrap_or(bytes.len() - 1);
    let significant = &bytes[first..];
    out.push(0x80 | significant.len() as u8);
    out.extend_from_slice(significant);
}

fn integer(value: i64) -> Vec<u8> {
    let mut content = value.to_be_bytes().to_vec();
    while content.len() > 1 {
        let first = content[0];
        let second = content[1];
        let redundant = (first == 0x00 && second & 0x80 == 0)
            || (first == 0xff && second & 0x80 != 0);
        if !redundant {
            break;
        }
        content.remove(0);
    }
    tlv(0x02, &content)
}

fn enumerated(value: i64) -> Vec<u8> {
    let mut content = value.to_be_bytes().to_vec();
    while content.len() > 1 {
        let first = content[0];
        let second = content[1];
        let redundant = (first == 0x00 && second & 0x80 == 0)
            || (first == 0xff && second & 0x80 != 0);
        if !redundant {
            break;
        }
        content.remove(0);
    }
    tlv(0x0a, &content)
}

fn octet(value: &[u8]) -> Vec<u8> {
    tlv(0x04, value)
}

fn ldap_message(id: i64, operation: Vec<u8>) -> Vec<u8> {
    let mut content = integer(id);
    content.extend(operation);
    tlv(0x30, &content)
}

fn read_response(stream: &mut dyn LdapStream) -> Result<(i64, u8, Vec<u8>), LdapError> {
    let mut tag = [0u8; 1];
    stream
        .read_exact(&mut tag)
        .map_err(|error| LdapError::Network(format!("LDAP read failed: {error}")))?;
    if tag[0] != 0x30 {
        return Err(LdapError::Protocol(format!(
            "expected LDAP message sequence, got tag 0x{:02x}",
            tag[0]
        )));
    }
    let length = read_length(stream)?;
    if length > MAX_RESPONSE_BYTES {
        return Err(LdapError::Protocol(format!(
            "LDAP response of {length} bytes exceeds the size limit"
        )));
    }
    let mut content = vec![0u8; length];
    stream
        .read_exact(&mut content)
        .map_err(|error| LdapError::Network(format!("LDAP read failed: {error}")))?;
    let mut reader = BerReader::new(&content);
    let (id_tag, id_content) = reader.read_tlv()?;
    if id_tag != 0x02 {
        return Err(LdapError::Protocol(format!(
            "expected LDAP message id, got tag 0x{id_tag:02x}"
        )));
    }
    let id = parse_integer(id_content)?;
    let (operation_tag, operation_content) = reader.read_tlv()?;
    Ok((id, operation_tag, operation_content.to_vec()))
}

fn read_length(stream: &mut dyn LdapStream) -> Result<usize, LdapError> {
    let mut first = [0u8; 1];
    stream
        .read_exact(&mut first)
        .map_err(|error| LdapError::Network(format!("LDAP read failed: {error}")))?;
    if first[0] == 0x80 {
        return Err(LdapError::Protocol(
            "indefinite LDAP lengths are not supported".to_string(),
        ));
    }
    if first[0] & 0x80 == 0 {
        return Ok(first[0] as usize);
    }
    let count = (first[0] & 0x7f) as usize;
    if count == 0 || count > 4 {
        return Err(LdapError::Protocol("invalid LDAP length".to_string()));
    }
    let mut bytes = [0u8; 4];
    stream
        .read_exact(&mut bytes[4 - count..])
        .map_err(|error| LdapError::Network(format!("LDAP read failed: {error}")))?;
    Ok(u32::from_be_bytes(bytes) as usize)
}

struct BerReader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> BerReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn read_tlv(&mut self) -> Result<(u8, &'a [u8]), LdapError> {
        if self.position >= self.data.len() {
            return Err(LdapError::Protocol(
                "truncated LDAP response".to_string(),
            ));
        }
        let tag = self.data[self.position];
        self.position += 1;
        let (length, header) = parse_length(&self.data[self.position..])?;
        self.position += header;
        let end = self
            .position
            .checked_add(length)
            .filter(|end| *end <= self.data.len())
            .ok_or_else(|| LdapError::Protocol("truncated LDAP response".to_string()))?;
        let content = &self.data[self.position..end];
        self.position = end;
        Ok((tag, content))
    }
}

fn parse_length(data: &[u8]) -> Result<(usize, usize), LdapError> {
    let first = *data
        .first()
        .ok_or_else(|| LdapError::Protocol("truncated LDAP length".to_string()))?;
    if first == 0x80 {
        return Err(LdapError::Protocol(
            "indefinite LDAP lengths are not supported".to_string(),
        ));
    }
    if first & 0x80 == 0 {
        return Ok((first as usize, 1));
    }
    let count = (first & 0x7f) as usize;
    if count == 0 || count > 4 || data.len() < 1 + count {
        return Err(LdapError::Protocol("invalid LDAP length".to_string()));
    }
    let mut value = 0usize;
    for byte in &data[1..1 + count] {
        value = (value << 8) | *byte as usize;
    }
    Ok((value, 1 + count))
}

fn parse_integer(content: &[u8]) -> Result<i64, LdapError> {
    if content.is_empty() || content.len() > 8 {
        return Err(LdapError::Protocol("invalid LDAP integer".to_string()));
    }
    let mut value: i64 = if content[0] & 0x80 != 0 { -1 } else { 0 };
    for byte in content {
        value = (value << 8) | *byte as i64;
    }
    Ok(value)
}

fn parse_ldap_result(content: &[u8]) -> Result<(i64, String), LdapError> {
    let mut reader = BerReader::new(content);
    let (code_tag, code_content) = reader.read_tlv()?;
    if code_tag != 0x0a && code_tag != 0x02 {
        return Err(LdapError::Protocol(format!(
            "expected LDAP result code, got tag 0x{code_tag:02x}"
        )));
    }
    let code = parse_integer(code_content)?;
    let (matched_tag, _) = reader.read_tlv()?;
    if matched_tag != 0x04 {
        return Err(LdapError::Protocol(
            "expected LDAP matchedDN".to_string(),
        ));
    }
    let (diagnostic_tag, diagnostic) = reader.read_tlv()?;
    if diagnostic_tag != 0x04 {
        return Err(LdapError::Protocol(
            "expected LDAP diagnostic message".to_string(),
        ));
    }
    Ok((
        code,
        String::from_utf8_lossy(diagnostic).into_owned(),
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    dn: String,
    attributes: Vec<(String, Vec<String>)>,
}

impl Entry {
    fn get(&self, name: &str) -> Option<&Vec<String>> {
        self.attributes
            .iter()
            .find(|(attribute, _)| attribute.eq_ignore_ascii_case(name))
            .map(|(_, values)| values)
    }
}

fn parse_entry(content: &[u8]) -> Result<Entry, LdapError> {
    let mut reader = BerReader::new(content);
    let (dn_tag, dn) = reader.read_tlv()?;
    if dn_tag != 0x04 {
        return Err(LdapError::Protocol(
            "expected LDAP entry object name".to_string(),
        ));
    }
    let (attributes_tag, attributes_content) = reader.read_tlv()?;
    if attributes_tag != 0x30 {
        return Err(LdapError::Protocol(
            "expected LDAP entry attributes".to_string(),
        ));
    }
    let mut attributes = Vec::new();
    let mut attributes_reader = BerReader::new(attributes_content);
    while attributes_reader.position < attributes_content.len() {
        let (attribute_tag, attribute_content) = attributes_reader.read_tlv()?;
        if attribute_tag != 0x30 {
            return Err(LdapError::Protocol(
                "expected LDAP partial attribute".to_string(),
            ));
        }
        let mut attribute_reader = BerReader::new(attribute_content);
        let (name_tag, name) = attribute_reader.read_tlv()?;
        if name_tag != 0x04 {
            return Err(LdapError::Protocol(
                "expected LDAP attribute name".to_string(),
            ));
        }
        let (values_tag, values_content) = attribute_reader.read_tlv()?;
        if values_tag != 0x31 {
            return Err(LdapError::Protocol(
                "expected LDAP attribute values".to_string(),
            ));
        }
        let mut values = Vec::new();
        let mut values_reader = BerReader::new(values_content);
        while values_reader.position < values_content.len() {
            let (value_tag, value) = values_reader.read_tlv()?;
            if value_tag != 0x04 {
                return Err(LdapError::Protocol(
                    "expected LDAP attribute value".to_string(),
                ));
            }
            values.push(String::from_utf8_lossy(value).into_owned());
        }
        attributes.push((
            String::from_utf8_lossy(name).into_owned(),
            values,
        ));
    }
    Ok(Entry {
        dn: String::from_utf8_lossy(dn).into_owned(),
        attributes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread;

    const SERVICE_DN: &str = "cn=forcecraft-svc,dc=example,dc=com";
    const SERVICE_PASSWORD: &str = "service-secret";

    #[derive(Clone)]
    struct FakeUser {
        name: String,
        dn: String,
        password: String,
        groups: Vec<String>,
        result_code: i64,
    }

    #[derive(Clone)]
    struct FakeDirectory {
        users: Vec<FakeUser>,
    }

    struct FakeServer {
        url: String,
        connections: Arc<AtomicUsize>,
    }

    fn fake_directory(users: Vec<FakeUser>) -> FakeDirectory {
        FakeDirectory { users }
    }

    fn user(name: &str, password: &str, groups: &[&str]) -> FakeUser {
        FakeUser {
            name: name.to_string(),
            dn: format!("uid={name},ou=people,dc=example,dc=com"),
            password: password.to_string(),
            groups: groups.iter().map(|value| value.to_string()).collect(),
            result_code: 0,
        }
    }

    fn start(directory: FakeDirectory) -> FakeServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&connections);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                counter.fetch_add(1, Ordering::SeqCst);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut service_bound = false;
                loop {
                    let (id, tag, content) = match read_response(&mut stream) {
                        Ok(response) => response,
                        Err(_) => break,
                    };
                    match tag {
                        0x60 => {
                            let (dn, password) = parse_bind(&content);
                            let code = if dn == SERVICE_DN && password == SERVICE_PASSWORD {
                                service_bound = true;
                                0
                            } else if let Some(entry) =
                                directory.users.iter().find(|entry| entry.dn == dn)
                            {
                                if entry.result_code != 0 {
                                    entry.result_code
                                } else if entry.password == password {
                                    0
                                } else {
                                    49
                                }
                            } else {
                                49
                            };
                            let _ = write_response(
                                &mut stream,
                                id,
                                0x61,
                                &ldap_result(code, if code == 0 { "" } else { "denied" }),
                            );
                        }
                        0x63 => {
                            let (base, attribute, assertion) = parse_search(&content);
                            if !service_bound {
                                let _ = write_response(
                                    &mut stream,
                                    id,
                                    0x65,
                                    &ldap_result(50, "service bind required"),
                                );
                                continue;
                            }
                            if base != "dc=example,dc=com" {
                                let _ = write_response(
                                    &mut stream,
                                    id,
                                    0x65,
                                    &ldap_result(32, "no such object"),
                                );
                                continue;
                            }
                            for entry in directory.users.iter().filter(|entry| {
                                attribute.eq_ignore_ascii_case("uid")
                                    && entry.name.eq_ignore_ascii_case(&assertion)
                            }) {
                                let attributes = entry_response(entry);
                                let _ = write_response(&mut stream, id, 0x64, &attributes);
                            }
                            let _ = write_response(&mut stream, id, 0x65, &ldap_result(0, ""));
                        }
                        0x42 => break,
                        _ => break,
                    }
                }
            }
        });
        FakeServer {
            url: format!("ldap://{}", address),
            connections,
        }
    }

    fn parse_bind(content: &[u8]) -> (String, String) {
        let mut reader = BerReader::new(content);
        let _ = reader.read_tlv().unwrap();
        let (_, dn) = reader.read_tlv().unwrap();
        let (_, password) = reader.read_tlv().unwrap();
        (
            String::from_utf8_lossy(dn).into_owned(),
            String::from_utf8_lossy(password).into_owned(),
        )
    }

    fn parse_search(content: &[u8]) -> (String, String, String) {
        let mut reader = BerReader::new(content);
        let (_, base) = reader.read_tlv().unwrap();
        for _ in 0..5 {
            let _ = reader.read_tlv().unwrap();
        }
        let (filter_tag, filter) = reader.read_tlv().unwrap();
        assert_eq!(filter_tag, 0xa3);
        let mut filter_reader = BerReader::new(filter);
        let (_, inner) = filter_reader.read_tlv().unwrap();
        let mut equality = BerReader::new(inner);
        let (_, attribute) = equality.read_tlv().unwrap();
        let (_, assertion) = equality.read_tlv().unwrap();
        (
            String::from_utf8_lossy(base).into_owned(),
            String::from_utf8_lossy(attribute).into_owned(),
            String::from_utf8_lossy(assertion).into_owned(),
        )
    }

    fn ldap_result(code: i64, diagnostic: &str) -> Vec<u8> {
        let mut content = enumerated(code);
        content.extend(octet(b""));
        content.extend(octet(diagnostic.as_bytes()));
        content
    }

    fn entry_response(entry: &FakeUser) -> Vec<u8> {
        let mut attributes = Vec::new();
        attributes.extend(partial_attribute("uid", &[entry.name.clone()]));
        if !entry.groups.is_empty() {
            attributes.extend(partial_attribute("memberOf", &entry.groups));
        }
        let mut content = octet(entry.dn.as_bytes());
        content.extend(tlv(0x30, &attributes));
        content
    }

    fn partial_attribute(name: &str, values: &[String]) -> Vec<u8> {
        let mut encoded = Vec::new();
        for value in values {
            encoded.extend(octet(value.as_bytes()));
        }
        let mut content = octet(name.as_bytes());
        content.extend(tlv(0x31, &encoded));
        tlv(0x30, &content)
    }

    fn write_response(
        stream: &mut TcpStream,
        id: i64,
        tag: u8,
        content: &[u8],
    ) -> std::io::Result<()> {
        let message = ldap_message(id, tlv(tag, content));
        stream.write_all(&message)?;
        stream.flush()
    }

    fn config(url: &str, group_attribute: bool) -> LdapConfig {
        LdapConfig {
            url: DirectoryUrl::parse(url).unwrap(),
            bind_dn: SERVICE_DN.to_string(),
            bind_password: SERVICE_PASSWORD.to_string(),
            base_dn: "dc=example,dc=com".to_string(),
            user_filter: UserFilter::parse("(uid={user})").unwrap(),
            user_attribute: "uid".to_string(),
            group_attribute: group_attribute.then(|| "memberOf".to_string()),
            timeout: Duration::from_secs(2),
            ca_file: None,
        }
    }

    #[test]
    fn successful_bind_returns_the_user_dn_and_group_names() {
        let server = start(fake_directory(vec![user(
            "alice",
            "correct-horse",
            &[
                "CN=developers,OU=groups,DC=example,DC=com",
                "CN=release managers,OU=groups,DC=example,DC=com",
                "plain-group",
            ],
        )]));
        let identity = config(&server.url, true)
            .authenticate("alice", "correct-horse")
            .expect("bind succeeds");
        assert_eq!(
            identity.dn,
            "uid=alice,ou=people,dc=example,dc=com"
        );
        assert_eq!(
            identity.groups,
            vec!["developers", "release managers", "plain-group"]
        );
        assert!(server.connections.load(Ordering::SeqCst) >= 2);
    }

    #[test]
    fn wrong_password_is_denied() {
        let server = start(fake_directory(vec![user("alice", "correct-horse", &[])]));
        let error = config(&server.url, false)
            .authenticate("alice", "wrong")
            .expect_err("wrong password must fail");
        assert!(matches!(error, LdapError::Denied(_)), "{error:?}");
    }

    #[test]
    fn expired_and_disabled_directory_accounts_are_denied() {
        for code in [49, 532, 533, 701, 773] {
            let mut entry = user("alice", "correct-horse", &[]);
            entry.result_code = code;
            let server = start(fake_directory(vec![entry]));
            let error = config(&server.url, false)
                .authenticate("alice", "correct-horse")
                .expect_err("a non-success bind must fail");
            assert!(matches!(error, LdapError::Denied(_)), "code {code}: {error:?}");
        }
    }

    #[test]
    fn empty_password_is_denied_without_contacting_the_directory() {
        // The port is deliberately closed; an empty-password path that tried
        // the network would report a network error instead of a denial.
        let server = start(fake_directory(vec![user("alice", "correct-horse", &[])]));
        let url = server.url.clone();
        drop(server);
        let error = config(&url, false)
            .authenticate("alice", "")
            .expect_err("empty passwords never bind");
        assert!(matches!(error, LdapError::Denied(_)), "{error:?}");
    }

    #[test]
    fn unreachable_directory_fails_closed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let error = config(&format!("ldap://{address}"), false)
            .authenticate("alice", "correct-horse")
            .expect_err("closed port must fail");
        assert!(matches!(error, LdapError::Network(_)), "{error:?}");
    }

    #[test]
    fn ambiguous_search_result_is_denied() {
        let mut first = user("alice", "one", &[]);
        first.dn = "uid=alice,ou=first,dc=example,dc=com".to_string();
        let mut second = user("alice", "two", &[]);
        second.dn = "uid=alice,ou=second,dc=example,dc=com".to_string();
        let server = start(fake_directory(vec![first, second]));
        let error = config(&server.url, false)
            .authenticate("alice", "one")
            .expect_err("two matches must not pick one");
        assert!(matches!(error, LdapError::Denied(_)), "{error:?}");
    }

    #[test]
    fn malformed_response_fails_closed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.write_all(&[0x31, 0x00, 0x00, 0x00]);
            }
        });
        let error = config(&format!("ldap://{address}"), false)
            .authenticate("alice", "correct-horse")
            .expect_err("garbage is not a bind response");
        assert!(
            matches!(error, LdapError::Protocol(_) | LdapError::Network(_)),
            "{error:?}"
        );
    }

    #[test]
    fn malformed_configuration_is_rejected() {
        assert!(matches!(
            DirectoryUrl::parse("http://example.com"),
            Err(LdapError::Config(_))
        ));
        assert!(matches!(
            DirectoryUrl::parse("ldap://example.com:notaport"),
            Err(LdapError::Config(_))
        ));
        assert!(matches!(
            UserFilter::parse("(uid=alice)"),
            Err(LdapError::Config(_))
        ));
        assert!(matches!(
            UserFilter::parse("(|(uid={user})(mail={user}))"),
            Err(LdapError::Config(_))
        ));
        assert_eq!(
            UserFilter::parse("(sAMAccountName={user})")
                .unwrap()
                .attribute,
            "sAMAccountName"
        );
    }

    #[test]
    fn filter_values_are_escaped() {
        assert_eq!(escape_filter_value("a*b(c)\\d"), "a\\2ab\\28c\\29\\5cd");
        assert_eq!(escape_filter_value("ok"), "ok");
    }

    #[test]
    fn group_names_use_the_first_rdn_value() {
        assert_eq!(
            group_name("CN=developers,OU=groups,DC=example,DC=com").as_deref(),
            Some("developers")
        );
        assert_eq!(
            group_name("cn=Release\\, QA,ou=groups").as_deref(),
            Some("Release, QA")
        );
        assert_eq!(group_name(" plain ").as_deref(), Some("plain"));
        assert_eq!(group_name("   "), None);
        assert_eq!(group_name("CN=bad\nname,OU=x"), None);
    }
}

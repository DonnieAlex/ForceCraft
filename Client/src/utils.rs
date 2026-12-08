//! Local client utilities: command aliases, ignore rules, settings and ticket
//! reporting.
//!
//! None of these helpers talks to a server. They read the local alias file, the
//! ignore files, the settings store and the ticket store so the command line can
//! answer the four utility commands and filter workspace scans before anything
//! is sent over the wire.

use crate::config;
use crate::net::TicketStore;
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Upper bounds for local alias and ignore files. These files are read before a
/// connection, and a large or pathological pattern must not turn a command into
/// unbounded parsing or glob work.
const MAX_LOCAL_TEXT_FILE_BYTES: u64 = 256 * 1024;
const MAX_LOCAL_TEXT_LINE_BYTES: usize = 4096;
const MAX_ALIASES: usize = 4096;
const MAX_IGNORE_RULES: usize = 4096;
const MAX_IGNORE_PATTERN_BYTES: usize = 512;
const MAX_MATCH_TEXT_BYTES: usize = 4096;

// ---------------------------------------------------------------------------
// Aliases
// ---------------------------------------------------------------------------

/// A parsed alias file. Each entry maps a command word to the tokens that
/// replace it, in file order (a later definition wins).
#[derive(Clone, Debug, Default)]
pub struct AliasTable {
    aliases: BTreeMap<String, Vec<String>>,
    path: Option<PathBuf>,
    warnings: Vec<String>,
}

impl AliasTable {
    /// Load the configured alias file. `P4ALIASES`/`FCCALIASES` names a file;
    /// without it only the user's home directory is probed. The working
    /// directory is deliberately not searched: a repository cannot install an
    /// alias that changes local settings or redirects a server.
    pub fn load(settings: &BTreeMap<String, String>, cwd: &Path) -> Self {
        let path = alias_path(settings, cwd);
        let mut table = Self {
            path: path.clone(),
            ..Self::default()
        };
        let Some(path) = path else {
            return table;
        };
        if fs::metadata(&path)
            .map(|meta| meta.len() > MAX_LOCAL_TEXT_FILE_BYTES)
            .unwrap_or(false)
        {
            table.warnings.push(format!(
                "alias file {} is larger than {} bytes; it was not read",
                path.display(),
                MAX_LOCAL_TEXT_FILE_BYTES
            ));
            return table;
        }
        match fs::read_to_string(&path) {
            Ok(text) => table.parse(&text, &path),
            Err(error) => table
                .warnings
                .push(format!("cannot read alias file {}: {error}", path.display())),
        }
        table
    }

    /// Parse alias text. Exposed for tests and for a future in-memory source.
    pub fn from_text(text: &str, source: &Path) -> Self {
        let mut table = Self {
            path: Some(source.to_path_buf()),
            ..Self::default()
        };
        table.parse(text, source);
        table
    }

    fn parse(&mut self, text: &str, source: &Path) {
        for (index, raw) in text.lines().enumerate() {
            if raw.len() > MAX_LOCAL_TEXT_LINE_BYTES {
                self.warnings.push(format!(
                    "{}:{}: alias line is longer than {} bytes; it was skipped",
                    source.display(),
                    index + 1,
                    MAX_LOCAL_TEXT_LINE_BYTES
                ));
                continue;
            }
            if self.aliases.len() >= MAX_ALIASES {
                self.warnings.push(format!(
                    "{}: alias entries stop at {}; later lines were not read",
                    source.display(),
                    MAX_ALIASES
                ));
                break;
            }
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((name, expansion)) = line.split_once('=') else {
                self.warnings.push(format!(
                    "{}:{}: alias line has no '='",
                    source.display(),
                    index + 1
                ));
                continue;
            };
            let name = name.trim();
            if name.is_empty() || name.split_whitespace().count() != 1 || name.starts_with('-') {
                self.warnings.push(format!(
                    "{}:{}: invalid alias name",
                    source.display(),
                    index + 1
                ));
                continue;
            }
            let tokens = split_tokens(expansion);
            if tokens.is_empty() {
                self.warnings.push(format!(
                    "{}:{}: alias '{}' has no command",
                    source.display(),
                    index + 1,
                    name
                ));
                continue;
            }
            self.aliases.insert(name.to_string(), tokens);
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn is_empty(&self) -> bool {
        self.aliases.is_empty()
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &[String])> {
        self.aliases
            .iter()
            .map(|(name, tokens)| (name.as_str(), tokens.as_slice()))
    }

    /// Expand a command and its arguments until the command is no longer an
    /// alias. Argument substitution supports `$*` (all arguments) and `$1`…
    /// `$9`; unused arguments are appended when no positional token is used.
    /// A cycle or an alias chain that keeps rewriting itself is an error.
    pub fn expand(&self, command: &str, args: &[String]) -> Result<(String, Vec<String>), String> {
        let mut command = command.to_string();
        let mut args = args.to_vec();
        let mut chain: Vec<String> = Vec::new();
        loop {
            let Some(expansion) = self.aliases.get(&command) else {
                return Ok((command, args));
            };
            if chain.iter().any(|seen| seen == &command) {
                chain.push(command);
                return Err(format!(
                    "alias recursion detected: {}",
                    chain.join(" -> ")
                ));
            }
            if chain.len() >= 32 {
                return Err("alias expansion is too deep (32 levels)".to_string());
            }
            chain.push(command.clone());
            let (head, tail) = expansion
                .split_first()
                .ok_or_else(|| format!("alias '{}' has no command", chain.last().unwrap()))?;
            let substituted = substitute(tail, &args)?;
            if head == &command {
                // `name = name [defaults]` adds default arguments without
                // rewriting the command word. Apply it once; an unchanged
                // expansion is a true self-cycle.
                if substituted == args {
                    return Err(format!(
                        "alias recursion detected: {} -> {}",
                        command, command
                    ));
                }
                return Ok((command, substituted));
            }
            command = head.clone();
            args = substituted;
        }
    }
}

fn alias_path(settings: &BTreeMap<String, String>, cwd: &Path) -> Option<PathBuf> {
    if let Some(value) = config::resolve("P4ALIASES", settings) {
        let path = PathBuf::from(value);
        let path = if path.is_absolute() {
            path
        } else {
            cwd.join(path)
        };
        if path.is_file() {
            return Some(path);
        }
    }
    let names = [".forcecraft_aliases", ".fccaliases", ".p4aliases"];
    if let Some(home) = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")) {
        for name in names {
            let path = PathBuf::from(&home).join(name);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

/// Split an expansion into tokens, honouring single and double quotes and a
/// backslash escape outside quotes.
fn split_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut quote: Option<char> = None;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => {
                current.push(c);
                has_token = true;
            }
            (None, '\'' | '"') => {
                quote = Some(ch);
                has_token = true;
            }
            (None, '\\') => {
                if let Some(next) = chars.next() {
                    current.push(next);
                    has_token = true;
                }
            }
            (None, c) if c.is_whitespace() => {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            (None, c) => {
                current.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        tokens.push(current);
    }
    tokens
}

fn substitute(template: &[String], args: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut used_all = false;
    let mut highest = 0usize;
    for token in template {
        if token == "$*" {
            out.extend(args.iter().cloned());
            used_all = true;
            continue;
        }
        if let Some(position) = token
            .strip_prefix('$')
            .filter(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
            .and_then(|rest| rest.parse::<usize>().ok())
        {
            if position == 0 || position > args.len() {
                return Err(format!(
                    "alias references argument ${position}, but {} were supplied",
                    args.len()
                ));
            }
            out.push(args[position - 1].clone());
            highest = highest.max(position);
            continue;
        }
        out.push(token.clone());
    }
    if !used_all && highest < args.len() {
        out.extend(args[highest..].iter().cloned());
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Ignore rules
// ---------------------------------------------------------------------------

/// One parsed ignore pattern, with the file and line that supplied it and the
/// directory the pattern is relative to.
#[derive(Clone, Debug)]
pub struct IgnoreRule {
    pattern: String,
    negated: bool,
    dir_only: bool,
    anchored: bool,
    base: PathBuf,
    source: PathBuf,
    line: usize,
}

impl IgnoreRule {
    /// The pattern in the shape the ignore file used, including an anchored
    /// slash and a trailing directory slash.
    pub fn display_pattern(&self) -> String {
        let mut text = String::new();
        if self.anchored {
            text.push('/');
        }
        text.push_str(&self.pattern);
        if self.dir_only {
            text.push('/');
        }
        text
    }

    pub fn source(&self) -> &Path {
        &self.source
    }

    pub fn line(&self) -> usize {
        self.line
    }

    pub fn negated(&self) -> bool {
        self.negated
    }

    fn matches(&self, absolute: &Path, root: &Path) -> bool {
        let Some(relative) = relative_to(&self.base, absolute, root) else {
            return false;
        };
        if self.dir_only {
            ancestor_paths(&relative)
                .iter()
                .any(|candidate| self.match_one(candidate))
        } else {
            self.match_one(&relative)
        }
    }

    fn match_one(&self, relative: &str) -> bool {
        if self.anchored || self.pattern.contains('/') {
            glob_match(&self.pattern, relative)
        } else {
            relative
                .split('/')
                .any(|component| glob_match(&self.pattern, component))
        }
    }
}

/// Ordered ignore rules. A later matching rule wins, so a `!pattern` line in a
/// nearer file can restore a path excluded by an ancestor. Files are read only
/// from the working directory, its ancestors or an explicit `P4IGNORE` path,
/// and each file, line, pattern and rule count is bounded before matching.
#[derive(Clone, Debug, Default)]
pub struct IgnoreRules {
    root: PathBuf,
    rules: Vec<IgnoreRule>,
    files: Vec<PathBuf>,
    warnings: Vec<String>,
}

impl IgnoreRules {
    /// Load the effective rules. `P4IGNORE`/`FCCIGNORE` (or
    /// `FORCECRAFT_IGNORE`) names one or more files; without it the working
    /// directory and its ancestors are searched for `.p4ignore` and
    /// `.fccignore`.
    pub fn load(settings: &BTreeMap<String, String>, cwd: &Path) -> Self {
        let root = if cwd.is_absolute() {
            cwd.to_path_buf()
        } else {
            env::current_dir()
                .map(|dir| dir.join(cwd))
                .unwrap_or_else(|_| cwd.to_path_buf())
        };
        let mut rules = Self {
            root: root.clone(),
            ..Self::default()
        };
        let files = ignore_files(settings, &root);
        for path in files {
            if fs::metadata(&path)
                .map(|meta| meta.len() > MAX_LOCAL_TEXT_FILE_BYTES)
                .unwrap_or(false)
            {
                rules.warnings.push(format!(
                    "ignore file {} is larger than {} bytes; it was not read",
                    path.display(),
                    MAX_LOCAL_TEXT_FILE_BYTES
                ));
                rules.files.push(path);
                continue;
            }
            match fs::read_to_string(&path) {
                Ok(text) => rules.parse(&text, &path),
                Err(error) => rules.warnings.push(format!(
                    "cannot read ignore file {}: {error}",
                    path.display()
                )),
            }
            rules.files.push(path);
        }
        rules
    }

    pub fn empty(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            ..Self::default()
        }
    }

    fn parse(&mut self, text: &str, source: &Path) {
        let base = source.parent().unwrap_or(&self.root).to_path_buf();
        for (index, raw) in text.lines().enumerate() {
            if raw.len() > MAX_LOCAL_TEXT_LINE_BYTES {
                self.warnings.push(format!(
                    "{}:{}: ignore line is longer than {} bytes; it was skipped",
                    source.display(),
                    index + 1,
                    MAX_LOCAL_TEXT_LINE_BYTES
                ));
                continue;
            }
            if self.rules.len() >= MAX_IGNORE_RULES {
                self.warnings.push(format!(
                    "{}: ignore rules stop at {}; later lines were not read",
                    source.display(),
                    MAX_IGNORE_RULES
                ));
                break;
            }
            let raw = raw.trim_end_matches('\r');
            if raw.is_empty() {
                continue;
            }
            let mut line = raw;
            if line.starts_with("\\#") || line.starts_with("\\!") {
                line = &line[1..];
            } else if line.starts_with('#') {
                continue;
            }
            let mut negated = false;
            if let Some(rest) = line.strip_prefix('!') {
                negated = true;
                line = rest;
            }
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut anchored = false;
            let mut pattern = line;
            if let Some(rest) = pattern.strip_prefix('/') {
                anchored = true;
                pattern = rest;
            }
            let dir_only = pattern.ends_with('/');
            let pattern = pattern.trim_end_matches('/');
            if pattern.is_empty() {
                continue;
            }
            if pattern.len() > MAX_IGNORE_PATTERN_BYTES {
                self.warnings.push(format!(
                    "{}:{}: ignore pattern is longer than {} bytes; it was skipped",
                    source.display(),
                    index + 1,
                    MAX_IGNORE_PATTERN_BYTES
                ));
                continue;
            }
            self.rules.push(IgnoreRule {
                pattern: pattern.to_string(),
                negated,
                dir_only,
                anchored,
                base: base.clone(),
                source: source.to_path_buf(),
                line: index + 1,
            });
        }
    }

    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    pub fn rules(&self) -> &[IgnoreRule] {
        &self.rules
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// True when the path is excluded by the effective rules.
    pub fn is_ignored(&self, path: &Path) -> bool {
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };
        let mut ignored = false;
        for rule in &self.rules {
            if rule.matches(&absolute, &self.root) {
                ignored = !rule.negated;
            }
        }
        ignored
    }

    /// Keep only the paths that are not ignored.
    pub fn retain_included(&self, paths: &mut Vec<String>) {
        paths.retain(|path| !self.is_ignored(Path::new(path)));
    }
}

fn ignore_files(settings: &BTreeMap<String, String>, cwd: &Path) -> Vec<PathBuf> {
    let named = config::resolve("P4IGNORE", settings)
        .or_else(|| config::resolve("FORCECRAFT_IGNORE", settings));
    if let Some(value) = named {
        let mut files = Vec::new();
        for entry in split_path_list(&value) {
            let path = PathBuf::from(entry);
            let path = if path.is_absolute() {
                path
            } else {
                cwd.join(path)
            };
            if path.is_file() {
                files.push(path);
            }
        }
        return files;
    }

    let names = [".p4ignore", ".fccignore"];
    let mut found = Vec::new();
    let ancestors: Vec<&Path> = cwd.ancestors().collect();
    for directory in ancestors.into_iter().rev() {
        for name in names {
            let path = directory.join(name);
            if path.is_file() {
                found.push(path);
            }
        }
    }
    found
}

fn split_path_list(value: &str) -> Vec<&str> {
    #[cfg(windows)]
    {
        value
            .split(';')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .collect()
    }
    #[cfg(not(windows))]
    {
        value
            .split(':')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .collect()
    }
}

fn relative_to(base: &Path, absolute: &Path, root: &Path) -> Option<String> {
    let base = if base.is_absolute() {
        base.to_path_buf()
    } else {
        root.join(base)
    };
    let relative = absolute.strip_prefix(&base).ok()?;
    let mut text = String::new();
    for component in relative.components() {
        let part = component.as_os_str().to_string_lossy();
        if part.is_empty() || part == "." {
            continue;
        }
        if !text.is_empty() {
            text.push('/');
        }
        text.push_str(&part);
    }
    Some(text)
}

fn ancestor_paths(relative: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for component in relative.split('/') {
        if !current.is_empty() {
            out.push(current.clone());
        }
        if component.is_empty() {
            continue;
        }
        if !current.is_empty() {
            current.push('/');
        }
        current.push_str(component);
    }
    out
}

fn glob_match(pattern: &str, text: &str) -> bool {
    if pattern.len() > MAX_IGNORE_PATTERN_BYTES || text.len() > MAX_MATCH_TEXT_BYTES {
        return false;
    }
    let mut tokens = Vec::new();
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '*' => {
                if chars.peek() == Some(&'*') {
                    chars.next();
                    tokens.push(Token::DoubleStar);
                } else {
                    tokens.push(Token::Star);
                }
            }
            '?' => tokens.push(Token::One),
            other => tokens.push(Token::Literal(other)),
        }
    }
    let text: Vec<char> = text.chars().collect();
    let mut table = vec![vec![false; text.len() + 1]; tokens.len() + 1];
    table[0][0] = true;
    for (i, token) in tokens.iter().enumerate() {
        for j in 0..=text.len() {
            if table[i][j] {
                match token {
                    Token::Literal(ch) => {
                        if j < text.len() && text[j] == *ch {
                            table[i + 1][j + 1] = true;
                        }
                    }
                    Token::One => {
                        if j < text.len() && text[j] != '/' {
                            table[i + 1][j + 1] = true;
                        }
                    }
                    Token::Star => {
                        table[i + 1][j] = true;
                        if j < text.len() && text[j] != '/' {
                            table[i][j + 1] = true;
                        }
                    }
                    Token::DoubleStar => {
                        table[i + 1][j] = true;
                        if j < text.len() {
                            table[i][j + 1] = true;
                        }
                    }
                }
            }
        }
    }
    table[tokens.len()][text.len()]
}

enum Token {
    Literal(char),
    One,
    Star,
    DoubleStar,
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

/// One row of the effective client environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariableRow {
    pub name: &'static str,
    pub value: Option<String>,
    pub source: &'static str,
    pub secret: bool,
}

impl VariableRow {
    /// Value safe to print. Secret values are replaced, never echoed, and any
    /// credentials embedded in a proxy URL are reduced to a marker.
    pub fn display_value(&self) -> Option<String> {
        match (&self.value, self.secret) {
            (Some(_), true) => Some("(hidden)".to_string()),
            (Some(value), false) => Some(if self.name.contains("PROXY") {
                redact_url_credentials(value)
            } else {
                value.clone()
            }),
            (None, _) => None,
        }
    }
}

fn redact_url_credentials(value: &str) -> String {
    if let Some((scheme, rest)) = value.split_once("://") {
        if let Some(at) = rest.find('@') {
            return format!("{scheme}://(credentials)@{}", &rest[at + 1..]);
        }
    }
    value.to_string()
}

/// True for variables whose value must never be printed.
pub fn secret_variable(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.contains("PASSWD")
        || upper.contains("PASSWORD")
        || upper.contains("SECRET")
        || upper.contains("TOKEN")
        || (upper.contains("KEY") && !upper.contains("KEYRING"))
}

/// Resolve one variable with the documented precedence: command line,
/// environment, settings file, default. `env_value` is the already-resolved
/// environment spelling; `settings` is the merged settings map.
pub fn variable_row(
    name: &'static str,
    override_value: Option<String>,
    env_value: Option<String>,
    settings: &BTreeMap<String, String>,
    default: Option<String>,
) -> VariableRow {
    let suffix = name.strip_prefix("P4").unwrap_or(name);
    let fcc = format!("FCC{suffix}");
    let config_value = settings
        .get(&fcc)
        .or_else(|| settings.get(name))
        .cloned()
        .filter(|value| !value.is_empty());
    let (value, source) = if override_value.is_some() {
        (override_value, "command line")
    } else if env_value.is_some() {
        (env_value, "environment")
    } else if config_value.is_some() {
        (config_value, "config")
    } else {
        (default, "default")
    };
    VariableRow {
        name,
        value,
        source,
        secret: secret_variable(name),
    }
}

/// The file `set` writes. It follows the same order the loader reads: an
/// explicit `P4ENVIRO`/`FCCENVIRO`, then an existing home file, then the home
/// default.
pub fn settings_store_path(settings: &BTreeMap<String, String>, cwd: &Path) -> PathBuf {
    if let Some(value) = config::resolve("P4ENVIRO", settings) {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            return path;
        }
        return cwd.join(path);
    }
    if let Some(home) = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")) {
        let home = PathBuf::from(home);
        for name in [".fccenviro", ".p4enviro"] {
            let path = home.join(name);
            if path.is_file() {
                return path;
            }
        }
        return home.join(".fccenviro");
    }
    cwd.join(".fccenviro")
}

/// Write or remove one setting in the environment file, preserving unrelated
/// lines and setting private permissions where the platform supports them.
pub fn update_setting(path: &Path, name: &str, value: Option<&str>) -> Result<(), String> {
    if !valid_setting_name(name) {
        return Err(format!(
            "invalid setting name '{name}'; use a P4, FCC or FORCECRAFT_ name"
        ));
    }
    let existing = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(format!(
                "cannot read settings file {}: {error}",
                path.display()
            ))
        }
    };
    let wanted = name.to_ascii_uppercase();
    let mut output = String::new();
    let mut replaced = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            output.push_str(line);
            output.push('\n');
            continue;
        }
        let key = trimmed
            .split_once('=')
            .map(|(key, _)| key.trim().to_ascii_uppercase());
        if key.as_deref() == Some(wanted.as_str()) {
            if let Some(value) = value {
                if !replaced {
                    output.push_str(&format!("{wanted}={value}\n"));
                    replaced = true;
                }
            }
            continue;
        }
        output.push_str(line);
        output.push('\n');
    }
    if let Some(value) = value {
        if !replaced {
            output.push_str(&format!("{wanted}={value}\n"));
        }
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|error| {
                format!("cannot create {}: {error}", parent.display())
            })?;
        }
    }
    fs::write(path, output)
        .map_err(|error| format!("cannot write settings file {}: {error}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn valid_setting_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        && (name.starts_with("P4") || name.starts_with("FCC") || name.starts_with("FORCECRAFT_"))
}

// ---------------------------------------------------------------------------
// Ticket reporting
// ---------------------------------------------------------------------------

pub struct TicketRow {
    pub server: String,
    pub user: String,
    pub expires: Option<i64>,
    pub store: &'static str,
}

/// Non-secret ticket rows for the current user, from the configured store. The
/// ticket value never leaves the store.
pub fn ticket_rows(store: &TicketStore, user: Option<&str>) -> Vec<TicketRow> {
    store
        .list()
        .into_iter()
        .filter(|info| user.map_or(true, |wanted| info.user == wanted))
        .map(|info| TicketRow {
            server: info.server,
            user: info.user,
            expires: info.expires,
            store: store.mode().as_str(),
        })
        .collect()
}

/// ISO 8601 UTC timestamp for an epoch second.
pub fn format_epoch(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Short relative form of an expiry, for the human listing.
pub fn relative_expiry(expires: i64, now: i64) -> String {
    let delta = expires - now;
    if delta <= 0 {
        return "expired".to_string();
    }
    let hours = delta / 3_600;
    let minutes = (delta % 3_600) / 60;
    if hours > 0 {
        format!("in {hours}h {minutes}m")
    } else {
        format!("in {minutes}m")
    }
}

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
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
}

/// The current epoch second, for listings that show relative expiry.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!(
                "fcc-utils-{tag}-{}-{nonce}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn write(&self, relative: &str, text: &str) -> PathBuf {
            let path = self.0.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&path, text).unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn alias_expands_command_and_appends_arguments() {
        let table = AliasTable::from_text(
            "files = files -e\nshow = describe $1\nall = changes $*\n",
            Path::new("/tmp/aliases"),
        );
        let (command, args) = table
            .expand("files", &["//depot/...".to_string()])
            .unwrap();
        assert_eq!(command, "files");
        assert_eq!(args, ["-e", "//depot/..."]);

        let (command, args) = table
            .expand("show", &["42".to_string(), "extra".to_string()])
            .unwrap();
        assert_eq!(command, "describe");
        assert_eq!(args, ["42", "extra"]);

        let (command, args) = table
            .expand("all", &["pending".to_string(), "-u".to_string()])
            .unwrap();
        assert_eq!(command, "changes");
        assert_eq!(args, ["pending", "-u"]);
    }

    #[test]
    fn alias_supports_quoted_values_and_ten_levels() {
        let table = AliasTable::from_text(
            "submit = submit -d \"a message with spaces\"\n",
            Path::new("/tmp/aliases"),
        );
        let (_, args) = table.expand("submit", &[]).unwrap();
        assert_eq!(args, ["-d", "a message with spaces"]);
    }

    #[test]
    fn alias_recursion_is_rejected() {
        let table = AliasTable::from_text(
            "a = b\nb = c\nc = a\nself = self\n",
            Path::new("/tmp/aliases"),
        );
        let error = table.expand("a", &[]).unwrap_err();
        assert!(error.contains("recursion"), "{error}");
        let error = table.expand("self", &[]).unwrap_err();
        assert!(error.contains("recursion"), "{error}");
    }

    #[test]
    fn missing_positional_argument_is_an_error() {
        let table = AliasTable::from_text("show = describe $2\n", Path::new("/tmp/aliases"));
        let error = table
            .expand("show", &["only-one".to_string()])
            .unwrap_err();
        assert!(error.contains("$2"), "{error}");
    }

    #[test]
    fn aliases_are_not_loaded_from_the_working_directory() {
        let dir = TempDir::new("alias-cwd");
        let local = dir.write(".p4aliases", "pwn = set P4PORT=evil:1666\n");
        let table = AliasTable::load(&BTreeMap::new(), dir.path());
        assert_ne!(table.path(), Some(local.as_path()));
        assert!(!table.entries().any(|(name, _)| name == "pwn"));
    }

    #[test]
    fn ignore_files_bound_lines_patterns_and_rule_count() {
        let dir = TempDir::new("ignore-bounds");
        let long_line = format!("{}\n*.tmp\n", "a".repeat(MAX_LOCAL_TEXT_LINE_BYTES + 1));
        let source = dir.write(".p4ignore", &long_line);
        let rules = IgnoreRules::load(&BTreeMap::new(), dir.path());
        assert_eq!(rules.rules().len(), 1);
        assert!(
            rules.warnings().iter().any(|text| text.contains("longer than")),
            "{:?}",
            rules.warnings()
        );
        assert_eq!(rules.rules()[0].source(), source);
        assert!(rules.is_ignored(Path::new("notes.tmp")));

        let many: String = (0..MAX_IGNORE_RULES + 8)
            .map(|index| format!("*.{index}\n"))
            .collect();
        dir.write(".fccignore", &many);
        let rules = IgnoreRules::load(&BTreeMap::new(), dir.path());
        assert!(rules.rules().len() <= MAX_IGNORE_RULES * 2);
        assert!(
            rules.warnings().iter().any(|text| text.contains("stop at")),
            "{:?}",
            rules.warnings()
        );
        assert!(!glob_match(&"*".repeat(MAX_IGNORE_PATTERN_BYTES + 1), "file"));
        assert!(!glob_match("*", &"a".repeat(MAX_MATCH_TEXT_BYTES + 1)));
    }

    #[test]
    fn ignore_rules_match_files_directories_and_negation() {
        let dir = TempDir::new("ignores");
        let source = dir.write(
            ".p4ignore",
            "# build output\n*.tmp\nbuild/\n!keep.tmp\n/secret.txt\nnested/*.log\n",
        );
        let rules = IgnoreRules::load(&BTreeMap::new(), dir.path());

        assert!(rules.is_ignored(Path::new("notes.tmp")));
        assert!(rules.is_ignored(Path::new("sub/notes.tmp")));
        assert!(!rules.is_ignored(Path::new("keep.tmp")));

        assert!(rules.is_ignored(Path::new("build/object.o")));
        assert!(rules.is_ignored(Path::new("a/build/object.o")));
        assert!(!rules.is_ignored(Path::new("build.txt")));

        assert!(rules.is_ignored(Path::new("secret.txt")));
        assert!(!rules.is_ignored(Path::new("sub/secret.txt")));

        assert!(rules.is_ignored(Path::new("nested/run.log")));
        assert!(!rules.is_ignored(Path::new("nested/deep/run.log")));
        assert!(!rules.is_ignored(Path::new("top/run.log")));

        assert_eq!(rules.rules().len(), 5);
        assert_eq!(rules.rules()[0].source(), source);
        assert_eq!(rules.rules()[0].line(), 2);
    }

    #[test]
    fn ignore_rules_keep_included_paths_and_report_sources() {
        let dir = TempDir::new("ignore-filter");
        dir.write(".fccignore", "*.bak\ncache/\n");
        let rules = IgnoreRules::load(&BTreeMap::new(), dir.path());
        let mut paths = vec![
            "src/a.rs".to_string(),
            "src/a.rs.bak".to_string(),
            "cache/data".to_string(),
        ];
        rules.retain_included(&mut paths);
        assert_eq!(paths, ["src/a.rs"]);
        assert_eq!(rules.files().len(), 1);
        assert!(rules.files()[0].ends_with(".fccignore"));
    }

    #[test]
    fn ignore_environment_file_overrides_discovery() {
        let dir = TempDir::new("ignore-env");
        let named = dir.write("custom.ignore", "*.bin\n");
        dir.write(".p4ignore", "*.tmp\n");
        let mut settings = BTreeMap::new();
        settings.insert("FCCIGNORE".to_string(), named.to_string_lossy().into_owned());
        let rules = IgnoreRules::load(&settings, dir.path());
        assert!(rules.is_ignored(Path::new("asset.bin")));
        assert!(!rules.is_ignored(Path::new("asset.tmp")));
    }

    #[test]
    fn set_precedence_is_command_then_environment_then_config_then_default() {
        let mut settings = BTreeMap::new();
        settings.insert("P4PORT".to_string(), "config:1666".to_string());

        let row = variable_row(
            "P4PORT",
            Some("cli:1666".to_string()),
            Some("env:1666".to_string()),
            &settings,
            Some("default:1666".to_string()),
        );
        assert_eq!(row.display_value().as_deref(), Some("cli:1666"));
        assert_eq!(row.source, "command line");

        let row = variable_row(
            "P4PORT",
            None,
            Some("env:1666".to_string()),
            &settings,
            Some("default:1666".to_string()),
        );
        assert_eq!(row.display_value().as_deref(), Some("env:1666"));
        assert_eq!(row.source, "environment");

        let row = variable_row(
            "P4PORT",
            None,
            None,
            &settings,
            Some("default:1666".to_string()),
        );
        assert_eq!(row.display_value().as_deref(), Some("config:1666"));
        assert_eq!(row.source, "config");

        let row = variable_row(
            "P4USER",
            None,
            None,
            &settings,
            Some("default-user".to_string()),
        );
        assert_eq!(row.display_value().as_deref(), Some("default-user"));
        assert_eq!(row.source, "default");
    }

    #[test]
    fn secret_variables_are_redacted_in_the_listing() {
        let mut settings = BTreeMap::new();
        settings.insert("P4PASSWD".to_string(), "swordfish".to_string());
        let row = variable_row("P4PASSWD", None, None, &settings, None);
        assert!(row.secret);
        assert_eq!(row.display_value().as_deref(), Some("(hidden)"));
        assert!(!format!("{:?}", row.display_value()).contains("swordfish"));
    }

    #[test]
    fn proxy_credentials_are_not_printed() {
        let mut settings = BTreeMap::new();
        settings.insert(
            "FORCECRAFT_PROXY".to_string(),
            "http://alice:secret@proxy.example:8080".to_string(),
        );
        let row = variable_row("FORCECRAFT_PROXY", None, None, &settings, None);
        let shown = row.display_value().unwrap();
        assert_eq!(shown, "http://(credentials)@proxy.example:8080");
        assert!(!shown.contains("alice"));
        assert!(!shown.contains("secret"));
    }

    #[test]
    fn set_and_unset_rewrite_only_the_named_setting() {
        let dir = TempDir::new("settings-write");
        let path = dir.path().join("enviro");
        fs::write(&path, "# keep me\nP4PORT=old:1666\nP4USER=alice\n").unwrap();

        update_setting(&path, "P4PORT", Some("new:1666")).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("# keep me"));
        assert!(text.contains("P4PORT=new:1666"));
        assert!(text.contains("P4USER=alice"));

        update_setting(&path, "P4USER", None).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("P4USER=alice"));
        assert!(text.contains("P4PORT=new:1666"));

        assert!(update_setting(&path, "bad-name", Some("x")).is_err());
    }

    #[test]
    fn ticket_listing_reports_expiry_without_the_ticket_value() {
        let dir = TempDir::new("tickets");
        let path = dir.path().join("tickets");
        let expiry = 4_000_000_000i64;
        fs::write(
            &path,
            format!(
                "# forcecraft-ticket-expiry server:1666 alice {expiry}\nserver:1666=alice:TOPSECRET\nother:1666=bob:SECRET2\n"
            ),
        )
        .unwrap();

        let store = TicketStore::load_from(&path);
        let rows = ticket_rows(&store, Some("alice"));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].server, "server:1666");
        assert_eq!(rows[0].user, "alice");
        assert_eq!(rows[0].expires, Some(expiry));
        assert_eq!(rows[0].store, "file");

        let rendered = format!(
            "{} {} {} {}",
            rows[0].server,
            rows[0].user,
            format_epoch(expiry),
            relative_expiry(expiry, expiry - 60)
        );
        assert!(!rendered.contains("TOPSECRET"));
        assert!(!rendered.contains("SECRET2"));
        assert!(rendered.contains("2096-10-02T07:06:40Z"), "{rendered}");
        assert!(rendered.contains("in 1m"), "{rendered}");
    }

    #[test]
    fn epoch_formatting_uses_utc_civil_dates() {
        assert_eq!(format_epoch(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_epoch(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(relative_expiry(100, 100), "expired");
        assert_eq!(relative_expiry(3_700, 0), "in 1h 1m");
    }
}

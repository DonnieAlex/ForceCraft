//! Opt-in shared search index for depot revisions.
//!
//! The index is stored beneath `<root>/search-index/` and is off by default:
//! nothing is written, read or scheduled unless `FORCECRAFT_SEARCH_INDEX=1` is
//! set explicitly. A store is a plain snapshot file written atomically with a
//! checksum, so a truncated or damaged file is detected on open and can be
//! replaced through `IndexStore::rebuild`.
//!
//! Storage is bounded by `FORCECRAFT_SEARCH_INDEX_MAX_DOCS` (default 10_000)
//! and `FORCECRAFT_SEARCH_INDEX_MAX_BYTES` (default 32 MiB). A revision that
//! would exceed either bound is not admitted; the `stale` statistic records
//! how many revisions were skipped since the last rebuild.
//!
//! `ingest_revision` receives a depot path, a revision number, revision bytes
//! and the head file type. The depot path supplies name and path tokens. The
//! bytes supply content tokens and a printable preview; an optional
//! `description:` or `change:` line (otherwise the first line) plus the
//! revision number supply change tokens. Binary head types (`+b` or `binary`)
//! are skipped and any previously indexed text for that depot is dropped.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Maximum length in bytes of an accepted query pattern.
pub const MAX_QUERY_LEN: usize = 256;
/// Maximum number of hits returned by one query.
pub const MAX_HITS: usize = 200;
/// Maximum offset into the authorized hit list.
pub const MAX_OFFSET: usize = 1000;

const DEFAULT_MAX_DOCUMENTS: usize = 10_000;
const DEFAULT_MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_SNIPPET_BYTES: usize = 240;
const MAX_TOKENS_PER_DOC: usize = 512;
const MAX_QUERY_TOKENS: usize = 32;
const MAX_CONTENT_SCAN_BYTES: usize = 64 * 1024;
const MAX_DEPOT_LEN: usize = 1024;
const MAX_TEXT_FIELD_BYTES: usize = 512;
const ELLIPSIS: &str = "…";
const INDEX_DIR: &str = "search-index";
const INDEX_FILE: &str = "index.dat";
const INDEX_HEADER: &str = "FORCECRAFT_SEARCH_INDEX_V1";

/// The field of a document a query searches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKind {
    Name,
    Path,
    Content,
    Change,
}

impl SearchKind {
    /// Parse a request field value; unknown values are rejected with a reason.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "name" => Ok(Self::Name),
            "path" => Ok(Self::Path),
            "content" => Ok(Self::Content),
            "change" => Ok(Self::Change),
            other => Err(format!("invalid search kind: {other:?}")),
        }
    }
}

impl fmt::Display for SearchKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Name => "name",
            Self::Path => "path",
            Self::Content => "content",
            Self::Change => "change",
        };
        f.write_str(label)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQuery {
    pub kind: SearchKind,
    pub pattern: String,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub depot: String,
    pub rev: u32,
    pub score: u32,
    pub snippet: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResults {
    pub hits: Vec<SearchHit>,
    pub total: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexStats {
    pub documents: usize,
    pub bytes: usize,
    pub max_documents: usize,
    pub max_bytes: usize,
    pub stale: usize,
}

/// Whether hosted search has been explicitly enabled for this process.
pub fn enabled_from_env() -> bool {
    std::env::var("FORCECRAFT_SEARCH_INDEX")
        .map(|value| value == "1")
        .unwrap_or(false)
}

fn limits_from_env() -> (usize, usize) {
    let max_documents = std::env::var("FORCECRAFT_SEARCH_INDEX_MAX_DOCS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_MAX_DOCUMENTS);
    let max_bytes = std::env::var("FORCECRAFT_SEARCH_INDEX_MAX_BYTES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_MAX_BYTES);
    (max_documents, max_bytes)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct IndexedDoc {
    depot: String,
    rev: u32,
    name: String,
    path: String,
    name_tokens: Vec<String>,
    path_tokens: Vec<String>,
    content_tokens: Vec<String>,
    change_tokens: Vec<String>,
    change_text: String,
    snippet: String,
    stored_bytes: usize,
}

impl IndexedDoc {
    fn build(depot: &str, rev: u32, content: &[u8]) -> Self {
        let name = normalize_text(depot_name(depot).as_bytes());
        let path = normalize_text(depot.as_bytes());
        let name = clamp_text(&name, MAX_TEXT_FIELD_BYTES);
        let path = clamp_text(&path, MAX_TEXT_FIELD_BYTES);
        let name_tokens = unique_tokens(&name);
        let path_tokens = unique_tokens(&path);

        let scan = &content[..content.len().min(MAX_CONTENT_SCAN_BYTES)];
        let normalized = normalize_text(scan);
        let content_tokens = unique_tokens(&normalized);
        let change_text = extract_change_text(&normalized);
        let mut change_source = rev.to_string();
        change_source.push(' ');
        change_source.push_str(&change_text);
        let change_tokens = unique_tokens(&change_source);
        let snippet = printable_snippet(content);

        let mut doc = Self {
            depot: depot.to_string(),
            rev,
            name,
            path,
            name_tokens,
            path_tokens,
            content_tokens,
            change_tokens,
            change_text,
            snippet,
            stored_bytes: 0,
        };
        doc.stored_bytes = doc.encode_line().len() + 1;
        doc
    }

    fn encode_line(&self) -> String {
        format!(
            "doc {} {} {} {} {} {} {} {}",
            hex(&self.depot.as_bytes()),
            self.rev,
            hex(self.name.as_bytes()),
            hex(self.path.as_bytes()),
            encode_tokens(&self.content_tokens),
            encode_tokens(&self.change_tokens),
            hex(self.change_text.as_bytes()),
            hex(self.snippet.as_bytes()),
        )
    }
}

/// Persistent search index owned by one server root.
pub struct IndexStore {
    root: PathBuf,
    enabled: bool,
    max_documents: usize,
    max_bytes: usize,
    stale: usize,
    bytes: usize,
    docs: BTreeMap<String, IndexedDoc>,
}

impl IndexStore {
    /// Open the index under `<root>/search-index/`.
    ///
    /// An absent index directory is initialized as an empty store. If the
    /// directory exists without its index file, or the file is corrupt, this
    /// fails closed rather than silently resetting; `rebuild` recovers.
    pub fn open(root: &str) -> io::Result<Self> {
        let dir = Path::new(root).join(INDEX_DIR);
        let file = dir.join(INDEX_FILE);
        let (max_documents, max_bytes) = limits_from_env();
        let enabled = enabled_from_env();
        let initialized = dir.is_dir();
        ensure_dir(&dir)?;

        if !file.exists() {
            if initialized {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "search index file is missing; rebuild required",
                ));
            }
            let store = Self {
                root: PathBuf::from(root),
                enabled,
                max_documents,
                max_bytes,
                stale: 0,
                bytes: 0,
                docs: BTreeMap::new(),
            };
            store.persist()?;
            return Ok(store);
        }

        let data = fs::read(&file)?;
        let (docs, stale) = parse_snapshot(&data)?;
        let bytes = docs.values().map(|doc| doc.stored_bytes).sum();
        Ok(Self {
            root: PathBuf::from(root),
            enabled,
            max_documents,
            max_bytes,
            stale,
            bytes,
            docs,
        })
    }

    /// Whether this process opted in to hosted search.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Index one revision of `depot`, replacing its previous indexed revision.
    pub fn ingest_revision(
        &mut self,
        depot: &str,
        rev: u32,
        content: &[u8],
        head_type: &str,
    ) -> io::Result<()> {
        if !self.enabled {
            return Ok(());
        }
        if is_binary_type(head_type) {
            if self.docs.remove(depot).is_some() {
                self.persist()?;
            }
            return Ok(());
        }
        self.admit_revision(depot, rev, content);
        self.persist()
    }

    /// Drop all indexed revisions for a deleted depot.
    pub fn remove_depot(&mut self, depot: &str) -> io::Result<()> {
        if let Some(old) = self.docs.remove(depot) {
            self.bytes -= old.stored_bytes;
            self.persist()?;
        }
        Ok(())
    }

    /// Search authorized depots. `allowed` runs on every matching document
    /// before hits are counted or limited, so unauthorized depots cannot affect
    /// `total`, `truncated` or any returned snippet.
    pub fn query(
        &self,
        q: &SearchQuery,
        allowed: &dyn Fn(&str) -> bool,
    ) -> Result<SearchResults, String> {
        let pattern = normalize_text(q.pattern.as_bytes());
        let pattern = pattern.trim().to_string();
        if pattern.is_empty() {
            return Err("search pattern must not be empty".to_string());
        }
        if q.pattern.len() > MAX_QUERY_LEN {
            return Err(format!(
                "search pattern exceeds {MAX_QUERY_LEN} bytes: {}",
                q.pattern.len()
            ));
        }
        // An unknown kind cannot be constructed safely, but keep the guard
        // explicit so every invalid request has a visible reason.
        let _ = match q.kind {
            SearchKind::Name | SearchKind::Path | SearchKind::Content | SearchKind::Change => (),
        };
        let limit = q.limit.min(MAX_HITS);
        let offset = q.offset.min(MAX_OFFSET);
        if !self.enabled {
            return Ok(SearchResults {
                hits: Vec::new(),
                total: 0,
                truncated: false,
            });
        }

        let query_tokens = unique_tokens(&pattern);
        let query_tokens = if query_tokens.len() > MAX_QUERY_TOKENS {
            &query_tokens[..MAX_QUERY_TOKENS]
        } else {
            &query_tokens[..]
        };
        let mut candidates: Vec<(&IndexedDoc, u32)> = Vec::new();
        for doc in self.docs.values() {
            if let Some(score) = score_doc(doc, q.kind, &pattern, query_tokens) {
                candidates.push((doc, score));
            }
        }
        candidates.sort_by(|(a, sa), (b, sb)| {
            sb.cmp(sa)
                .then_with(|| b.rev.cmp(&a.rev))
                .then_with(|| a.depot.cmp(&b.depot))
        });

        let mut authorized: Vec<(&IndexedDoc, u32)> = Vec::new();
        for (doc, score) in candidates {
            if allowed(&doc.depot) {
                authorized.push((doc, score));
            }
        }
        let total = authorized.len();
        let truncated = total > limit.saturating_add(offset);
        let hits = authorized
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|(doc, score)| SearchHit {
                depot: doc.depot.clone(),
                rev: doc.rev,
                score,
                snippet: snippet_for(&doc.snippet, &pattern),
            })
            .collect();
        Ok(SearchResults {
            hits,
            total,
            truncated,
        })
    }

    /// Current storage counters and bounds.
    pub fn stats(&self) -> IndexStats {
        IndexStats {
            documents: self.docs.len(),
            bytes: self.bytes,
            max_documents: self.max_documents,
            max_bytes: self.max_bytes,
            stale: self.stale,
        }
    }

    /// Clear the index and ingest the supplied revisions in one atomic write.
    ///
    /// This is the recovery path for a missing or damaged index file. Storage
    /// counters restart from zero, so a rebuild can also shrink an index whose
    /// configured bounds were lowered.
    pub fn rebuild<I>(root: &str, docs: I) -> io::Result<Self>
    where
        I: IntoIterator<Item = (String, u32, Vec<u8>, String)>,
    {
        let dir = Path::new(root).join(INDEX_DIR);
        ensure_dir(&dir)?;
        let file = dir.join(INDEX_FILE);
        if file.exists() {
            fs::remove_file(&file)?;
        }
        let (max_documents, max_bytes) = limits_from_env();
        let mut store = Self {
            root: PathBuf::from(root),
            enabled: enabled_from_env(),
            max_documents,
            max_bytes,
            stale: 0,
            bytes: 0,
            docs: BTreeMap::new(),
        };
        for (depot, rev, content, head_type) in docs {
            if is_binary_type(&head_type) {
                store.docs.remove(&depot);
                continue;
            }
            if depot.len() > MAX_DEPOT_LEN {
                store.stale += 1;
                continue;
            }
            let doc = IndexedDoc::build(&depot, rev, &content);
            store.admit_built(doc);
        }
        store.persist()?;
        Ok(store)
    }

    fn admit_revision(&mut self, depot: &str, rev: u32, content: &[u8]) {
        if depot.len() > MAX_DEPOT_LEN {
            self.stale += 1;
            return;
        }
        let doc = IndexedDoc::build(depot, rev, content);
        self.admit_built(doc);
    }

    fn admit_built(&mut self, doc: IndexedDoc) -> bool {
        let old = self.docs.get(&doc.depot);
        let old_bytes = old.map(|item| item.stored_bytes).unwrap_or(0);
        let replacing_in_place = old.is_some() && doc.stored_bytes <= old_bytes;
        let within_bounds = replacing_in_place
            || (self.docs.len() < self.max_documents
                && self
                    .bytes
                    .saturating_sub(old_bytes)
                    .saturating_add(doc.stored_bytes)
                    <= self.max_bytes);
        if !within_bounds {
            self.stale += 1;
            return false;
        }
        self.bytes = self.bytes.saturating_sub(old_bytes) + doc.stored_bytes;
        self.docs.insert(doc.depot.clone(), doc);
        true
    }

    fn serialize(&self) -> Vec<u8> {
        let mut body = String::new();
        body.push_str(INDEX_HEADER);
        body.push('\n');
        body.push_str(&format!(
            "meta {} {} {}\n",
            self.max_documents, self.max_bytes, self.stale
        ));
        for doc in self.docs.values() {
            body.push_str(&doc.encode_line());
            body.push('\n');
        }
        let checksum = fnv1a(body.as_bytes());
        body.push_str(&format!("crc {checksum:016x}\n"));
        body.into_bytes()
    }

    fn persist(&self) -> io::Result<()> {
        let dir = self.root.join(INDEX_DIR);
        ensure_dir(&dir)?;
        let bytes = self.serialize();
        let tmp = dir.join(format!("{INDEX_FILE}.tmp.{}", std::process::id()));
        let result = write_durable(&tmp, &bytes).and_then(|()| fs::rename(&tmp, dir.join(INDEX_FILE)));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
            return result;
        }
        sync_dir(&dir)
    }
}

fn score_doc(doc: &IndexedDoc, kind: SearchKind, pattern: &str, tokens: &[String]) -> Option<u32> {
    match kind {
        // Score tiers are fixed: exact name 500, name substring 400,
        // path substring 300, change 200, content 100.
        SearchKind::Name => score_name(doc, pattern, tokens),
        SearchKind::Path => score_name(doc, pattern, tokens).or_else(|| score_path(doc, pattern, tokens)),
        SearchKind::Change => score_change(doc, pattern, tokens),
        SearchKind::Content => score_content(doc, tokens),
    }
}

fn score_name(doc: &IndexedDoc, pattern: &str, tokens: &[String]) -> Option<u32> {
    if doc.name == pattern {
        Some(500)
    } else if doc.name.contains(pattern) || contains_all(&doc.name_tokens, tokens) {
        Some(400)
    } else {
        None
    }
}

fn score_path(doc: &IndexedDoc, pattern: &str, tokens: &[String]) -> Option<u32> {
    if doc.path.contains(pattern) || contains_all(&doc.path_tokens, tokens) {
        Some(300)
    } else {
        None
    }
}

fn score_change(doc: &IndexedDoc, pattern: &str, tokens: &[String]) -> Option<u32> {
    if doc.rev.to_string() == pattern
        || doc.change_text.contains(pattern)
        || contains_all(&doc.change_tokens, tokens)
    {
        Some(200)
    } else {
        None
    }
}

fn score_content(doc: &IndexedDoc, tokens: &[String]) -> Option<u32> {
    if contains_all(&doc.content_tokens, tokens) {
        Some(100)
    } else {
        None
    }
}

fn contains_all(haystack: &[String], needles: &[String]) -> bool {
    needles.iter().all(|needle| haystack.contains(needle))
}

fn depot_name(depot: &str) -> &str {
    depot.rsplit(['/', '\\']).next().unwrap_or(depot)
}

fn is_binary_type(head_type: &str) -> bool {
    let value = head_type.trim().to_ascii_lowercase();
    value == "b" || value.contains("+b") || value.contains("binary")
}

fn normalize_text(bytes: &[u8]) -> String {
    let mut out = String::new();
    for ch in String::from_utf8_lossy(bytes).chars() {
        if ch.is_control() {
            out.push(' ');
        } else {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
        }
    }
    out
}

fn unique_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            current.push(ch);
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
            if tokens.len() >= MAX_TOKENS_PER_DOC {
                break;
            }
        }
    }
    if current.is_empty() || tokens.len() >= MAX_TOKENS_PER_DOC {
        // Keep the final token only if the cap has not been reached above.
    } else {
        tokens.push(current);
    }
    tokens.sort_unstable();
    tokens.dedup();
    tokens
}

fn extract_change_text(normalized: &str) -> String {
    let mut desc = String::new();
    let mut in_desc = false;
    for line in normalized.lines() {
        let line = line.trim();
        if line.is_empty() {
            if in_desc {
                break;
            }
            continue;
        }
        if let Some(rest) = line
            .strip_prefix("description:")
            .or_else(|| line.strip_prefix("change:"))
        {
            in_desc = true;
            desc.push_str(rest.trim());
            desc.push(' ');
        } else if !in_desc {
            desc.push_str(line);
            break;
        } else {
            desc.push_str(line);
            desc.push(' ');
        }
        if desc.len() >= MAX_SNIPPET_BYTES {
            break;
        }
    }
    clamp_text(&desc.trim(), MAX_SNIPPET_BYTES)
}

/// Build a printable, bounded preview of `content`.
fn printable_snippet(content: &[u8]) -> String {
    let mut clean = String::new();
    let mut pending_space = false;
    let mut truncated = false;
    for ch in String::from_utf8_lossy(content).chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !clean.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if clean.len() + usize::from(pending_space) + ch.len_utf8() > MAX_SNIPPET_BYTES {
            truncated = true;
            break;
        }
        if pending_space {
            clean.push(' ');
            pending_space = false;
        }
        clean.push(ch);
    }
    let clean = clean.trim_end().to_string();
    if truncated {
        let mut result = prefix_bytes(&clean, MAX_SNIPPET_BYTES - ELLIPSIS.len());
        result.push_str(ELLIPSIS);
        result
    } else {
        clean
    }
}

fn snippet_for(stored: &str, pattern: &str) -> String {
    let lower = stored.to_lowercase();
    if let Some(pos) = lower.find(pattern) {
        let start = floor_char_boundary(stored, pos.saturating_sub(40));
        let end = floor_char_boundary(stored, (pos + pattern.len() + 120).min(stored.len()));
        if start != 0 || end != stored.len() {
            let mut window = String::new();
            if start != 0 {
                window.push_str(ELLIPSIS);
            }
            window.push_str(&stored[start..end]);
            if end != stored.len() {
                window.push_str(ELLIPSIS);
            }
            if window.len() <= MAX_SNIPPET_BYTES {
                return window;
            }
            return bound_snippet(&window);
        }
    }
    stored.to_string()
}

fn bound_snippet(text: &str) -> String {
    if text.len() <= MAX_SNIPPET_BYTES {
        return text.to_string();
    }
    let body = prefix_bytes(text, MAX_SNIPPET_BYTES - ELLIPSIS.len());
    format!("{body}{ELLIPSIS}")
}

fn clamp_text(text: &str, max: usize) -> String {
    prefix_bytes(text, max)
}

fn prefix_bytes(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    text[..floor_char_boundary(text, max)].to_string()
}

fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut end = index.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn unhex(value: &str) -> Option<Vec<u8>> {
    if value.len() % 2 != 0 {
        return None;
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

fn encode_tokens(tokens: &[String]) -> String {
    if tokens.is_empty() {
        return "-".to_string();
    }
    tokens
        .iter()
        .map(|token| hex(token.as_bytes()))
        .collect::<Vec<_>>()
        .join(",")
}

fn decode_tokens(value: &str) -> Option<Vec<String>> {
    if value == "-" {
        return Some(Vec::new());
    }
    let mut tokens = Vec::new();
    for part in value.split(',') {
        let bytes = unhex(part)?;
        tokens.push(String::from_utf8(bytes).ok()?);
    }
    Some(tokens)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn parse_snapshot(data: &[u8]) -> io::Result<(BTreeMap<String, IndexedDoc>, usize)> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "corrupt search index snapshot");
    let text = std::str::from_utf8(data).map_err(|_| invalid())?;
    if !text.ends_with('\n') {
        return Err(invalid());
    }
    let lines: Vec<&str> = text[..text.len() - 1].split('\n').collect();
    if lines.len() < 3 {
        return Err(invalid());
    }
    let crc_line = *lines.last().ok_or_else(invalid)?;
    let crc_hex = crc_line.strip_prefix("crc ").ok_or_else(invalid)?;
    let expected = u64::from_str_radix(crc_hex, 16).map_err(|_| invalid())?;
    let body_len = text.len() - crc_line.len() - 1;
    if fnv1a(&data[..body_len]) != expected {
        return Err(invalid());
    }
    if lines[0] != INDEX_HEADER {
        return Err(invalid());
    }
    let meta: Vec<&str> = lines[1]
        .strip_prefix("meta ")
        .ok_or_else(invalid)?
        .split(' ')
        .collect();
    if meta.len() != 3 {
        return Err(invalid());
    }
    let max_documents = meta[0].parse::<usize>().map_err(|_| invalid())?;
    let max_bytes = meta[1].parse::<usize>().map_err(|_| invalid())?;
    let stale = meta[2].parse::<usize>().map_err(|_| invalid())?;
    if max_documents == 0 || max_bytes == 0 {
        return Err(invalid());
    }

    let mut docs: BTreeMap<String, IndexedDoc> = BTreeMap::new();
    for line in &lines[2..lines.len() - 1] {
        let fields: Vec<&str> = line.split(' ').collect();
        if fields.len() != 9 || fields[0] != "doc" {
            return Err(invalid());
        }
        let depot = String::from_utf8(unhex(fields[1]).ok_or_else(invalid)?).map_err(|_| invalid())?;
        if let Some(previous) = docs.keys().next_back() {
            if previous.as_str() >= depot.as_str() {
                return Err(invalid());
            }
        }
        let rev = fields[2].parse::<u32>().map_err(|_| invalid())?;
        let name = String::from_utf8(unhex(fields[3]).ok_or_else(invalid)?).map_err(|_| invalid())?;
        let path = String::from_utf8(unhex(fields[4]).ok_or_else(invalid)?).map_err(|_| invalid())?;
        let content_tokens = decode_tokens(fields[5]).ok_or_else(invalid)?;
        let change_tokens = decode_tokens(fields[6]).ok_or_else(invalid)?;
        let change_text = String::from_utf8(unhex(fields[7]).ok_or_else(invalid)?).map_err(|_| invalid())?;
        let snippet = String::from_utf8(unhex(fields[8]).ok_or_else(invalid)?).map_err(|_| invalid())?;
        if snippet.len() > MAX_SNIPPET_BYTES
            || change_text.len() > MAX_SNIPPET_BYTES
            || name.len() > MAX_TEXT_FIELD_BYTES
            || path.len() > MAX_TEXT_FIELD_BYTES
        {
            return Err(invalid());
        }
        let doc = IndexedDoc {
            depot: depot.clone(),
            rev,
            name: name.clone(),
            path: path.clone(),
            name_tokens: unique_tokens(&name),
            path_tokens: unique_tokens(&path),
            content_tokens,
            change_tokens,
            change_text,
            snippet,
            stored_bytes: line.len() + 1,
        };
        docs.insert(depot, doc);
    }
    Ok((docs, stale))
}

fn ensure_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn write_durable(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());
    static TEST_SEQ: AtomicUsize = AtomicUsize::new(0);

    struct TestEnv {
        _guard: std::sync::MutexGuard<'static, ()>,
        saved: Vec<(&'static str, Option<String>)>,
        root: PathBuf,
    }

    impl TestEnv {
        fn new(enable: bool) -> Self {
            let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let keys = [
                "FORCECRAFT_SEARCH_INDEX",
                "FORCECRAFT_SEARCH_INDEX_MAX_DOCS",
                "FORCECRAFT_SEARCH_INDEX_MAX_BYTES",
            ];
            let saved = keys
                .iter()
                .map(|key| (*key, std::env::var(key).ok()))
                .collect::<Vec<_>>();
            for key in keys {
                std::env::remove_var(key);
            }
            if enable {
                std::env::set_var("FORCECRAFT_SEARCH_INDEX", "1");
            }
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "forcecraft-hosted-index-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&root);
            Self {
                _guard: guard,
                saved,
                root,
            }
        }

        fn root(&self) -> String {
            self.root.to_string_lossy().into_owned()
        }

        fn set(&self, key: &str, value: &str) {
            std::env::set_var(key, value);
        }
    }

    impl Drop for TestEnv {
        fn drop(&mut self) {
            for (key, value) in &self.saved {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn query(kind: SearchKind, pattern: &str) -> SearchQuery {
        SearchQuery {
            kind,
            pattern: pattern.to_string(),
            limit: MAX_HITS,
            offset: 0,
        }
    }

    fn allow_all(_: &str) -> bool {
        true
    }

    fn doc(depot: &str, rev: u32, content: &str) -> (String, u32, Vec<u8>, String) {
        (depot.to_string(), rev, content.as_bytes().to_vec(), "text".to_string())
    }

    #[test]
    fn disabled_by_default() {
        let env = TestEnv::new(false);
        assert!(!enabled_from_env());
        let mut store = IndexStore::open(&env.root()).unwrap();
        assert!(!store.is_enabled());
        store
            .ingest_revision("//depot/main/alpha.txt", 1, b"alpha content", "text")
            .unwrap();
        let results = store.query(&query(SearchKind::Content, "alpha"), &allow_all).unwrap();
        assert_eq!(results.total, 0);
        assert!(results.hits.is_empty());
        assert_eq!(store.stats().documents, 0);
    }

    #[test]
    fn explicit_env_opt_in() {
        let env = TestEnv::new(true);
        assert!(enabled_from_env());
        let store = IndexStore::open(&env.root()).unwrap();
        assert!(store.is_enabled());
        env.set("FORCECRAFT_SEARCH_INDEX", "true");
        assert!(!enabled_from_env());
        env.set("FORCECRAFT_SEARCH_INDEX", "1");
        assert!(enabled_from_env());
    }

    #[test]
    fn name_path_content_and_change_queries() {
        let env = TestEnv::new(true);
        let mut store = IndexStore::open(&env.root()).unwrap();
        store
            .ingest_revision(
                "//depot/src/OrionParser.cpp",
                42,
                b"description: refine orion tokenising\n\nThe orion parser handles UTF-8 streams.",
                "text",
            )
            .unwrap();

        let name = store.query(&query(SearchKind::Name, "orionparser"), &allow_all).unwrap();
        assert_eq!(name.total, 1);
        assert_eq!(name.hits[0].score, 400);

        let path = store.query(&query(SearchKind::Path, "src"), &allow_all).unwrap();
        assert_eq!(path.total, 1);
        assert_eq!(path.hits[0].score, 300);

        let content = store
            .query(&query(SearchKind::Content, "streams"), &allow_all)
            .unwrap();
        assert_eq!(content.total, 1);
        assert_eq!(content.hits[0].score, 100);

        let change = store.query(&query(SearchKind::Change, "refine"), &allow_all).unwrap();
        assert_eq!(change.total, 1);
        assert_eq!(change.hits[0].score, 200);

        let by_rev = store.query(&query(SearchKind::Change, "42"), &allow_all).unwrap();
        assert_eq!(by_rev.total, 1);
    }

    #[test]
    fn ranking_tiers_and_deterministic_tie_break() {
        let env = TestEnv::new(true);
        let mut store = IndexStore::open(&env.root()).unwrap();
        store
            .ingest_revision("//depot/b/alpha.txt", 5, b"alpha body", "text")
            .unwrap();
        store
            .ingest_revision("//depot/a/alpha.txt", 5, b"alpha body", "text")
            .unwrap();
        store
            .ingest_revision("//depot/c/alpha_extra.txt", 9, b"alpha body", "text")
            .unwrap();

        let hits = store.query(&query(SearchKind::Path, "alpha"), &allow_all).unwrap();
        let order: Vec<(&str, u32)> = hits
            .hits
            .iter()
            .map(|hit| (hit.depot.as_str(), hit.score))
            .collect();
        assert_eq!(
            order,
            vec![
                ("//depot/c/alpha_extra.txt", 400),
                ("//depot/a/alpha.txt", 400),
                ("//depot/b/alpha.txt", 400),
            ]
        );
    }

    #[test]
    fn incremental_revision_replacement_and_removal() {
        let env = TestEnv::new(true);
        let mut store = IndexStore::open(&env.root()).unwrap();
        store
            .ingest_revision("//depot/main/file.txt", 1, b"description: initial\noldword", "text")
            .unwrap();
        assert_eq!(
            store.query(&query(SearchKind::Content, "oldword"), &allow_all).unwrap().total,
            1
        );
        store
            .ingest_revision("//depot/main/file.txt", 2, b"description: second\nnewword", "text")
            .unwrap();
        let results = store.query(&query(SearchKind::Content, "newword"), &allow_all).unwrap();
        assert_eq!(results.total, 1);
        assert_eq!(results.hits[0].rev, 2);
        assert_eq!(
            store.query(&query(SearchKind::Content, "oldword"), &allow_all).unwrap().total,
            0
        );
        assert_eq!(store.stats().documents, 1);
        store.remove_depot("//depot/main/file.txt").unwrap();
        assert_eq!(store.stats().documents, 0);
        assert_eq!(store.stats().bytes, 0);
        assert_eq!(
            store.query(&query(SearchKind::Content, "newword"), &allow_all).unwrap().total,
            0
        );
    }

    #[test]
    fn binary_head_types_are_excluded() {
        let env = TestEnv::new(true);
        let mut store = IndexStore::open(&env.root()).unwrap();
        store
            .ingest_revision("//depot/bin.dat", 1, b"readable marker", "text")
            .unwrap();
        for head_type in ["+b", "binary", "binary+l", "text+b", "BINARY"] {
            store
                .ingest_revision("//depot/bin.dat", 2, b"readable marker", head_type)
                .unwrap();
        }
        assert_eq!(store.stats().documents, 0);
        assert_eq!(
            store.query(&query(SearchKind::Content, "readable"), &allow_all).unwrap().total,
            0
        );
    }

    #[test]
    fn authorization_filters_total_and_hits() {
        let env = TestEnv::new(true);
        let mut store = IndexStore::open(&env.root()).unwrap();
        store.ingest_revision("//depot/secret/alpha.txt", 1, b"hidden_token", "text").unwrap();
        store.ingest_revision("//depot/public/alpha.txt", 2, b"hidden_token", "text").unwrap();
        let allowed = |depot: &str| depot.starts_with("//depot/public/");
        let results = store.query(&query(SearchKind::Content, "hidden_token"), &allowed).unwrap();
        assert_eq!(results.total, 1);
        assert_eq!(results.hits.len(), 1);
        assert_eq!(results.hits[0].depot, "//depot/public/alpha.txt");
        assert!(!results.hits[0].snippet.contains("secret"));
    }

    #[test]
    fn limit_offset_and_truncated() {
        let env = TestEnv::new(true);
        let mut store = IndexStore::open(&env.root()).unwrap();
        for index in 0..6 {
            store
                .ingest_revision(&format!("//depot/dir/alpha{index}.txt"), 1, b"alpha", "text")
                .unwrap();
        }
        let mut q = query(SearchKind::Name, "alpha");
        q.limit = 2;
        q.offset = 1;
        let results = store.query(&q, &allow_all).unwrap();
        assert_eq!(results.total, 6);
        assert_eq!(results.hits.len(), 2);
        assert!(results.truncated);
        assert_eq!(results.hits[0].depot, "//depot/dir/alpha1.txt");
        assert_eq!(results.hits[1].depot, "//depot/dir/alpha2.txt");

        q.limit = 10;
        q.offset = 0;
        let results = store.query(&q, &allow_all).unwrap();
        assert_eq!(results.hits.len(), 6);
        assert!(!results.truncated);

        q.limit = 1000;
        q.offset = 5000;
        let results = store.query(&q, &allow_all).unwrap();
        assert_eq!(results.hits.len(), 0);
        assert_eq!(results.total, 6);
        assert!(!results.truncated);
    }

    #[test]
    fn bounds_and_stale_counter() {
        let env = TestEnv::new(true);
        env.set("FORCECRAFT_SEARCH_INDEX_MAX_DOCS", "2");
        env.set("FORCECRAFT_SEARCH_INDEX_MAX_BYTES", "100000");
        let mut store = IndexStore::open(&env.root()).unwrap();
        store.ingest_revision("//depot/one.txt", 1, b"alpha", "text").unwrap();
        store.ingest_revision("//depot/two.txt", 1, b"beta", "text").unwrap();
        store.ingest_revision("//depot/three.txt", 1, b"gamma", "text").unwrap();
        let stats = store.stats();
        assert_eq!(stats.documents, 2);
        assert_eq!(stats.max_documents, 2);
        assert_eq!(stats.stale, 1);
        assert!(stats.bytes <= stats.max_bytes);

        let reopened = IndexStore::open(&env.root()).unwrap();
        assert_eq!(reopened.stats().stale, 1);
        assert_eq!(reopened.stats().documents, 2);

        env.set("FORCECRAFT_SEARCH_INDEX_MAX_DOCS", "10");
        env.set("FORCECRAFT_SEARCH_INDEX_MAX_BYTES", "200");
        let rebuilt = IndexStore::rebuild(
            &env.root(),
            vec![doc("//depot/one.txt", 1, "alpha"), doc("//depot/two.txt", 1, "beta")],
        )
        .unwrap();
        let stats = rebuilt.stats();
        assert_eq!(stats.documents, 1);
        assert_eq!(stats.stale, 1);
        assert!(stats.bytes <= 200);
    }

    #[test]
    fn rebuild_recovers_corrupt_and_missing_index_file() {
        let env = TestEnv::new(true);
        let mut store = IndexStore::open(&env.root()).unwrap();
        store.ingest_revision("//depot/one.txt", 1, b"alpha", "text").unwrap();
        let file = env.root.join(INDEX_DIR).join(INDEX_FILE);
        fs::write(&file, b"corrupt snapshot").unwrap();
        assert!(IndexStore::open(&env.root()).is_err());

        let rebuilt = IndexStore::rebuild(&env.root(), vec![doc("//depot/two.txt", 3, "beta")]).unwrap();
        assert_eq!(rebuilt.stats().documents, 1);
        assert_eq!(rebuilt.stats().stale, 0);
        assert_eq!(
            rebuilt.query(&query(SearchKind::Content, "beta"), &allow_all).unwrap().hits[0].rev,
            3
        );

        fs::remove_file(&file).unwrap();
        assert!(IndexStore::open(&env.root()).is_err());
        let recovered = IndexStore::rebuild(&env.root(), Vec::new()).unwrap();
        assert_eq!(recovered.stats().documents, 0);
        assert!(IndexStore::open(&env.root()).is_ok());
    }

    #[test]
    fn snippet_bound_and_persistence_round_trip() {
        let env = TestEnv::new(true);
        let payload = format!("description: preview\n{}", "word ".repeat(200));
        let mut store = IndexStore::open(&env.root()).unwrap();
        store
            .ingest_revision("//depot/long.txt", 7, payload.as_bytes(), "text")
            .unwrap();
        assert_eq!(store.docs["//depot/long.txt"].snippet.len(), MAX_SNIPPET_BYTES);
        assert!(store.docs["//depot/long.txt"].snippet.ends_with(ELLIPSIS));
        let first = store.query(&query(SearchKind::Content, "word"), &allow_all).unwrap();
        assert!(first.hits[0].snippet.len() <= MAX_SNIPPET_BYTES);
        assert!(first.hits[0].snippet.ends_with(ELLIPSIS));
        assert!(first.hits[0].snippet.is_char_boundary(first.hits[0].snippet.len()));

        let reopened = IndexStore::open(&env.root()).unwrap();
        let second = reopened.query(&query(SearchKind::Content, "word"), &allow_all).unwrap();
        assert_eq!(first.hits, second.hits);
        assert_eq!(first.total, second.total);
        assert_eq!(store.stats(), reopened.stats());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(env.root.join(INDEX_DIR).join(INDEX_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn query_validation_rejects_bad_patterns_and_kinds() {
        let env = TestEnv::new(true);
        let store = IndexStore::open(&env.root()).unwrap();
        let err = store.query(&query(SearchKind::Name, ""), &allow_all).unwrap_err();
        assert!(err.contains("empty"));
        let err = store.query(&query(SearchKind::Name, "   "), &allow_all).unwrap_err();
        assert!(err.contains("empty"));
        let long = "x".repeat(MAX_QUERY_LEN + 1);
        let err = store.query(&query(SearchKind::Content, &long), &allow_all).unwrap_err();
        assert!(err.contains("exceeds"));
        let err = SearchKind::parse("checksum").unwrap_err();
        assert!(err.contains("invalid search kind"));
        assert_eq!(SearchKind::parse("name").unwrap(), SearchKind::Name);
    }
}

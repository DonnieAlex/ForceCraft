//! A minimal clean-room version-control server for the p4 wire protocol.
//!
//! Implements the p4 wire protocol for the official `p4` client over plain TCP
//! or TLS (`ssl:host:port`). Each command arrives on its own connection.

use forcecraft::auditship;
use forcecraft::merge::{merge, MergeStats};
use forcecraft::protocol::{decode, encode, Message};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::ops::Deref;
use std::time::Duration;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

mod metadata;
mod spec_help;
mod store;

const SERVER_VERSION: &str = "ForceCraft/LINUX26X86_64/0.1.0";
const SERVER_VERSION_DATE: &str = "2026/11/22";

/// Revision bodies up to this size are kept in memory for the text/diff paths.
/// Larger bodies live only in the content-addressed blob store; the server
/// keeps their id, size and p4 MD5 digest and streams them when needed.
/// Recover from a poisoned lock instead of bricking every later command. A
/// panic while a guard was held is a bug, but one failed request should not
/// take the whole server down.
trait LockExt<T> {
    fn read_ok(&self) -> RwLockReadGuard<'_, T>;
    fn write_ok(&self) -> RwLockWriteGuard<'_, T>;
}

impl<T> LockExt<T> for RwLock<T> {
    fn read_ok(&self) -> RwLockReadGuard<'_, T> {
        match self.read() {
            Ok(guard) => guard,
            Err(error) => {
                eprintln!("forcecraft: recovering poisoned state read lock");
                error.into_inner()
            }
        }
    }

    fn write_ok(&self) -> RwLockWriteGuard<'_, T> {
        match self.write() {
            Ok(guard) => guard,
            Err(error) => {
                eprintln!("forcecraft: recovering poisoned state write lock");
                error.into_inner()
            }
        }
    }
}

trait MutexExt<T> {
    fn lock_ok(&self) -> MutexGuard<'_, T>;
}

impl<T> MutexExt<T> for Mutex<T> {
    fn lock_ok(&self) -> MutexGuard<'_, T> {
        match self.lock() {
            Ok(guard) => guard,
            Err(error) => {
                eprintln!("forcecraft: recovering poisoned mutex");
                error.into_inner()
            }
        }
    }
}

/// Bodies at or below this size are read through the bounded content cache by
/// text-oriented commands; larger bodies stream straight from the blob store.
/// No body is hydrated at startup.
const INLINE_CONTENT_LIMIT: u64 = 64 * 1024;
/// Default ceiling for commands that must materialize a whole text body
/// (diff, annotate, grep, text print). Binary reads stream instead. Override
/// with `FORCECRAFT_MAX_TEXT_MATERIALIZE_BYTES`; 0 removes the ceiling.
const DEFAULT_MAX_TEXT_MATERIALIZE: u64 = 256 * 1024 * 1024;

fn max_text_materialize() -> u64 {
    static LIMIT: OnceLock<u64> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        match std::env::var("FORCECRAFT_MAX_TEXT_MATERIALIZE_BYTES")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
        {
            Some(0) => u64::MAX,
            Some(value) => value,
            None => DEFAULT_MAX_TEXT_MATERIALIZE,
        }
    })
}
/// Default byte budget for the lazy-body read cache. Entries are small bodies
/// already stored in the content-addressed store; the cache only avoids
/// repeated reads of hot files.
const DEFAULT_CONTENT_CACHE_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_CONTENT_CACHE_ENTRIES: usize = 100_000;
const DEFAULT_CONTENT_CACHE_ENTRY_BYTES: usize = 1024 * 1024;

// A fixed challenge salt for password hashing. Keeping it constant means the
// client's hashed password is deterministic, so we can store and compare it.
const PASSWORD_MANGLE: &str = "A1B2C3D4E5F60718293A4B5C6D7E8F90";

/// A client connection that can be cleanly finished (plain TCP or TLS).
trait ClientIo: Read + Write {
    fn finish(&mut self);
    fn set_timeout(&mut self, timeout: Option<Duration>) -> std::io::Result<()>;
    fn peer_certificate(&self) -> Option<Vec<u8>> {
        None
    }
    fn is_tls(&self) -> bool {
        false
    }
}

impl ClientIo for TcpStream {
    fn finish(&mut self) {
        let _ = self.shutdown(Shutdown::Both);
    }
    fn set_timeout(&mut self, timeout: Option<Duration>) -> std::io::Result<()> {
        self.set_read_timeout(timeout)
    }
}

impl ClientIo for rustls::StreamOwned<rustls::ServerConnection, TcpStream> {
    fn finish(&mut self) {
        let _ = self.conn.send_close_notify();
        let _ = self.flush();
        let _ = self.sock.shutdown(Shutdown::Both);
    }
    fn set_timeout(&mut self, timeout: Option<Duration>) -> std::io::Result<()> {
        self.sock.set_read_timeout(timeout)
    }
    fn peer_certificate(&self) -> Option<Vec<u8>> {
        self.conn
            .peer_certificates()
            .and_then(|certs| certs.first())
            .map(|cert| cert.as_ref().to_vec())
    }
    fn is_tls(&self) -> bool {
        true
    }
}

/// One revision of a depot file.
#[derive(Clone, Serialize, Deserialize, Default)]
struct Revision {
    #[serde(default)]
    rev: u32,
    #[serde(default)]
    action: String,
    #[serde(default)]
    change: u32,
    #[serde(default)]
    time: i64,
    #[serde(default, skip_serializing)]
    content: Vec<u8>,
    #[serde(default)]
    content_id: String,
    #[serde(default)]
    content_size: u64,
    #[serde(default)]
    content_digest: String,
}

/// A depot file's head revision (what `files`/`fstat` report) plus its history.
#[derive(Clone, Serialize, Deserialize, Default)]
struct FileRecord {
    #[serde(default)]
    head_rev: u32,
    #[serde(default)]
    head_action: String,
    #[serde(default)]
    head_type: String,
    #[serde(default)]
    head_time: i64,
    #[serde(default)]
    head_change: u32,
    #[serde(default)]
    head_mod_time: i64,
    #[serde(default)]
    client_file: String,
    #[serde(default, skip_serializing)]
    content: Vec<u8>,
    #[serde(default)]
    content_id: String,
    #[serde(default)]
    content_size: u64,
    #[serde(default)]
    content_digest: String,
    #[serde(default)]
    revisions: Vec<Revision>,
    /// True when a clean single-revision history was released at startup. The
    /// revision row still lives in `metadata.db`; history consumers hydrate it
    /// before reading. Never serialized, so the on-disk shape is unchanged.
    #[serde(skip)]
    history_lazy: bool,
}

impl FileRecord {
    /// Rebuild the sole head revision from the head fields. Only valid for a
    /// lazy record, whose history was proven to match these fields exactly.
    fn head_revision(&self) -> Revision {
        Revision {
            rev: self.head_rev,
            action: self.head_action.clone(),
            change: self.head_change,
            time: self.head_time,
            content: self.content.clone(),
            content_id: self.content_id.clone(),
            content_size: self.content_size,
            content_digest: self.content_digest.clone(),
        }
    }

    /// Clone the record without its body. Read-only commands that only need
    /// revision metadata must use this: cloning a full map with inline bodies
    /// scales memory with repository size times concurrency.
    fn without_content(&self) -> Self {
        let mut copy = self.clone();
        copy.content = Vec::new();
        for revision in &mut copy.revisions {
            revision.content = Vec::new();
        }
        copy
    }
}

fn files_metadata(state: &State) -> HashMap<String, FileRecord> {
    state
        .files
        .iter()
        .map(|(depot, record)| (depot.clone(), record.without_content()))
        .collect()
}

/// The current `FORCECRAFT_METADATA_STORE` switch. Read at command time so a
/// test or an operator can flip it without rebuilding; the default is off.
fn metadata_store_reads() -> bool {
    metadata::Flags::from_env().store
}

/// A filespec the metadata store can answer from its depot-path index.
enum StoreLookup<'a> {
    Exact(&'a str),
    Prefix(&'a str),
}

/// Translate a filespec into an index-friendly store lookup, or `None` when
/// the legacy in-memory matcher is still required.
///
/// The store indexes depot paths, so it answers an exact path and a trailing
/// `...` prefix directly. Wildcards (`*`) and bare basenames have no index and
/// keep the fallback. `//...` also keeps the fallback: removing its suffix
/// leaves `//`, whose SQLite successor bound is `//0`, and every `//depot/...`
/// row sorts above that bound. An unbounded listing already has to walk the
/// whole map, so the fallback is the correct answer there.
fn store_lookup(pattern: &str) -> Option<StoreLookup<'_>> {
    if pattern.contains('*') || !pattern.starts_with("//") {
        return None;
    }
    if let Some(prefix) = pattern.strip_suffix("...") {
        (prefix != "//").then_some(StoreLookup::Prefix(prefix))
    } else {
        Some(StoreLookup::Exact(pattern))
    }
}

/// Fetch the records matching every filespec from the store, or `None` when
/// the store cannot answer the request. A missing store and any query error
/// also return `None` so callers keep the legacy snapshot path.
///
/// The result is sorted by depot path and bounded to matching rows; it never
/// clones the whole `State.files` map. Histories come from the store, so lazy
/// in-memory records do not need hydration on this path.
fn store_files(root: &str, patterns: &[String]) -> Option<Vec<(String, FileRecord)>> {
    if patterns.is_empty() || !metadata::exists(root) {
        return None;
    }
    let mut lookups = Vec::with_capacity(patterns.len());
    for pattern in patterns {
        lookups.push(store_lookup(pattern)?);
    }
    let store = metadata::MetadataStore::open(root).ok()?;
    let mut records: HashMap<String, FileRecord> = HashMap::new();
    for lookup in lookups {
        match lookup {
            StoreLookup::Exact(depot) => {
                if let Some(record) = store.file(depot).ok()? {
                    records.insert(depot.to_string(), record);
                }
            }
            StoreLookup::Prefix(prefix) => {
                for (depot, record) in store.files_in(prefix).ok()? {
                    records.insert(depot, record);
                }
            }
        }
    }
    let mut records: Vec<(String, FileRecord)> = records.into_iter().collect();
    records.sort_by(|a, b| a.0.cmp(&b.0));
    Some(records)
}

/// Store records for `patterns`, filtered by `user`'s list or read access.
/// Returns `None` when the store cannot answer; callers fall back to the
/// in-memory snapshot.
fn store_access_filtered(
    state: &Arc<RwLock<State>>,
    root: &str,
    user: &str,
    patterns: &[String],
    read_access: bool,
) -> Option<Vec<(String, FileRecord)>> {
    let records = store_files(root, patterns)?;
    let st = state.read_ok();
    let mut selected: Vec<(String, FileRecord)> = records
        .into_iter()
        .filter(|(depot, _)| {
            if read_access {
                has_read_access(&st, user, depot)
            } else {
                has_list_access(&st, user, depot)
            }
        })
        .map(|(depot, record)| (depot, record.without_content()))
        .collect();
    selected.sort_by(|a, b| a.0.cmp(&b.0));
    Some(selected)
}

/// Resolve a command family's filespecs either from the store (`use_store`)
/// or from the loaded snapshot. Test-only: production handlers pick the path
/// around their own state snapshot, but tests use this to compare both paths.
#[cfg(test)]
fn read_selected(
    state: &Arc<RwLock<State>>,
    root: &str,
    user: &str,
    patterns: &[String],
    use_store: bool,
) -> Vec<(String, FileRecord)> {
    if use_store {
        if let Some(records) = store_access_filtered(state, root, user, patterns, false) {
            return records;
        }
    }
    let st = state.read_ok();
    let mut selected: Vec<(String, FileRecord)> = st
        .files
        .iter()
        .filter(|(depot, _)| {
            patterns.is_empty()
                || patterns
                    .iter()
                    .any(|p| depot_matches(p, depot) || basename(p) == basename(depot))
        })
        .filter(|(depot, _)| has_list_access(&st, user, depot))
        .map(|(depot, record)| (depot.clone(), record.without_content()))
        .collect();
    selected.sort_by(|a, b| a.0.cmp(&b.0));
    selected
}

/// Depot paths recorded for the `@label` patterns, deduplicated and sorted.
fn label_depots(state: &Arc<RwLock<State>>, patterns: &[String]) -> Vec<String> {
    let st = state.read_ok();
    let mut depots = Vec::new();
    for pat in patterns {
        let name = &pat[1..];
        if let Some(revs) = st.label_revs.get(name) {
            depots.extend(revs.keys().cloned());
        } else if let Some(list) = st.labels.get(name) {
            depots.extend(list.iter().cloned());
        }
    }
    depots.sort();
    depots.dedup();
    depots
}

/// Label members from the store. A label is a bounded list of depot paths, so
/// this avoids cloning the whole file map. Rows the store does not return are
/// filled from the snapshot one path at a time, which also keeps labels that
/// reference recently removed files from changing their historical output.
fn label_store_files(
    state: &Arc<RwLock<State>>,
    root: &str,
    patterns: &[String],
) -> Option<HashMap<String, FileRecord>> {
    let depots = label_depots(state, patterns);
    if depots.is_empty() {
        return Some(HashMap::new());
    }
    let records = store_files(root, &depots)?;
    let mut files: HashMap<String, FileRecord> = records
        .into_iter()
        .map(|(depot, record)| (depot, record.without_content()))
        .collect();
    let st = state.read_ok();
    for depot in depots {
        if !files.contains_key(&depot) {
            if let Some(record) = st.files.get(&depot) {
                files.insert(depot, record.without_content());
            }
        }
    }
    Some(files)
}

/// Files for `print`, from the store when the request is index-friendly.
///
/// Labels resolve to their recorded depot paths and then use the same per-path
/// lookup; a plain `print` with no filespec is unbounded and stays on the
/// snapshot. Access filtering is deliberately left to the print handler so it
/// can report denied paths exactly as before.
fn print_store_files(
    state: &Arc<RwLock<State>>,
    root: &str,
    patterns: &[String],
    labels_only: bool,
    use_store: bool,
) -> Option<HashMap<String, FileRecord>> {
    if !use_store {
        return None;
    }
    if labels_only {
        return label_store_files(state, root, patterns);
    }
    if patterns.is_empty() {
        return None;
    }
    let wanted: Vec<String> = patterns
        .iter()
        .map(|pattern| split_rev(pattern).0.to_string())
        .collect();
    let records = store_files(root, &wanted)?;
    Some(
        records
            .into_iter()
            .map(|(depot, record)| (depot, record.without_content()))
            .collect(),
    )
}

/// Attach lazy single-revision histories before a handler inspects
/// `record.revisions`. Safe to call unconditionally: it takes the write lock
/// briefly and the store is only opened when at least one record is lazy.
fn hydrate_histories(state: &Arc<RwLock<State>>, root: &str, depots: &[String]) {
    if depots.is_empty() {
        return;
    }
    let mut st = state.write_ok();
    let _ = metadata::hydrate_histories(&mut st, root, depots);
}

/// A submitted changelist (what `changes`/`describe` report).
#[derive(Clone, Serialize, Deserialize)]
struct ChangeRecord {
    number: u32,
    user: String,
    client: String,
    time: i64,
    description: String,
    files: Vec<String>,
    #[serde(default)]
    status: String, // "pending" | "shelved" | "submitted" (empty = submitted)
    #[serde(default)]
    shelved: Vec<ShelvedFile>,
    #[serde(default)]
    unsubmitted: bool,
}

/// A file version stored in a pending changelist's shelf.
#[derive(Clone, Serialize, Deserialize)]
struct ShelvedFile {
    depot_file: String,
    action: String,
    #[serde(default, skip_serializing)]
    content: Vec<u8>,
    #[serde(default)]
    content_id: String,
    #[serde(default)]
    content_size: u64,
    #[serde(default)]
    content_digest: String,
}

/// A job (issue) tracked by the server.
#[derive(Clone, Serialize, Deserialize)]
struct JobRecord {
    name: String,
    status: String,
    user: String,
    time: i64,
    description: String,
}

/// A job-to-changelist association created by `p4 fix`.
#[derive(Clone, Serialize, Deserialize)]
struct FixRecord {
    change: u32,
    status: String,
    user: String,
    client: String,
    time: i64,
}

/// A file opened in a client workspace (pending, not yet submitted).
#[derive(Clone, Serialize, Deserialize)]
struct OpenedFile {
    depot_file: String,
    action: String,
    local_file: String,
    #[serde(default)]
    change: u32, // 0 = the "default" changelist
    #[serde(default)]
    locked: bool,
    #[serde(default)]
    client: String,
    #[serde(default)]
    file_type: String,
}

/// Server-owned merge/integrate conflict awaiting a resolve decision.
///
/// The record references depots and revisions instead of duplicating file
/// content; the source bytes are looked up from the immutable revision
/// history when an accept-source decision needs to write the workspace file.
#[derive(Clone, Serialize, Deserialize, Default, Debug)]
struct ResolveRecord {
    #[serde(default)]
    depot: String,
    #[serde(default)]
    client: String,
    #[serde(default)]
    local: String,
    #[serde(default)]
    action: String, // "merge" | "branch" | "integrate"
    #[serde(default)]
    source_depot: String,
    #[serde(default)]
    source_rev: u32,
    /// Earlier head revisions skipped while the file stayed open. The `-n`
    /// preview lists one merge line per entry in addition to `source_rev`;
    /// the record itself still represents a single resolve.
    #[serde(default)]
    pending_sources: Vec<u32>,
    #[serde(default)]
    target_rev: u32,
    #[serde(default)]
    base_rev: u32,
    #[serde(default)]
    resolved: bool,
    #[serde(default)]
    accepted: String, // "source" | "target" | "merged"
    #[serde(default)]
    created: i64,
    #[serde(default)]
    note: String,
}

/// A branch mapping spec.
#[derive(Clone, Serialize, Deserialize, Default)]
struct BranchRecord {
    name: String,
    owner: String,
    #[serde(default)]
    time: i64,
    #[serde(default)]
    description: String,
    #[serde(default)]
    options: String,
    #[serde(default)]
    view: String,
}

/// A label spec.
#[derive(Clone, Serialize, Deserialize, Default)]
struct LabelRecord {
    name: String,
    owner: String,
    #[serde(default)]
    time: i64,
    #[serde(default)]
    description: String,
    #[serde(default)]
    options: String,
    #[serde(default)]
    view: String,
}

/// A user spec.
#[derive(Clone, Serialize, Deserialize, Default)]
struct UserRecord {
    name: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    full_name: String,
    #[serde(default)]
    update: i64,
    #[serde(default)]
    access: i64,
}

/// A group spec.
#[derive(Clone, Serialize, Deserialize, Default)]
struct GroupRecord {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    max_results: String,
    #[serde(default)]
    owners: Vec<String>,
    #[serde(default)]
    users: Vec<String>,
    #[serde(default)]
    subgroups: Vec<String>,
}

/// A depot spec.
#[derive(Clone, Serialize, Deserialize, Default)]
struct DepotRecord {
    name: String,
    #[serde(default)]
    time: i64,
    #[serde(default)]
    description: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    map: String,
    #[serde(default)]
    stream_depth: String,
}

/// A graph-depot repo spec.
#[derive(Clone, Serialize, Deserialize, Default)]
struct RepoRecord {
    name: String,
    #[serde(default)]
    owner: String,
    #[serde(default)]
    created: i64,
    #[serde(default)]
    description: String,
    #[serde(default)]
    default_branch: String,
    #[serde(default)]
    options: String,
}

/// A server spec (for distributed/multi-server setups).
#[derive(Clone, Serialize, Deserialize, Default)]
struct ServerRecord {
    id: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    services: String,
    #[serde(default)]
    description: String,
}

/// One client-view mapping rule.
#[derive(Clone, Default)]
struct ViewRule {
    depot: String,
    client: String,
}

/// Per-connection client view state.
#[derive(Clone, Default)]
struct ViewCtx {
    client: String,
    root: String,
    rules: Vec<ViewRule>,
    excludes: Vec<String>,
}

thread_local! {
    static VIEW_CTX: RefCell<ViewCtx> = RefCell::new(ViewCtx::default());
    static CLIENT_HOST: RefCell<String> = RefCell::new(String::new());
    /// Commit channel for a durable flush before `release`.
    static PERSIST_REQUESTS: RefCell<Option<PersistSender>> = const { RefCell::new(None) };
    static PERSIST_DIRTY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

static AUDIT_LOG: OnceLock<Mutex<Option<std::fs::File>>> = OnceLock::new();

thread_local! {
    /// Counts tracked-state mutations performed by this thread. A request
    /// snapshots it before dispatch and compares it when the request ends.
    ///
    /// Deliberately thread-local: each connection runs on its own thread, so a
    /// concurrent connection's write cannot turn this connection's denied
    /// request into a reported state change.
    static STATE_MUTATION_EPOCH: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Values for the audit `"result"` field.
///
/// The field describes only whether tracked server state changed while the
/// request was handled. It is not an authorization verdict: handlers own
/// authorization, and a denied request, a rejected spec and an accepted no-op
/// all report `AUDIT_NO_STATE_CHANGE`.
const AUDIT_STATE_CHANGED: &str = "state-changed";
const AUDIT_NO_STATE_CHANGE: &str = "no-state-change";

/// Record that this thread may have changed tracked state.
///
/// In-place writes (`get_mut`, `entry`) count as potential changes because the
/// server hands out `&mut` and cannot tell afterwards whether it was written.
fn note_state_mutation() {
    STATE_MUTATION_EPOCH.with(|epoch| epoch.set(epoch.get().wrapping_add(1)));
}

fn state_mutation_epoch() -> u64 {
    STATE_MUTATION_EPOCH.with(|epoch| epoch.get())
}

fn restore_state_mutation_epoch(epoch: u64) {
    STATE_MUTATION_EPOCH.with(|current| current.set(epoch));
}

/// Restores the mutation epoch when dropped. Persistence rewrites bookkeeping
/// (blob ids, trimmed inline bodies) without changing logical state, so those
/// writes must not turn a denied request into a reported state change.
struct MutationEpochGuard(u64);

impl Drop for MutationEpochGuard {
    fn drop(&mut self) {
        restore_state_mutation_epoch(self.0);
    }
}

/// Render only positional arguments for the audit log. Field values (passwords,
/// tickets, replicated snapshots) are never recorded.
fn audit_args(msg: &Message) -> String {
    msg.args()
        .iter()
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(4096)
        .collect()
}

/// Append one JSON line for a mutating command request. Only positional
/// arguments are recorded, never field values (passwords live in fields).
fn audit_command(
    user: &str,
    client: &str,
    func: &str,
    msg: &Message,
    peer: Option<std::net::SocketAddr>,
    result: &str,
) {
    audit_record(user, client, func, &audit_args(msg), peer, result);
}

fn audit_record(
    user: &str,
    client: &str,
    func: &str,
    args: &str,
    peer: Option<std::net::SocketAddr>,
    result: &str,
) {
    debug_assert!(
        !result.is_empty(),
        "audit records must carry an explicit result"
    );
    let path = std::env::var("FORCECRAFT_AUDIT_LOG")
        .ok()
        .filter(|value| !value.is_empty());
    let shipper = auditship::shipper();
    if path.is_none() && shipper.is_none() {
        return;
    }
    let args: String = args.chars().take(4096).collect();
    let value = serde_json::json!({
        "time": unix_now(),
        "user": user.chars().take(256).collect::<String>(),
        "client": client.chars().take(256).collect::<String>(),
        "func": func,
        "ip": peer.map(|addr| addr.ip().to_string()).unwrap_or_default(),
        "args": args,
        "result": result,
    });
    let Ok(line) = serde_json::to_string(&value) else {
        return;
    };
    // Local file work owns the handle mutex only for the write; the network
    // enqueue below is a non-blocking `try_send` from outside that lock.
    if let Some(path) = path.as_deref() {
        write_audit_line(path, &line);
    }
    if let Some(shipper) = shipper {
        shipper.enqueue(&line);
    }
}

/// Append one rendered line to the local audit file, rotating at the size cap.
fn write_audit_line(path: &str, line: &str) {
    let slot = AUDIT_LOG.get_or_init(|| Mutex::new(None));
    let mut guard = match slot.lock() {
        Ok(guard) => guard,
        Err(error) => error.into_inner(),
    };
    if guard.is_none() {
        match open_audit_file(path) {
            Ok(file) => *guard = Some(file),
            Err(error) => {
                eprintln!("forcecraft: cannot open audit log {path}: {error}");
                return;
            }
        }
    }
    let max = std::env::var("FORCECRAFT_AUDIT_MAX_BYTES")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(256 * 1024 * 1024);
    let backups = std::env::var("FORCECRAFT_AUDIT_MAX_BACKUPS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(4);
    let needs_rotation = guard
        .as_ref()
        .and_then(|file| file.metadata().ok())
        .map(|meta| meta.len() >= max)
        .unwrap_or(false);
    if needs_rotation {
        rotate_audit_log(path, backups);
        match open_audit_file(path) {
            Ok(file) => *guard = Some(file),
            Err(error) => {
                eprintln!("forcecraft: cannot reopen audit log {path}: {error}");
                return;
            }
        }
    }
    let Some(file) = guard.as_mut() else { return };
    let _ = writeln!(file, "{line}");
    let _ = file.flush();
}

/// Pending audit record for one request. Created before dispatch and dropped at
/// the end of the request (end of the loop iteration, including an early
/// `release`/`continue`, an error return or the end of the connection), so the
/// line is written exactly once and its `result` covers the whole handler.
struct AuditGuard {
    user: String,
    client: String,
    func: String,
    args: String,
    peer: Option<std::net::SocketAddr>,
    epoch: u64,
}

impl AuditGuard {
    fn new(
        user: &str,
        client: &str,
        func: &str,
        msg: &Message,
        peer: Option<std::net::SocketAddr>,
    ) -> Self {
        Self {
            user: user.to_string(),
            client: client.to_string(),
            func: func.to_string(),
            args: audit_args(msg),
            peer,
            epoch: state_mutation_epoch(),
        }
    }
}

impl Drop for AuditGuard {
    fn drop(&mut self) {
        let result = if state_mutation_epoch() == self.epoch {
            AUDIT_NO_STATE_CHANGE
        } else {
            AUDIT_STATE_CHANGED
        };
        audit_record(
            &self.user,
            &self.client,
            &self.func,
            &self.args,
            self.peer,
            result,
        );
    }
}

/// Drop the cached audit file handle so a test can point the log at a new path.
#[cfg(test)]
fn reset_audit_log_for_tests() {
    let slot = AUDIT_LOG.get_or_init(|| Mutex::new(None));
    let mut guard = match slot.lock() {
        Ok(guard) => guard,
        Err(error) => error.into_inner(),
    };
    *guard = None;
}

fn open_audit_file(path: &str) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if !file.metadata().map(|meta| meta.file_type().is_file()).unwrap_or(false) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(file)
}

/// Shift the audit log through `backups` numbered files so the active log can
/// keep accepting records instead of going silent at the size cap.
fn rotate_audit_log(path: &str, backups: usize) {
    for index in (1..backups).rev() {
        let from = format!("{path}.{index}");
        let to = format!("{path}.{}", index + 1);
        let _ = std::fs::rename(from, to);
    }
    if backups > 0 {
        let _ = std::fs::rename(path, format!("{path}.1"));
    } else {
        let _ = std::fs::remove_file(path);
    }
}

fn mark_persist_dirty() {
    PERSIST_DIRTY.with(|dirty| dirty.set(true));
}

fn clear_persist_dirty() {
    PERSIST_DIRTY.with(|dirty| dirty.set(false));
}

/// Map `path` from `src` pattern to `dst` pattern (supports `...` and `*`).
fn map_pattern(src: &str, dst: &str, path: &str) -> Option<String> {
    if let Some(src_pre) = src.strip_suffix("...") {
        if let Some(suffix) = path.strip_prefix(src_pre) {
            if let Some(dst_pre) = dst.strip_suffix("...") {
                return Some(format!("{}{}", dst_pre, suffix));
            }
        }
        return None;
    }
    if src.contains('*') {
        let ss: Vec<&str> = src.split('/').collect();
        let ps: Vec<&str> = path.split('/').collect();
        if ss.len() != ps.len() {
            return None;
        }
        let mut caps = Vec::new();
        for (a, b) in ss.iter().zip(ps.iter()) {
            if *a == "*" {
                caps.push(*b);
            } else if a != b {
                return None;
            }
        }
        let mut out = String::new();
        let mut cap = caps.into_iter();
        for part in dst.split('/') {
            if part == "*" {
                if !out.is_empty() {
                    out.push('/');
                }
                out.push_str(cap.next().unwrap_or(""));
            } else {
                if !out.is_empty() {
                    out.push('/');
                }
                out.push_str(part);
            }
        }
        return Some(out);
    }
    if src == path {
        return Some(dst.to_string());
    }
    None
}

impl ViewCtx {
    fn excluded(&self, depot: &str) -> bool {
        self.excludes.iter().any(|e| depot_matches(e, depot))
    }

    fn allows_local(&self, arg: &str, cwd: &str) -> bool {
        if arg.starts_with("//") {
            return true;
        }
        let Some(cp) = self.client_path(arg, cwd) else {
            return false;
        };
        for r in &self.rules {
            if let Some(d) = map_pattern(&r.client, &r.depot, &cp) {
                if !self.excluded(&d) {
                    return true;
                }
            }
        }
        false
    }

    fn client_path(&self, local: &str, cwd: &str) -> Option<String> {
        let abs = if local.starts_with('/') {
            local.to_string()
        } else {
            format!("{}/{}", cwd, local)
        };
        let prefix = format!("{}/", self.root);
        let rel = abs.strip_prefix(&prefix).or_else(|| {
            if abs == self.root {
                Some("")
            } else {
                None
            }
        })?;
        Some(format!("//{}/{}", self.client, rel))
    }

    fn local_to_depot(&self, arg: &str, cwd: &str) -> Option<String> {
        if arg.starts_with("//") {
            for r in &self.rules {
                if let Some(d) = map_pattern(&r.client, &r.depot, arg) {
                    if !self.excluded(&d) {
                        return Some(d);
                    }
                }
            }
            return None;
        }
        let client_path = self.client_path(arg, cwd)?;
        for r in &self.rules {
            if let Some(d) = map_pattern(&r.client, &r.depot, &client_path) {
                if !self.excluded(&d) {
                    return Some(d);
                }
            }
        }
        None
    }

    fn depot_to_client(&self, depot: &str) -> Option<String> {
        if self.excluded(depot) {
            return None;
        }
        for r in &self.rules {
            if let Some(cp) = map_pattern(&r.depot, &r.client, depot) {
                return Some(cp);
            }
        }
        None
    }

    fn depot_to_local(&self, depot: &str) -> Option<String> {
        if self.excluded(depot) {
            return None;
        }
        for r in &self.rules {
            if let Some(cp) = map_pattern(&r.depot, &r.client, depot) {
                let prefix = format!("//{}/", self.client);
                if let Some(rest) = cp.strip_prefix(&prefix) {
                    return Some(format!("{}/{}", self.root, rest));
                }
                if cp == format!("//{}", self.client) {
                    return Some(self.root.clone());
                }
            }
        }
        None
    }
}

/// Rebuild the per-connection view context from the client and stream specs.
fn refresh_view_ctx(state: &Arc<RwLock<State>>, client: &str, cwd: &str) {
    if client.is_empty() {
        VIEW_CTX.with(|v| *v.borrow_mut() = ViewCtx::default());
        return;
    }
    let (spec, streams) = {
        let st = state.read_ok();
        (st.clients.get(client).cloned(), st.streams.clone())
    };
    let root = spec
        .as_ref()
        .and_then(|s| spec_field(s, "Root"))
        .unwrap_or_else(|| cwd.to_string())
        .trim_end_matches('/')
        .to_string();
    let mut rules: Vec<ViewRule> = Vec::new();
    let mut excludes: Vec<String> = Vec::new();
    let stream = spec
        .as_ref()
        .and_then(|s| spec_field(s, "Stream"))
        .unwrap_or_default();
    if !stream.is_empty() {
        if let Some(sr) = streams.get(&stream) {
            for line in sr.paths.lines() {
                let mut parts = line.split_whitespace();
                let kind = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("");
                let target = parts.next().unwrap_or("");
                match kind {
                    "share" => {
                        let sub = path.trim_matches('.').trim_matches('/');
                        let (depot, client_pat) = if sub.is_empty() {
                            (format!("{}/...", stream), format!("//{}/...", client))
                        } else {
                            (
                                format!("{}/{}/...", stream, sub),
                                format!("//{}/{}/...", client, sub),
                            )
                        };
                        rules.push(ViewRule { depot, client: client_pat });
                    }
                    "import" => {
                        let source = if path == "..." || path.is_empty() {
                            let parent = if sr.parent.is_empty() || sr.parent == "none" {
                                stream.clone()
                            } else {
                                sr.parent.clone()
                            };
                            format!("{}/...", parent)
                        } else {
                            path.to_string()
                        };
                        let sub = if !target.is_empty() {
                            target.trim_matches('.').trim_matches('/').to_string()
                        } else if source.starts_with("//") {
                            // Use the components after the depot name as the client target.
                            let after = source.trim_start_matches("//");
                            after
                                .split_once('/')
                                .map(|(_, rest)| rest.trim_end_matches("...").trim_matches('/').to_string())
                                .unwrap_or_default()
                        } else {
                            source.trim_matches('.').trim_matches('/').to_string()
                        };
                        let client_pat = if sub.is_empty() {
                            format!("//{}/...", client)
                        } else {
                            format!("//{}/{}/...", client, sub)
                        };
                        rules.push(ViewRule { depot: source, client: client_pat });
                    }
                    "exclude" => {
                        let sub = path.trim_matches('.').trim_matches('/');
                        let depot = if sub.is_empty() {
                            format!("{}/...", stream)
                        } else {
                            format!("{}/{}/...", stream, sub)
                        };
                        excludes.push(depot);
                    }
                    _ => {}
                }
            }
        }
    }
    if rules.is_empty() {
        if let Some(spec) = &spec {
            if let Some(view) = spec_field(spec, "View") {
                for line in view.lines() {
                    let mut parts = line.split_whitespace();
                    let a = parts.next().unwrap_or("").trim_matches('"');
                    let b = parts.next().unwrap_or("").trim_matches('"');
                    if a.starts_with("//") && b.starts_with("//") && !a.starts_with('-') {
                        rules.push(ViewRule { depot: a.to_string(), client: b.to_string() });
                    }
                }
            }
        }
    }
    if rules.is_empty() {
        rules.push(ViewRule {
            depot: "//depot/...".to_string(),
            client: format!("//{}/...", client),
        });
    }
    VIEW_CTX.with(|v| {
        *v.borrow_mut() = ViewCtx {
            client: client.to_string(),
            root,
            rules,
            excludes,
        }
    });
}

/// A revision moved to an archive depot.
#[derive(Clone, Serialize, Deserialize)]
struct ArchiveEntry {
    depot: String,
    rev: u32,
    action: String,
    change: u32,
    #[serde(default, skip_serializing)]
    content: Vec<u8>,
    #[serde(default)]
    content_id: String,
    #[serde(default)]
    content_size: u64,
    #[serde(default)]
    content_digest: String,
    archive_path: String,
}

/// A blob reference kept for state that does not need an in-memory body
/// (currently the undo buffer). The p4 MD5 digest and size travel with it so
/// later commits can rebuild a revision without reading the blob.
#[derive(Clone, Default, Serialize, Deserialize)]
struct BlobRef {
    #[serde(default)]
    content_id: String,
    #[serde(default)]
    content_size: u64,
    #[serde(default)]
    content_digest: String,
}

/// A server-side property (name/value/sequence, optionally user/group scoped).
#[derive(Clone, Serialize, Deserialize)]
struct PropRecord {
    name: String,
    value: String,
    #[serde(default)]
    sequence: u32,
    #[serde(default)]
    user: String,
    #[serde(default)]
    group: String,
}

/// An active server operation, shown by `p4 monitor`.
/// Removes a monitor row even when the connection exits via an error or panic.
struct MonitorCleanup {
    conn_id: u32,
    monitors: Arc<Mutex<Vec<MonProc>>>,
}

impl Drop for MonitorCleanup {
    fn drop(&mut self) {
        if let Ok(mut monitors) = self.monitors.lock() {
            monitors.retain(|entry| entry.id != self.conn_id);
        }
    }
}

struct MonProc {
    id: u32,
    user: String,
    client: String,
    host: String,
    func: String,
    args: String,
    start: std::time::Instant,
}

/// A stream spec.
#[derive(Clone, Serialize, Deserialize, Default)]
struct StreamRecord {
    name: String,
    #[serde(default)]
    owner: String,
    #[serde(default)]
    time: i64,
    #[serde(default)]
    description: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    parent: String,
    #[serde(default)]
    parent_view: String,
    #[serde(default)]
    options: String,
    #[serde(default)]
    paths: String,
    #[serde(default)]
    change: u32,
    #[serde(default)]
    client: String,
}

/// A workspace/client spec moved out of the active client map by `unload`.
/// The full server spec text is kept verbatim so `reload` can restore it
/// without reconstructing fields from the listing metadata.
#[derive(Clone, Serialize, Deserialize, Default)]
struct ArchivedClient {
    #[serde(default)]
    spec: String,
    #[serde(default)]
    owner: String,
    #[serde(default)]
    time: i64,
    #[serde(default)]
    description: String,
    #[serde(default)]
    root: String,
}

/// A label spec moved out of the active label map by `unload`.
#[derive(Clone, Serialize, Deserialize, Default)]
struct ArchivedLabel {
    #[serde(default)]
    spec: String,
    #[serde(default)]
    record: LabelRecord,
}

/// A stream spec moved out of the active stream map by `unload`.
#[derive(Clone, Serialize, Deserialize, Default)]
struct ArchivedStream {
    #[serde(default)]
    spec: String,
    #[serde(default)]
    record: StreamRecord,
}

/// Object kinds that support unload/reload.
#[derive(Clone, Copy, PartialEq, Eq)]
enum UnloadKind {
    Client,
    Label,
    Stream,
}

impl UnloadKind {
    fn label(self) -> &'static str {
        match self {
            UnloadKind::Client => "Client",
            UnloadKind::Label => "Label",
            UnloadKind::Stream => "Stream",
        }
    }
}

/// A `HashMap` that remembers which keys changed since the last durable flush.
///
/// Reads go through `Deref<Target = HashMap<..>>` and never touch the tracking
/// sets. Every mutating method records the affected key so the metadata store
/// can write only changed files/revisions/changes/opened rows. `Clone`
/// deliberately produces a clean map (no dirty/removed keys) because callers
/// use clones as read-only snapshots.
struct DirtyMap<K, V> {
    inner: HashMap<K, V>,
    dirty: HashSet<K>,
    removed: HashSet<K>,
}

impl<K, V> DirtyMap<K, V> {
    fn new() -> Self {
        Self {
            inner: HashMap::new(),
            dirty: HashSet::new(),
            removed: HashSet::new(),
        }
    }

    /// Build a clean map around an existing plain map (used when loading).
    fn from_inner(inner: HashMap<K, V>) -> Self {
        Self {
            inner,
            dirty: HashSet::new(),
            removed: HashSet::new(),
        }
    }

    fn dirty_keys(&self) -> &HashSet<K> {
        &self.dirty
    }

    fn removed_keys(&self) -> &HashSet<K> {
        &self.removed
    }

    #[allow(dead_code)]
    fn take_dirty(&mut self) -> HashSet<K> {
        std::mem::take(&mut self.dirty)
    }

    #[allow(dead_code)]
    fn take_removed(&mut self) -> HashSet<K> {
        std::mem::take(&mut self.removed)
    }

    /// Forget all tracking after a successful commit.
    fn clear_tracking(&mut self) {
        self.dirty.clear();
        self.removed.clear();
    }

    fn clone_inner(&self) -> HashMap<K, V>
    where
        K: Clone,
        V: Clone,
    {
        self.inner.clone()
    }

    fn into_values(self) -> std::collections::hash_map::IntoValues<K, V> {
        self.inner.into_values()
    }
}

impl<K, V> DirtyMap<K, V>
where
    K: Eq + std::hash::Hash + Clone,
{
    fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.removed.remove(&key);
        self.dirty.insert(key.clone());
        note_state_mutation();
        self.inner.insert(key, value)
    }

    fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: std::borrow::Borrow<Q> + Clone,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        let removed_key = self.inner.get_key_value(key).map(|(k, _)| k.clone());
        let old = self.inner.remove(key);
        if let Some(removed_key) = removed_key {
            self.dirty.remove(removed_key.borrow());
            self.removed.insert(removed_key);
            note_state_mutation();
        }
        old
    }

    fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        if self.inner.contains_key(key) {
            self.removed.remove(key);
            self.dirty.insert(key.clone());
            // The caller receives `&mut`, so this is a potential change.
            note_state_mutation();
        }
        self.inner.get_mut(key)
    }

    /// Removing an entry through `retain` must queue a row delete; surviving
    /// values cannot tell us whether `f` mutated them, so they are marked dirty.
    #[allow(dead_code)]
    fn retain(&mut self, mut f: impl FnMut(&K, &mut V) -> bool) {
        let mut removed_now: Vec<K> = Vec::new();
        self.inner.retain(|key, value| {
            let keep = f(key, value);
            if !keep {
                removed_now.push(key.clone());
            }
            keep
        });
        for key in removed_now {
            self.dirty.remove(&key);
            self.removed.insert(key);
        }
        // Surviving values are handed to `f` as `&mut`, so they may have changed.
        if !self.inner.is_empty() {
            note_state_mutation();
        }
        self.mark_all_dirty();
    }

    #[allow(dead_code)]
    fn clear(&mut self) {
        if !self.inner.is_empty() {
            note_state_mutation();
        }
        self.removed.extend(self.inner.keys().cloned());
        self.inner.clear();
        self.dirty.clear();
    }

    /// Bulk mutation marks every remaining key dirty: callers cannot tell us
    /// afterwards which entries they touched.
    #[allow(dead_code)]
    fn values_mut(&mut self) -> std::collections::hash_map::ValuesMut<'_, K, V> {
        note_state_mutation();
        self.mark_all_dirty();
        self.inner.values_mut()
    }

    /// Bulk maintenance (hydration/blob metadata/trim) changes bookkeeping, not
    /// entity identity, so it must not force a full metadata rewrite.
    fn values_mut_untracked(&mut self) -> std::collections::hash_map::ValuesMut<'_, K, V> {
        self.inner.values_mut()
    }

    /// Lazy history hydration and body bookkeeping must not mark a record dirty:
    /// the row itself did not change.
    fn iter_mut_untracked(&mut self) -> std::collections::hash_map::IterMut<'_, K, V> {
        self.inner.iter_mut()
    }

    fn get_mut_untracked(&mut self, key: &K) -> Option<&mut V> {
        self.inner.get_mut(key)
    }

    #[allow(dead_code)]
    fn iter_mut(&mut self) -> std::collections::hash_map::IterMut<'_, K, V> {
        if !self.inner.is_empty() {
            note_state_mutation();
        }
        self.mark_all_dirty();
        self.inner.iter_mut()
    }

    /// Mark every loaded entry for a full rewrite (startup migration or a
    /// format transition). Pending removals stay queued so a later save still
    /// deletes those rows.
    fn mark_all_dirty(&mut self) {
        self.dirty.extend(self.inner.keys().cloned());
    }

    /// HashMap-style entry API that preserves dirty tracking. Only the vacant
    /// path mutates the map, so only it marks the key dirty.
    fn entry(&mut self, key: K) -> DirtyMapEntry<'_, K, V> {
        DirtyMapEntry { map: self, key }
    }
}

/// A pending lookup created by [`DirtyMap::entry`].
struct DirtyMapEntry<'a, K, V> {
    map: &'a mut DirtyMap<K, V>,
    key: K,
}

impl<'a, K, V> DirtyMapEntry<'a, K, V>
where
    K: Eq + std::hash::Hash + Clone,
{
    fn or_insert_with(self, make: impl FnOnce() -> V) -> &'a mut V {
        let DirtyMapEntry { map, key } = self;
        // The caller receives a mutable reference, so the key may be mutated
        // even on the occupied path: mark it dirty unconditionally.
        map.removed.remove(&key);
        map.dirty.insert(key.clone());
        note_state_mutation();
        if !map.inner.contains_key(&key) {
            map.inner.insert(key.clone(), make());
        }
        map.inner.get_mut(&key).expect("entry was just inserted")
    }

    fn or_insert(self, value: V) -> &'a mut V {
        self.or_insert_with(|| value)
    }

    fn or_default(self) -> &'a mut V
    where
        V: Default,
    {
        self.or_insert_with(V::default)
    }
}

impl<K, V> Default for DirtyMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Clone, V: Clone> Clone for DirtyMap<K, V> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            dirty: HashSet::new(),
            removed: HashSet::new(),
        }
    }
}

impl<K, V> Deref for DirtyMap<K, V> {
    type Target = HashMap<K, V>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<K, V> IntoIterator for DirtyMap<K, V> {
    type Item = (K, V);
    type IntoIter = std::collections::hash_map::IntoIter<K, V>;

    fn into_iter(self) -> Self::IntoIter {
        self.inner.into_iter()
    }
}

impl<'a, K, V> IntoIterator for &'a DirtyMap<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = std::collections::hash_map::Iter<'a, K, V>;

    fn into_iter(self) -> Self::IntoIter {
        self.inner.iter()
    }
}

impl<K: Serialize + Eq + std::hash::Hash, V: Serialize> Serialize for DirtyMap<K, V> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.inner.serialize(serializer)
    }
}

impl<'de, K: Deserialize<'de> + Eq + std::hash::Hash, V: Deserialize<'de>> Deserialize<'de>
    for DirtyMap<K, V>
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let inner = HashMap::<K, V>::deserialize(deserializer)?;
        Ok(Self::from_inner(inner))
    }
}

/// A `HashSet` that remembers which members changed since the last durable
/// flush, mirroring [`DirtyMap`] for set-valued state such as provisioned users
/// and the undo-delete set.
struct DirtySet<T> {
    inner: HashSet<T>,
    dirty: HashSet<T>,
    removed: HashSet<T>,
}

impl<T> DirtySet<T> {
    fn new() -> Self {
        Self {
            inner: HashSet::new(),
            dirty: HashSet::new(),
            removed: HashSet::new(),
        }
    }

    /// Build a clean set around an existing plain set (used when loading).
    fn from_inner(inner: HashSet<T>) -> Self {
        Self {
            inner,
            dirty: HashSet::new(),
            removed: HashSet::new(),
        }
    }

    fn dirty_keys(&self) -> &HashSet<T> {
        &self.dirty
    }

    fn removed_keys(&self) -> &HashSet<T> {
        &self.removed
    }

    #[allow(dead_code)]
    fn take_dirty(&mut self) -> HashSet<T> {
        std::mem::take(&mut self.dirty)
    }

    #[allow(dead_code)]
    fn take_removed(&mut self) -> HashSet<T> {
        std::mem::take(&mut self.removed)
    }

    /// Forget all tracking after a successful commit.
    fn clear_tracking(&mut self) {
        self.dirty.clear();
        self.removed.clear();
    }

    fn clone_inner(&self) -> HashSet<T>
    where
        T: Clone,
    {
        self.inner.clone()
    }
}

impl<T> DirtySet<T>
where
    T: Eq + std::hash::Hash + Clone,
{
    fn insert(&mut self, value: T) -> bool {
        self.removed.remove(&value);
        self.dirty.insert(value.clone());
        note_state_mutation();
        self.inner.insert(value)
    }

    fn remove<Q>(&mut self, value: &Q) -> bool
    where
        T: std::borrow::Borrow<Q> + Clone,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        let removed = self.inner.get(value).cloned();
        let old = self.inner.remove(value);
        if let Some(removed) = removed {
            self.dirty.remove(removed.borrow());
            self.removed.insert(removed);
            note_state_mutation();
        }
        old
    }

    /// Removing entries through `retain` queues precise deletes; surviving
    /// members are not rewritten because this operation never mutates them.
    #[allow(dead_code)]
    fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        let dropped: Vec<T> = self
            .inner
            .iter()
            .filter(|value| !keep(*value))
            .map(|value| (*value).clone())
            .collect();
        for value in dropped {
            self.inner.remove(&value);
            self.dirty.remove(&value);
            note_state_mutation();
            self.removed.insert(value);
        }
    }

    /// Mark every loaded member for a full rewrite (startup migration or a
    /// format transition). Pending removals stay queued.
    fn mark_all_dirty(&mut self) {
        self.dirty.extend(self.inner.iter().cloned());
    }
}

impl<T> Default for DirtySet<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone> Clone for DirtySet<T> {
    fn clone(&self) -> Self {
        // Like `DirtyMap`, a clone is a clean read-only snapshot.
        Self::from_inner(self.inner.clone())
    }
}

impl<T> Deref for DirtySet<T> {
    type Target = HashSet<T>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<'a, T> IntoIterator for &'a DirtySet<T> {
    type Item = &'a T;
    type IntoIter = std::collections::hash_set::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.inner.iter()
    }
}

impl<T: Serialize + Eq + std::hash::Hash> Serialize for DirtySet<T> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.inner.serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de> + Eq + std::hash::Hash> Deserialize<'de> for DirtySet<T> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        // Legacy snapshots store these as JSON arrays; accept a sequence and
        // build the set from it.
        let items = Vec::<T>::deserialize(deserializer)?;
        Ok(Self::from_inner(items.into_iter().collect()))
    }
}

/// One accepted typemap change, retained for an auditable administrative trail.
#[derive(Clone, Serialize, Deserialize, Default)]
struct TypemapAudit {
    #[serde(default)]
    time: i64,
    #[serde(default)]
    user: String,
    #[serde(default)]
    previous: String,
    #[serde(default)]
    next: String,
}

/// Shared server state. File/revision, change, opened-file, per-client have and
/// every named entity map/set live in normalized `metadata.db` tables; only
/// scalars and the remaining lists are persisted as one JSON row inside that
/// database (and in JSON snapshots for named checkpoints/journals).
#[derive(Serialize, Deserialize)]
struct State {
    #[serde(default)]
    clients: DirtyMap<String, String>,
    #[serde(default)]
    files: DirtyMap<String, FileRecord>,
    #[serde(default)]
    changes: DirtyMap<u32, ChangeRecord>,
    #[serde(default)]
    opened: DirtyMap<String, OpenedFile>,
    #[serde(default)]
    have: DirtyMap<String, String>, // have_key(client, depot) -> local path
    #[serde(default)]
    have_rev: DirtyMap<String, u32>, // have_key(client, depot) -> synced revision
    #[serde(default)]
    resolves: DirtyMap<String, ResolveRecord>, // have_key(client, depot) -> conflict
    #[serde(default)]
    users: DirtyMap<String, String>, // user name -> email
    #[serde(default)]
    provisioned_users: DirtySet<String>, // created via `p4 user -i` or env super
    #[serde(default)]
    counters: DirtyMap<String, String>,
    #[serde(default)]
    passwords: DirtyMap<String, String>, // user name -> hashed password
    #[serde(default)]
    labels: DirtyMap<String, Vec<String>>, // label name -> depot files
    #[serde(default)]
    jobs: DirtyMap<String, JobRecord>,
    #[serde(default)]
    fixes: DirtyMap<String, Vec<FixRecord>>, // job name -> fixes
    #[serde(default)]
    branches: DirtyMap<String, BranchRecord>,
    #[serde(default)]
    label_specs: DirtyMap<String, LabelRecord>,
    #[serde(default)]
    user_specs: DirtyMap<String, UserRecord>,
    #[serde(default)]
    groups: DirtyMap<String, GroupRecord>,
    #[serde(default)]
    protects: String,
    #[serde(default)]
    protects_seeded: bool,
    #[serde(default)]
    config: DirtyMap<String, String>,
    #[serde(default)]
    tickets: DirtyMap<String, String>,
    // Retained only for on-disk state compatibility. Authentication derives the
    // expected response from the ticket and the challenge sent on this
    // connection; it no longer trusts a response recorded at login.
    #[serde(default)]
    ticket_checks: DirtyMap<String, String>,
    #[serde(default)]
    ticket_expiry: DirtyMap<String, i64>, // user -> unix expiry
    #[serde(default)]
    depots: DirtyMap<String, DepotRecord>,
    #[serde(default)]
    streams: DirtyMap<String, StreamRecord>,
    #[serde(default)]
    servers: DirtyMap<String, ServerRecord>,
    /// First local account that becomes super on an unsecured fresh server.
    #[serde(default)]
    bootstrap_super: Option<String>,
    #[serde(default)]
    typemap: String,
    #[serde(default)]
    typemap_history: Vec<TypemapAudit>,
    #[serde(default)]
    triggers: String,
    #[serde(default)]
    repos: DirtyMap<String, RepoRecord>,
    #[serde(default)]
    keys: DirtyMap<String, String>,
    #[serde(default)]
    undo_content: HashMap<String, Vec<u8>>,
    #[serde(default)]
    undo_blobs: DirtyMap<String, BlobRef>,
    #[serde(default)]
    undo_delete: DirtySet<String>,
    #[serde(default)]
    label_revs: DirtyMap<String, HashMap<String, u32>>,
    #[serde(default)]
    archived_clients: DirtyMap<String, ArchivedClient>,
    #[serde(default)]
    archived_labels: DirtyMap<String, ArchivedLabel>,
    #[serde(default)]
    archived_streams: DirtyMap<String, ArchivedStream>,
    #[serde(default)]
    properties: Vec<PropRecord>,
    #[serde(default)]
    attributes: DirtyMap<String, HashMap<String, String>>, // depot -> name -> value
    #[serde(default)]
    archives: Vec<ArchiveEntry>,
    next_change: u32,
}

/// In-flight submit on a single connection.
struct Submit {
    change: u32,
    desc: String,
    files: Vec<(String, String)>, // (depot path, local path)
    current: Option<String>,       // depot path currently receiving content
    spools: HashMap<String, Spool>, // depot path -> temp upload spool
    final_fseq: Option<u32>,
    submitted: usize, // number of files the client has finished sending
    committed: bool,  // whether dm-CommitSubmit has already been applied
    reopen: bool,     // `submit -r`: reopen the files after committing
}

/// An in-progress `p4 shelve` transfer.
struct ShelveState {
    change: u32,
    files: Vec<(String, String)>, // (depot path, local path)
    current: Option<String>,
    spools: HashMap<String, Spool>,
    submitted: usize,
}

/// A finalized content body: bytes (only when small), blob id, size and p4 MD5.
/// Keeping this shape separate from `Vec<u8>` lets commit paths carry a lazy
/// blob through without materializing it.
#[derive(Clone)]
struct ContentSnapshot {
    content: Vec<u8>,
    content_id: String,
    content_size: u64,
    content_digest: String,
}

impl ContentSnapshot {
    fn empty() -> Self {
        Self {
            content: Vec::new(),
            content_id: String::new(),
            content_size: 0,
            content_digest: md5_hex(b""),
        }
    }

    fn from_parts(
        content: Vec<u8>,
        content_id: String,
        content_size: u64,
        content_digest: String,
    ) -> Self {
        let (content_size, content_digest) =
            stored_size_digest(&content, content_size, &content_digest);
        Self {
            content,
            content_id,
            content_size,
            content_digest,
        }
    }

    fn from_memory(root: &str, mut content: Vec<u8>) -> std::io::Result<Self> {
        let digest = md5_hex(&content);
        let size = content.len() as u64;
        let mut id = String::new();
        if !content.is_empty() {
            id = write_blob(root, &content)?;
        }
        if size > INLINE_CONTENT_LIMIT {
            content = Vec::new();
        }
        Ok(Self {
            content,
            content_id: id,
            content_size: size,
            content_digest: digest,
        })
    }

    fn from_blob(root: &str, blob: BlobRef) -> Self {
        let mut size = blob.content_size;
        let mut digest = blob.content_digest;
        if !blob.content_id.is_empty() {
            fill_blob_metadata(root, &blob.content_id, &mut size, &mut digest);
        }
        let _ = root;
        Self::from_parts(Vec::new(), blob.content_id, size, digest)
    }
}

static UPLOAD_LOCKS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static LOGIN_FAILURES: OnceLock<Mutex<HashMap<String, (Instant, u32)>>> = OnceLock::new();

fn login_failures() -> &'static Mutex<HashMap<String, (Instant, u32)>> {
    LOGIN_FAILURES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn login_key(user: &str, peer: Option<std::net::SocketAddr>) -> String {
    format!(
        "{user}\0{}",
        peer.map(|addr| addr.ip().to_string()).unwrap_or_default()
    )
}

/// Return the remaining backoff after repeated failures for this user/host.
fn login_backoff(user: &str, peer: Option<std::net::SocketAddr>) -> Option<u64> {
    let key = login_key(user, peer);
    let failures = login_failures().lock_ok();
    let (last, count) = failures.get(&key)?;
    if *count < 5 {
        return None;
    }
    let delay = 2u64.pow((*count - 5).min(6));
    let elapsed = last.elapsed().as_secs();
    if elapsed >= delay {
        None
    } else {
        Some(delay - elapsed)
    }
}

fn record_login_failure(user: &str, peer: Option<std::net::SocketAddr>) {
    let key = login_key(user, peer);
    let mut failures = login_failures().lock_ok();
    if failures.len() > 10_000 {
        failures.retain(|_, (last, _)| last.elapsed().as_secs() < 3600);
        if failures.len() > 10_000 {
            failures.clear();
        }
    }
    let entry = failures
        .entry(key)
        .or_insert((Instant::now(), 0));
    entry.0 = Instant::now();
    entry.1 = entry.1.saturating_add(1);
}

fn clear_login_failures(user: &str, peer: Option<std::net::SocketAddr>) {
    login_failures().lock_ok().remove(&login_key(user, peer));
}

static SPOOL_BYTES: AtomicU64 = AtomicU64::new(0);
static SPOOL_BUDGET: OnceLock<u64> = OnceLock::new();

/// Optional global in-progress upload budget (`FORCECRAFT_MAX_SPOOL_BYTES`).
/// Zero keeps the historical unlimited behaviour.
fn spool_budget() -> u64 {
    *SPOOL_BUDGET.get_or_init(|| {
        std::env::var("FORCECRAFT_MAX_SPOOL_BYTES")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0)
    })
}

fn upload_locks() -> &'static Mutex<HashSet<String>> {
    UPLOAD_LOCKS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Serializes writers for one resumable upload key. The part file is stable, so
/// two concurrent connections must not append to the same inode or publish it
/// while another writer still holds it.
struct UploadLock {
    key: String,
    armed: bool,
}

impl UploadLock {
    fn acquire(key: &str) -> std::io::Result<Self> {
        let mut held = upload_locks().lock_ok();
        if !held.insert(key.to_string()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "an upload for this file is already in progress",
            ));
        }
        Ok(Self {
            key: key.to_string(),
            armed: true,
        })
    }

    fn release(&mut self) {
        if self.armed {
            upload_locks().lock_ok().remove(&self.key);
            self.armed = false;
        }
    }
}

impl Drop for UploadLock {
    fn drop(&mut self) {
        self.release();
    }
}

#[derive(Serialize, Deserialize)]
struct UploadInfo {
    digest: String,
    #[serde(rename = "fileSize")]
    file_size: u64,
}

fn write_private_file(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(data)?;
    file.flush()
}

/// A per-file upload spool. Chunks are written straight to a temp file under
/// `<root>/tmp/` while MD5 and SHA-256 are updated incrementally; the temp file
/// is atomically renamed into the blob store at commit. Random `create` spools
/// remove their temp file on drop; persistent resumable spools keep it.
struct Spool {
    path: std::path::PathBuf,
    file: Option<File>,
    size: u64,
    md5: md5::Context,
    sha: Sha256,
    committed: bool,
    limit: u64,
    persist: bool,
    info: Option<std::path::PathBuf>,
    lock_key: Option<String>,
    accounted: bool,
}

impl Spool {
    fn create(root: &str) -> std::io::Result<Self> {
        let dir = std::path::Path::new(root).join("tmp");
        std::fs::create_dir_all(&dir)?;
        for _ in 0..8 {
            let path = dir.join(format!("spool-{}", random_hex(16)));
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file: Some(file),
                        size: 0,
                        md5: md5::Context::new(),
                        sha: Sha256::new(),
                        committed: false,
                        limit: 0,
                        persist: false,
                        info: None,
                        lock_key: None,
                        accounted: false,
                    })
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not create a unique spool file",
        ))
    }

    /// Open a resumable upload spool. The part file is stable for a
    /// `user + client + change + depot` key, so a reconnecting client can
    /// continue where the server stopped. Returns the spool and its current
    /// length (the resume offset).
    fn open_upload(
        root: &str,
        key: &str,
        digest: &str,
        file_size: u64,
        limit: u64,
        resume: bool,
    ) -> std::io::Result<(Self, u64)> {
        let mut lock = UploadLock::acquire(key)?;
        let dir = std::path::Path::new(root).join("tmp");
        std::fs::create_dir_all(&dir)?;
        let stem = format!("upload-{}", sha256_hex(key.as_bytes()));
        let path = dir.join(format!("{stem}.part"));
        let info_path = dir.join(format!("{stem}.json"));

        // Resume only when the caller supplied a digest, the sidecar matches it
        // and the file size, and a newly configured limit still allows the
        // already-received prefix. Reference clients never ask to resume.
        let mut resumable = false;
        if resume && !digest.is_empty() {
            if let Ok(bytes) = std::fs::read(&info_path) {
                if let Ok(info) = serde_json::from_slice::<UploadInfo>(&bytes) {
                    if info.digest == digest && info.file_size == file_size {
                        if let Ok(metadata) = std::fs::metadata(&path) {
                            let length = metadata.len();
                            resumable = (limit == 0 || length <= limit)
                                && length <= file_size;
                        }
                    }
                }
            }
        }

        let old_len = if resumable {
            0
        } else {
            std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0)
        };
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true);
        if !resumable {
            options.truncate(true);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        if old_len > 0 {
            let current = SPOOL_BYTES.load(Ordering::Relaxed);
            SPOOL_BYTES.fetch_sub(old_len.min(current), Ordering::Relaxed);
        }

        let (size, md5, sha) = if resumable {
            let length = file.metadata()?.len();
            file.seek(SeekFrom::Start(0))?;
            let mut md5 = md5::Context::new();
            let mut sha = Sha256::new();
            let mut buffer = vec![0u8; 64 * 1024];
            let mut read_total = 0u64;
            while read_total < length {
                let want = (length - read_total).min(buffer.len() as u64) as usize;
                let read = file.read(&mut buffer[..want])?;
                if read == 0 {
                    break;
                }
                md5.consume(&buffer[..read]);
                sha.update(&buffer[..read]);
                read_total += read as u64;
            }
            file.seek(SeekFrom::End(0))?;
            (read_total, md5, sha)
        } else {
            let bytes = serde_json::to_vec(&UploadInfo {
                digest: digest.to_string(),
                file_size,
            })
            .map_err(|error| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, error)
            })?;
            write_private_file(&info_path, &bytes)?;
            (0, md5::Context::new(), Sha256::new())
        };

        // A resumed part was already charged by the writer that created it;
        // do not double-count it.
        lock.armed = false;
        Ok((
            Self {
                path,
                file: Some(file),
                size,
                md5,
                sha,
                committed: false,
                limit,
                persist: true,
                info: Some(info_path),
                lock_key: Some(key.to_string()),
                accounted: size > 0,
            },
            size,
        ))
    }

    fn append(&mut self, data: &[u8]) -> std::io::Result<()> {
        let budget = spool_budget();
        if budget > 0
            && SPOOL_BYTES.load(Ordering::Relaxed).saturating_add(data.len() as u64) > budget
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                "server upload spool budget exhausted",
            ));
        }
        if self.limit > 0
            && self.size.saturating_add(data.len() as u64) > self.limit
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::FileTooLarge,
                format!(
                    "upload exceeds the maximum file size of {} bytes",
                    self.limit
                ),
            ));
        }
        let Some(file) = self.file.as_mut() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "spool is already finalized",
            ));
        };
        file.write_all(data)?;
        self.size += data.len() as u64;
        SPOOL_BYTES.fetch_add(data.len() as u64, Ordering::Relaxed);
        self.accounted = true;
        self.md5.consume(data);
        self.sha.update(data);
        Ok(())
    }

    fn digest_hex(&self) -> String {
        format!("{:X}", self.md5.clone().compute())
    }

    fn sha_id(&self) -> String {
        self.sha
            .clone()
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn finalize(&mut self) -> std::io::Result<()> {
        if let Some(mut file) = self.file.take() {
            file.flush()?;
            file.sync_all()?;
        }
        Ok(())
    }

    fn release_spool_bytes(&mut self) {
        if self.accounted {
            let current = SPOOL_BYTES.load(Ordering::Relaxed);
            SPOOL_BYTES.fetch_sub(self.size.min(current), Ordering::Relaxed);
            self.accounted = false;
        }
    }

    fn remove_info(&mut self) {
        if let Some(info) = self.info.take() {
            let _ = std::fs::remove_file(info);
        }
        if let Some(key) = self.lock_key.take() {
            upload_locks().lock_ok().remove(&key);
        }
        self.release_spool_bytes();
    }

    fn commit(mut self, root: &str) -> std::io::Result<ContentSnapshot> {
        if let Err(error) = self.finalize() {
            self.remove_info();
            return Err(error);
        }
        let size = self.size;
        if size == 0 {
            if let Err(error) = std::fs::remove_file(&self.path) {
                self.remove_info();
                return Err(error);
            }
            self.remove_info();
            self.committed = true;
            return Ok(ContentSnapshot::empty());
        }
        let digest = self.digest_hex();
        let id = self.sha_id();
        let Some(target) = blob_path(root, &id) else {
            self.remove_info();
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid blob id",
            ));
        };
        if target.is_file() {
            if let Err(error) = std::fs::remove_file(&self.path) {
                self.remove_info();
                return Err(error);
            }
        } else {
            if let Some(parent) = target.parent() {
                if let Err(error) = std::fs::create_dir_all(parent) {
                    self.remove_info();
                    return Err(error);
                }
            }
            match std::fs::rename(&self.path, &target) {
                Ok(()) => sync_blob_dir(&target),
                Err(error) => {
                    // A concurrent writer may have published the same blob
                    // between the existence check and the rename.
                    if target.is_file() {
                        if let Err(error) = std::fs::remove_file(&self.path) {
                            self.remove_info();
                            return Err(error);
                        }
                    } else {
                        self.remove_info();
                        return Err(error);
                    }
                }
            }
        }
        self.remove_info();
        self.committed = true;
        let _ = root;
        Ok(ContentSnapshot::from_parts(Vec::new(), id, size, digest))
    }

    fn abort(mut self) {
        drop(self.file.take());
        let _ = std::fs::remove_file(&self.path);
        self.remove_info();
        self.committed = true;
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        if !self.committed {
            drop(self.file.take());
            if !self.persist {
                let _ = std::fs::remove_file(&self.path);
            }
        }
        // A persistent part stays on disk for resume and remains charged to
        // the spool budget; commit/abort and the stale sweeper release it.
        if !self.persist {
            self.release_spool_bytes();
        }
        // The writer lock must not outlive the connection.
        if let Some(key) = self.lock_key.take() {
            upload_locks().lock_ok().remove(&key);
        }
    }
}

fn abort_spools(spools: &mut HashMap<String, Spool>) {
    for (_, spool) in spools.drain() {
        spool.abort();
    }
}

/// Get or create the spool for `depot` on this connection.
fn spool_entry<'a>(
    spools: &'a mut HashMap<String, Spool>,
    root: &str,
    depot: &str,
) -> std::io::Result<&'a mut Spool> {
    match spools.entry(depot.to_string()) {
        std::collections::hash_map::Entry::Occupied(entry) => Ok(entry.into_mut()),
        std::collections::hash_map::Entry::Vacant(entry) => {
            Ok(entry.insert(Spool::create(root)?))
        }
    }
}

/// Open the server-owned upload spool for one file. Returns the resume offset
/// and whether the caller asked to resume (and therefore expects a reply).
fn open_spool_for_upload(
    spools: &mut HashMap<String, Spool>,
    root: &str,
    user: &str,
    client: &str,
    depot: &str,
    msg: &Message,
) -> std::io::Result<(u64, bool)> {
    let resume = msg.get_str("resume").as_deref() == Some("1");
    let digest = msg.get_str("digest").unwrap_or_default();
    let file_size = msg
        .get_str("fileSize")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let limit = match metadata::effective_limits(root, user, &depot_root(depot)) {
        Ok(limits) => limits.max_file_size,
        Err(error) => {
            eprintln!(
                "forcecraft: cannot read quota limits for {depot}: {error}; \
                 continuing without a per-file limit"
            );
            0
        }
    };
    // The default submit flow allocates a new change number on every attempt,
    // so the number cannot be part of the resume key. User+client+depot is
    // stable across retries; the whole-file digest and size guard the content.
    let key = format!("{user}\x01{client}\x01{depot}");
    spools.remove(depot);
    let (spool, offset) =
        Spool::open_upload(root, &key, digest, file_size, limit, resume)?;
    spools.insert(depot.to_string(), spool);
    Ok((offset, resume))
}

/// The depot root of a depot path: `//depot/a/b` -> `//depot`. Anything that
/// is not a `//`-rooted path collapses to `//`.
fn depot_root(path: &str) -> String {
    let Some(rest) = path.strip_prefix("//") else {
        return "//".to_string();
    };
    match rest.split('/').next() {
        Some(name) if !name.is_empty() => format!("//{name}"),
        _ => "//".to_string(),
    }
}

/// The byte size of a file's head. Older/minimal records may carry content
/// without a recorded `content_size`, so fall back to the in-memory body.
fn file_head_size(record: &FileRecord) -> u64 {
    if record.content_size > 0 {
        record.content_size
    } else {
        record.content.len() as u64
    }
}

/// Current committed bytes, attributed by depot root and by head-change author.
struct UsageSnapshot {
    depot: HashMap<String, u64>,
    user: HashMap<String, u64>,
}

fn usage_snapshot(st: &State) -> UsageSnapshot {
    let mut snapshot = UsageSnapshot {
        depot: HashMap::new(),
        user: HashMap::new(),
    };
    for (depot, head) in st.files.iter() {
        let size = file_head_size(head);
        let root = depot_root(depot);
        let depot_total = snapshot.depot.entry(root).or_insert(0);
        *depot_total = (*depot_total).saturating_add(size);

        let user = st
            .changes
            .get(&head.head_change)
            .map(|change| change.user.clone())
            .unwrap_or_default();
        let user_total = snapshot.user.entry(user).or_insert(0);
        *user_total = (*user_total).saturating_add(size);
    }
    snapshot
}

/// Signed projection for one usage key. Size differences are evaluated in
/// `i128` so no combination of `u64` values can overflow; a projection never
/// goes below zero.
struct QuotaPlan {
    depot_delta: HashMap<String, i64>,
    user_delta: HashMap<String, i64>,
    max_file_size: u64,
    max_user_bytes: u64,
    max_depot_bytes: u64,
}

fn add_delta(delta: &mut HashMap<String, i64>, key: &str, amount: i128) {
    let entry = delta.entry(key.to_string()).or_insert(0);
    let value = (*entry as i128)
        .saturating_add(amount)
        .clamp(i64::MIN as i128, i64::MAX as i128);
    *entry = value as i64;
}

fn projected_usage(base: u64, delta: i64) -> i128 {
    (base as i128 + delta as i128).max(0)
}

/// Pure quota projection: check the proposed submit sizes against `limits`
/// without mutating state. Returns a submit-failure message on the first
/// violation, with max-file-size checked first, then depot totals, then user
/// totals. Accepted sizes are per depot path and already reflect add/edit/
/// delete semantics.
fn quota_violation(
    st: &State,
    submit_user: &str,
    files: &[(String, u64)],
    limits: &metadata::Limits,
) -> Option<String> {
    let snapshot = usage_snapshot(st);
    let mut plan = QuotaPlan {
        depot_delta: HashMap::new(),
        user_delta: HashMap::new(),
        max_file_size: limits.max_file_size,
        max_user_bytes: limits.max_user_bytes,
        max_depot_bytes: limits.max_depot_bytes,
    };

    let mut seen = HashSet::new();
    for (depot, new_size) in files {
        // A path should occur once; ignore repeats rather than double-counting.
        if !seen.insert(depot.as_str()) {
            continue;
        }
        let new_size = *new_size;
        if plan.max_file_size > 0 && new_size > plan.max_file_size {
            return Some(format!(
                "Submit failed: {} is {} bytes; the maximum file size is {} bytes.",
                depot, new_size, plan.max_file_size
            ));
        }

        let head = st.files.get(depot);
        let old_size = head.map(file_head_size).unwrap_or(0);
        let root = depot_root(depot);
        add_delta(
            &mut plan.depot_delta,
            &root,
            new_size as i128 - old_size as i128,
        );

        if old_size > 0 {
            let old_user = head
                .and_then(|record| st.changes.get(&record.head_change))
                .map(|change| change.user.clone())
                .unwrap_or_default();
            add_delta(&mut plan.user_delta, &old_user, -(old_size as i128));
        }
        if new_size > 0 {
            add_delta(&mut plan.user_delta, submit_user, new_size as i128);
        }
    }

    let mut roots: Vec<&String> = plan.depot_delta.keys().collect();
    roots.sort();
    for root in roots {
        if plan.max_depot_bytes == 0 {
            continue;
        }
        let delta = plan.depot_delta.get(root).copied().unwrap_or(0);
        let projected = projected_usage(snapshot.depot.get(root).copied().unwrap_or(0), delta);
        if projected > plan.max_depot_bytes as i128 {
            return Some(format!(
                "Submit failed: depot {} would use {} bytes; the quota is {} bytes.",
                root, projected, plan.max_depot_bytes
            ));
        }
    }

    let mut users: Vec<&String> = plan.user_delta.keys().collect();
    users.sort();
    for user in users {
        if plan.max_user_bytes == 0 {
            continue;
        }
        let delta = plan.user_delta.get(user).copied().unwrap_or(0);
        let projected = projected_usage(snapshot.user.get(user).copied().unwrap_or(0), delta);
        if projected > plan.max_user_bytes as i128 {
            return Some(format!(
                "Submit failed: user '{}' would use {} bytes; the quota is {} bytes.",
                user, projected, plan.max_user_bytes
            ));
        }
    }

    None
}

/// Proposed content sizes for a submit: `(depot path, new size)`. Deletes and
/// undo-deletes take zero bytes; otherwise a received spool wins, then the
/// existing head size for edits/reopens, then zero for a new add.
fn submitted_sizes(
    st: &State,
    files: &[(String, String)],
    spools: &HashMap<String, Spool>,
) -> Vec<(String, u64)> {
    let sizes: HashMap<String, u64> = spools
        .iter()
        .map(|(depot, spool)| (depot.clone(), spool.size))
        .collect();
    submitted_sizes_from(st, files, &sizes)
}

/// Like [`submitted_sizes`] but takes finalized sizes, used by the commit-time
/// quota re-check after spools have already been published.
fn submitted_sizes_from(
    st: &State,
    files: &[(String, String)],
    sizes: &HashMap<String, u64>,
) -> Vec<(String, u64)> {
    files
        .iter()
        .map(|(depot, local)| {
            let action = st
                .opened
                .get(local)
                .map(|opened| opened.action.as_str())
                .unwrap_or("add");
            let size = if action == "delete" || st.undo_delete.contains(depot) {
                0
            } else if let Some(size) = sizes.get(depot) {
                *size
            } else if action == "add" {
                0
            } else {
                st.files.get(depot).map(file_head_size).unwrap_or(0)
            };
            (depot.clone(), size)
        })
        .collect()
}

fn min_nonzero_limit(a: u64, b: u64) -> u64 {
    match (a, b) {
        (0, value) | (value, 0) => value,
        (left, right) => left.min(right),
    }
}

fn quota_limit_text(value: u64) -> String {
    if value == 0 {
        "unlimited".to_string()
    } else {
        value.to_string()
    }
}

/// Enforce quotas for a set of proposed sizes. File-size limits use the
/// strictest limit across every depot root touched by the submit; depot-byte
/// limits are evaluated per root; the user total is independent of the depot.
fn quota_for_sizes(
    root: &str,
    st: &State,
    user: &str,
    sizes: &[(String, u64)],
) -> Option<String> {
    if sizes.is_empty() {
        return None;
    }

    let mut roots: Vec<String> = Vec::new();
    for (depot, _) in sizes {
        let group = depot_root(depot);
        if !roots.contains(&group) {
            roots.push(group);
        }
    }

    let mut per_root: Vec<(String, metadata::Limits)> = Vec::with_capacity(roots.len());
    let mut strictest_file_size = 0u64;
    for depot in &roots {
        match metadata::effective_limits(root, user, depot) {
            Ok(limits) => {
                strictest_file_size =
                    min_nonzero_limit(strictest_file_size, limits.max_file_size);
                per_root.push((depot.clone(), limits));
            }
            Err(_) => {
                return Some("Submit failed: quota settings could not be read.".to_string());
            }
        }
    }

    if per_root.iter().all(|(_, limits)| {
        limits.max_file_size == 0 && limits.max_user_bytes == 0 && limits.max_depot_bytes == 0
    }) {
        return None;
    }

    // File size: apply the strictest per-depot limit to every proposed file.
    let file_limits = metadata::Limits {
        max_file_size: strictest_file_size,
        max_user_bytes: 0,
        max_depot_bytes: 0,
    };
    if let Some(message) = quota_violation(st, user, sizes, &file_limits) {
        return Some(message);
    }

    // Depot bytes: each root is projected against its own effective quota.
    for (depot, limits) in &per_root {
        let subset: Vec<(String, u64)> = sizes
            .iter()
            .filter(|(path, _)| depot_root(path).as_str() == depot.as_str())
            .cloned()
            .collect();
        let depot_limits = metadata::Limits {
            max_file_size: 0,
            max_user_bytes: 0,
            max_depot_bytes: limits.max_depot_bytes,
        };
        if let Some(message) = quota_violation(st, user, &subset, &depot_limits) {
            return Some(message);
        }
    }

    // User bytes: the user row is shared by every depot root, so use the
    // strictest effective value.
    let user_limit = per_root
        .iter()
        .map(|(_, limits)| limits.max_user_bytes)
        .fold(0u64, min_nonzero_limit);
    let user_limits = metadata::Limits {
        max_file_size: 0,
        max_user_bytes: user_limit,
        max_depot_bytes: 0,
    };
    if let Some(message) = quota_violation(st, user, sizes, &user_limits) {
        return Some(message);
    }

    None
}

fn quota_for_submit(
    root: &str,
    st: &State,
    user: &str,
    files: &[(String, String)],
    spools: &HashMap<String, Spool>,
) -> Option<String> {
    let sizes = submitted_sizes(st, files, spools);
    quota_for_sizes(root, st, user, &sizes)
}

/// Compare secrets without an early-exit timing side channel.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Fresh cryptographic randomness from the OS, with a time/pid fallback.
fn random_bytes(len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    if getrandom::getrandom(&mut buf).is_ok() {
        return buf;
    }
    // Defensive fallback only; getrandom uses the OS RNG on Linux and Windows.
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let mut seed = Vec::new();
    seed.extend_from_slice(&nanos.to_le_bytes());
    seed.extend_from_slice(&std::process::id().to_le_bytes());
    seed.extend_from_slice(&counter.to_le_bytes());
    let mut out = Vec::new();
    let mut block = 0u64;
    while out.len() < len {
        let mut h = Sha256::new();
        h.update(&seed);
        h.update(block.to_le_bytes());
        out.extend_from_slice(&h.finalize());
        block += 1;
    }
    out.truncate(len);
    out
}

fn hex_bytes(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

fn random_hex(len: usize) -> String {
    hex_bytes(&random_bytes(len))
}

const PASSWORD_ITERATIONS: u32 = 120_000;

fn stretch_password(secret: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut initial = Sha256::new();
    initial.update(salt);
    initial.update(secret);
    let mut digest = initial.finalize();
    for _ in 0..iterations {
        let mut h = Sha256::new();
        h.update(digest);
        h.update(salt);
        digest = h.finalize();
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Hash a client-supplied password value for storage at rest.
///
/// The server never needs the plaintext; the exact bytes the client sends are
/// salted and stretched with SHA-256 so a copied metadata snapshot does not disclose
/// reusable password material.
fn hash_password(secret: &str) -> String {
    let salt = random_bytes(16);
    let digest = stretch_password(secret.as_bytes(), &salt, PASSWORD_ITERATIONS);
    format!(
        "fc1${}${}${}",
        PASSWORD_ITERATIONS,
        hex_bytes(&salt),
        hex_bytes(&digest)
    )
}

fn verify_password(stored: &str, secret: &str) -> bool {
    let Some(rest) = stored.strip_prefix("fc1$") else {
        // Legacy record written before hashing: compare and upgrade on login.
        return constant_time_eq(stored.as_bytes(), secret.as_bytes());
    };
    let mut parts = rest.splitn(3, '$');
    let (Some(iterations), Some(salt), Some(hash)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let Ok(iterations) = iterations.parse::<u32>() else {
        return false;
    };
    let (Ok(salt), Ok(expected)) = (decode_hex(salt), decode_hex(hash)) else {
        return false;
    };
    let digest = stretch_password(secret.as_bytes(), &salt, iterations);
    constant_time_eq(&digest, &expected)
}

fn decode_hex(text: &str) -> Result<Vec<u8>, ()> {
    if text.len() % 2 != 0 {
        return Err(());
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks(2) {
        let hi = (pair[0] as char).to_digit(16).ok_or(())? as u8;
        let lo = (pair[1] as char).to_digit(16).ok_or(())? as u8;
        out.push(hi << 4 | lo);
    }
    Ok(out)
}

const TICKET_LIFETIME_SECS: i64 = 12 * 60 * 60;

/// Official `p4` challenge response.
///
/// Derived from the shipped 2025.2 client (`p4` SHA-256
/// `41b2d2f9fa41b2e2775471103270c59d0b098504d52abf3e3e0ce6171ecdc877`):
/// the `client-Crypto` handler (VA 0x44ca20) hashes the challenge (`token`)
/// followed by the ticket (updates at VA 0x44cd9a / 0x44cdaa), then, when the
/// negotiated API level exceeds 28 and the client knows its address
/// (VA 0x44cdc7), hashes that first digest followed by `daddr` (VA 0x44d1e0).
/// The result is uppercase hex (VA 0x44cdd8). Confirmed with gdb runtime
/// breakpoints and a fake-server oracle.
fn official_ticket_response(challenge: &str, ticket: &str, daddr: &str) -> String {
    let mut data = String::with_capacity(challenge.len() + ticket.len());
    data.push_str(challenge);
    data.push_str(ticket);
    let first = md5_hex(data.as_bytes());
    if daddr.is_empty() {
        // Older clients (API level <= 28) stop after the first digest.
        return first;
    }
    let mut bound = String::with_capacity(first.len() + daddr.len());
    bound.push_str(&first);
    bound.push_str(daddr);
    md5_hex(bound.as_bytes())
}

/// The first-stage digest, used to accept clients that skip the address step.
fn official_ticket_response_unbound(challenge: &str, ticket: &str) -> String {
    let mut data = String::with_capacity(challenge.len() + ticket.len());
    data.push_str(challenge);
    data.push_str(ticket);
    md5_hex(data.as_bytes())
}

/// `fcc`'s historical response, kept for compatibility: `MD5(ticket:challenge)`.
fn fcc_ticket_response(challenge: &str, ticket: &str) -> String {
    md5_hex(format!("{ticket}:{challenge}").as_bytes())
}

/// Validate a client's challenge response by derivation from the ticket and the
/// challenge token that was actually sent on this connection. Fail closed: no
/// ticket, an expired ticket, an empty challenge, or an empty response never
/// authenticates. A response captured under another challenge cannot match.
fn validate_ticket_response(
    state: &Arc<RwLock<State>>,
    user: &str,
    response: &str,
    challenge: &str,
    daddr: &str,
) -> bool {
    if response.is_empty() || challenge.is_empty() {
        return false;
    }
    let now = unix_now();
    let ticket = {
        let mut st = state.write_ok();
        if !st.tickets.contains_key(user) {
            return false;
        }
        let expired = match st.ticket_expiry.get(user) {
            Some(&expiry) => expiry <= now,
            None => true,
        };
        if expired {
            st.tickets.remove(user);
            st.ticket_checks.remove(user);
            st.ticket_expiry.remove(user);
            return false;
        }
        st.tickets.get(user).cloned()
    };
    let Some(ticket) = ticket else {
        return false;
    };
    let bound = official_ticket_response(challenge, &ticket, daddr);
    if constant_time_eq(bound.as_bytes(), response.as_bytes()) {
        return true;
    }
    // Accept clients that stop after the first digest (older API levels), and
    // `fcc`, which derives its response as md5(ticket:challenge).
    let unbound = official_ticket_response_unbound(challenge, &ticket);
    if constant_time_eq(unbound.as_bytes(), response.as_bytes()) {
        return true;
    }
    let legacy = fcc_ticket_response(challenge, &ticket);
    constant_time_eq(legacy.as_bytes(), response.as_bytes())
}

/// Public address advertised to clients (for reverse-proxy deployments).
fn advertised_addr(local: &Option<std::net::SocketAddr>) -> String {
    if let Ok(v) = std::env::var("FORCECRAFT_ADVERTISE_ADDR") {
        if !v.is_empty() {
            return v;
        }
    }
    local
        .map(|l| l.to_string())
        .unwrap_or_else(|| "127.0.0.1:1666".to_string())
}

/// Load a rustls server configuration from PEM cert/key files.
/// Optional client-certificate fingerprint -> user map.
///
/// Fingerprints are SHA-256 of the DER leaf certificate, with or without
/// colons. The file is checked for changes on new connections (rate limited)
/// so a revoked fingerprint can be removed without restarting the server. A
/// failed reload keeps the previous working map instead of silently disabling
/// client-certificate authentication.
struct ClientCertMap {
    path: std::path::PathBuf,
    inner: Mutex<CertMapInner>,
}

struct CertMapInner {
    map: Arc<HashMap<String, String>>,
    modified: Option<SystemTime>,
    len: u64,
    checked: Instant,
}

fn parse_client_cert_map(path: &std::path::Path) -> std::io::Result<Arc<HashMap<String, String>>> {
    let text = std::fs::read_to_string(path)?;
    let mut map = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let fingerprint = parts.next().unwrap_or("").replace(':', "").to_ascii_lowercase();
        let user = parts.next().unwrap_or("");
        if fingerprint.len() == 64 && !user.is_empty() {
            map.insert(fingerprint, user.to_string());
        }
    }
    if map.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("client certificate map {} has no valid fingerprint entries", path.display()),
        ));
    }
    Ok(Arc::new(map))
}

impl ClientCertMap {
    fn from_env() -> std::io::Result<Option<Arc<Self>>> {
        let Some(path) = std::env::var("FORCECRAFT_TLS_CLIENT_CERT_MAP")
            .ok()
            .filter(|value| !value.is_empty())
        else {
            return Ok(None);
        };
        let path = std::path::PathBuf::from(path);
        let meta = std::fs::metadata(&path)?;
        let map = parse_client_cert_map(&path)?;
        Ok(Some(Arc::new(Self {
            path,
            inner: Mutex::new(CertMapInner {
                map,
                modified: meta.modified().ok(),
                len: meta.len(),
                checked: Instant::now(),
            }),
        })))
    }

    fn current(&self) -> Arc<HashMap<String, String>> {
        let mut inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(error) => error.into_inner(),
        };
        if inner.checked.elapsed() < Duration::from_secs(5) {
            return Arc::clone(&inner.map);
        }
        inner.checked = Instant::now();
        let Ok(meta) = std::fs::metadata(&self.path) else {
            return Arc::clone(&inner.map);
        };
        let modified = meta.modified().ok();
        if modified == inner.modified && meta.len() == inner.len {
            return Arc::clone(&inner.map);
        }
        match parse_client_cert_map(&self.path) {
            Ok(map) => {
                inner.map = map;
                inner.modified = modified;
                inner.len = meta.len();
            }
            Err(error) => {
                eprintln!(
                    "forcecraft: cannot reload client certificate map {}: {error}; keeping the previous map",
                    self.path.display()
                );
            }
        }
        Arc::clone(&inner.map)
    }

    #[cfg(test)]
    fn from_env_for_test(path: &std::path::Path) -> std::io::Result<Arc<Self>> {
        let meta = std::fs::metadata(path)?;
        let map = parse_client_cert_map(path)?;
        Ok(Arc::new(Self {
            path: path.to_path_buf(),
            inner: Mutex::new(CertMapInner {
                map,
                modified: meta.modified().ok(),
                len: meta.len(),
                checked: Instant::now(),
            }),
        }))
    }

    #[cfg(test)]
    fn force_reload(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.checked = Instant::now()
                .checked_sub(Duration::from_secs(60))
                .unwrap_or_else(Instant::now);
        }
    }
}

/// Open a PEM file and keep the path in the error. `File::open` reports only
/// the OS error, which is not enough to tell an operator which file failed.
fn open_tls_pem(path: &std::path::Path) -> std::io::Result<File> {
    File::open(path).map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!("cannot open {}: {error}", path.display()),
        )
    })
}

/// Read one certificate chain and its private key from PEM files.
///
/// The files are opened fresh on every call, so callers decide when a rotation
/// is picked up. Parse failures name the file and the material that failed but
/// never echo PEM bodies or key bytes, keeping startup and connection logs free
/// of private material.
fn load_tls_material(
    cert_path: &std::path::Path,
    key_path: &std::path::Path,
) -> std::io::Result<(
    Vec<rustls::pki_types::CertificateDer<'static>>,
    rustls::pki_types::PrivateKeyDer<'static>,
)> {
    let certs = rustls_pemfile::certs(&mut BufReader::new(open_tls_pem(cert_path)?))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("invalid certificate PEM in {}", cert_path.display()),
            )
        })?;
    if certs.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("no certificates found in {}", cert_path.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(key_path) {
            if meta.permissions().mode() & 0o077 != 0 {
                eprintln!(
                    "forcecraft: warning: TLS private key {} is accessible by group/others",
                    key_path.display()
                );
            }
        }
    }
    let key = rustls_pemfile::private_key(&mut BufReader::new(open_tls_pem(key_path)?))
        .map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("invalid private key PEM in {}", key_path.display()),
            )
        })?
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("no private key found in {}", key_path.display()),
            )
        })?;
    Ok((certs, key))
}

fn load_tls_config(root: &str) -> std::io::Result<Option<Arc<rustls::ServerConfig>>> {
    let cert_env = std::env::var("FORCECRAFT_SSL_CERT").ok().filter(|v| !v.is_empty());
    let key_env = std::env::var("FORCECRAFT_SSL_KEY").ok().filter(|v| !v.is_empty());
    let requested = std::env::var("FORCECRAFT_SSL")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("ssl"))
        .unwrap_or(false)
        || cert_env.is_some()
        || key_env.is_some();
    if !requested {
        return Ok(None);
    }
    let cert_path = cert_env.unwrap_or_else(|| format!("{}/ssl-cert.pem", root));
    let key_path = key_env.unwrap_or_else(|| format!("{}/ssl-key.pem", root));

    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();

    let (certs, key) = load_tls_material(
        std::path::Path::new(&cert_path),
        std::path::Path::new(&key_path),
    )?;
    let client_ca = std::env::var("FORCECRAFT_TLS_CLIENT_CA")
        .ok()
        .filter(|value| !value.is_empty());
    let builder = rustls::ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS12]);
    let config = if let Some(ca_path) = client_ca {
        let cas = rustls_pemfile::certs(&mut BufReader::new(open_tls_pem(
            std::path::Path::new(&ca_path),
        )?))
        .collect::<Result<Vec<_>, _>>()?;
        let mut roots = rustls::RootCertStore::empty();
        for cert in cas {
            roots.add(cert).map_err(|error| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, error)
            })?;
        }
        let verifier = rustls::server::WebPkiClientVerifier::builder(Arc::new(roots))
            .build()
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        builder
            .with_client_cert_verifier(verifier)
            .with_single_cert(certs, key)
    } else {
        builder
            .with_no_client_auth()
            .with_single_cert(certs, key)
    }
    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    eprintln!("forcecraft: TLS enabled (cert {cert_path}, key {key_path})");
    Ok(Some(Arc::new(config)))
}

fn main() -> std::io::Result<()> {
    #[cfg(windows)]
    if std::env::args().any(|argument| argument == "--service") {
        return windows_service_mode::run().map_err(|error| {
            std::io::Error::new(std::io::ErrorKind::Other, error.to_string())
        });
    }
    run_server()
}

#[cfg(windows)]
mod windows_service_mode {
    use super::run_server;
    use std::ffi::OsString;
    use std::sync::mpsc;
    use std::time::Duration;
    use windows_service::define_windows_service;
    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};

    define_windows_service!(ffi_service_main, service_main);

    fn service_name() -> String {
        std::env::var("FORCECRAFT_SERVICE_NAME").unwrap_or_else(|_| "ForceCraft".to_string())
    }

    pub fn run() -> windows_service::Result<()> {
        let name = service_name();
        windows_service::service_dispatcher::start(name.as_str(), ffi_service_main)
    }

    fn status(state: ServiceState, exit_code: u32) -> ServiceStatus {
        ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: ServiceControlAccept::STOP,
            exit_code: ServiceExitCode::Win32(exit_code),
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        }
    }

    fn service_main(_arguments: Vec<OsString>) {
        let _ = run_service();
    }

    fn run_service() -> windows_service::Result<()> {
        let (stop_tx, stop_rx) = mpsc::channel();
        let handler = move |event| -> ServiceControlHandlerResult {
            match event {
                ServiceControl::Stop => {
                    let _ = stop_tx.send(());
                    ServiceControlHandlerResult::NoError
                }
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                _ => ServiceControlHandlerResult::NotImplemented,
            }
        };
        let name = service_name();
        let status_handle = service_control_handler::register(name.as_str(), handler)?;
        status_handle.set_service_status(status(ServiceState::Running, 0))?;

        let server = std::thread::spawn(|| {
            if let Err(error) = run_server() {
                eprintln!("forcecraft: server stopped: {error}");
            }
        });

        loop {
            match stop_rx.recv_timeout(Duration::from_secs(1)) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if server.is_finished() {
                        status_handle.set_service_status(status(ServiceState::Stopped, 1))?;
                        return Ok(());
                    }
                }
            }
        }
        status_handle.set_service_status(status(ServiceState::StopPending, 0))?;
        status_handle.set_service_status(status(ServiceState::Stopped, 0))?;
        Ok(())
    }
}

fn run_server() -> std::io::Result<()> {
    let port = std::env::var("FORCECRAFT_PORT").unwrap_or_else(|_| "1666".to_string());
    let root = std::env::var("FORCECRAFT_ROOT").unwrap_or_else(|_| "/tmp/forcecraft-root".to_string());

    let bind_addr = std::env::var("FORCECRAFT_BIND").unwrap_or_else(|_| "127.0.0.1".to_string());
    // A replica may answer reads from its local snapshot but must never make a
    // write or lock decision locally; the commit server owns those.
    let replica = std::env::var("FORCECRAFT_REPLICA")
        .or_else(|_| std::env::var("FORCECRAFT_READ_ONLY"))
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let listener = TcpListener::bind((bind_addr.as_str(), port.parse::<u16>().unwrap_or(1666)))?;
    let tls_config = load_tls_config(&root)?;
    set_blob_root(&root);
    clean_stale_spools(&root);
    let metadata_flags = metadata::Flags::from_env();
    metadata_flags.log();
    if metadata_flags.stats_secs > 0 {
        let secs = metadata_flags.stats_secs;
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(secs));
            println!("forcecraft: metadata stats {}", metadata::metrics().snapshot());
        });
    }
    eprintln!(
        "forcecraft: listening on {}:{} (root {}{}{})",
        bind_addr,
        port,
        root,
        if tls_config.is_some() { ", TLS" } else { "" },
        if replica { ", read-only replica" } else { "" }
    );
    if replica {
        eprintln!(
            "forcecraft: replica mode: writes and lock decisions are rejected; \
             route them to the commit server (for example through forcecraft-broker)"
        );
    }

    // Shared state, loaded from disk if a previous run left one.
    let state: Arc<RwLock<State>> = Arc::new(RwLock::new(load_state(&root)));
    {
        let st = state.read_ok();
        let env_super = std::env::var("FORCECRAFT_SUPERUSER")
            .map(|value| !value.is_empty())
            .unwrap_or(false);
        if st.protects.trim().is_empty()
            && !st.users.is_empty()
            && !st.protects_seeded
            && !env_super
        {
            eprintln!(
                "forcecraft: warning: the protections table is empty with existing users \
                 and no super user is configured; set FORCECRAFT_SUPERUSER or install a \
                 protections table for administrative access."
            );
        }
    }

    // A long-lived workspace (for example the GUI) can keep one connection open
    // for hours. Persist shortly after every mutating command instead of only
    // when the connection closes; the final save at connection end remains.
    // Concurrent releases share one SQLite commit (see `persist_writer_loop`).
    let (persist_tx, _persist_batches) = spawn_persist_writer(root.clone(), Arc::clone(&state));
    // Deployment warnings: both of these are reference-compatible defaults that
    // are unsafe on a reachable interface.
    let loopback = bind_addr == "127.0.0.1"
        || bind_addr == "::1"
        || bind_addr == "localhost"
        || bind_addr.starts_with("127.");
    if !loopback {
        let superuser_set = std::env::var("FORCECRAFT_SUPERUSER")
            .map(|v| !v.is_empty())
            .unwrap_or(false);
        if !superuser_set {
            eprintln!(
                "forcecraft: warning: no FORCECRAFT_SUPERUSER is set; the first client to \
                 connect seeds the default protection table and becomes super. Set it before \
                 exposing this server."
            );
        }
        let security = {
            let st = state.read_ok();
            configured_security(&st)
        };
        if security >= 1 {
            let st = state.read_ok();
            let setinitial = !matches!(
                st.config.get("dm.user.setinitialpasswd").map(|v| v.as_str()),
                Some("0") | Some("false")
            );
            let missing: Vec<&String> = st
                .users
                .keys()
                .filter(|u| !st.passwords.contains_key(*u))
                .collect();
            if !missing.is_empty() {
                let sample: Vec<&str> = missing.iter().take(5).map(|u| u.as_str()).collect();
                if setinitial {
                    eprintln!(
                        "forcecraft: warning: {} user(s) have no password ({}); at security>={} \
                         any client can claim such an account and set its initial password. \
                         Set passwords now, or set dm.user.setinitialpasswd=0.",
                        missing.len(),
                        sample.join(", "),
                        security
                    );
                } else {
                    eprintln!(
                        "forcecraft: warning: {} user(s) have no password ({}) and \
                         dm.user.setinitialpasswd=0; they cannot authenticate until an \
                         administrator sets a password.",
                        missing.len(),
                        sample.join(", "),
                    );
                }
            }
        }
        if security == 0 {
            eprintln!(
                "forcecraft: warning: security=0 lets clients claim any user name. Set \
                 'p4 configure set security=2' (or the fcc equivalent) for authenticated access."
            );
        }
        if tls_config.is_none() {
            eprintln!(
                "forcecraft: warning: serving plain TCP on {bind_addr}; use TLS for any \
                 non-loopback deployment."
            );
        }
    }
    // Release abandoned persistent parts even when no submit/shelve arrives.
    {
        let root = root.clone();
        let _ = std::thread::Builder::new()
            .name("forcecraft-spool-sweep".to_string())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_secs(3600));
                prune_stale_uploads(&root, Duration::from_secs(24 * 60 * 60));
            });
    }
    let client_cert_map = ClientCertMap::from_env()?;
    let monitors: Arc<Mutex<Vec<MonProc>>> = Arc::new(Mutex::new(Vec::new()));
    let max_connections: usize = std::env::var("FORCECRAFT_MAX_CONNECTIONS")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > 0)
        .unwrap_or(4096);
    let active_connections = Arc::new(AtomicUsize::new(0));
    let admission = Arc::new(AdmissionStats::default());
    let _ = SERVER_START.set(Instant::now());
    let _ = SERVER_ADMISSION.set(Arc::clone(&admission));
    let _ = SERVER_ACTIVE.set(Arc::clone(&active_connections));
    let admission_secs = admission_stats_secs();
    if admission_secs > 0 {
        let stats = Arc::clone(&admission);
        let active = Arc::clone(&active_connections);
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(admission_secs));
            println!(
                "forcecraft: admission stats {}",
                stats.snapshot(active.load(Ordering::Relaxed))
            );
        });
    }
    let ip_limiter = forcecraft::limits::IpLimiter::from_env();
    let mut conn_seq: u32 = 0;

    for conn in listener.incoming() {
        match conn {
            Ok(stream) => {
                // Interactive commands exchange several small frames per
                // request; Nagle plus delayed ACK can add ~40 ms per command.
                let _ = stream.set_nodelay(true);
                let peer = stream.peer_addr().ok();
                let local = stream.local_addr().ok();
                let root = root.clone();
                let state = Arc::clone(&state);
                let monitors = Arc::clone(&monitors);
                let persist = persist_tx.clone();
                let cert_map = client_cert_map.clone();
                let admission = Arc::clone(&admission);
                let Some(guard) = acquire_connection(&active_connections, max_connections)
                else {
                    admission.rejected_global.fetch_add(1, Ordering::Relaxed);
                    eprintln!(
                        "forcecraft: connection limit {} reached; rejecting {:?}",
                        max_connections, peer
                    );
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                    continue;
                };
                let ip_guard = peer.and_then(|addr| ip_limiter.acquire(addr.ip()));
                if peer.is_some() && ip_guard.is_none() {
                    admission.rejected_per_ip.fetch_add(1, Ordering::Relaxed);
                    eprintln!(
                        "forcecraft: per-IP connection limit {} reached; rejecting {:?}",
                        ip_limiter.limit(),
                        peer
                    );
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                    continue;
                }
                admission.accepted.fetch_add(1, Ordering::Relaxed);
                conn_seq = conn_seq.wrapping_add(1);
                let conn_id = std::process::id().wrapping_add(conn_seq);
                match tls_config.clone() {
                    Some(config) => match rustls::ServerConnection::new(config) {
                        Ok(conn) => {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
                            let tls_stream = rustls::StreamOwned::new(conn, stream);
                            let _ = std::thread::Builder::new()
                                .name("forcecraft-conn".to_string())
                                .stack_size(1024 * 1024)
                                .spawn(move || {
                                    let _guard = guard;
                                    let _ip_guard = ip_guard;
                                    if let Err(e) = handle_client(
                                        tls_stream, peer, local, &root, &state, &monitors,
                                        conn_id, &persist, replica, cert_map, &admission,
                                    ) {
                                        if !is_disconnect_error(&e) {
                                            eprintln!("forcecraft: connection error: {e}");
                                        }
                                    }
                                });
                        }
                        Err(e) => {
                            admission.tls_failures.fetch_add(1, Ordering::Relaxed);
                            eprintln!("forcecraft: TLS setup error: {e}");
                        }
                    },
                    None => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
                        let _ = std::thread::Builder::new()
                            .name("forcecraft-conn".to_string())
                            .stack_size(1024 * 1024)
                            .spawn(move || {
                                let _guard = guard;
                                let _ip_guard = ip_guard;
                                if let Err(e) = handle_client(
                                    stream, peer, local, &root, &state, &monitors, conn_id,
                                    &persist, replica, cert_map, &admission,
                                ) {
                                    if !is_disconnect_error(&e) {
                                        eprintln!("forcecraft: connection error: {e}");
                                    }
                                }
                            });
                    }
                }
            }
            Err(e) => eprintln!("forcecraft: accept error: {e}"),
        }
    }
    Ok(())
}

/// The initial server state.
fn default_state() -> State {
    let mut counters = DirtyMap::new();
    counters.insert("maxCommitChange".to_string(), "0".to_string());
    // Server-internal counters exposed by the reference server.
    counters.insert("graphDepotRefcountState".to_string(), "0".to_string());
    counters.insert("upgrade".to_string(), "58".to_string());
    State {
        clients: DirtyMap::new(),
        files: DirtyMap::new(),
        changes: DirtyMap::new(),
        opened: DirtyMap::new(),
        have: DirtyMap::new(),
        have_rev: DirtyMap::new(),
        resolves: DirtyMap::new(),
        users: DirtyMap::new(),
        provisioned_users: DirtySet::new(),
        counters,
        passwords: DirtyMap::new(),
        labels: DirtyMap::new(),
        jobs: DirtyMap::new(),
        fixes: DirtyMap::new(),
        branches: DirtyMap::new(),
        label_specs: DirtyMap::new(),
        user_specs: DirtyMap::new(),
        groups: DirtyMap::new(),
        protects: String::new(),
        protects_seeded: false,
        config: DirtyMap::new(),
        tickets: DirtyMap::new(),
        ticket_checks: DirtyMap::new(),
        ticket_expiry: DirtyMap::new(),
        depots: DirtyMap::new(),
        streams: DirtyMap::new(),
        servers: DirtyMap::new(),
        bootstrap_super: None,
        typemap: String::new(),
        typemap_history: Vec::new(),
        triggers: String::new(),
        repos: DirtyMap::new(),
        keys: DirtyMap::new(),
        undo_content: HashMap::new(),
        undo_blobs: DirtyMap::new(),
        undo_delete: DirtySet::new(),
        label_revs: DirtyMap::new(),
        archived_clients: DirtyMap::new(),
        archived_labels: DirtyMap::new(),
        archived_streams: DirtyMap::new(),
        properties: Vec::new(),
        attributes: DirtyMap::new(),
        archives: Vec::new(),
        next_change: 1,
    }
}

fn sha256_hex(data: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(data);
    hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Blob root for helper functions that have no convenient state/root argument.
/// Startup sets this once; tests use the explicit-root helpers instead.
static BLOB_ROOT: OnceLock<String> = OnceLock::new();

fn set_blob_root(root: &str) {
    let _ = BLOB_ROOT.set(root.to_string());
}

fn global_blob_root() -> Option<&'static str> {
    BLOB_ROOT.get().map(String::as_str)
}

/// Streaming MD5 of a file: never loads the whole body.
fn md5_file_hex(path: &std::path::Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut context = md5::Context::new();
    let mut buffer = vec![0u8; TRANSFER_CHUNK];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        context.consume(&buffer[..read]);
    }
    Ok(format!("{:X}", context.compute()))
}

/// Size/digest for a record, preferring stored metadata for lazy bodies and
/// falling back to in-memory content for legacy records.
fn stored_size_digest(content: &[u8], size: u64, digest: &str) -> (u64, String) {
    if !content.is_empty() {
        (content.len() as u64, md5_hex(content))
    } else if size > 0 || !digest.is_empty() {
        (size, digest.to_string())
    } else {
        (0, md5_hex(b""))
    }
}

/// Fill missing size/digest metadata from the blob itself. The digest is
/// streamed, so a lazy large blob is never materialized.
fn fill_blob_metadata(root: &str, id: &str, size: &mut u64, digest: &mut String) {
    if *size > 0 && !digest.is_empty() {
        return;
    }
    let Some(path) = blob_path(root, id) else { return };
    let Ok(metadata) = std::fs::metadata(&path) else { return };
    if *size == 0 {
        *size = metadata.len();
    }
    if digest.is_empty() {
        if let Ok(value) = md5_file_hex(&path) {
            *digest = value;
        }
    }
}

/// Remove spool files left behind by an unclean shutdown. Live connections
/// clean their own spools through `Drop`; persistent uploads are removed here
/// too because no connection can resume them across a restart.
fn clean_stale_spools(root: &str) {
    let dir = std::path::Path::new(root).join("tmp");
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("spool-")
            || (name.starts_with("upload-")
                && (name.ends_with(".part") || name.ends_with(".json")))
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Remove abandoned resumable uploads older than `max_age`. Called once per
/// submit/shelve command, not per chunk.
fn prune_stale_uploads(root: &str, max_age: Duration) {
    let dir = std::path::Path::new(root).join("tmp");
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("upload-")
            || !(name.ends_with(".part") || name.ends_with(".json"))
        {
            continue;
        }
        let Ok(metadata) = entry.metadata() else { continue };
        let Ok(modified) = metadata.modified() else { continue };
        let Ok(age) = SystemTime::now().duration_since(modified) else {
            continue;
        };
        if age > max_age {
            if name.ends_with(".part") {
                let current = SPOOL_BYTES.load(Ordering::Relaxed);
                SPOOL_BYTES.fetch_sub(metadata.len().min(current), Ordering::Relaxed);
            }
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn blob_path(root: &str, id: &str) -> Option<std::path::PathBuf> {
    if id.len() != 64 || !id.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    Some(
        std::path::Path::new(root)
            .join("blobs")
            .join(&id[0..2])
            .join(&id[2..4])
            .join(id),
    )
}

fn sync_blob_dir(path: &std::path::Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
    }
}

/// Store bytes in the content-addressed blob store; returns the SHA-256 id.
fn write_blob(root: &str, data: &[u8]) -> std::io::Result<String> {
    let id = sha256_hex(data);
    let Some(path) = blob_path(root, &id) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid blob id",
        ));
    };
    if path.is_file() {
        return Ok(id);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", new_token()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, &path)?;
    sync_blob_dir(&path);
    Ok(id)
}

struct CachedBody {
    data: Arc<Vec<u8>>,
    tick: u64,
}

/// A byte-bounded LRU over immutable blob bodies. Blobs are content-addressed,
/// so entries never need invalidation. The cache keeps repeated small reads
/// (describe, diff, grep, text print) off the filesystem without reintroducing
/// the unbounded startup hydration.
struct ContentCache {
    map: HashMap<String, CachedBody>,
    order: VecDeque<(u64, String)>,
    bytes: usize,
    tick: u64,
    max_bytes: usize,
    max_entries: usize,
    max_entry_bytes: usize,
}

impl ContentCache {
    fn new() -> Self {
        let env_usize = |name: &str, default: usize| {
            std::env::var(name)
                .ok()
                .and_then(|value| value.parse::<usize>().ok())
                .filter(|value| *value > 0)
                .unwrap_or(default)
        };
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            tick: 0,
            max_bytes: env_usize("FORCECRAFT_CONTENT_CACHE_BYTES", DEFAULT_CONTENT_CACHE_BYTES),
            max_entries: env_usize(
                "FORCECRAFT_CONTENT_CACHE_ENTRIES",
                DEFAULT_CONTENT_CACHE_ENTRIES,
            ),
            max_entry_bytes: env_usize(
                "FORCECRAFT_CONTENT_CACHE_ENTRY_BYTES",
                DEFAULT_CONTENT_CACHE_ENTRY_BYTES,
            ),
        }
    }

    fn get(&mut self, id: &str) -> Option<Arc<Vec<u8>>> {
        self.tick += 1;
        let tick = self.tick;
        if let Some(entry) = self.map.get_mut(id) {
            entry.tick = tick;
            let data = Arc::clone(&entry.data);
            self.order.push_back((tick, id.to_string()));
            self.compact_order();
            return Some(data);
        }
        None
    }

    fn put(&mut self, id: &str, data: &[u8]) {
        if data.len() > self.max_entry_bytes || self.map.contains_key(id) {
            return;
        }
        self.tick += 1;
        let tick = self.tick;
        self.bytes = self.bytes.saturating_add(data.len());
        self.map.insert(
            id.to_string(),
            CachedBody {
                data: Arc::new(data.to_vec()),
                tick,
            },
        );
        self.order.push_back((tick, id.to_string()));
        self.evict();
    }

    fn evict(&mut self) {
        while self.bytes > self.max_bytes || self.map.len() > self.max_entries {
            let Some((tick, id)) = self.order.pop_front() else {
                break;
            };
            let current = self.map.get(&id).map(|entry| entry.tick == tick).unwrap_or(false);
            if current {
                if let Some(entry) = self.map.remove(&id) {
                    self.bytes = self.bytes.saturating_sub(entry.data.len());
                }
            }
        }
        self.compact_order();
    }

    /// Order entries only exist to find the least-recently-used key; reads add
    /// duplicates, so periodically rebuild from the live map.
    fn compact_order(&mut self) {
        let limit = self.map.len().saturating_mul(4).max(1024);
        if self.order.len() <= limit {
            return;
        }
        let mut live: Vec<(u64, String)> = self
            .map
            .iter()
            .map(|(id, entry)| (entry.tick, id.clone()))
            .collect();
        live.sort_by_key(|(tick, _)| *tick);
        self.order = live.into();
    }
}

static CONTENT_CACHE: OnceLock<Mutex<ContentCache>> = OnceLock::new();

fn content_cache() -> &'static Mutex<ContentCache> {
    CONTENT_CACHE.get_or_init(|| Mutex::new(ContentCache::new()))
}

fn read_blob(root: &str, id: &str) -> std::io::Result<Vec<u8>> {
    let Some(path) = blob_path(root, id) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid blob id",
        ));
    };
    {
        let mut cache = content_cache()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(data) = cache.get(id) {
            return Ok((*data).clone());
        }
    }
    let data = std::fs::read(path)?;
    let mut cache = content_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    cache.put(id, &data);
    Ok(data)
}

/// Move an in-memory body into the blob store (when present) and keep the
/// size/digest metadata current. Lazy bodies keep the metadata they already
/// have; missing metadata for a lazy body is filled from the blob.
fn store_content_blob(
    root: &str,
    content: &mut Vec<u8>,
    content_id: &mut String,
    content_size: &mut u64,
    content_digest: &mut String,
) -> std::io::Result<()> {
    if !content.is_empty() {
        if content_id.is_empty()
            || !blob_path(root, content_id)
                .map(|path| path.is_file())
                .unwrap_or(false)
        {
            *content_id = write_blob(root, content)?;
        }
        *content_size = content.len() as u64;
        *content_digest = md5_hex(content);
        return Ok(());
    }
    if !content_id.is_empty() {
        fill_blob_metadata(root, content_id, content_size, content_digest);
    }
    Ok(())
}

/// Move all in-memory revision/shelf/archive bodies into the blob store. The
/// serialized state keeps only content ids, sizes and digests, so snapshots and
/// steady-state memory no longer grow with depot bytes.
fn store_blobs(root: &str, state: &mut State) -> std::io::Result<()> {
    for file in state.files.values_mut_untracked() {
        for revision in &mut file.revisions {
            store_content_blob(
                root,
                &mut revision.content,
                &mut revision.content_id,
                &mut revision.content_size,
                &mut revision.content_digest,
            )?;
        }
        store_content_blob(
            root,
            &mut file.content,
            &mut file.content_id,
            &mut file.content_size,
            &mut file.content_digest,
        )?;
    }
    for change in state.changes.values_mut_untracked() {
        for shelved in &mut change.shelved {
            store_content_blob(
                root,
                &mut shelved.content,
                &mut shelved.content_id,
                &mut shelved.content_size,
                &mut shelved.content_digest,
            )?;
        }
    }
    for archive in &mut state.archives {
        store_content_blob(
            root,
            &mut archive.content,
            &mut archive.content_id,
            &mut archive.content_size,
            &mut archive.content_digest,
        )?;
    }
    // Migrate the legacy in-memory undo buffer to blob references. This also
    // keeps large undo bodies out of JSON snapshots on the next save.
    let legacy = std::mem::take(&mut state.undo_content);
    for (depot, mut content) in legacy {
        if content.is_empty() {
            continue;
        }
        let mut id = String::new();
        let mut size = 0u64;
        let mut digest = String::new();
        store_content_blob(root, &mut content, &mut id, &mut size, &mut digest)?;
        state.undo_blobs.entry(depot).or_insert(BlobRef {
            content_id: id,
            content_size: size,
            content_digest: digest,
        });
    }
    // Fill derived size/digest metadata from the blob without rewriting every
    // undo row: only records whose metadata actually changes are marked dirty.
    let undo_keys: Vec<String> = state.undo_blobs.keys().cloned().collect();
    for key in undo_keys {
        let Some(blob) = state.undo_blobs.get(&key) else {
            continue;
        };
        if blob.content_id.is_empty() {
            continue;
        }
        let mut size = blob.content_size;
        let mut digest = blob.content_digest.clone();
        fill_blob_metadata(root, &blob.content_id, &mut size, &mut digest);
        if size != blob.content_size || digest != blob.content_digest {
            if let Some(blob) = state.undo_blobs.get_mut(&key) {
                blob.content_size = size;
                blob.content_digest = digest;
            }
        }
    }
    Ok(())
}

/// Save-path variant of `store_blobs`: only dirty files/changes can have new
/// inline bodies. Archives and undo migration remain small and are handled
/// wholesale.
fn store_blobs_dirty(root: &str, state: &mut State) -> std::io::Result<()> {
    let file_keys: Vec<String> = state.files.dirty_keys().iter().cloned().collect();
    for key in file_keys {
        let Some(file) = state.files.get_mut(&key) else { continue };
        for revision in &mut file.revisions {
            store_content_blob(
                root,
                &mut revision.content,
                &mut revision.content_id,
                &mut revision.content_size,
                &mut revision.content_digest,
            )?;
        }
        store_content_blob(
            root,
            &mut file.content,
            &mut file.content_id,
            &mut file.content_size,
            &mut file.content_digest,
        )?;
    }
    let change_keys: Vec<u32> = state.changes.dirty_keys().iter().cloned().collect();
    for key in change_keys {
        let Some(change) = state.changes.get_mut(&key) else { continue };
        for shelved in &mut change.shelved {
            store_content_blob(
                root,
                &mut shelved.content,
                &mut shelved.content_id,
                &mut shelved.content_size,
                &mut shelved.content_digest,
            )?;
        }
    }
    for archive in &mut state.archives {
        store_content_blob(
            root,
            &mut archive.content,
            &mut archive.content_id,
            &mut archive.content_size,
            &mut archive.content_digest,
        )?;
    }
    // Revert stores the previous body as undo content; migrate it to the blob
    // store on the next save just like the full migration path.
    let legacy = std::mem::take(&mut state.undo_content);
    for (depot, mut content) in legacy {
        if content.is_empty() {
            continue;
        }
        let mut id = String::new();
        let mut size = 0u64;
        let mut digest = String::new();
        store_content_blob(root, &mut content, &mut id, &mut size, &mut digest)?;
        state.undo_blobs.entry(depot).or_insert(BlobRef {
            content_id: id,
            content_size: size,
            content_digest: digest,
        });
    }
    let undo_keys: Vec<String> = state.undo_blobs.keys().cloned().collect();
    for key in undo_keys {
        let Some(blob) = state.undo_blobs.get(&key) else { continue };
        if blob.content_id.is_empty() {
            continue;
        }
        let mut size = blob.content_size;
        let mut digest = blob.content_digest.clone();
        fill_blob_metadata(root, &blob.content_id, &mut size, &mut digest);
        if size != blob.content_size || digest != blob.content_digest {
            if let Some(blob) = state.undo_blobs.get_mut(&key) {
                blob.content_size = size;
                blob.content_digest = digest;
            }
        }
    }
    Ok(())
}

/// Save-path variant of `trim_large_content` for dirty files/changes only.
fn trim_large_content_dirty(state: &mut State) {
    let file_keys: Vec<String> = state.files.dirty_keys().iter().cloned().collect();
    for key in file_keys {
        let Some(file) = state.files.get_mut(&key) else { continue };
        for revision in &mut file.revisions {
            if !revision.content.is_empty() && !revision.content_id.is_empty() {
                revision.content = Vec::new();
            }
        }
        if !file.content.is_empty() && !file.content_id.is_empty() {
            file.content = Vec::new();
        }
    }
    let change_keys: Vec<u32> = state.changes.dirty_keys().iter().cloned().collect();
    for key in change_keys {
        let Some(change) = state.changes.get_mut(&key) else { continue };
        for shelved in &mut change.shelved {
            if !shelved.content.is_empty() && !shelved.content_id.is_empty() {
                shelved.content = Vec::new();
            }
        }
    }
    for archive in &mut state.archives {
        if !archive.content.is_empty() && !archive.content_id.is_empty() {
            archive.content = Vec::new();
        }
    }
}

/// Drop in-memory bodies after a save. Ids, sizes and digests remain, and the
/// lazy read paths/reopen the blob (through the bounded cache) on demand.
fn trim_large_content(state: &mut State) {
    for file in state.files.values_mut_untracked() {
        for revision in &mut file.revisions {
            if !revision.content.is_empty() && !revision.content_id.is_empty() {
                revision.content = Vec::new();
            }
        }
        if !file.content.is_empty() && !file.content_id.is_empty() {
            file.content = Vec::new();
        }
    }
    for change in state.changes.values_mut_untracked() {
        for shelved in &mut change.shelved {
            if !shelved.content.is_empty() && !shelved.content_id.is_empty() {
                shelved.content = Vec::new();
            }
        }
    }
    for archive in &mut state.archives {
        if !archive.content.is_empty() && !archive.content_id.is_empty() {
            archive.content = Vec::new();
        }
    }
}

/// Load one body from its blob when it is small; otherwise keep it lazy and
/// make sure size/digest metadata is present.
fn hydrate_entry(
    root: &str,
    content: &mut Vec<u8>,
    content_id: &str,
    content_size: &mut u64,
    content_digest: &mut String,
    label: &str,
) {
    if content.is_empty() && !content_id.is_empty() {
        let Some(path) = blob_path(root, content_id) else { return };
        let Ok(metadata) = std::fs::metadata(&path) else {
            eprintln!("forcecraft: missing blob {content_id} for {label}");
            return;
        };
        if *content_size == 0 {
            *content_size = metadata.len();
        }
        if content_digest.is_empty() {
            if let Ok(value) = md5_file_hex(&path) {
                *content_digest = value;
            }
        }
        // Bodies stay lazy regardless of size. Small bodies are served through
        // the bounded read cache, so startup memory is metadata-only.
    } else if !content.is_empty() {
        *content_size = content.len() as u64;
        if content_digest.is_empty() {
            *content_digest = md5_hex(content);
        }
    }
}

/// Fill size/digest metadata for lazy revision/shelf/archive bodies after a
/// snapshot load. Bodies are never read here: small ones are served through the
/// bounded content cache when a command needs them, and legacy snapshots that
/// still contain inline content keep working.
fn hydrate_blobs(root: &str, state: &mut State) {
    for file in state.files.values_mut_untracked() {
        for revision in &mut file.revisions {
            hydrate_entry(
                root,
                &mut revision.content,
                &revision.content_id,
                &mut revision.content_size,
                &mut revision.content_digest,
                &format!("{}#{}", file.head_rev, revision.rev),
            );
        }
        hydrate_entry(
            root,
            &mut file.content,
            &file.content_id,
            &mut file.content_size,
            &mut file.content_digest,
            &format!("client_file {}", file.client_file),
        );
        if file.content.is_empty() && file.content_id.is_empty() {
            if let Some(head) = file
                .revisions
                .iter()
                .find(|revision| revision.rev == file.head_rev)
                .or_else(|| file.revisions.last())
            {
                file.content_id = head.content_id.clone();
                file.content_size = head.content_size;
                file.content_digest = head.content_digest.clone();
            }
        }
    }
    for change in state.changes.values_mut_untracked() {
        for shelved in &mut change.shelved {
            hydrate_entry(
                root,
                &mut shelved.content,
                &shelved.content_id,
                &mut shelved.content_size,
                &mut shelved.content_digest,
                &shelved.depot_file,
            );
        }
    }
    for archive in &mut state.archives {
        hydrate_entry(
            root,
            &mut archive.content,
            &archive.content_id,
            &mut archive.content_size,
            &mut archive.content_digest,
            &archive.archive_path,
        );
    }
}

/// Blob ids referenced by `state` that are absent from the local CAS.
fn missing_blobs(root: &str, state: &State) -> Vec<String> {
    blob_ids_in_state(state)
        .into_iter()
        .filter(|id| {
            blob_path(root, id)
                .map(|path| !path.is_file())
                .unwrap_or(false)
        })
        .collect()
}

fn blob_ids_in_state(state: &State) -> std::collections::BTreeSet<String> {
    let mut ids = std::collections::BTreeSet::new();
    for file in state.files.values() {
        if !file.content_id.is_empty() {
            ids.insert(file.content_id.clone());
        }
        for revision in &file.revisions {
            if !revision.content_id.is_empty() {
                ids.insert(revision.content_id.clone());
            }
        }
    }
    for change in state.changes.values() {
        for shelved in &change.shelved {
            if !shelved.content_id.is_empty() {
                ids.insert(shelved.content_id.clone());
            }
        }
    }
    for archive in &state.archives {
        if !archive.content_id.is_empty() {
            ids.insert(archive.content_id.clone());
        }
    }
    for blob in state.undo_blobs.values() {
        if !blob.content_id.is_empty() {
            ids.insert(blob.content_id.clone());
        }
    }
    ids
}

fn referenced_blob_ids(root: &str, state: &State) -> std::collections::BTreeSet<String> {
    let mut ids = blob_ids_in_state(state);
    let root_path = std::path::Path::new(root);
    // Protect the authoritative metadata store and snapshots that may still be
    // restored.
    let primary = metadata::db_path(root);
    if primary.is_file() {
        ids.extend(metadata::blob_ids_from_db(&primary));
    }
    let mut snapshots = vec![root_path.join("state.json.prev")];
    if let Ok(entries) = std::fs::read_dir(root_path) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("checkpoint.") || name == "journal" {
                snapshots.push(entry.path());
            }
        }
    }
    for path in snapshots {
        if path.extension().and_then(|e| e.to_str()) == Some("db") {
            ids.extend(metadata::blob_ids_from_db(&path));
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else { continue };
        if let Ok(snapshot) = serde_json::from_slice::<State>(&bytes) {
            ids.extend(blob_ids_in_state(&snapshot));
        }
    }
    ids
}

fn write_text_atomic(path: &std::path::Path, body: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", new_token()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    file.write_all(body.as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)?;
    sync_blob_dir(path);
    Ok(())
}

fn manifest_text(root: &str, state: &State) -> String {
    let mut lines = String::new();
    for id in referenced_blob_ids(root, state) {
        let size = blob_path(root, &id)
            .and_then(|path| std::fs::metadata(path).ok())
            .map(|meta| meta.len())
            .unwrap_or(0);
        lines.push_str(&format!("{id} {size}\n"));
    }
    lines
}

fn write_blob_manifest(root: &str, state: &State) -> std::io::Result<()> {
    let root_path = std::path::Path::new(root);
    write_text_atomic(&root_path.join("blobs.manifest"), &manifest_text(root, state))
}

fn write_named_blob_manifest(root: &str, name: &str, state: &State) -> std::io::Result<()> {
    let root_path = std::path::Path::new(root);
    write_text_atomic(
        &root_path.join(format!("{name}.blobs")),
        &manifest_text(root, state),
    )
}

fn verify_blob_manifest(root: &str, manifest: &str) -> (usize, usize, usize) {
    let (mut checked, mut missing, mut corrupt) = (0usize, 0usize, 0usize);
    for line in manifest.lines() {
        let mut parts = line.split_whitespace();
        let Some(id) = parts.next() else { continue };
        checked += 1;
        let Some(path) = blob_path(root, id) else {
            corrupt += 1;
            continue;
        };
        match std::fs::read(&path) {
            Ok(data) => {
                if sha256_hex(&data) != id {
                    corrupt += 1;
                }
            }
            Err(_) => missing += 1,
        }
    }
    (checked, missing, corrupt)
}

fn gc_unreferenced_blobs(
    root: &str,
    state: &State,
    grace_seconds: u64,
) -> std::io::Result<usize> {
    let referenced = referenced_blob_ids(root, state);
    let root_path = std::path::Path::new(root).join("blobs");
    let now = SystemTime::now();
    let mut removed = 0usize;
    let Ok(level1) = std::fs::read_dir(&root_path) else {
        return Ok(0);
    };
    for entry1 in level1.flatten() {
        if !entry1.file_type()?.is_dir() {
            continue;
        }
        let Ok(level2) = std::fs::read_dir(entry1.path()) else { continue };
        for entry2 in level2.flatten() {
            if !entry2.file_type()?.is_dir() {
                continue;
            }
            let Ok(files) = std::fs::read_dir(entry2.path()) else { continue };
            for file in files.flatten() {
                if !file.file_type()?.is_file() {
                    continue;
                }
                let id = file.file_name().to_string_lossy().into_owned();
                if referenced.contains(&id) {
                    continue;
                }
                let Ok(meta) = file.metadata() else { continue };
                let age = meta
                    .modified()
                    .ok()
                    .and_then(|modified| now.duration_since(modified).ok())
                    .map(|duration| duration.as_secs())
                    .unwrap_or(u64::MAX);
                if age >= grace_seconds {
                    std::fs::remove_file(file.path())?;
                    removed += 1;
                }
            }
        }
    }
    Ok(removed)
}

/// Queue every normalized entity for a full rewrite. Used when a whole `State`
/// arrives from serialized data (replication): the deserialized `DirtyMap`s are
/// deliberately clean, but the SQLite tables must match the incoming snapshot.
fn mark_metadata_dirty(state: &mut State) {
    state.files.mark_all_dirty();
    state.changes.mark_all_dirty();
    state.opened.mark_all_dirty();
    state.have.mark_all_dirty();
    state.have_rev.mark_all_dirty();
    state.resolves.mark_all_dirty();
    state.clients.mark_all_dirty();
    state.users.mark_all_dirty();
    state.provisioned_users.mark_all_dirty();
    state.counters.mark_all_dirty();
    state.passwords.mark_all_dirty();
    state.labels.mark_all_dirty();
    state.jobs.mark_all_dirty();
    state.fixes.mark_all_dirty();
    state.branches.mark_all_dirty();
    state.label_specs.mark_all_dirty();
    state.user_specs.mark_all_dirty();
    state.groups.mark_all_dirty();
    state.config.mark_all_dirty();
    state.tickets.mark_all_dirty();
    state.ticket_checks.mark_all_dirty();
    state.ticket_expiry.mark_all_dirty();
    state.depots.mark_all_dirty();
    state.streams.mark_all_dirty();
    state.servers.mark_all_dirty();
    state.repos.mark_all_dirty();
    state.keys.mark_all_dirty();
    state.label_revs.mark_all_dirty();
    state.archived_clients.mark_all_dirty();
    state.archived_labels.mark_all_dirty();
    state.archived_streams.mark_all_dirty();
    state.attributes.mark_all_dirty();
    state.undo_blobs.mark_all_dirty();
    state.undo_delete.mark_all_dirty();
}

/// Load persisted state, or a fresh one. The SQLite metadata store is
/// authoritative once it exists; otherwise the legacy `state.json` snapshot is
/// loaded and migrated in place (the JSON files are left as read-only backup).
fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

/// Assign a client to pre-upgrade opened records that predate the `client`
/// field. Prefer the sync `have` mapping, then a client-spec Root prefix; drop
/// records that cannot be attributed rather than leaving them world-mutable.
fn normalize_legacy_opens(st: &mut State) -> usize {
    let keys: Vec<String> = st
        .opened
        .iter()
        .filter(|(_, opened)| opened.client.is_empty())
        .map(|(key, _)| key.clone())
        .collect();
    let mut fixed = 0usize;
    let mut dropped: Vec<String> = Vec::new();
    for key in keys {
        let local = st
            .opened
            .get(&key)
            .map(|opened| opened.local_file.clone())
            .unwrap_or_else(|| key.clone());
        // Attribute deterministically: exact (client, depot) have rows first,
        // then client roots. Both candidate lists are sorted, so the same
        // record always lands on the same client regardless of map order.
        let mut have_clients: Vec<String> = st
            .have
            .iter()
            .filter(|(_, value)| value.as_str() == local.as_str())
            .filter_map(|(key, _)| key.split('\u{1}').next().map(str::to_string))
            .collect();
        have_clients.sort();
        have_clients.dedup();
        let mut root_clients: Vec<String> = st
            .clients
            .iter()
            .filter_map(|(name, spec)| {
                let root = spec_field(spec, "Root")?;
                let root = root.trim_end_matches('/');
                if !root.is_empty()
                    && (local == root || local.starts_with(&format!("{root}/")))
                {
                    Some(name.clone())
                } else {
                    None
                }
            })
            .collect();
        root_clients.sort();
        let client = if let Some(client) = have_clients.first() {
            if have_clients.len() > 1 || root_clients.len() > 1 {
                eprintln!(
                    "forcecraft: legacy open {local} has {0} have and {1} root candidates; attributing to {client}",
                    have_clients.len(),
                    root_clients.len()
                );
            }
            Some(client.clone())
        } else {
            if root_clients.len() > 1 {
                eprintln!(
                    "forcecraft: legacy open {local} matches {} client roots; attributing to {}",
                    root_clients.len(),
                    root_clients[0]
                );
            }
            root_clients.into_iter().next()
        };
        if let Some(client) = client {
            if let Some(opened) = st.opened.get_mut(&key) {
                opened.client = client;
                fixed += 1;
            }
        } else {
            st.opened.remove(&key);
            dropped.push(format!("{key} ({local})"));
        }
    }
    if fixed > 0 || !dropped.is_empty() {
        eprintln!(
            "forcecraft: normalized {fixed} legacy open(s), dropped {} unattributable open(s)",
            dropped.len()
        );
        for entry in &dropped {
            eprintln!("forcecraft: dropped unattributable legacy open {entry}");
        }
    }
    fixed + dropped.len()
}

fn load_state(root: &str) -> State {
    let metadata_present = metadata::exists(root);
    // An existing SQLite store is authoritative. Falling back to a stale JSON
    // snapshot after a transient read failure can roll back authenticated
    // state, protections, tickets and changes. Require an explicit override.
    let allow_json_fallback = env_flag("FORCECRAFT_METADATA_ALLOW_JSON_FALLBACK")
        && !env_flag("FORCECRAFT_METADATA_STRICT");
    if metadata_present {
        if let Err(error) = metadata::integrity(root) {
            if metadata::is_pristine(root) {
                // Schema created, no state written yet: a first-save crash
                // window, not corruption.
            } else if !allow_json_fallback {
                eprintln!(
                    "forcecraft: metadata.db failed integrity check: {error}; \
                     refusing to start (set FORCECRAFT_METADATA_ALLOW_JSON_FALLBACK=1 to override)"
                );
                std::process::exit(1);
            } else {
                eprintln!(
                    "forcecraft: metadata.db failed integrity check: {error}; \
                     explicit override allows state.json fallback"
                );
            }
        }
    }
    if metadata_present {
        if let Some(mut state) = metadata::load(root) {
            hydrate_blobs(root, &mut state);
            // Migrate any legacy inline bodies to the blob store and release
            // large ones before the server starts serving requests.
            if let Err(error) = store_blobs(root, &mut state) {
                eprintln!("forcecraft: failed to migrate startup state to blobs: {error}");
            }
            trim_large_content(&mut state);
            if normalize_legacy_opens(&mut state) > 0 {
                if let Err(error) = metadata::save(root, &mut state) {
                    eprintln!("forcecraft: failed to persist normalized legacy opens: {error}");
                }
            }
            let flags = metadata::Flags::from_env();
            if flags.shadow {
                metadata::shadow_compare(&state, root, flags.shadow_sample);
            }
            if flags.shadow_store {
                metadata::shadow_compare_store(&state, root, flags.shadow_store_sample);
            }
            // Run after the optional shadow comparisons so those diagnostics
            // still see the full loaded history. The flag-off path is a no-op.
            metadata::apply_lazy_revisions(&mut state, &flags);
            return state;
        }
        if metadata::is_pristine(root) {
            // The schema was created but no state was written yet (crash in the
            // first-save window). Treat it as a fresh server, not corruption.
        } else if !allow_json_fallback {
            eprintln!(
                "forcecraft: metadata.db could not be loaded; refusing to fall back to \
                 state.json (set FORCECRAFT_METADATA_ALLOW_JSON_FALLBACK=1 to override)"
            );
            std::process::exit(1);
        } else {
            eprintln!("forcecraft: metadata.db could not be loaded; explicit override uses state.json");
        }
    }
    let has_json_snapshot = std::path::Path::new(root).join("state.json").exists()
        || std::path::Path::new(root).join("state.json.prev").exists();
    if let Some(mut state) = store::load::<State>(std::path::Path::new(root)) {
        hydrate_blobs(root, &mut state);
        if let Err(error) = store_blobs(root, &mut state) {
            eprintln!("forcecraft: failed to migrate startup state to blobs: {error}");
        }
        trim_large_content(&mut state);
        normalize_legacy_opens(&mut state);
        if let Err(error) = metadata::migrate_from_json(root, &mut state) {
            eprintln!("forcecraft: failed to migrate state.json into metadata.db: {error}");
        } else if let Err(error) = write_blob_manifest(root, &state) {
            eprintln!("forcecraft: failed to write blobs.manifest after migration: {error}");
        }
        return state;
    }
    if has_json_snapshot && !env_flag("FORCECRAFT_ALLOW_EMPTY_STATE") {
        eprintln!(
            "forcecraft: state.json exists but no snapshot verified; refusing to start \
             with an empty state (set FORCECRAFT_ALLOW_EMPTY_STATE=1 to override)"
        );
        std::process::exit(1);
    }
    default_state()
}

/// Persist state to the primary store (`metadata.db`) with fsync/transaction
/// semantics. Failures are logged; callers never silently continue.
fn save_state(root: &str, state: &Arc<RwLock<State>>) {
    if let Err(error) = save_state_to(root, "state.json", state) {
        eprintln!("forcecraft: failed to persist state: {error}");
    }
}

/// Persist state durably. The primary name routes to SQLite metadata; named
/// checkpoints/journals remain JSON snapshots (including files) for now.
fn persist_locked(root: &str, name: &str, state: &mut State) -> std::io::Result<()> {
    // Saving rewrites bookkeeping (blob ids, trimmed inline bodies) without
    // changing logical state; keep it out of the request's audit result.
    let _epoch = MutationEpochGuard(state_mutation_epoch());
    store_blobs_dirty(root, state)?;
    trim_large_content_dirty(state);
    let dir = std::path::Path::new(root);
    if name == "state.json" {
        metadata::save(root, state)?;
        // The manifest is generated on checkpoint/verify/backup, not on every
        // save: scanning a million revisions per command is not viable.
        Ok(())
    } else {
        // Named snapshots serialize the full record, including `revisions`.
        // Lazy heads must come back from metadata.db first or the snapshot
        // would silently drop their history.
        metadata::hydrate_all_histories(state, root)?;
        store::save_named(dir, name, state)
    }
}

fn save_state_to(root: &str, name: &str, state: &Arc<RwLock<State>>) -> std::io::Result<()> {
    let mut state = state.write_ok();
    persist_locked(root, name, &mut state)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PersistResult {
    Saved,
    Busy,
    Failed,
}

/// Outcome reported to a waiting release.
#[derive(Clone, PartialEq, Eq, Debug)]
enum CommitOutcome {
    /// The state was written and the SQLite transaction committed.
    Committed,
    /// The writer could not take the state lock in time. Nothing was lost:
    /// the writer retries on its own until the save succeeds.
    Deferred,
    /// A save was attempted and failed.
    Failed(String),
}

/// A request to the single persistence writer thread.
///
/// `Commit` carries a ticket so the requester can wait for the durable result:
/// `Committed` is sent only after the SQLite transaction committed, and every
/// ticket in one writer batch shares that single commit. `Wake` remains for a
/// future caller that genuinely needs a mid-command flush (a stream or long
/// interactive session); production currently has no sender: releases commit
/// and the connection-end save covers a handler that never sends one.
enum PersistRequest {
    /// Reserved mid-command flush. No production sender: release tickets are
    /// the durability point, so a dispatch-time wake would just add a second
    /// commit for the same command.
    #[allow(dead_code)]
    Wake,
    Commit(std::sync::mpsc::SyncSender<CommitOutcome>),
}

type PersistSender = std::sync::mpsc::Sender<PersistRequest>;

/// Coalescing window for one group commit. A concurrent burst of releases is
/// merged into one save; `0` disables the artificial delay (requests already
/// queued are still merged) so every wakeup commits immediately.
const DEFAULT_GROUP_COMMIT_MS: u64 = 2;
/// Upper bound on how long a release waits for its commit ticket before
/// falling back to the writer. Keeps a handler that unexpectedly holds the
/// state lock from stalling a connection forever.
const PERSIST_COMMIT_WAIT: Duration = Duration::from_secs(5);
/// How long the writer probes for the state lock before answering `Deferred`.
/// A long reader or a finishing mutation blocks the save, but not the release:
/// the writer keeps retrying in the background.
const PERSIST_LOCK_WAIT: Duration = Duration::from_millis(200);
/// Retry interval while a deferred save still owes a commit.
const PERSIST_DEFER_RETRY: Duration = Duration::from_millis(50);

fn group_commit_window() -> Duration {
    let millis = std::env::var("FORCECRAFT_GROUP_COMMIT_MS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_GROUP_COMMIT_MS)
        // A huge window would turn every release into a stall; cap it well
        // below the commit wait so the waiter always gets a result.
        .min(1_000);
    Duration::from_millis(millis)
}

/// Spawn the persistence writer. Returns the request channel and a counter of
/// save attempts (useful for tests and future metrics).
fn spawn_persist_writer(
    root: String,
    state: Arc<RwLock<State>>,
) -> (PersistSender, Arc<AtomicUsize>) {
    spawn_persist_writer_with_window(root, state, group_commit_window())
}

fn spawn_persist_writer_with_window(
    root: String,
    state: Arc<RwLock<State>>,
    window: Duration,
) -> (PersistSender, Arc<AtomicUsize>) {
    let (persist_tx, persist_rx) = std::sync::mpsc::channel::<PersistRequest>();
    let batches = Arc::new(AtomicUsize::new(0));
    let batch_counter = Arc::clone(&batches);
    let _ = std::thread::Builder::new()
        .name("forcecraft-persist".to_string())
        .spawn(move || persist_writer_loop(root, state, persist_rx, window, batch_counter));
    (persist_tx, batches)
}

fn persist_writer_loop(
    root: String,
    state: Arc<RwLock<State>>,
    persist_rx: std::sync::mpsc::Receiver<PersistRequest>,
    window: Duration,
    batches: Arc<AtomicUsize>,
) {
    use std::sync::mpsc::{RecvTimeoutError, TryRecvError};
    // Set when a batch was answered `Deferred`; the writer owes that save and
    // retries it even when no further request arrives.
    let mut pending = false;
    loop {
        let mut tickets: Vec<std::sync::mpsc::SyncSender<CommitOutcome>> = Vec::new();
        let mut disconnected = false;
        // Block for the first request, then give concurrent releases a short
        // window to join the same commit instead of paying one fsync each.
        let first = if pending {
            match persist_rx.recv_timeout(PERSIST_DEFER_RETRY) {
                Ok(request) => Some(request),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => {
                    disconnected = true;
                    None
                }
            }
        } else {
            match persist_rx.recv() {
                Ok(request) => Some(request),
                Err(_) => break,
            }
        };
        match first {
            Some(PersistRequest::Wake) | None => {}
            Some(PersistRequest::Commit(ticket)) => tickets.push(ticket),
        }
        if !window.is_zero() {
            std::thread::sleep(window);
        }
        loop {
            match persist_rx.try_recv() {
                Ok(PersistRequest::Wake) => {}
                Ok(PersistRequest::Commit(ticket)) => tickets.push(ticket),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        let outcome = try_save_state_durable(&root, &state, PERSIST_LOCK_WAIT);
        match &outcome {
            Some(Ok(())) => {
                batches.fetch_add(1, Ordering::Relaxed);
                pending = false;
            }
            Some(Err(error)) => {
                eprintln!("forcecraft: failed to persist state: {error}");
                batches.fetch_add(1, Ordering::Relaxed);
                pending = false;
            }
            None => pending = true,
        }
        let reply = match outcome {
            Some(Ok(())) => CommitOutcome::Committed,
            Some(Err(error)) => CommitOutcome::Failed(error),
            None => CommitOutcome::Deferred,
        };
        // Every ticket in this batch reports the outcome of the one attempt it
        // shared; `Committed` therefore proves the SQLite commit happened.
        for ticket in tickets {
            let _ = ticket.send(reply.clone());
        }
        if disconnected {
            break;
        }
    }
}

/// Persist while holding the state write lock. Returns `None` when the lock
/// could not be acquired within `wait`; then the caller (the writer) retries
/// in the background instead of blocking a release or losing the save.
fn try_save_state_durable(
    root: &str,
    state: &Arc<RwLock<State>>,
    wait: Duration,
) -> Option<Result<(), String>> {
    let deadline = Instant::now() + wait;
    loop {
        match state.try_write() {
            Ok(mut guard) => {
                return Some(
                    persist_locked(root, "state.json", &mut guard)
                        .map_err(|error| error.to_string()),
                )
            }
            Err(std::sync::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(std::sync::TryLockError::Poisoned(error)) => {
                let mut guard = error.into_inner();
                return Some(
                    persist_locked(root, "state.json", &mut guard)
                        .map_err(|error| error.to_string()),
                );
            }
        }
    }
}

/// Persist before sending `release`.
///
/// Submits a commit ticket when this connection marked state dirty and waits a
/// bounded time for the durable result. The writer never needs the caller's
/// lock, so this function itself cannot deadlock:
/// - `Committed` -> the state was committed; release may report success.
/// - `Failed`    -> a save was attempted and failed; the caller sends the
///                  existing "could not be persisted" line.
/// - `Deferred`  -> the state lock was busy or the writer took too long; the
///                  writer retries on its own, so release continues without
///                  claiming success and without stalling the client.
fn persist_before_release() -> PersistResult {
    if !PERSIST_DIRTY.with(|dirty| dirty.get()) {
        return PersistResult::Saved;
    }
    let context = PERSIST_REQUESTS.with(|context| context.borrow().clone());
    let Some(requests) = context else {
        return PersistResult::Busy;
    };
    let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
    if requests.send(PersistRequest::Commit(ack_tx)).is_err() {
        eprintln!(
            "forcecraft: persistence writer is gone; release continues and the final \
             connection save owns the flush"
        );
        return PersistResult::Busy;
    }
    match ack_rx.recv_timeout(PERSIST_COMMIT_WAIT) {
        Ok(CommitOutcome::Committed) => {
            clear_persist_dirty();
            PersistResult::Saved
        }
        Ok(CommitOutcome::Failed(error)) => {
            eprintln!("forcecraft: commit before release failed: {error}");
            PersistResult::Failed
        }
        Ok(CommitOutcome::Deferred) => PersistResult::Busy,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            eprintln!(
                "forcecraft: commit before release timed out after {}s; the writer \
                 still owns the flush",
                PERSIST_COMMIT_WAIT.as_secs()
            );
            PersistResult::Busy
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => PersistResult::Busy,
    }
}

/// Render a label record in the same spec shape used by `p4 label -o`.
fn label_spec_text(label: &LabelRecord) -> String {
    format!(
        "# A ForceCraft Label Specification.\n#\n\nLabel:\t{}\n\nUpdate:\t{}\n\nAccess:\t{}\n\nOwner:\t{}\n\nDescription:\n\t{}\n\nOptions:\t{}\n\nView:\n{}\n",
        label.name,
        fmt_date_time(label.time),
        fmt_date_time(label.time),
        label.owner,
        label.description,
        if label.options.is_empty() {
            "unlocked noautoreload"
        } else {
            &label.options
        },
        label
            .view
            .lines()
            .map(|s| format!("\t{}", s.trim()))
            .collect::<Vec<_>>()
            .join("\n")
    )
}

/// Render a stream record in the same spec shape used by `p4 stream -o`.
fn stream_spec_text(stream: &StreamRecord) -> String {
    format!(
        "# A ForceCraft Stream Specification.\n#\n\nStream:\t{}\n\nUpdate:\t{}\n\nAccess:\t{}\n\nOwner:\t{}\n\nName:\t{}\n\nParent:\t{}\n\nType:\t{}\n\nDescription:\n\t{}\n\nOptions:\t{}\n\nParentView:\t{}\n\nPaths:\n{}\n",
        stream.name,
        fmt_date_time(stream.time),
        fmt_date_time(stream.time),
        stream.owner,
        stream.name.rsplit('/').next().unwrap_or(""),
        if stream.parent.is_empty() {
            "none"
        } else {
            &stream.parent
        },
        if stream.kind.is_empty() {
            "mainline"
        } else {
            &stream.kind
        },
        stream.description,
        stream.options,
        if stream.parent_view.is_empty() {
            "inherit"
        } else {
            &stream.parent_view
        },
        stream.paths
    )
}

/// Move one loaded object into the archived maps. The active record is removed
/// only after its archive entry has been prepared, so a failure leaves the
/// server state unchanged. Depot files, label contents and revision maps are
/// deliberately untouched.
fn unload_object(
    st: &mut State,
    kind: UnloadKind,
    name: &str,
    user: &str,
) -> Result<(), String> {
    match kind {
        UnloadKind::Client => {
            let Some(spec) = st.clients.get(name).cloned() else {
                if st.archived_clients.contains_key(name) {
                    return Err(format!("Client '{}' is already unloaded.", name));
                }
                return Err(format!("Client '{}' doesn't exist.", name));
            };
            let owner = spec_field(&spec, "Owner")
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| user.to_string());
            if owner != user && !is_super_user(st, user) {
                return Err("You don't have permission for this operation.".to_string());
            }
            if client_has_open_files(st, name) {
                return Err(format!(
                    "Client '{}' has files open; revert them before unloading.",
                    name
                ));
            }
            let description = spec_field(&spec, "Description").unwrap_or_default();
            let root = spec_field(&spec, "Root").unwrap_or_default();
            let entry = ArchivedClient {
                spec,
                owner,
                time: unix_now(),
                description,
                root,
            };
            st.archived_clients.insert(name.to_string(), entry);
            st.clients.remove(name);
            // A conflict belongs to a live client workspace; unloading the
            // client drops its resolve state rather than leaking it forever.
            remove_resolves_for_client(st, name);
            Ok(())
        }
        UnloadKind::Label => {
            let record = if let Some(label) = st.label_specs.get(name) {
                label.clone()
            } else if st.labels.contains_key(name) {
                // labelsync/tag can create a label without a spec; mirror the
                // implicit spec that `user-labels` shows.
                LabelRecord {
                    name: name.to_string(),
                    owner: user.to_string(),
                    time: unix_now(),
                    description: format!("Created by {}.", user),
                    options: "unlocked noautoreload".to_string(),
                    view: "//depot/...".to_string(),
                }
            } else {
                if st.archived_labels.contains_key(name) {
                    return Err(format!("Label '{}' is already unloaded.", name));
                }
                return Err(format!("Label '{}' doesn't exist.", name));
            };
            if record.owner != user && !is_super_user(st, user) {
                return Err("You don't have permission for this operation.".to_string());
            }
            let spec = label_spec_text(&record);
            st.archived_labels.insert(
                name.to_string(),
                ArchivedLabel { spec, record },
            );
            // Keep `labels`/`label_revs`: those are the tagged depot content and
            // revision map, not the active spec.
            st.label_specs.remove(name);
            Ok(())
        }
        UnloadKind::Stream => {
            let Some(record) = st.streams.get(name).cloned() else {
                if st.archived_streams.contains_key(name) {
                    return Err(format!("Stream '{}' is already unloaded.", name));
                }
                return Err(format!("Stream '{}' doesn't exist.", name));
            };
            if record.owner != user && !is_super_user(st, user) {
                return Err("You don't have permission for this operation.".to_string());
            }
            let spec = stream_spec_text(&record);
            st.archived_streams
                .insert(name.to_string(), ArchivedStream { spec, record });
            st.streams.remove(name);
            Ok(())
        }
    }
}

/// Restore one archived object into the active maps. Reload refuses to replace
/// an already loaded object, and applies the same owner/super-user rule as
/// unload.
fn reload_object(
    st: &mut State,
    kind: UnloadKind,
    name: &str,
    user: &str,
) -> Result<(), String> {
    match kind {
        UnloadKind::Client => {
            if st.clients.contains_key(name) {
                return Err(format!("Client '{}' is already loaded.", name));
            }
            let Some(archived) = st.archived_clients.get(name).cloned() else {
                return Err(format!("Client '{}' is not unloaded.", name));
            };
            if archived.owner != user && !is_super_user(st, user) {
                return Err("You don't have permission for this operation.".to_string());
            }
            st.clients.insert(name.to_string(), archived.spec);
            st.archived_clients.remove(name);
            Ok(())
        }
        UnloadKind::Label => {
            if st.label_specs.contains_key(name) {
                return Err(format!("Label '{}' is already loaded.", name));
            }
            let Some(archived) = st.archived_labels.get(name).cloned() else {
                return Err(format!("Label '{}' is not unloaded.", name));
            };
            if archived.record.owner != user && !is_super_user(st, user) {
                return Err("You don't have permission for this operation.".to_string());
            }
            let mut record = archived.record;
            if record.name.is_empty() {
                record.name = name.to_string();
            }
            st.label_specs.insert(name.to_string(), record);
            st.archived_labels.remove(name);
            Ok(())
        }
        UnloadKind::Stream => {
            if st.streams.contains_key(name) {
                return Err(format!("Stream '{}' is already loaded.", name));
            }
            let Some(archived) = st.archived_streams.get(name).cloned() else {
                return Err(format!("Stream '{}' is not unloaded.", name));
            };
            if archived.record.owner != user && !is_super_user(st, user) {
                return Err("You don't have permission for this operation.".to_string());
            }
            let mut record = archived.record;
            if record.name.is_empty() {
                record.name = name.to_string();
            }
            st.streams.insert(name.to_string(), record);
            st.archived_streams.remove(name);
            Ok(())
        }
    }
}

/// Parse `-c`/`-l`/`-s` for `user-unload` and `user-reload`. Exactly one target
/// must be named.
fn unload_target(msg: &Message) -> Result<(UnloadKind, String), String> {
    let args = msg.args();
    let mut targets = Vec::new();
    for (kind, flag) in [
        (UnloadKind::Client, "-c"),
        (UnloadKind::Label, "-l"),
        (UnloadKind::Stream, "-s"),
    ] {
        if let Some(value) = flag_value(&args, flag) {
            if !value.trim().is_empty() {
                targets.push((kind, value));
            }
        }
    }
    match targets.len() {
        1 => Ok(targets.remove(0)),
        _ => Err("Usage: unload|reload [-c client | -l label | -s stream]".to_string()),
    }
}

/// `-U` (and a bare `-u`) requests archived objects from the list commands.
/// `-u <user>` keeps its reference meaning as an owner filter.
fn wants_unloaded_list(args: &[&[u8]]) -> bool {
    if args.iter().any(|a| *a == b"-U".as_slice()) {
        return true;
    }
    for (index, arg) in args.iter().enumerate() {
        if *arg == b"-u".as_slice() {
            return match args.get(index + 1) {
                Some(next) if !next.starts_with(b"-") => false,
                _ => true,
            };
        }
    }
    false
}

/// Print archived clients using the same row shape as `user-clients`, with an
/// explicit `[unloaded]` suffix so CLI consumers can tell the two lists apart.
fn send_archived_clients(
    stream: &mut impl Write,
    clients: &HashMap<String, ArchivedClient>,
) -> std::io::Result<()> {
    let mut names: Vec<&String> = clients.keys().collect();
    names.sort();
    for name in names {
        let entry = &clients[name];
        send_message_line(
            stream,
            "352327909",
            "%domainType% %domainName% %updateDate% %'root'% %domainMount% '%description%' [unloaded]",
            &[
                ("domainType", "Client"),
                ("domainName", name),
                ("updateDate", &fmt_date(entry.time)),
                ("root", "root"),
                ("domainMount", &entry.root),
                ("description", &entry.description),
            ],
        )?;
    }
    Ok(())
}

/// Print archived labels using the `user-labels` row shape plus `[unloaded]`.
fn send_archived_labels(
    stream: &mut impl Write,
    labels: &HashMap<String, ArchivedLabel>,
) -> std::io::Result<()> {
    let mut names: Vec<&String> = labels.keys().collect();
    names.sort();
    for name in names {
        let entry = &labels[name];
        send_message_line(
            stream,
            "335550694",
            "%domainType% %domainName% %updateDate% '%description%' [unloaded]",
            &[
                ("domainType", "Label"),
                ("domainName", name),
                ("updateDate", &fmt_date(entry.record.time)),
                ("description", &entry.record.description),
            ],
        )?;
    }
    Ok(())
}

/// Print archived streams using the `user-streams` row shape and an `unloaded`
/// status token.
fn send_archived_streams(
    stream: &mut impl Write,
    streams: &HashMap<String, ArchivedStream>,
) -> std::io::Result<()> {
    let mut names: Vec<&String> = streams.keys().collect();
    names.sort();
    for name in names {
        let entry = &streams[name];
        let record = &entry.record;
        let title = if name.contains('/') {
            name.rsplit('/').next().unwrap_or("").to_string()
        } else {
            record.description.clone()
        };
        let parent = if record.parent.is_empty() {
            "none".to_string()
        } else {
            record.parent.clone()
        };
        send_message_line(
            stream,
            "352328178",
            "Stream %stream% %type% %parent% '%title%'[ %status%]",
            &[
                ("stream", name),
                (
                    "type",
                    if record.kind.is_empty() {
                        "mainline"
                    } else {
                        &record.kind
                    },
                ),
                ("parent", &parent),
                ("title", &title),
                ("status", "unloaded"),
            ],
        )?;
    }
    Ok(())
}

/// Print the machine-readable rows used by the GUI's unloaded surface. The
/// format is intentionally explicit and stable:
///   Unloaded <Client|Label|Stream> <name> owner=<o> date=<d>
///     [type=<t>] [parent=<p>] [root='<r>'] description='<d>'
fn send_unloaded_entries(
    stream: &mut impl Write,
    kind: Option<UnloadKind>,
    clients: &HashMap<String, ArchivedClient>,
    labels: &HashMap<String, ArchivedLabel>,
    streams: &HashMap<String, ArchivedStream>,
) -> std::io::Result<()> {
    if matches!(kind, None | Some(UnloadKind::Client)) {
        let mut names: Vec<&String> = clients.keys().collect();
        names.sort();
        for name in names {
            let entry = &clients[name];
            send_message_line(
                stream,
                "352327909",
                "Unloaded Client %domainName% owner=%owner% date=%updateDate% root='%domainMount%' description='%description%'",
                &[
                    ("domainName", name),
                    ("owner", &entry.owner),
                    ("updateDate", &fmt_date(entry.time)),
                    ("domainMount", &entry.root),
                    ("description", &entry.description),
                ],
            )?;
        }
    }
    if matches!(kind, None | Some(UnloadKind::Label)) {
        let mut names: Vec<&String> = labels.keys().collect();
        names.sort();
        for name in names {
            let entry = &labels[name];
            send_message_line(
                stream,
                "335550694",
                "Unloaded Label %domainName% owner=%owner% date=%updateDate% description='%description%'",
                &[
                    ("domainName", name),
                    ("owner", &entry.record.owner),
                    ("updateDate", &fmt_date(entry.record.time)),
                    ("description", &entry.record.description),
                ],
            )?;
        }
    }
    if matches!(kind, None | Some(UnloadKind::Stream)) {
        let mut names: Vec<&String> = streams.keys().collect();
        names.sort();
        for name in names {
            let entry = &streams[name];
            let record = &entry.record;
            let kind_name = if record.kind.is_empty() {
                "mainline"
            } else {
                &record.kind
            };
            let parent = if record.parent.is_empty() {
                "none".to_string()
            } else {
                record.parent.clone()
            };
            send_message_line(
                stream,
                "352328178",
                "Unloaded Stream %domainName% owner=%owner% date=%updateDate% type=%type% parent=%parent% description='%description%'",
                &[
                    ("domainName", name),
                    ("owner", &record.owner),
                    ("updateDate", &fmt_date(record.time)),
                    ("type", kind_name),
                    ("parent", &parent),
                    ("description", &record.description),
                ],
            )?;
        }
    }
    Ok(())
}

/// A stream to a replication peer (plain or TLS).
enum PeerStream {
    Plain(TcpStream),
    Tls(rustls::StreamOwned<rustls::ClientConnection, TcpStream>),
}

impl Read for PeerStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            PeerStream::Plain(s) => s.read(buf),
            PeerStream::Tls(s) => s.read(buf),
        }
    }
}

impl Write for PeerStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            PeerStream::Plain(s) => s.write(buf),
            PeerStream::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            PeerStream::Plain(s) => s.flush(),
            PeerStream::Tls(s) => s.flush(),
        }
    }
}

/// Open a replication connection, supporting `ssl:host:port` peers.
fn peer_stream(addr: &str) -> Result<PeerStream, String> {
    if let Some(rest) = addr.strip_prefix("ssl:") {
        let (host, port) = rest
            .rsplit_once(':')
            .ok_or_else(|| "invalid ssl peer address".to_string())?;
        rustls::crypto::ring::default_provider()
            .install_default()
            .ok();
        let ca_path = std::env::var("FORCECRAFT_SSL_CA").map_err(|_| {
            "FORCECRAFT_SSL_CA must point to the peer CA/certificate for ssl replication".to_string()
        })?;
        let mut roots = rustls::RootCertStore::empty();
        let certs = rustls_pemfile::certs(&mut BufReader::new(
            File::open(&ca_path).map_err(|e| format!("{ca_path}: {e}"))?,
        ))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
        for cert in certs {
            roots.add(cert).map_err(|e| e.to_string())?;
        }
        let config = rustls::ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS12])
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = rustls::pki_types::ServerName::try_from(host.to_string())
            .map_err(|e| e.to_string())?;
        let conn = rustls::ClientConnection::new(Arc::new(config), name)
            .map_err(|e| e.to_string())?;
        let tcp = TcpStream::connect((host, port.parse::<u16>().map_err(|e| e.to_string())?))
            .map_err(|e| e.to_string())?;
        tcp.set_read_timeout(Some(Duration::from_secs(30))).ok();
        Ok(PeerStream::Tls(rustls::StreamOwned::new(conn, tcp)))
    } else {
        let tcp = TcpStream::connect(addr).map_err(|e| e.to_string())?;
        tcp.set_read_timeout(Some(Duration::from_secs(10))).ok();
        Ok(PeerStream::Plain(tcp))
    }
}

/// Pull a state snapshot from a master ForceCraft server.
fn pull_remote_state(addr: &str, root: &str) -> Result<State, String> {
    let mut stream = peer_stream(addr)?;
    let mut hello = Message::new();
    hello.put("func", "protocol");
    stream.write_all(&encode(&hello)).map_err(|e| e.to_string())?;
    let req = forcecraft::repl::dump_request(
        &std::env::var("FORCECRAFT_REPL_SECRET").unwrap_or_default(),
        env_flag("FORCECRAFT_REPL_ALLOW_LEGACY"),
    );
    stream.write_all(&encode(&req)).map_err(|e| e.to_string())?;
    loop {
        let Some(m) = decode(&mut stream).map_err(|e| e.to_string())? else {
            return Err("master closed the connection".to_string());
        };
        match m.func().unwrap_or("") {
            "fc-state" => {
                let data = m.get_str("data").ok_or("missing state data")?;
                let secret = std::env::var("FORCECRAFT_REPL_SECRET").unwrap_or_default();
                let ts = m.get_str("ts").unwrap_or_default();
                let mac = m.get_str("mac").unwrap_or_default();
                match forcecraft::repl::verify_frame(
                    &secret,
                    ts,
                    mac,
                    data,
                    forcecraft::repl::window_seconds_from_env(),
                    env_flag("FORCECRAFT_REPL_ALLOW_LEGACY"),
                ) {
                    Ok(forcecraft::repl::FrameAuth::Signed) => {}
                    Ok(forcecraft::repl::FrameAuth::LegacyUnsigned) => {
                        eprintln!(
                            "forcecraft: WARNING: accepted an unsigned fc-state from {addr} because \
                             FORCECRAFT_REPL_ALLOW_LEGACY=1; replay protection is disabled"
                        );
                    }
                    Err(error) => {
                        return Err(format!("rejected state from {addr}: {error}"));
                    }
                }
                let state: State =
                    serde_json::from_str(data).map_err(|e| e.to_string())?;
                // Replicate content as well as metadata: every blob the
                // snapshot references must exist locally before the pull is
                // reported as successful.
                let missing = missing_blobs(root, &state);
                if !missing.is_empty() {
                    fetch_remote_blobs(addr, root, &missing)?;
                }
                return Ok(state);
            }
            "release" => return Err("master did not return state".to_string()),
            _ => {}
        }
    }
}

/// Fetch missing CAS blobs from a master over one authenticated connection.
///
/// Each request is MAC-signed and carries no secret; every received object is
/// verified against its SHA-256 id before the atomic publish. The master's
/// `fc-fetchblob` handler owns the TLS/secret policy.
fn fetch_remote_blobs(addr: &str, root: &str, ids: &[String]) -> Result<(), String> {
    let secret = std::env::var("FORCECRAFT_REPL_SECRET").unwrap_or_default();
    if secret.is_empty() {
        return Err("replication secret is not configured".to_string());
    }
    let mut stream = peer_stream(addr)?;
    let mut hello = Message::new();
    hello.put("func", "protocol");
    stream
        .write_all(&encode(&hello))
        .map_err(|e| e.to_string())?;
    // Consume the protocol reply before the first blob header; `receive_blob`
    // expects `fc-blob` as the next frame.
    loop {
        let Some(frame) = decode(&mut stream).map_err(|e| e.to_string())? else {
            return Err("master closed the connection during protocol setup".to_string());
        };
        if frame.func() == Some("protocol") {
            break;
        }
    }
    for id in ids {
        let request = forcecraft::blobtransfer::fetch_request(&secret, id)
            .map_err(|e| format!("cannot build blob request: {e}"))?;
        stream
            .write_all(&encode(&request))
            .map_err(|e| e.to_string())?;
        forcecraft::blobtransfer::receive_blob(&mut stream, root, id)
            .map_err(|e| format!("fetch blob {id}: {e}"))?;
        // The master sends a release after each blob body.
        loop {
            let Some(frame) = decode(&mut stream).map_err(|e| e.to_string())? else {
                return Err("master closed the connection during blob transfer".to_string());
            };
            match frame.func().unwrap_or("") {
                "release" => break,
                "client-Message" => {
                    let line = frame.get_str("line").unwrap_or("blob transfer rejected");
                    return Err(format!("fetch blob {id}: {line}"));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Send this server's state snapshot to a peer.
fn push_remote_state(
    addr: &str,
    root: &str,
    state: &Arc<RwLock<State>>,
    master_addr: &str,
) -> Result<(), String> {
    // Replication carries the complete state; restore lazy histories first so
    // the replica receives every revision row instead of empty histories.
    let json = {
        let mut guard = state.write_ok();
        metadata::hydrate_all_histories(&mut guard, root).map_err(|e| e.to_string())?;
        serde_json::to_string(&*guard).map_err(|e| e.to_string())?
    };
    let mut stream = peer_stream(addr)?;
    let mut hello = Message::new();
    hello.put("func", "protocol");
    stream.write_all(&encode(&hello)).map_err(|e| e.to_string())?;
    let secret = std::env::var("FORCECRAFT_REPL_SECRET").unwrap_or_default();
    let mut req = forcecraft::repl::loadstate_request(
        &secret,
        &json,
        env_flag("FORCECRAFT_REPL_ALLOW_LEGACY"),
    );
    req.put("masterAddr", master_addr);
    stream.write_all(&encode(&req)).map_err(|e| e.to_string())?;
    loop {
        let Some(m) = decode(&mut stream).map_err(|e| e.to_string())? else {
            return Ok(());
        };
        if m.func() == Some("release") {
            return Ok(());
        }
    }
}

/// Program name to put in user-facing messages: the official client calls
/// itself `p4`, the clean-room client `fcc`. Both are accepted on the wire.
fn program_label(prog: &str) -> &'static str {
    if prog.trim().to_ascii_lowercase().starts_with("fcc") {
        "fcc"
    } else {
        "p4"
    }
}

/// Ordinary clients close after `release2`; a broken pipe or reset is not a
/// server error and should not pollute operational logs.
/// Decrements the active-connection count exactly once, including on spawn
/// failure or a panic in the connection thread.
struct ConnectionGuard(Arc<AtomicUsize>);

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Connection admission counters. These stay separate from the per-command
/// monitor rows so rejected sockets and failed handshakes remain visible even
/// when no accepted connection ever reaches a handler.
#[derive(Default)]
struct AdmissionStats {
    accepted: AtomicU64,
    rejected_global: AtomicU64,
    rejected_per_ip: AtomicU64,
    tls_failures: AtomicU64,
    auth_failures: AtomicU64,
    idle_timeouts: AtomicU64,
    disconnects: AtomicU64,
}

impl AdmissionStats {
    fn snapshot(&self, active: usize) -> String {
        format!(
            "accepted={} rejected_global={} rejected_per_ip={} tls_failures={} auth_failures={} idle_timeouts={} disconnects={} active={active}",
            self.accepted.load(Ordering::Relaxed),
            self.rejected_global.load(Ordering::Relaxed),
            self.rejected_per_ip.load(Ordering::Relaxed),
            self.tls_failures.load(Ordering::Relaxed),
            self.auth_failures.load(Ordering::Relaxed),
            self.idle_timeouts.load(Ordering::Relaxed),
            self.disconnects.load(Ordering::Relaxed),
        )
    }
}

/// Process-wide start time and counters used by `admin sysinfo`. They are set
/// once by the server loop; tests can leave them unset and format defaults.
static SERVER_START: OnceLock<Instant> = OnceLock::new();
static SERVER_ADMISSION: OnceLock<Arc<AdmissionStats>> = OnceLock::new();
static SERVER_ACTIVE: OnceLock<Arc<AtomicUsize>> = OnceLock::new();

/// Build the short, parseable `admin sysinfo` report. No secrets, tickets,
/// keys or client file content belong in this output.
fn sysinfo_lines(
    root: &str,
    tls: bool,
    replica: bool,
    uptime_secs: u64,
    files: usize,
    changes: usize,
    clients: usize,
    users: usize,
    admission: &str,
) -> Vec<String> {
    vec![
        format!("Server version: {SERVER_VERSION} ({SERVER_VERSION_DATE})"),
        format!("Server root: {root}"),
        format!("Transport: {}", if tls { "TLS" } else { "plain" }),
        format!("Replica: {}", if replica { "yes" } else { "no" }),
        format!("Uptime: {}", format_uptime(uptime_secs)),
        format!("State: files={files} changes={changes} clients={clients} users={users}"),
        format!("Admission: {admission}"),
    ]
}

/// Periodic admission summary interval. `0` disables the line; the default
/// keeps a low-volume heartbeat without a protocol command.
fn parse_admission_stats_secs(value: Option<&str>) -> u64 {
    value
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(60)
}

fn admission_stats_secs() -> u64 {
    parse_admission_stats_secs(std::env::var("FORCECRAFT_ADMISSION_STATS_SECS").ok().as_deref())
}

fn acquire_connection(
    active: &Arc<AtomicUsize>,
    max: usize,
) -> Option<ConnectionGuard> {
    if active.fetch_add(1, Ordering::SeqCst) >= max {
        active.fetch_sub(1, Ordering::SeqCst);
        return None;
    }
    Some(ConnectionGuard(Arc::clone(active)))
}

fn is_disconnect_error(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::UnexpectedEof
            | std::io::ErrorKind::NotConnected
    )
}

fn handle_client<S: ClientIo + Send>(
    mut stream: S,
    peer: Option<std::net::SocketAddr>,
    local: Option<std::net::SocketAddr>,
    root: &str,
    state: &Arc<RwLock<State>>,
    monitors: &Arc<Mutex<Vec<MonProc>>>,
    conn_id: u32,
    persist: &PersistSender,
    replica: bool,
    cert_map: Option<Arc<ClientCertMap>>,
    admission: &Arc<AdmissionStats>,
) -> std::io::Result<()> {
    let started = Instant::now();
    let _monitor_cleanup = MonitorCleanup {
        conn_id,
        monitors: Arc::clone(monitors),
    };
    PERSIST_REQUESTS.with(|context| {
        *context.borrow_mut() = Some(persist.clone());
    });
    PERSIST_DIRTY.with(|dirty| dirty.set(false));
    let mut fseq: u32 = 0;
    let mut submit: Option<Submit> = None;
    let mut shelve: Option<ShelveState> = None;
    let mut unshelve_pending: usize = 0;
    let mut revert_pending: usize = 0;
    let mut sync_pending: usize = 0;
    let mut revert_waiting = false;
    let mut revert_restored = 0usize;
    let mut revert_targets: HashMap<String, (String, String)> = HashMap::new(); // local -> (depot, action)
    // Workspace paths belong to the client. The server may touch them only for
    // a local (loopback) client; a remote client must not turn the server into
    // a file oracle or an arbitrary-path writer. The env override exists for
    // trusted shared-filesystem deployments.
    let peer_loopback = peer.map(|addr| addr.ip().is_loopback()).unwrap_or(false);
    // A loopback peer is not proof of a local client: a broker or reverse
    // proxy on the same host also appears as 127.0.0.1. Server-side workspace
    // I/O is therefore an explicit deployment opt-in.
    let allow_local_io = (peer_loopback && env_flag("FORCECRAFT_ALLOW_LOCAL_WORKSPACE_IO"))
        || env_flag("FORCECRAFT_ALLOW_REMOTE_WORKSPACE_IO");
    let allow_initial_password = peer_loopback
        && (env_flag("FORCECRAFT_ALLOW_INITIAL_PASSWORD_BOOTSTRAP")
            || env_flag("FORCECRAFT_ALLOW_LOCAL_WORKSPACE_IO"));
    let mut auth_ok = false;
    let mut auth_user: Option<String> = None;
    let mut auth_failed = false;
    let mut challenge_sent = false;
    // Challenge sent on this connection, and the one sent after a successful
    // password login. Responses are validated against exactly these values.
    let mut conn_challenge: Option<String> = None;
    let mut login_challenge: Option<String> = None;
    let mut login_crypto_pending = false;
    let mut deferred: Vec<Message> = Vec::new();
    let mut reconcile_mode = false;
    let mut reconcile_seen: Vec<(String, String)> = Vec::new(); // local path -> status
    let mut reconcile_expected = 0usize;
    let mut clean_mode = false;
    let mut clean_preview = false;
    let mut passwd_first: Option<String> = None;
    let mut passwd_target: Option<String> = None;

    // Client identity, gathered from the protocol handshake and command frames.
    let mut host = String::new();
    let mut user = String::new();
    let mut client = String::new();
    let mut cwd = String::new();
    let mut prog = String::new();

    let mut certificate_user: Option<String> = None;
    let mut certificate_checked = false;
    let mut mutated = false;
    'session: loop {
        let msg = match deferred.pop() {
            Some(m) => m,
            None => match decode(&mut stream) {
                Ok(Some(m)) => {
                    let _ = stream.set_timeout(Some(Duration::from_secs(1800)));
                    if std::env::var("FORCECRAFT_DEBUG").is_ok() {
                        eprintln!("forcecraft[{}]: <- {:?}", conn_id, m.func());
                    }
                    m
                }
                Ok(None) => {
                    if std::env::var("FORCECRAFT_DEBUG").is_ok() {
                        eprintln!("forcecraft[{}]: clean close", conn_id);
                    }
                    break
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    admission.idle_timeouts.fetch_add(1, Ordering::Relaxed);
                    if std::env::var("FORCECRAFT_DEBUG").is_ok() {
                        eprintln!("forcecraft[{}]: connection idle: {e}", conn_id);
                    }
                    break
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::UnexpectedEof
                            | std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::BrokenPipe
                    ) =>
                {
                    admission.disconnects.fetch_add(1, Ordering::Relaxed);
                    if std::env::var("FORCECRAFT_DEBUG").is_ok() {
                        eprintln!("forcecraft[{}]: connection closed: {e}", conn_id);
                    }
                    break
                }
                Err(e) => {
                    if stream.is_tls() && !auth_ok {
                        admission.tls_failures.fetch_add(1, Ordering::Relaxed);
                    }
                    if std::env::var("FORCECRAFT_DEBUG").is_ok() {
                        eprintln!("forcecraft[{}]: read error: {e}", conn_id);
                    }
                    return Err(e);
                }
            },
        };

        if !certificate_checked {
            certificate_checked = true;
            // The TLS handshake completes while the first frame is read.
            certificate_user = stream.peer_certificate().and_then(|der| {
                let map = cert_map.as_ref()?.current();
                map.get(&sha256_hex(&der).to_ascii_lowercase()).cloned()
            });
        }

        // Authenticated connections are bound to the user that answered the
        // challenge; a later frame cannot claim another identity.
        if let Some(locked) = auth_user.as_deref() {
            if let Some(claimed) = msg.get_str("user") {
                let reply_identity = matches!(
                    msg.func().unwrap_or(""),
                    "dm-Passwd" | "dm-Login"
                ) && passwd_target.as_deref() == Some(claimed);
                if claimed != locked && !reply_identity {
                    send_message_line(
                        &mut stream,
                        "822286363",
                        "Your session has expired, please login again.",
                        &[],
                    )?;
                    send_release(&mut stream)?;
                    continue 'session;
                }
            }
        }

        // Remember client facts whenever they are offered.
        for (key, slot) in [
            ("host", &mut host),
            ("user", &mut user),
            ("client", &mut client),
            ("cwd", &mut cwd),
            ("prog", &mut prog),
        ] {
            if let Some(v) = msg.get_str(key) {
                *slot = v.to_string();
            }
        }

        // A client name is not an identity. Refuse to operate on a workspace
        // owned by another user unless this connection is super.
        if !client.is_empty() && !user.is_empty() {
            let owner_conflict = {
                let st = state.read_ok();
                st.clients
                    .get(&client)
                    .and_then(|spec| spec_field(spec, "Owner"))
                    .filter(|owner| !owner.is_empty() && owner != &user)
                    .map(|owner| (owner, is_super_user(&st, &user)))
            };
            if let Some((owner, false)) = owner_conflict {
                send_message_line(
                    &mut stream,
                    "805705769",
                    "Client '%client%' is owned by '%owner%'.",
                    &[("client", &client), ("owner", &owner)],
                )?;
                send_release(&mut stream)?;
                continue;
            }
        }

        if let Some(cert_user) = certificate_user.as_deref() {
            if user.is_empty() {
                user = cert_user.to_string();
            }
            if user != cert_user {
                send_message_line(
                    &mut stream,
                    "805705769",
                    "Client certificate identity '%cert%' does not match user '%user%'.",
                    &[("cert", cert_user), ("user", &user)],
                )?;
                send_release(&mut stream)?;
                continue;
            }
            if !auth_ok {
                auth_ok = true;
                auth_user = Some(cert_user.to_string());
            }
        }

        // Register the user and client the first time they speak. The common
        // case (already registered) needs only a read guard so concurrent
        // read-only commands do not serialise here.
        if !user.is_empty() {
            let workspace_func = matches!(
                msg.func().unwrap_or(""),
                "user-add"
                    | "user-edit"
                    | "user-open"
                    | "user-delete"
                    | "user-move"
                    | "user-revert"
                    | "user-submit"
                    | "user-sync"
                    | "user-flush"
                    | "user-opened"
                    | "user-have"
                    | "user-where"
                    | "user-status"
                    | "user-reconcile"
                    | "user-integrate"
                    | "user-copy"
                    | "user-merge"
                    | "user-resolve"
                    | "user-lock"
                    | "user-unlock"
                    | "user-reopen"
                    | "user-shelve"
                    | "user-unshelve"
            );
            let (ensure_user, ensure_client) = {
                let st = state.read_ok();
                let env_super_name = std::env::var("FORCECRAFT_SUPERUSER").ok();
                let security_now = configured_security(&st);
                let known_user = st.users.contains_key(&user)
                    || st.user_specs.contains_key(&user)
                    || env_super_name.as_deref() == Some(user.as_str());
                // A fresh server keeps an empty protections table (as the
                // reference does). Access remains unrestricted at security
                // level 0 and is locked down once a table is installed or
                // security is enabled.
                let _ = &st.protects_seeded;
                (
                    (security_now == 0 || known_user) && !st.users.contains_key(&user),
                    workspace_func
                        && !client.is_empty()
                        && !cwd.is_empty()
                        && (security_now == 0 || auth_ok)
                        && !st.clients.contains_key(&client),
                )
            };
            if ensure_user || ensure_client {
                let mut st = state.write_ok();
                if ensure_user {
                    st.users
                        .entry(user.clone())
                        .or_insert_with(|| format!("{}@{}", user, client));
                    if st.bootstrap_super.is_none()
                        && st.protects.trim().is_empty()
                        && !st.protects_seeded
                        && configured_security(&st) == 0
                        && std::env::var("FORCECRAFT_SUPERUSER")
                            .map(|value| value.is_empty())
                            .unwrap_or(true)
                    {
                        st.bootstrap_super = Some(user.clone());
                        note_state_mutation();
                    }
                }
                if ensure_client {
                    st.clients.entry(client.clone()).or_insert_with(|| {
                        let now = fmt_date_time(unix_now());
                        format!(
                            "# A ForceCraft Client Specification.\n#\n\nClient:\t{client}\n\nUpdate:\t{now}\n\nAccess:\t{now}\n\nOwner:\t{user}\n\nHost:\t{host}\n\nDescription:\n\t\n\nRoot:\t{cwd}\n\nOptions:\tnoallwrite noclobber nocompress unlocked nomodtime normdir noaltsync\n\nSubmitOptions:\tsubmitunchanged\n\nLineEnd:\tlocal\n\nView:\n\t//depot/... //{client}/...\n"
                        )
                    });
                }
            }
        }

        CLIENT_HOST.with(|h| {
            *h.borrow_mut() = peer
                .map(|p| p.ip().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| host.clone())
        });
        refresh_view_ctx(state, &client, &cwd);

        // Security levels 2+ require a successful ticket challenge.
        let security: u32 = {
            let st = state.read_ok();
            configured_security(&st)
        };
        let fname = msg.func().unwrap_or("").to_string();
        let read_only = message_is_read_only(&msg);
        // Authentication handshakes are local to the replica and do not change
        // depot content or locks, so they remain available in replica mode.
        let replica_allowed = read_only
            || matches!(
                fname.as_str(),
                "user-login" | "dm-Login" | "user-logout" | "crypto" | "client-Crypto"
            );
        if replica && !replica_allowed {
            send_message_line(
                &mut stream,
                "819997140",
                "This server is a read-only replica; %command% requires the commit server.",
                &[("command", &fname)],
            )?;
            send_release(&mut stream)?;
            continue;
        }
        if !fname.is_empty()
            && fname != "protocol"
            && fname != "release2"
            && fname != "client-Stats"
            && fname != "crypto"
        {
            let argtext: String = msg
                .args()
                .iter()
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(4096)
                .collect();
            let mut mons = monitors.lock_ok();
            let entry = MonProc {
                id: conn_id,
                user: user.chars().take(256).collect(),
                client: client.chars().take(256).collect(),
                host: host.chars().take(256).collect(),
                func: fname.clone(),
                args: argtext,
                start: std::time::Instant::now(),
            };
            if let Some(slot) = mons.iter_mut().find(|m| m.id == conn_id) {
                *slot = entry;
            } else {
                mons.push(entry);
            }
        }
        let exempt = matches!(
            fname.as_str(),
            "protocol"
                | "crypto"
                | "user-login"
                | "dm-Login"
                | "user-info"
                | "user-discover"
                | "client-Stats"
                | "flush2"
                | "release2"
                // Internal replication endpoints authenticate with the
                // configured shared secret inside their handler.
                | "fc-dumpstate"
                | "fc-fetchblob"
                | "fc-loadstate"
        );
        let initial_password = matches!(
            fname.as_str(),
            "user-passwd" | "dm-Passwd"
        ) && {
            let st = state.read_ok();
            let setting = st
                .config
                .get("dm.user.setinitialpasswd")
                .map(|value| value.trim().to_ascii_lowercase());
            let enabled = !matches!(
                setting.as_deref(),
                Some("0") | Some("false") | Some("no") | Some("off")
            );
            let env_super = std::env::var("FORCECRAFT_SUPERUSER")
                .map(|value| value == user)
                .unwrap_or(false);
            let remote_bootstrap = env_flag("FORCECRAFT_ALLOW_REMOTE_INITIAL_PASSWORD");
            enabled
                && (allow_initial_password || remote_bootstrap)
                && st.passwords.get(&user).is_none()
                && (st.provisioned_users.contains(&user) || env_super)
        };
        if security >= 1 && !auth_ok && !exempt && !initial_password {
            if auth_failed || challenge_sent {
                send_message_line(
                    &mut stream,
                    "822286363",
                    "Your session has expired, please login again.",
                    &[],
                )?;
                send_release(&mut stream)?;
                continue;
            }
            deferred.push(msg);
            challenge_sent = true;
            let server_addr = advertised_addr(&local);
            // Fresh per-connection challenge: a response captured from an
            // earlier connection cannot be replayed here.
            let token = random_hex(16);
            conn_challenge = Some(token.clone());
            let mut ck = Message::new();
            ck.put("serverAddress", server_addr.as_str())
                .put("token", token.as_str())
                .put("confirm", "crypto")
                .put("user", user.as_str())
                .put("func", "client-Crypto");
            send(&mut stream, &ck)?;
            fseq += 1;
            let mut fl = Message::new();
            fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
            send(&mut stream, &fl)?;
            loop {
                let m = match decode(&mut stream)? {
                    Some(m) => m,
                    None => break,
                };
                match m.func().unwrap_or("") {
                    "crypto" => {
                        let response = m.get_str("token").unwrap_or_default();
                        let daddr = m.get_str("daddr").unwrap_or_default();
                        let challenge = conn_challenge.take().unwrap_or_default();
                        if validate_ticket_response(state, &user, response, &challenge, daddr) {
                            auth_ok = true;
                            auth_user = Some(user.clone());
                        } else {
                            admission.auth_failures.fetch_add(1, Ordering::Relaxed);
                            auth_failed = true;
                        }
                        break;
                    }
                    "release2" => return Ok(()),
                    "flush1" | "flush2" | "client-Stats" => {}
                    _ => {
                        send_message_line(
                            &mut stream,
                            "805379873",
                            "Unexpected message during authentication.",
                            &[],
                        )?;
                        send_release(&mut stream)?;
                        return Ok(());
                    }
                }
            }
            continue;
        }

        // Only frames that survived authentication may mutate tracked state or
        // make it dirty; otherwise an unauthenticated peer can force a
        // full-state save at connection end. The release frame (or the final
        // connection save for a handler that never sends one) owns the commit.
        // Login frames are exempt from authentication; do not let an
        // unauthenticated peer mark state dirty or force a save. Successful
        // ticket issuance is persisted by the following authenticated crypto
        // frame's release, or at connection end.
        let login_without_auth =
            matches!(fname.as_str(), "user-login" | "dm-Login") && !auth_ok;
        let auth_handshake = matches!(fname.as_str(), "crypto" | "fc-loadstate");
        // One audit record per mutating-classified request. The guard writes the
        // line when this iteration ends (after the handler, including an early
        // `release` + `continue`, an error return, a `break`, or EOF on the next
        // iteration) so `result` reflects the handler's actual state change.
        let audit_guard = if !read_only && !login_without_auth && !auth_handshake {
            mutated = true;
            mark_persist_dirty();
            Some(AuditGuard::new(&user, &client, &fname, &msg, peer))
        } else {
            None
        };

        match msg.func().unwrap_or("") {
            "fc-fetchblob" => {
                if !stream.is_tls() && !env_flag("FORCECRAFT_ALLOW_PLAIN_REPLICATION") {
                    send_message_line(&mut stream, "805379872", "Replication requires TLS (or FORCECRAFT_ALLOW_PLAIN_REPLICATION=1).", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let secret = std::env::var("FORCECRAFT_REPL_SECRET").unwrap_or_default();
                if secret.is_empty() {
                    send_message_line(&mut stream, "805379871", "Server has not been configured to provide this service.", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let id = match forcecraft::blobtransfer::verify_fetch_request(
                    &secret,
                    &msg,
                    forcecraft::repl::window_seconds_from_env(),
                ) {
                    Ok(id) => id,
                    Err(error) => {
                        eprintln!("forcecraft: rejected fc-fetchblob: {error}");
                        send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                        send_release(&mut stream)?;
                        continue;
                    }
                };
                if let Err(error) =
                    forcecraft::blobtransfer::send_blob(&mut stream, root, &id)
                {
                    eprintln!("forcecraft: fc-fetchblob {id} failed: {error}");
                    send_message_line(
                        &mut stream,
                        "805379873",
                        "Blob %id% is not available.",
                        &[("id", &id)],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "fc-dumpstate" => {
                if !stream.is_tls() && !env_flag("FORCECRAFT_ALLOW_PLAIN_REPLICATION") {
                    send_message_line(&mut stream, "805379872", "Replication requires TLS (or FORCECRAFT_ALLOW_PLAIN_REPLICATION=1).", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let expected = std::env::var("FORCECRAFT_REPL_SECRET").unwrap_or_default();
                if expected.is_empty() {
                    send_message_line(&mut stream, "805379871", "Server has not been configured to provide this service.", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let ts = msg.get_str("ts").unwrap_or_default();
                let mac = msg.get_str("mac").unwrap_or_default();
                match forcecraft::repl::verify_frame(
                    &expected,
                    ts,
                    mac,
                    forcecraft::repl::DUMP_REQUEST_PAYLOAD,
                    forcecraft::repl::window_seconds_from_env(),
                    env_flag("FORCECRAFT_REPL_ALLOW_LEGACY"),
                ) {
                    Ok(forcecraft::repl::FrameAuth::Signed) => {}
                    Ok(forcecraft::repl::FrameAuth::LegacyUnsigned) => {
                        let got = msg.get_str("secret").unwrap_or_default();
                        if !constant_time_eq(expected.as_bytes(), got.as_bytes()) {
                            send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                            send_release(&mut stream)?;
                            continue;
                        }
                        eprintln!(
                            "forcecraft: WARNING: accepted an unsigned fc-dumpstate because FORCECRAFT_REPL_ALLOW_LEGACY=1; \
                             the request transmitted the plain secret"
                        );
                    }
                    Err(error) => {
                        eprintln!("forcecraft: rejected fc-dumpstate: {error}");
                        send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                        send_release(&mut stream)?;
                        continue;
                    }
                }
                let json = {
                    let mut st = state.write_ok();
                    // A state dump is a full snapshot: hydrate lazy histories
                    // first or the receiver would silently lose them.
                    if let Err(error) = metadata::hydrate_all_histories(&mut st, root) {
                        eprintln!("forcecraft: cannot dump full state: {error}");
                        send_release(&mut stream)?;
                        continue;
                    }
                    serde_json::to_string(&*st).unwrap_or_default()
                };
                // Sign the exact snapshot bytes so a captured response (or a
                // captured loadstate built from it) cannot be replayed later.
                let (ts, mac) = forcecraft::repl::sign_frame(&expected, &json);
                let mut m = Message::new();
                m.put("data", json.as_str())
                    .put("ts", ts.to_string())
                    .put("mac", mac)
                    .put("func", "fc-state");
                send(&mut stream, &m)?;
                send_release(&mut stream)?;
            }

            "fc-loadstate" => {
                if !stream.is_tls() && !env_flag("FORCECRAFT_ALLOW_PLAIN_REPLICATION") {
                    send_message_line(&mut stream, "805379872", "Replication requires TLS (or FORCECRAFT_ALLOW_PLAIN_REPLICATION=1).", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let expected = std::env::var("FORCECRAFT_REPL_SECRET").unwrap_or_default();
                if expected.is_empty() {
                    send_message_line(&mut stream, "805379871", "Server has not been configured to provide this service.", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let data = msg.get_str("data").unwrap_or_default();
                let ts = msg.get_str("ts").unwrap_or_default();
                let mac = msg.get_str("mac").unwrap_or_default();
                match forcecraft::repl::verify_frame(
                    &expected,
                    ts,
                    mac,
                    data,
                    forcecraft::repl::window_seconds_from_env(),
                    env_flag("FORCECRAFT_REPL_ALLOW_LEGACY"),
                ) {
                    Ok(forcecraft::repl::FrameAuth::Signed) => {}
                    Ok(forcecraft::repl::FrameAuth::LegacyUnsigned) => {
                        let got = msg.get_str("secret").unwrap_or_default();
                        if !constant_time_eq(expected.as_bytes(), got.as_bytes()) {
                            send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                            send_release(&mut stream)?;
                            continue;
                        }
                        eprintln!(
                            "forcecraft: WARNING: accepted an unsigned fc-loadstate because FORCECRAFT_REPL_ALLOW_LEGACY=1; \
                             replay protection is disabled until every peer sends ts/mac"
                        );
                    }
                    Err(error) => {
                        eprintln!("forcecraft: rejected fc-loadstate: {error}");
                        send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                        send_release(&mut stream)?;
                        continue;
                    }
                }
                if let Ok(mut new_state) = serde_json::from_str::<State>(data) {
                    mark_metadata_dirty(&mut new_state);
                    hydrate_blobs(root, &mut new_state);
                    // A push may also carry content. The edge fetches any
                    // missing blobs from the master's advertised listener
                    // before the snapshot is applied, so a successful push
                    // leaves a replica that can serve content immediately.
                    let missing = missing_blobs(root, &new_state);
                    if !missing.is_empty() {
                        let master = msg.get_str("masterAddr").unwrap_or_default();
                        if master.is_empty() {
                            eprintln!(
                                "forcecraft: fc-loadstate has missing blobs but no masterAddr; \
                                 set FORCECRAFT_ADVERTISE_ADDR on the master or pull from it"
                            );
                        } else {
                            let master = if stream.is_tls() && !master.starts_with("ssl:") {
                                format!("ssl:{master}")
                            } else {
                                master.to_string()
                            };
                            if let Err(error) = fetch_remote_blobs(&master, root, &missing) {
                                send_message_line(
                                    &mut stream,
                                    "822220069",
                                    "%path% - replication failed: %error%",
                                    &[("path", &master), ("error", &error)],
                                )?;
                                send_release(&mut stream)?;
                                continue;
                            }
                        }
                    }
                    let snapshot = new_state.files.clone_inner();
                    *state.write_ok() = new_state;
                    for (depot, rec) in snapshot {
                        let _ = write_archive_record(
                            root,
                            &depot,
                            &rec.content,
                            &rec.content_id,
                        );
                    }
                    save_state(root, state);
                    // Replacing the whole snapshot is a state change by
                    // definition; this direct record is not covered by the
                    // request guard (fc-loadstate is an auth handshake).
                    audit_command(
                        &user,
                        &client,
                        "fc-loadstate",
                        &Message::new(),
                        peer,
                        AUDIT_STATE_CHANGED,
                    );
                }
                send_release(&mut stream)?;
            }

            "protocol" => {
                let sec: u32 = {
                    let st = state.read_ok();
                    configured_security(&st)
                };
                send_protocol_reply(&mut stream, &msg, sec)?;
            }

            // The client asks who it is (first contact for an unknown user).
            // Reply with a capabilities/format notice, then the terminator.
            "user-discover" => {
                let mut fi = Message::new();
                fi.put("unicode", "disabled").put("func", "client-FstatInfo");
                send(&mut stream, &fi)?;
                send_release(&mut stream)?;
            }

            "user-info" => {
                let (client_root, client_known) = {
                    let st = state.read_ok();
                    match st.clients.get(&client) {
                        Some(spec) => (spec_field(spec, "Root").unwrap_or_else(|| cwd.clone()), true),
                        None => (cwd.clone(), false),
                    }
                };
                send_info(
                    &mut stream, root, &peer, &local, &started, &host, &user, &client, &cwd,
                    &client_root, client_known,
                )?;
            }

            "user-depots" => send_depots(&mut stream, state, &user)?,

            "user-depot" => {
                let args = msg.args();
                let name = last_nonflag_arg(&msg).unwrap_or_else(|| "depot".to_string());
                if args.iter().any(|a| *a == b"-i".as_slice()) {
                    if !require_super(&mut stream, state, &user)? {
                        continue;
                    }
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("user", user.as_str())
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateDepotSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else if args.iter().any(|a| *a == b"-d".as_slice()) {
                    if !require_super(&mut stream, state, &user)? {
                        continue;
                    }
                    let has_repos = {
                        let st = state.write_ok();
                        let prefix = format!("//{}/", name);
                        st.repos.keys().any(|r| r.starts_with(&prefix))
                    };
                    if has_repos {
                        let prog = program_label(&prog);
                        send_message_line(
                            &mut stream,
                            "839204982",
                            &format!("Depot %depot% isn't empty of repos. One or more repos are still present in the depot directory. Display the existing repos with {prog} repos -e //%depot%/.... Delete those repos using {prog} repo -d, then retry the depot deletion."),
                            &[("depot", &name)],
                        )?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    let has_streams = {
                        let st = state.write_ok();
                        let prefix = format!("//{}/", name);
                        st.streams.keys().any(|s| s.starts_with(&prefix))
                    };
                    if has_streams {
                        send_message_line(
                            &mut stream,
                            "822418159",
                            "Depot '%depot%' is the location of existing streams; cannot delete until they are removed.",
                            &[("depot", &name)],
                        )?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    let non_empty = {
                        let st = state.write_ok();
                        st.files.keys().any(|d| d.starts_with(&format!("//{}/", name)))
                            || st.archives.iter().any(|e| e.archive_path.starts_with(&format!("//{}/", name)))
                    };
                    if non_empty {
                        let fmt = if program_label(&prog) == "fcc" {
                            "Depot %depot% isn't empty. All file revisions and lazy copy references from other depots must be removed before the depot can be deleted."
                        } else {
                            "Depot %depot% isn't empty. To delete a depot, all file revisions must be removed and all lazy copy references from other depots must be severed. Use 'p4 obliterate' or 'p4 snap' to break file linkages from other depots, then clear this depot with 'p4 obliterate', then retry the deletion."
                        };
                        send_message_line(
                            &mut stream,
                            "822417475",
                            fmt,
                            &[("depot", &name)],
                        )?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    let existed = state.write_ok().depots.remove(&name).is_some();
                    let fmt = if existed {
                        "%domainType% %domainName% deleted."
                    } else {
                        "%domainType% '%domainName%' doesn't exist."
                    };
                    send_message_line(
                        &mut stream,
                        "301996260",
                        fmt,
                        &[("domainType", "Depot"), ("domainName", &name)],
                    )?;
                    send_release(&mut stream)?;
                } else {
                    let existing = { state.read_ok().depots.get(&name).cloned() };
                    let data = match existing {
                        Some(d) => format!(
                            "# A ForceCraft Depot Specification.\n#\n\nDepot:\t{}\n\nDate:\t{}\n\nDescription:\n\t{}\n\nType:\t{}\n\nMap:\t{}\n{}",
                            d.name,
                            fmt_date_time(d.time),
                            d.description,
                            if d.kind.is_empty() { "local" } else { &d.kind },
                            d.map,
                            if d.kind == "stream" {
                                format!("\nStreamDepth:\t{}\n", if d.stream_depth.is_empty() { "1" } else { &d.stream_depth })
                            } else {
                                String::new()
                            }
                        ),
                        None if name == "depot" => format!(
                            "# A ForceCraft Depot Specification.\n#\n\nDepot:\tdepot\n\nDate:\t{}\n\nDescription:\n\tDefault depot\n\nType:\tlocal\n\nMap:\tdepot/...\n",
                            fmt_date_time(unix_now())
                        ),
                        None => format!(
                            "# A ForceCraft Depot Specification.\n#\n\nDepot:\t{}\n\nDate:\t{}\n\nDescription:\n\t<enter description here>\n\nType:\tlocal\n\nMap:\t{}/...\n",
                            name,
                            fmt_date_time(unix_now()),
                            name
                        ),
                    };
                    send_spec(&mut stream, &data)?;
                }
            }

            "dm-UpdateDepotSpec" => {
                if !require_super(&mut stream, state, &user)? {
                    continue;
                }
                if let Some(data) = msg.get(b"data") {
                    let spec = String::from_utf8_lossy(data).into_owned();
                    let name = spec_field(&spec, "Depot").unwrap_or_else(|| "depot".to_string());
                    let desc = spec_field(&spec, "Description").unwrap_or_default();
                    let kind = spec_field(&spec, "Type").unwrap_or_else(|| "local".to_string());
                    let map = spec_field(&spec, "Map").unwrap_or_else(|| format!("{}/...", name));
                    let stream_depth = spec_field(&spec, "StreamDepth").unwrap_or_default();
                    state.write_ok().depots.insert(
                        name.clone(),
                        DepotRecord { name: name.clone(), time: unix_now(), description: desc, kind, map, stream_depth },
                    );
                    send_message_line(
                        &mut stream,
                        "301996258",
                        "%domainType% %domainName% saved.",
                        &[("domainType", "Depot"), ("domainName", &name)],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-files" => {
                send_files(&mut stream, state, root, &client, &user, &msg)?;
            }

            "user-fstat" => {
                let args = msg.args();
                let mut pattern = String::new();
                let mut index = 0;
                while index < args.len() {
                    let arg = String::from_utf8_lossy(args[index]).into_owned();
                    if arg == "-T" {
                        index += 2;
                        continue;
                    }
                    if !arg.starts_with('-') {
                        pattern = arg;
                    }
                    index += 1;
                }
                send_fstat(&mut stream, state, root, &client, &cwd, &user, &pattern, &msg, allow_local_io)?;
            }

            "user-cstat" => {
                let mut changes: Vec<u32> = {
                    let st = state.read_ok();
                    st.changes
                        .iter()
                        .filter(|(_, c)| c.status.is_empty() || c.status == "submitted")
                        .map(|(n, _)| *n)
                        .collect()
                };
                changes.sort();
                for n in changes {
                    let mut m = Message::new();
                    m.put("change", n.to_string())
                        .put("status", "have")
                        .put("func", "client-FstatInfo");
                    send(&mut stream, &m)?;
                }
                send_release(&mut stream)?;
            }

            "user-changes" | "user-changelists" => send_changes(&mut stream, state, &msg)?,

            "user-users" => send_users(&mut stream, state, &msg)?,

            "user-user" => {
                let args = msg.args();
                let name = last_nonflag_arg(&msg).unwrap_or_else(|| user.clone());
                if name != user && (args.iter().any(|a| *a == b"-i".as_slice()) || args.iter().any(|a| *a == b"-d".as_slice())) {
                    if !require_super(&mut stream, state, &user)? {
                        continue;
                    }
                }
                if args.iter().any(|a| *a == b"-i".as_slice()) {
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("user", name.as_str())
                        .put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateUserSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else if args.iter().any(|a| *a == b"-d".as_slice()) {
                    let exists = {
                        let mut st = state.write_ok();
                        st.provisioned_users.remove(&name);
                        st.user_specs.remove(&name).is_some() | st.users.remove(&name).is_some()
                    };
                    if exists {
                        send_message_line(&mut stream, "285219171", "User %user% deleted.", &[("user", &name)])?;
                    } else {
                        send_message_line(&mut stream, "822221158", "User %user% doesn't exist.", &[("user", &name)])?;
                    }
                    send_release(&mut stream)?;
                } else {
                    send_user_spec(&mut stream, state, &name)?;
                }
            }

            "dm-UpdateUserSpec" => {
                if let Some(data) = msg.get(b"data") {
                    let spec = String::from_utf8_lossy(data).into_owned();
                    let name = spec_field(&spec, "User").unwrap_or_else(|| user.clone());
                    let email = spec_field(&spec, "Email").unwrap_or_default();
                    let full_name = spec_field(&spec, "FullName").unwrap_or_default();
                    if name != user && !require_super(&mut stream, state, &user)? {
                        continue;
                    }
                    let requested = msg.get_str("user").unwrap_or_default().to_string();
                    if name == user && !requested.is_empty() && requested != name {
                        send_message_line(
                            &mut stream,
                            "822155348",
                            "User name can't be changed from '%user%'.",
                            &[("user", &requested)],
                        )?;
                    } else {
                        let mut st = state.write_ok();
                        let time = unix_now();
                        st.provisioned_users.insert(name.clone());
                        st.user_specs.insert(
                            name.clone(),
                            UserRecord {
                                name: name.clone(),
                                email: email.clone(),
                                full_name,
                                update: time,
                                access: time,
                            },
                        );
                        st.users.insert(name.clone(), email);
                        drop(st);
                        send_message_line(&mut stream, "285219172", "User %user% saved.", &[("user", &name)])?;
                    }
                }
                send_release(&mut stream)?;
            }

            "user-groups" => {
                let member = last_nonflag_arg(&msg);
                let records = { state.read_ok().groups.clone() };
                let mut groups: Vec<String> = records
                    .into_iter()
                    .filter(|(_, g)| match &member {
                        Some(u) => g.users.iter().any(|m| m == u) || g.owners.iter().any(|m| m == u),
                        None => true,
                    })
                    .map(|(name, _)| name)
                    .collect();
                groups.sort();
                for g in groups {
                    send_message_line(&mut stream, "285219062", "%group%", &[("group", &g)])?;
                }
                send_release(&mut stream)?;
            }

            "user-counters" => send_counters(&mut stream, state)?,

            "user-counter" => {
                let args = msg.args();
                let force = args.iter().any(|a| *a == b"-f".as_slice());
                if force {
                    let allowed = {
                        let st = state.read_ok();
                        is_admin_user(&st, &user)
                    };
                    if !allowed {
                        deny_permission(&mut stream)?;
                        send_release(&mut stream)?;
                        continue;
                    }
                }
                let positional: Vec<String> = args
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .filter(|a| !a.starts_with('-'))
                    .collect();
                let name = positional.first().cloned().unwrap_or_default();
                let value = positional.get(1).cloned();
                send_counter(&mut stream, state, &user, &name, value.as_deref())?;
            }

            "user-dirs" => {
                let pattern = first_arg(&msg);
                if pattern.contains("...") {
                    let prog = program_label(&prog);
                    send_message_line(
                        &mut stream,
                        "805379124",
                        &format!("Wildcard ... not allowed by '{prog} dirs'. Use * instead."),
                        &[],
                    )?;
                    send_release(&mut stream)?;
                    continue;
                }
                let prefix = pattern.trim_end_matches('*');
                let st = state.read_ok();
                let mut dirs: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
                for depot in st.files.keys() {
                    if !has_list_access(&st, &user, depot) {
                        continue;
                    }
                    if let Some(rest) = depot.strip_prefix(prefix) {
                        if let Some(pos) = rest.find('/') {
                            dirs.insert(format!("{}{}", prefix, &rest[..pos]));
                        }
                    }
                }
                drop(st);
                for d in dirs {
                    send_message_line(&mut stream, "285219025", "%dirName%", &[("dirName", &d)])?;
                }
                send_release(&mut stream)?;
            }

            "user-sizes" => send_sizes(&mut stream, state, &msg, &user)?,

            "user-label" => {
                let args = msg.args();
                if args.iter().any(|a| *a == b"-i".as_slice()) {
                    let allowed = {
                        let st = state.write_ok();
                        has_level_somewhere(&st, &user, 3)
                    };
                    if !allowed {
                        deny_permission(&mut stream)?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("user", user.as_str())
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateLabelSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else {
                    let name = last_nonflag_arg(&msg);
                    if args.iter().any(|a| *a == b"-d".as_slice()) {
                        if let Some(n) = name.as_ref() {
                            let allowed = {
                                let st = state.write_ok();
                                match st.label_specs.get(n) {
                                    Some(l) => l.owner == user || is_super_user(&st, &user),
                                    None => true,
                                }
                            };
                            if !allowed {
                                deny_permission(&mut stream)?;
                                send_release(&mut stream)?;
                                continue;
                            }
                        }
                        let deleted = name
                            .as_ref()
                            .map(|n| {
                                let mut st = state.write_ok();
                                st.labels.remove(n);
                                st.label_revs.remove(n);
                                st.label_specs.remove(n).is_some()
                            })
                            .unwrap_or(false);
                        if deleted {
                            send_message_line(
                                &mut stream,
                                "301996260",
                                "%domainType% %domainName% deleted.",
                                &[("domainType", "Label"), ("domainName", name.as_deref().unwrap_or(""))],
                            )?;
                        } else {
                            send_message_line(
                                &mut stream,
                                "822220069",
                                "%name% - no such label.",
                                &[("name", name.as_deref().unwrap_or(""))],
                            )?;
                        }
                        send_release(&mut stream)?;
                    } else {
                        let existing = name
                            .as_ref()
                            .and_then(|n| state.read_ok().label_specs.get(n).cloned());
                        let data = match existing {
                            Some(l) => format!(
                                "# A ForceCraft Label Specification.\n#\n\nLabel:\t{}\n\nUpdate:\t{}\n\nAccess:\t{}\n\nOwner:\t{}\n\nDescription:\n\t{}\n\nOptions:\t{}\n\nView:\n{}\n",
                                l.name,
                                fmt_date_time(l.time),
                                fmt_date_time(l.time),
                                l.owner,
                                l.description,
                                if l.options.is_empty() { "unlocked noautoreload" } else { &l.options },
                                l.view.lines().map(|s| format!("\t{}", s.trim())).collect::<Vec<_>>().join("\n")
                            ),
                            None => format!(
                                "# A ForceCraft Label Specification.\n#\n\nLabel:\t{}\n\nOwner:\t{}\n\nDescription:\n\tCreated by {}.\n\nOptions:\tunlocked noautoreload\n\nView:\n\t//depot/...\n",
                                name.unwrap_or_else(|| "newlabel".to_string()),
                                user,
                                user
                            ),
                        };
                        send_spec(&mut stream, &data)?;
                    }
                }
            }

            "dm-UpdateLabelSpec" => {
                let allowed = {
                    let st = state.write_ok();
                    has_level_somewhere(&st, &user, 3)
                };
                if !allowed {
                    deny_permission(&mut stream)?;
                    send_release(&mut stream)?;
                    continue;
                }
                if let Some(data) = msg.get(b"data") {
                    let spec = String::from_utf8_lossy(data).into_owned();
                    let name = spec_field(&spec, "Label").unwrap_or_else(|| "newlabel".to_string());
                    let allowed = {
                        let st = state.write_ok();
                        match st.label_specs.get(&name) {
                            Some(l) => l.owner == user || is_super_user(&st, &user),
                            None => true,
                        }
                    };
                    if !allowed {
                        deny_permission(&mut stream)?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    let owner = spec_field(&spec, "Owner").unwrap_or_else(|| user.clone());
                    let desc = spec_field(&spec, "Description").unwrap_or_default();
                    let mut options = spec_field(&spec, "Options").unwrap_or_else(|| "unlocked noautoreload".to_string());
                    if !options.contains("noautoreload") {
                        options = format!("{} noautoreload", options.trim());
                    }
                    let view = spec_field(&spec, "View").unwrap_or_else(|| "//depot/...".to_string());
                    state.write_ok().label_specs.insert(
                        name.clone(),
                        LabelRecord {
                            name: name.clone(),
                            owner,
                            time: unix_now(),
                            description: desc,
                            options,
                            view,
                        },
                    );
                    send_message_line(
                        &mut stream,
                        "301996258",
                        "%domainType% %domainName% saved.",
                        &[("domainType", "Label"), ("domainName", &name)],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-labels" => {
                let args = msg.args();
                if wants_unloaded_list(&args) {
                    let archived = state.read_ok().archived_labels.clone_inner();
                    send_archived_labels(&mut stream, &archived)?;
                    send_release(&mut stream)?;
                    continue;
                }
                let (mut specs, files, archived) = {
                    let st = state.read_ok();
                    (
                        st.label_specs.clone(),
                        st.labels.clone(),
                        st.archived_labels.clone(),
                    )
                };
                // Labels created implicitly by labelsync/tag get a default spec.
                for name in files.keys() {
                    if archived.contains_key(name) {
                        continue;
                    }
                    specs.entry(name.clone()).or_insert_with(|| LabelRecord {
                        name: name.clone(),
                        owner: user.clone(),
                        time: unix_now(),
                        description: format!("Created by {}.", user),
                        options: "unlocked noautoreload".to_string(),
                        view: "//depot/...".to_string(),
                    });
                }
                let mut specs: Vec<LabelRecord> = specs
                    .into_values()
                    .filter(|label| !archived.contains_key(&label.name))
                    .collect();
                specs.sort_by(|a, b| a.name.cmp(&b.name));
                for l in specs {
                    let desc = if l.description.is_empty() {
                        String::new()
                    } else {
                        format!("{} ", l.description)
                    };
                    send_message_line(
                        &mut stream,
                        "335550694",
                        "%domainType% %domainName% %updateDate% '%description%'",
                        &[
                            ("domainType", "Label"),
                            ("domainName", &l.name),
                            ("updateDate", &fmt_date(l.time)),
                            ("description", &desc),
                        ],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-branch" => {
                let args = msg.args();
                if args.iter().any(|a| *a == b"-i".as_slice()) {
                    let allowed = {
                        let st = state.write_ok();
                        has_level_somewhere(&st, &user, 3)
                    };
                    if !allowed {
                        deny_permission(&mut stream)?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("user", user.as_str())
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateBranchSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else {
                    let name = last_nonflag_arg(&msg);
                    if args.iter().any(|a| *a == b"-d".as_slice()) {
                        if let Some(n) = name.as_ref() {
                            let allowed = {
                                let st = state.write_ok();
                                match st.branches.get(n) {
                                    Some(b) => b.owner == user || is_super_user(&st, &user),
                                    None => true,
                                }
                            };
                            if !allowed {
                                deny_permission(&mut stream)?;
                                send_release(&mut stream)?;
                                continue;
                            }
                        }
                        let deleted = name
                            .as_ref()
                            .map(|n| state.write_ok().branches.remove(n).is_some())
                            .unwrap_or(false);
                        if deleted {
                            send_message_line(
                                &mut stream,
                                "301996260",
                                "%domainType% %domainName% deleted.",
                                &[("domainType", "Branch"), ("domainName", name.as_deref().unwrap_or(""))],
                            )?;
                        } else {
                            send_message_line(
                                &mut stream,
                                "822220069",
                                "%name% - no such branch.",
                                &[("name", name.as_deref().unwrap_or(""))],
                            )?;
                        }
                        send_release(&mut stream)?;
                    } else {
                        let existing = name
                            .as_ref()
                            .and_then(|n| state.read_ok().branches.get(n).cloned());
                        let data = match existing {
                            Some(b) => format!(
                                "# A ForceCraft Branch Specification.\n#\n\nBranch:\t{}\n\nUpdate:\t{}\n\nAccess:\t{}\n\nOwner:\t{}\n\nDescription:\n\t{}\n\nOptions:\t{}\n\nView:\n{}\n",
                                b.name,
                                fmt_date_time(b.time),
                                fmt_date_time(b.time),
                                b.owner,
                                b.description,
                                if b.options.is_empty() { "unlocked" } else { &b.options },
                                b.view.lines().map(|l| format!("\t{}", l.trim())).collect::<Vec<_>>().join("\n")
                            ),
                            None => format!(
                                "# A ForceCraft Branch Specification.\n#\n\nBranch:\t{}\n\nOwner:\t{}\n\nDescription:\n\tCreated by {}.\n\nOptions:\tunlocked\n\nView:\n\t//depot/... //depot/...\n",
                                name.unwrap_or_else(|| "newbranch".to_string()),
                                user,
                                user
                            ),
                        };
                        send_spec(&mut stream, &data)?;
                    }
                }
            }

            "dm-UpdateBranchSpec" => {
                let allowed = {
                    let st = state.write_ok();
                    has_level_somewhere(&st, &user, 3)
                };
                if !allowed {
                    deny_permission(&mut stream)?;
                    send_release(&mut stream)?;
                    continue;
                }
                if let Some(data) = msg.get(b"data") {
                    let spec = String::from_utf8_lossy(data).into_owned();
                    let name = spec_field(&spec, "Branch").unwrap_or_else(|| "newbranch".to_string());
                    let allowed = {
                        let st = state.write_ok();
                        match st.branches.get(&name) {
                            Some(b) => b.owner == user || is_super_user(&st, &user),
                            None => true,
                        }
                    };
                    if !allowed {
                        deny_permission(&mut stream)?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    let owner = spec_field(&spec, "Owner").unwrap_or_else(|| user.clone());
                    let desc = spec_field(&spec, "Description").unwrap_or_default();
                    let options = spec_field(&spec, "Options").unwrap_or_else(|| "unlocked".to_string());
                    let view = spec_field(&spec, "View").unwrap_or_default();
                    state.write_ok().branches.insert(
                        name.clone(),
                        BranchRecord {
                            name: name.clone(),
                            owner,
                            time: unix_now(),
                            description: desc,
                            options,
                            view,
                        },
                    );
                    send_message_line(
                        &mut stream,
                        "301996258",
                        "%domainType% %domainName% saved.",
                        &[("domainType", "Branch"), ("domainName", &name)],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-branches" => {
                let branches: Vec<BranchRecord> =
                    { state.read_ok().branches.values().cloned().collect() };
                let mut branches = branches;
                branches.sort_by(|a, b| a.name.cmp(&b.name));
                for b in branches {
                    let desc = if b.description.is_empty() {
                        String::new()
                    } else {
                        format!("{} ", b.description)
                    };
                    send_message_line(
                        &mut stream,
                        "335550694",
                        "%domainType% %domainName% %updateDate% '%description%'",
                        &[
                            ("domainType", "Branch"),
                            ("domainName", &b.name),
                            ("updateDate", &fmt_date(b.time)),
                            ("description", &desc),
                        ],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-job" => {
                let args = msg.args();
                if args.iter().any(|a| *a == b"-i".as_slice()) {
                    let allowed = {
                        let st = state.write_ok();
                        has_level_somewhere(&st, &user, 3)
                    };
                    if !allowed {
                        deny_permission(&mut stream)?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("user", user.as_str())
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateJobSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else if args.iter().any(|a| *a == b"-d".as_slice()) {
                    let allowed = {
                        let st = state.write_ok();
                        has_level_somewhere(&st, &user, 3)
                    };
                    if !allowed {
                        deny_permission(&mut stream)?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    let name = last_nonflag_arg(&msg).unwrap_or_default();
                    let mut st = state.write_ok();
                    let existed = st.jobs.remove(&name).is_some();
                    st.fixes.remove(&name);
                    drop(st);
                    if existed {
                        send_message_line(&mut stream, "285219084", "Job %job% deleted.", &[("job", &name)])?;
                    } else {
                        send_message_line(&mut stream, "822220839", "Job '%job%' unknown - use 'job' to create it.", &[("job", &name)])?;
                    }
                    send_release(&mut stream)?;
                } else {
                    let name = last_nonflag_arg(&msg);
                    let existing = name.as_ref().and_then(|n| state.read_ok().jobs.get(n).cloned());
                    let data = match existing {
                        Some(j) => format!(
                            "# A ForceCraft Job Specification.\n#\n\nJob:\t{}\n\nStatus:\t{}\n\nUser:\t{}\n\nDate:\t{}\n\nDescription:\n\t{}\n",
                            j.name, j.status, j.user, fmt_date_time(j.time), j.description
                        ),
                        None => format!(
                            "# A ForceCraft Job Specification.\n#\n\nJob:\t{}\n\nStatus:\topen\n\nUser:\t{}\n\nDescription:\n\t<enter description here>\n\n",
                            name.unwrap_or_else(|| "new".to_string()),
                            user
                        ),
                    };
                    send_spec(&mut stream, &data)?;
                }
            }

            "dm-UpdateJobSpec" => {
                let allowed = {
                    let st = state.write_ok();
                    has_level_somewhere(&st, &user, 3)
                };
                if !allowed {
                    deny_permission(&mut stream)?;
                    send_release(&mut stream)?;
                    continue;
                }
                if let Some(data) = msg.get(b"data") {
                    let spec = String::from_utf8_lossy(data).into_owned();
                    let name = spec_field(&spec, "Job").unwrap_or_else(|| "new".to_string());
                    let status = spec_field(&spec, "Status").unwrap_or_else(|| "open".to_string());
                    let job_user = spec_field(&spec, "User").unwrap_or_else(|| user.clone());
                    let desc = spec_field(&spec, "Description").unwrap_or_default();
                    let mut st = state.write_ok();
                    let actual = if name == "new" || name.is_empty() {
                        let mut n = st.jobs.len() + 1;
                        loop {
                            let candidate = format!("job{:06}", n);
                            if !st.jobs.contains_key(&candidate) {
                                break candidate;
                            }
                            n += 1;
                        }
                    } else {
                        name
                    };
                    let time = st
                        .jobs
                        .get(&actual)
                        .map(|j| j.time)
                        .unwrap_or_else(unix_now);
                    st.jobs.insert(
                        actual.clone(),
                        JobRecord {
                            name: actual.clone(),
                            status,
                            user: job_user,
                            time,
                            description: desc,
                        },
                    );
                    drop(st);
                    send_message_line(&mut stream, "285219082", "Job %job% saved.", &[("job", &actual)])?;
                }
                send_release(&mut stream)?;
            }

            "user-jobs" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let max = flag_value(&msg.args(), "-m")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(usize::MAX);
                let long = args.iter().any(|a| a == "-l");
                let mut filters: Vec<String> = Vec::new();
                let mut i = 0;
                while i < args.len() {
                    if args[i] == "-e" {
                        if let Some(v) = args.get(i + 1) {
                            filters.push(v.clone());
                        }
                        i += 2;
                        continue;
                    }
                    i += 1;
                }
                let jobs: Vec<JobRecord> = { state.read_ok().jobs.values().cloned().collect() };
                let mut jobs: Vec<JobRecord> = jobs
                    .into_iter()
                    .filter(|j| {
                        filters.is_empty()
                            || filters.iter().any(|f| {
                                if let Some((field, value)) = f.split_once('=') {
                                    match field.to_ascii_lowercase().as_str() {
                                        "status" => j.status == value,
                                        "user" => j.user == value,
                                        "description" => j.description.contains(value),
                                        _ => true,
                                    }
                                } else {
                                    true
                                }
                            })
                    })
                    .collect();
                jobs.sort_by(|a, b| a.name.cmp(&b.name));
                jobs.truncate(max);
                for j in jobs {
                    let desc = if j.description.is_empty() {
                        String::new()
                    } else if long {
                        format!("\n\n\t{}\n", j.description.replace('\n', "\n\t"))
                    } else {
                        format!(" '{} '", j.description)
                    };
                    send_message_line(
                        &mut stream,
                        "352327949",
                        "%job%[ on %date%][ by %user%][ *%status%*][%description%]",
                        &[
                            ("job", &j.name),
                            ("date", &fmt_date(j.time)),
                            ("user", &j.user),
                            ("status", &j.status),
                            ("description", &desc),
                        ],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-protect" => {
                if !require_super(&mut stream, state, &user)? {
                    continue;
                }
                if msg.args().iter().any(|a| *a == b"-i".as_slice()) {
                    if !require_super(&mut stream, state, &user)? {
                        continue;
                    }
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("user", user.as_str())
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateProtectSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else {
                    let stored = { state.read_ok().protects.clone() };
                    let table = stored;
                    let body = table
                        .lines()
                        .map(|l| format!("\t{}", l.trim()))
                        .collect::<Vec<_>>()
                        .join("\n");
                    send_spec(&mut stream, &format!(
                        "# A ForceCraft Protections Specification.\n#\n#  Protections: a list of access rules.\n#\n\nProtections:\n{}\n",
                        body
                    ))?;
                }
            }

            "dm-UpdateProtectSpec" => {
                if !require_super(&mut stream, state, &user)? {
                    continue;
                }
                if let Some(data) = msg.get(b"data") {
                    let spec = String::from_utf8_lossy(data).into_owned();
                    let table = spec_field(&spec, "Protections").unwrap_or_default();
                    {
                        let mut st = state.write_ok();
                        if st.protects != table {
                            st.protects = table;
                            note_state_mutation();
                        }
                        // An explicit table supersedes the invisible bootstrap
                        // identity; the table (or FORCECRAFT_SUPERUSER) is now
                        // the only source of super.
                        if !st.protects.trim().is_empty() {
                            if st.bootstrap_super.take().is_some() {
                                note_state_mutation();
                            }
                            if !st.protects_seeded {
                                st.protects_seeded = true;
                                note_state_mutation();
                            }
                        }
                    }
                    send_message_line(&mut stream, "268441906", "Protections saved.", &[])?;
                }
                send_release(&mut stream)?;
            }

            "user-protects" => {
                let stored = { state.read_ok().protects.clone() };
                if stored.trim().is_empty() {
                    send_message_line(
                        &mut stream,
                        "807606728",
                        "Protections table is empty.",
                        &[],
                    )?;
                    send_release(&mut stream)?;
                    continue;
                }
                let table = stored;
                for line in table.lines() {
                    let parts: Vec<&str> = line.split_whitespace().collect();
                    if parts.len() >= 5 {
                        let perm = parts[0];
                        let isgroup = parts[1];
                        let who = parts[2];
                        let ip = parts[3];
                        let path = parts[4];
                        send_message_line(
                            &mut stream,
                            "369105336",
                            "%perm% %isgroup% %user% %ipaddr% %mapFlag%%depotFile%",
                            &[
                                ("perm", perm),
                                ("isgroup", isgroup),
                                ("user", who),
                                ("ipaddr", ip),
                                ("mapFlag", ""),
                                ("depotFile", path),
                            ],
                        )?;
                    }
                }
                send_release(&mut stream)?;
            }

            "user-group" => {
                let args = msg.args();
                let name = last_nonflag_arg(&msg).unwrap_or_default();
                if args.iter().any(|a| *a == b"-i".as_slice() || *a == b"-d".as_slice()) {
                    if !require_super(&mut stream, state, &user)? {
                        continue;
                    }
                }
                if args.iter().any(|a| *a == b"-i".as_slice()) {
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("user", user.as_str())
                        .put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateGroupSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else if args.iter().any(|a| *a == b"-d".as_slice()) {
                    let existed = state.write_ok().groups.remove(&name).is_some();
                    if existed {
                        send_message_line(&mut stream, "285219059", "Group %group% deleted.", &[("group", &name)])?;
                    } else {
                        send_message_line(&mut stream, "822220872", "Group '%group%' doesn't exist.", &[("group", &name)])?;
                    }
                    send_release(&mut stream)?;
                } else {
                    send_group_spec(&mut stream, state, &name)?;
                }
            }

            "dm-UpdateGroupSpec" => {
                if !require_super(&mut stream, state, &user)? {
                    continue;
                }
                if let Some(data) = msg.get(b"data") {
                    let spec = String::from_utf8_lossy(data).into_owned();
                    let name = spec_field(&spec, "Group").unwrap_or_default();
                    let desc = spec_field(&spec, "Description").unwrap_or_default();
                    let max_results = spec_field(&spec, "MaxResults").unwrap_or_else(|| "unset".to_string());
                    let owners = spec_field(&spec, "Owners")
                        .map(|v| v.lines().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
                        .unwrap_or_default();
                    let members = spec_field(&spec, "Users")
                        .map(|v| v.lines().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
                        .unwrap_or_default();
                    let subgroups = spec_field(&spec, "Subgroups")
                        .map(|v| v.lines().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
                        .unwrap_or_default();
                    let mut st = state.write_ok();
                    let created = !st.groups.contains_key(&name);
                    st.groups.insert(
                        name.clone(),
                        GroupRecord {
                            name: name.clone(),
                            description: desc,
                            max_results,
                            owners,
                            users: members,
                            subgroups,
                        },
                    );
                    drop(st);
                    let (code, fmt) = if created {
                        ("285219057", "Group %group% created.")
                    } else {
                        ("285219058", "Group %group% saved.")
                    };
                    send_message_line(&mut stream, code, fmt, &[("group", &name)])?;
                }
                send_release(&mut stream)?;
            }

            "user-describe" => {
                let num = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a))
                    .filter(|a| !a.starts_with('-'))
                    .last()
                    .and_then(|a| a.parse::<u32>().ok());
                send_describe(&mut stream, state, root, num, &msg, &user)?;
            }

            "user-grep" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let ignore_case = args.iter().any(|a| a == "-i");
                let invert = args.iter().any(|a| a == "-v");
                let show_numbers = args.iter().any(|a| a == "-n");
                let names_only = args.iter().any(|a| a == "-l" || a == "-L");
                let without_names = args.iter().any(|a| a == "-L");
                let mut pattern = String::new();
                let mut files: Vec<String> = Vec::new();
                let mut i = 0;
                let mut saw_e = false;
                while i < args.len() {
                    if args[i] == "-e" {
                        if let Some(v) = args.get(i + 1) {
                            pattern = v.clone();
                            saw_e = true;
                            i += 2;
                            continue;
                        }
                    }
                    if !args[i].starts_with('-') {
                        if saw_e {
                            files.push(args[i].clone());
                        } else if pattern.is_empty() {
                            pattern = args[i].clone();
                        } else {
                            files.push(args[i].clone());
                        }
                    }
                    i += 1;
                }
                if pattern.is_empty() || files.is_empty() {
                    send_message_line(&mut stream, "805379499", "Usage: %'grep [ -a -i -n -A after -B before -C context -t -s ] [ -v | -l | -L ] [ -F | -G ] -e pattern files ...'%", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let needle = if ignore_case { pattern.to_lowercase() } else { pattern.clone() };
                let mut paths: Vec<(String, FileRecord)> = {
                    let st = state.read_ok();
                    st.files
                        .iter()
                        .filter(|(depot, _)| files.iter().any(|p| depot_matches(p, depot)))
                        .filter(|(depot, _)| has_read_access(&st, &user, depot))
                        .map(|(depot, record)| (depot.clone(), record.without_content()))
                        .collect()
                };
                paths.sort_by(|a, b| a.0.cmp(&b.0));
                for (depot, rec) in paths {
                    let Some(text) = load_text_content(
                        root,
                        &rec.content,
                        rec.content_size,
                        &rec.content_id,
                        rec.head_type.starts_with("binary"),
                    ) else {
                        continue;
                    };
                    let mut matched_any = false;
                    for (n, line) in text.lines().enumerate() {
                        let hay = if ignore_case { line.to_lowercase() } else { line.to_string() };
                        let hit = hay.contains(&needle) != invert;
                        if hit {
                            matched_any = true;
                            if names_only {
                                break;
                            }
                            let rev = format!("#{}", rec.head_rev);
                            if show_numbers {
                                send_message_line(&mut stream, "369105429", "%depotFile%%depotRev%%separator1%%linenumber%%separator2%%linecontent%", &[
                                    ("depotFile", &depot),
                                    ("depotRev", &rev),
                                    ("separator1", ":"),
                                    ("linenumber", &(n + 1).to_string()),
                                    ("separator2", ":"),
                                    ("linecontent", line),
                                ])?;
                            } else {
                                send_message_line(&mut stream, "335550995", "%depotFile%%depotRev%%separator%%linecontent%", &[
                                    ("depotFile", &depot),
                                    ("depotRev", &rev),
                                    ("separator", ":"),
                                    ("linecontent", line),
                                ])?;
                            }
                        }
                    }
                    if names_only && matched_any != without_names {
                        send_message_line(&mut stream, "301996564", "%depotFile%%depotRev%", &[("depotFile", &depot), ("depotRev", &format!("#{}", rec.head_rev))])?;
                    }
                }
                send_release(&mut stream)?;
            }

            "user-print" => {
                send_print(&mut stream, state, root, &user, &msg)?;
            }

            "user-filelog" => {
                let args = msg.args();
                let mut pattern = String::new();
                let mut index = 0;
                while index < args.len() {
                    let arg = String::from_utf8_lossy(args[index]).into_owned();
                    if arg == "-m" {
                        index += 2;
                        continue;
                    }
                    if !arg.starts_with('-') {
                        pattern = arg;
                    }
                    index += 1;
                }
                send_filelog(&mut stream, state, root, &pattern, &msg, &user)?;
            }

            "user-annotate" => {
                let pattern = first_arg(&msg);
                send_annotate(&mut stream, state, root, &pattern, &user)?;
            }

            "user-opened" => send_opened(&mut stream, state, &client, &user, &msg)?,

            "user-have" => send_have(&mut stream, state, &client)?,

            "user-where" => {
                let pattern = first_arg(&msg);
                send_where(&mut stream, state, &client, &cwd, &pattern)?;
            }

            "user-change" | "user-changelist" => {
                let args = msg.args();
                let is_input = args.iter().any(|a| *a == b"-i".as_slice());
                let is_delete = args.iter().any(|a| *a == b"-d".as_slice());
                let num = change_number_arg(&args);
                if is_delete {
                    let n = num.unwrap_or(0);
                    let mut st = state.write_ok();
                    let rec = st.changes.get(&n).cloned();
                    match rec {
                        Some(rec) if rec.status == "pending" || rec.status == "shelved" => {
                            let superuser = is_super_user(&st, &user);
                            if rec.user != user && !superuser {
                                drop(st);
                                send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                                send_release(&mut stream)?;
                                continue;
                            }
                            let count = st.opened.values().filter(|o| o.change == n).count();
                            if count > 0 {
                                drop(st);
                                send_message_line(
                                    &mut stream,
                                    "301996234",
                                    "%change% has %count% open file(s) associated with it and can't be deleted.",
                                    &[("change", &format!("Change {}", n)), ("count", &count.to_string())],
                                )?;
                            } else {
                                st.changes.remove(&n);
                                drop(st);
                                send_message_line(
                                    &mut stream,
                                    "301996235",
                                    "%change% deleted.",
                                    &[("change", &format!("Change {}", n))],
                                )?;
                            }
                        }
                        _ => {
                            drop(st);
                            send_message_line(
                                &mut stream,
                                "554768749",
                                "[%argc% - no|No] such changelist.",
                                &[("argc", &n.to_string())],
                            )?;
                        }
                    }
                    send_release(&mut stream)?;
                } else if is_input {
                    // Ask the client for the change spec; it replies via `dm-UpdateChangeSpec`.
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("user", user.as_str())
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateChangeSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else {
                    send_change_form(&mut stream, state, num, &client, &user)?;
                }
            }

            "user-sync" | "user-update" => {
                let args = msg.args();
                let force = args.iter().any(|a| *a == b"-f".as_slice());
                let keep = args.iter().any(|a| *a == b"-k".as_slice());
                let preview = args.iter().any(|a| *a == b"-n".as_slice());
                let quiet = args.iter().any(|a| *a == b"-q".as_slice());
                let patterns: Vec<String> = args
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .filter(|a| !a.starts_with('-'))
                    .collect();
                // `p4 sync dir` means every file under dir. Normalize a
                // directory (depot or workspace spelling) to dir/... so a
                // folder selection transfers its contents.
                let patterns: Vec<String> = {
                    let st = state.read_ok();
                    let mut expanded = Vec::new();
                    for pattern in patterns {
                        if pattern.starts_with('@') {
                            expanded.push(pattern);
                            continue;
                        }
                        let depot = if pattern.starts_with("//") {
                            pattern.clone()
                        } else {
                            depot_for(&cwd, &pattern)
                        };
                        let trimmed = depot.trim_end_matches('/');
                        let has_children = st
                            .files
                            .keys()
                            .any(|path| path.starts_with(&format!("{trimmed}/")));
                        if !trimmed.ends_with("...")
                            && !trimmed.contains('*')
                            && has_children
                        {
                            expanded.push(format!("{trimmed}/..."));
                        } else {
                            expanded.push(depot);
                        }
                    }
                    expanded
                };
                // `sync @label` checks out the revisions recorded in a label.
                if let Some(lbl) = patterns.iter().find(|p| p.starts_with('@')).cloned() {
                    let name = lbl[1..].to_string();
                    let label_depots: Vec<String> = {
                        let st = state.read_ok();
                        if let Some(revs) = st.label_revs.get(&name) {
                            revs.keys().cloned().collect()
                        } else {
                            st.labels.get(&name).cloned().unwrap_or_default()
                        }
                    };
                    hydrate_histories(state, root, &label_depots);
                    let (label_revs, labels, files, have, have_rev): (
                        HashMap<String, HashMap<String, u32>>,
                        HashMap<String, Vec<String>>,
                        HashMap<String, FileRecord>,
                        DirtyMap<String, String>,
                        DirtyMap<String, u32>,
                    ) = {
                        let st = state.write_ok();
                        (
                            st.label_revs.clone_inner(),
                            st.labels.clone_inner(),
                            files_metadata(&st),
                            st.have.clone(),
                            st.have_rev.clone(),
                        )
                    };
                    let known = label_revs.contains_key(&name) || labels.contains_key(&name);
                    if !known {
                        send_message_line(
                            &mut stream,
                            "822351973",
                            "Invalid changelist/client/label/date '@%arg%'.",
                            &[("arg", &name)],
                        )?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    let mut revs: Vec<(String, u32)> = match label_revs.get(&name) {
                        Some(m) => m.iter().map(|(k, v)| (k.clone(), *v)).collect(),
                        None => labels
                            .get(&name)
                            .map(|list| {
                                list.iter()
                                    .map(|d| (d.clone(), files.get(d).map(|r| r.head_rev).unwrap_or(1)))
                                    .collect()
                            })
                            .unwrap_or_default(),
                    };
                    revs.sort();
                    let mut up_to_date = true;
                    for (depot, target_rev) in revs {
                        let readable = {
                            let st = state.write_ok();
                            has_read_access(&st, &user, &depot)
                        };
                        if !readable {
                            continue;
                        }
                        let Some(rec) = files.get(&depot) else { continue };
                        let Some(rv) = rec.revisions.iter().find(|r| r.rev == target_rev).cloned() else {
                            continue;
                        };
                        let Some(local) = VIEW_CTX.with(|v| v.borrow().depot_to_local(&depot)) else {
                            continue;
                        };
                        let hk = have_key(&client, &depot);
                        let current = !force && have.contains_key(&hk) && have_rev.get(&hk) == Some(&rv.rev);
                        if current {
                            continue;
                        }
                        // A forced sync of an open file that already tracks the
                        // head changes nothing; the reference reports it as
                        // up-to-date instead of re-reporting the conflict.
                        let opened_at_head = {
                            let st = state.read_ok();
                            st.opened.values().any(|open| {
                                open.client == client && open.depot_file == depot
                            }) && have_rev.get(&hk) == Some(&rv.rev)
                        };
                        if opened_at_head {
                            continue;
                        }
                        up_to_date = false;
                        let rev_str = format!("#{}", rv.rev);
                        if !preview {
                            let base_rev = have_rev.get(&hk).copied().unwrap_or(0);
                            let kept = {
                                let mut st = state.write_ok();
                                let kept = sync_keeps_opened_file(
                                    &mut st, &client, &local, &depot, rv.rev, base_rev,
                                );
                                if kept {
                                    st.have.insert(hk.clone(), local.clone());
                                    st.have_rev.insert(hk.clone(), rv.rev);
                                }
                                kept
                            };
                            if kept {
                                if !quiet {
                                    send_message_line(
                                        &mut stream,
                                        "402659753",
                                        "%depotFile%%depotRev% - is opened and not being changed",
                                        &[("depotFile", &depot), ("depotRev", &rev_str)],
                                    )?;
                                    send_message_line(
                                        &mut stream,
                                        "352327942",
                                        "... %depotFile% - must resolve %depotRev% before submitting",
                                        &[("depotFile", &depot), ("depotRev", &rev_str)],
                                    )?;
                                }
                                continue;
                            }
                        } else {
                            let mut st = state.write_ok();
                            let base_rev = have_rev.get(&hk).copied().unwrap_or(0);
                            if sync_keeps_opened_file(&mut st, &client, &local, &depot, rv.rev, base_rev)
                            {
                                continue;
                            }
                        }
                        if !quiet {
                            send_message_line(
                                &mut stream,
                                "318773594",
                                "%depotFile%%depotRev% - refreshing %localPath%",
                                &[("depotFile", &depot), ("depotRev", &rev_str), ("localPath", &local)],
                            )?;
                        }
                        if preview {
                            continue;
                        }
                        let (size, digest) = stored_size_digest(
                            &rv.content,
                            rv.content_size,
                            &rv.content_digest,
                        );
                        let size = size.to_string();
                        let mut of = Message::new();
                        of.put("path", local.as_str())
                            .put("perms", "ro")
                            .put("type", wire_file_type(&rec.head_type))
                            .put("serverSize", size.as_str())
                            .put("fileSize", size.as_str())
                            .put("digest", digest.as_str())
                            .put("handle", "sync")
                            .put("func", "client-OpenFile");
                        send(&mut stream, &of)?;
                        send_content_file_chunks(
                            &mut stream,
                            "sync",
                            root,
                            &rv.content,
                            &rv.content_id,
                        )?;
                        let mut cf = Message::new();
                        cf.put("data", "")
                            .put("commit", "")
                            .put("handle", "sync")
                            .put("func", "client-CloseFile");
                        send(&mut stream, &cf)?;
                        let token = new_token();
                        let mut have_rec = Vec::new();
                        have_rec.extend_from_slice(format!("//{}/{}", client, basename(&local)).as_bytes());
                        have_rec.push(0);
                        have_rec.extend_from_slice(depot.as_bytes());
                        have_rec.push(0);
                        have_rec.extend_from_slice(&rv.rev.to_le_bytes());
                        have_rec.extend_from_slice(&[0u8; 8]);
                        let mut ack = Message::new();
                        ack.put("haveRec", have_rec)
                            .put("action", rv.action.as_str())
                            .put("func2ext", "haveRec,action")
                            .put("func2", token.as_str())
                            .put("confirm", "dm-TookFile")
                            .put("handle", "sync")
                            .put("func", "client-Ack");
                        send(&mut stream, &ack)?;
                        let mut st = state.write_ok();
                        st.have.insert(hk.clone(), local.clone());
                        st.have_rev.insert(hk, rv.rev);
                        drop(st);
                        sync_pending += 1;
                    }
                    if up_to_date && !quiet && !preview {
                        send_message_line(
                            &mut stream,
                            "554768772",
                            "[%argc% - file(s)|File(s)] up-to-date.",
                            &[("argc", &lbl)],
                        )?;
                    }
                    fseq += 1;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                    if up_to_date || preview || sync_pending == 0 {
                        send_release(&mut stream)?;
                    }
                    continue;
                }
                // Filter metadata under the lock so a targeted sync does not
                // clone every file record in a very large repository.
                let (files, have, have_rev) = {
                    let st = state.write_ok();
                    let files: HashMap<String, FileRecord> = st
                        .files
                        .iter()
                        .filter(|(depot, _)| {
                            patterns.is_empty()
                                || patterns.iter().any(|p| {
                                    depot_matches(p, depot)
                                        || basename(p) == basename(depot)
                                        || (p.contains('*') && depot_matches(p, depot))
                                })
                        })
                        .map(|(depot, record)| (depot.clone(), record.without_content()))
                        .collect();
                    let mut have = DirtyMap::new();
                    let mut have_rev = DirtyMap::new();
                    for depot in files.keys() {
                        let hk = have_key(&client, depot);
                        if let Some(local) = st.have.get(&hk) {
                            have.insert(hk.clone(), local.clone());
                        }
                        if let Some(rev) = st.have_rev.get(&hk) {
                            have_rev.insert(hk, *rev);
                        }
                    }
                    (files, have, have_rev)
                };
                let mut list: Vec<(String, FileRecord)> = files.into_iter().collect();
                list.sort_by(|a, b| a.0.cmp(&b.0));
                if list.is_empty() && !patterns.is_empty() {
                    send_message_line(
                        &mut stream,
                        "822220069",
                        "%path% - no such file(s).",
                        &[("path", &patterns[0])],
                    )?;
                    send_release(&mut stream)?;
                    continue;
                }
                if keep {
                    let mut st = state.write_ok();
                    for (depot, rec) in &list {
                        if !has_read_access(&st, &user, depot) {
                            continue;
                        }
                        let hk = have_key(&client, depot);
                        if let Some(local) = VIEW_CTX.with(|v| v.borrow().depot_to_local(depot)) {
                            st.have.insert(hk.clone(), local);
                            st.have_rev.insert(hk, rec.head_rev);
                        }
                    }
                    drop(st);
                    if !quiet {
                        let argc = patterns.first().cloned().unwrap_or_default();
                        send_message_line(
                            &mut stream,
                            "554768772",
                            "[%argc% - file(s)|File(s)] up-to-date.",
                            &[("argc", &argc)],
                        )?;
                    }
                    fseq += 1;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                    send_release(&mut stream)?;
                    continue;
                }
                let mut up_to_date = true;
                let mut denied_any = false;
                for (depot, rec) in list {
                    let readable = {
                        let st = state.write_ok();
                        has_read_access(&st, &user, &depot)
                    };
                    if !readable {
                        denied_any = true;
                        send_message_line(
                            &mut stream,
                            "554768753",
                            "[%argc% - no|No] permission for operation on file(s).",
                            &[("argc", &depot)],
                        )?;
                        continue;
                    }
                    let Some(local) = VIEW_CTX.with(|v| v.borrow().depot_to_local(&depot)) else {
                        continue;
                    };
                    let hk = have_key(&client, &depot);
                    let current = !force
                        && have.contains_key(&hk)
                        && have_rev.get(&hk) == Some(&rec.head_rev);
                    if current {
                        continue;
                    }
                    // A forced sync of an open file that already tracks the
                    // head changes nothing; the reference reports it as
                    // up-to-date instead of re-reporting the conflict.
                    let opened_at_head = {
                        let st = state.read_ok();
                        st.opened.values().any(|open| {
                            open.client == client && open.depot_file == depot
                        }) && have_rev.get(&hk) == Some(&rec.head_rev)
                    };
                    if opened_at_head {
                        continue;
                    }
                    up_to_date = false;
                    let rev = format!("#{}", rec.head_rev);
                    let base_rev = have_rev.get(&hk).copied().unwrap_or(0);
                    let kept = {
                        let mut st = state.write_ok();
                        let kept = sync_keeps_opened_file(
                            &mut st, &client, &local, &depot, rec.head_rev, base_rev,
                        );
                        if kept {
                            st.have.insert(hk.clone(), local.clone());
                            st.have_rev.insert(hk.clone(), rec.head_rev);
                        }
                        kept
                    };
                    if kept {
                        if !quiet {
                            send_message_line(
                                &mut stream,
                                "402659753",
                                "%depotFile%%depotRev% - is opened and not being changed",
                                &[("depotFile", &depot), ("depotRev", &rev)],
                            )?;
                            send_message_line(
                                &mut stream,
                                "352327942",
                                "... %depotFile% - must resolve %depotRev% before submitting",
                                &[("depotFile", &depot), ("depotRev", &rev)],
                            )?;
                        }
                        continue;
                    }
                    if !quiet {
                        send_message_line(
                            &mut stream,
                            "318773594",
                            "%depotFile%%depotRev% - refreshing %localPath%",
                            &[("depotFile", &depot), ("depotRev", &rev), ("localPath", &local)],
                        )?;
                    }
                    if preview {
                        continue;
                    }
                    let (size, digest) = stored_size_digest(
                        &rec.content,
                        rec.content_size,
                        &rec.content_digest,
                    );
                    let size = size.to_string();
                    let mut of = Message::new();
                    of.put("path", local.as_str())
                        .put("perms", "ro")
                        .put("type", wire_file_type(&rec.head_type))
                        .put("serverSize", size.as_str())
                        .put("fileSize", size.as_str())
                        .put("digest", digest.as_str())
                        .put("handle", "sync")
                        .put("func", "client-OpenFile");
                    send(&mut stream, &of)?;
                    send_content_file_chunks(
                        &mut stream,
                        "sync",
                        root,
                        &rec.content,
                        &rec.content_id,
                    )?;
                    let mut cf = Message::new();
                    cf.put("data", "")
                        .put("commit", "")
                        .put("handle", "sync")
                        .put("func", "client-CloseFile");
                    send(&mut stream, &cf)?;
                    let token = new_token();
                    let mut have_rec = Vec::new();
                    have_rec.extend_from_slice(format!("//{}/{}", client, basename(&local)).as_bytes());
                    have_rec.push(0);
                    have_rec.extend_from_slice(depot.as_bytes());
                    have_rec.push(0);
                    have_rec.extend_from_slice(&rec.head_rev.to_le_bytes());
                    have_rec.extend_from_slice(&[0u8; 8]);
                    let mut ack = Message::new();
                    ack.put("haveRec", have_rec)
                        .put("action", rec.head_action.as_str())
                        .put("func2ext", "haveRec,action")
                        .put("func2", token.as_str())
                        .put("confirm", "dm-TookFile")
                        .put("handle", "sync")
                        .put("func", "client-Ack");
                    send(&mut stream, &ack)?;
                    let mut st = state.write_ok();
                    let hk = have_key(&client, &depot);
                    st.have.insert(hk.clone(), local.clone());
                    st.have_rev.insert(hk, rec.head_rev);
                    drop(st);
                    sync_pending += 1;
                }
                if up_to_date && !denied_any && !quiet && !preview {
                    let argc = patterns.first().cloned().unwrap_or_default();
                    send_message_line(
                        &mut stream,
                        "554768772",
                        "[%argc% - file(s)|File(s)] up-to-date.",
                        &[("argc", &argc)],
                    )?;
                }
                fseq += 1;
                let mut fl = Message::new();
                fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                send(&mut stream, &fl)?;
                if up_to_date || preview || sync_pending == 0 {
                    send_release(&mut stream)?;
                }
            }

            "user-add" => {
                let args = msg.args();
                let explicit_type = flag_value(&args, "-t");
                let preview = args.iter().any(|a| *a == b"-n".as_slice());
                let mut files = Vec::new();
                let mut i = 0;
                while i < args.len() {
                    let a = String::from_utf8_lossy(args[i]).into_owned();
                    if a == "-t" {
                        i += 2;
                        continue;
                    }
                    if !a.starts_with('-') {
                        files.push(a);
                    }
                    i += 1;
                }
                for arg in files {
                    let in_view = { VIEW_CTX.with(|v| v.borrow().allows_local(&arg, &cwd)) };
                    if !in_view {
                        let root = VIEW_CTX.with(|v| v.borrow().root.clone());
                        send_message_line(&mut stream, "839061543", "Path '%path%' is not under client's root '%root%'.", &[("path", &arg), ("root", &root)])?;
                        send_release(&mut stream)?;
                        continue 'session;
                    }
                    let depot = depot_for(&cwd, &arg);
                    let local = local_for(&cwd, &arg);
                    let allowed = {
                        let st = state.write_ok();
                        has_open_access(&st, &user, &depot)
                    };
                    if !allowed {
                        send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                        send_release(&mut stream)?;
                        continue 'session;
                    }
                    // Add is only for a path that is not in the depot and is
                    // not already open. Never turn a checked-out file into an
                    // add, and never add over a tracked file.
                    let (tracked, open_action) = {
                        let st = state.write_ok();
                        (
                            st.files.contains_key(&depot),
                            st.opened
                                .values()
                                .find(|opened| {
                                    opened.depot_file == depot && opened.client == client
                                })
                                .map(|opened| opened.action.clone()),
                        )
                    };
                    if tracked {
                        send_message_line(
                            &mut stream,
                            "805379477",
                            "%depotFile% - can't add existing file",
                            &[("depotFile", &depot)],
                        )?;
                        send_release(&mut stream)?;
                        continue 'session;
                    }
                    if let Some(action) = open_action {
                        send_message_line(
                            &mut stream,
                            "805379477",
                            "%depotFile% - can't add (already open for %action%)",
                            &[("depotFile", &depot), ("action", &action)],
                        )?;
                        send_release(&mut stream)?;
                        continue 'session;
                    }
                    let filetype = explicit_type.clone().unwrap_or_else(|| {
                        let st = state.write_ok();
                        typemap_lookup(&st.typemap, &depot).unwrap_or_else(|| "text".to_string())
                    });
                    let exclusive = filetype_is_exclusive(&filetype);
                    let conflict = {
                        let st = state.write_ok();
                        exclusive_open_conflict(&st, &client, &depot)
                    };
                    if let Some((owner, other_client)) = conflict {
                        send_message_line(
                            &mut stream,
                            "805379477",
                            "%depotFile% - can't add exclusive file already opened for add",
                            &[("depotFile", &depot)],
                        )?;
                        send_message_line(
                            &mut stream,
                            "805379478",
                            "... %depotFile% - also opened by %user%@%client%",
                            &[
                                ("depotFile", &depot),
                                ("user", &owner),
                                ("client", &other_client),
                            ],
                        )?;
                        send_release(&mut stream)?;
                        continue 'session;
                    }
                    send_message_line(
                        &mut stream,
                        "318773544",
                        "%depotFile%%workRev% - opened for %action%",
                        &[("depotFile", &depot), ("workRev", "#1"), ("action", "add")],
                    )?;
                    if preview {
                        continue;
                    }
                    {
                        let mut st = state.write_ok();
                        st.opened.insert(
                            local.clone(),
                            OpenedFile {
                                depot_file: depot.clone(),
                                action: "add".to_string(),
                                local_file: local.clone(),
                                change: 0,
                                locked: exclusive,
                                client: client.clone(),
                                file_type: filetype.clone(),
                            },
                        );
                    }
                    let token = new_token();
                    let workrec = make_work_rec(&client, &user, &local, &depot);
                    let mut ck = Message::new();
                    ck.put("func2", token.as_str())
                        .put("workRec", workrec)
                        .put("confirm", "dm-OpenFile")
                        .put("sendFileSize", "")
                        .put("ignore", "")
                        .put("fileSize", "10485760")
                        .put("path", local.as_str())
                        .put("func", "client-CheckFile");
                    send(&mut stream, &ck)?;
                }
                fseq += 1;
                let mut fl = Message::new();
                fl.put("himark", "0")
                    .put("fseq", fseq.to_string())
                    .put("func", "flush1");
                send(&mut stream, &fl)?;
                if preview {
                    send_release(&mut stream)?;
                }
            }

            "user-edit" | "user-open" | "user-delete" => {
                let args = msg.args();
                let filetype = flag_value(&args, "-t").unwrap_or_default();
                let preview = args.iter().any(|a| *a == b"-n".as_slice());
                let mut files = Vec::new();
                let mut ai = 0;
                while ai < args.len() {
                    let a = String::from_utf8_lossy(args[ai]).into_owned();
                    if a == "-t" {
                        ai += 2;
                        continue;
                    }
                    if !a.starts_with('-') {
                        files.push(a);
                    }
                    ai += 1;
                }
                for arg in files {
                let in_view = { VIEW_CTX.with(|v| v.borrow().allows_local(&arg, &cwd)) };
                if !in_view {
                    let root = VIEW_CTX.with(|v| v.borrow().root.clone());
                    send_message_line(&mut stream, "839061543", "Path '%path%' is not under client's root '%root%'.", &[("path", &arg), ("root", &root)])?;
                    send_release(&mut stream)?;
                    continue 'session;
                }
                let action = if msg.func() == Some("user-delete") { "delete" } else { "edit" };
                let depot = depot_for(&cwd, &arg);
                let local = local_for(&cwd, &arg);
                let allowed = {
                    let st = state.write_ok();
                    has_open_access(&st, &user, &depot)
                };
                if !allowed {
                    send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                    send_release(&mut stream)?;
                    continue 'session;
                }
                let (head_rev, head_type) = {
                    let st = state.write_ok();
                    (
                        st.files.get(&depot).map(|r| r.head_rev).unwrap_or(1),
                        st.files
                            .get(&depot)
                            .map(|r| r.head_type.clone())
                            .unwrap_or_else(|| "text".to_string()),
                    )
                };
                let effective_type = if filetype.is_empty() {
                    head_type
                } else {
                    filetype.clone()
                };
                let exclusive = filetype_is_exclusive(&effective_type);
                let conflict = {
                    let st = state.write_ok();
                    exclusive_open_conflict(&st, &client, &depot)
                };
                if let Some((owner, other_client)) = conflict {
                    send_message_line(
                        &mut stream,
                        "805379477",
                        "%depotFile% - can't %action% exclusive file already opened for %action%",
                        &[("depotFile", &depot), ("action", action)],
                    )?;
                    send_message_line(
                        &mut stream,
                        "805379478",
                        "... %depotFile% - also opened by %user%@%client%",
                        &[
                            ("depotFile", &depot),
                            ("user", &owner),
                            ("client", &other_client),
                        ],
                    )?;
                    send_release(&mut stream)?;
                    continue 'session;
                }
                let rev_str = format!("#{}", head_rev);
                send_message_line(
                    &mut stream,
                    "318773544",
                    "%depotFile%%workRev% - opened for %action%",
                    &[("depotFile", &depot), ("workRev", &rev_str), ("action", action)],
                )?;
                if !preview {
                    {
                        let mut st = state.write_ok();
                        st.opened.insert(
                            local.clone(),
                            OpenedFile {
                                depot_file: depot.clone(),
                                action: action.to_string(),
                                local_file: local.clone(),
                                change: 0,
                                locked: exclusive,
                                client: client.clone(),
                                file_type: filetype.clone(),
                            },
                        );
                    }
                    let mut cm = Message::new();
                    cm.put("path", local.as_str())
                        .put("type", "000")
                        .put("perms", "rw")
                        .put("func", "client-ChmodFile");
                    send(&mut stream, &cm)?;
                    fseq += 1;
                    let token = new_token();
                    let workrec = make_work_rec(&client, &user, &local, &depot);
                    let mut ack = Message::new();
                    ack.put("func2", token.as_str())
                        .put("workRec", workrec)
                        .put("confirm", "dm-OpenFile")
                        .put("type", "text")
                        .put("func", "client-Ack");
                    send(&mut stream, &ack)?;
                }
                let mut fl = Message::new();
                fl.put("himark", "0")
                    .put("fseq", fseq.to_string())
                    .put("func", "flush1");
                send(&mut stream, &fl)?;
                if preview {
                    send_release(&mut stream)?;
                }
                }
            }

            "user-move" | "user-rename" => {
                let args = msg.args();
                let Some(request) = parse_move_args(&args) else {
                    send_message_line(
                        &mut stream,
                        "805379472",
                        "Usage: move [ -c changelist# ] [ -f ] [ -n ] [ -k ] [ -t filetype ] from to",
                        &[],
                    )?;
                    send_release(&mut stream)?;
                    continue 'session;
                };
                let (from, to) = (&request.from, &request.to);
                let change_number = request.change.unwrap_or(0);
                if let Some(n) = request.change {
                    let valid = {
                        let st = state.write_ok();
                        st.changes.get(&n).map_or(false, |c| {
                            c.user == user && (c.client.is_empty() || c.client == client)
                        })
                    };
                    if !valid {
                        send_message_line(
                            &mut stream,
                            "805379467",
                            "Change %change% does not exist or is not owned by %user%.",
                            &[("change", &n.to_string()), ("user", &user)],
                        )?;
                        send_release(&mut stream)?;
                        continue 'session;
                    }
                }
                let from_depot = depot_for(&cwd, from);
                let to_depot = depot_for(&cwd, to);
                let from_local = local_for(&cwd, from);
                let to_local = local_for(&cwd, to);
                let in_view = { VIEW_CTX.with(|v| v.borrow().allows_local(from, &cwd) && v.borrow().allows_local(to, &cwd)) };
                if !in_view {
                    let root = VIEW_CTX.with(|v| v.borrow().root.clone());
                    send_message_line(&mut stream, "839061543", "Path '%path%' is not under client's root '%root%'.", &[("path", to), ("root", &root)])?;
                    send_release(&mut stream)?;
                    continue 'session;
                }
                let allowed = {
                    let st = state.write_ok();
                    has_open_access(&st, &user, &from_depot)
                        && has_open_access(&st, &user, &to_depot)
                };
                if !allowed {
                    send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                    send_release(&mut stream)?;
                    continue 'session;
                }
                let move_type = request.filetype.clone().or_else(|| {
                    let st = state.write_ok();
                    st.files
                        .get(&from_depot)
                        .map(|rec| rec.head_type.clone())
                }).unwrap_or_else(|| "text".to_string());
                let move_exclusive = filetype_is_exclusive(&move_type);
                let open_conflict = {
                    let st = state.write_ok();
                    exclusive_open_conflict(&st, &client, &to_depot)
                };
                if let Some((owner, other_client)) = open_conflict {
                    send_message_line(
                        &mut stream,
                        "805379477",
                        "%depotFile% - can't move exclusive file already opened",
                        &[("depotFile", &to_depot)],
                    )?;
                    send_message_line(
                        &mut stream,
                        "805379478",
                        "... %depotFile% - also opened by %user%@%client%",
                        &[
                            ("depotFile", &to_depot),
                            ("user", &owner),
                            ("client", &other_client),
                        ],
                    )?;
                    send_release(&mut stream)?;
                    continue 'session;
                }
                send_message_line(
                    &mut stream,
                    "335550951",
                    "%toFile%%toRev% - moved from %fromFile%%fromRev%",
                    &[
                        ("toFile", &to_depot),
                        ("toRev", "#1"),
                        ("fromFile", &from_depot),
                        ("fromRev", "#1"),
                    ],
                )?;
                if !request.preview {
                    let file_type = move_type;
                    let mut st = state.write_ok();
                    if let Some(of) = st.opened.get_mut(&from_local) {
                        of.action = "move/delete".to_string();
                        if request.change.is_some() {
                            of.change = change_number;
                        }
                    }
                    st.opened.insert(
                        to_local.clone(),
                        OpenedFile {
                            depot_file: to_depot.clone(),
                            action: "move/add".to_string(),
                            local_file: to_local.clone(),
                            change: change_number,
                            locked: move_exclusive,
                            client: client.clone(),
                            file_type,
                        },
                    );
                }
                send_release(&mut stream)?;
            }

            "dm-MoveFile" => {
                // The client has moved the workspace file; nothing to send back.
            }

            "user-revert" => {
                let args = msg.args();
                let preview = args.iter().any(|a| *a == b"-n".as_slice());
                let keep = args.iter().any(|a| *a == b"-k".as_slice());
                let unchanged_only = args.iter().any(|a| *a == b"-a".as_slice());
                let explicit: Vec<String> = args
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .filter(|a| !a.starts_with('-'))
                    .collect();
                let revert_all = explicit.is_empty()
                    || explicit.iter().any(|path| path.contains("..."));
                let mut targets: Vec<String> = if revert_all {
                    state
                        .write()
                        .unwrap()
                        .opened
                        .values()
                        .filter(|o| o.client.is_empty() || o.client == client)
                        .map(|o| o.local_file.clone())
                        .collect()
                } else {
                    explicit
                };
                if targets.is_empty() && !revert_all {
                    targets = state
                        .write()
                        .unwrap()
                        .opened
                        .values()
                        .filter(|o| o.client.is_empty() || o.client == client)
                        .map(|o| o.local_file.clone())
                        .collect();
                }
                let mut touched = false;
                for target in targets {
                    let local = local_for(&cwd, &target);
                    let (opened_entry, rec) = {
                        let st = state.read_ok();
                        let opened_entry = st.opened.get(&local).cloned();
                        let depot = opened_entry
                            .as_ref()
                            .map(|o| o.depot_file.clone())
                            .unwrap_or_else(|| depot_for(&cwd, &target));
                        (opened_entry, st.files.get(&depot).cloned())
                    };
                    let Some(opened_entry) = opened_entry else {
                        send_message_line(
                            &mut stream,
                            "805379470",
                            "%path% - file(s) not opened on this client.",
                            &[("path", &target)],
                        )?;
                        continue;
                    };
                    if !opened_entry.client.is_empty() && opened_entry.client != client {
                        send_message_line(
                            &mut stream,
                            "805379470",
                            "%path% - file(s) not opened on this client.",
                            &[("path", &target)],
                        )?;
                        continue;
                    }
                    let depot = opened_entry.depot_file.clone();
                    if !has_read_access(&state.read_ok(), &user, &depot) {
                        send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                        continue;
                    }
                    let action = opened_entry.action.clone();
                    let rev = rec.as_ref().map(|r| format!("#{}", r.head_rev)).unwrap_or_else(|| "#none".to_string());
                    if unchanged_only {
                        // `revert -a` leaves files whose workspace content differs
                        // from the depot revision open.
                        let local_path = std::path::Path::new(&local);
                        let changed = if !allow_local_io || !local_path.is_file() {
                            true
                        } else if action == "add" || action == "branch" || action == "move/add" || action == "delete" {
                            true
                        } else {
                            rec.as_ref()
                                .map(|revision| {
                                    !local_matches_content(
                                        local_path,
                                        &revision.content,
                                        &revision.content_digest,
                                    )
                                })
                                .unwrap_or(true)
                        };
                        if changed {
                            continue;
                        }
                    }
                    if !preview {
                        let mut st = state.write_ok();
                        st.opened.remove(&local);
                        st.resolves.remove(&resolve_key(&client, &depot));
                    }
                    if keep {
                        send_message_line(
                            &mut stream,
                            "318773563",
                            "%depotFile%%haveRev% - was %action%, cleared",
                            &[("depotFile", &depot), ("haveRev", &rev), ("action", &action)],
                        )?;
                        touched = true;
                        continue;
                    }
                    if action == "add" || action == "branch" || action == "move/add" {
                        // Revert of an add keeps the local file; it becomes an
                        // untracked file. Only Delete Local File removes it.
                        send_message_line(
                            &mut stream,
                            "318773565",
                            "%depotFile%%haveRev% - was %action%, reverted",
                            &[("depotFile", &depot), ("haveRev", "#none"), ("action", &action)],
                        )?;
                    } else if preview {
                        send_message_line(
                            &mut stream,
                            "318773565",
                            "%depotFile%%haveRev% - was %action%, reverted",
                            &[("depotFile", &depot), ("haveRev", &rev), ("action", &action)],
                        )?;
                    } else if rec.is_some() {
                        // Preflight: ask the client to release the file to us.
                        if let Some(rec) = &rec {
                            let token = new_token();
                            let digest = stored_size_digest(
                                &rec.content,
                                rec.content_size,
                                &rec.content_digest,
                            )
                            .1;
                            let mut ck = Message::new();
                            ck.put("func2", token.as_str())
                                .put("path", local.as_str())
                                .put("type", "000")
                                .put("handle", "revert")
                                .put("digest", digest.as_str())
                                .put("confirm", "server-ReleaseFile")
                                .put("func", "client-CheckFile");
                            send(&mut stream, &ck)?;
                            revert_targets.insert(local.clone(), (depot.clone(), action.clone()));
                        }
                    } else {
                        send_message_line(
                            &mut stream,
                            "318773565",
                            "%depotFile%%haveRev% - was %action%, reverted",
                            &[("depotFile", &depot), ("haveRev", &rev), ("action", &action)],
                        )?;
                    }
                    touched = true;
                }
                if !revert_targets.is_empty() {
                    revert_waiting = true;
                    revert_restored = 0;
                    revert_pending = revert_targets.len();
                }
                if touched {
                    fseq += 1;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                }
                if revert_pending == 0 {
                    send_release(&mut stream)?;
                }
            }

            "server-ReleaseFile" => {
                let path = msg.get_str("path").unwrap_or_default().to_string();
                let target = if let Some(t) = revert_targets.remove(&path) {
                    Some(t)
                } else {
                    let base = basename(&path);
                    let key = revert_targets
                        .keys()
                        .find(|k| basename(k) == base)
                        .cloned();
                    key.and_then(|k| revert_targets.remove(&k))
                };
                if let Some((depot, action)) = target {
                    let rec = { state.write_ok().files.get(&depot).cloned() };
                    if let Some(rec) = rec {
                        if !has_read_access(&state.read_ok(), &user, &depot) {
                            send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                            send_release(&mut stream)?;
                            continue 'session;
                        }
                        let status = msg.get_str("status").unwrap_or_default().to_string();
                        let rev = rec.head_rev;
                        send_message_line(
                            &mut stream,
                            "318773565",
                            "%depotFile%%haveRev% - was %action%, reverted",
                            &[("depotFile", &depot), ("haveRev", &format!("#{}", rev)), ("action", &action)],
                        )?;
                        if status != "same" {
                            let (size, digest) = stored_size_digest(
                                &rec.content,
                                rec.content_size,
                                &rec.content_digest,
                            );
                            let size = size.to_string();
                            let mut of = Message::new();
                            of.put("path", path.as_str())
                                .put("perms", "ro")
                                .put("type", wire_file_type(&rec.head_type))
                                .put("serverSize", size.as_str())
                                .put("fileSize", size.as_str())
                                .put("digest", digest.as_str())
                                .put("handle", "revert")
                                .put("func", "client-OpenFile");
                            send(&mut stream, &of)?;
                            send_content_file_chunks(
                                &mut stream,
                                "revert",
                                root,
                                &rec.content,
                                &rec.content_id,
                            )?;
                            let mut cf = Message::new();
                            cf.put("data", "")
                                .put("commit", "")
                                .put("handle", "revert")
                                .put("func", "client-CloseFile");
                            send(&mut stream, &cf)?;
                        }
                        let mut chmod = Message::new();
                        chmod.put("path", path.as_str())
                            .put("perms", "ro")
                            .put("type", "000")
                            .put("func", "client-ChmodFile");
                        send(&mut stream, &chmod)?;
                        let token = new_token();
                        let mut ack = Message::new();
                        ack.put("func2", token.as_str())
                            .put("handle", "revert")
                            .put("confirm", "dm-ReleaseFile")
                            .put("func", "client-Ack");
                        send(&mut stream, &ack)?;
                        revert_restored += 1;
                        let hk = have_key(&client, &depot);
                        state.write_ok().have.insert(hk.clone(), path.clone());
                    }
                    fseq += 1;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                }
            }

            "user-status" | "user-reconcile" | "user-rec" => {
                let preview = msg.args().iter().any(|a| *a == b"-n".as_slice());
                reconcile_mode = msg.func() == Some("user-reconcile") && !preview;
                reconcile_seen.clear();
                let have: Vec<(String, String)> = {
                    let st = state.write_ok();
                    let prefix = format!("{}\u{1}", client);
                    st.have
                        .iter()
                        .filter(|(k, _)| k.starts_with(&prefix))
                        .map(|(k, l)| (k[prefix.len()..].to_string(), l.clone()))
                        .collect()
                };
                reconcile_expected = have.len();
                if have.is_empty() {
                    send_reconcile_adds(&mut stream, &mut fseq, &cwd, &client)?;
                } else {
                    let token = new_token();
                    let mut have_sorted = have;
                    have_sorted.sort_by(|a, b| a.1.cmp(&b.1));
                    let count = have_sorted.len();
                    for (i, (depot, local)) in have_sorted.iter().enumerate() {
                        let digest = {
                            let st = state.write_ok();
                            st.files
                                .get(depot)
                                .map(|r| {
                                    stored_size_digest(
                                        &r.content,
                                        r.content_size,
                                        &r.content_digest,
                                    )
                                    .1
                                })
                                .unwrap_or_default()
                        };
                        let mut m = Message::new();
                        m.put("digest", digest)
                            .put("do", "all")
                            .put("func2", token.as_str())
                            .put("path", local.as_str())
                            .put("type", "000")
                            .put("index", i.to_string())
                            .put("handle", "reconcile")
                            .put("confirm", "server-ReconcileFile")
                            .put("count", count.to_string())
                            .put("func", "client-ReconcileEdit");
                        send(&mut stream, &m)?;
                    }
                    fseq += 1;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                }
            }

            "server-ReconcileFile" => {
                let path = msg.get_str("path").unwrap_or_default().to_string();
                let status = msg.get_str("status").unwrap_or_default().to_string();
                // Count every response so the expected total is reached; the
                // later `have` join ignores paths outside this workspace.
                reconcile_seen.push((path, status));
                if !reconcile_seen.is_empty() && reconcile_seen.len() >= reconcile_expected {
                    send_reconcile_adds(&mut stream, &mut fseq, &cwd, &client)?;
                }
            }

            "server-ReconcileAdds" => {
                let mut adds: Vec<String> = Vec::new();
                let mut i = 0;
                loop {
                    let key = format!("file{}", i);
                    let Some(path) = msg.get_str(&key) else { break };
                    adds.push(path.to_string());
                    i += 1;
                }
                adds.retain(|path| VIEW_CTX.with(|v| v.borrow().allows_local(path, &cwd)));
                adds.truncate(10_000);
                if clean_mode {
                    clean_mode = false;
                    for path in &adds {
                        let depot = depot_for(&cwd, path);
                        let hk = have_key(&client, &depot);
                        let tracked = { state.write_ok().have.contains_key(&hk) };
                        if tracked {
                            continue;
                        }
                        send_message_line(
                            &mut stream,
                            "318773589",
                            "%depotFile%%haveRev% - deleted as %localPath%",
                            &[("depotFile", &depot), ("haveRev", "#none"), ("localPath", path)],
                        )?;
                        if !clean_preview {
                            let mut df = Message::new();
                            df.put("path", path.as_str()).put("func", "client-DeleteFile");
                            send(&mut stream, &df)?;
                        }
                    }
                    send_release(&mut stream)?;
                    continue;
                }
                let mut flush = Message::new();
                flush.put("func", "client-ReconcileFlush");
                send(&mut stream, &flush)?;
                let st = state.write_ok();
                for (local, status) in &reconcile_seen {
                    let Some((depot, rec)) = st
                        .have
                        .iter()
                        .filter(|(k, _)| k.starts_with(&format!("{}\u{1}", client)))
                        .find(|(_, l)| *l == local)
                        .map(|(k, _)| (k[format!("{}\u{1}", client).len()..].to_string(), st.files.get(&k[format!("{}\u{1}", client).len()..]).cloned()))
                    else {
                        continue;
                    };
                    let rev = rec.as_ref().map(|r| r.head_rev).unwrap_or(1);
                    let work_rev = format!("#{}", rev);
                    let action = if status == "same" {
                        continue;
                    } else if status == "missing" || status == "deleted" {
                        "delete"
                    } else {
                        "edit"
                    };
                    if reconcile_mode {
                        send_message_line(
                            &mut stream,
                            "318773544",
                            "%depotFile%%workRev% - opened for %action%",
                            &[("depotFile", &depot), ("workRev", &work_rev), ("action", action)],
                        )?;
                    } else {
                        send_message_line(
                            &mut stream,
                            "335551148",
                            "%localfile% - reconcile to %action% %depotFile%%workRev%",
                            &[
                                ("localfile", &relative_to(&cwd, local)),
                                ("action", action),
                                ("depotFile", &depot),
                                ("workRev", &work_rev),
                            ],
                        )?;
                    }
                }
                for path in &adds {
                    let depot = format!("//depot/{}", basename(path));
                    if reconcile_mode {
                        send_message_line(
                            &mut stream,
                            "318773544",
                            "%depotFile%%workRev% - opened for %action%",
                            &[("depotFile", &depot), ("workRev", "#1"), ("action", "add")],
                        )?;
                    } else {
                        send_message_line(
                            &mut stream,
                            "335551148",
                            "%localfile% - reconcile to %action% %depotFile%%workRev%",
                            &[
                                ("localfile", &relative_to(&cwd, path)),
                                ("action", "add"),
                                ("depotFile", &depot),
                                ("workRev", "#1"),
                            ],
                        )?;
                    }
                }
                drop(st);
                if reconcile_mode {
                    let mut st = state.write_ok();
                    for (local, status) in &reconcile_seen {
                        if status == "same" {
                            continue;
                        }
                        let prefix = format!("{}\u{1}", client);
                        if let Some(depot) = st.have.iter().filter(|(k, _)| k.starts_with(&prefix)).find(|(_, l)| *l == local).map(|(k, _)| k[prefix.len()..].to_string()) {
                            let action = if status == "missing" || status == "deleted" { "delete" } else { "edit" };
                            if st
                                .opened
                                .get(local)
                                .map(|o| !o.client.is_empty() && o.client != client)
                                .unwrap_or(false)
                            {
                                continue;
                            }
                            st.opened.insert(
                                local.clone(),
                                OpenedFile {
                                    depot_file: depot,
                                    action: action.to_string(),
                                    local_file: local.clone(),
                                    change: 0,
                                    locked: false,
                                    client: client.clone(),
                                    file_type: String::new(),
                                },
                            );
                        }
                    }
                    for path in &adds {
                        let depot = format!("//depot/{}", basename(path));
                        if st
                            .opened
                            .get(path)
                            .map(|o| !o.client.is_empty() && o.client != client)
                            .unwrap_or(false)
                        {
                            continue;
                        }
                        st.opened.insert(
                            path.clone(),
                            OpenedFile {
                                depot_file: depot,
                                action: "add".to_string(),
                                local_file: path.clone(),
                                change: 0,
                                locked: false,
                                client: client.clone(),
                                file_type: String::new(),
                            },
                        );
                    }
                }
                send_release(&mut stream)?;
            }

            "user-resolve" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let preview = args.iter().any(|arg| arg == "-n");
                let choice = if args.iter().any(|arg| arg == "-at") {
                    Some(ResolveChoice::Source)
                } else if args.iter().any(|arg| arg == "-ay") {
                    Some(ResolveChoice::Target)
                } else if args.iter().any(|arg| arg == "-am") {
                    Some(ResolveChoice::Merged)
                } else if args.iter().any(|arg| arg == "-as") {
                    Some(ResolveChoice::Safe)
                } else {
                    None
                };
                let patterns: Vec<String> = args
                    .iter()
                    .filter(|arg| !arg.starts_with('-'))
                    .cloned()
                    .collect();
                if preview || choice.is_none() {
                    let records = {
                        let st = state.read_ok();
                        resolve_records_for(&st, &client, Some(false), &patterns, &cwd)
                    };
                    if records.is_empty() {
                        let arg = last_nonflag_arg(&msg).unwrap_or_default();
                        send_message_line(&mut stream, "554768771", "[%argc% - no|No] file(s) to resolve.", &[("argc", &arg)])?;
                    } else {
                        for rec in records {
                            for line in format_resolve_preview_lines(&rec) {
                                send_message_line(&mut stream, "402659753", "%line%", &[("line", &line)])?;
                            }
                        }
                    }
                } else {
                    let records = {
                        let st = state.read_ok();
                        // With explicit paths a previously resolved record can be
                        // re-resolved; a bare accept applies every unresolved one.
                        let resolved_filter = if patterns.is_empty() { Some(false) } else { None };
                        resolve_records_for(&st, &client, resolved_filter, &patterns, &cwd)
                    };
                    if records.is_empty() {
                        if patterns.is_empty() {
                            let arg = last_nonflag_arg(&msg).unwrap_or_default();
                            send_message_line(&mut stream, "554768771", "[%argc% - no|No] file(s) to resolve.", &[("argc", &arg)])?;
                        } else {
                            for pattern in &patterns {
                                let line = format!("{} - no resolve record found.", pattern);
                                send_message_line(&mut stream, "822220069", "%line%", &[("line", &line)])?;
                            }
                        }
                    } else {
                        let depots: Vec<String> = records
                            .iter()
                            .flat_map(|rec| [rec.depot.clone(), rec.source_depot.clone()])
                            .filter(|depot| !depot.is_empty())
                            .collect();
                        hydrate_histories(state, root, &depots);
                        for rec in records {
                            let remote_source = if matches!(choice, Some(ResolveChoice::Source))
                                && !allow_local_io
                                && msg.get_str("resolveCallback") == Some("1")
                            {
                                let st = state.read_ok();
                                st.resolves
                                    .get(&resolve_key(&client, &rec.depot))
                                    .and_then(|resolve| {
                                        if !workspace_local_allowed(&st, &client, &resolve.local) {
                                            return None;
                                        }
                                        let source = st.files.get(&resolve.source_depot)?;
                                        let (content, content_id, size, digest) =
                                            if source.head_rev == resolve.source_rev {
                                                (
                                                    source.content.clone(),
                                                    source.content_id.clone(),
                                                    source.content_size,
                                                    source.content_digest.clone(),
                                                )
                                            } else {
                                                let revision = source
                                                    .revisions
                                                    .iter()
                                                    .find(|rev| rev.rev == resolve.source_rev)?;
                                                (
                                                    revision.content.clone(),
                                                    revision.content_id.clone(),
                                                    revision.content_size,
                                                    revision.content_digest.clone(),
                                                )
                                            };
                                        Some((
                                            resolve.local.clone(),
                                            content,
                                            content_id,
                                            size,
                                            digest,
                                            source.head_type.clone(),
                                        ))
                                    })
                            } else {
                                None
                            };
                            let defer_commit = remote_source.is_some();
                            let result = {
                                let mut st = state.write_ok();
                                accept_resolve(
                                    &mut st,
                                    &client,
                                    &rec.depot,
                                    choice.unwrap_or(ResolveChoice::Safe),
                                    root,
                                    allow_local_io,
                                    msg.get_str("resolveCallback") == Some("1"),
                                    defer_commit,
                                )
                            };
                            match result {
                                Ok(done) => {
                                    let mut done = done;
                                    let remote_stream = remote_source.is_some();
                                    let require_ack =
                                        remote_stream && msg.get_str("resolveAck") == Some("1");
                                    let mut applied = true;
                                    if done.record.accepted == "source" || remote_stream {
                                        if let Some((
                                            local,
                                            content,
                                            content_id,
                                            size,
                                            digest,
                                            file_type,
                                        )) = remote_source
                                        {
                                            send_resolve_download(
                                                &mut stream,
                                                root,
                                                &local,
                                                &content,
                                                &content_id,
                                                size,
                                                &digest,
                                                &file_type,
                                            )?;
                                            if require_ack {
                                                // Mark the record only after the
                                                // client confirms it wrote and
                                                // verified the file.
                                                applied = matches!(
                                                    decode(&mut stream),
                                                    Ok(Some(ack))
                                                        if ack.func() == Some("client-ResolveAck")
                                                            && ack.get_str("status") == Some("ok")
                                                );
                                            }
                                            if applied {
                                                let mut st = state.write_ok();
                                                if let Some(record) = st
                                                    .resolves
                                                    .get_mut(&resolve_key(&client, &rec.depot))
                                                {
                                                    record.resolved = true;
                                                    record.accepted = "source".to_string();
                                                    record.pending_sources.clear();
                                                }
                                                done.record.resolved = true;
                                                done.record.accepted = "source".to_string();
                                                done.record.pending_sources.clear();
                                            } else {
                                                send_message_line(
                                                    &mut stream,
                                                    "839061543",
                                                    "%depot% - the client did not confirm the workspace write; the file remains unresolved.",
                                                    &[("depot", &rec.depot)],
                                                )?;
                                            }
                                        }
                                    }
                                    if applied {
                                        let lines = match done.stats {
                                            Some(stats) => format_resolve_merge_lines(
                                                &done.record,
                                                stats,
                                                done.skipped,
                                            ),
                                            None => format_resolve_result_lines(&done.record),
                                        };
                                        for line in lines {
                                            send_message_line(
                                                &mut stream,
                                                "318773565",
                                                "%line%",
                                                &[("line", &line)],
                                            )?;
                                        }
                                    }
                                }
                                Err(message) => {
                                    send_message_line(&mut stream, "839061543", "%line%", &[("line", &message)])?;
                                }
                            }
                        }
                    }
                }
                send_release(&mut stream)?;
            }

            "user-merge" => {
                let args = msg.args();
                let from = args.first().map(|a| String::from_utf8_lossy(a).into_owned()).unwrap_or_default();
                let to = args.get(1).map(|a| String::from_utf8_lossy(a).into_owned()).unwrap_or_default();
                let from_depot = depot_for(&cwd, &from);
                let to_depot = depot_for(&cwd, &to);
                let local = local_for(&cwd, &to);
                let in_view = VIEW_CTX.with(|v| v.borrow().allows_local(&to, &cwd));
                let local_ok = { workspace_local_allowed(&state.read_ok(), &client, &local) };
                if !in_view || !local_ok {
                    let root = VIEW_CTX.with(|v| v.borrow().root.clone());
                    send_message_line(
                        &mut stream,
                        "839061543",
                        "Path '%path%' is not under client's root '%root%'.",
                        &[("path", &to), ("root", &root)],
                    )?;
                    send_release(&mut stream)?;
                    continue 'session;
                }
                let merge_type = {
                    let st = state.read_ok();
                    if !has_read_access(&st, &user, &from_depot)
                        || !has_open_access(&st, &user, &to_depot)
                    {
                        drop(st);
                        send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                        send_release(&mut stream)?;
                        continue 'session;
                    }
                    st.files
                        .get(&from_depot)
                        .map(|rec| rec.head_type.clone())
                        .unwrap_or_else(|| "text".to_string())
                };
                let merge_exclusive = filetype_is_exclusive(&merge_type);
                let open_conflict = {
                    let st = state.write_ok();
                    exclusive_open_conflict(&st, &client, &to_depot)
                };
                if let Some((owner, other_client)) = open_conflict {
                    send_message_line(
                        &mut stream,
                        "805379477",
                        "%depotFile% - can't merge exclusive file already opened",
                        &[("depotFile", &to_depot)],
                    )?;
                    send_message_line(
                        &mut stream,
                        "805379478",
                        "... %depotFile% - also opened by %user%@%client%",
                        &[
                            ("depotFile", &to_depot),
                            ("user", &owner),
                            ("client", &other_client),
                        ],
                    )?;
                    send_release(&mut stream)?;
                    continue 'session;
                }
                {
                    let mut st = state.write_ok();
                    // `p4 merge` always has a base and target; when the target
                    // depot exists the server owns an unresolved conflict until
                    // the client accepts a side.
                    if st.files.contains_key(&to_depot) {
                        record_resolve_conflict(
                            &mut st,
                            &client,
                            &local,
                            &to_depot,
                            &from_depot,
                            "merge",
                            "merge target exists",
                        );
                    }
                    st.opened.insert(
                        local.clone(),
                        OpenedFile {
                            depot_file: to_depot.clone(),
                            action: "branch".to_string(),
                            local_file: local,
                            change: 0,
                            locked: merge_exclusive,
                            client: client.clone(),
                            file_type: merge_type,
                        },
                    );
                }
                send_message_line(
                    &mut stream,
                    "402659755",
                    "%depotFile%%workRev% - %'sync'%/%action% from %fromFile%%fromRev%[ using base %baseFile%][%baseRev%][ (remapped from %remappedFrom%)]",
                    &[
                        ("depotFile", &to_depot),
                        ("workRev", "#1"),
                        ("action", "delete"),
                        ("fromFile", &from_depot),
                        ("fromRev", "#1"),
                        ("baseFile", ""),
                        ("baseRev", ""),
                        ("remappedFrom", ""),
                    ],
                )?;
                send_message_line(
                    &mut stream,
                    "352393926",
                    "must resolve %resolveType% from %fromFile%%fromRev%[ using base %baseFile%][%baseRev%]",
                    &[
                        ("resolveType", "merge"),
                        ("fromFile", &from_depot),
                        ("fromRev", "#1"),
                        ("baseFile", ""),
                        ("baseRev", ""),
                    ],
                )?;
                send_release(&mut stream)?;
            }

            "user-shelve" => {
                prune_stale_uploads(root, Duration::from_secs(24 * 60 * 60));
                let args = msg.args();
                let change = flag_value(&args, "-c").and_then(|v| v.parse::<u32>().ok());
                let delete = args.iter().any(|a| *a == b"-d".as_slice());
                let Some(n) = change else {
                    send_message_line(&mut stream, "805379471", "Usage: %'shelve [ -a option -p ] [ -i [ -f | -r ] | [ -a option -p ] -r -c changelist | -c changelist [ -d ] [ -f ] [ -As | [ -Af ] [ file ... ] ] ] [ -As | [ -Af ] [ files ] ]'%", &[])?;
                    send_release(&mut stream)?;
                    continue;
                };
                if delete {
                    let owner_ok = {
                        let st = state.write_ok();
                        match st.changes.get(&n) {
                            Some(rec) => rec.user == user || is_super_user(&st, &user),
                            None => true,
                        }
                    };
                    if !owner_ok {
                        deny_permission(&mut stream)?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    let mut st = state.write_ok();
                    let removed = if let Some(rec) = st.changes.get_mut(&n) {
                        let had = !rec.shelved.is_empty();
                        rec.shelved.clear();
                        if rec.status == "shelved" {
                            rec.status = "pending".to_string();
                        }
                        had
                    } else {
                        false
                    };
                    drop(st);
                    if removed {
                        send_message_line(
                            &mut stream,
                            "285220253",
                            "%change% shelved files deleted.",
                            &[("change", &format!("Change {}", n))],
                        )?;
                    } else {
                        send_message_line(
                            &mut stream,
                            "285220254",
                            "%change% has no shelved files.",
                            &[("change", &format!("Change {}", n))],
                        )?;
                    }
                    send_release(&mut stream)?;
                    continue;
                }
                let (opened, change_ok) = {
                    let st = state.write_ok();
                    let opened: Vec<OpenedFile> = st
                        .opened
                        .values()
                        .filter(|o| o.change == n && (o.client.is_empty() || o.client == client))
                        .cloned()
                        .collect();
                    let ok = st.changes.get(&n).map_or(false, |change| {
                        (change.user == user || is_super_user(&st, &user))
                            && (change.status.is_empty()
                                || change.status == "pending"
                                || change.status == "shelved")
                    });
                    (opened, ok)
                };
                if !change_ok {
                    send_message_line(
                        &mut stream,
                        "805379467",
                        "Change %change% does not exist or is not owned by %user%.",
                        &[("change", &n.to_string()), ("user", &user)],
                    )?;
                    send_release(&mut stream)?;
                    continue;
                }
                send_message_line(
                    &mut stream,
                    "285220241",
                    "Shelving files for change %change%.",
                    &[("change", &n.to_string())],
                )?;
                let mut files = Vec::new();
                for of in &opened {
                    send_message_line(
                        &mut stream,
                        "318773583",
                        "%action% %depotFile%%depotRev%",
                        &[("action", &of.action), ("depotFile", &of.depot_file), ("depotRev", "#1")],
                    )?;
                    let token = new_token();
                    let depotrec = make_depot_rec(&of.depot_file);
                    let workrec = make_work_rec(&client, &user, &of.local_file, &of.depot_file);
                    let mut sf = Message::new();
                    sf.put("path", of.local_file.as_str())
                        .put("type", "000")
                        .put("perms", "ro")
                        .put("func2", token.as_str())
                        .put("handle", "shelve")
                        .put("depotRec", depotrec)
                        .put("workRec", workrec)
                        .put("open", "dm-ShelveOpen")
                        .put("write", "lbr-WriteFile")
                        .put("confirm", "dm-SubmitFile")
                        .put("decline", "lbr-ForsakeFile")
                        .put("resumeSupported", "1")
                        .put("func", "client-SendFile");
                    send(&mut stream, &sf)?;
                    files.push((of.depot_file.clone(), of.local_file.clone()));
                }
                fseq += 1;
                let mut fl = Message::new();
                fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                send(&mut stream, &fl)?;
                shelve = Some(ShelveState {
                    change: n,
                    files,
                    current: None,
                    spools: HashMap::new(),
                    submitted: 0,
                });
            }

            "user-unshelve" => {
                let args = msg.args();
                let target_change = flag_value(&args, "-c")
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(0);
                let num = flag_value(&args, "-s")
                    .and_then(|v| v.parse::<u32>().ok())
                    .or_else(|| change_number_arg(&args));
                let Some(n) = num else {
                    send_message_line(&mut stream, "805379472", "Usage: unshelve [ -s changelist ] [ -c changelist ] [ -f ] [ files ... ]", &[])?;
                    send_release(&mut stream)?;
                    continue;
                };
                let rec = { state.write_ok().changes.get(&n).cloned() };
                let is_super = {
                    let st = state.write_ok();
                    is_super_user(&st, &user)
                };
                if let Some(r) = &rec {
                    if r.user != user && !is_super {
                        send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                        send_release(&mut stream)?;
                        continue;
                    }
                }
                match rec {
                    Some(rec) if !rec.shelved.is_empty() => {
                        let files = rec.shelved.clone();
                        unshelve_pending = files.len();
                        for f in &files {
                            let local = format!("{}/{}", cwd, basename(&f.depot_file));
                            state.write_ok().opened.insert(
                                local.clone(),
                                OpenedFile {
                                    depot_file: f.depot_file.clone(),
                                    action: f.action.clone(),
                                    local_file: local.clone(),
                                    change: target_change,
                                    locked: false,
                                    client: client.clone(),
                                    file_type: String::new(),
                                },
                            );
                            let rev = {
                                let st = state.write_ok();
                                st.files.get(&f.depot_file).map(|r| r.head_rev).unwrap_or(1)
                            };
                            send_message_line(
                                &mut stream,
                                "318773759",
                                "%depotFile%%depotRev% - unshelved, opened for %action%",
                                &[
                                    ("depotFile", &f.depot_file),
                                    ("depotRev", &format!("#{}", rev)),
                                    ("action", &f.action),
                                ],
                            )?;
                            let (size, digest) = stored_size_digest(
                                &f.content,
                                f.content_size,
                                &f.content_digest,
                            );
                            let size = size.to_string();
                            let mut of = Message::new();
                            of.put("path", local.as_str())
                                .put("perms", "rw")
                                .put("type", "001")
                                .put("serverSize", size.as_str())
                                .put("fileSize", size.as_str())
                                .put("digest", digest.as_str())
                                .put("handle", "unshelve")
                                .put("func", "client-OpenFile");
                            send(&mut stream, &of)?;
                            send_content_file_chunks(
                                &mut stream,
                                "unshelve",
                                root,
                                &f.content,
                                &f.content_id,
                            )?;
                            let mut cf = Message::new();
                            cf.put("data", "")
                                .put("commit", "")
                                .put("handle", "unshelve")
                                .put("func", "client-CloseFile");
                            send(&mut stream, &cf)?;
                            let token = new_token();
                            let workrec = make_work_rec(&client, &user, &local, &f.depot_file);
                            let mut have = Vec::new();
                            have.extend_from_slice(format!("//{}/{}", client, basename(&local)).as_bytes());
                            have.push(0);
                            have.extend_from_slice(f.depot_file.as_bytes());
                            have.push(0);
                            have.extend_from_slice(&1u32.to_le_bytes());
                            have.extend_from_slice(&[0u8; 8]);
                            let shelve_file = format!("//{}/{}", n, f.depot_file.trim_start_matches("//"));
                            let mut ack = Message::new();
                            ack.put("func2", token.as_str())
                                .put("workRec", workrec)
                                .put("haveRec", have)
                                .put("shelveFile", shelve_file.as_str())
                                .put("checkSum", "")
                                .put("confirm", "dm-UnshelveFile")
                                .put("decline", "dm-UnshelveFileFailed")
                                .put("handle", "unshelve")
                                .put("dataHandle", "unshelvedata")
                                .put("func", "client-Ack");
                            send(&mut stream, &ack)?;
                        }
                        fseq += 1;
                        let mut fl = Message::new();
                        fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                        send(&mut stream, &fl)?;
                    }
                    Some(_) => {
                        send_message_line(
                            &mut stream,
                            "285220254",
                            "%change% has no shelved files.",
                            &[("change", &format!("Change {}", n))],
                        )?;
                        send_release(&mut stream)?;
                    }
                    None => {
                        send_message_line(
                            &mut stream,
                            "822286363",
                            "%change% is already committed.",
                            &[("change", &format!("Change {}", n))],
                        )?;
                        send_release(&mut stream)?;
                    }
                }
            }

            "user-flush" => {
                let arg = first_arg(&msg);
                let depot = if arg.starts_with("//") { arg.clone() } else { format!("//depot/{}", basename(&arg)) };
                let local = {
                    state.write_ok().files.get(&depot).map(|f| f.client_file.clone()).unwrap_or_default()
                };
                if !local.is_empty() {
                    let rev = { state.write_ok().files.get(&depot).map(|f| f.head_rev).unwrap_or(1) };
                    let mut st = state.write_ok();
                    let hk = have_key(&client, &depot);
                    st.have.insert(hk.clone(), local);
                    st.have_rev.insert(hk, rev);
                }
                send_message_line(&mut stream, "554768772", "[%argc% - file(s)|File(s)] up-to-date.", &[("argc", &depot)])?;
                send_release(&mut stream)?;
            }

            "user-reopen" => {
                let file = last_nonflag_arg(&msg).unwrap_or_default();
                let depot = depot_for(&cwd, &file);
                let local = local_for(&cwd, &file);
                let mut change_arg: Option<u32> = None;
                let mut type_arg = String::new();
                let args = msg.args();
                let mut iter = args.iter().map(|a| String::from_utf8_lossy(a));
                while let Some(a) = iter.next() {
                    match a.as_ref() {
                        "-c" => change_arg = iter.next().and_then(|t| t.parse::<u32>().ok()),
                        "-t" => type_arg = iter.next().map(|t| t.into_owned()).unwrap_or_default(),
                        _ => {}
                    }
                }
                let opened = { state.write_ok().opened.get(&local).cloned() };
                let Some(of) = opened else {
                    send_message_line(
                        &mut stream,
                        "554768766",
                        "[%argc% - file(s)|File(s)] not opened on this client.",
                        &[("argc", &depot)],
                    )?;
                    send_release(&mut stream)?;
                    continue;
                };
                if !of.client.is_empty() && of.client != client {
                    send_message_line(
                        &mut stream,
                        "554768766",
                        "[%argc% - file(s)|File(s)] not opened on this client.",
                        &[("argc", &depot)],
                    )?;
                    send_release(&mut stream)?;
                    continue;
                }
                if let Some(requested) = change_arg {
                    let allowed = {
                        let st = state.read_ok();
                        st.changes.get(&requested).map_or(false, |change| {
                            (change.user == user || is_super_user(&st, &user))
                                && (change.status.is_empty()
                                    || change.status == "pending"
                                    || change.status == "shelved")
                        })
                    };
                    if !allowed {
                        send_message_line(
                            &mut stream,
                            "805379467",
                            "Change %change% does not exist or is not owned by %user%.",
                            &[("change", &requested.to_string()), ("user", &user)],
                        )?;
                        send_release(&mut stream)?;
                        continue 'session;
                    }
                }
                let new_change = change_arg.unwrap_or(of.change);
                if new_change == of.change && type_arg.is_empty() {
                    send_message_line(
                        &mut stream,
                        "352328003",
                        "%depotFile%%workRev% - nothing changed[; user %user%][; type %type%][; %change%]",
                        &[("depotFile", &depot), ("workRev", "#1"), ("user", ""), ("type", ""), ("change", "")],
                    )?;
                } else {
                    if !type_arg.is_empty() {
                        let new_exclusive = filetype_is_exclusive(&type_arg);
                        let conflict = if new_exclusive {
                            let st = state.write_ok();
                            exclusive_open_conflict(&st, &client, &depot)
                        } else {
                            None
                        };
                        if let Some((owner, other_client)) = conflict {
                            send_message_line(
                                &mut stream,
                                "805379477",
                                "%depotFile% - can't reopen exclusive file already opened",
                                &[("depotFile", &depot)],
                            )?;
                            send_message_line(
                                &mut stream,
                                "805379478",
                                "... %depotFile% - also opened by %user%@%client%",
                                &[
                                    ("depotFile", &depot),
                                    ("user", &owner),
                                    ("client", &other_client),
                                ],
                            )?;
                            send_release(&mut stream)?;
                            continue 'session;
                        }
                        let was_exclusive = filetype_is_exclusive(
                            if of.file_type.is_empty() {
                                "text"
                            } else {
                                of.file_type.as_str()
                            },
                        );
                        if let Some(o) = state.write_ok().opened.get_mut(&local) {
                            o.file_type = type_arg.clone();
                            if new_exclusive {
                                o.locked = true;
                            } else if was_exclusive {
                                // Removing +l releases the automatic exclusive lock.
                                o.locked = false;
                            }
                        }
                    }
                    if let Some(o) = state.write_ok().opened.get_mut(&local) {
                        o.change = new_change;
                    }
                    let change = if new_change > 0 { format!("change {}", new_change) } else { String::new() };
                    send_message_line(
                        &mut stream,
                        "352328002",
                        "%depotFile%%workRev% - reopened[; user %user%][; type %type%][; %change%]",
                        &[("depotFile", &depot), ("workRev", "#1"), ("user", ""), ("type", &type_arg), ("change", &change)],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-diff" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let unified = args.iter().any(|a| a == "-du" || a == "-u");
                let patterns: Vec<String> = args.iter().filter(|a| !a.starts_with('-')).cloned().collect();
                let (files, opened) = {
                    let st = state.read_ok();
                    (st.files.clone_inner(), st.opened.clone())
                };
                // Default to this client's opened files; only super users may
                // inspect every workspace.
                let show_all = { let st = state.read_ok(); is_super_user(&st, &user) };
                let mut selected: Vec<(String, String)> = if patterns.is_empty() {
                    opened
                        .values()
                        .filter(|o| show_all || o.client.is_empty() || o.client == client)
                        .map(|o| (o.depot_file.clone(), o.local_file.clone()))
                        .collect()
                } else {
                    let mut out = Vec::new();
                    for p in &patterns {
                        let depot = opened
                            .values()
                            .filter(|o| show_all || o.client.is_empty() || o.client == client)
                            .find(|o| o.local_file == *p || o.depot_file == *p || basename(&o.local_file) == basename(p))
                            .map(|o| o.depot_file.clone())
                            .unwrap_or_else(|| depot_for(&cwd, p));
                        let local = opened
                            .values()
                            .filter(|o| show_all || o.client.is_empty() || o.client == client)
                            .find(|o| o.depot_file == depot)
                            .map(|o| o.local_file.clone())
                            .unwrap_or_else(|| local_for(&cwd, p));
                        out.push((depot, local));
                    }
                    out
                };
                selected.retain(|(depot, _)| {
                    let st = state.read_ok();
                    has_read_access(&st, &user, depot)
                });
                for (depot, local) in selected {
                    let Some(rec) = files.get(&depot) else { continue };
                    let token = new_token();
                    let digest = stored_size_digest(
                        &rec.content,
                        rec.content_size,
                        &rec.content_digest,
                    )
                    .1;
                    let msg_blob = make_message(&format!(
                        "==== {}#{} - {} ====[ (%type%)]",
                        depot, rec.head_rev, local
                    ));
                    let mut ck = Message::new();
                    ck.put("message", msg_blob)
                        .put("func2", token.as_str())
                        .put("path", local.as_str())
                        .put("type", "000")
                        .put("depotRec", make_depot_rec(&depot))
                        .put("digest", digest.as_str())
                        .put("confirm", "server-DiffFile")
                        .put("diffFlags", if unified { "u" } else { "" })
                        .put("func", "client-CheckFile");
                    send(&mut stream, &ck)?;
                }
                fseq += 1;
                let mut fl = Message::new();
                fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                send(&mut stream, &fl)?;
            }

            "server-DiffFile" => {
                let path = msg.get_str("path").unwrap_or_default().to_string();
                let unified = msg.get_str("diffFlags").map(|v| v.contains('u')).unwrap_or(false);
                let opened = { state.read_ok().opened.clone() };
                let depot = opened
                    .values()
                    .find(|o| o.local_file == path)
                    .map(|o| o.depot_file.clone())
                    .unwrap_or_else(|| depot_for(&cwd, &path));
                let rec = { state.read_ok().files.get(&depot).cloned() };
                let Some(rec) = rec else {
                    send_message_line(&mut stream, "822220069", "%path% - no such file(s).", &[("path", &depot)])?;
                    send_release(&mut stream)?;
                    continue;
                };
                if !has_read_access(&state.read_ok(), &user, &depot) {
                    send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let rev = format!("#{}", rec.head_rev);
                if unified {
                    let d1 = fmt_diff_date(rec.head_time);
                    let d2 = d1.clone();
                    send_message_line(
                        &mut stream,
                        "335550689",
                        "--- %depotFile%\t%depotDate%\n+++ %depotFile2%\t%depotDate2%",
                        &[
                            ("depotFile", &depot),
                            ("depotDate", &d1),
                            ("depotFile2", &path),
                            ("depotDate2", &d2),
                        ],
                    )?;
                } else {
                    send_message_line(
                        &mut stream,
                        "335550683",
                        "==== %depotFile%%depotRev% - %localPath% ====[ (%type%)]",
                        &[("depotFile", &depot), ("depotRev", &rev), ("localPath", &path), ("type", "")],
                    )?;
                }
                let mut of = Message::new();
                of.put("path", path.as_str())
                    .put("type", "000")
                    .put("diffFlags", if unified { "u" } else { "" })
                    .put("handle", "diff")
                    .put("func", "client-OpenDiff");
                send(&mut stream, &of)?;
                let large_binary = rec.head_type.starts_with("binary")
                    && content_streams_from_blob(&rec.content, &rec.content_id)
                    && rec.content_size > INLINE_CONTENT_LIMIT;
                if !large_binary {
                    if rec.content_size > max_text_materialize() {
                        send_message_line(
                            &mut stream,
                            "819997160",
                            "%depotFile%%depotRev% is too large to diff as text (%size% bytes).",
                            &[
                                ("depotFile", &depot),
                                ("depotRev", &rev),
                                ("size", &rec.content_size.to_string()),
                            ],
                        )?;
                    } else if rec.content.is_empty() && !rec.content_id.is_empty() {
                        send_diff_chunks_from_blob(
                            &mut stream,
                            "diff",
                            root,
                            &rec.content_id,
                        )?;
                    } else {
                        send_diff_chunks(&mut stream, "diff", &rec.content)?;
                    }
                }
                let mut cf = Message::new();
                cf.put("data", "")
                    .put("handle", "diff")
                    .put("func", "client-CloseDiff");
                send(&mut stream, &cf)?;
                send_release(&mut stream)?;
            }

            "user-diff2" => {
                let args = msg.args();
                let f1 = args.first().map(|a| String::from_utf8_lossy(a).into_owned()).unwrap_or_default();
                let f2 = args.get(1).map(|a| String::from_utf8_lossy(a).into_owned()).unwrap_or_default();
                let (p1, want1) = split_rev(&f1);
                let (p2, want2) = split_rev(&f2);
                if want1.is_some() || want2.is_some() {
                    hydrate_histories(state, root, &[p1.to_string(), p2.to_string()]);
                }
                let files = { state.read_ok().files.clone_inner() };
                let allowed = {
                    let st = state.read_ok();
                    has_read_access(&st, &user, p1) && has_read_access(&st, &user, p2)
                };
                if !allowed {
                    send_message_line(&mut stream, "822220069", "%path% - no such file(s).", &[("path", &f1)])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let (c1, r1) = match files.get(p1) {
                    Some(r) => {
                        let (content, size, id, rev) =
                            match want1.and_then(|w| r.revisions.iter().find(|x| x.rev == w)) {
                                Some(x) => (&x.content, x.content_size, &x.content_id, x.rev),
                                None => (&r.content, r.content_size, &r.content_id, r.head_rev),
                            };
                        (
                            load_text_content(
                                root,
                                content,
                                size,
                                id,
                                r.head_type.starts_with("binary"),
                            ),
                            rev,
                        )
                    }
                    None => (Some(String::new()), 0),
                };
                let (c2, r2) = match files.get(p2) {
                    Some(r) => {
                        let (content, size, id, rev) =
                            match want2.and_then(|w| r.revisions.iter().find(|x| x.rev == w)) {
                                Some(x) => (&x.content, x.content_size, &x.content_id, x.rev),
                                None => (&r.content, r.content_size, &r.content_id, r.head_rev),
                            };
                        (
                            load_text_content(
                                root,
                                content,
                                size,
                                id,
                                r.head_type.starts_with("binary"),
                            ),
                            rev,
                        )
                    }
                    None => (Some(String::new()), 0),
                };
                let (Some(c1), Some(c2)) = (c1, c2) else {
                    send_output_text(&mut stream, "Binary file - no diff.\n")?;
                    send_release(&mut stream)?;
                    continue;
                };
                let rev1 = format!("#{}", r1);
                let rev2 = format!("#{}", r2);
                send_message_line(
                    &mut stream,
                    "369105118",
                    "==== %depotFile%%depotRev% (%type%) - %depotFile2%%depotRev2% (%type2%) ==== content",
                    &[
                        ("depotFile", p1),
                        ("depotRev", &rev1),
                        ("type", "text"),
                        ("depotFile2", p2),
                        ("depotRev2", &rev2),
                        ("type2", "text"),
                    ],
                )?;
                send_output_text(&mut stream, &simple_diff(&c1, &c2))?;
                send_output_text(&mut stream, "")?;
                send_release(&mut stream)?;
            }

            "user-lock" | "user-unlock" => {
                let lock = msg.func() == Some("user-lock");
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .filter(|a| !a.starts_with('-'))
                    .collect();
                for arg in args {
                    let local = local_for(&cwd, &arg);
                    let depot = depot_for(&cwd, &arg);
                    if lock {
                        let allowed = {
                            let st = state.write_ok();
                            has_write_access(&st, &user, &depot)
                        };
                        if !allowed {
                            send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                            send_release(&mut stream)?;
                            continue 'session;
                        }
                    }
                    let opened = {
                        let mut st = state.write_ok();
                        match st.opened.get_mut(&local) {
                            Some(o)
                                if (o.client.is_empty() || o.client == client)
                                    && o.depot_file == depot =>
                            {
                                o.locked = lock;
                                true
                            }
                            _ => false,
                        }
                    };
                    if !opened {
                        send_message_line(
                            &mut stream,
                            "554768766",
                            "[%argc% - file(s)|File(s)] not opened on this client.",
                            &[("argc", &arg)],
                        )?;
                    } else if lock {
                        send_message_line(&mut stream, "285219092", "%depotFile% - locking", &[("depotFile", &depot)])?;
                    } else {
                        send_message_line(&mut stream, "285219096", "%depotFile% - unlocking", &[("depotFile", &depot)])?;
                    }
                }
                send_release(&mut stream)?;
            }

            "user-integrate" | "user-copy" => {
                let args = msg.args();
                let raw: Vec<String> = args
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let branch_name = flag_value(&msg.args(), "-b").unwrap_or_default();
                let mut positional: Vec<String> = Vec::new();
                let mut skip_next = false;
                for arg in &raw {
                    if skip_next {
                        skip_next = false;
                        continue;
                    }
                    if arg == "-b" {
                        skip_next = true;
                        continue;
                    }
                    if arg.starts_with('-') {
                        continue;
                    }
                    positional.push(arg.clone());
                }
                let (from_depot, to_depot, to) = if branch_name.is_empty() {
                    let from = positional.first().cloned().unwrap_or_default();
                    let to = positional.get(1).cloned().unwrap_or_default();
                    (
                        depot_for(&cwd, &from),
                        depot_for(&cwd, &to),
                        to,
                    )
                } else {
                    let Some(target) = positional.first().cloned() else {
                        send_message_line(
                            &mut stream,
                            "805379416",
                            "Usage: integrate -b branch [file ...]",
                            &[],
                        )?;
                        send_release(&mut stream)?;
                        continue 'session;
                    };
                    let view = {
                        let st = state.write_ok();
                        st.branches.get(&branch_name).map(|b| b.view.clone())
                    };
                    let Some(view) = view else {
                        send_message_line(
                            &mut stream,
                            "822220069",
                            "Branch '%branch%' unknown - use 'branch' command to create it.",
                            &[("branch", &branch_name)],
                        )?;
                        send_release(&mut stream)?;
                        continue 'session;
                    };
                    let to_depot = depot_for(&cwd, &target);
                    let mut source = None;
                    for line in view.lines() {
                        let mut parts = line.split_whitespace();
                        let (Some(src), Some(dst)) = (parts.next(), parts.next()) else {
                            continue;
                        };
                        if let Some(mapped) = map_branch_path(src, dst, &to_depot) {
                            source = Some(mapped);
                            break;
                        }
                    }
                    let Some(source) = source else {
                        send_message_line(
                            &mut stream,
                            "822220069",
                            "%path% - no such file(s).",
                            &[("path", &to_depot)],
                        )?;
                        send_release(&mut stream)?;
                        continue 'session;
                    };
                    (source, to_depot, target)
                };
                let in_view = { VIEW_CTX.with(|v| v.borrow().allows_local(&to, &cwd)) };
                if !in_view {
                    let root = VIEW_CTX.with(|v| v.borrow().root.clone());
                    send_message_line(&mut stream, "839061543", "Path '%path%' is not under client's root '%root%'.", &[("path", &to), ("root", &root)])?;
                    send_release(&mut stream)?;
                    continue 'session;
                }
                let (allowed, branch_denied) = {
                    let st = state.write_ok();
                    let target = has_open_access(&st, &user, &to_depot);
                    let source = has_read_access(&st, &user, &from_depot);
                    let branch = msg.func() == Some("user-integrate")
                        && right_denied(&st, &user, &from_depot, "branch");
                    (target && source, branch)
                };
                if !allowed || branch_denied {
                    send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                    send_release(&mut stream)?;
                    continue 'session;
                }
                let source = { state.write_ok().files.get(&from_depot).cloned() };
                match source {
                    Some(source) => {
                        let local = local_for(&cwd, &to);
                        if !workspace_local_allowed(&state.read_ok(), &client, &local) {
                            send_message_line(
                                &mut stream,
                                "839061543",
                                "Path '%path%' is not under client's root.",
                                &[("path", &to)],
                            )?;
                            send_release(&mut stream)?;
                            continue 'session;
                        }
                        let resolve_action = if msg.func() == Some("user-copy") {
                            "integrate"
                        } else {
                            "branch"
                        };
                        let exclusive = filetype_is_exclusive(&source.head_type);
                        let open_conflict = {
                            let st = state.write_ok();
                            exclusive_open_conflict(&st, &client, &to_depot)
                        };
                        if let Some((owner, other_client)) = open_conflict {
                            send_message_line(
                                &mut stream,
                                "805379477",
                                "%depotFile% - can't integrate exclusive file already opened",
                                &[("depotFile", &to_depot)],
                            )?;
                            send_message_line(
                                &mut stream,
                                "805379478",
                                "... %depotFile% - also opened by %user%@%client%",
                                &[
                                    ("depotFile", &to_depot),
                                    ("user", &owner),
                                    ("client", &other_client),
                                ],
                            )?;
                            send_release(&mut stream)?;
                            continue 'session;
                        }
                        // Never send source bytes over a workspace file that
                        // holds local work. Record the conflict instead.
                        let conflict = {
                            let mut st = state.write_ok();
                            create_resolve_if_conflict(
                                &mut st,
                                &client,
                                &local,
                                &to_depot,
                                &from_depot,
                                resolve_action,
                                allow_local_io,
                            )
                        };
                        if conflict {
                            let target_rev = {
                                let st = state.write_ok();
                                st.files
                                    .get(&to_depot)
                                    .map(|rec| rec.head_rev)
                                    .unwrap_or(1)
                            };
                            let work_rev = format!("#{}", target_rev);
                            send_message_line(
                                &mut stream,
                                "352327942",
                                "%depotFile%%workRev% - must resolve %resolveType% from %fromFile%%fromRev%",
                                &[
                                    ("depotFile", &to_depot),
                                    ("workRev", &work_rev),
                                    ("resolveType", resolve_action),
                                    ("fromFile", &from_depot),
                                    ("fromRev", &format!("#{}", source.head_rev)),
                                ],
                            )?;
                        } else {
                            let (size, digest) = stored_size_digest(
                                &source.content,
                                source.content_size,
                                &source.content_digest,
                            );
                            let size = size.to_string();
                            let mut of = Message::new();
                            of.put("path", local.as_str())
                                .put("perms", "ro")
                                .put("type", "000")
                                .put("serverSize", size.as_str())
                                .put("fileSize", size.as_str())
                                .put("digest", digest.as_str())
                                .put("handle", "integ")
                                .put("func", "client-OpenFile");
                            send(&mut stream, &of)?;
                            send_content_file_chunks(
                                &mut stream,
                                "integ",
                                root,
                                &source.content,
                                &source.content_id,
                            )?;
                            let mut cf = Message::new();
                            cf.put("data", "")
                                .put("commit", "")
                                .put("handle", "integ")
                                .put("func", "client-CloseFile");
                            send(&mut stream, &cf)?;
                            let token = new_token();
                            let integrec = make_integ_rec(&to_depot, &from_depot);
                            let mut ack = Message::new();
                            ack.put("func2", token.as_str())
                                .put("handle", "integ")
                                .put("integRec", integrec)
                                .put("confirm", "dm-IntegFile")
                                .put("decline", "dm-IntegFileFailed")
                                .put("func", "client-Ack");
                            send(&mut stream, &ack)?;
                            send_message_line(
                                &mut stream,
                                "352327942",
                                "%depotFile%%workRev% - %action%/%'sync'% from %fromFile%%fromRev%",
                                &[
                                    ("depotFile", &to_depot),
                                    ("workRev", "#1"),
                                    ("action", "branch"),
                                    ("fromFile", &from_depot),
                                    ("fromRev", "#1"),
                                ],
                            )?;
                        }
                        {
                            let mut st = state.write_ok();
                            st.opened.insert(
                                local.clone(),
                                OpenedFile {
                                    depot_file: to_depot.clone(),
                                    action: "branch".to_string(),
                                    local_file: local.clone(),
                                    change: 0,
                                    locked: exclusive,
                                    client: client.clone(),
                                    file_type: source.head_type.clone(),
                                },
                            );
                        }
                        fseq += 1;
                        let mut fl = Message::new();
                        fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                        send(&mut stream, &fl)?;
                        if conflict {
                            // No client file transfer was requested, so finish
                            // the command here instead of waiting for dm-IntegFile.
                            send_release(&mut stream)?;
                        }
                    }
                    None => {
                        send_message_line(&mut stream, "822220069", "%path% - no such file(s).", &[("path", &from_depot)])?;
                        send_release(&mut stream)?;
                    }
                }
            }

            "dm-IntegFile" => {
                send_release(&mut stream)?;
            }

            "dm-IntegFileFailed" => {
                send_release(&mut stream)?;
            }

            "dm-UnshelveFile" => {
                if unshelve_pending > 0 {
                    unshelve_pending -= 1;
                }
                if unshelve_pending == 0 {
                    send_release(&mut stream)?;
                }
            }

            "dm-UnshelveFileFailed" => {
                unshelve_pending = 0;
                send_release(&mut stream)?;
            }

            "user-labelsync" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let delete = args.iter().any(|a| a == "-d");
                let mut label = String::new();
                let mut files = Vec::new();
                let mut i = 0;
                while i < args.len() {
                    if args[i] == "-l" {
                        if let Some(v) = args.get(i + 1) {
                            label = v.clone();
                        }
                        i += 2;
                        continue;
                    }
                    if !args[i].starts_with('-') {
                        files.push(args[i].clone());
                    }
                    i += 1;
                }
                if label.is_empty() || files.is_empty() {
                    send_message_line(&mut stream, "805379471", "Usage: labelsync -l label [ -d ] files ...", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let (label_exists, label_owned) = {
                    let st = state.write_ok();
                    (
                        st.label_specs.contains_key(&label) || st.labels.contains_key(&label),
                        st.label_specs
                            .get(&label)
                            .map(|l| l.owner == user)
                            .unwrap_or(false)
                            || is_super_user(&st, &user),
                    )
                };
                if label_exists && !label_owned {
                    deny_permission(&mut stream)?;
                    send_release(&mut stream)?;
                    continue;
                }
                if !label_exists {
                    send_message_line(
                        &mut stream,
                        "855775267",
                        "%type% '%name%' unknown - use '%command%' command to create it.",
                        &[("type", "Label"), ("name", &label), ("command", "label")],
                    )?;
                    send_release(&mut stream)?;
                    continue;
                }
                for file in files {
                    let depot = depot_for(&cwd, &file);
                    if delete {
                        let mut st = state.write_ok();
                        if let Some(revs) = st.label_revs.get_mut(&label) {
                            revs.remove(&depot);
                        }
                        let removed = st
                            .labels
                            .get_mut(&label)
                            .map(|v| {
                                let before = v.len();
                                v.retain(|f| f != &depot);
                                v.len() != before
                            })
                            .unwrap_or(false);
                        drop(st);
                        if removed {
                            send_message_line(&mut stream, "301996305", "%depotFile%%haveRev% - deleted", &[("depotFile", &depot), ("haveRev", "#1")])?;
                        } else {
                            send_message_line(&mut stream, "554768763", "[%argc% - label|Label] in sync.", &[("argc", &depot)])?;
                        }
                    } else {
                        let added = {
                            let mut st = state.write_ok();
                            st.label_specs.entry(label.clone()).or_insert_with(|| LabelRecord {
                                name: label.clone(),
                                owner: user.clone(),
                                time: unix_now(),
                                description: format!("Created by {}.", user),
                                options: "unlocked noautoreload".to_string(),
                                view: "//depot/...".to_string(),
                            });
                            let head = st.files.get(&depot).map(|r| r.head_rev).unwrap_or(1);
                            st.label_revs
                                .entry(label.clone())
                                .or_default()
                                .insert(depot.clone(), head);
                            let list = st.labels.entry(label.clone()).or_insert_with(Vec::new);
                            if list.contains(&depot) {
                                false
                            } else {
                                list.push(depot.clone());
                                true
                            }
                        };
                        if added {
                            send_message_line(&mut stream, "301996304", "%depotFile%%haveRev% - added", &[("depotFile", &depot), ("haveRev", "#1")])?;
                        } else {
                            send_message_line(&mut stream, "554768763", "[%argc% - label|Label] in sync.", &[("argc", &depot)])?;
                        }
                    }
                }
                send_release(&mut stream)?;
            }

            "user-tag" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let delete = args.iter().any(|a| a == "-d");
                let mut label = String::new();
                let mut files = Vec::new();
                let mut i = 0;
                while i < args.len() {
                    if args[i] == "-l" {
                        if let Some(v) = args.get(i + 1) {
                            label = v.clone();
                        }
                        i += 2;
                        continue;
                    }
                    if !args[i].starts_with('-') {
                        files.push(args[i].clone());
                    }
                    i += 1;
                }
                let (label_exists, label_owned) = {
                    let st = state.write_ok();
                    (
                        st.label_specs.contains_key(&label) || st.labels.contains_key(&label),
                        st.label_specs
                            .get(&label)
                            .map(|l| l.owner == user)
                            .unwrap_or(false)
                            || is_super_user(&st, &user),
                    )
                };
                if label_exists && !label_owned {
                    deny_permission(&mut stream)?;
                    send_release(&mut stream)?;
                    continue;
                }
                if !label_exists {
                    send_message_line(
                        &mut stream,
                        "855775267",
                        "%type% '%name%' unknown - use '%command%' command to create it.",
                        &[("type", "Label"), ("name", &label), ("command", "label")],
                    )?;
                    send_release(&mut stream)?;
                    continue;
                }
                for file in files {
                    let depot = depot_for(&cwd, &file);
                    let mut st = state.write_ok();
                    if delete {
                        if let Some(revs) = st.label_revs.get_mut(&label) {
                            revs.remove(&depot);
                        }
                    } else {
                        let head = st.files.get(&depot).map(|r| r.head_rev).unwrap_or(1);
                        st.label_revs
                            .entry(label.clone())
                            .or_default()
                            .insert(depot.clone(), head);
                    }
                    let list = st.labels.entry(label.clone()).or_insert_with(Vec::new);
                    if delete {
                        list.retain(|f| f != &depot);
                        send_message_line(&mut stream, "301996305", "%depotFile%%haveRev% - deleted", &[("depotFile", &depot), ("haveRev", "#1")])?;
                    } else {
                        if !list.contains(&depot) {
                            list.push(depot.clone());
                        }
                        send_message_line(&mut stream, "301996304", "%depotFile%%haveRev% - added", &[("depotFile", &depot), ("haveRev", "#1")])?;
                    }
                }
                send_release(&mut stream)?;
            }

            "user-fixes" => {
                let args = msg.args();
                let change_filter = flag_value(&args, "-c").and_then(|v| v.parse::<u32>().ok());
                let job_filter = flag_value(&args, "-j");
                let (jobs, fixes, changes): (
                    HashMap<String, JobRecord>,
                    HashMap<String, Vec<FixRecord>>,
                    HashMap<u32, ChangeRecord>,
                ) = {
                    let st = state.read_ok();
                    (st.jobs.clone_inner(), st.fixes.clone_inner(), st.changes.clone_inner())
                };
                let mut rows: Vec<(String, FixRecord, JobRecord)> = Vec::new();
                for (job, list) in &fixes {
                    if let Some(jf) = &job_filter {
                        if job != jf {
                            continue;
                        }
                    }
                    let Some(jrec) = jobs.get(job) else { continue };
                    for f in list {
                        if let Some(cf) = change_filter {
                            if f.change != cf {
                                continue;
                            }
                        }
                        rows.push((job.clone(), f.clone(), jrec.clone()));
                    }
                }
                rows.sort_by_key(|(_, f, _)| f.change);
                for (job, f, _) in rows {
                    let change = format!("change {}", f.change);
                    let date = fmt_date(f.time);
                    let _ = changes.get(&f.change);
                    send_message_line(
                        &mut stream,
                        "369105135",
                        "%job% fixed by %change% on %date% by %user%@%client% (%status%)",
                        &[
                            ("job", &job),
                            ("change", &change),
                            ("date", &date),
                            ("user", &f.user),
                            ("client", &f.client),
                            ("status", &f.status),
                        ],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-fix" => {
                let args = msg.args();
                let job = last_nonflag_arg(&msg).unwrap_or_default();
                let change_num = flag_value(&args, "-c").and_then(|v| v.parse::<u32>().ok());
                if args.iter().any(|a| *a == b"-d".as_slice()) {
                    let change = change_num.unwrap_or(0);
                    let removed = {
                        let mut st = state.write_ok();
                        match st.fixes.get_mut(&job) {
                            Some(list) => {
                                let before = list.len();
                                list.retain(|f| f.change != change);
                                let removed = list.len() != before;
                                if list.is_empty() {
                                    st.fixes.remove(&job);
                                }
                                removed
                            }
                            None => false,
                        }
                    };
                    if removed {
                        send_message_line(
                            &mut stream,
                            "301996270",
                            "Deleted fix %job% by %change%.",
                            &[("job", &job), ("change", &format!("change {}", change))],
                        )?;
                    } else {
                        send_message_line(&mut stream, "822220839", "Job '%job%' unknown - use 'job' to create it.", &[("job", &job)])?;
                    }
                    send_release(&mut stream)?;
                    continue;
                }
                let job_exists = { state.write_ok().jobs.contains_key(&job) };
                if !job_exists {
                    send_message_line(&mut stream, "822220839", "Job '%job%' unknown - use 'job' to create it.", &[("job", &job)])?;
                    send_release(&mut stream)?;
                } else {
                    let change_num = change_num.or_else(|| {
                        let st = state.write_ok();
                        st.changes.iter().find(|(_, c)| c.status == "pending").map(|(n, _)| *n)
                    });
                    let Some(change) = change_num else {
                        send_message_line(&mut stream, "822220069", "No changelist specified.", &[])?;
                        send_release(&mut stream)?;
                        continue;
                    };
                    let status = {
                        let st = state.write_ok();
                        match st.changes.get(&change) {
                            Some(c) if c.status == "submitted" || c.status.is_empty() => "closed".to_string(),
                            _ => "open".to_string(),
                        }
                    };
                    {
                        let mut st = state.write_ok();
                        let entry = st.fixes.entry(job.clone()).or_insert_with(Vec::new);
                        if !entry.iter().any(|f| f.change == change) {
                            entry.push(FixRecord {
                                change,
                                status: status.clone(),
                                user: user.clone(),
                                client: client.clone(),
                                time: unix_now(),
                            });
                        }
                        if status == "closed" {
                            if let Some(j) = st.jobs.get_mut(&job) {
                                j.status = "closed".to_string();
                            }
                        }
                    }
                    send_message_line(
                        &mut stream,
                        "318773484",
                        "%job% fixed by %change% (%status%).",
                        &[("job", &job), ("change", &format!("change {}", change)), ("status", &status)],
                    )?;
                    send_release(&mut stream)?;
                }
            }

            "user-typemap" => {
                if msg.args().iter().any(|a| *a == b"-i".as_slice()) {
                    if !require_admin(&mut stream, state, &user)? {
                        continue;
                    }
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("user", user.as_str())
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateTypeMapSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else {
                    let stored = { state.read_ok().typemap.clone() };
                    let mut data = String::from(
                        // Compatibility-only form for `p4 typemap -o`; the prose is original.
                        "# ForceCraft file type mapping form.\n#\n#  TypeMap: one mapping per line. Each line names a file type and a path pattern.\n#\n#  Filetype: the type applied by 'p4 add'.\n#\n#  Path: a depot pattern that selects files for that type.\n\nTypeMap:\n",
                    );
                    for line in stored.lines().filter(|l| !l.trim().is_empty()) {
                        data.push('\t');
                        data.push_str(line.trim());
                        data.push('\n');
                    }
                    send_spec(&mut stream, &data)?;
                }
            }

            "dm-UpdateTypeMapSpec" => {
                if !require_admin(&mut stream, state, &user)? {
                    continue;
                }
                if let Some(data) = msg.get(b"data") {
                    let spec = String::from_utf8_lossy(data).into_owned();
                    // TypeMap is a free-form table: comments may be unindented,
                    // and only the final table body follows the header. Do not
                    // use spec_field(), which stops at the first unindented line.
                    let mut body: Vec<String> = Vec::new();
                    let mut in_table = false;
                    for line in spec.lines() {
                        let trimmed = line.trim();
                        if !in_table {
                            if trimmed.starts_with("TypeMap:") {
                                in_table = true;
                                let rest = trimmed.trim_start_matches("TypeMap:").trim();
                                if !rest.is_empty() {
                                    body.push(rest.to_string());
                                }
                            }
                            continue;
                        }
                        if trimmed.is_empty() {
                            continue;
                        }
                        body.push(trimmed.to_string());
                    }
                    let table = body.join("\n");
                    if let Err(reason) = validate_typemap_table(&table) {
                        send_message_line(
                            &mut stream,
                            "805379470",
                            "TypeMap not saved: %reason%",
                            &[("reason", &reason)],
                        )?;
                        send_release(&mut stream)?;
                        continue 'session;
                    }
                    {
                        let mut st = state.write_ok();
                        record_typemap_change(&mut st, &user, table);
                    }
                    send_message_line(&mut stream, "285219170", "%type% saved.", &[("type", "Typemap")])?;
                }
                send_release(&mut stream)?;
            }

            "user-triggers" => {
                if msg.args().iter().any(|a| *a == b"-i".as_slice()) {
                    if !require_super(&mut stream, state, &user)? {
                        continue;
                    }
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("user", user.as_str())
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateTriggerSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else {
                    let stored = { state.read_ok().triggers.clone() };
                    let body = stored
                        .lines()
                        .filter(|l| !l.trim().is_empty())
                        .map(|l| format!("\t{}", l.trim()))
                        .collect::<Vec<_>>()
                        .join("\n");
                    send_spec(&mut stream, &format!(
                        "# A ForceCraft Trigger Specification.\n#\n#  Triggers:     submit and form validation triggers.\n#\n\nTriggers:\n{}\n",
                        body
                    ))?;
                }
            }

            "dm-UpdateTriggerSpec" => {
                if !require_super(&mut stream, state, &user)? {
                    continue;
                }
                if let Some(data) = msg.get(b"data") {
                    let spec = String::from_utf8_lossy(data).into_owned();
                    let table = spec_field(&spec, "Triggers").unwrap_or_default();
                    let mut st = state.write_ok();
                    if st.triggers != table {
                        st.triggers = table;
                        note_state_mutation();
                    }
                    drop(st);
                    send_message_line(&mut stream, "268441952", "Triggers saved.", &[])?;
                }
                send_release(&mut stream)?;
            }

            "user-spec" => {
                let name = last_nonflag_arg(&msg).unwrap_or_default();
                let fields = spec_fields(&name);
                send_spec(&mut stream, &format!("# A ForceCraft {name} Specification.\n#\n\nFields:\n{}", fields))?;
            }

            "user-archive" => {
                if !require_admin(&mut stream, state, &user)? {
                    continue;
                }
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let Some(archive_depot) = flag_value(&msg.args(), "-D") else {
                    send_message_line(&mut stream, "805379525", "Usage: %'archive -D depot [-n -h -p -q -t -z] files ...'%", &[])?;
                    send_release(&mut stream)?;
                    continue;
                };
                let patterns: Vec<String> = args.iter().filter(|a| !a.starts_with('-')).cloned().collect();
                let depot_ok = {
                    let st = state.write_ok();
                    st.depots.get(&archive_depot).map(|d| d.kind == "archive").unwrap_or(archive_depot == "depot")
                };
                if !depot_ok {
                    send_message_line(&mut stream, "822220069", "Depot '%depot%' is not an archive depot.", &[("depot", &archive_depot)])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let mut any = false;
                let mut st = state.write_ok();
                let depots: Vec<String> = st.files.keys().cloned().collect();
                let matched: Vec<String> = depots
                    .iter()
                    .filter(|depot| {
                        patterns
                            .iter()
                            .any(|p| depot_matches(p, depot) || basename(p) == basename(depot))
                    })
                    .cloned()
                    .collect();
                // Archive rewrites the head row, so a lazy single revision must
                // be present before the record is saved again.
                metadata::hydrate_histories(&mut st, root, &matched);
                for depot in depots {
                    if !patterns.iter().any(|p| depot_matches(p, &depot) || basename(p) == basename(&depot)) {
                        continue;
                    }
                    let Some(rec) = st.files.get(&depot).cloned() else { continue };
                    if rec.head_action == "archive" {
                        continue;
                    }
                    let archive_path = format!("//{}/{}", archive_depot, depot.trim_start_matches("//"));
                    if rec.head_type.starts_with("text") {
                        for rv in &rec.revisions {
                            send_message_line(
                                &mut stream,
                                "301996597",
                                "Not archiving %depotFile%%depotRev%: stored in delta format (+D).",
                                &[("depotFile", &depot), ("depotRev", &format!("#{}", rv.rev))],
                            )?;
                        }
                        continue;
                    }
                    for rv in &rec.revisions {
                        note_state_mutation();
                        st.archives.push(ArchiveEntry {
                            depot: depot.clone(),
                            rev: rv.rev,
                            action: rv.action.clone(),
                            change: rv.change,
                            content: rv.content.clone(),
                            content_id: rv.content_id.clone(),
                            content_size: rv.content_size,
                            content_digest: rv.content_digest.clone(),
                            archive_path: archive_path.clone(),
                        });
                        send_message_line(
                            &mut stream,
                            "318773807",
                            "Archiving %depotFile%%depotRev% to %archiveFile%.",
                            &[
                                ("depotFile", &depot),
                                ("depotRev", &format!("#{}", rv.rev)),
                                ("archiveFile", &archive_path),
                            ],
                        )?;
                        any = true;
                    }
                    if let Some(f) = st.files.get_mut(&depot) {
                        f.head_action = "archive".to_string();
                    }
                }
                if !any {
                    send_message_line(&mut stream, "553720374", "[%argc% - no|No] revisions can be archived.", &[("argc", "")])?;
                }
                drop(st);
                send_release(&mut stream)?;
            }

            "user-restore" => {
                if !require_admin(&mut stream, state, &user)? {
                    continue;
                }
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let Some(archive_depot) = flag_value(&msg.args(), "-D") else {
                    send_message_line(&mut stream, "805379526", "Usage: %'restore -D depot [-n] files...'%", &[])?;
                    send_release(&mut stream)?;
                    continue;
                };
                let patterns: Vec<String> = args.iter().filter(|a| !a.starts_with('-')).cloned().collect();
                let mut st = state.write_ok();
                let mut any = false;
                let depots: Vec<String> = st.files.keys().cloned().collect();
                let matched: Vec<String> = depots
                    .iter()
                    .filter(|depot| {
                        patterns
                            .iter()
                            .any(|p| depot_matches(p, depot) || basename(p) == basename(depot))
                    })
                    .cloned()
                    .collect();
                metadata::hydrate_histories(&mut st, root, &matched);
                for depot in depots {
                    if !patterns.iter().any(|p| depot_matches(p, &depot) || basename(p) == basename(&depot)) {
                        continue;
                    }
                    let Some(idx) = st.archives.iter().rposition(|e| {
                        e.depot == depot && e.archive_path.starts_with(&format!("//{}/", archive_depot))
                    }) else {
                        continue;
                    };
                    let entry = st.archives.remove(idx);
                    note_state_mutation();
                    if let Some(f) = st.files.get_mut(&depot) {
                        f.head_action = entry.action.clone();
                    }
                    send_message_line(
                        &mut stream,
                        "318773808",
                        "Restoring %depotFile%%depotRev% from %archiveFile%.",
                        &[
                            ("depotFile", &depot),
                            ("depotRev", &format!("#{}", entry.rev)),
                            ("archiveFile", &entry.archive_path),
                        ],
                    )?;
                    any = true;
                }
                if !any {
                    let p = patterns.first().cloned().unwrap_or_default();
                    send_message_line(&mut stream, "554768759", "[%argc% - no|No] such file(s).", &[("argc", &p)])?;
                }
                drop(st);
                send_release(&mut stream)?;
            }

            "user-attribute" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let name = flag_value(&msg.args(), "-n").unwrap_or_default();
                let value = flag_value(&msg.args(), "-v");
                let force = args.iter().any(|a| a == "-f");
                if force && !require_admin(&mut stream, state, &user)? {
                    continue;
                }
                let mut files = Vec::new();
                let mut i = 0;
                while i < args.len() {
                    if args[i] == "-n" || args[i] == "-v" || args[i] == "-s" || args[i] == "-I" {
                        i += 2;
                        continue;
                    }
                    if !args[i].starts_with('-') {
                        files.push(args[i].clone());
                    }
                    i += 1;
                }
                if name.is_empty() || files.is_empty() {
                    send_message_line(&mut stream, "805379708", "Usage: %'attribute [-e -f -p] -n name [-v value [-T0|-T1]] files ...'%", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                for file in files {
                    let depot = depot_for(&cwd, &file);
                    let local = local_for(&cwd, &file);
                    let (opened, rev) = {
                        let st = state.write_ok();
                        let opened = st.opened.get(&local).cloned().or_else(|| {
                            if force { None } else { None }
                        });
                        let rev = st.files.get(&depot).map(|r| r.head_rev).unwrap_or(1);
                        (opened, rev)
                    };
                    if opened.is_none() && !force {
                        send_message_line(
                            &mut stream,
                            "554768766",
                            "[%argc% - file(s)|File(s)] not opened on this client.",
                            &[("argc", &file)],
                        )?;
                        continue;
                    }
                    let client_file = format!("//{}/{}", client, depot.trim_start_matches("//depot/"));
                    if let Some(v) = &value {
                        let stored = if args.iter().any(|a| a == "-e") {
                            let bytes: Vec<u8> = (0..v.len())
                                .step_by(2)
                                .filter_map(|i| {
                                    v.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())
                                })
                                .collect();
                            String::from_utf8_lossy(&bytes).into_owned()
                        } else {
                            v.clone()
                        };
                        state
                            .write()
                            .unwrap()
                            .attributes
                            .entry(depot.clone())
                            .or_default()
                            .insert(name.clone(), stored);
                        send_message_line(
                            &mut stream,
                            "318773679",
                            "%depotFile%%depotRev% - %name% set",
                            &[("depotFile", &client_file), ("depotRev", &format!("#{}", rev)), ("name", &name)],
                        )?;
                    } else {
                        state
                            .write()
                            .unwrap()
                            .attributes
                            .get_mut(&depot)
                            .map(|m| m.remove(&name));
                        send_message_line(
                            &mut stream,
                            "318773677",
                            "%depotFile%%depotRev% - %name% cleared",
                            &[("depotFile", &client_file), ("depotRev", &format!("#{}", rev)), ("name", &name)],
                        )?;
                    }
                }
                send_release(&mut stream)?;
            }

            "user-clean" => {
                clean_mode = true;
                clean_preview = msg.args().iter().any(|a| *a == b"-n".as_slice());
                send_reconcile_adds(&mut stream, &mut fseq, &cwd, &client)?;
            }

            "user-streamspec" => {
                if msg.args().iter().any(|a| *a == b"-o".as_slice()) {
                    let fields = spec_fields("spec");
                    send_spec(&mut stream, &format!("# A ForceCraft Spec Specification.\n#\n\nFields:\n{}", fields))?;
                } else {
                    send_release(&mut stream)?;
                }
            }

            "user-logger" => {
                send_release(&mut stream)?;
            }

            "user-login2" => {
                send_message_line(&mut stream, "285220734", "User %user% does not use multi factor authentication.", &[("user", &user)])?;
                send_release(&mut stream)?;
            }

            "user-undo" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .filter(|a| !a.starts_with('-'))
                    .collect();
                if args.is_empty() {
                    send_message_line(&mut stream, "805379416", "Usage: undo file[revRange] ...", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                for spec in args {
                    let (path, want) = split_rev(&spec);
                    let depot = depot_for(&cwd, path);
                    let local = local_for(&cwd, path);
                    hydrate_histories(state, root, &[depot.clone()]);
                    let rec = { state.write_ok().files.get(&depot).cloned() };
                    let Some(rec) = rec else {
                        send_message_line(&mut stream, "554768782", "[%argc% - no|No] file(s) at that revision.", &[("argc", &spec)])?;
                        continue;
                    };
                    let writable = {
                        let st = state.write_ok();
                        has_open_access(&st, &user, &depot)
                    };
                    if !writable {
                        send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                        continue;
                    }
                    let Some(rev) = want.filter(|r| rec.revisions.iter().any(|x| x.rev == *r)) else {
                        send_message_line(&mut stream, "554768782", "[%argc% - no|No] file(s) at that revision.", &[("argc", &spec)])?;
                        continue;
                    };
                    {
                        let mut st = state.write_ok();
                        if rev > 1 {
                            if let Some(prev) = rec.revisions.iter().find(|r| r.rev + 1 == rev) {
                                let reference = if !prev.content.is_empty() {
                                    let id = write_blob(root, &prev.content)?;
                                    BlobRef {
                                        content_id: id,
                                        content_size: prev.content.len() as u64,
                                        content_digest: md5_hex(&prev.content),
                                    }
                                } else {
                                    BlobRef {
                                        content_id: prev.content_id.clone(),
                                        content_size: prev.content_size,
                                        content_digest: prev.content_digest.clone(),
                                    }
                                };
                                st.undo_blobs.insert(depot.clone(), reference);
                                if st.undo_content.remove(&depot).is_some() {
                                    note_state_mutation();
                                }
                            }
                            st.undo_delete.retain(|d| d != &depot);
                        } else {
                            if st.undo_content.remove(&depot).is_some() {
                                note_state_mutation();
                            }
                            st.undo_blobs.remove(&depot);
                            if !st.undo_delete.contains(&depot) {
                                st.undo_delete.insert(depot.clone());
                            }
                        }
                        st.opened.insert(
                            local.clone(),
                            OpenedFile {
                                depot_file: depot.clone(),
                                action: "integrate".to_string(),
                                local_file: local.clone(),
                                change: 0,
                                locked: false,
                                client: client.clone(),
                                file_type: rec.head_type.clone(),
                            },
                        );
                    }
                    send_message_line(
                        &mut stream,
                        "318773544",
                        "%depotFile%%workRev% - opened for %action%",
                        &[("depotFile", &depot), ("workRev", &format!("#{}", rev)), ("action", "integrate")],
                    )?;
                    send_message_line(
                        &mut stream,
                        "318839552",
                        "%how% %fromFile%%fromRev%",
                        &[("how", "undid"), ("fromFile", &depot), ("fromRev", &format!("#{}", rev))],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-review" => {
                let start = flag_value(&msg.args(), "-c")
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(1);
                if let Some(counter) = flag_value(&msg.args(), "-t") {
                    if msg.args().iter().any(|a| *a == b"-c".as_slice()) {
                        state.write_ok().counters.insert(counter, start.to_string());
                        send_release(&mut stream)?;
                        continue;
                    }
                }
                let (changes, specs, users) = {
                    let st = state.read_ok();
                    (st.changes.clone(), st.user_specs.clone(), st.users.clone())
                };
                let mut list: Vec<u32> = changes
                    .iter()
                    .filter(|(n, c)| **n >= start && (c.status.is_empty() || c.status == "submitted"))
                    .map(|(n, _)| *n)
                    .collect();
                list.sort();
                for n in list {
                    let c = &changes[&n];
                    let (email, full) = match specs.get(&c.user) {
                        Some(u) => (u.email.clone(), if u.full_name.is_empty() { c.user.clone() } else { u.full_name.clone() }),
                        None => (users.get(&c.user).cloned().unwrap_or_default(), c.user.clone()),
                    };
                    send_message_line(
                        &mut stream,
                        "335550793",
                        "%change% %user% <%email%> (%fullName%)",
                        &[
                            ("change", &format!("Change {}", n)),
                            ("user", &c.user),
                            ("email", &email),
                            ("fullName", &full),
                        ],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-reviews" => {
                send_release(&mut stream)?;
            }

            "user-populate" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let target_stream = flag_value(&msg.args(), "-S").unwrap_or_default();
                let parent_arg = flag_value(&msg.args(), "-P").unwrap_or_default();
                let branch_name = flag_value(&msg.args(), "-b").unwrap_or_default();
                let reverse = args.iter().any(|a| a == "-r");
                let preview = args.iter().any(|a| a == "-n");
                let force = args.iter().any(|a| a == "-f");
                let desc = flag_value(&msg.args(), "-d").unwrap_or_else(|| "Populated files.".to_string());
                let max = flag_value(&msg.args(), "-m")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(usize::MAX);
                let positional: Vec<String> = {
                    let mut out = Vec::new();
                    let mut i = 0;
                    while i < args.len() {
                        if ["-S", "-P", "-b", "-d", "-m", "-s", "-t"].contains(&args[i].as_str()) {
                            i += 2;
                            continue;
                        }
                        if !args[i].starts_with('-') {
                            out.push(args[i].clone());
                        }
                        i += 1;
                    }
                    out
                };
                let (mut src_root, mut dst_root) = (String::new(), String::new());
                if !target_stream.is_empty() {
                    let parent = {
                        let st = state.write_ok();
                        match st.streams.get(&target_stream) {
                            Some(s) if s.parent.is_empty() || s.parent == "none" => None,
                            Some(s) => Some(s.parent.clone()),
                            None => None,
                        }
                    };
                    let parent = if parent_arg.is_empty() { parent } else { Some(parent_arg) };
                    let Some(parent) = parent else {
                        send_message_line(&mut stream, "805372935", "Missing/wrong number of arguments.", &[])?;
                        send_release(&mut stream)?;
                        continue;
                    };
                    if reverse {
                        src_root = parent;
                        dst_root = target_stream.clone();
                    } else {
                        src_root = target_stream.clone();
                        dst_root = parent;
                    }
                } else if !branch_name.is_empty() {
                    let spec = { state.write_ok().branches.get(&branch_name).cloned() };
                    let Some(spec) = spec else {
                        send_message_line(&mut stream, "855775267", "%type% '%name%' unknown - use '%command%' command to create it.", &[("type", "Branch"), ("name", &branch_name), ("command", "branch")])?;
                        send_release(&mut stream)?;
                        continue;
                    };
                    if let Some(line) = spec.view.lines().next() {
                        let mut parts = line.split_whitespace();
                        let a = parts.next().unwrap_or("");
                        let b = parts.next().unwrap_or("");
                        src_root = a.trim_end_matches("...").trim_end_matches('/').to_string();
                        dst_root = b.trim_end_matches("...").trim_end_matches('/').to_string();
                    }
                } else if positional.len() >= 2 {
                    let (from, _) = split_rev(&positional[0]);
                    let (to, _) = split_rev(&positional[1]);
                    src_root = from.trim_end_matches("...").trim_end_matches('/').to_string();
                    dst_root = to.trim_end_matches("...").trim_end_matches('/').to_string();
                }
                if src_root.is_empty() || dst_root.is_empty() {
                    send_message_line(&mut stream, "805372935", "Missing/wrong number of arguments.", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let src_prefix = format!("{}/", src_root);
                let dst_prefix = format!("{}/", dst_root);
                let files = {
                    let st = state.read_ok();
                    files_metadata(&st)
                };
                let mut plan: Vec<(String, String, ContentSnapshot, String)> = Vec::new();
                for (depot, rec) in &files {
                    let Some(rel) = depot.strip_prefix(&src_prefix) else { continue };
                    if rec.head_action == "delete" && !force {
                        continue;
                    }
                    plan.push((
                        depot.clone(),
                        format!("{}{}", dst_prefix, rel),
                        ContentSnapshot::from_parts(
                            rec.content.clone(),
                            rec.content_id.clone(),
                            rec.content_size,
                            rec.content_digest.clone(),
                        ),
                        rec.head_type.clone(),
                    ));
                    if plan.len() >= max {
                        break;
                    }
                }
                if plan.is_empty() {
                    send_message_line(&mut stream, "805372935", "Missing/wrong number of arguments.", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let conflict = {
                    let st = state.write_ok();
                    plan.iter().any(|(_, to, _, _)| st.files.contains_key(to))
                };
                if conflict {
                    send_message_line(&mut stream, "805575334", "Can't populate target path when files already exist.", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                {
                    let st = state.write_ok();
                    if !plan.iter().all(|(from, to, _, _)| {
                        has_read_access(&st, &user, from) && has_open_access(&st, &user, to)
                    }) {
                        drop(st);
                        send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                        send_release(&mut stream)?;
                        continue;
                    }
                }
                if preview {
                    send_message_line(&mut stream, "301997647", "%fileCount% files branched[ (change %change%)].", &[("fileCount", &plan.len().to_string()), ("change", "")])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let now = unix_now();
                let change = {
                    let mut st = state.write_ok();
                    let n = st.next_change;
                    st.next_change += 1;
                    let mut names = Vec::new();
                    for (_, to, data, ftype) in &plan {
                        names.push(to.clone());
                        st.files.insert(
                            to.clone(),
                            FileRecord {
                                head_rev: 1,
                                head_action: "branch".to_string(),
                                head_type: ftype.clone(),
                                head_time: now,
                                head_change: n,
                                head_mod_time: now,
                                client_file: String::new(),
                                content: data.content.clone(),
                                content_id: data.content_id.clone(),
                                content_size: data.content_size,
                                content_digest: data.content_digest.clone(),
                                revisions: vec![Revision {
                                    rev: 1,
                                    action: "branch".to_string(),
                                    change: n,
                                    time: now,
                                    content: data.content.clone(),
                                    content_id: data.content_id.clone(),
                                    content_size: data.content_size,
                                    content_digest: data.content_digest.clone(),
                                }],
                                history_lazy: false,
                            },
                        );
                        let _ = write_archive_snapshot(root, to, data);
                    }
                    st.changes.insert(
                        n,
                        ChangeRecord {
                            number: n,
                            user: user.clone(),
                            client: client.clone(),
                            time: now,
                            description: desc.clone(),
                            files: names,
                            status: "submitted".to_string(),
                            shelved: Vec::new(),
                            unsubmitted: false,
                        },
                    );
                    n
                };
                send_message_line(
                    &mut stream,
                    "301997647",
                    "%fileCount% files branched[ (change %change%)].",
                    &[("fileCount", &plan.len().to_string()), ("change", &change.to_string())],
                )?;
                send_release(&mut stream)?;
            }

            "user-prune" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let stream_name = flag_value(&msg.args(), "-S").unwrap_or_default();
                let yes = args.iter().any(|a| a == "-y");
                if stream_name.is_empty() {
                    send_message_line(&mut stream, "805372935", "Missing/wrong number of arguments.", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let prefix = format!("{}/", stream_name.trim_end_matches('/'));
                {
                    let st = state.write_ok();
                    if !has_write_access(&st, &user, prefix.trim_end_matches('/')) {
                        drop(st);
                        send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                        send_release(&mut stream)?;
                        continue;
                    }
                }
                let mut victims: Vec<(String, u32)> = {
                    let st = state.write_ok();
                    st.files
                        .iter()
                        .filter(|(d, r)| d.starts_with(&prefix) && r.head_action == "branch" && r.head_rev == 1)
                        .filter(|(d, _)| !st.opened.values().any(|o| &o.depot_file == *d))
                        .map(|(d, r)| (d.clone(), r.head_rev))
                        .collect()
                };
                victims.sort();
                let count = victims.len();
                for (depot, rev) in &victims {
                    send_message_line(
                        &mut stream,
                        "301996344",
                        "%depotFile%%depotRev% - purged",
                        &[("depotFile", depot), ("depotRev", &format!("#{}", rev))],
                    )?;
                }
                if count > 0 {
                    let (code, fmt) = if yes {
                        ("385882421", "Deleted [%onHave% client ][%onLabel% label ][%onInteg% integration ][%onWorking% opened ][%onRev% revision ][%onRevArchive% archived ][%onRevUnload% unloaded ]record(s).")
                    } else {
                        ("385895461", "Would delete [%onHave% client ][%onLabel% label ][%onInteg% integration ][%onWorking% opened ][%onRev% revision ][%onRevArchive% archived ][%onRevUnload% unloaded ]record(s).")
                    };
                    send_message_line(
                        &mut stream,
                        code,
                        fmt,
                        &[
                            ("onHave", ""),
                            ("onLabel", ""),
                            ("onInteg", &(count * 2).to_string()),
                            ("onWorking", ""),
                            ("onRev", &count.to_string()),
                            ("onRevArchive", ""),
                            ("onRevUnload", ""),
                        ],
                    )?;
                }
                if yes {
                    let mut st = state.write_ok();
                    for (depot, _) in &victims {
                        st.files.remove(depot);
                    }
                } else if count > 0 {
                    send_message_line(&mut stream, "536878134", "This was report mode.  Use %'-y'% to remove files.", &[])?;
                }
                send_release(&mut stream)?;
            }

            "user-reshelve" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let Some(source) = flag_value(&msg.args(), "-s").and_then(|v| v.parse::<u32>().ok()) else {
                    send_message_line(&mut stream, "805379708", "Usage: %'reshelve [-p] -s changelist# [file ...]'%", &[])?;
                    send_release(&mut stream)?;
                    continue;
                };
                let target_arg = flag_value(&msg.args(), "-c").and_then(|v| v.parse::<u32>().ok());
                let patterns: Vec<String> = args
                    .iter()
                    .filter(|a| !a.starts_with('-'))
                    .filter(|a| a.parse::<u32>().ok() != Some(source) && a.parse::<u32>().ok() != target_arg)
                    .cloned()
                    .collect();
                let src = { state.write_ok().changes.get(&source).cloned() };
                let Some(src) = src else {
                    send_message_line(&mut stream, "554768749", "[%argc% - no|No] such changelist.", &[("argc", &source.to_string())])?;
                    send_release(&mut stream)?;
                    continue;
                };
                let mut st = state.write_ok();
                if src.user != user && !is_super_user(&st, &user) {
                    drop(st);
                    send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let target = match target_arg {
                    Some(t) => t,
                    None => {
                        let n = st.next_change;
                        st.next_change += 1;
                        n
                    }
                };
                let mut copied: Vec<ShelvedFile> = src
                    .shelved
                    .iter()
                    .filter(|sf| {
                        patterns.is_empty()
                            || patterns.iter().any(|p| depot_matches(p, &sf.depot_file) || basename(p) == basename(&sf.depot_file))
                    })
                    .cloned()
                    .collect();
                let mut files: Vec<String> = Vec::new();
                for sf in &copied {
                    let rev = st.files.get(&sf.depot_file).map(|r| r.head_rev).unwrap_or(1);
                    send_message_line(
                        &mut stream,
                        "318773583",
                        "%action% %depotFile%%depotRev%",
                        &[("action", &sf.action), ("depotFile", &sf.depot_file), ("depotRev", &format!("#{}", rev))],
                    )?;
                    files.push(sf.depot_file.clone());
                }
                if let Some(rec) = st.changes.get_mut(&target) {
                    rec.shelved.append(&mut copied);
                    rec.status = "shelved".to_string();
                    rec.unsubmitted = false;
                } else {
                    st.changes.insert(
                        target,
                        ChangeRecord {
                            number: target,
                            user: user.clone(),
                            client: client.clone(),
                            time: unix_now(),
                            description: src.description.clone(),
                            files,
                            status: "shelved".to_string(),
                            shelved: copied,
                            unsubmitted: false,
                        },
                    );
                }
                drop(st);
                send_message_line(
                    &mut stream,
                    "285220252",
                    "%change% files shelved.",
                    &[("change", &format!("Change {}", target))],
                )?;
                send_release(&mut stream)?;
            }

            "user-list" => {
                send_message_line(&mut stream, "805379659", "Usage: %'list [-l label [-d]] [-C] [-M] files...'%", &[])?;
                send_release(&mut stream)?;
            }

            "user-streamlog" => {
                let name = last_nonflag_arg(&msg).unwrap_or_default();
                let stream_rec = { state.read_ok().streams.get(&name).cloned() };
                let Some(stream_rec) = stream_rec else {
                    send_message_line(&mut stream, "838998050", "%type% '%name%' doesn't exist.", &[("type", "Stream"), ("name", &name)])?;
                    send_release(&mut stream)?;
                    continue;
                };
                send_message_line(&mut stream, "285219047", "%depotFile%", &[("depotFile", &stream_rec.name)])?;
                if stream_rec.change > 0 {
                    send_message_line(
                        &mut stream,
                        "369171432",
                        "%change% %action%[ on %date%][ by %user%][@%client%][ %description%]",
                        &[
                            ("change", &format!("change {}", stream_rec.change)),
                            ("action", "branch"),
                            ("date", &fmt_date(stream_rec.time)),
                            ("user", &stream_rec.owner),
                            ("client", &stream_rec.client),
                            ("description", &format!(" 'Stream {} saved.'", stream_rec.name)),
                        ],
                    )?;
                }
                let (parent, parent_change) = {
                    let st = state.read_ok();
                    let parent = if stream_rec.parent.is_empty() { "none".to_string() } else { stream_rec.parent.clone() };
                    let pc = st.streams.get(&parent).map(|p| p.change).unwrap_or(0);
                    (parent, pc)
                };
                send_message_line(
                    &mut stream,
                    "335694874",
                    "%how% %fromFile%%fromRev% '%field%' ",
                    &[
                        ("how", "branch"),
                        ("fromFile", &parent),
                        ("fromRev", &if parent == "none" { String::new() } else { format!("@{}", parent_change) }),
                        ("field", "Paths"),
                    ],
                )?;
                send_release(&mut stream)?;
            }

            "user-istat" => {
                let name = last_nonflag_arg(&msg).unwrap_or_default();
                let (stream_rec, parent_rec) = {
                    let st = state.read_ok();
                    let stream_rec = st.streams.get(&name).cloned();
                    let parent_rec = stream_rec
                        .as_ref()
                        .and_then(|s| if s.parent.is_empty() || s.parent == "none" { None } else { st.streams.get(&s.parent).cloned() });
                    (stream_rec, parent_rec)
                };
                let Some(stream_rec) = stream_rec else {
                    send_message_line(&mut stream, "838998050", "%type% '%name%' doesn't exist.", &[("type", "Stream"), ("name", &name)])?;
                    send_release(&mut stream)?;
                    continue;
                };
                let parent = if stream_rec.parent.is_empty() { "none".to_string() } else { stream_rec.parent.clone() };
                let parent_type = parent_rec
                    .as_ref()
                    .map(|p| if p.kind.is_empty() { "mainline".to_string() } else { p.kind.clone() })
                    .unwrap_or_else(|| "none".to_string());
                let mut m = Message::new();
                m.put("stream", stream_rec.name.as_str())
                    .put("parent", parent.as_str())
                    .put("type", if stream_rec.kind.is_empty() { "mainline" } else { stream_rec.kind.as_str() })
                    .put("parentType", parent_type.as_str())
                    .put("firmerThanParent", "false")
                    .put("changeFlowsToParent", "false")
                    .put("changeFlowsFromParent", "false")
                    .put("integToParent", "false")
                    .put("integToParentHow", "none")
                    .put("func", "client-FstatInfo");
                send(&mut stream, &m)?;
                send_release(&mut stream)?;
            }

            "user-resolved" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let patterns: Vec<String> = args
                    .iter()
                    .filter(|arg| !arg.starts_with('-'))
                    .cloned()
                    .collect();
                let records = {
                    let st = state.read_ok();
                    resolve_records_for(&st, &client, Some(true), &patterns, &cwd)
                };
                if records.is_empty() {
                    let arg = last_nonflag_arg(&msg).unwrap_or_default();
                    send_message_line(&mut stream, "554768769", "[%argc% - no|No] file(s) resolved.", &[("argc", &arg)])?;
                } else {
                    for rec in records {
                        // `p4 resolved` prints the local path, action and the
                        // accepted source revision.
                        let line = format_resolved_line(&rec);
                        send_message_line(&mut stream, "318773565", "%line%", &[("line", &line)])?;
                    }
                }
                send_release(&mut stream)?;
            }

            "user-integrated" => {
                let arg = last_nonflag_arg(&msg).unwrap_or_default();
                send_message_line(&mut stream, "554768761", "[%argc% - no|No] file(s) integrated.", &[("argc", &arg)])?;
                send_release(&mut stream)?;
            }

            "user-key" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let delete = args.iter().any(|a| a == "-d");
                let positional: Vec<String> = args.iter().filter(|a| !a.starts_with('-')).cloned().collect();
                let Some(name) = positional.first() else {
                    send_message_line(&mut stream, "805379708", "Usage: %'key [ -d ] name [ value ]'%", &[])?;
                    send_release(&mut stream)?;
                    continue;
                };
                if delete || positional.len() >= 2 {
                    let allowed = {
                        let st = state.write_ok();
                        is_admin_user(&st, &user)
                    };
                    if !allowed {
                        deny_permission(&mut stream)?;
                        send_release(&mut stream)?;
                        continue;
                    }
                }
                if delete {
                    state.write_ok().keys.remove(name);
                    send_message_line(&mut stream, "285220466", "Key %counterName% deleted.", &[("counterName", name)])?;
                } else if positional.len() >= 2 {
                    let value = positional[1].clone();
                    state.write_ok().keys.insert(name.clone(), value);
                    send_message_line(&mut stream, "285220467", "Key %counterName% set.", &[("counterName", name)])?;
                } else {
                    let allowed = {
                        let st = state.read_ok();
                        has_level_somewhere(&st, &user, 1)
                    };
                    if !allowed {
                        deny_permission(&mut stream)?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    let value = { state.read_ok().keys.get(name).cloned().unwrap_or_default() };
                    send_message_line(&mut stream, "285219942", "%counterValue%", &[("counterValue", &value)])?;
                }
                send_release(&mut stream)?;
            }

            "user-keys" => {
                let allowed = {
                    let st = state.read_ok();
                    has_level_somewhere(&st, &user, 1)
                };
                if !allowed {
                    deny_permission(&mut stream)?;
                    send_release(&mut stream)?;
                    continue;
                }
                let mut keys: Vec<(String, String)> = {
                    let st = state.read_ok();
                    st.keys.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
                };
                keys.sort();
                for (k, v) in keys {
                    send_message_line(&mut stream, "301996240", "%counterName% = %counterValue%", &[("counterName", &k), ("counterValue", &v)])?;
                }
                send_release(&mut stream)?;
            }

            "user-property" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let add = args.iter().any(|a| a == "-a");
                let delete = args.iter().any(|a| a == "-d");
                let list = args.iter().any(|a| a == "-l");
                if !(add || delete || list) {
                    send_message_line(&mut stream, "805379708", "Usage: %'property [ -a -n name -v value | -d -n name | -l [ -n name ] ] [ -s sequence ] [ -u user | -g group ] [ -A ] [ -F filter -T taglist -m max ]'%", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                if (add || delete) && !require_admin(&mut stream, state, &user)? {
                    continue;
                }
                let name = flag_value(&msg.args(), "-n").unwrap_or_default();
                let value = flag_value(&msg.args(), "-v").unwrap_or_default();
                let sequence = flag_value(&msg.args(), "-s")
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(1);
                let user_scope = flag_value(&msg.args(), "-u").unwrap_or_default();
                let group_scope = flag_value(&msg.args(), "-g").unwrap_or_default();
                let max = flag_value(&msg.args(), "-m")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(usize::MAX);
                if add {
                    let mut st = state.write_ok();
                    let before = st.properties.len();
                    let mut changed = false;
                    if let Some(p) = st.properties.iter_mut().find(|p| {
                        p.name == name && p.sequence == sequence && p.user == user_scope && p.group == group_scope
                    }) {
                        if p.value != value {
                            p.value = value;
                            changed = true;
                        }
                    } else {
                        st.properties.push(PropRecord {
                            name: name.clone(),
                            value: value.clone(),
                            sequence,
                            user: user_scope,
                            group: group_scope,
                        });
                        changed = true;
                    }
                    if changed {
                        note_state_mutation();
                    }
                    let action = if st.properties.len() > before { "added" } else { "set" };
                    drop(st);
                    send_message_line(&mut stream, "301997690", "Property %settingName% %action%.", &[("settingName", &name), ("action", action)])?;
                } else if delete {
                    let mut st = state.write_ok();
                    let before = st.properties.len();
                    st.properties.retain(|p| {
                        !(p.name == name && p.sequence == sequence && p.user == user_scope && p.group == group_scope)
                    });
                    if st.properties.len() != before {
                        note_state_mutation();
                    }
                    drop(st);
                    send_message_line(&mut stream, "285220475", "Property %settingName% deleted.", &[("settingName", &name)])?;
                } else {
                    let mut props: Vec<PropRecord> = {
                        let st = state.read_ok();
                        st.properties
                            .iter()
                            .filter(|p| name.is_empty() || p.name == name)
                            .filter(|p| user_scope.is_empty() || p.user == user_scope)
                            .filter(|p| group_scope.is_empty() || p.group == group_scope)
                            .cloned()
                            .collect()
                    };
                    // Show only the highest sequence for each name.
                    props.sort_by(|a, b| b.sequence.cmp(&a.sequence));
                    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
                    let mut shown = 0;
                    for p in props {
                        if !seen.insert(p.name.clone()) {
                            continue;
                        }
                        if shown >= max {
                            break;
                        }
                        send_message_line(
                            &mut stream,
                            "301996763",
                            "%settingName% = %settingNalue%",
                            &[("settingName", &p.name), ("settingNalue", &p.value)],
                        )?;
                        shown += 1;
                    }
                }
                send_release(&mut stream)?;
            }

            "user-interchanges" => {
                let args = msg.args();
                let branch = flag_value(&args, "-b").unwrap_or_default();
                if !branch.is_empty() {
                    let known = { state.read_ok().branches.contains_key(&branch) };
                    if !known {
                        send_message_line(
                            &mut stream,
                            "855775267",
                            "%type% '%name%' unknown - use '%command%' command to create it.",
                            &[("type", "Branch"), ("name", &branch), ("command", "branch")],
                        )?;
                    }
                }
                send_release(&mut stream)?;
            }

            "user-pull" => {
                if !require_super(&mut stream, state, &user)? {
                    continue;
                }
                if let Ok(master) = std::env::var("FORCECRAFT_MASTER") {
                    if !master.is_empty() && !msg.args().iter().any(|a| *a == b"-l".as_slice()) {
                        match pull_remote_state(&master, root) {
                            Ok(mut new_state) => {
                                mark_metadata_dirty(&mut new_state);
                                let change = new_state
                                    .counters
                                    .get("change")
                                    .cloned()
                                    .unwrap_or_else(|| "0".to_string());
                                *state.write_ok() = new_state;
                                note_state_mutation();
                                save_state(root, state);
                                send_message_line(&mut stream, "285219968", "Pulled change %change%.", &[("change", &change)])?;
                            }
                            Err(e) => {
                                send_message_line(&mut stream, "822220069", "%path% - replication failed: %error%", &[("path", &master), ("error", &e)])?;
                            }
                        }
                        send_release(&mut stream)?;
                        continue;
                    }
                }
                if !msg.args().iter().any(|a| *a == b"-l".as_slice()) {
                    send_message_line(&mut stream, "807607738", "Pull only allowed on replica servers.", &[])?;
                }
                send_release(&mut stream)?;
            }

            "user-push" => {
                if !require_super(&mut stream, state, &user)? {
                    continue;
                }
                if let Ok(edge) = std::env::var("FORCECRAFT_EDGE") {
                    if !edge.is_empty() {
                        let master_addr = advertised_addr(&local);
                        match push_remote_state(&edge, root, state, &master_addr) {
                            Ok(()) => {
                                let change = {
                                    let st = state.write_ok();
                                    st.counters.get("change").cloned().unwrap_or_else(|| "0".to_string())
                                };
                                send_message_line(&mut stream, "285219968", "Pushed change %change%.", &[("change", &change)])?;
                            }
                            Err(e) => {
                                send_message_line(&mut stream, "822220069", "%path% - replication failed: %error%", &[("path", &edge), ("error", &e)])?;
                            }
                        }
                        send_release(&mut stream)?;
                        continue;
                    }
                }
                send_message_line(&mut stream, "805379871", "Server has not been configured to provide this service.", &[])?;
                send_release(&mut stream)?;
            }

            "user-journalcopy" => {
                send_message_line(&mut stream, "807608014", "This command must be used with a standby replica.", &[])?;
                send_release(&mut stream)?;
            }

            "user-broker" => {
                let prog = program_label(&prog);
                send_message_line(
                    &mut stream,
                    "805379098",
                    &format!("Unknown command.  Try '%'{prog} help'%' for info."),
                    &[],
                )?;
                send_release(&mut stream)?;
            }

            "user-fetch" => {
                send_message_line(&mut stream, "805379871", "Server has not been configured to provide this service.", &[])?;
                send_release(&mut stream)?;
            }

            "user-resubmit" => {
                let list = msg.args().iter().any(|a| *a == b"-l".as_slice());
                let mut changes: Vec<ChangeRecord> = {
                    let st = state.write_ok();
                    st.changes.values().filter(|c| c.unsubmitted).cloned().collect()
                };
                changes.sort_by_key(|c| c.number);
                if list {
                    send_message_line(&mut stream, "268443392", "Unsubmitted changes:", &[])?;
                    for c in changes {
                        let desc = if c.description.is_empty() {
                            String::new()
                        } else {
                            format!(" '{}'", c.description)
                        };
                        send_message_line(
                            &mut stream,
                            "352327886",
                            "%change% on %date% by %user%@%client%%description%",
                            &[
                                ("change", &format!("Change {}", c.number)),
                                ("date", &fmt_date_time(c.time)),
                                ("user", &c.user),
                                ("client", &c.client),
                                ("description", &desc),
                            ],
                        )?;
                    }
                    send_release(&mut stream)?;
                    continue;
                }
                // Automatic mode: re-apply the shelf contents as new revisions.
                let mut st = state.write_ok();
                let now = unix_now();
                for c in changes.drain(..) {
                    if c.user != user && !is_super_user(&st, &user) {
                        drop(st);
                        send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                        send_release(&mut stream)?;
                        continue 'session;
                    }
                    for sf in &c.shelved {
                        metadata::hydrate_histories(
                            &mut st,
                            root,
                            std::slice::from_ref(&sf.depot_file),
                        );
                        if sf.action == "add" || !st.files.contains_key(&sf.depot_file) {
                            st.files.insert(
                                sf.depot_file.clone(),
                                FileRecord {
                                    head_rev: 1,
                                    head_action: "add".to_string(),
                                    head_type: "text".to_string(),
                                    head_time: now,
                                    head_change: c.number,
                                    head_mod_time: now,
                                    client_file: String::new(),
                                    content: sf.content.clone(),
                                    content_id: sf.content_id.clone(),
                                    content_size: sf.content_size,
                                    content_digest: sf.content_digest.clone(),
                                    revisions: vec![Revision {
                                        rev: 1,
                                        action: "add".to_string(),
                                        change: c.number,
                                        time: now,
                                        content: sf.content.clone(),
                                        content_id: sf.content_id.clone(),
                                        content_size: sf.content_size,
                                        content_digest: sf.content_digest.clone(),
                                    }],
                                    history_lazy: false,
                                },
                            );
                        } else if let Some(f) = st.files.get_mut(&sf.depot_file) {
                            let rev = f.head_rev + 1;
                            f.head_rev = rev;
                            f.head_action = sf.action.clone();
                            f.head_change = c.number;
                            f.head_time = now;
                            f.head_mod_time = now;
                            f.content = sf.content.clone();
                            f.content_id = sf.content_id.clone();
                            f.content_size = sf.content_size;
                            f.content_digest = sf.content_digest.clone();
                            f.revisions.push(Revision {
                                rev,
                                action: sf.action.clone(),
                                change: c.number,
                                time: now,
                                content: sf.content.clone(),
                                content_id: sf.content_id.clone(),
                                content_size: sf.content_size,
                                content_digest: sf.content_digest.clone(),
                            });
                        }
                    }
                    if let Some(rec) = st.changes.get_mut(&c.number) {
                        rec.status = "submitted".to_string();
                        rec.unsubmitted = false;
                        rec.shelved.clear();
                    }
                    send_message_line(
                        &mut stream,
                        "285219966",
                        "%change% submitted.",
                        &[("change", &format!("Change {}", c.number))],
                    )?;
                }
                drop(st);
                send_release(&mut stream)?;
            }

            "user-unsubmit" => {
                if !require_admin(&mut stream, state, &user)? {
                    continue;
                }
                let enabled = {
                    let st = state.write_ok();
                    st.config
                        .get("server.allowrewrite")
                        .map(|v| v == "1" || v == "true")
                        .unwrap_or(false)
                };
                if !enabled {
                    send_message_line(
                        &mut stream,
                        "805379871",
                        "Server has not been configured to provide this service.",
                        &[],
                    )?;
                    send_release(&mut stream)?;
                    continue;
                }
                let preview = msg.args().iter().any(|a| *a == b"-n".as_slice());
                let mut changes: Vec<u32> = Vec::new();
                for a in msg.args() {
                    let t = String::from_utf8_lossy(a).into_owned();
                    if let Some(n) = t.strip_prefix('@').and_then(|v| v.parse::<u32>().ok()) {
                        changes.push(n);
                    }
                }
                if changes.is_empty() {
                    send_message_line(&mut stream, "805379708", "Usage: %'unsubmit [-n] @change ...'%", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                for change in changes {
                    let rec = { state.write_ok().changes.get(&change).cloned() };
                    let Some(rec) = rec else {
                        send_message_line(&mut stream, "554768749", "[%argc% - no|No] such changelist.", &[("argc", &change.to_string())])?;
                        continue;
                    };
                    if rec.status != "submitted" && !rec.status.is_empty() {
                        send_message_line(&mut stream, "822286363", "%change% is already committed.", &[("change", &format!("Change {}", change))])?;
                        continue;
                    }
                    if rec.user != user || rec.client != client {
                        send_message_line(
                            &mut stream,
                            "839195695",
                            "'%trigger%' validation failed: %result%",
                            &[("trigger", "unsubmit"), ("result", "change was submitted by a different user or client")],
                        )?;
                        continue;
                    }
                    if preview {
                        continue;
                    }
                    let mut shelved: Vec<ShelvedFile> = Vec::new();
                    {
                        let mut st = state.write_ok();
                        for depot in &rec.files {
                            metadata::hydrate_histories(
                                &mut st,
                                root,
                                std::slice::from_ref(depot),
                            );
                            let Some(file) = st.files.get(depot).cloned() else { continue };
                            let Some(rv) = file.revisions.iter().find(|r| r.change == change).cloned() else { continue };
                            // Only head revisions can be unsubmitted.
                            if rv.rev != file.head_rev {
                                continue;
                            }
                            shelved.push(ShelvedFile {
                                depot_file: depot.clone(),
                                action: rv.action.clone(),
                                content: rv.content.clone(),
                                content_id: rv.content_id.clone(),
                                content_size: rv.content_size,
                                content_digest: rv.content_digest.clone(),
                            });
                            let prev = file.revisions.iter().filter(|r| r.rev < rv.rev).max_by_key(|r| r.rev).cloned();
                            match prev {
                                Some(p) => {
                                    if let Some(f) = st.files.get_mut(depot) {
                                        f.head_rev = p.rev;
                                        f.head_action = p.action.clone();
                                        f.head_change = p.change;
                                        f.head_time = p.time;
                                        f.head_mod_time = p.time;
                                        f.content = p.content.clone();
                                        f.content_id = p.content_id.clone();
                                        f.content_size = p.content_size;
                                        f.content_digest = p.content_digest.clone();
                                        f.revisions.retain(|r| r.rev != rv.rev);
                                    }
                                }
                                None => {
                                    st.files.remove(depot);
                                    st.attributes.remove(depot);
                                    let hk = have_key(&client, depot);
                                    st.have.remove(&hk);
                                    st.have_rev.remove(&hk);
                                }
                            }
                        }
                        if let Some(c) = st.changes.get_mut(&change) {
                            c.status = "shelved".to_string();
                            c.shelved = shelved;
                            c.unsubmitted = true;
                        }
                    }
                    send_message_line(
                        &mut stream,
                        "285219671",
                        "Change %change% unsubmitted and shelved.",
                        &[("change", &change.to_string())],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-verify" => {
                if !require_admin(&mut stream, state, &user)? {
                    continue;
                }
                let arg = first_arg(&msg);
                let depot = depot_path(&arg);
                let readable = {
                    let st = state.write_ok();
                    has_read_access(&st, &user, &depot)
                };
                if !readable {
                    send_message_line(&mut stream, "822220069", "%path% - no such file(s).", &[("path", &depot)])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let rec = { state.write_ok().files.get(&depot).cloned() };
                if let Some(rec) = rec {
                    let rev = format!("#{}", rec.head_rev);
                    let change = format!("change {}", rec.head_change);
                    let digest = stored_size_digest(
                        &rec.content,
                        rec.content_size,
                        &rec.content_digest,
                    )
                    .1;
                    send_message_line(
                        &mut stream,
                        "385882474",
                        "%depotFile%%depotRev% - %action% %change% (%type%) %digest%[ %status%]",
                        &[
                            ("depotFile", &depot),
                            ("depotRev", &rev),
                            ("action", &rec.head_action),
                            ("change", &change),
                            ("type", &rec.head_type),
                            ("digest", &digest),
                            ("status", ""),
                        ],
                    )?;
                } else {
                    send_message_line(&mut stream, "822220069", "%path% - no such file(s).", &[("path", &depot)])?;
                }
                send_release(&mut stream)?;
            }

            "user-dbstat" => {
                if !require_super(&mut stream, state, &user)? {
                    continue;
                }
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let all = args.iter().any(|a| a == "-a");
                let wanted: Vec<String> = args
                    .iter()
                    .filter(|a| !a.starts_with('-'))
                    .map(|a| a.trim_start_matches("db.").to_string())
                    .collect();
                if !all && wanted.is_empty() {
                    send_message_line(&mut stream, "805379416", "Usage: %'dbstat [ -h -f | -p [ -w worklevel ] [ -n numfiles ] ] { -a | dbtable ... }\n       dbstat -s'%", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let counts: HashMap<String, usize> = {
                    let st = state.write_ok();
                    let mut m = HashMap::new();
                    m.insert("config".to_string(), st.config.len());
                    m.insert("counters".to_string(), st.counters.len());
                    m.insert("user".to_string(), st.users.len() + st.user_specs.len());
                    m.insert("group".to_string(), st.groups.len());
                    m.insert("depot".to_string(), st.depots.len() + 1);
                    m.insert("stream".to_string(), st.streams.len());
                    m.insert("change".to_string(), st.changes.len());
                    m.insert("desc".to_string(), st.changes.len());
                    m.insert("job".to_string(), st.jobs.len());
                    m.insert("fix".to_string(), st.fixes.len());
                    m.insert("label".to_string(), st.labels.len() + st.label_specs.len());
                    m.insert("have".to_string(), st.have.len());
                    m.insert("locks".to_string(), st.opened.values().filter(|o| o.locked).count());
                    m.insert("protect".to_string(), st.protects.lines().count());
                    m.insert("view".to_string(), st.clients.len());
                    m.insert("rev".to_string(), st.files.len());
                    m.insert("bodtext".to_string(), st.files.len());
                    m.insert("monitor".to_string(), 1);
                    m.insert("ticket".to_string(), st.tickets.len());
                    m
                };
                let mut names: Vec<String> = if all {
                    counts.keys().cloned().collect()
                } else {
                    wanted
                };
                names.sort();
                for name in names {
                    let count = counts.get(&name).copied().unwrap_or(0);
                    let digest = md5_hex(format!("{}:{}", name, count).as_bytes());
                    let checksum = u32::from_str_radix(&digest[..8], 16).unwrap_or(0);
                    let text = format!(
                        "db.{}\n\tinternal+leaf 0+1\n\tpage size 8k end page {}\n\tgeneration {} levels 1 fanout 0\n\tChecksum {}\n",
                        name,
                        (count + 1).max(1),
                        count + 3,
                        checksum
                    );
                    send_message_line(&mut stream, "268435456", "%text%", &[("text", &text)])?;
                }
                send_release(&mut stream)?;
            }

            "user-configure" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                match args.first().map(|s| s.as_str()) {
                    Some("show") => {
                        let var = args.get(1);
                        let port = std::env::var("FORCECRAFT_PORT").unwrap_or_else(|_| "1666".to_string());
                        let mut lines = Vec::new();
                        match var {
                            Some(v) => {
                                let val = {
                                    let st = state.read_ok();
                                    st.config.get(v).cloned()
                                };
                                if let Some(val) = val {
                                    lines.push(format!("{}={}", v, val));
                                }
                            }
                            None => {
                                lines.push(format!("P4ROOT={} (-r)", root));
                                let bind_host = std::env::var("FORCECRAFT_BIND")
                                    .unwrap_or_else(|_| "0.0.0.0".to_string());
                                let bind = if bind_host.contains(':') {
                                    bind_host
                                } else {
                                    format!("{}:{}", bind_host, port)
                                };
                                lines.push(format!("P4PORT={} (-p)", bind));
                                let journal = std::env::var("P4JOURNAL")
                                    .ok()
                                    .filter(|value| !value.is_empty())
                                    .unwrap_or_else(|| format!("{}/journal", root));
                                lines.push(format!("P4JOURNAL={} (-J)", journal));
                                let debug_value = std::env::var("P4DEBUG").unwrap_or_default();
                                if !debug_value.is_empty() {
                                    lines.push(format!("P4DEBUG={}", debug_value));
                                }
                                let log = std::env::var("P4LOG")
                                    .ok()
                                    .filter(|value| !value.is_empty())
                                    .unwrap_or_else(|| format!("{}/log", root));
                                lines.push(format!("P4LOG={} (-L)", log));
                                if debug_value.trim().is_empty() {
                                    lines.push("server: 1 (P4DEBUG)".to_string());
                                } else {
                                    for entry in debug_value.split(',').filter(|e| !e.trim().is_empty()) {
                                        if let Some((name, level)) = entry.split_once('=') {
                                            lines.push(format!("{}: {} (P4DEBUG)", name.trim(), level.trim()));
                                        }
                                    }
                                }
                                let cfg = { state.read_ok().config.clone() };
                                let mut keys: Vec<_> = cfg.keys().cloned().collect();
                                keys.sort();
                                for k in keys {
                                    lines.push(format!("{}={} (configure)", k, cfg[&k]));
                                }
                            }
                        }
                        send_output_text(&mut stream, &format!("{}\n", lines.join("\n")))?;
                        send_release(&mut stream)?;
                    }
                    Some("set") => {
                        if !require_super(&mut stream, state, &user)? {
                            continue;
                        }
                        let assignment = args.get(1).cloned().unwrap_or_default();
                        if let Some((name, value)) = assignment.split_once('=') {
                            state.write_ok().config.insert(name.to_string(), value.to_string());
                            send_message_line(
                                &mut stream,
                                "335551925",
                                "For server '%serverName%', configuration variable '%variableName%' set to '%value%'",
                                &[("serverName", "any"), ("variableName", name), ("value", value)],
                            )?;
                        } else {
                            send_message_line(&mut stream, "805372935", "Missing/wrong number of arguments.", &[])?;
                        }
                        send_release(&mut stream)?;
                    }
                    Some("unset") => {
                        if !require_super(&mut stream, state, &user)? {
                            continue;
                        }
                        let name = args.get(1).cloned().unwrap_or_default();
                        let existed = state.write_ok().config.remove(&name).is_some();
                        let fmt = if existed {
                            "For server '%serverName%', configuration variable '%variableName%' unset."
                        } else {
                            "For server '%serverName%', configuration variable '%variableName%' is not set."
                        };
                        send_message_line(
                            &mut stream,
                            "335551926",
                            fmt,
                            &[("serverName", "any"), ("variableName", &name)],
                        )?;
                        send_release(&mut stream)?;
                    }
                    Some("history") => {
                        send_release(&mut stream)?;
                    }
                    _ => {
                        send_message_line(&mut stream, "805379416", "Usage: configure { show [ allservers | <name> | <variable> ] | set [--comment=<comment>] [<name>#]variable=value | unset [--comment=<comment>] [<name>#]variable | history | help }", &[])?;
                        send_release(&mut stream)?;
                    }
                }
            }

            "user-admin" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                if !require_super(&mut stream, state, &user)? {
                    continue;
                }
                match args.first().map(|s| s.as_str()) {
                    Some("checkpoint") => {
                        let dir = std::path::Path::new(root);
                        let mut n = 1u32;
                        if let Ok(entries) = std::fs::read_dir(dir) {
                            for e in entries.flatten() {
                                let name = e.file_name().to_string_lossy().into_owned();
                                let Some(rest) = name.strip_prefix("checkpoint.") else {
                                    continue;
                                };
                                let number = rest
                                    .strip_suffix(".db")
                                    .unwrap_or(rest)
                                    .split('.')
                                    .next()
                                    .and_then(|v| v.parse::<u32>().ok());
                                if let Some(number) = number {
                                    n = n.max(number + 1);
                                }
                            }
                        }
                        // Flush pending metadata first, then take a consistent
                        // SQLite snapshot (`VACUUM INTO`).
                        save_state_to(root, "state.json", state)?;
                        let name = format!("checkpoint.{}", n);
                        let destination = dir.join(format!("{name}.db"));
                        metadata::checkpoint(root, &destination)?;
                        {
                            let st = state.write_ok();
                            write_blob_manifest(root, &st)?;
                            write_named_blob_manifest(root, &name, &st)?;
                        }
                        send_release(&mut stream)?;
                    }
                    Some("journal") => {
                        save_state_to(root, "journal", state)?;
                        send_release(&mut stream)?;
                    }
                    Some("gcblobs") => {
                        let removed = {
                            let st = state.write_ok();
                            gc_unreferenced_blobs(root, &st, 3600)?
                        };
                        send_message_line(
                            &mut stream,
                            "301996900",
                            "Removed %count% unreferenced blob(s).",
                            &[("count", &removed.to_string())],
                        )?;
                        send_release(&mut stream)?;
                    }
                    Some("verifymeta") => {
                        save_state(root, state);
                        let current = {
                            let st = state.read_ok();
                            serde_json::to_value(&*st)
                        };
                        match (current, metadata::load(root)) {
                            (Ok(current), Some(loaded)) => {
                                let loaded = serde_json::to_value(&loaded);
                                match loaded {
                                    Ok(loaded) => {
                                        let mut diffs = Vec::new();
                                        if let (Some(a), Some(b)) = (current.as_object(), loaded.as_object()) {
                                            let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
                                            keys.sort();
                                            keys.dedup();
                                            for key in keys {
                                                if a.get(key) != b.get(key) {
                                                    diffs.push(key.clone());
                                                }
                                            }
                                        } else {
                                            diffs.push("non-object state".to_string());
                                        }
                                        if diffs.is_empty() {
                                            send_message_line(&mut stream, "301996902", "Metadata verified: %count% top-level sections match.", &[("count", &current.as_object().map(|o| o.len()).unwrap_or(0).to_string())])?;
                                        } else {
                                            let list = diffs.join(", ");
                                            send_message_line(&mut stream, "301996903", "Metadata mismatch in: %fields%", &[("fields", &list)])?;
                                        }
                                    }
                                    Err(error) => {
                                        send_message_line(&mut stream, "301996904", "Metadata verification failed serializing loaded state: %error%", &[("error", &error.to_string())])?;
                                    }
                                }
                            }
                            (Err(error), _) => {
                                send_message_line(&mut stream, "301996904", "Metadata verification failed serializing state: %error%", &[("error", &error.to_string())])?;
                            }
                            (_, None) => {
                                send_message_line(&mut stream, "301996905", "Metadata verification failed: metadata.db could not be loaded.", &[])?;
                            }
                        }
                        send_release(&mut stream)?;
                    }
                    Some("typemaphistory") => {
                        let args: Vec<String> = msg
                            .args()
                            .iter()
                            .map(|a| String::from_utf8_lossy(a).into_owned())
                            .collect();
                        let _ = args;
                        let selected = flag_value(&msg.args(), "-n")
                            .and_then(|value| value.parse::<usize>().ok());
                        let st = state.read_ok();
                        if let Some(index) = selected {
                            match st.typemap_history.get(index.saturating_sub(1)) {
                                Some(entry) => {
                                    send_message_line(
                                        &mut stream,
                                        "301997130",
                                        "Typemap entry %index% by %user% at %date%.",
                                        &[
                                            ("index", &index.to_string()),
                                            ("user", &entry.user),
                                            ("date", &fmt_date_time(entry.time)),
                                        ],
                                    )?;
                                    send_message_line(&mut stream, "301997131", "Previous:", &[])?;
                                    for line in entry.previous.lines() {
                                        send_message_line(
                                            &mut stream,
                                            "301997132",
                                            "%line%",
                                            &[("line", line)],
                                        )?;
                                    }
                                    send_message_line(&mut stream, "301997133", "Current:", &[])?;
                                    for line in entry.next.lines() {
                                        send_message_line(
                                            &mut stream,
                                            "301997132",
                                            "%line%",
                                            &[("line", line)],
                                        )?;
                                    }
                                }
                                None => {
                                    send_message_line(
                                        &mut stream,
                                        "301997134",
                                        "No typemap history entry %index% (1-%count%).",
                                        &[
                                            ("index", &index.to_string()),
                                            ("count", &st.typemap_history.len().to_string()),
                                        ],
                                    )?;
                                }
                            }
                        } else {
                            send_message_line(
                                &mut stream,
                                "301997135",
                                "Typemap history: %count% entries.",
                                &[("count", &st.typemap_history.len().to_string())],
                            )?;
                            for (index, entry) in st.typemap_history.iter().enumerate() {
                                send_message_line(
                                    &mut stream,
                                    "301997136",
                                    "%index% %date% %user%: %before% -> %after% lines",
                                    &[
                                        ("index", &(index + 1).to_string()),
                                        ("date", &fmt_date_time(entry.time)),
                                        ("user", &entry.user),
                                        ("before", &entry.previous.lines().count().to_string()),
                                        ("after", &entry.next.lines().count().to_string()),
                                    ],
                                )?;
                            }
                        }
                        drop(st);
                        send_release(&mut stream)?;
                    }
                    Some("verifyblobs") => {
                        let name = args.get(1).cloned().unwrap_or_else(|| "blobs.manifest".to_string());
                        let valid_name = (name == "blobs.manifest"
                            || (name.starts_with("checkpoint.") && name.ends_with(".blobs")))
                            && !name.contains('/')
                            && !name.contains('\\')
                            && name != "..";
                        if !valid_name {
                            send_message_line(&mut stream, "301996902", "Invalid manifest name '%name%'.", &[("name", &name)])?;
                            send_release(&mut stream)?;
                            continue 'session;
                        }
                        let manifest = if name == "blobs.manifest" {
                            // The default manifest is generated on demand so a
                            // long-running server never rewrites it per save.
                            let st = state.read_ok();
                            manifest_text(root, &st)
                        } else {
                            let path = std::path::Path::new(root).join(&name);
                            std::fs::read_to_string(&path).unwrap_or_default()
                        };
                        let (checked, missing, corrupt) = verify_blob_manifest(root, &manifest);
                        send_message_line(
                            &mut stream,
                            "301996901",
                            "Verified %checked% blob(s): %missing% missing, %corrupt% corrupt.",
                            &[
                                ("checked", &checked.to_string()),
                                ("missing", &missing.to_string()),
                                ("corrupt", &corrupt.to_string()),
                            ],
                        )?;
                        send_release(&mut stream)?;
                    }
                    Some("sysinfo") => {
                        if args.len() > 1 {
                            send_message_line(
                                &mut stream,
                                "805379272",
                                "Usage: %'admin sysinfo'%",
                                &[],
                            )?;
                            send_release(&mut stream)?;
                            continue 'session;
                        }
                        let (files, changes, clients, users) = {
                            let st = state.read_ok();
                            (
                                st.files.len(),
                                st.changes.len(),
                                st.clients.len(),
                                st.users.len() + st.user_specs.len(),
                            )
                        };
                        let uptime_secs = SERVER_START
                            .get()
                            .map(|started| started.elapsed().as_secs())
                            .unwrap_or(0);
                        let active = SERVER_ACTIVE
                            .get()
                            .map(|active| active.load(Ordering::Relaxed))
                            .unwrap_or(0);
                        let admission = SERVER_ADMISSION
                            .get()
                            .map(|stats| stats.snapshot(active))
                            .unwrap_or_else(|| format!("active={active}"));
                        for line in sysinfo_lines(
                            root,
                            stream.is_tls(),
                            replica,
                            uptime_secs,
                            files,
                            changes,
                            clients,
                            users,
                            &admission,
                        ) {
                            send_message_line(
                                &mut stream,
                                "301997200",
                                "%line%",
                                &[("line", &line)],
                            )?;
                        }
                        send_release(&mut stream)?;
                    }
                    Some("stop") => {
                        send_release(&mut stream)?;
                        let _ = stream.flush();
                        save_state(root, state);
                        std::process::exit(0);
                    }
                    Some("restart") => {
                        send_release(&mut stream)?;
                        let _ = stream.flush();
                        save_state(root, state);
                        // Non-zero so a systemd `Restart=on-failure` unit
                        // actually restarts; `stop` above stays down.
                        std::process::exit(75);
                    }
                    Some("quota") => {
                        let list = args.iter().any(|arg| arg.as_str() == "--list");
                        let delete = args.iter().any(|arg| arg.as_str() == "--delete");
                        let user_target = text_flag_value(&args, "--user");
                        let depot_target = text_flag_value(&args, "--depot");
                        let max_file_size = match text_flag_value(&args, "--max-file-size") {
                            Some(value) => match value.parse::<u64>() {
                                Ok(bytes) => Some(bytes),
                                Err(_) => {
                                    send_message_line(
                                        &mut stream,
                                        "301997111",
                                        "Invalid --max-file-size value '%value%'.",
                                        &[("value", &value)],
                                    )?;
                                    send_release(&mut stream)?;
                                    continue 'session;
                                }
                            },
                            None => None,
                        };
                        let max_bytes = match text_flag_value(&args, "--max-bytes") {
                            Some(value) => match value.parse::<u64>() {
                                Ok(bytes) => Some(bytes),
                                Err(_) => {
                                    send_message_line(
                                        &mut stream,
                                        "301997111",
                                        "Invalid --max-bytes value '%value%'.",
                                        &[("value", &value)],
                                    )?;
                                    send_release(&mut stream)?;
                                    continue 'session;
                                }
                            },
                            None => None,
                        };
                        let usage = "Usage: admin quota { --list | --user <name> | --depot <path> } [--max-file-size <bytes>] [--max-bytes <bytes>] [--delete]";

                        if list {
                            if user_target.is_some()
                                || depot_target.is_some()
                                || delete
                                || max_file_size.is_some()
                                || max_bytes.is_some()
                            {
                                send_message_line(
                                    &mut stream,
                                    "301997110",
                                    "%usage%",
                                    &[("usage", usage)],
                                )?;
                                send_release(&mut stream)?;
                                continue 'session;
                            }
                            match metadata::list_quotas(root) {
                                Ok(quotas) => {
                                    for quota in quotas {
                                        let line = format!(
                                            "Quota {} '{}': max file size {}, max bytes {}.",
                                            quota.scope,
                                            quota.id,
                                            quota_limit_text(quota.max_file_size),
                                            quota_limit_text(quota.max_bytes)
                                        );
                                        send_message_line(
                                            &mut stream,
                                            "301997113",
                                            "%line%",
                                            &[("line", &line)],
                                        )?;
                                    }
                                }
                                Err(error) => {
                                    send_message_line(
                                        &mut stream,
                                        "301997111",
                                        "Quota list failed: %error%.",
                                        &[("error", &error.to_string())],
                                    )?;
                                    send_release(&mut stream)?;
                                    continue 'session;
                                }
                            }
                            let defaults = metadata::default_limits();
                            let line = format!(
                                "Defaults: max file size {}, user bytes {}, depot bytes {}.",
                                quota_limit_text(defaults.max_file_size),
                                quota_limit_text(defaults.max_user_bytes),
                                quota_limit_text(defaults.max_depot_bytes)
                            );
                            send_message_line(
                                &mut stream,
                                "301997114",
                                "%line%",
                                &[("line", &line)],
                            )?;
                            send_release(&mut stream)?;
                            continue 'session;
                        }

                        let (scope, id) = match (user_target, depot_target) {
                            (Some(id), None) => ("user", id),
                            (None, Some(id)) => ("depot", id),
                            _ => {
                                send_message_line(
                                    &mut stream,
                                    "301997110",
                                    "%usage%",
                                    &[("usage", usage)],
                                )?;
                                send_release(&mut stream)?;
                                continue 'session;
                            }
                        };

                        if delete {
                            match metadata::remove_quota(root, scope, &id) {
                                Ok(true) => {
                                    let line = format!("Quota {} '{}' removed.", scope, id);
                                    send_message_line(
                                        &mut stream,
                                        "301997112",
                                        "%line%",
                                        &[("line", &line)],
                                    )?;
                                }
                                Ok(false) => {
                                    let line = format!("No quota is set for {} '{}'.", scope, id);
                                    send_message_line(
                                        &mut stream,
                                        "301997112",
                                        "%line%",
                                        &[("line", &line)],
                                    )?;
                                }
                                Err(error) => {
                                    send_message_line(
                                        &mut stream,
                                        "301997111",
                                        "Quota removal failed: %error%.",
                                        &[("error", &error.to_string())],
                                    )?;
                                }
                            }
                            send_release(&mut stream)?;
                            continue 'session;
                        }

                        // A set replaces both fields; omitted limits become
                        // unlimited for that row (the env default still applies).
                        let file_limit = max_file_size.unwrap_or(0);
                        let byte_limit = max_bytes.unwrap_or(0);
                        match metadata::set_quota(root, scope, &id, file_limit, byte_limit) {
                            Ok(()) => {
                                let line = format!(
                                    "Quota {} '{}': max file size {}, max bytes {}.",
                                    scope,
                                    id,
                                    quota_limit_text(file_limit),
                                    quota_limit_text(byte_limit)
                                );
                                send_message_line(
                                    &mut stream,
                                    "301997112",
                                    "%line%",
                                    &[("line", &line)],
                                )?;
                            }
                            Err(error) => {
                                send_message_line(
                                    &mut stream,
                                    "301997111",
                                    "Quota update failed: %error%.",
                                    &[("error", &error.to_string())],
                                )?;
                            }
                        }
                        send_release(&mut stream)?;
                    }
                    _ => {
                        send_message_line(&mut stream, "805379272", "Usage: %'admin { checkpoint | journal | gcblobs | verifyblobs | verifymeta | typemaphistory | resetpassword | restart | stop | updatespecdepot | setldapusers | end-journal | sysinfo | resource-monitor | replica-filter-reconcile | quota }'%", &[])?;
                        send_release(&mut stream)?;
                    }
                }
            }

            "user-monitor" => {
                let enabled = {
                    let st = state.read_ok();
                    matches!(st.config.get("monitor").map(|v| v.as_str()), Some("1") | Some("true"))
                };
                if !enabled {
                    send_message_line(&mut stream, "807607433", "Monitor not currently enabled.", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let action = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .find(|a| !a.starts_with('-'))
                    .unwrap_or_else(|| "show".to_string());
                if action == "clear" {
                    if !require_super(&mut stream, state, &user)? {
                        continue;
                    }
                    let current = conn_id;
                    monitors.lock_ok().retain(|m| m.id == current);
                    send_release(&mut stream)?;
                    continue;
                }
                if action != "show" {
                    send_message_line(&mut stream, "805379416", "Usage: monitor show|clear", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                // Arguments, environment, and lock detail are super-only.
                let raw_args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                let verbose = raw_args
                    .iter()
                    .any(|a| matches!(a.as_str(), "-a" | "-l" | "-e" | "-L"));
                if verbose && !require_super(&mut stream, state, &user)? {
                    continue;
                }
                let list: Vec<MonProc> = { monitors.lock_ok().iter().map(|m| MonProc { id: m.id, user: m.user.clone(), client: m.client.clone(), host: m.host.clone(), func: m.func.clone(), args: m.args.clone(), start: m.start }).collect() };
                for p in list {
                    let elapsed = format_uptime(p.start.elapsed().as_secs());
                    let func = p.func.trim_start_matches("user-");
                    send_message_line(
                        &mut stream,
                        "419436950",
                        "%id% [%prog% ][%host% ][%runstate%|T] %user% [%client% ]%elapsed% %function% %args%",
                        &[
                            ("id", &p.id.to_string()),
                            ("prog", ""),
                            ("host", ""),
                            ("runstate", "R"),
                            ("user", &p.user),
                            ("client", ""),
                            ("elapsed", &elapsed),
                            ("function", func),
                            ("args", if verbose { p.args.as_str() } else { "" }),
                        ],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-graph" => {
                let args: Vec<String> = msg
                    .args()
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect();
                if args.is_empty() {
                    send_message_line(&mut stream, "805372935", "Missing/wrong number of arguments.", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let sub = args[0].clone();
                let known_flags = ["-n", "-m", "-u", "-A", "-B", "-p", "-P", "-N", "-X", "-o", "-a", "-t", "--oneline", "--no-abbrev"];
                if let Some(bad) = args.iter().find(|a| {
                    a.starts_with('-') && !known_flags.iter().any(|k| a == k || a.starts_with(&format!("{}=", k)))
                }) {
                    let opt = bad.trim_start_matches('-').to_string();
                    send_message_line(&mut stream, "822150148", "Invalid option: -%option%.", &[("option", &opt)])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let repo = flag_value(&msg.args(), "-n").unwrap_or_default();
                if repo.is_empty() {
                    let (code, fmt) = match sub.as_str() {
                        "log" => ("805388294", "Usage: %'log -n repo [ -u user ] [ -A date ] [ -B date ] [ -p ] [ -P path ] [ -N N ] [ -X N ] [ --oneline[=tree] [--no-abbrev] ] [ -a | -m N ] [ commit... ]'%"),
                        "rev-list" => ("805388304", "Usage: %'rev-list -n repo [ -m N ] [ commit... ]'%"),
                        "cat-file" => ("805388290", "Usage: %'cat-file [ commit | [ -o localFile ] -n repo blob | -t ] object-sha'%"),
                        _ => ("805306368", "Unknown graph command"),
                    };
                    send_message_line(&mut stream, code, fmt, &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let repo_exists = { state.read_ok().repos.contains_key(&repo) };
                if !repo_exists {
                    send_message_line(&mut stream, "822231145", "Repo '%repo%' doesn't exist.", &[("repo", &repo)])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let Some(rel) = safe_rel_path(repo.trim_start_matches("//")) else {
                    send_message_line(&mut stream, "822231145", "Repo '%repo%' doesn't exist.", &[("repo", &repo)])?;
                    send_release(&mut stream)?;
                    continue;
                };
                let gitdir = format!("{}/graph/{}.git", root, rel);
                match sub.as_str() {
                    "log" | "rev-list" => {
                        let mut refname = args
                            .iter()
                            .filter(|a| !a.starts_with('-') && *a != &sub && *a != &repo)
                            .next()
                            .cloned()
                            .unwrap_or_else(|| "refs/heads/master".to_string());
                        if refname.starts_with('-') || refname.contains('\0') {
                            refname = "refs/heads/master".to_string();
                        }
                        let verify = std::process::Command::new("git")
                            .arg(format!("--git-dir={}", gitdir))
                            .args(["rev-parse", "--verify", &format!("{}^{{commit}}", refname)])
                            .output();
                        let has_commit = verify.map(|o| o.status.success()).unwrap_or(false);
                        if !has_commit {
                            send_message_line(
                                &mut stream,
                                "838942802",
                                "Reference %ref% could not be interpreted in repository %repository%",
                                &[("ref", &refname), ("repository", &format!("{}.git", repo))],
                            )?;
                        } else {
                            let mut cmd = std::process::Command::new("git");
                            cmd.arg(format!("--git-dir={}", gitdir));
                            if sub == "rev-list" {
                                cmd.args(["rev-list", "--max-count=10000", &refname]);
                            } else {
                                cmd.args(["log", "-n", "1000", "--pretty=format:%H %an %ae %at %s", &refname]);
                            }
                            if let Ok(out) = cmd.output() {
                                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                                send_output_text(&mut stream, &text)?;
                                if !text.ends_with('\n') {
                                    send_output_text(&mut stream, "")?;
                                }
                            }
                        }
                    }
                    "cat-file" => {
                        let positional: Vec<String> = args.iter().filter(|a| !a.starts_with('-')).cloned().collect();
                        let sha = positional.last().cloned().unwrap_or_default();
                        let is_type = args.iter().any(|a| a == "-t");
                        let valid_sha = (sha.len() == 40 || sha.len() == 64)
                            && sha.chars().all(|c| c.is_ascii_hexdigit());
                        if !valid_sha {
                            send_message_line(
                                &mut stream,
                                "824262808",
                                "Blob data not found in archives for sha %sha%.",
                                &[("sha", &sha)],
                            )?;
                            send_release(&mut stream)?;
                            continue;
                        }
                        if !is_type {
                            let size = std::process::Command::new("git")
                                .arg(format!("--git-dir={}", gitdir))
                                .args(["cat-file", "-s", &sha])
                                .output()
                                .ok()
                                .and_then(|out| {
                                    String::from_utf8_lossy(&out.stdout)
                                        .trim()
                                        .parse::<u64>()
                                        .ok()
                                })
                                .unwrap_or(0);
                            if size > (forcecraft::protocol::MAX_FRAME_SIZE as u64).saturating_sub(1024 * 1024) {
                                send_message_line(
                                    &mut stream,
                                    "824262809",
                                    "Blob %sha% is too large to materialize (%size% bytes).",
                                    &[("sha", &sha), ("size", &size.to_string())],
                                )?;
                                send_release(&mut stream)?;
                                continue;
                            }
                        }
                        let out = std::process::Command::new("git")
                            .arg(format!("--git-dir={}", gitdir))
                            .args(["cat-file", if is_type { "-t" } else { "blob" }, &sha])
                            .output();
                        match out {
                            Ok(o) if o.status.success() => {
                                let mut m = Message::new();
                                m.put("data", o.stdout).put("func", "client-OutputData");
                                send(&mut stream, &m)?;
                            }
                            _ => {
                                send_message_line(
                                    &mut stream,
                                    "824262808",
                                    "Blob data not found in archives for sha %sha%.",
                                    &[("sha", &sha)],
                                )?;
                            }
                        }
                    }
                    _ => {
                        send_message_line(&mut stream, "805306368", "Unknown graph command", &[])?;
                    }
                }
                send_release(&mut stream)?;
            }

            "user-repo" => {
                let args = msg.args();
                let valid_name = |n: &str| {
                    n.starts_with("//")
                        && n.trim_start_matches("//").split('/').count() >= 2
                        && safe_rel_path(n.trim_start_matches("//")).is_some()
                };
                if args.iter().any(|a| *a == b"-i".as_slice() || *a == b"-d".as_slice()) {
                    if !require_super(&mut stream, state, &user)? {
                        continue;
                    }
                }
                if args.iter().any(|a| *a == b"-i".as_slice()) {
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("user", user.as_str())
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateRepoSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else if args.iter().any(|a| *a == b"-d".as_slice()) {
                    let name = last_nonflag_arg(&msg).unwrap_or_default();
                    if !valid_name(&name) {
                        send_message_line(&mut stream, "822165610", "Repo name '%repo%' invalid. Specify name as //depot/repo/name.", &[("repo", &name)])?;
                    } else if state.write_ok().repos.remove(&name).is_some() {
                        send_message_line(&mut stream, "285229160", "Repo %repoName% deleted.", &[("repoName", &name)])?;
                    } else {
                        send_message_line(&mut stream, "822231145", "Repo '%repo%' doesn't exist.", &[("repo", &name)])?;
                    }
                    send_release(&mut stream)?;
                } else {
                    let name = last_nonflag_arg(&msg).unwrap_or_default();
                    if !name.is_empty() && !valid_name(&name) {
                        send_message_line(&mut stream, "822165610", "Repo name '%repo%' invalid. Specify name as //depot/repo/name.", &[("repo", &name)])?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    let existing = if name.is_empty() {
                        None
                    } else {
                        state.read_ok().repos.get(&name).cloned()
                    };
                    let data = match existing {
                        Some(r) => format!(
                            "# A ForceCraft Repo Specification.\n#\n\nRepo:\t{}\n\nOwner:\t{}\n\nCreated:\t{}\n\nDescription:\n\t{}\n\nDefaultBranch:\t{}\n\nOptions:\t{}\n\nGconnMirrorStatus:\tdisabled\n\nGconnMirrorHideFetchUrl:\tfalse\n",
                            r.name,
                            r.owner,
                            fmt_date_time(r.created),
                            r.description,
                            r.default_branch,
                            if r.options.is_empty() { "lfs" } else { &r.options }
                        ),
                        None => format!(
                            "# A ForceCraft Repo Specification.\n#\n\nRepo:\t{}\n\nOwner:\t{}\n\nCreated:\t{}\n\nDescription:\n\tCreated by {}.\n\nOptions:\tlfs\n\nGconnMirrorStatus:\tdisabled\n\nGconnMirrorHideFetchUrl:\tfalse\n",
                            name,
                            user,
                            fmt_date_time(unix_now()),
                            user
                        ),
                    };
                    send_spec(&mut stream, &data)?;
                }
            }

            "dm-UpdateRepoSpec" => {
                if !require_super(&mut stream, state, &user)? {
                    continue;
                }
                if let Some(data) = msg.get(b"data") {
                    let spec = String::from_utf8_lossy(data).into_owned();
                    let name = spec_field(&spec, "Repo").unwrap_or_default();
                    if !(name.starts_with("//")
                        && name.trim_start_matches("//").split('/').count() >= 2
                        && safe_rel_path(name.trim_start_matches("//")).is_some())
                    {
                        send_message_line(&mut stream, "822165610", "Repo name '%repo%' invalid. Specify name as //depot/repo/name.", &[("repo", &name)])?;
                    } else {
                        let owner = spec_field(&spec, "Owner").unwrap_or_else(|| user.clone());
                        let desc = spec_field(&spec, "Description").unwrap_or_default();
                        let branch = spec_field(&spec, "DefaultBranch").unwrap_or_default();
                        let options = spec_field(&spec, "Options").unwrap_or_else(|| "lfs".to_string());
                        if options != "lfs" && options != "nolfs" {
                            send_message_line(&mut stream, "838930475", "Value for field '%field%' must be one of %text%.", &[("field", "Options"), ("text", "lfs/nolfs")])?;
                        } else {
                            state.write_ok().repos.insert(
                                name.clone(),
                                RepoRecord {
                                    name: name.clone(),
                                    owner,
                                    created: unix_now(),
                                    description: desc,
                                    default_branch: branch,
                                    options,
                                },
                            );
                            let rel = safe_rel_path(name.trim_start_matches("//")).unwrap_or_default();
                            let gitdir = format!("{}/graph/{}.git", root, rel);
                            if let Some(parent) = std::path::Path::new(&gitdir).parent() {
                                let _ = std::fs::create_dir_all(parent);
                            }
                            let _ = std::process::Command::new("git")
                                .args(["init", "--bare", &gitdir])
                                .output();
                            send_message_line(&mut stream, "285229158", "Repo %repoName% saved.", &[("repoName", &name)])?;
                        }
                    }
                }
                send_release(&mut stream)?;
            }

            "user-repos" => {
                let filter = flag_value(&msg.args(), "-e");
                let mut repos: Vec<RepoRecord> = { state.read_ok().repos.values().cloned().collect() };
                if let Some(pat) = &filter {
                    let base = pat.trim_end_matches('.').trim_end_matches('/');
                    repos.retain(|r| r.name.starts_with(base));
                }
                repos.sort_by(|a, b| a.name.cmp(&b.name));
                for r in repos {
                    let desc = if r.description.is_empty() {
                        String::new()
                    } else {
                        format!("{} ", r.description)
                    };
                    send_message_line(
                        &mut stream,
                        "352338021",
                        "%repo% %owner% %forked% %created% %description%",
                        &[
                            ("repo", &r.name),
                            ("owner", &r.owner),
                            ("forked", ""),
                            ("created", &fmt_date_time(r.created)),
                            ("description", &desc),
                        ],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-server" => {
                let args = msg.args();
                if args.iter().any(|a| *a == b"-i".as_slice() || *a == b"-d".as_slice()) {
                    if !require_super(&mut stream, state, &user)? {
                        continue;
                    }
                }
                if args.iter().any(|a| *a == b"-i".as_slice()) {
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("user", user.as_str())
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateServerSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else if args.iter().any(|a| *a == b"-d".as_slice()) {
                    let name = last_nonflag_arg(&msg).unwrap_or_default();
                    let existed = state.write_ok().servers.remove(&name).is_some();
                    if existed {
                        send_message_line(&mut stream, "285219479", "Server %serverName% deleted.", &[("serverName", &name)])?;
                    } else {
                        send_message_line(&mut stream, "822220069", "Server '%name%' doesn't exist.", &[("name", &name)])?;
                    }
                    send_release(&mut stream)?;
                } else {
                    let name = last_nonflag_arg(&msg);
                    let existing = name
                        .as_ref()
                        .and_then(|n| state.read_ok().servers.get(n).cloned());
                    let data = match existing {
                        Some(srv) => format!(
                            "# A ForceCraft Server Specification.\n#\n\nServerID:\t{}\n\nType:\t{}\n\nServices:\t{}\n\nDescription:\n\t{}\n",
                            srv.id,
                            if srv.kind.is_empty() { "server" } else { &srv.kind },
                            if srv.services.is_empty() { "standard" } else { &srv.services },
                            srv.description
                        ),
                        None => format!(
                            "# A ForceCraft Server Specification.\n#\n\nServerID:\t{}\n\nType:\tserver\n\nServices:\tstandard\n\nOptions:\tnomandatory\n\nDescription:\n\tCreated by {}.\n",
                            name.unwrap_or_else(|| "newserver".to_string()),
                            user
                        ),
                    };
                    send_spec(&mut stream, &data)?;
                }
            }

            "dm-UpdateServerSpec" => {
                if !require_super(&mut stream, state, &user)? {
                    continue;
                }
                if let Some(data) = msg.get(b"data") {
                    let spec = String::from_utf8_lossy(data).into_owned();
                    let id = spec_field(&spec, "ServerID").unwrap_or_else(|| "newserver".to_string());
                    let kind = spec_field(&spec, "Type").unwrap_or_else(|| "server".to_string());
                    let services = spec_field(&spec, "Services").unwrap_or_else(|| "standard".to_string());
                    let desc = spec_field(&spec, "Description").unwrap_or_default();
                    state.write_ok().servers.insert(
                        id.clone(),
                        ServerRecord { id: id.clone(), kind, services, description: desc },
                    );
                    send_message_line(&mut stream, "285219477", "Server %serverName% saved.", &[("serverName", &id)])?;
                }
                send_release(&mut stream)?;
            }

            "user-servers" => {
                let servers = { state.read_ok().servers.clone() };
                let mut list: Vec<ServerRecord> = servers.into_values().collect();
                list.sort_by(|a, b| a.id.cmp(&b.id));
                for srv in list {
                    let desc = if srv.description.is_empty() {
                        String::new()
                    } else {
                        format!("{} ", srv.description)
                    };
                    send_message_line(
                        &mut stream,
                        "369105561",
                        "%serverID% %type% %name% %address% %services% '%description%'",
                        &[
                            ("serverID", &srv.id),
                            ("type", if srv.kind.is_empty() { "server" } else { &srv.kind }),
                            ("name", ""),
                            ("address", ""),
                            ("services", &srv.services),
                            ("description", &desc),
                        ],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-streams" => {
                let args = msg.args();
                if wants_unloaded_list(&args) {
                    let archived = state.read_ok().archived_streams.clone_inner();
                    send_archived_streams(&mut stream, &archived)?;
                    send_release(&mut stream)?;
                    continue;
                }
                let pattern = last_nonflag_arg(&msg);
                let streams = { state.read_ok().streams.clone() };
                let mut list: Vec<StreamRecord> = streams
                    .into_values()
                    .filter(|s| match &pattern {
                        Some(p) => depot_matches(p, &s.name),
                        None => true,
                    })
                    .collect();
                list.sort_by(|a, b| a.name.cmp(&b.name));
                if list.is_empty() {
                    send_message_line(
                        &mut stream,
                        "554768892",
                        "[%argc% - no|No] such stream.",
                        &[("argc", pattern.as_deref().unwrap_or(""))],
                    )?;
                    send_release(&mut stream)?;
                    continue;
                }
                for s in list {
                    let title = if s.name.contains('/') {
                        s.name.rsplit('/').next().unwrap_or("").to_string()
                    } else {
                        s.description.clone()
                    };
                    let parent = if s.parent.is_empty() { "none".to_string() } else { s.parent.clone() };
                    send_message_line(
                        &mut stream,
                        "352328178",
                        "Stream %stream% %type% %parent% '%title%'[ %status%]",
                        &[
                            ("stream", &s.name),
                            ("type", if s.kind.is_empty() { "mainline" } else { &s.kind }),
                            ("parent", &parent),
                            ("title", &title),
                            ("status", ""),
                        ],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-stream" => {
                let args = msg.args();
                if let Some(name) = last_nonflag_arg(&msg) {
                    if let Some(rest) = name.strip_prefix("//") {
                        let depot = rest.split('/').next().unwrap_or("");
                        let (exists, kind) = {
                            let st = state.read_ok();
                            match st.depots.get(depot) {
                                Some(record) => (true, record.kind.clone()),
                                None if depot == "depot" => (true, "local".to_string()),
                                None => (false, String::new()),
                            }
                        };
                        if exists && kind != "stream" {
                            send_message_line(
                                &mut stream,
                                "822220069",
                                "Depot type for '%depot%' must be 'stream'.",
                                &[("depot", depot)],
                            )?;
                            send_release(&mut stream)?;
                            continue;
                        }
                    }
                }
                if args.iter().any(|a| *a == b"-i".as_slice()) {
                    let allowed = {
                        let st = state.write_ok();
                        has_level_somewhere(&st, &user, 3)
                    };
                    if !allowed {
                        deny_permission(&mut stream)?;
                        send_release(&mut stream)?;
                        continue;
                    }
                }
                if args.iter().any(|a| *a == b"-d".as_slice()) {
                    if !require_super(&mut stream, state, &user)? {
                        continue;
                    }
                }
                if args.iter().any(|a| *a == b"-i".as_slice()) {
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("user", user.as_str())
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateStreamSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else if args.iter().any(|a| *a == b"-d".as_slice()) {
                    let name = last_nonflag_arg(&msg).unwrap_or_default();
                    let removed = {
                        let mut st = state.write_ok();
                        let existed = st.streams.contains_key(&name);
                        if existed {
                            st.streams.remove(&name);
                            let n = st.next_change;
                            st.next_change += 1;
                            st.changes.insert(
                                n,
                                ChangeRecord {
                                    number: n,
                                    user: user.clone(),
                                    client: client.clone(),
                                    time: unix_now(),
                                    description: format!("Stream {} deleted.", name),
                                    files: Vec::new(),
                                    status: "submitted".to_string(),
                                    shelved: Vec::new(),
                                    unsubmitted: false,
                                },
                            );
                        }
                        existed
                    };
                    if removed {
                        send_message_line(
                            &mut stream,
                            "301996260",
                            "%domainType% %domainName% deleted.",
                            &[("domainType", "Stream"), ("domainName", &name)],
                        )?;
                    } else {
                        send_message_line(
                            &mut stream,
                            "838998050",
                            "%type% '%name%' doesn't exist.",
                            &[("type", "Stream"), ("name", &name)],
                        )?;
                    }
                    send_release(&mut stream)?;
                } else {
                    let name = last_nonflag_arg(&msg);
                    let existing = name
                        .as_ref()
                        .and_then(|n| state.read_ok().streams.get(n).cloned());
                    let data = match existing {
                        Some(s) => format!(
                            "# A ForceCraft Stream Specification.\n#\n\nStream:\t{}\n\nUpdate:\t{}\n\nAccess:\t{}\n\nOwner:\t{}\n\nName:\t{}\n\nParent:\t{}\n\nType:\t{}\n\nDescription:\n\t{}\n\nOptions:\t{}\n\nParentView:\t{}\n\nPaths:\n{}\n",
                            s.name,
                            fmt_date_time(s.time),
                            fmt_date_time(s.time),
                            s.owner,
                            s.name.rsplit('/').next().unwrap_or(""),
                            if s.parent.is_empty() { "none" } else { &s.parent },
                            if s.kind.is_empty() { "mainline" } else { &s.kind },
                            s.description,
                            s.options,
                            if s.parent_view.is_empty() { "inherit" } else { &s.parent_view },
                            s.paths
                        ),
                        None => {
                            let full = name.unwrap_or_else(|| "//depot/main".to_string());
                            let short = full.rsplit('/').next().unwrap_or("main").to_string();
                            format!(
                                "# A ForceCraft Stream Specification.\n#\n\nStream:\t{}\n\nOwner:\t{}\n\nName:\t{}\n\nParent:\t{}\n\nType:\tdevelopment\n\nDescription:\n\tCreated by {}.\n\nOptions:\tallsubmit unlocked toparent fromparent mergedown\n\nParentView:\tinherit\n\nPaths:\n\tshare ...\n",
                                full,
                                user,
                                short,
                                "none",
                                user
                            )
                        }
                    };
                    send_spec(&mut stream, &data)?;
                }
            }

            "dm-UpdateStreamSpec" => {
                if !require_super(&mut stream, state, &user)? {
                    continue;
                }
                if let Some(data) = msg.get(b"data") {
                    let spec = String::from_utf8_lossy(data).into_owned();
                    let name = spec_field(&spec, "Stream").unwrap_or_default();
                    let owner = spec_field(&spec, "Owner").unwrap_or_else(|| user.clone());
                    let desc = spec_field(&spec, "Description").unwrap_or_default();
                    let kind = spec_field(&spec, "Type").unwrap_or_else(|| "development".to_string());
                    let parent = spec_field(&spec, "Parent").unwrap_or_else(|| "none".to_string());
                    let parent_view = spec_field(&spec, "ParentView").unwrap_or_else(|| "inherit".to_string());
                    let options = spec_field(&spec, "Options").unwrap_or_default();
                    let paths = spec_field(&spec, "Paths").unwrap_or_default();
                    {
                        let mut st = state.write_ok();
                        let n = st.next_change;
                        st.next_change += 1;
                        st.changes.insert(
                            n,
                            ChangeRecord {
                                number: n,
                                user: user.clone(),
                                client: client.clone(),
                                time: unix_now(),
                                description: format!("Stream {} saved.", name),
                                files: Vec::new(),
                                status: "submitted".to_string(),
                                shelved: Vec::new(),
                                unsubmitted: false,
                            },
                        );
                        st.streams.insert(
                            name.clone(),
                            StreamRecord {
                                name: name.clone(),
                                owner,
                                time: unix_now(),
                                description: desc,
                                kind,
                                parent,
                                parent_view,
                                options,
                                paths,
                                change: n,
                                client: client.clone(),
                            },
                        );
                    }
                    send_message_line(
                        &mut stream,
                        "301996258",
                        "%domainType% %domainName% saved.",
                        &[("domainType", "Stream"), ("domainName", &name)],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "user-switch" => {
                if msg.args().iter().any(|a| *a == b"-l".as_slice() || *a == b"-L".as_slice()) {
                    let mut streams: Vec<StreamRecord> =
                        { state.read_ok().streams.values().cloned().collect() };
                    streams.sort_by(|a, b| a.name.cmp(&b.name));
                    for s in streams {
                        let title = s.name.rsplit('/').next().unwrap_or("").to_string();
                        let parent = if s.parent.is_empty() { "none".to_string() } else { s.parent.clone() };
                        send_message_line(
                            &mut stream,
                            "352328178",
                            "Stream %stream% %type% %parent% '%title%'[ %status%]",
                            &[
                                ("stream", &s.name),
                                ("type", if s.kind.is_empty() { "mainline" } else { &s.kind }),
                                ("parent", &parent),
                                ("title", &title),
                                ("status", ""),
                            ],
                        )?;
                    }
                    send_release(&mut stream)?;
                    continue;
                }
                let stream_name = last_nonflag_arg(&msg).unwrap_or_default();
                let spec = { state.read_ok().clients.get(&client).cloned() };
                let Some(spec) = spec else {
                    send_message_line(&mut stream, "805379831", "Switch requires a stream client or a client of type graph.", &[])?;
                    send_release(&mut stream)?;
                    continue;
                };
                let root = spec_field(&spec, "Root").unwrap_or_else(|| cwd.clone());
                if !(cwd == root || cwd.starts_with(&format!("{}/", root))) {
                    send_message_line(
                        &mut stream,
                        "839061543",
                        "Path '%path%' is not under client's root '%root%'.",
                        &[("path", &format!("{}/...", cwd.trim_end_matches('/'))), ("root", &root)],
                    )?;
                    send_release(&mut stream)?;
                    continue;
                }
                let has_stream = spec_field(&spec, "Stream").map(|s| !s.is_empty()).unwrap_or(false);
                if !has_stream {
                    send_message_line(&mut stream, "805379831", "Switch requires a stream client or a client of type graph.", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                if stream_name.is_empty() {
                    send_message_line(&mut stream, "805379416", "Usage: switch [ -l -L -r ] stream", &[])?;
                    send_release(&mut stream)?;
                    continue;
                }
                let known = { state.read_ok().streams.contains_key(&stream_name) };
                if !known {
                    send_message_line(
                        &mut stream,
                        "838998050",
                        "%type% '%name%' doesn't exist.",
                        &[("type", "Stream"), ("name", &stream_name)],
                    )?;
                    send_release(&mut stream)?;
                    continue;
                }
                let updated = set_spec_field(&spec, "Stream", &stream_name);
                state.write_ok().clients.insert(client.clone(), updated);
                send_release(&mut stream)?;
            }

            "user-passwd" => {
                let target = last_nonflag_arg(&msg).unwrap_or_else(|| user.clone());
                if target != user && !require_super(&mut stream, state, &user)? {
                    continue;
                }
                passwd_target = Some(target.clone());
                send_prompt(&mut stream, &mut fseq, "268443531", "Enter new password: ", "56", None, &target, "dm-Passwd")?;
            }

            "dm-Passwd" => {
                let data = msg.get_str("data").unwrap_or_default().to_string();
                let target = passwd_target.clone().unwrap_or_else(|| user.clone());
                if passwd_first.is_none() {
                    if data.len() < 8 {
                        send_message_line(&mut stream, "822353439", "Password should be at least %size% characters in length.", &[("size", "8")])?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    passwd_first = Some(data.clone());
                    send_prompt(&mut stream, &mut fseq, "268443532", "Re-enter new password: ", "48", Some(&data), &target, "dm-Passwd")?;
                } else {
                    let first = passwd_first.take().unwrap();
                    if data == first {
                        {
                            let mut st = state.write_ok();
                            st.passwords.insert(target.clone(), hash_password(&data));
                            st.tickets.remove(&target);
                            st.ticket_checks.remove(&target);
                            st.ticket_expiry.remove(&target);
                        }
                        send_message_line(&mut stream, "268442745", "Password updated.", &[])?;
                    } else {
                        send_message_line(&mut stream, "822220069", "Passwords don't match.", &[])?;
                    }
                    passwd_target = None;
                    send_release(&mut stream)?;
                }
            }

            "user-login" => {
                let status_only = msg.args().iter().any(|a| *a == b"-s".as_slice());
                if status_only {
                    let now = unix_now();
                    let expiry = {
                        let mut st = state.write_ok();
                        match st.ticket_expiry.get(&user).copied() {
                            Some(expiry) if st.tickets.contains_key(&user) && expiry > now => {
                                Some(expiry)
                            }
                            _ => {
                                st.tickets.remove(&user);
                                st.ticket_checks.remove(&user);
                                st.ticket_expiry.remove(&user);
                                None
                            }
                        }
                    };
                    if let Some(expiry) = expiry {
                        let remaining = (expiry - now).max(0);
                        let hours = (remaining / 3600).to_string();
                        let minutes = ((remaining % 3600) / 60).to_string();
                        send_message_line(
                            &mut stream,
                            "318774598",
                            "User %user% ticket expires in %hours% hours %minutes% minutes.",
                            &[("user", &user), ("hours", &hours), ("minutes", &minutes)],
                        )?;
                    } else {
                        send_message_line(
                            &mut stream,
                            "807672853",
                            "Password ('P4PASSWD') invalid or unset.",
                            &[],
                        )?;
                    }
                    send_release(&mut stream)?;
                } else {
                    send_prompt(&mut stream, &mut fseq, "268443529", "Enter password: ", "24", None, &user, "dm-Login")?;
                }
            }

            "dm-Login" => {
                if let Some(seconds) = login_backoff(&user, peer) {
                    admission.auth_failures.fetch_add(1, Ordering::Relaxed);
                    send_message_line(
                        &mut stream,
                        "819997170",
                        "Too many failed login attempts; try again in %seconds% seconds.",
                        &[("seconds", &seconds.to_string())],
                    )?;
                    send_release(&mut stream)?;
                    continue;
                }
                let data = msg.get_str("data").unwrap_or_default().to_string();
                let stored = { state.write_ok().passwords.get(&user).cloned() };
                match stored {
                    None => {
                        admission.auth_failures.fetch_add(1, Ordering::Relaxed);
                        record_login_failure(&user, peer);
                        send_message_line(&mut stream, "805379379", "Password must be set before access can be granted.", &[])?;
                        send_release(&mut stream)?;
                    }
                    Some(p) if verify_password(&p, &data) => {
                        clear_login_failures(&user, peer);
                        // Upgrade legacy plaintext/hash records on successful login.
                        let needs_upgrade = !p.starts_with("fc1$");
                        let server_addr = local
                            .map(|l| l.to_string())
                            .unwrap_or_else(|| "127.0.0.1:1666".to_string());
                        let ticket = random_hex(16);
                        let expires = unix_now() + TICKET_LIFETIME_SECS;
                        // Fresh challenge for the post-login proof of possession.
                        let challenge = random_hex(16);
                        {
                            let mut st = state.write_ok();
                            if needs_upgrade {
                                st.passwords.insert(user.clone(), hash_password(&data));
                            }
                            st.tickets.insert(user.clone(), ticket.clone());
                            st.ticket_expiry.insert(user.clone(), expires);
                            st.ticket_checks.remove(&user);
                        }
                        // An unauthenticated login frame is exempt from the
                        // generic request guard, so record it directly. A
                        // re-login on an authenticated connection is already
                        // covered by that guard; recording it again would write
                        // two lines for one request.
                        if audit_guard.is_none() {
                            audit_command(
                                &user,
                                &client,
                                "login",
                                &Message::new(),
                                peer,
                                AUDIT_STATE_CHANGED,
                            );
                        }
                        mutated = true;
                        mark_persist_dirty();
                        // No dispatch-time wake: the crypto frame's release
                        // commits the issued ticket, and a connection that
                        // ends earlier is saved at connection end.
                        let mut sp = Message::new();
                        sp.put("serverAddress", server_addr.as_str())
                            .put("data", ticket.as_str())
                            .put("user", user.as_str())
                            .put("data2", "login")
                            .put("func", "client-SetPassword");
                        send(&mut stream, &sp)?;
                        let mut ck = Message::new();
                        ck.put("serverAddress", server_addr.as_str())
                            .put("token", challenge.as_str())
                            .put("confirm", "crypto")
                            .put("user", user.as_str())
                            .put("func", "client-Crypto");
                        send(&mut stream, &ck)?;
                        fseq += 1;
                        let mut fl = Message::new();
                        fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                        send(&mut stream, &fl)?;
                        login_challenge = Some(challenge);
                        login_crypto_pending = true;
                        continue;
                    }
                    Some(_) => {
                        admission.auth_failures.fetch_add(1, Ordering::Relaxed);
                        record_login_failure(&user, peer);
                        send_message_line(&mut stream, "822220069", "Password invalid.", &[])?;
                        send_release(&mut stream)?;
                    }
                }
            }

            "crypto" => {
                // Challenge response on a security-enabled server, or the
                // post-login proof of possession for the ticket just issued.
                let token = msg.get_str("token").unwrap_or_default().to_string();
                let daddr = msg.get_str("daddr").unwrap_or_default().to_string();
                if login_crypto_pending {
                    login_crypto_pending = false;
                    let challenge = login_challenge.take().unwrap_or_default();
                    if token.is_empty()
                        || !validate_ticket_response(state, &user, &token, &challenge, &daddr)
                    {
                        admission.auth_failures.fetch_add(1, Ordering::Relaxed);
                        record_login_failure(&user, peer);
                        send_message_line(&mut stream, "822220069", "Password invalid.", &[])?;
                        send_release(&mut stream)?;
                    } else {
                        auth_ok = true;
                        auth_user = Some(user.clone());
                        send_message_line(&mut stream, "285220165", "User %user% logged in.", &[("user", &user)])?;
                        send_release(&mut stream)?;
                    }
                } else {
                    let challenge = conn_challenge.take().unwrap_or_default();
                    if validate_ticket_response(state, &user, &token, &challenge, &daddr) {
                        auth_ok = true;
                        auth_user = Some(user.clone());
                    } else {
                        admission.auth_failures.fetch_add(1, Ordering::Relaxed);
                        auth_failed = true;
                    }
                }
            }

            "user-logout" => {
                let server_addr = advertised_addr(&local);
                let mut sp = Message::new();
                sp.put("serverAddress", server_addr.as_str())
                    .put("data", "")
                    .put("user", user.as_str())
                    .put("data2", "logout")
                    .put("func", "client-SetPassword");
                send(&mut stream, &sp)?;
                {
                    let mut st = state.write_ok();
                    st.tickets.remove(&user);
                    st.ticket_checks.remove(&user);
                    st.ticket_expiry.remove(&user);
                }
                auth_ok = false;
                auth_user = None;
                send_message_line(&mut stream, "301997371", "User %user% logged out[ on host %target%].", &[("user", &user), ("target", "")])?;
                send_release(&mut stream)?;
            }

            "dm-OpenFile" => {
                // Client acknowledged the file open; nothing more to send.
                send_release(&mut stream)?;
            }

            "user-submit" => {
                prune_stale_uploads(root, Duration::from_secs(24 * 60 * 60));
                let args = msg.args();
                let desc = submit_description(&args);
                let requested_change = flag_value(&args, "-c").and_then(|v| v.parse::<u32>().ok());
                let reopen = args.iter().any(|a| *a == b"-r".as_slice());
                let file_args = submit_file_args(&args);
                let opened: Vec<OpenedFile> = {
                    let st = state.write_ok();
                    st.opened
                        .values()
                        .filter(|o| o.client.is_empty() || o.client == client)
                        .filter(|o| match requested_change {
                            Some(n) => o.change == n,
                            None => o.change == 0,
                        })
                        .filter(|o| {
                            file_args.is_empty()
                                || file_args.iter().any(|p| {
                                    depot_matches(p, &o.depot_file)
                                        || basename(p) == basename(&o.depot_file)
                                        || o.local_file == *p
                                })
                        })
                        .cloned()
                        .collect()
                };
                if opened.is_empty() {
                    send_message_line(
                        &mut stream,
                        "805379471",
                        "No files to submit.",
                        &[],
                    )?;
                    send_release(&mut stream)?;
                    continue;
                }
                if let Some(n) = requested_change {
                    let allowed = {
                        let st = state.write_ok();
                        match st.changes.get(&n) {
                            Some(c) => c.user == user || is_super_user(&st, &user),
                            None => true,
                        }
                    };
                    if !allowed {
                        send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                        send_release(&mut stream)?;
                        continue;
                    }
                }
                let denied = {
                    let st = state.write_ok();
                    opened.iter().find(|o| !has_write_access(&st, &user, &o.depot_file)).cloned()
                };
                if let Some(o) = denied {
                    let _ = o;
                    send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                    send_release(&mut stream)?;
                    continue 'session;
                }
                let unresolved = {
                    let st = state.write_ok();
                    unresolved_for_submit(&st, &client, &opened)
                };
                if !unresolved.is_empty() {
                    // The reference moves the opened files into a pending
                    // changelist before reporting the unresolved conflicts, so
                    // `p4 submit -c N` can retry after resolving.
                    let change_hint = match requested_change {
                        Some(n) => n,
                        None => {
                            let mut st = state.write_ok();
                            let n = st.next_change;
                            st.next_change += 1;
                            n
                        }
                    };
                    {
                        let submitted_files: Vec<String> =
                            opened.iter().map(|o| o.depot_file.clone()).collect();
                        let mut st = state.write_ok();
                        let locals: Vec<String> =
                            opened.iter().map(|o| o.local_file.clone()).collect();
                        for key in st
                            .opened
                            .iter()
                            .filter(|(_, of)| locals.contains(&of.local_file))
                            .map(|(key, _)| key.clone())
                            .collect::<Vec<_>>()
                        {
                            if let Some(of) = st.opened.get_mut(&key) {
                                of.change = change_hint;
                            }
                        }
                        if !st.changes.contains_key(&change_hint) {
                            st.changes.insert(
                                change_hint,
                                ChangeRecord {
                                    number: change_hint,
                                    user: user.clone(),
                                    client: client.clone(),
                                    time: unix_now(),
                                    description: desc.clone(),
                                    files: submitted_files,
                                    status: "pending".to_string(),
                                    shelved: Vec::new(),
                                    unsubmitted: false,
                                },
                            );
                        }
                    }
                    send_message_line(
                        &mut stream,
                        "285219968",
                        "Submitting change %change%.",
                        &[("change", &change_hint.to_string())],
                    )?;
                    for rec in unresolved {
                        let source = if rec.source_depot.is_empty() {
                            rec.depot.clone()
                        } else {
                            rec.source_depot.clone()
                        };
                        let line = format!(
                            "{} - must resolve {}#{}",
                            resolve_client_path(&rec),
                            source,
                            rec.source_rev.max(1)
                        );
                        // Informational line on stdout, matching the reference;
                        // the summaries below are errors.
                        send_message_line(&mut stream, "318773565", "%line%", &[("line", &line)])?;
                    }
                    send_message_line(
                        &mut stream,
                        "839061543",
                        "Merges still pending -- use 'resolve' to merge files.",
                        &[],
                    )?;
                    send_message_line(
                        &mut stream,
                        "839061543",
                        "Submit failed -- fix problems above then use 'p4 submit -c %change%'.",
                        &[("change", &change_hint.to_string())],
                    )?;
                    send_release(&mut stream)?;
                    continue 'session;
                }
                let change = match requested_change {
                    Some(n) => n,
                    None => {
                        let mut st = state.write_ok();
                        let c = st.next_change;
                        st.next_change += 1;
                        c
                    }
                };
                send_message_line(
                    &mut stream,
                    "285219968",
                    "Submitting change %change%.",
                    &[("change", &change.to_string())],
                )?;
                send_message_line(
                    &mut stream,
                    "285219965",
                    "Locking %unlockedCount% files ...",
                    &[("unlockedCount", &opened.len().to_string())],
                )?;
                let submitted_files: Vec<String> = opened.iter().map(|o| o.depot_file.clone()).collect();
                let trigger_result = run_triggers(state, change, &user, &client, &submitted_files, "change-submit")
                    .and_then(|_| run_triggers(state, change, &user, &client, &submitted_files, "change-content"));
                if let Err((trigger, result)) = trigger_result {
                    {
                        let mut st = state.write_ok();
                        let locals: Vec<String> = opened.iter().map(|o| o.local_file.clone()).collect();
                        let keys: Vec<String> = st
                            .opened
                            .iter()
                            .filter(|(_, of)| locals.contains(&of.local_file))
                            .map(|(key, _)| key.clone())
                            .collect();
                        for key in keys {
                            if let Some(of) = st.opened.get_mut(&key) {
                                of.change = change;
                            }
                        }
                        st.changes.insert(
                            change,
                            ChangeRecord {
                                number: change,
                                user: user.clone(),
                                client: client.clone(),
                                time: unix_now(),
                                description: desc.clone(),
                                files: submitted_files.clone(),
                                status: "pending".to_string(),
                                shelved: Vec::new(),
                                unsubmitted: false,
                            },
                        );
                    }
                    send_message_line(
                        &mut stream,
                        "839195694",
                        &format!(
                            "Submit validation failed -- fix problems then use '{} submit -c %change%'.",
                            program_label(&prog)
                        ),
                        &[("change", &change.to_string())],
                    )?;
                    send_message_line(
                        &mut stream,
                        "839195695",
                        "'%trigger%' validation failed: %result%",
                        &[("trigger", &trigger), ("result", &result)],
                    )?;
                    send_release(&mut stream)?;
                    continue 'session;
                }
                let mut files = Vec::new();
                let next_revs: HashMap<String, u32> = {
                    let st = state.write_ok();
                    opened
                        .iter()
                        .map(|of| {
                            let rev = st.files.get(&of.depot_file).map(|r| r.head_rev + 1).unwrap_or(1);
                            (of.depot_file.clone(), rev)
                        })
                        .collect()
                };
                for of in &opened {
                    let depot_rev = format!("#{}", next_revs.get(&of.depot_file).copied().unwrap_or(1));
                    send_message_line(
                        &mut stream,
                        "318773583",
                        "%action% %depotFile%%depotRev%",
                        &[("action", &of.action), ("depotFile", &of.depot_file), ("depotRev", &depot_rev)],
                    )?;
                    let token = new_token();
                    let depotrec = make_depot_rec(&of.depot_file);
                    let workrec = make_work_rec(&client, &user, &of.local_file, &of.depot_file);
                    let mut sf = Message::new();
                    sf.put("path", of.local_file.as_str())
                        .put("type", "000")
                        .put("perms", "ro")
                        .put("func2", token.as_str())
                        .put("handle", "submit")
                        .put("depotRec", depotrec)
                        .put("workRec", workrec)
                        .put("open", "dm-LbrOpen")
                        .put("write", "lbr-WriteFile")
                        .put("confirm", "dm-SubmitFile")
                        .put("decline", "lbr-ForsakeFile")
                        .put("resumeSupported", "1")
                        .put("func", "client-SendFile");
                    send(&mut stream, &sf)?;
                    files.push((of.depot_file.clone(), of.local_file.clone()));
                }
                fseq += 1;
                let mut fl = Message::new();
                fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                send(&mut stream, &fl)?;
                submit = Some(Submit {
                    change,
                    desc,
                    files,
                    current: None,
                    spools: HashMap::new(),
                    final_fseq: None,
                    submitted: 0,
                    committed: false,
                    reopen,
                });
            }

            "dm-LbrOpen" => {
                if let Some(s) = submit.as_mut() {
                    if let Some(path) = msg.get_str("path") {
                        s.current = s.files.iter().find(|(_, l)| l == path).map(|(d, _)| d.clone());
                        if let Some(depot) = s.current.clone() {
                            let (offset, resume) = match open_spool_for_upload(
                                &mut s.spools,
                                root,
                                &user,
                                &client,
                                &depot,
                                &msg,
                            ) {
                                Ok(value) => value,
                                Err(error)
                                    if error.kind() == std::io::ErrorKind::WouldBlock =>
                                {
                                    send_message_line(
                                        &mut stream,
                                        "819997151",
                                        "Upload already in progress for this file; retry after the other submit/shelve finishes.",
                                        &[],
                                    )?;
                                    send_release(&mut stream)?;
                                    continue 'session;
                                }
                                Err(error) => return Err(error),
                            };
                            if resume {
                                let mut reply = Message::new();
                                reply
                                    .put("path", path)
                                    .put("offset", offset.to_string());
                                if let Some(handle) = msg.get_str("handle") {
                                    reply.put("handle", handle);
                                }
                                reply.put("func", "dm-LbrOpen");
                                send(&mut stream, &reply)?;
                            }
                        }
                    }
                }
            }

            "dm-ShelveOpen" => {
                if let Some(s) = shelve.as_mut() {
                    if let Some(path) = msg.get_str("path") {
                        s.current = s.files.iter().find(|(_, l)| l == path).map(|(d, _)| d.clone());
                        if let Some(depot) = s.current.clone() {
                            let (offset, resume) = match open_spool_for_upload(
                                &mut s.spools,
                                root,
                                &user,
                                &client,
                                &depot,
                                &msg,
                            ) {
                                Ok(value) => value,
                                Err(error)
                                    if error.kind() == std::io::ErrorKind::WouldBlock =>
                                {
                                    send_message_line(
                                        &mut stream,
                                        "819997151",
                                        "Upload already in progress for this file; retry after the other submit/shelve finishes.",
                                        &[],
                                    )?;
                                    send_release(&mut stream)?;
                                    continue 'session;
                                }
                                Err(error) => return Err(error),
                            };
                            if resume {
                                let mut reply = Message::new();
                                reply
                                    .put("path", path)
                                    .put("offset", offset.to_string());
                                if let Some(handle) = msg.get_str("handle") {
                                    reply.put("handle", handle);
                                }
                                reply.put("func", "dm-ShelveOpen");
                                send(&mut stream, &reply)?;
                            }
                        }
                    }
                }
            }

            "lbr-WriteFile" => {
                let handle = msg.get_str("handle").unwrap_or_default();
                let append_result = if handle == "shelve" {
                    match shelve.as_mut() {
                        Some(s) => match (s.current.clone(), msg.get(b"data")) {
                            (Some(depot), Some(data)) => {
                                spool_entry(&mut s.spools, root, &depot)
                                    .and_then(|spool| spool.append(data))
                            }
                            _ => Ok(()),
                        },
                        None => Ok(()),
                    }
                } else {
                    match submit.as_mut() {
                        Some(s) => match (s.current.clone(), msg.get(b"data")) {
                            (Some(depot), Some(data)) => {
                                spool_entry(&mut s.spools, root, &depot)
                                    .and_then(|spool| spool.append(data))
                            }
                            _ => Ok(()),
                        },
                        None => Ok(()),
                    }
                };
                if let Err(error) = append_result {
                    if error.kind() == std::io::ErrorKind::StorageFull {
                        let shelving = handle == "shelve";
                        let action = if shelving { "Shelve" } else { "Submit" };
                        send_message_line(
                            &mut stream,
                            "819997152",
                            &format!(
                                "{action} failed: the server upload spool budget is exhausted; retry later or raise FORCECRAFT_MAX_SPOOL_BYTES."
                            ),
                            &[],
                        )?;
                        send_release(&mut stream)?;
                        if shelving {
                            if let Some(mut s) = shelve.take() {
                                abort_spools(&mut s.spools);
                            }
                        } else if let Some(mut s) = submit.take() {
                            abort_spools(&mut s.spools);
                        }
                        continue 'session;
                    }
                    if error.kind() != std::io::ErrorKind::FileTooLarge {
                        return Err(error);
                    }
                    let shelving = handle == "shelve";
                    let (path, limit) = if shelving {
                        shelve
                            .as_ref()
                            .and_then(|s| {
                                let depot = s.current.as_ref()?;
                                let spool = s.spools.get(depot)?;
                                let local = s
                                    .files
                                    .iter()
                                    .find(|(d, _)| d == depot)
                                    .map(|(_, l)| l.clone())
                                    .unwrap_or_else(|| depot.clone());
                                Some((local, spool.limit))
                            })
                            .unwrap_or_default()
                    } else {
                        submit
                            .as_ref()
                            .and_then(|s| {
                                let depot = s.current.as_ref()?;
                                let spool = s.spools.get(depot)?;
                                let local = s
                                    .files
                                    .iter()
                                    .find(|(d, _)| d == depot)
                                    .map(|(_, l)| l.clone())
                                    .unwrap_or_else(|| depot.clone());
                                Some((local, spool.limit))
                            })
                            .unwrap_or_default()
                    };
                    let limit_text = limit.to_string();
                    let action = if shelving { "Shelve" } else { "Submit" };
                    send_message_line(
                        &mut stream,
                        "819997122",
                        &format!(
                            "{action} failed: %path% is larger than the maximum file size of %limit% bytes."
                        ),
                        &[("path", path.as_str()), ("limit", limit_text.as_str())],
                    )?;
                    send_release(&mut stream)?;
                    if shelving {
                        if let Some(mut s) = shelve.take() {
                            abort_spools(&mut s.spools);
                        }
                    } else if let Some(mut s) = submit.take() {
                        abort_spools(&mut s.spools);
                    }
                    continue 'session;
                }
            }

            "dm-SubmitFile" if msg.get_str("handle").as_deref() == Some("shelve") => {
                let done = shelve
                    .as_mut()
                    .map(|s| {
                        s.submitted += 1;
                        s.submitted >= s.files.len()
                    })
                    .unwrap_or(false);
                if done {
                    if let Some(mut s) = shelve.take() {
                        let mut spools = std::mem::take(&mut s.spools);
                        // Shelves are not part of the submitted-byte total, but
                        // each shelved body still has to satisfy the per-file
                        // size limit.
                        let mut violation = None;
                        for (depot, _) in &s.files {
                            let size = spools.get(depot).map(|spool| spool.size).unwrap_or(0);
                            match metadata::effective_limits(root, &user, &depot_root(depot)) {
                                Ok(limits) => {
                                    if limits.max_file_size > 0 && size > limits.max_file_size {
                                        violation = Some(format!(
                                            "Shelve failed: {} is {} bytes; the maximum file size is {} bytes.",
                                            depot, size, limits.max_file_size
                                        ));
                                        break;
                                    }
                                }
                                Err(_) => {
                                    violation = Some(
                                        "Shelve failed: quota settings could not be read."
                                            .to_string(),
                                    );
                                    break;
                                }
                            }
                        }
                        if let Some(message) = violation {
                            // A rejected shelve must not leave resumable parts.
                            abort_spools(&mut spools);
                            send_message_line(
                                &mut stream,
                                "819997121",
                                "%message%",
                                &[("message", &message)],
                            )?;
                            send_release(&mut stream)?;
                            continue 'session;
                        }
                        let mut shelved = Vec::new();
                        {
                            let st = state.read_ok();
                            for (depot, local) in &s.files {
                                let action = st
                                    .opened
                                    .get(local)
                                    .map(|o| o.action.clone())
                                    .unwrap_or_else(|| "edit".to_string());
                                let snapshot = match spools.remove(depot) {
                                    Some(spool) => spool.commit(root)?,
                                    None => ContentSnapshot::empty(),
                                };
                                shelved.push(ShelvedFile {
                                    depot_file: depot.clone(),
                                    action,
                                    content: snapshot.content,
                                    content_id: snapshot.content_id,
                                    content_size: snapshot.content_size,
                                    content_digest: snapshot.content_digest,
                                });
                            }
                        }
                        {
                            let mut st = state.write_ok();
                            if let Some(rec) = st.changes.get_mut(&s.change) {
                                rec.shelved = shelved;
                                rec.status = "shelved".to_string();
                                rec.files = s.files.iter().map(|(d, _)| d.clone()).collect();
                            }
                        }
                        // Shelved content is durable before the client is told
                        // the shelf succeeded.
                        if let Err(error) = save_state_to(root, "state.json", state) {
                            let _ = send_message_line(
                                &mut stream,
                                "819997150",
                                "Shelve failed: the server could not persist the shelf: %error%",
                                &[("error", &error.to_string())],
                            );
                            let _ = send_release(&mut stream);
                            let _ = stream.flush();
                            eprintln!(
                                "forcecraft: shelve persistence failed: {error}; exiting"
                            );
                            std::process::exit(1);
                        }
                        clear_persist_dirty();
                        send_message_line(
                            &mut stream,
                            "285220252",
                            "%change% files shelved.",
                            &[("change", &format!("Change {}", s.change))],
                        )?;
                    }
                    fseq += 1;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                    send_release(&mut stream)?;
                }
            }

            "dm-SubmitFile" => {
                let mut commit = None;
                if let Some(s) = submit.as_mut() {
                    s.submitted += 1;
                    let all_done = s.submitted >= s.files.len();
                    if all_done {
                        let checksum = s
                            .current
                            .as_ref()
                            .and_then(|d| s.spools.get(d))
                            .filter(|spool| spool.size > 0)
                            .map(|spool| spool.digest_hex())
                            .unwrap_or_default();
                        commit = Some((s.change, checksum));
                    }
                }
                // Acknowledge only once, after every file has been received.
                if let Some((change, checksum)) = commit {
                    let violation = submit.as_ref().and_then(|s| {
                        let st = state.read_ok();
                        quota_for_submit(root, &st, &user, &s.files, &s.spools)
                    });
                    if let Some(message) = violation {
                        send_message_line(
                            &mut stream,
                            "819997120",
                            "%message%",
                            &[("message", &message)],
                        )?;
                        send_release(&mut stream)?;
                        // A rejected submit must not leave resumable parts, and
                        // a later frame cannot commit.
                        if let Some(mut s) = submit.take() {
                            abort_spools(&mut s.spools);
                        }
                        continue 'session;
                    }
                    let token = new_token();
                    let mut ack = Message::new();
                    ack.put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("user", user.as_str())
                        .put("func2", token.as_str())
                        .put("checkSum", checksum.as_str())
                        .put("handle", "submit")
                        .put("changeNo", change.to_string())
                        .put("lbrChange", "unset")
                        .put("confirm", "dm-CommitSubmit")
                        .put("decline", "dm-AbortCommand")
                        .put("doFiles", "")
                        .put("func", "client-Ack");
                    send(&mut stream, &ack)?;
                    fseq += 1;
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                }
            }

            "dm-CommitSubmit" => {
                if let Some(s) = submit.as_mut().filter(|s| !s.committed) {
                    s.committed = true;
                    let now = unix_now();
                    let change = s.change;
                    let desc = s.desc.clone();
                    let files = s.files.clone();
                    let mut spools = std::mem::take(&mut s.spools);
                    let reopen = s.reopen;
                    // Publish spooled blobs before taking the state write lock:
                    // final fsync/rename of a multi-GiB body must not block
                    // unrelated readers or writers.
                    let mut committed_spools: HashMap<String, ContentSnapshot> =
                        HashMap::with_capacity(spools.len());
                    for (depot, spool) in spools.drain() {
                        committed_spools.insert(depot, spool.commit(root)?);
                    }
                    {
                        let mut st = state.write_ok();
                        // Re-check under the write lock immediately before
                        // mutating: a concurrent submit may have consumed quota
                        // between the final ACK and this commit. The spools are
                        // already published; an orphaned blob is acceptable
                        // (garbage collection reclaims it).
                        let mut expected_sizes: HashMap<String, u64> = committed_spools
                            .iter()
                            .map(|(depot, snapshot)| (depot.clone(), snapshot.content_size))
                            .collect();
                        for (depot, _) in &files {
                            if st.undo_delete.contains(depot) {
                                expected_sizes.insert(depot.clone(), 0);
                            } else if let Some(data) = st.undo_content.get(depot) {
                                expected_sizes.insert(depot.clone(), data.len() as u64);
                            } else if let Some(blob) = st.undo_blobs.get(depot) {
                                expected_sizes.insert(depot.clone(), blob.content_size);
                            }
                        }
                        let sizes = submitted_sizes_from(&st, &files, &expected_sizes);
                        if let Some(message) = quota_for_sizes(root, &st, &user, &sizes) {
                            drop(st);
                            send_message_line(
                                &mut stream,
                                "819997120",
                                "%message%",
                                &[("message", &message)],
                            )?;
                            send_release(&mut stream)?;
                            continue 'session;
                        }
                        for (depot, local) in &files {
                            let opened = st.opened.get(local).cloned();
                            let mut action = opened
                                .as_ref()
                                .map(|o| o.action.clone())
                                .unwrap_or_else(|| "add".to_string());
                            let undo_delete = st.undo_delete.contains(depot);
                            let mut restored_memory = None;
                            let mut restored_blob = None;
                            if undo_delete {
                                action = "delete".to_string();
                                st.undo_delete.retain(|d| d != depot);
                            } else if let Some(restored) = st.undo_content.remove(depot) {
                                note_state_mutation();
                                restored_memory = Some(restored);
                                action = "edit".to_string();
                            } else if let Some(restored) = st.undo_blobs.remove(depot) {
                                restored_blob = Some(restored);
                                action = "edit".to_string();
                            }
                            let snapshot = if undo_delete {
                                ContentSnapshot::empty()
                            } else if let Some(data) = restored_memory {
                                ContentSnapshot::from_memory(root, data)?
                            } else if let Some(blob) = restored_blob {
                                ContentSnapshot::from_blob(root, blob)
                            } else if let Some(snapshot) = committed_spools.remove(depot) {
                                snapshot
                            } else {
                                ContentSnapshot::empty()
                            };
                            let ftype = opened
                                .as_ref()
                                .map(|o| o.file_type.clone())
                                .unwrap_or_default();
                            // Appending a revision must never write back an empty
                            // lazy history and delete the previous rows.
                            metadata::hydrate_histories(
                                &mut st,
                                root,
                                std::slice::from_ref(depot),
                            );
                            if let Some(rec) = st.files.get_mut(depot) {
                                // A later edit/delete: append a new revision.
                                let rev = rec.head_rev + 1;
                                rec.head_rev = rev;
                                rec.head_action = action.clone();
                                rec.head_time = now;
                                rec.head_change = change;
                                rec.head_mod_time = now;
                                if !ftype.is_empty() {
                                    rec.head_type = ftype.clone();
                                }
                                rec.content = snapshot.content.clone();
                                rec.content_id = snapshot.content_id.clone();
                                rec.content_size = snapshot.content_size;
                                rec.content_digest = snapshot.content_digest.clone();
                                rec.revisions.push(Revision {
                                    rev,
                                    action,
                                    change,
                                    time: now,
                                    content: snapshot.content.clone(),
                                    content_id: snapshot.content_id.clone(),
                                    content_size: snapshot.content_size,
                                    content_digest: snapshot.content_digest.clone(),
                                });
                            } else {
                                // A new file: revision 1.
                                st.files.insert(
                                    depot.clone(),
                                    FileRecord {
                                        head_rev: 1,
                                        head_action: action.clone(),
                                        head_type: if ftype.is_empty() { "text".to_string() } else { ftype.clone() },
                                        head_time: now,
                                        head_change: change,
                                        head_mod_time: now,
                                        client_file: local.clone(),
                                        content: snapshot.content.clone(),
                                        content_id: snapshot.content_id.clone(),
                                        content_size: snapshot.content_size,
                                        content_digest: snapshot.content_digest.clone(),
                                        revisions: vec![Revision {
                                            rev: 1,
                                            action,
                                            change,
                                            time: now,
                                            content: snapshot.content.clone(),
                                            content_id: snapshot.content_id.clone(),
                                            content_size: snapshot.content_size,
                                            content_digest: snapshot.content_digest.clone(),
                                        }],
                                        history_lazy: false,
                                    },
                                );
                            }
                            st.opened.remove(local);
                            st.resolves.remove(&resolve_key(&client, depot));
                            let head_rev = st.files.get(depot).map(|r| r.head_rev).unwrap_or(1);
                            let hk = have_key(&client, depot);
                            st.have.insert(hk.clone(), local.clone());
                            st.have_rev.insert(hk, head_rev);
                            if reopen {
                                let ftype = st
                                    .files
                                    .get(depot)
                                    .map(|r| r.head_type.clone())
                                    .unwrap_or_else(|| "text".to_string());
                                st.opened.insert(
                                    local.clone(),
                                    OpenedFile {
                                        depot_file: depot.clone(),
                                        action: "edit".to_string(),
                                        local_file: local.clone(),
                                        change: 0,
                                        locked: false,
                                        client: client.clone(),
                                        file_type: ftype,
                                    },
                                );
                            }
                            write_archive_snapshot(root, depot, &snapshot)?;
                        }
                        // Any spools not consumed by a file (defensive) are
                        // aborted here so no temporary parts remain.
                        abort_spools(&mut spools);
                        let desc = if desc.is_empty() {
                            st.changes.get(&change).map(|c| c.description.clone()).unwrap_or_default()
                        } else {
                            desc
                        };
                        st.changes.insert(
                            change,
                            ChangeRecord {
                                number: change,
                                user: user.clone(),
                                client: client.clone(),
                                time: now,
                                description: desc,
                                files: files.iter().map(|(d, _)| d.clone()).collect(),
                                status: "submitted".to_string(),
                                shelved: Vec::new(),
                                unsubmitted: false,
                            },
                        );
                        let mut closed_jobs = Vec::new();
                        for (job, list) in st.fixes.iter_mut() {
                            for f in list.iter_mut() {
                                if f.change == change {
                                    f.status = "closed".to_string();
                                    closed_jobs.push(job.clone());
                                }
                            }
                        }
                        for job in closed_jobs {
                            if let Some(j) = st.jobs.get_mut(&job) {
                                j.status = "closed".to_string();
                            }
                        }
                        st.counters.insert("change".to_string(), change.to_string());
                        st.counters.insert("maxCommitChange".to_string(), change.to_string());
                    }
                    // A submit is acknowledged only after the committed state
                    // is durable; a crash must not lose a change the client was
                    // told succeeded. If persistence fails, report it instead
                    // of claiming success.
                    if let Err(error) = save_state_to(root, "state.json", state) {
                        let _ = send_message_line(
                            &mut stream,
                            "819997150",
                            "Submit failed: the server could not persist the change: %error%",
                            &[("error", &error.to_string())],
                        );
                        let _ = send_release(&mut stream);
                        let _ = stream.flush();
                        // The in-memory commit cannot be rolled back cheaply.
                        // Fail stop so a later save cannot quietly turn a
                        // client-visible failure into a committed change.
                        eprintln!(
                            "forcecraft: submit persistence failed: {error}; exiting"
                        );
                        std::process::exit(1);
                    }
                    clear_persist_dirty();
                    let committed: Vec<String> = files.iter().map(|(d, _)| d.clone()).collect();
                    let _ = run_triggers(state, change, &user, &client, &committed, "change-commit");
                    let change_str = format!("Change {}", change);
                    send_message_line(&mut stream, "285219966", "%change% submitted.", &[("change", &change_str)])?;
                    fseq += 1;
                    s.final_fseq = Some(fseq);
                    let mut fl = Message::new();
                    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
                    send(&mut stream, &fl)?;
                }
            }

            "dm-AbortCommand" => {
                if let Some(mut s) = submit.take() {
                    abort_spools(&mut s.spools);
                }
                if let Some(mut s) = shelve.take() {
                    abort_spools(&mut s.spools);
                }
                send_release(&mut stream)?;
            }

            "dm-ForsakeFile" | "lbr-ForsakeFile" => {
                let shelving = msg.get_str("handle").as_deref() == Some("shelve")
                    || (submit.is_none() && shelve.is_some());
                if shelving {
                    if let Some(s) = shelve.as_mut() {
                        if let Some(depot) = s.current.clone() {
                            if let Some(spool) = s.spools.remove(&depot) {
                                spool.abort();
                            }
                        }
                    }
                } else if let Some(s) = submit.as_mut() {
                    if let Some(depot) = s.current.clone() {
                        if let Some(spool) = s.spools.remove(&depot) {
                            spool.abort();
                        }
                    }
                }
            }

            "dm-TookFile" => {
                if sync_pending > 0 {
                    sync_pending -= 1;
                }
                if revert_pending > 0 {
                    revert_pending -= 1;
                }
                if sync_pending == 0 && revert_pending == 0 {
                    send_release(&mut stream)?;
                }
            }

            "dm-ReleaseFile" => {
                if revert_pending > 0 {
                    revert_pending -= 1;
                }
                if revert_pending == 0 {
                    send_release(&mut stream)?;
                }
            }

            "user-clients" | "user-workspaces" => {
                let args = msg.args();
                if wants_unloaded_list(&args) {
                    let archived = state.read_ok().archived_clients.clone_inner();
                    send_archived_clients(&mut stream, &archived)?;
                    send_release(&mut stream)?;
                    continue;
                }
                let user_filter = flag_value(&args, "-u");
                let with_host = args.iter().any(|a| *a == b"-h".as_slice());
                let max = flag_value(&args, "-m").and_then(|v| v.parse::<usize>().ok()).unwrap_or(usize::MAX);
                let (_, date) = utc_now();
                let show_all = {
                    let st = state.read_ok();
                    is_super_user(&st, &user)
                };
                let clients = { state.read_ok().clients.clone() };
                let mut names: Vec<String> = clients.keys().cloned().collect();
                names.sort();
                let mut shown = 0;
                for name in names {
                    let spec = &clients[&name];
                    let owner = spec_field(spec, "Owner").unwrap_or_default();
                    if !show_all && owner != user {
                        continue;
                    }
                    if let Some(uf) = &user_filter {
                        if &owner != uf {
                            continue;
                        }
                    }
                    if shown >= max {
                        break;
                    }
                    let root = spec_field(spec, "Root").unwrap_or_default();
                    let desc = spec_field(spec, "Description").unwrap_or_default();
                    let client_host = spec_field(spec, "Host").unwrap_or_default();
                    let format = if with_host {
                        "%domainType% %domainName% %updateDate% %'root'% %domainMount% '%description%' host=%clientHost%"
                    } else {
                        "%domainType% %domainName% %updateDate% %'root'% %domainMount% '%description%'"
                    };
                    send_message_line(
                        &mut stream,
                        "352327909",
                        format,
                        &[
                            ("domainType", "Client"),
                            ("domainName", &name),
                            ("updateDate", &date),
                            ("root", "root"),
                            ("domainMount", &root),
                            ("description", &desc),
                            ("clientHost", &client_host),
                        ],
                    )?;
                    shown += 1;
                }
                send_release(&mut stream)?;
            }

            "user-unloaded" => {
                let args = msg.args();
                let kind = if args.iter().any(|a| *a == b"-c".as_slice()) {
                    Some(UnloadKind::Client)
                } else if args.iter().any(|a| *a == b"-l".as_slice()) {
                    Some(UnloadKind::Label)
                } else if args.iter().any(|a| *a == b"-s".as_slice()) {
                    Some(UnloadKind::Stream)
                } else {
                    None
                };
                let (clients, labels, streams) = {
                    let st = state.read_ok();
                    (
                        st.archived_clients.clone_inner(),
                        st.archived_labels.clone_inner(),
                        st.archived_streams.clone_inner(),
                    )
                };
                send_unloaded_entries(&mut stream, kind, &clients, &labels, &streams)?;
                send_release(&mut stream)?;
            }

            "user-unload" | "user-reload" => {
                let reload = msg.func() == Some("user-reload");
                let (kind, name) = match unload_target(&msg) {
                    Ok(target) => target,
                    Err(message) => {
                        send_message_line(&mut stream, "805379416", &message, &[])?;
                        send_release(&mut stream)?;
                        continue;
                    }
                };
                let result = {
                    let mut st = state.write_ok();
                    if reload {
                        reload_object(&mut st, kind, &name, &user)
                    } else {
                        unload_object(&mut st, kind, &name, &user)
                    }
                };
                match result {
                    Ok(()) => {
                        let action = if reload {
                            "reloaded"
                        } else {
                            "unloaded"
                        };
                        send_message_line(
                            &mut stream,
                            "301996258",
                            &format!(
                                "%domainType% %domainName% {}.",
                                action
                            ),
                            &[
                                ("domainType", kind.label()),
                                ("domainName", &name),
                            ],
                        )?;
                    }
                    Err(message) if message.contains("permission") => {
                        deny_permission(&mut stream)?;
                    }
                    Err(message) => {
                        send_message_line(&mut stream, "822220069", &message, &[])?;
                    }
                }
                send_release(&mut stream)?;
            }

            "user-client" | "user-workspace" => {
                let args = msg.args();
                if args.iter().any(|a| *a == b"-i".as_slice()) {
                    // Request the spec data; the client replies via dm-UpdateClientSpec.
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("user", user.as_str())
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateClientSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0")
                        .put("fseq", fseq.to_string())
                        .put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else if args.iter().any(|a| *a == b"-d".as_slice()) {
                    let name = last_nonflag_arg(&msg).unwrap_or_else(|| client.clone());
                    let can_delete = {
                        let st = state.read_ok();
                        is_super_user(&st, &user)
                            || st
                                .clients
                                .get(&name)
                                .and_then(|spec| spec_field(spec, "Owner"))
                                .map(|owner| owner == user)
                                .unwrap_or(false)
                    };
                    if !can_delete {
                        send_message_line(&mut stream, "805705769", "You don't have permission for this operation.", &[])?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    let force = args.iter().any(|a| *a == b"-f".as_slice());
                    let has_open = {
                        let st = state.write_ok();
                        client_has_open_files(&st, &name)
                    };
                    if has_open && !force {
                        send_message_line(
                            &mut stream,
                            "805379477",
                            "Client '%client%' has files open; revert them or use 'client -d -f'.",
                            &[("client", &name)],
                        )?;
                        send_release(&mut stream)?;
                        continue 'session;
                    }
                    let existed = {
                        let mut st = state.write_ok();
                        let existed = st.clients.remove(&name).is_some();
                        if existed {
                            purge_client_workspace_state(&mut st, &name);
                        }
                        existed
                    };
                    let fmt = if existed {
                        "%domainType% %domainName% deleted."
                    } else {
                        "%domainType% '%domainName%' doesn't exist."
                    };
                    send_message_line(
                        &mut stream,
                        "301996260",
                        fmt,
                        &[("domainType", "Client"), ("domainName", &name)],
                    )?;
                    send_release(&mut stream)?;
                } else {
                    // `-o <name>` (or plain `client`): emit that workspace's
                    // spec. Reading another workspace must not return the
                    // connection's current client.
                    let name = last_nonflag_arg(&msg).unwrap_or_else(|| client.clone());
                    let existing = {
                        let store = state.read_ok();
                        store.clients.get(&name).cloned()
                    };
                    send_client_spec(&mut stream, &host, &user, &name, &cwd, existing.as_deref())?;
                }
            }

            "dm-UpdateChangeSpec" => {
                if let Some(data) = msg.get(b"data") {
                    let spec = String::from_utf8_lossy(data).into_owned();
                    let change_field = spec_field(&spec, "Change").unwrap_or_default();
                    let desc = spec_field(&spec, "Description").unwrap_or_default();
                    let mut st = state.write_ok();
                    let num = if change_field == "new" || change_field.is_empty() {
                        let n = st.next_change;
                        st.next_change += 1;
                        // Creating a changelist is side-effect free: default
                        // opens stay in the default changelist until an
                        // explicit `reopen -c N`.
                        st.changes.insert(
                            n,
                            ChangeRecord {
                                number: n,
                                user: user.clone(),
                                client: client.clone(),
                                time: unix_now(),
                                description: desc.clone(),
                                files: Vec::new(),
                                status: "pending".to_string(),
                                shelved: Vec::new(),
                                unsubmitted: false,
                            },
                        );
                        n
                    } else {
                        let n = change_field.parse::<u32>().unwrap_or(0);
                        let allowed = st
                            .changes
                            .get(&n)
                            .map(|rec| rec.user == user)
                            .unwrap_or(true)
                            || is_super_user(&st, &user);
                        if !allowed {
                            drop(st);
                            deny_permission(&mut stream)?;
                            send_release(&mut stream)?;
                            continue;
                        }
                        if let Some(rec) = st.changes.get_mut(&n) {
                            rec.description = desc.clone();
                        }
                        n
                    };
                    let count = st.opened.values().filter(|o| o.change == num).count();
                    drop(st);
                    let work = if count > 0 { count.to_string() } else { String::new() };
                    send_message_line(
                        &mut stream,
                        "318773448",
                        "%change% created[ with %workCount% open file(s)][ fixing %jobCount% job(s)].",
                        &[
                            ("change", &format!("Change {}", num)),
                            ("workCount", &work),
                            ("jobCount", ""),
                        ],
                    )?;
                }
                send_release(&mut stream)?;
            }

            "dm-UpdateClientSpec" => {
                if let Some(data) = msg.get(b"data") {
                    let mut spec = String::from_utf8_lossy(data).into_owned();
                    let allowed = {
                        let st = state.write_ok();
                        match st.clients.get(&client) {
                            Some(existing) => {
                                spec_field(existing, "Owner")
                                    .map(|owner| owner == user)
                                    .unwrap_or(false)
                                    || is_super_user(&st, &user)
                            }
                            None => true,
                        }
                    };
                    if !allowed {
                        deny_permission(&mut stream)?;
                        send_release(&mut stream)?;
                        continue;
                    }
                    // Only a super user may hand a workspace to another owner.
                    let super_user = {
                        let st = state.write_ok();
                        is_super_user(&st, &user)
                    };
                    if !super_user {
                        spec = set_spec_field(&spec, "Owner", &user);
                    }
                    // p4d stamps these fields and supplies the noaltsync
                    // default when a submitted client spec omits them.
                    let now = fmt_date_time(unix_now());
                    spec = insert_spec_field_after(&spec, "Client", "Update", &now);
                    spec = insert_spec_field_after(&spec, "Update", "Access", &now);
                    let options = spec_field(&spec, "Options").unwrap_or_default();
                    if !options
                        .split_whitespace()
                        .any(|option| option == "altsync" || option == "noaltsync")
                    {
                        let options = if options.is_empty() {
                            "noallwrite noclobber nocompress unlocked nomodtime normdir noaltsync"
                                .to_string()
                        } else {
                            format!("{} noaltsync", options)
                        };
                        spec = set_spec_field(&spec, "Options", &options);
                    }
                    state.write_ok().clients.insert(client.clone(), spec);
                }
                send_message_line(
                    &mut stream,
                    "301996258",
                    "%domainType% %domainName% saved.",
                    &[("domainType", "Client"), ("domainName", &client)],
                )?;
                send_release(&mut stream)?;
            }

            // Flush acknowledgements: only the final one (after "submitted") triggers release.
            "flush2" => {
                let got = msg.get_str("fseq").and_then(|v| v.parse::<u32>().ok());
                if revert_waiting {
                    revert_waiting = false;
                    if revert_restored == 0 && revert_pending > 0 {
                        // The client did not release its files; don't stall.
                        revert_pending = 0;
                        revert_targets.clear();
                        send_release(&mut stream)?;
                        continue;
                    }
                }
                let should_release = submit
                    .as_ref()
                    .and_then(|s| s.final_fseq)
                    .map(|ff| got == Some(ff))
                    .unwrap_or(false);
                if should_release {
                    send_release(&mut stream)?;
                    if let Some(mut s) = submit.take() {
                        abort_spools(&mut s.spools);
                    }
                }
            }

            // Client reports transfer stats at the end; nothing to send back.
            "client-Stats" => {}

            // Client is done with this connection.
            "release2" => break,

            other => {
                send_message_line(
                    &mut stream,
                    "822220069",
                    "Command '%command%' is not implemented by this server.",
                    &[("command", other)],
                )?;
                send_release(&mut stream)?;
            }
        }
    }

    stream.finish();
    // Read-only commands must not rewrite the whole state snapshot. Unknown
    // commands are treated as mutating so persistence is never silently
    // skipped for a command this classifier does not know yet.
    if mutated {
        save_state(root, state);
    }

    Ok(())
}

fn message_is_read_only(msg: &Message) -> bool {
    let func = msg.func().unwrap_or("");
    // Submit ACKs carry no state; a shelve ACK stores the shelf.
    if func == "dm-SubmitFile" {
        return msg.get_str("handle").as_deref() != Some("shelve");
    }
    let args: Vec<String> = msg
        .args()
        .iter()
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect();
    command_is_read_only(func, &args)
}

fn command_is_read_only(func: &str, args: &[String]) -> bool {
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    match func {
        "" | "protocol" | "crypto" | "client-Crypto" | "client-Stats" | "release2"
        | "flush1" | "flush2" => true,
        // Transfer framing only advances spools; it does not mutate State.
        "lbr-WriteFile" | "dm-LbrOpen" | "dm-ShelveOpen" | "dm-AbortCommand"
        | "dm-ForsakeFile" | "lbr-ForsakeFile" | "dm-ReleaseFile" | "dm-OpenFile"
        | "dm-TookFile" => true,
        "user-info" | "user-discover" | "user-files" | "user-fstat" | "user-filelog" | "user-print"
        | "user-annotate" | "user-grep" | "user-opened" | "user-have" | "user-where"
        | "user-dirs" | "user-sizes" | "user-cstat" | "user-changes"
        | "user-changelists" | "user-describe" | "user-diff" | "user-diff2"
        | "user-clients" | "user-depots" | "user-labels" | "user-branches"
        | "user-streams" | "user-jobs" | "user-fixes" | "user-users" | "user-groups"
        | "user-servers" | "user-repos" | "user-protects" | "user-counters"
        | "user-spec" | "user-list" | "user-review" | "user-reviews"
        | "user-logger" | "user-graph" | "user-unloaded" | "user-streamspec"
        | "fc-dumpstate" | "fc-fetchblob" => true,
        // Spec commands are read-only without write/delete flags.
        "user-client" | "user-user" | "user-group" | "user-label" | "user-branch"
        | "user-stream" | "user-depot" | "user-server" | "user-repo" | "user-job"
        | "user-change" | "user-typemap" | "user-protect" | "user-triggers" => {
            !has("-i") && !has("-d") && !has("-u") && !has("-f")
        }
        "user-resolve" | "user-resolved" => {
            has("-n") || !(has("-ay") || has("-at") || has("-am") || has("-as") || has("-af"))
        }
        "user-config" | "user-configure" => args.first().map(String::as_str) == Some("show"),
        "user-monitor" => args.first().map(String::as_str) == Some("show"),
        "user-key" => {
            let positional = args.iter().filter(|arg| !arg.starts_with('-')).count();
            positional < 2 && !has("-d")
        }
        "user-property" => has("-l"),
        _ => false,
    }
}

fn send(stream: &mut impl Write, msg: &Message) -> std::io::Result<()> {
    let size = msg
        .fields
        .iter()
        .map(|(key, value)| key.len() + value.len() + 12)
        .sum::<usize>();
    if size > forcecraft::protocol::MAX_FRAME_SIZE {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "outbound frame exceeds MAX_FRAME_SIZE",
        ));
    }
    stream.write_all(&encode(msg))
}

/// Send the `release` frame after making dirty state durable.
///
/// Every call site must run after the handler's state guard has been dropped
/// (the codebase keeps mutation guards in inner blocks for exactly this
/// reason). This function never takes the state lock itself: it submits a
/// commit ticket and waits a bounded time, so even a leaked guard degrades to
/// the writer's deferred flush instead of deadlocking the connection.
fn send_release(stream: &mut impl Write) -> std::io::Result<()> {
    if persist_before_release() == PersistResult::Failed {
        send_message_line(
            stream,
            "819997153",
            "The command could not be persisted; reconnect and retry.",
            &[],
        )?;
    }
    let mut m = Message::new();
    m.put("func", "release");
    send(stream, &m)
}

/// Ask the client to enumerate untracked files under the workspace.
fn send_reconcile_adds(
    stream: &mut impl Write,
    fseq: &mut u32,
    cwd: &str,
    _client: &str,
) -> std::io::Result<()> {
    let token = new_token();
    let mut m = Message::new();
    let map = format!("{}/...", cwd);
    m.put("func2", token.as_str())
        .put("traverse", "1")
        .put("nodm", "")
        .put("dir", cwd)
        .put("sendDigest", "")
        .put("sendFileSize", "")
        .put("sendType", "")
        .put("handle", "reconcile")
        .put("confirm", "server-ReconcileAdds")
        .put("mapTable0", map.as_str())
        .put("func", "client-ReconcileAdd");
    send(stream, &m)?;
    *fseq += 1;
    let mut fl = Message::new();
    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
    send(stream, &fl)
}

/// Emit one `client-Message` record (a single server→client info line).
fn send_message_line(
    stream: &mut impl Write,
    code: &str,
    fmt: &str,
    subs: &[(&str, &str)],
) -> std::io::Result<()> {
    let mut m = Message::new();
    m.put("code0", code).put("fmt0", fmt);
    for (k, v) in subs {
        m.put(*k, *v);
    }
    m.put("func", "client-Message");
    send(stream, &m)
}

fn send_protocol_reply(stream: &mut impl Write, req: &Message, security: u32) -> std::io::Result<()> {
    let mut m = Message::new();
    m.put("xfiles", "7")
        .put("server", "3")
        .put("server2", "61")
        .put("serverID", "")
        .put("revver", "10")
        .put("tzoffset", "0");
    if security > 0 {
        m.put("security", security.to_string());
    }
    m.put("extensionsEnabled", "1")
        .put("clientStatsFunc", "client-Stats");
    // Echo the client's socket-buffer preferences so it can size its buffers.
    for key in ["sndbuf", "rcvbuf", "autoTune"] {
        if let Some(v) = req.get_str(key) {
            m.put(key, v);
        }
    }
    m.put("func", "protocol");
    send(stream, &m)
}

#[allow(clippy::too_many_arguments)]
fn send_info(
    stream: &mut impl Write,
    root: &str,
    peer: &Option<std::net::SocketAddr>,
    local: &Option<std::net::SocketAddr>,
    started: &Instant,
    host: &str,
    user: &str,
    client: &str,
    cwd: &str,
    client_root: &str,
    client_known: bool,
) -> std::io::Result<()> {
    let peer_str = peer.map(|p| p.to_string()).unwrap_or_default();
    let client_ip = peer
        .map(|p| p.ip().to_string())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let server_str = advertised_addr(local);

    let (date, _) = utc_now();
    let uptime = format_uptime(started.elapsed().as_secs());

    send_message_line(stream, "285219949", "User name: %user%", &[("user", user)])?;
    send_message_line(stream, "285219951", "Client name: %client%", &[("client", client)])?;
    send_message_line(stream, "285219953", "Client host: %host%", &[("host", host)])?;
    if client_known {
        send_message_line(stream, "285219961", "Client root: %clientRoot%", &[("clientRoot", client_root)])?;
    } else {
        send_message_line(stream, "268442761", "Client unknown.", &[])?;
    }
    send_message_line(stream, "285219954", "Current directory: %dirName%", &[("dirName", cwd)])?;
    send_message_line(stream, "285220424", "Peer address: %peerAddr%", &[("peerAddr", &peer_str)])?;
    send_message_line(stream, "285219955", "Client address: %clientAddr%", &[("clientAddr", &client_ip)])?;
    send_message_line(stream, "285219956", "Server address: %serverAddr%", &[("serverAddr", &server_str)])?;
    send_message_line(stream, "285219957", "Server root: %serverRoot%", &[("serverRoot", root)])?;
    send_message_line(
        stream,
        "301997174",
        "Server date: %serverDate% %serverTimeZone%",
        &[("serverDate", &date), ("serverTimeZone", "+0000 GMT")],
    )?;
    send_message_line(stream, "285220207", "Server uptime: %uptime%", &[("uptime", &uptime)])?;
    send_message_line(
        stream,
        "301997175",
        "Server version: %id% (%idDate%)",
        &[("id", SERVER_VERSION), ("idDate", SERVER_VERSION_DATE)],
    )?;
    send_message_line(stream, "285219960", "Server license: %license%", &[("license", "none")])?;
    send_message_line(stream, "285220266", "Case Handling: %caseHandling%", &[("caseHandling", "sensitive")])?;
    send_release(stream)
}

fn send_client_spec(
    stream: &mut impl Write,
    host: &str,
    user: &str,
    client: &str,
    cwd: &str,
    existing: Option<&str>,
) -> std::io::Result<()> {
    let data = match existing {
        Some(spec) => format!(
            "{}\n{}",
            spec_help::CLIENT,
            spec_help::normalize_fields(spec)
        ),
        None => default_client_spec(host, user, client, cwd),
    };
    let canonical = spec_help::canonicalize(&data);
    let data = canonical.as_deref().unwrap_or(&data);

    let mut m = Message::new();
    m.put("data", data).put("func", "client-OutputData");
    send(stream, &m)?;
    send_release(stream)
}

fn default_client_spec(host: &str, user: &str, client: &str, cwd: &str) -> String {
    let owner = if user.is_empty() { "unknown" } else { user };
    let name = if client.is_empty() { "unknown" } else { client };
    let root = if cwd.is_empty() { "/tmp" } else { cwd };

    format!(
        "# A ForceCraft Client Specification.\n\
         #\n\
         #  Client:      The client name.\n\
         #  Owner:       The user who owns the client.\n\
         #  Root:        The base directory of the client workspace.\n\
         #  View:        Lines to map depot files into the client workspace.\n\
         #\n\
         Client:\t{name}\n\
         \n\
         Owner:\t{owner}\n\
         \n\
         Host:\t{host}\n\
         \n\
         Description:\n\
         \tCreated by {owner}.\n\
         \n\
         Root:\t{root}\n\
         \n\
         Options:\tnoallwrite noclobber nocompress unlocked nomodtime normdir noaltsync\n\
         \n\
         SubmitOptions:\tsubmitunchanged\n\
         \n\
         LineEnd:\tlocal\n\
         \n\
         View:\n\
         \t//depot/... //{name}/...\n",
        name = name,
        owner = owner,
        host = host,
        root = root,
    )
}

/// A minimal binary "working record" (the client echoes it back verbatim).
fn make_work_rec(client: &str, user: &str, local: &str, depot: &str) -> Vec<u8> {
    let client_file = format!("//{}/{}", client, basename(local));
    let mut v = Vec::new();
    v.extend_from_slice(client_file.as_bytes());
    v.push(0);
    v.extend_from_slice(depot.as_bytes());
    v.push(0);
    v.extend_from_slice(client.as_bytes());
    v.push(0);
    v.extend_from_slice(user.as_bytes());
    v.push(0);
    v.extend_from_slice(&[0u8; 32]);
    v
}

/// Key for the per-client have table.
fn have_key(client: &str, depot: &str) -> String {
    format!("{}\u{1}{}", client, depot)
}

/// Key for a client's resolve record. Resolve state is per client+depot, just
/// like the synced-revision table, so two workspaces never share a conflict.
fn resolve_key(client: &str, depot: &str) -> String {
    have_key(client, depot)
}

/// A borrowed view of one revision body, including lazy metadata.
struct ContentRef<'a> {
    content: &'a [u8],
    content_id: &'a str,
    content_size: u64,
}

/// The content of `rev` from a depot file's immutable revision history.
///
/// Records created before history tracking may have an empty `revisions`
/// vector; in that case the head content is the only revision available.
fn content_ref_at_revision(rec: &FileRecord, rev: u32) -> Option<ContentRef<'_>> {
    if rec.head_rev == rev {
        return Some(ContentRef {
            content: &rec.content,
            content_id: &rec.content_id,
            content_size: rec.content_size,
        });
    }
    rec.revisions
        .iter()
        .find(|revision| revision.rev == rev)
        .map(|revision| ContentRef {
            content: &revision.content,
            content_id: &revision.content_id,
            content_size: revision.content_size,
        })
}

/// True when a body must be reopened from its blob instead of read from RAM.
fn content_streams_from_blob(content: &[u8], content_id: &str) -> bool {
    content.is_empty() && !content_id.is_empty()
}

/// Does an in-memory workspace body match a record that may be lazy?
fn bytes_match_content(data: &[u8], content: &[u8], digest: &str) -> bool {
    if !content.is_empty() {
        data == content
    } else if !digest.is_empty() {
        md5_hex(data) == digest
    } else {
        data.is_empty()
    }
}

/// Compare a workspace file to a possibly-lazy depot body without loading the
/// depot body when only its digest is available.
fn local_matches_content(path: &std::path::Path, content: &[u8], digest: &str) -> bool {
    if !content.is_empty() {
        return std::fs::read(path)
            .map(|data| data == content)
            .unwrap_or(false);
    }
    if !digest.is_empty() {
        return md5_file_hex(path)
            .map(|value| value == digest)
            .unwrap_or(false);
    }
    std::fs::metadata(path)
        .map(|metadata| metadata.len() == 0)
        .unwrap_or(false)
}

/// Load a body for text-oriented commands (grep/diff/describe/annotate).
/// Large binary bodies are deliberately not loaded; callers report the
/// existing "binary/unsupported" result instead. Large text bodies may be
/// loaded because the text diff machinery needs the whole string.
fn load_text_content(
    root: &str,
    content: &[u8],
    content_size: u64,
    content_id: &str,
    binary: bool,
) -> Option<String> {
    if !content.is_empty() || content_id.is_empty() {
        return Some(String::from_utf8_lossy(content).into_owned());
    }
    if binary && content_size > INLINE_CONTENT_LIMIT {
        return None;
    }
    if content_size > max_text_materialize() {
        return None;
    }
    match read_blob(root, content_id) {
        Ok(data) => Some(String::from_utf8_lossy(&data).into_owned()),
        Err(error) => {
            eprintln!("forcecraft: cannot read blob {content_id}: {error}");
            None
        }
    }
}

/// Whether integrating into `target_depot` would clobber local work.
///
/// This is true when the target file exists and the workspace copy differs
/// from the target head, or when the file is open for edit and its local
/// content has diverged (including a missing workspace file).
fn target_blocks_integrate(
    st: &State,
    local: &str,
    target_depot: &str,
    allow_local_io: bool,
) -> bool {
    let Some(target) = st.files.get(target_depot) else {
        return false;
    };
    if !allow_local_io {
        // A remote workspace cannot be inspected; require an explicit resolve
        // rather than risk clobbering local edits.
        return true;
    }
    let local_data = std::fs::read(local).ok();
    let differs = match local_data.as_deref() {
        Some(data) => !bytes_match_content(data, &target.content, &target.content_digest),
        None => false,
    };
    if differs {
        return true;
    }
    st.opened
        .get(local)
        .map(|opened| {
            opened.action == "edit"
                && local_data
                    .as_deref()
                    .map(|data| !bytes_match_content(data, &target.content, &target.content_digest))
                    .unwrap_or(true)
        })
        .unwrap_or(false)
}

/// Insert or refresh an unresolved conflict record.
///
/// Returns `true` when a new record was created. Repeated integrate calls update
/// the existing record for the same client+depot instead of duplicating it, and
/// reset it to unresolved so a new conflict must be resolved again.
fn upsert_resolve(st: &mut State, rec: ResolveRecord) -> bool {
    let key = resolve_key(&rec.client, &rec.depot);
    let created = !st.resolves.contains_key(&key);
    if let Some(existing) = st.resolves.get_mut(&key) {
        existing.local = rec.local;
        existing.action = rec.action;
        existing.source_depot = rec.source_depot;
        existing.source_rev = rec.source_rev;
        existing.pending_sources = rec.pending_sources;
        existing.target_rev = rec.target_rev;
        existing.base_rev = rec.base_rev;
        existing.note = rec.note;
        existing.resolved = false;
        existing.accepted.clear();
        if existing.created == 0 {
            existing.created = rec.created;
        }
    } else {
        st.resolves.insert(key, rec);
    }
    created
}

/// Sync must not overwrite a file that this client has open. Record the new
/// head as a resolve conflict and leave the workspace bytes untouched, matching
/// the reference "is opened and not being changed" workflow.
///
/// Returns true when the file was opened by this client and the caller must
/// skip the download. The caller updates `have`/`have_rev` to the new head.
fn sync_keeps_opened_file(
    st: &mut State,
    client: &str,
    local: &str,
    depot: &str,
    head_rev: u32,
    mut base_rev: u32,
) -> bool {
    let opened = st
        .opened
        .values()
        .any(|open| open.client == client && open.depot_file == depot);
    if !opened {
        return false;
    }
    if head_rev != base_rev {
        // Keep the oldest recorded base: after the first sync the have record
        // already points at the head, but the workspace content is still the
        // earlier base used by safe resolution.
        let key = resolve_key(client, depot);
        let mut pending_sources = Vec::new();
        if let Some(prior) = st.resolves.get(&key) {
            if prior.base_rev > 0 && prior.base_rev < base_rev {
                base_rev = prior.base_rev;
            }
            // A repeated head move while the file stays open keeps every
            // skipped source revision so the `-n` preview can list them all.
            // An already-accepted record starts a fresh history.
            if !prior.resolved
                && prior.source_rev < head_rev
                && (prior.source_depot.is_empty() || prior.source_depot == depot)
            {
                pending_sources.extend(prior.pending_sources.iter().copied());
                pending_sources.push(prior.source_rev);
            }
        }
        pending_sources.retain(|rev| *rev > 0 && *rev < head_rev);
        pending_sources.sort_unstable();
        pending_sources.dedup();
        upsert_resolve(
            st,
            ResolveRecord {
                depot: depot.to_string(),
                client: client.to_string(),
                local: local.to_string(),
                action: "sync".to_string(),
                source_depot: depot.to_string(),
                source_rev: head_rev,
                pending_sources,
                target_rev: base_rev,
                base_rev,
                resolved: false,
                accepted: String::new(),
                created: unix_now(),
                note: "file is open; sync left the workspace copy unchanged".to_string(),
            },
        );
    }
    true
}

/// Record a conflict for `target_depot` using the current source/target heads.
fn record_resolve_conflict(
    st: &mut State,
    client: &str,
    local: &str,
    target_depot: &str,
    source_depot: &str,
    action: &str,
    note: &str,
) -> bool {
    let source_rev = st
        .files
        .get(source_depot)
        .map(|rec| rec.head_rev)
        .unwrap_or(0);
    let target_rev = st
        .files
        .get(target_depot)
        .map(|rec| rec.head_rev)
        .unwrap_or(0);
    upsert_resolve(
        st,
        ResolveRecord {
            depot: target_depot.to_string(),
            client: client.to_string(),
            local: local.to_string(),
            action: action.to_string(),
            source_depot: source_depot.to_string(),
            source_rev,
            pending_sources: Vec::new(),
            target_rev,
            // Without a stored base revision the target head is the closest
            // available base reference for the text three-way workflow.
            base_rev: target_rev,
            resolved: false,
            accepted: String::new(),
            created: unix_now(),
            note: note.to_string(),
        },
    )
}

/// Detect a conflict and persist the resolve record in one step.
fn create_resolve_if_conflict(
    st: &mut State,
    client: &str,
    local: &str,
    target_depot: &str,
    source_depot: &str,
    action: &str,
    allow_local_io: bool,
) -> bool {
    if !target_blocks_integrate(st, local, target_depot, allow_local_io) {
        return false;
    }
    record_resolve_conflict(
        st,
        client,
        local,
        target_depot,
        source_depot,
        action,
        "workspace target differs from depot head",
    );
    true
}

fn resolve_record_matches(rec: &ResolveRecord, patterns: &[String], cwd: &str) -> bool {
    patterns.is_empty()
        || patterns.iter().any(|pattern| {
            let file = pattern.split('#').next().unwrap_or(pattern.as_str());
            pattern == &rec.depot
                || pattern == &rec.local
                || file == rec.depot.as_str()
                || basename(file) == basename(&rec.depot)
                || depot_matches(file, &rec.depot)
                || depot_for(cwd, file) == rec.depot
        })
}

/// Resolve records for one client, optionally filtered by resolved state.
fn resolve_records_for(
    st: &State,
    client: &str,
    resolved: Option<bool>,
    patterns: &[String],
    cwd: &str,
) -> Vec<ResolveRecord> {
    let mut records: Vec<ResolveRecord> = st
        .resolves
        .values()
        .filter(|rec| rec.client == client)
        .filter(|rec| resolved.map(|want| rec.resolved == want).unwrap_or(true))
        .filter(|rec| resolve_record_matches(rec, patterns, cwd))
        .cloned()
        .collect();
    records.sort_by(|a, b| a.depot.cmp(&b.depot));
    records
}

/// `resolve -n` preview: starts with the depot path, names the action as
/// "merging", and includes the source depot path for the GUI parser.
fn format_resolve_preview(rec: &ResolveRecord) -> String {
    format_resolve_preview_at(rec, rec.source_rev)
}

fn format_resolve_preview_at(rec: &ResolveRecord, rev: u32) -> String {
    // The reference prints the workspace path followed by the incoming
    // revision, e.g. `/ws/f.txt - merging //depot/f.txt#2`.
    let target = if rec.local.is_empty() { &rec.depot } else { &rec.local };
    let source = if rec.source_depot.is_empty() {
        &rec.depot
    } else {
        &rec.source_depot
    };
    format!("{} - merging {}#{}", target, source, rev.max(1))
}

/// One preview line per skipped source revision plus the current source, in
/// ascending revision order. The record stays a single resolve; only the
/// displayed lines expand.
fn format_resolve_preview_lines(rec: &ResolveRecord) -> Vec<String> {
    let mut revs = rec.pending_sources.clone();
    if rec.source_rev > 0 {
        revs.push(rec.source_rev);
    }
    revs.retain(|rev| *rev > 0);
    revs.sort_unstable();
    revs.dedup();
    if revs.is_empty() {
        // Preserve the historical single line (and its `#1` floor) for records
        // without a usable revision.
        return vec![format_resolve_preview(rec)];
    }
    revs.into_iter()
        .map(|rev| format_resolve_preview_at(rec, rev))
        .collect()
}

/// Path shown to the client for a resolve record: the client view path
/// (`//ws/rel`) derived from the local path and the current view root.
fn resolve_client_path(rec: &ResolveRecord) -> String {
    let local = if rec.local.is_empty() {
        rec.depot.clone()
    } else {
        rec.local.clone()
    };
    let root = VIEW_CTX.with(|v| v.borrow().root.clone());
    let root = root.trim_end_matches('/');
    let relative = if root.is_empty() {
        basename(&local).to_string()
    } else {
        local
            .strip_prefix(&format!("{root}/"))
            .map(str::to_string)
            .unwrap_or_else(|| basename(&local).to_string())
    };
    if rec.client.is_empty() {
        local
    } else {
        format!("//{}/{}", rec.client, relative)
    }
}

fn resolve_action(accepted: &str) -> &'static str {
    match accepted {
        "source" => "copy from",
        "target" => "ignored",
        "merged" => "merge from",
        _ => "resolved from",
    }
}

/// One `p4 resolved` line: `<local> - copy from //depot/f.txt#2`.
fn format_resolved_line(rec: &ResolveRecord) -> String {
    let source = if rec.source_depot.is_empty() {
        rec.depot.as_str()
    } else {
        rec.source_depot.as_str()
    };
    let local = if rec.local.is_empty() {
        rec.depot.clone()
    } else {
        rec.local.clone()
    };
    format!(
        "{} - {} {}#{}",
        local,
        resolve_action(&rec.accepted),
        source,
        rec.source_rev.max(1)
    )
}

/// Accepted-resolve output, matching the reference's two lines:
/// `/ws/f.txt - vs //depot/f.txt#2` and `//w/f.txt - copy from //depot/f.txt`.
fn format_resolve_result_lines(rec: &ResolveRecord) -> Vec<String> {
    let source = if rec.source_depot.is_empty() {
        rec.depot.as_str()
    } else {
        rec.source_depot.as_str()
    };
    let local = if rec.local.is_empty() {
        rec.depot.clone()
    } else {
        rec.local.clone()
    };
    let client_path = resolve_client_path(rec);
    let action = resolve_action(&rec.accepted);
    vec![
        format!("{} - vs {}#{}", local, source, rec.source_rev.max(1)),
        format!("{} - {} {}", client_path, action, source),
    ]
}

/// Reference output for a merge-driven accept (`-as` and local `-am`): the
/// merge preview, the engine's chunk statistics and either the accepted action
/// or the reference's `resolve skipped.` line when the record stays unresolved.
fn format_resolve_merge_lines(
    rec: &ResolveRecord,
    stats: MergeStats,
    skipped: bool,
) -> Vec<String> {
    let source = if rec.source_depot.is_empty() {
        rec.depot.as_str()
    } else {
        rec.source_depot.as_str()
    };
    let client_path = resolve_client_path(rec);
    let action = if skipped {
        format!("{} - resolve skipped.", client_path)
    } else {
        format!(
            "{} - {} {}",
            client_path,
            resolve_action(&rec.accepted),
            source
        )
    };
    vec![
        format_resolve_preview(rec),
        stats.reference_line(),
        action,
    ]
}

/// Unresolved records that block submitting any of the selected open files.
fn unresolved_for_submit(st: &State, client: &str, opened: &[OpenedFile]) -> Vec<ResolveRecord> {
    let mut records: Vec<ResolveRecord> = opened
        .iter()
        .filter_map(|file| {
            st.resolves
                .get(&resolve_key(client, &file.depot_file))
                .filter(|rec| !rec.resolved)
                .cloned()
        })
        .collect();
    records.sort_by(|a, b| a.depot.cmp(&b.depot));
    records.dedup_by(|a, b| a.depot == b.depot);
    records
}

/// Remove resolve records for the given open files (test lifecycle helper).
#[cfg(test)]
fn remove_resolves_for_opened(st: &mut State, client: &str, opened: &[OpenedFile]) {
    for file in opened {
        st.resolves
            .remove(&resolve_key(client, &file.depot_file));
    }
}

/// Remove every resolve record belonging to one client (unload/delete).
fn remove_resolves_for_client(st: &mut State, client: &str) {
    // Delete exactly this client's keys so the save does not rewrite every
    // other resolve record.
    let keys: Vec<String> = st
        .resolves
        .iter()
        .filter(|(_, rec)| rec.client == client)
        .map(|(key, _)| key.clone())
        .collect();
    for key in keys {
        st.resolves.remove(&key);
    }
}

/// Remove open/have/resolve state for a client that is being deleted.
fn purge_client_workspace_state(st: &mut State, client: &str) {
    // Delete exactly this client's rows so the save does not rewrite other
    // workspaces' opened files.
    let locals: Vec<String> = st
        .opened
        .iter()
        .filter(|(_, entry)| entry.client == client)
        .map(|(local, _)| local.clone())
        .collect();
    for local in locals {
        st.opened.remove(&local);
    }
    let prefix = format!("{client}\u{1}");
    let have_keys: Vec<String> = st
        .have
        .keys()
        .filter(|key| key.starts_with(&prefix))
        .cloned()
        .collect();
    for key in have_keys {
        st.have.remove(&key);
    }
    let rev_keys: Vec<String> = st
        .have_rev
        .keys()
        .filter(|key| key.starts_with(&prefix))
        .cloned()
        .collect();
    for key in rev_keys {
        st.have_rev.remove(&key);
    }
    remove_resolves_for_client(st, client);
}

fn client_has_open_files(st: &State, client: &str) -> bool {
    st.opened.values().any(|entry| entry.client == client)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResolveChoice {
    Source,
    Target,
    Merged,
    Safe,
}

fn write_workspace_file(local: &str, data: &[u8]) -> std::io::Result<()> {
    let path = std::path::Path::new(local);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let permissions = std::fs::metadata(path).ok().map(|meta| meta.permissions());
    if let Some(mut perms) = permissions.clone() {
        if perms.readonly() {
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut target = options.open(path)?;
    std::io::Write::write_all(&mut target, data)?;
    target.flush()?;
    if let Some(perms) = permissions {
        let _ = std::fs::set_permissions(path, perms);
    }
    Ok(())
}

/// Copy a lazy blob into a workspace file without loading it into memory.
fn write_workspace_from_blob(local: &str, root: &str, id: &str) -> std::io::Result<()> {
    let Some(blob) = blob_path(root, id) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid blob id",
        ));
    };
    let path = std::path::Path::new(local);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let permissions = std::fs::metadata(path).ok().map(|meta| meta.permissions());
    if let Some(mut perms) = permissions.clone() {
        if perms.readonly() {
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
    let mut source = File::open(blob)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut target = options.open(path)?;
    std::io::copy(&mut source, &mut target)?;
    target.flush()?;
    target.sync_all()?;
    drop(target);
    if let Some(perms) = permissions {
        let _ = std::fs::set_permissions(path, perms);
    }
    Ok(())
}

fn write_workspace_content(
    local: &str,
    root: &str,
    content: &[u8],
    content_id: &str,
) -> std::io::Result<()> {
    if !content.is_empty() || content_id.is_empty() {
        write_workspace_file(local, content)
    } else {
        write_workspace_from_blob(local, root, content_id)
    }
}

/// True when `local` is inside the client workspace root. Resolve records carry
/// a client-supplied path; never write a source revision outside that root.
fn workspace_local_allowed(st: &State, client: &str, local: &str) -> bool {
    let Some(spec) = st.clients.get(client) else {
        return false;
    };
    let root = spec_field(spec, "Root").unwrap_or_default();
    path_confined_to_root(root.trim(), local)
}

/// True when `local` is lexically inside `root` and its canonical parent is too.
/// Rejects `..`, symlinked targets and paths that do not exist under the root.
fn path_confined_to_root(root: &str, local: &str) -> bool {
    let root = root.trim_end_matches('/');
    if root.is_empty() {
        return false;
    }
    let local_path = std::path::Path::new(local);
    if local_path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return false;
    }
    let Ok(root_path) = std::path::Path::new(root).canonicalize() else {
        return false;
    };
    let target = if local_path.exists() {
        match local_path.canonicalize() {
            Ok(path) => path,
            Err(_) => return false,
        }
    } else {
        let Some(parent) = local_path.parent() else {
            return false;
        };
        let Ok(parent) = parent.canonicalize() else {
            return false;
        };
        let Some(name) = local_path.file_name() else {
            return false;
        };
        parent.join(name)
    };
    target.starts_with(&root_path)
}

/// Outcome of applying one accept decision.
///
/// `stats` is present when the decision came from the three-way merge engine
/// (`-as` and local `-am`); the reference then prints the merge preview, the
/// `Diff chunks` line and either the accepted action or `resolve skipped.`.
/// `skipped` records the reference's deliberate "leave it unresolved" result.
#[derive(Debug)]
struct ResolveAcceptance {
    record: ResolveRecord,
    stats: Option<MergeStats>,
    skipped: bool,
}

impl ResolveAcceptance {
    fn applied(record: ResolveRecord) -> Self {
        Self {
            record,
            stats: None,
            skipped: false,
        }
    }
}

/// The result of a local three-way merge analysis for `-as` / `-am`.
struct LocalMerge {
    merged: Vec<u8>,
    stats: MergeStats,
    workspace_is_base: bool,
    source_is_base: bool,
    conflict: bool,
}

/// Load a revision body for the merge engine, honoring the same lazy-body and
/// text materialization limits as diff/annotate. `None` means the caller must
/// fail closed (body too large or its blob unreadable).
fn load_merge_content(
    root: &str,
    content: &[u8],
    content_size: u64,
    content_id: &str,
) -> Option<Vec<u8>> {
    if !content.is_empty() || content_id.is_empty() {
        return Some(content.to_vec());
    }
    if content_size > max_text_materialize() {
        return None;
    }
    read_blob(root, content_id).ok()
}

/// Load base, workspace and source and run the shared diff3 engine.
///
/// The recorded base revision is authoritative; records without one fall back
/// to the target head, the same reference point used when the record was
/// created. Base and source bodies may be lazy, so they are materialized only
/// within the text limits. Binary or over-limit inputs are refused here; the
/// caller reports a conservative failure rather than resolving blindly.
fn analyze_local_merge(
    st: &State,
    client: &str,
    rec: &ResolveRecord,
    root: &str,
) -> Result<LocalMerge, String> {
    let source_file = st
        .files
        .get(&rec.source_depot)
        .ok_or_else(|| format!("{} - source file is no longer available.", rec.source_depot))?;
    if source_file.head_type.starts_with("binary") {
        return Err(format!(
            "{} - binary files cannot be merged automatically; use -at or -ay.",
            rec.depot
        ));
    }
    let source = content_ref_at_revision(source_file, rec.source_rev).ok_or_else(|| {
        format!(
            "{}#{} - source revision is no longer available.",
            rec.source_depot, rec.source_rev
        )
    })?;
    let theirs = load_merge_content(root, source.content, source.content_size, source.content_id)
        .ok_or_else(|| {
            format!(
                "{}#{} - source revision is too large to merge as text.",
                rec.source_depot, rec.source_rev
            )
        })?;

    let target_file = st
        .files
        .get(&rec.depot)
        .ok_or_else(|| format!("{} - target file is no longer available.", rec.depot))?;
    if target_file.head_type.starts_with("binary") {
        return Err(format!(
            "{} - binary files cannot be merged automatically; use -at or -ay.",
            rec.depot
        ));
    }
    let base_rev = if rec.base_rev == 0 {
        target_file.head_rev
    } else {
        rec.base_rev
    };
    let base = content_ref_at_revision(target_file, base_rev).ok_or_else(|| {
        format!(
            "{}#{} - base revision is no longer available.",
            rec.depot, base_rev
        )
    })?;
    let base_bytes = load_merge_content(root, base.content, base.content_size, base.content_id)
        .ok_or_else(|| {
            format!(
                "{}#{} - base revision is too large to merge as text.",
                rec.depot, base_rev
            )
        })?;

    if !workspace_local_allowed(st, client, &rec.local) {
        return Err(format!(
            "{} - resolve path is outside the client workspace.",
            rec.depot
        ));
    }
    if std::fs::metadata(&rec.local)
        .map(|metadata| metadata.len() > max_text_materialize())
        .unwrap_or(false)
    {
        return Err(format!(
            "{} - workspace file is too large to merge as text.",
            rec.depot
        ));
    }
    let workspace = std::fs::read(&rec.local).map_err(|error| {
        format!(
            "{} - cannot read workspace file for merge: {}",
            rec.depot, error
        )
    })?;

    let result = merge(&base_bytes, &workspace, &theirs)
        .map_err(|error| format!("{} - cannot merge text: {}", rec.depot, error))?;
    Ok(LocalMerge {
        workspace_is_base: workspace == base_bytes,
        source_is_base: theirs == base_bytes,
        merged: result.merged,
        stats: result.stats,
        conflict: result.conflict,
    })
}

/// Apply one accept decision to a server-owned resolve record.
///
/// Accept-source writes the immutable source revision into the workspace file;
/// accept-target and accept-merged deliberately leave the client-authored
/// workspace content alone and only record the decision.
///
/// `-as` and local `-am` run the shared diff3 engine. `-as` only accepts when
/// one side is unchanged (source when the workspace matches the base, target
/// when the source matches the base) and otherwise leaves the file unresolved,
/// exactly like the reference. Local `-am` writes the merged bytes when the
/// merge is conflict-free and leaves the workspace untouched on conflict.
fn accept_resolve(
    st: &mut State,
    client: &str,
    depot: &str,
    choice: ResolveChoice,
    root: &str,
    allow_local_io: bool,
    remote_callback: bool,
    defer_commit: bool,
) -> Result<ResolveAcceptance, String> {
    let key = resolve_key(client, depot);
    let Some(rec) = st.resolves.get(&key).cloned() else {
        return Err(format!("{} - no resolve record found.", depot));
    };
    let (accepted, stats, skipped): (&str, Option<MergeStats>, bool) = match choice {
        ResolveChoice::Source => {
            if !allow_local_io && !remote_callback {
                return Err(format!(
                    "{} - accepting the source requires local workspace access; sync the source revision and resolve in the workspace.",
                    rec.depot
                ));
            }
            let source = st
                .files
                .get(&rec.source_depot)
                .and_then(|file| content_ref_at_revision(file, rec.source_rev))
                .ok_or_else(|| {
                    format!(
                        "{}#{} - source revision is no longer available.",
                        rec.source_depot, rec.source_rev
                    )
                })?;
            if !workspace_local_allowed(st, client, &rec.local) {
                return Err(format!(
                    "{} - resolve path is outside the client workspace.",
                    rec.depot
                ));
            }
            if allow_local_io {
                write_workspace_content(&rec.local, root, source.content, source.content_id)
                    .map_err(|error| {
                        format!("{} - cannot write workspace file: {}", rec.depot, error)
                    })?;
            }
            ("source", None, false)
        }
        ResolveChoice::Target => ("target", None, false),
        ResolveChoice::Merged => {
            if allow_local_io {
                let analysis = analyze_local_merge(st, client, &rec, root)?;
                if analysis.source_is_base {
                    // Only the workspace changed: keep it.
                    ("target", Some(analysis.stats), false)
                } else if analysis.workspace_is_base {
                    // Only the incoming side changed: take the source.
                    write_workspace_file(&rec.local, &analysis.merged).map_err(|error| {
                        format!("{} - cannot write workspace file: {}", rec.depot, error)
                    })?;
                    ("source", Some(analysis.stats), false)
                } else if analysis.conflict {
                    // The reference leaves conflicted merges untouched and
                    // unresolved for `-am`.
                    ("", Some(analysis.stats), true)
                } else {
                    write_workspace_file(&rec.local, &analysis.merged).map_err(|error| {
                        format!("{} - cannot write workspace file: {}", rec.depot, error)
                    })?;
                    ("merged", Some(analysis.stats), false)
                }
            } else {
                // Remote clients own the merge result (`-am` is client-driven):
                // the server can only record the decision, and only when the
                // incoming side is unchanged so no server-side merge is needed.
                let source = st
                    .files
                    .get(&rec.source_depot)
                    .and_then(|file| content_ref_at_revision(file, rec.source_rev))
                    .ok_or_else(|| {
                        format!(
                            "{}#{} - source revision is no longer available.",
                            rec.source_depot, rec.source_rev
                        )
                    })?;
                let base = if rec.base_rev == 0 {
                    None
                } else {
                    st.files
                        .get(&rec.depot)
                        .and_then(|file| content_ref_at_revision(file, rec.base_rev))
                };
                let source_is_base = base
                    .as_ref()
                    .map(|base| {
                        (!source.content_id.is_empty() && source.content_id == base.content_id)
                            || (source.content_id.is_empty()
                                && base.content_id.is_empty()
                                && source.content == base.content)
                    })
                    .unwrap_or(false);
                if !source_is_base {
                    return Err(format!(
                        "{} - automatic merge needs local workspace access to compare the target side; use -at or -ay.",
                        rec.depot
                    ));
                }
                ("merged", None, false)
            }
        }
        ResolveChoice::Safe => {
            if !allow_local_io {
                return Err(format!(
                    "{} - safe resolve requires local workspace access; use -at, -ay or -am explicitly.",
                    rec.depot
                ));
            }
            let analysis = analyze_local_merge(st, client, &rec, root)?;
            if analysis.source_is_base {
                // The incoming side is unchanged: the workspace is the answer.
                ("target", Some(analysis.stats), false)
            } else if analysis.workspace_is_base {
                // The workspace is unchanged: take the incoming side.
                write_workspace_file(&rec.local, &analysis.merged).map_err(|error| {
                    format!("{} - cannot write workspace file: {}", rec.depot, error)
                })?;
                ("source", Some(analysis.stats), false)
            } else {
                // Both sides changed: the reference leaves the file unresolved
                // even when the edits do not overlap.
                ("", Some(analysis.stats), true)
            }
        }
    };
    if defer_commit {
        // The caller commits after the source download has been fully sent, so
        // a broken stream leaves the record unresolved.
        return Ok(ResolveAcceptance::applied(rec));
    }
    let mut record = rec;
    if skipped {
        // The reference's "resolve skipped." leaves the file unresolved and
        // awaiting another accept (also when -f re-opens a resolved record).
        record.resolved = false;
        record.accepted.clear();
    } else {
        record.resolved = true;
        record.accepted = accepted.to_string();
        // One decision clears the whole skipped-revision history.
        record.pending_sources.clear();
    }
    if let Some(slot) = st.resolves.get_mut(&key) {
        *slot = record.clone();
    }
    Ok(ResolveAcceptance {
        record,
        stats,
        skipped,
    })
}

/// Format a timestamp the way `p4 diff -du` headers do.
fn fmt_diff_date(t: i64) -> String {
    format!("{}.000000000 0000", fmt_date_time(t).replace('/', "-"))
}

/// Render a local path relative to the workspace root.
fn relative_to(cwd: &str, path: &str) -> String {
    let prefix = format!("{}/", cwd);
    path.strip_prefix(&prefix).unwrap_or(path).to_string()
}

/// The last path component of `p`.
fn basename(p: &str) -> &str {
    match p.rfind('/') {
        Some(i) => &p[i + 1..],
        None => p,
    }
}

/// The value following a `-x` flag, as text.
fn flag_value(args: &[&[u8]], flag: &str) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag.as_bytes() {
            return args.get(i + 1).map(|v| String::from_utf8_lossy(v).into_owned());
        }
        i += 1;
    }
    None
}

/// The value following a text flag in an already-decoded argument list.
fn text_flag_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg.as_str() == flag)
        .and_then(|index| args.get(index + 1))
        .cloned()
}

/// Extract the changelist description from `submit` arguments (`-d <desc>`).
fn submit_description(args: &[&[u8]]) -> String {
    flag_value(args, "-d").unwrap_or_default()
}

/// Positional file arguments of `submit`, skipping values of `-d` and `-c`.
fn submit_file_args(args: &[&[u8]]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = String::from_utf8_lossy(args[i]).into_owned();
        if a == "-d" || a == "-c" {
            i += 2;
            continue;
        }
        if !a.starts_with('-') {
            out.push(a);
        }
        i += 1;
    }
    out
}

/// A minimal binary "depot record" (the client echoes it back verbatim).
fn make_depot_rec(depot: &str) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(depot.as_bytes());
    v.push(0);
    v.extend_from_slice(&[0u8; 64]);
    v
}

/// A minimal "integ record" for a branch/sync operation.
fn make_integ_rec(to: &str, from: &str) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(to.as_bytes());
    v.push(0);
    v.extend_from_slice(from.as_bytes());
    v.push(0);
    v.extend_from_slice(&[0u8; 16]);
    v
}

/// A minimal marshalled message blob (the client echoes it back verbatim).
fn make_message(fmt: &str) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&1i32.to_le_bytes());
    v.extend_from_slice(&0i32.to_le_bytes());
    v.extend_from_slice(&0i32.to_le_bytes());
    v.extend_from_slice(fmt.as_bytes());
    v.push(0);
    v
}

/// Uppercase hex MD5 of `data`.
fn md5_hex(data: &[u8]) -> String {
    format!("{:X}", md5::compute(data))
}

/// Count chunks/lines for `describe -ds`: add-only, delete-only, and changed
/// blocks. A block containing both removals and additions is a change.
fn diff_summary_counts(a: &str, b: &str) -> (usize, usize, usize, usize, usize, usize, usize) {
    let la: Vec<&str> = a.lines().collect();
    let lb: Vec<&str> = b.lines().collect();
    let ops = diff_ops(&la, &lb);
    let (mut add_chunks, mut add_lines) = (0, 0);
    let (mut del_chunks, mut del_lines) = (0, 0);
    let (mut chg_chunks, mut chg_old, mut chg_new) = (0, 0, 0);
    let mut i = 0;
    while i < ops.len() {
        if ops[i].0 == ' ' {
            i += 1;
            continue;
        }
        let (mut removed, mut added) = (0, 0);
        while i < ops.len() && ops[i].0 != ' ' {
            match ops[i].0 {
                '-' => removed += 1,
                '+' => added += 1,
                _ => {}
            }
            i += 1;
        }
        match (removed, added) {
            (0, lines) => {
                add_chunks += 1;
                add_lines += lines;
            }
            (lines, 0) => {
                del_chunks += 1;
                del_lines += lines;
            }
            (old, new) => {
                chg_chunks += 1;
                chg_old += old;
                chg_new += new;
            }
        }
    }
    (add_chunks, add_lines, del_chunks, del_lines, chg_chunks, chg_old, chg_new)
}

/// Compute a line-level edit script via LCS (bounded for very large files).
fn diff_ops<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<(char, &'a str)> {
    let n = a.len();
    let m = b.len();
    if n.saturating_mul(m) > 4_000_000 {
        let mut ops = Vec::new();
        for l in a {
            ops.push(('-', *l));
        }
        for l in b {
            ops.push(('+', *l));
        }
        return ops;
    }
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut ops = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i] == b[j] {
            ops.push((' ', a[i]));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            ops.push(('-', a[i]));
            i += 1;
        } else {
            ops.push(('+', b[j]));
            j += 1;
        }
    }
    while i < n {
        ops.push(('-', a[i]));
        i += 1;
    }
    while j < m {
        ops.push(('+', b[j]));
        j += 1;
    }
    ops
}

/// Produce a unified diff with three lines of context.
fn unified_diff(a: &str, b: &str) -> String {
    let la: Vec<&str> = a.lines().collect();
    let lb: Vec<&str> = b.lines().collect();
    let ops = diff_ops(&la, &lb);
    if ops.iter().all(|(t, _)| *t == ' ') {
        return String::new();
    }
    let context = 3usize;
    let mut out = String::new();
    let mut k = 0;
    while k < ops.len() {
        if ops[k].0 == ' ' {
            k += 1;
            continue;
        }
        let start = k.saturating_sub(context);
        let mut end = k;
        // Extend the hunk across nearby changes.
        while end < ops.len() {
            if ops[end].0 != ' ' {
                end += 1;
            } else {
                let mut run = 0;
                while end + run < ops.len() && ops[end + run].0 == ' ' {
                    run += 1;
                }
                if run > context * 2 && end + run < ops.len() {
                    break;
                }
                end += run;
            }
        }
        let stop = (end + context).min(ops.len());
        // Count old/new lines before the hunk.
        let old_before = ops[..start].iter().filter(|(t, _)| *t != '+').count();
        let new_before = ops[..start].iter().filter(|(t, _)| *t != '-').count();
        let old_count = ops[start..stop].iter().filter(|(t, _)| *t != '+').count();
        let new_count = ops[start..stop].iter().filter(|(t, _)| *t != '-').count();
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            old_before + 1,
            old_count,
            new_before + 1,
            new_count
        ));
        for (t, line) in &ops[start..stop] {
            out.push(*t);
            out.push_str(line);
            out.push('\n');
        }
        k = stop;
    }
    out
}

/// A naive line-by-line diff in the "normal diff" format.
fn simple_diff(a: &str, b: &str) -> String {
    let la: Vec<&str> = a.lines().collect();
    let lb: Vec<&str> = b.lines().collect();
    let mut out = String::new();
    let n = la.len().max(lb.len());
    for i in 0..n {
        let x = la.get(i).copied();
        let y = lb.get(i).copied();
        if x == y {
            continue;
        }
        match (x, y) {
            (Some(x), Some(y)) => {
                out.push_str(&format!("{}c{}\n< {}\n---\n> {}\n", i + 1, i + 1, x, y));
            }
            (Some(x), None) => {
                out.push_str(&format!("{}d{}\n< {}\n", i + 1, i, x));
            }
            (None, Some(y)) => {
                out.push_str(&format!("{}a{}\n> {}\n", i, i + 1, y));
            }
            (None, None) => {}
        }
    }
    out
}

/// Current unix timestamp in seconds.
fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Persist a submitted file's content under `root/archive/<depot-path>`.
/// Convert an untrusted depot/git path into a safe relative filesystem path.
fn safe_rel_path(path: &str) -> Option<String> {
    let rel = path.trim_start_matches('/');
    if rel.is_empty() {
        return None;
    }
    for component in rel.split('/') {
        if component.is_empty()
            || component == "."
            || component == ".."
            || component.contains('\\')
            || component.contains(':')
            || component.contains('\0')
        {
            return None;
        }
    }
    Some(rel.to_string())
}

/// Quote a value for safe interpolation into a POSIX shell command.
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn write_archive(root: &str, depot: &str, content: &[u8]) -> std::io::Result<()> {
    let rel = safe_rel_path(depot).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "unsafe depot path for archive storage",
        )
    })?;
    let path = format!("{}/archive/{}", root, rel);
    if let Some(parent) = std::path::Path::new(&path).parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Copy a blob to the archive mirror without materializing the body.
fn write_archive_from_blob(root: &str, depot: &str, content_id: &str) -> std::io::Result<()> {
    let Some(blob) = blob_path(root, content_id) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid blob id",
        ));
    };
    let rel = safe_rel_path(depot).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "unsafe depot path for archive storage",
        )
    })?;
    let path = format!("{}/archive/{}", root, rel);
    if let Some(parent) = std::path::Path::new(&path).parent() {
        std::fs::create_dir_all(parent)?;
    }
    // The archive mirror is a read-only current-content view of an immutable
    // blob. Prefer a hardlink so multi-GiB submits do not spend time copying
    // data while holding the state lock; fall back to a copy across devices.
    let _ = std::fs::remove_file(&path);
    if std::fs::hard_link(&blob, &path).is_err() {
        let mut source = File::open(blob)?;
        let mut target = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)?;
        std::io::copy(&mut source, &mut target)?;
        target.flush()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn write_archive_snapshot(root: &str, depot: &str, snapshot: &ContentSnapshot) -> std::io::Result<()> {
    if !snapshot.content.is_empty() || snapshot.content_id.is_empty() {
        write_archive(root, depot, &snapshot.content)
    } else {
        write_archive_from_blob(root, depot, &snapshot.content_id)
    }
}

fn write_archive_record(
    root: &str,
    depot: &str,
    content: &[u8],
    content_id: &str,
) -> std::io::Result<()> {
    if !content.is_empty() || content_id.is_empty() {
        write_archive(root, depot, content)
    } else {
        write_archive_from_blob(root, depot, content_id)
    }
}

/// A 64-hex-char correlation token for `dm-*` round-trips.
fn new_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut x = nanos;
    let mut s = String::with_capacity(64);
    for _ in 0..4 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.push_str(&format!("{x:016x}"));
    }
    s
}

fn send_depots(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    user: &str,
) -> std::io::Result<()> {
    let (_, date) = utc_now();
    let stored: Vec<DepotRecord> = { state.read_ok().depots.values().cloned().collect() };
    let has_default = stored.iter().any(|d| d.name == "depot");
    let mut records = stored;
    if !has_default {
        records.push(DepotRecord {
            name: "depot".to_string(),
            time: 0,
            description: "Default depot".to_string(),
            kind: "local".to_string(),
            map: "depot/...".to_string(),
            stream_depth: String::new(),
        });
    }
    // Depots excluded by protections disappear from the inventory.
    records.retain(|d| {
        let st = state.read_ok();
        has_list_access(&st, user, &format!("//{}/...", d.name))
    });
    records.sort_by(|a, b| a.name.cmp(&b.name));
    for d in records {
        let update_date = if d.time > 0 { fmt_date(d.time) } else { date.clone() };
        let kind = if d.kind.is_empty() { "local" } else { &d.kind };
        let map = if d.map.is_empty() { format!("{}/...", d.name) } else { d.map.clone() };
        send_message_line(
            stream,
            "369105109",
            "%type% %depotName% %updateDate% %location% %map% '%description%'",
            &[
                ("type", "Depot"),
                ("depotName", &d.name),
                ("updateDate", &update_date),
                ("location", kind),
                ("map", &map),
                ("description", &d.description),
            ],
        )?;
    }
    send_release(stream)
}

/// The first positional argument of a command, as text.
fn first_arg(msg: &Message) -> String {
    msg.args()
        .first()
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .unwrap_or_default()
}

/// Whether a filespec maps to the (single, default) depot.
fn valid_depot_pattern(p: &str) -> bool {
    p == "//..." || p == "//depot" || p.starts_with("//depot/")
}

fn send_files(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    root: &str,
    client: &str,
    user: &str,
    msg: &Message,
) -> std::io::Result<()> {
    let args: Vec<String> = msg
        .args()
        .iter()
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    let exclude_deleted = args.iter().any(|a| a == "-e");
    let max = flag_value(&msg.args(), "-m")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(usize::MAX);
    let patterns: Vec<String> = args.into_iter().filter(|a| !a.starts_with('-')).collect();
    if let Some(p) = patterns.first() {
        if let Some(rest) = p.strip_prefix("//") {
            if let Some(name) = rest.split('/').next() {
                if name != "depot" {
                    let is_archive = {
                        let st = state.read_ok();
                        st.depots.get(name).map(|d| d.kind == "archive").unwrap_or(false)
                    };
                    if is_archive {
                        send_message_line(stream, "554768759", "[%argc% - no|No] such file(s).", &[("argc", p)])?;
                        return send_release(stream);
                    }
                }
            }
        }
    }
    // `@label` selects the revisions recorded in a label.
    if !patterns.is_empty() && patterns.iter().all(|p| p.starts_with('@')) {
        let label_depots: Vec<String> = {
            let st = state.read_ok();
            let mut depots = Vec::new();
            for p in &patterns {
                let name = &p[1..];
                if let Some(revs) = st.label_revs.get(name) {
                    depots.extend(revs.keys().cloned());
                } else if let Some(list) = st.labels.get(name) {
                    depots.extend(list.iter().cloned());
                }
            }
            depots.sort();
            depots.dedup();
            depots
        };
        hydrate_histories(state, root, &label_depots);
        let store_labels = if metadata_store_reads() {
            label_store_files(state, root, &patterns)
        } else {
            None
        };
        let (label_revs, labels, files): (
            HashMap<String, HashMap<String, u32>>,
            HashMap<String, Vec<String>>,
            HashMap<String, FileRecord>,
        ) = {
            let st = state.read_ok();
            let files = match store_labels {
                Some(files) => files,
                None => files_metadata(&st),
            };
            (st.label_revs.clone_inner(), st.labels.clone_inner(), files)
        };
        for pat in &patterns {
            let name = &pat[1..];
            let known = label_revs.contains_key(name) || labels.contains_key(name);
            if !known {
                send_message_line(
                    stream,
                    "822351973",
                    "Invalid changelist/client/label/date '@%arg%'.",
                    &[("arg", name)],
                )?;
                continue;
            }
            let revs: Vec<(String, u32)> = match label_revs.get(name) {
                Some(m) => m.iter().map(|(k, v)| (k.clone(), *v)).collect(),
                None => labels
                    .get(name)
                    .map(|list| list.iter().map(|d| (d.clone(), files.get(d).map(|r| r.head_rev).unwrap_or(1))).collect())
                    .unwrap_or_default(),
            };
            let mut revs = revs;
            revs.sort();
            for (depot,rev) in revs {
                let visible = {
                    let st = state.read_ok();
                    has_list_access(&st, user, &depot)
                };
                if !visible {
                    continue;
                }
                let Some(rec) = files.get(&depot) else { continue };
                let Some(rv) = rec.revisions.iter().find(|r| r.rev == rev) else { continue };
                let depot_rev = format!("#{}", rv.rev);
                let change = format!("change {}", rv.change);
                send_message_line(
                    stream,
                    "352327915",
                    "%depotFile%%depotRev% - %action% %change% (%type%)",
                    &[
                        ("depotFile", &depot),
                        ("depotRev", &depot_rev),
                        ("action", &rv.action),
                        ("change", &change),
                        ("type", &rec.head_type),
                    ],
                )?;
            }
        }
        return send_release(stream);
    }
    // Keep only the fields the listing prints. Cloning full `FileRecord`s
    // (with their revision histories) here made a 1M-file listing consume
    // hundreds of MiB per concurrent request.
    struct FileListRow {
        depot: String,
        head_rev: u32,
        head_action: String,
        head_change: u32,
        head_type: String,
    }
    let listing_started = std::time::Instant::now();
    let store_selected = if metadata_store_reads() {
        store_access_filtered(state, root, user, &patterns, false)
    } else {
        None
    };
    let mut selected: Vec<FileListRow> = match store_selected {
        Some(records) => records
            .into_iter()
            .map(|(depot, record)| FileListRow {
                depot,
                head_rev: record.head_rev,
                head_action: record.head_action,
                head_change: record.head_change,
                head_type: record.head_type,
            })
            .collect(),
        None => {
            let st = state.read_ok();
            st.files
                .iter()
                .filter(|(depot, _)| {
                    patterns.is_empty()
                        || patterns
                            .iter()
                            .any(|p| depot_matches(p, depot) || basename(p) == basename(depot))
                })
                .filter(|(depot, _)| has_list_access(&st, user, depot))
                .map(|(depot, record)| FileListRow {
                    depot: depot.clone(),
                    head_rev: record.head_rev,
                    head_action: record.head_action.clone(),
                    head_change: record.head_change,
                    head_type: record.head_type.clone(),
                })
                .collect()
        }
    };
    selected.sort_by(|a, b| a.depot.cmp(&b.depot));
    let had_match = !selected.is_empty();
    selected.truncate(max);
    metadata::metrics().record_listing(selected.len(), listing_started.elapsed());
    if selected.is_empty() {
        if had_match {
            return send_release(stream);
        }
        if !patterns.is_empty() {
            send_message_line(
                stream,
                "838998116",
                "%path% - must refer to client '%client%' or a depot.",
                &[("path", &patterns[0]), ("client", client)],
            )?;
        }
        return send_release(stream);
    }
    for rec in &selected {
        if exclude_deleted && rec.head_action == "delete" {
            continue;
        }
        let rev = format!("#{}", rec.head_rev);
        let change = format!("change {}", rec.head_change);
        send_message_line(
            stream,
            "352327915",
            "%depotFile%%depotRev% - %action% %change% (%type%)",
            &[
                ("depotFile", rec.depot.as_str()),
                ("depotRev", rev.as_str()),
                ("action", rec.head_action.as_str()),
                ("change", change.as_str()),
                ("type", rec.head_type.as_str()),
            ],
        )?;
    }
    send_release(stream)
}

/// The size and uppercase MD5 digest of a depot file's head revision content.
/// Stored metadata is authoritative for lazy bodies; legacy records fall back
/// to in-memory content (or the blob when only an id survived).
fn fstat_size_and_digest(rec: &FileRecord) -> (u64, String) {
    if !rec.content.is_empty() {
        return (rec.content.len() as u64, md5_hex(&rec.content));
    }
    if rec.content_size > 0 {
        return (rec.content_size, rec.content_digest.clone());
    }
    if !rec.content_id.is_empty() {
        if let Some(root) = global_blob_root() {
            let mut size = 0u64;
            let mut digest = rec.content_digest.clone();
            fill_blob_metadata(root, &rec.content_id, &mut size, &mut digest);
            if size > 0 || !digest.is_empty() {
                return (size, digest);
            }
        }
    }
    if !rec.content_digest.is_empty() {
        return (0, rec.content_digest.clone());
    }
    (0, md5_hex(b""))
}

/// The synced revision for one client/depot pair, when the workspace has it.
/// `have` is consulted only for state written before `have_rev` existed; the
/// revision table is authoritative.
fn fstat_have_rev(
    have: &DirtyMap<String, String>,
    have_rev: &DirtyMap<String, u32>,
    client: &str,
    depot: &str,
    head_rev: u32,
) -> Option<u32> {
    let key = have_key(client, depot);
    have_rev
        .get(&key)
        .copied()
        .or_else(|| have.contains_key(&key).then_some(head_rev))
}

/// A single-line field from a stored client specification.
fn client_spec_field(spec: &str, field: &str) -> Option<String> {
    let prefix = format!("{field}:");
    spec.lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .find_map(|line| {
            let value = line.trim_start().strip_prefix(&prefix)?.trim();
            (!value.is_empty()).then(|| value.to_string())
        })
}

/// Resolve a workspace file to a client name through the client spec's `Root`.
/// Longest matching root wins so nested workspaces resolve deterministically.
fn client_for_local(clients: &HashMap<String, String>, local: &str) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for (name, spec) in clients {
        let Some(root) = client_spec_field(spec, "Root") else {
            continue;
        };
        let root = root.trim_end_matches('/');
        if root.is_empty() {
            continue;
        }
        if local == root || local.starts_with(&format!("{root}/")) {
            if best.as_ref().map_or(true, |(len, _)| root.len() > *len) {
                best = Some((root.len(), name.clone()));
            }
        }
    }
    best.map(|(_, name)| name)
}

/// Which client owns an opened-file record. Records written before the
/// `client` field existed are attributed through the workspace root, then by
/// the client spec Owner when the table names exactly one client for this
/// user. Without either hint the historical behaviour is kept: the record
/// belongs to the connecting client.
fn opened_client_name(
    opened: &OpenedFile,
    clients: &HashMap<String, String>,
    client: &str,
    user: &str,
) -> String {
    if !opened.client.is_empty() {
        return opened.client.clone();
    }
    if let Some(name) = client_for_local(clients, &opened.local_file) {
        return name;
    }
    let mut owned = clients
        .iter()
        .filter(|(_, spec)| client_spec_field(spec, "Owner").as_deref() == Some(user))
        .map(|(name, _)| name);
    match (owned.next(), owned.next()) {
        (Some(only), None) => only.clone(),
        _ => client.to_string(),
    }
}

/// Lock and open counts for one depot file, from the point of view of the
/// connecting client. `otherOpen` counts distinct other clients; repeated
/// opens by the same client are not double-counted.
#[derive(Debug, Default, PartialEq, Eq)]
struct OpenedReport {
    our_lock: bool,
    other_lock: bool,
    other_open: usize,
}

fn opened_report(
    opened: &HashMap<String, OpenedFile>,
    clients: &HashMap<String, String>,
    client: &str,
    user: &str,
    depot: &str,
) -> OpenedReport {
    let mut report = OpenedReport::default();
    let mut others = HashSet::new();
    for entry in opened.values().filter(|entry| entry.depot_file == depot) {
        let entry_client = opened_client_name(entry, clients, client, user);
        if entry_client == client {
            report.our_lock |= entry.locked;
        } else {
            report.other_lock |= entry.locked;
            if !entry_client.is_empty() {
                others.insert(entry_client);
            }
        }
    }
    report.other_open = others.len();
    report
}

fn send_fstat(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    root: &str,
    client: &str,
    cwd: &str,
    user: &str,
    pattern: &str,
    msg: &Message,
    allow_local_io: bool,
) -> std::io::Result<()> {
    let pattern = if valid_depot_pattern(pattern) {
        pattern.to_string()
    } else {
        match VIEW_CTX.with(|v| v.borrow().local_to_depot(pattern, cwd)) {
            Some(depot) => depot,
            None => {
                send_message_line(
                    stream,
                    "838998116",
                    "%path% - must refer to client '%client%' or a depot.",
                    &[("path", pattern), ("client", client)],
                )?;
                return send_release(stream);
            }
        }
    };
    let show_attrs = msg
        .args()
        .iter()
        .any(|a| a.starts_with(b"-O") && a.contains(&b'a'));
    let store_selected = if metadata_store_reads() {
        store_access_filtered(state, root, user, std::slice::from_ref(&pattern), false)
    } else {
        None
    };
    let (files, opened, attributes, have, have_rev, clients) = {
        let st = state.read_ok();
        let files: HashMap<String, FileRecord> = match store_selected {
            Some(records) => records.into_iter().collect(),
            None => st
                .files
                .iter()
                .filter(|(depot, _)| {
                    depot_matches(&pattern, depot) || basename(&pattern) == basename(depot)
                })
                .filter(|(depot, _)| has_list_access(&st, user, depot))
                .map(|(depot, record)| (depot.clone(), record.without_content()))
                .collect(),
        };
        (
            files,
            st.opened.clone(),
            st.attributes.clone(),
            st.have.clone(),
            st.have_rev.clone(),
            st.clients.clone_inner(),
        )
    };
    let mut selected: Vec<(String, FileRecord)> = files.into_iter().collect();
    selected.sort_by(|a, b| a.0.cmp(&b.0));
    for (depot_path, rec) in &selected {
        let rel = depot_path.trim_start_matches("//depot/");
        let local = VIEW_CTX
            .with(|v| v.borrow().depot_to_local(depot_path))
            .unwrap_or_else(|| format!("{}/{}", cwd, rel));
        let opened_entry = opened.values().find(|o| {
            o.depot_file.as_str() == depot_path.as_str()
                && opened_client_name(o, &clients, client, user) == client
        });
        let client_file = opened_entry
            .map(|o| o.local_file.clone())
            .unwrap_or_else(|| local.clone());
        let filter = msg
            .args()
            .iter()
            .position(|a| *a == b"-T".as_slice())
            .and_then(|index| msg.args().get(index + 1).copied())
            .map(|value| {
                String::from_utf8_lossy(value)
                    .split(',')
                    .map(str::trim)
                    .filter(|field| !field.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            });
        let wanted = |name: &str| {
            filter.as_ref().map_or(true, |patterns| {
                patterns.iter().any(|pattern| {
                    pattern == "*"
                        || pattern == name
                        || (pattern.ends_with('*')
                            && name.starts_with(&pattern[..pattern.len() - 1]))
                })
            })
        };
        let mut fields: Vec<(String, String)> = vec![
            ("depotFile".to_string(), depot_path.clone()),
            ("clientFile".to_string(), client_file.clone()),
            ("isMapped".to_string(), String::new()),
            ("headAction".to_string(), rec.head_action.clone()),
            ("headType".to_string(), rec.head_type.clone()),
            ("headTime".to_string(), rec.head_time.to_string()),
            ("headRev".to_string(), rec.head_rev.to_string()),
            ("headChange".to_string(), rec.head_change.to_string()),
            ("headModTime".to_string(), rec.head_mod_time.to_string()),
        ];
        if let Some(have_rev) =
            fstat_have_rev(&have, &have_rev, client, depot_path, rec.head_rev)
        {
            fields.push(("haveRev".to_string(), have_rev.to_string()));
        }
        // `fileSize`/`digest` are ForceCraft extensions in this server version;
        // keep the default output identical to the reference and require `-T`.
        if filter.is_some() && wanted("fileSize") {
            let (file_size, _) = fstat_size_and_digest(rec);
            fields.push(("fileSize".to_string(), file_size.to_string()));
        }
        if filter.is_some() && wanted("digest") {
            let (_, digest) = fstat_size_and_digest(rec);
            fields.push(("digest".to_string(), digest));
        }
        let open = opened_report(&opened, &clients, client, user, depot_path);
        if open.other_open > 0 {
            fields.push(("otherOpen".to_string(), open.other_open.to_string()));
        }
        if open.other_lock {
            fields.push(("otherLock".to_string(), "1".to_string()));
        }
        if let Some(o) = opened_entry {
            fields.push(("action".to_string(), o.action.clone()));
            fields.push((
                "change".to_string(),
                if o.change == 0 {
                    "default".to_string()
                } else {
                    format!("change {}", o.change)
                },
            ));
            fields.push((
                "type".to_string(),
                if o.file_type.is_empty() {
                    rec.head_type.clone()
                } else {
                    o.file_type.clone()
                },
            ));
            fields.push(("actionOwner".to_string(), user.to_string()));
            fields.push(("workRev".to_string(), rec.head_rev.to_string()));
        }
        if open.our_lock {
            fields.push(("ourLock".to_string(), "1".to_string()));
        }
        if show_attrs {
            if let Some(attrs) = attributes.get(depot_path) {
                for (name, value) in attrs {
                    let key = if opened_entry.is_some() {
                        format!("openattr-{}", name)
                    } else {
                        format!("attr-{}", name)
                    };
                    fields.push((key, value.clone()));
                }
            }
        }
        let mut m = Message::new();
        for (key, value) in fields {
            if wanted(&key) {
                m.put(key, value);
            }
        }
        m.put("func", "client-FstatInfo");
        send(stream, &m)?;
    }

    // Files opened for add/move and not yet submitted have no FileRecord yet.
    // Report their workspace metadata so properties/fstat work before commit.
    let existing: HashSet<String> = selected.iter().map(|(depot, _)| depot.clone()).collect();
    let mut extras: Vec<OpenedFile> = opened
        .values()
        .filter(|o| o.client.is_empty() || o.client == client)
        .filter(|o| !existing.contains(&o.depot_file))
        .filter(|o| {
            depot_matches(&pattern, &o.depot_file)
                || basename(&pattern) == basename(&o.depot_file)
                || basename(&pattern) == basename(&o.local_file)
        })
        .cloned()
        .collect();
    extras.sort_by(|a, b| a.depot_file.cmp(&b.depot_file));
    let extra_filter = msg
        .args()
        .iter()
        .position(|a| *a == b"-T".as_slice())
        .and_then(|index| msg.args().get(index + 1).copied())
        .map(|value| {
            String::from_utf8_lossy(value)
                .split(',')
                .map(str::trim)
                .filter(|field| !field.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        });
    let extra_wanted = |name: &str| {
        extra_filter.as_ref().map_or(true, |patterns| {
            patterns.iter().any(|pattern| {
                pattern == "*"
                    || pattern == name
                    || (pattern.ends_with('*')
                        && name.starts_with(&pattern[..pattern.len() - 1]))
            })
        })
    };
    for entry in extras {
        let depot_path = &entry.depot_file;
        if has_list_access(&state.read_ok(), user, depot_path) == false {
            continue;
        }
        let local = entry.local_file.clone();
        let want_size = extra_filter.is_some() && extra_wanted("fileSize");
        let want_digest = extra_filter.is_some() && extra_wanted("digest");
        let local_meta = if (want_size || want_digest) && allow_local_io {
            std::fs::metadata(&local)
                .ok()
                .filter(|meta| meta.len() <= 16 * 1024 * 1024)
                .and_then(|_| std::fs::read(&local).ok())
                .map(|data| (data.len(), md5_hex(&data)))
        } else {
            None
        };
        let report = opened_report(&opened, &clients, client, user, depot_path);
        let mut fields: Vec<(String, String)> = vec![
            ("depotFile".to_string(), depot_path.clone()),
            ("clientFile".to_string(), local.clone()),
            ("isMapped".to_string(), String::new()),
            ("action".to_string(), entry.action.clone()),
            (
                "change".to_string(),
                if entry.change == 0 {
                    "default".to_string()
                } else {
                    format!("change {}", entry.change)
                },
            ),
            (
                "type".to_string(),
                if entry.file_type.is_empty() {
                    "text".to_string()
                } else {
                    entry.file_type.clone()
                },
            ),
            ("actionOwner".to_string(), user.to_string()),
        ];
        if let Some((size, digest)) = local_meta {
            if want_size {
                fields.push(("fileSize".to_string(), size.to_string()));
            }
            if want_digest && !digest.is_empty() {
                fields.push(("digest".to_string(), digest));
            }
        }
        if report.other_open > 0 {
            fields.push(("otherOpen".to_string(), report.other_open.to_string()));
        }
        if report.other_lock {
            fields.push(("otherLock".to_string(), "1".to_string()));
        }
        if report.our_lock {
            fields.push(("ourLock".to_string(), "1".to_string()));
        }
        let mut m = Message::new();
        for (key, value) in fields {
            if extra_wanted(&key) {
                m.put(key, value);
            }
        }
        m.put("func", "client-FstatInfo");
        send(stream, &m)?;
    }
    send_release(stream)
}

fn send_changes(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    msg: &Message,
) -> std::io::Result<()> {
    let mut status_filter: Option<String> = None;
    let mut client_filter: Option<String> = None;
    let mut user_filter: Option<String> = None;
    let mut max = usize::MAX;
    let long = msg.args().iter().any(|a| *a == b"-l".as_slice());
    let args = msg.args();
    let mut file_patterns: Vec<String> = Vec::new();
    let mut fi = 0;
    while fi < args.len() {
        let a = String::from_utf8_lossy(args[fi]).into_owned();
        if a == "-s" || a == "-c" || a == "-u" || a == "-m" {
            fi += 2;
            continue;
        }
        if !a.starts_with('-') {
            file_patterns.push(a);
        }
        fi += 1;
    }
    let mut i = 0;
    while i < args.len() {
        let a = String::from_utf8_lossy(&args[i]).into_owned();
        let next = args.get(i + 1).map(|v| String::from_utf8_lossy(v).into_owned());
        match a.as_str() {
            "-s" => {
                status_filter = next.clone();
                i += 2;
            }
            "-c" => {
                client_filter = next.clone();
                i += 2;
            }
            "-u" => {
                user_filter = next.clone();
                i += 2;
            }
            "-m" => {
                if let Some(n) = next.as_deref().and_then(|v| v.parse::<usize>().ok()) {
                    max = n;
                }
                i += 2;
            }
            _ => i += 1,
        }
    }

    let mut list: Vec<ChangeRecord> = { state.read_ok().changes.values().cloned().collect() };
    list.retain(|c| {
        let status = if c.status.is_empty() { "submitted" } else { c.status.as_str() };
        let ok_status = match status_filter.as_deref() {
            Some("pending") => status == "pending",
            Some("shelved") => status == "shelved" || (status == "pending" && !c.shelved.is_empty()),
            Some("submitted") | None => status == "submitted",
            Some(other) => status == other,
        };
        let ok_client = client_filter.as_deref().map(|v| c.client == v).unwrap_or(true);
        let ok_user = user_filter.as_deref().map(|v| c.user == v).unwrap_or(true);
        let ok_files = file_patterns.is_empty()
            || file_patterns.iter().any(|p| {
                c.files
                    .iter()
                    .any(|f| depot_matches(p, f) || basename(p) == basename(f))
            });
        ok_status && ok_client && ok_user && ok_files
    });
    list.sort_by(|a, b| b.number.cmp(&a.number));
    list.truncate(max);

    for c in list {
        let change = format!("Change {}", c.number);
        let desc = if long {
            let body = c
                .description
                .lines()
                .map(|l| format!("\t{}", l))
                .collect::<Vec<_>>()
                .join("\n");
            format!("\n\n{}\n", body)
        } else if c.description.is_empty() {
            String::new()
        } else {
            format!(" '{}'", c.description)
        };
        let status = if c.status.is_empty() { "submitted" } else { c.status.as_str() };
        let date = fmt_date(c.time);
        if status == "submitted" {
            send_message_line(
                stream,
                "352327886",
                "%change% on %date% by %user%@%client%%description%",
                &[
                    ("change", &change),
                    ("date", &date),
                    ("user", &c.user),
                    ("client", &c.client),
                    ("description", &desc),
                ],
            )?;
        } else {
            send_message_line(
                stream,
                "352327887",
                "%change% on %date% by %user%@%client% *pending*%description%",
                &[
                    ("change", &change),
                    ("date", &date),
                    ("user", &c.user),
                    ("client", &c.client),
                    ("description", &desc),
                ],
            )?;
        }
    }
    send_release(stream)
}

fn send_change_form(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    num: Option<u32>,
    client: &str,
    user: &str,
) -> std::io::Result<()> {
    let header = |change: &str, date: &str, client: &str, user: &str, status: &str, desc: &str| {
        format!(
            "# A ForceCraft Change Specification.\n\
             #\n\
             #  Change:      The change number. 'new' on a new changelist.\n\
             #  Date:        The date this specification was last modified.\n\
             #  Client:      The client on which the changelist was created.\n\
             #  User:        The user who created the changelist.\n\
             #  Status:      Either 'pending' or 'submitted'.\n\
             #  Description: Comments about the changelist. Required.\n\
             #\n\
             Change:\t{change}\n\
             \n\
             Date:\t{date}\n\
             \n\
             Client:\t{client}\n\
             \n\
             User:\t{user}\n\
             \n\
             Status:\t{status}\n\
             \n\
             Description:\n\
             \t{desc}\n"
        )
    };

    let data = match num {
        Some(n) => {
            let rec = { state.read_ok().changes.get(&n).cloned() };
            match rec {
                Some(rec) => {
                    let status = if rec.status.is_empty() { "submitted" } else { &rec.status };
                    header(
                        &n.to_string(),
                        &fmt_date_time(rec.time),
                        &rec.client,
                        &rec.user,
                        status,
                        &rec.description,
                    )
                }
                None => {
                    send_message_line(
                        stream,
                        "822220069",
                        "Change %change% unknown.",
                        &[("change", &n.to_string())],
                    )?;
                    return send_release(stream);
                }
            }
        }
        None => header("new", "", client, user, "new", "<enter description here>"),
    };

    let mut data = data;
    // New and pending changelists list their open files; a submitted change
    // spec does not (the reference only shows them through describe/filelog).
    let mut files_for: Option<u32> = None;
    match num {
        None => files_for = Some(0),
        Some(n) => {
            let st = state.read_ok();
            if st
                .changes
                .get(&n)
                .map(|rec| rec.status == "pending" || rec.status == "shelved")
                .unwrap_or(false)
            {
                files_for = Some(n);
            }
        }
    }
    if let Some(change_key) = files_for {
        let st = state.read_ok();
        let mut files: Vec<(String, String)> = st
            .opened
            .iter()
            .filter(|(_, open)| open.change == change_key)
            .filter(|(_, open)| open.client.is_empty() || open.client == client)
            .map(|(_, open)| (open.depot_file.clone(), open.action.clone()))
            .collect();
        if files.is_empty() && change_key != 0 {
            if let Some(rec) = st.changes.get(&change_key) {
                for depot in &rec.files {
                    let action = st
                        .files
                        .get(depot)
                        .and_then(|file| {
                            file.revisions
                                .iter()
                                .find(|revision| revision.change == change_key)
                                .map(|revision| revision.action.clone())
                        })
                        .unwrap_or_else(|| "edit".to_string());
                    files.push((depot.clone(), action));
                }
            }
        }
        files.sort();
        files.dedup();
        if !files.is_empty() {
            data.push_str("\nFiles:\n");
            for (depot, action) in files {
                data.push_str(&format!("\t{depot}\t# {action}\n"));
            }
            data.push('\n');
        }
    }

    let mut m = Message::new();
    m.put("data", data).put("func", "client-OutputData");
    send(stream, &m)?;
    send_release(stream)
}

/// Extract a numeric argument (changelist number) from a command line.
fn change_number_arg(args: &[&[u8]]) -> Option<u32> {
    args.iter()
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .find_map(|a| a.parse::<u32>().ok())
}

/// Replace (or insert) a single-line field in a spec.
fn set_spec_field(spec: &str, key: &str, value: &str) -> String {
    let prefix = format!("{}:", key);
    let mut lines: Vec<String> = Vec::new();
    let mut found = false;
    let mut insert_at = None;
    for line in spec.lines() {
        if line.trim_start().starts_with(&prefix) {
            lines.push(format!("{}:\t{}", key, value));
            found = true;
        } else {
            if insert_at.is_none() && line.trim_start().starts_with("View:") {
                insert_at = Some(lines.len());
            }
            lines.push(line.to_string());
        }
    }
    if !found {
        let new_line = format!("{}:\t{}", key, value);
        match insert_at {
            Some(i) => lines.insert(i, new_line),
            None => lines.push(new_line),
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Insert a missing single-line field immediately after `after`, preserving the
/// blank-line layout used by the reference client spec.
fn insert_spec_field_after(spec: &str, after: &str, key: &str, value: &str) -> String {
    if spec_field(spec, key).is_some() {
        return set_spec_field(spec, key, value);
    }
    let mut lines: Vec<String> = spec.lines().map(str::to_string).collect();
    let prefix = format!("{}:", after);
    let position = lines.iter().position(|line| line.trim_start().starts_with(&prefix));
    match position {
        Some(index) => {
            let mut insert_at = index + 1;
            if lines.get(insert_at).map_or(false, |line| line.trim().is_empty()) {
                insert_at += 1;
            }
            lines.insert(insert_at, format!("{}:\t{}", key, value));
            lines.insert(insert_at + 1, String::new());
            let mut out = lines.join("\n");
            out.push('\n');
            out
        }
        None => set_spec_field(spec, key, value),
    }
}

/// Read a single-line spec field, e.g. `Description: hello`.
fn spec_field(data: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}:");
    let mut lines = data.lines();
    while let Some(line) = lines.next() {
        if let Some(rest) = line.strip_prefix(&prefix) {
            let first = rest.trim();
            if !first.is_empty() {
                return Some(first.to_string());
            }
            // Multi-line value: gather indented continuation lines.
            let mut parts = Vec::new();
            for next in lines.by_ref() {
                if next.starts_with('\t') || next.starts_with("    ") {
                    parts.push(next.trim().to_string());
                } else if next.trim().is_empty() {
                    continue;
                } else {
                    break;
                }
            }
            return Some(parts.join("\n"));
        }
    }
    None
}

fn send_output_text(stream: &mut impl Write, text: &str) -> std::io::Result<()> {
    const TEXT_CHUNK: usize = 64 * 1024;
    if text.is_empty() {
        let mut m = Message::new();
        m.put("data", "").put("func", "client-OutputText");
        return send(stream, &m);
    }
    let bytes = text.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() {
        let mut end = (start + TEXT_CHUNK).min(bytes.len());
        // Never split a UTF-8 code point across frames.
        while end < bytes.len() && (bytes[end] & 0xC0) == 0x80 {
            end -= 1;
        }
        let mut m = Message::new();
        m.put("data", &bytes[start..end])
            .put("func", "client-OutputText");
        send(stream, &m)?;
        start = end;
    }
    Ok(())
}

/// Send a raw file-content chunk. The official client expects binary revisions
/// through `client-OutputBinary`; routing them through `OutputText` would
/// force a lossy UTF-8 conversion. The final empty chunk carries `commit`.
fn send_output_binary(
    stream: &mut impl Write,
    data: &[u8],
    commit: bool,
) -> std::io::Result<()> {
    let mut m = Message::new();
    m.put("data", data.to_vec());
    if commit {
        m.put("commit", b"".to_vec());
    }
    m.put("func", "client-OutputBinary");
    send(stream, &m)
}

/// Field definitions for `p4 spec -o <name>`.
fn spec_fields(name: &str) -> &'static str {
    match name {
        "client" => "\t301 Client word 32 key\n\t302 Update date 20 always\n\t303 Access date 20 always\n\t304 Owner word 32 optional\n\t305 Host word 32 optional\n\t306 Description text 128 optional\n\t307 Root line 64 required\n\t308 AltRoots llist 64 optional\n\t309 Options line 64 optional\n\t313 SubmitOptions select 25 optional\n\t310 LineEnd select 12 optional\n\t314 Stream line 64 optional\n\t316 StreamAtChange line 64 optional\n\t315 ServerID line 64 always\n\t318 Type select 10 optional\n\t319 Backup select 10 optional\n\t311 View wlist 64 optional\n\t317 ChangeView llist 64 optional\n\t320 LimitView llist 64 optional\n",
        "depot" => "\t251 Depot word 32 key\n\t252 Owner word 32 optional\n\t253 Date date 20 always\n\t254 Description text 128 optional\n\t255 Type word 10 required\n\t256 Address word 64 optional\n\t258 Suffix word 64 optional\n\t260 StreamDepth word 64 optional\n\t257 Map word 64 required\n\t259 SpecMap wlist 64 optional\n",
        "branch" => "\t301 Branch word 32 key\n\t302 Update date 20 always\n\t303 Access date 20 always\n\t304 Owner word 32 optional\n\t306 Description text 128 optional\n\t309 Options line 32 optional\n\t311 View wlist 64 optional\n",
        "label" => "\t301 Label word 32 key\n\t302 Update date 20 always\n\t303 Access date 20 always\n\t304 Owner word 32 optional\n\t306 Description text 128 optional\n\t309 Options line 64 optional\n\t312 Revision word 64 optional\n\t315 ServerID line 64 always\n\t311 View wlist 64 optional\n",
        "group" => "\t401 Group word 32 key\n\t415 Description text 0 optional\n\t402 MaxResults word 12 optional\n\t403 MaxScanRows word 12 optional\n\t407 MaxLockTime word 12 optional\n\t413 MaxOpenFiles word 12 optional\n\t416 MaxMemory word 12 optional\n\t406 Timeout word 12 optional\n\t417 IdleTimeout word 12 optional\n\t409 PasswordTimeout word 12 optional\n\t410 LdapConfig line 128 optional\n\t411 LdapSearchQuery line 128 optional\n\t412 LdapUserAttribute line 128 optional\n\t414 LdapUserDNAttribute line 128 optional\n\t404 Subgroups wlist 32 default\n\t408 Owners wlist 32 default\n\t405 Users wlist 32 default\n",
        "user" => "\t651 User word 32 key\n\t659 Type word 10 always\n\t652 Email word 32 required\n\t653 Update date 20 always\n\t654 Access date 20 always\n\t655 FullName line 32 required\n\t656 JobView line 64 optional\n\t657 Password word 32 optional\n\t662 AuthMethod word 10 optional\n\t658 Reviews wlist 64 optional\n",
        "job" => "\t101 Job word 32 required\n\t102 Status select 10 required\n\t103 User word 32 required\n\t104 Date date 20 always\n\t105 Description text 0 required\n",
        "stream" => "\t701 Stream word 64 key\n\t705 Update date 20 always\n\t706 Access date 20 always\n\t704 Owner word 32 optional\n\t703 Name line 32 required\n\t702 Parent word 64 required\n\t708 Type select 32 required\n\t709 Description text 128 optional\n\t707 Options line 64 optional\n\t715 ParentView word 0 required\n\t716 Components wlist 64 optional\n\t710 Paths wlist 64 required\n\t711 Remapped wlist 64 optional\n\t712 Ignored wlist 64 optional\n\t713 View wlist 64 optional\n\t714 ChangeView llist 64 always\n",
        "protect" => "\t502 SubPath word 64 always\n\t503 Update date 20 always\n\t501 Protections wlist 64 empty\n",
        "server" => "\t751 ServerID word 32 key\n\t752 Type word 32 required\n\t753 Name line 32 optional\n\t754 Address line 32 optional\n\t755 ExternalAddress line 32 optional\n\t756 Services word 128 required\n\t764 Options line 32 optional\n\t765 ReplicatingFrom line 32 optional\n\t757 Description text 128 optional\n\t761 User line 64 optional\n\t763 AllowedAddresses wlist 64 optional\n\t766 UpdateCachedRepos wlist 64 optional\n\t758 ClientDataFilter wlist 64 optional\n\t759 RevisionDataFilter wlist 64 optional\n\t760 ArchiveDataFilter wlist 64 optional\n\t762 DistributedConfig text 128 optional\n",
        "spec" => "\t351 Fields wlist 0 required\n\t352 Words wlist 0 optional\n\t353 Formats wlist 0 optional\n\t354 Values wlist 0 optional\n\t355 Presets wlist 0 optional\n\t362 Openable wlist 0 optional\n\t361 Maxwords wlist 0 optional\n\t356 Comments text 0 optional\n",
        _ => "",
    }
}

/// Run configured change-submit triggers. Returns the failing trigger and result.
fn run_triggers(
    state: &Arc<RwLock<State>>,
    change: u32,
    user: &str,
    client: &str,
    files: &[String],
    wanted: &str,
) -> Result<(), (String, String)> {
    let table = { state.read_ok().triggers.clone() };
    if table.trim().is_empty() {
        return Ok(());
    }
    for line in table.lines() {
        let mut parts = line.splitn(4, char::is_whitespace);
        let Some(name) = parts.next() else { continue };
        let Some(kind) = parts.next() else { continue };
        let Some(path) = parts.next() else { continue };
        let Some(command) = parts.next() else { continue };
        if kind != wanted {
            continue;
        }
        if !files.iter().any(|f| depot_matches(path, f)) {
            continue;
        }
        let cmd = command
            .trim()
            .trim_matches('"')
            .replace("%changelist%", &change.to_string())
            .replace("%user%", &shell_quote(user))
            .replace("%client%", &shell_quote(client))
            .replace(
                "%depotFile%",
                &shell_quote(files.first().map(|s| s.as_str()).unwrap_or("")),
            );
        let shell = if cfg!(windows) { "sh" } else { "/bin/sh" };
        let output = std::process::Command::new(shell)
            .arg("-c")
            .arg(&cmd)
            .env("P4USER", user)
            .env("FCCUSER", user)
            .env("P4CLIENT", client)
            .env("FCCCLIENT", client)
            .env("P4CHANGE", change.to_string())
            .env("FCCHANGE", change.to_string())
            .output();
        match output {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let result = if stderr.is_empty() { "no error message".to_string() } else { stderr };
                return Err((name.to_string(), result));
            }
            Err(e) => return Err((name.to_string(), e.to_string())),
        }
    }
    Ok(())
}

/// Send a spec form as `client-OutputData`, then the terminator.
fn send_spec(stream: &mut impl Write, data: &str) -> std::io::Result<()> {
    let canonical = spec_help::canonicalize(data);
    let data = canonical.as_deref().unwrap_or(data);
    let mut m = Message::new();
    m.put("data", data).put("func", "client-OutputData");
    send(stream, &m)?;
    send_release(stream)
}

fn send_describe(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    root: &str,
    num: Option<u32>,
    msg: &Message,
    user: &str,
) -> std::io::Result<()> {
    let Some(num) = num else {
        return send_release(stream);
    };
    let rec = { state.read_ok().changes.get(&num).cloned() };
    let Some(rec) = rec else {
        send_message_line(
            stream,
            "554768749",
            "[%argc% - no|No] such changelist.",
            &[("argc", &num.to_string())],
        )?;
        return send_release(stream);
    };
    let header = format!(
        "Change {} by {}@{} on {}\n\n\t{}\n\n",
        rec.number,
        rec.user,
        rec.client,
        fmt_date_time(rec.time),
        rec.description
    );
    send_output_text(stream, &header)?;
    let (jobs, fixes) = {
        let st = state.read_ok();
        (st.jobs.clone(), st.fixes.clone())
    };
    let mut fixed_jobs: Vec<(String, String)> = Vec::new();
    for (job, list) in &fixes {
        if list.iter().any(|f| f.change == num) {
            if let Some(j) = jobs.get(job) {
                fixed_jobs.push((job.clone(), j.status.clone()));
            }
        }
    }
    if !fixed_jobs.is_empty() {
        fixed_jobs.sort();
        send_output_text(stream, "Jobs fixed ...\n\n")?;
        for (job, status) in &fixed_jobs {
            if let Some(j) = jobs.get(job) {
                send_output_text(
                    stream,
                    &format!(
                        "{} on {} by {} *{}*\n\n\t{}\n\n",
                        j.name,
                        fmt_date(j.time),
                        j.user,
                        status,
                        j.description
                    ),
                )?;
            }
        }
    }
    send_output_text(stream, "Affected files ...\n\n")?;
    let files = {
        let st = state.read_ok();
        rec.files
            .iter()
            .filter_map(|depot| {
                st.files
                    .get(depot)
                    .map(|record| (depot.clone(), record.without_content()))
            })
            .collect::<HashMap<String, FileRecord>>()
    };
    let mut affected = rec.files.clone();
    affected.sort();
    for depot in &affected {
        let listed = {
            let st = state.read_ok();
            has_list_access(&st, &user, depot)
        };
        if !listed {
            continue;
        }
        if let Some(f) = files.get(depot) {
            let (rev_number, action) = f
                .revisions
                .iter()
                .find(|revision| revision.change == num)
                .map(|revision| (revision.rev, revision.action.as_str()))
                .unwrap_or((f.head_rev, f.head_action.as_str()));
            let rev = format!("#{}", rev_number);
            send_message_line(
                stream,
                "318839001",
                "%depotFile%%depotRev% %action%",
                &[("depotFile", depot), ("depotRev", &rev), ("action", action)],
            )?;
        }
    }
    let args: Vec<String> = msg
        .args()
        .iter()
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    let show_diff = args.iter().any(|a| a.starts_with("-d") && a != "-ds");
    let short = args.iter().any(|a| a == "-s");
    let show_summary = args.iter().any(|a| a == "-ds");
    if !short {
        send_output_text(stream, "\nDifferences ...\n")?;
    }
    let files = {
        let st = state.read_ok();
        affected
            .iter()
            .filter_map(|depot| {
                st.files
                    .get(depot)
                    .map(|record| (depot.clone(), record.without_content()))
            })
            .collect::<HashMap<String, FileRecord>>()
    };
    for depot in &affected {
        if short {
            break;
        }
        let readable = {
            let st = state.read_ok();
            has_read_access(&st, &user, depot)
        };
        if !readable {
            continue;
        }
        let Some(f) = files.get(depot) else { continue };
        let Some(cur) = f.revisions.iter().find(|r| r.change == num) else { continue };
        if cur.action == "add" || cur.action == "branch" || cur.action == "move/add" {
            continue;
        }
        let prev = f.revisions.iter().find(|r| r.rev + 1 == cur.rev);
        let binary = f.head_type.starts_with("binary");
        send_output_text(stream, &format!("\n==== {}#{} ({}) ====\n\n", depot, cur.rev, f.head_type))?;
        if !show_summary && !show_diff {
            continue;
        }
        let old = match prev {
            Some(r) => load_text_content(root, &r.content, r.content_size, &r.content_id, binary),
            None => Some(String::new()),
        };
        let new = load_text_content(
            root,
            &cur.content,
            cur.content_size,
            &cur.content_id,
            binary,
        );
        let (Some(old), Some(new)) = (old, new) else {
            send_output_text(stream, "Binary file - no diff.\n")?;
            continue;
        };
        if show_summary {
            let (add_chunks, add_lines, del_chunks, del_lines, chg_chunks, chg_old, chg_new) =
                diff_summary_counts(&old, &new);
            send_output_text(
                stream,
                &format!(
                    "add {add_chunks} chunks {add_lines} lines\ndeleted {del_chunks} chunks {del_lines} lines\nchanged {chg_chunks} chunks {chg_old} / {chg_new} lines\n"
                ),
            )?;
        } else if show_diff {
            send_output_text(stream, &unified_diff(&old, &new))?;
        }
    }
    if short {
        send_output_text(stream, "\n")?;
    }
    send_output_text(stream, "")?;
    send_release(stream)
}

fn split_rev(p: &str) -> (&str, Option<u32>) {
    if let Some((path, rev)) = p.rsplit_once('#') {
        if let Ok(n) = rev.parse::<u32>() {
            return (path, Some(n));
        }
    }
    (p, None)
}

/// Numeric wire filetype used by client-OpenFile: reference p4d sends 001 for
/// text and 101 for binary. Unknown kinds fall back to text.
fn wire_file_type(_kind: &str) -> &'static str {
    "000"
}

const TRANSFER_CHUNK: usize = 64 * 1024;

fn send_file_chunks(stream: &mut impl Write, handle: &str, data: &[u8]) -> std::io::Result<()> {
    if data.is_empty() {
        return send_file_chunk(stream, handle, data);
    }
    for chunk in data.chunks(TRANSFER_CHUNK) {
        send_file_chunk(stream, handle, chunk)?;
    }
    Ok(())
}

/// Stream a blob file in bounded chunks. No full-body allocation is made.
fn send_file_chunks_from_blob(
    stream: &mut impl Write,
    handle: &str,
    root: &str,
    content_id: &str,
) -> std::io::Result<()> {
    let Some(path) = blob_path(root, content_id) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid blob id",
        ));
    };
    let mut file = File::open(path)?;
    let mut buffer = vec![0u8; TRANSFER_CHUNK];
    let mut sent = false;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        send_file_chunk(stream, handle, &buffer[..read])?;
        sent = true;
    }
    if !sent {
        send_file_chunk(stream, handle, &[])?;
    }
    Ok(())
}

/// Send a body through `client-WriteFile`, reopening the blob when the body is
/// lazy. Small/in-memory bodies keep the existing chunking behaviour.
/// Send a resolved source revision to the client as a normal file download.
/// Used when the server cannot touch a remote workspace but the client has
/// advertised `resolveCallback=1`.
fn send_resolve_download(
    stream: &mut impl Write,
    root: &str,
    local: &str,
    content: &[u8],
    content_id: &str,
    size: u64,
    digest: &str,
    file_type: &str,
) -> std::io::Result<()> {
    let mut open = Message::new();
    open.put("path", local)
        .put("perms", "rw")
        .put("type", wire_file_type(file_type))
        .put("serverSize", size.to_string())
        .put("fileSize", size.to_string())
        .put("digest", digest)
        .put("resolveAck", "1")
        .put("handle", "resolve")
        .put("func", "client-OpenFile");
    send(stream, &open)?;
    send_content_file_chunks(stream, "resolve", root, content, content_id)?;
    let mut close = Message::new();
    close
        .put("data", "")
        .put("commit", "")
        .put("handle", "resolve")
        .put("func", "client-CloseFile");
    send(stream, &close)
}

fn send_content_file_chunks(
    stream: &mut impl Write,
    handle: &str,
    root: &str,
    content: &[u8],
    content_id: &str,
) -> std::io::Result<()> {
    if content_streams_from_blob(content, content_id) {
        send_file_chunks_from_blob(stream, handle, root, content_id)
    } else {
        send_file_chunks(stream, handle, content)
    }
}

fn send_diff_chunks(stream: &mut impl Write, handle: &str, data: &[u8]) -> std::io::Result<()> {
    if data.is_empty() {
        return send_diff_chunk(stream, handle, data);
    }
    for chunk in data.chunks(TRANSFER_CHUNK) {
        send_diff_chunk(stream, handle, chunk)?;
    }
    Ok(())
}

fn send_diff_chunks_from_blob(
    stream: &mut impl Write,
    handle: &str,
    root: &str,
    content_id: &str,
) -> std::io::Result<()> {
    let Some(path) = blob_path(root, content_id) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid blob id",
        ));
    };
    let mut file = File::open(path)?;
    let mut buffer = vec![0u8; TRANSFER_CHUNK];
    let mut sent = false;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        send_diff_chunk(stream, handle, &buffer[..read])?;
        sent = true;
    }
    if !sent {
        send_diff_chunk(stream, handle, &[])?;
    }
    Ok(())
}

fn send_diff_chunk(stream: &mut impl Write, handle: &str, data: &[u8]) -> std::io::Result<()> {
    let mut m = Message::new();
    m.put("data", data.to_vec())
        .put("handle", handle)
        .put("func", "client-WriteDiff");
    send(stream, &m)
}

fn send_file_chunk(stream: &mut impl Write, handle: &str, data: &[u8]) -> std::io::Result<()> {
    let mut m = Message::new();
    m.put("data", data.to_vec())
        .put("handle", handle)
        .put("func", "client-WriteFile");
    send(stream, &m)
}

fn send_output_binary_chunked(stream: &mut impl Write, data: &[u8]) -> std::io::Result<()> {
    if data.is_empty() {
        return send_output_binary(stream, &[], true);
    }
    let chunks: Vec<&[u8]> = data.chunks(TRANSFER_CHUNK).collect();
    let last = chunks.len().saturating_sub(1);
    for (index, chunk) in chunks.into_iter().enumerate() {
        send_output_binary(stream, chunk, index == last)?;
    }
    Ok(())
}

/// Stream a binary revision from its blob in 64 KiB `client-OutputBinary`
/// frames. Read-ahead marks exactly the final chunk with `commit`.
fn send_output_binary_from_blob(
    stream: &mut impl Write,
    root: &str,
    content_id: &str,
) -> std::io::Result<()> {
    let Some(path) = blob_path(root, content_id) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid blob id",
        ));
    };
    let mut file = File::open(path)?;
    let mut current = vec![0u8; TRANSFER_CHUNK];
    let mut next = vec![0u8; TRANSFER_CHUNK];
    let mut read = file.read(&mut current)?;
    if read == 0 {
        return send_output_binary(stream, &[], true);
    }
    loop {
        let following = file.read(&mut next)?;
        if following == 0 {
            send_output_binary(stream, &current[..read], true)?;
            break;
        }
        send_output_binary(stream, &current[..read], false)?;
        std::mem::swap(&mut current, &mut next);
        read = following;
    }
    Ok(())
}


fn send_print(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    root: &str,
    user: &str,
    msg: &Message,
) -> std::io::Result<()> {
    let args: Vec<String> = msg
        .args()
        .iter()
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    let quiet = args.iter().any(|a| a == "-q");
    let all_revs = args.iter().any(|a| a == "-a");
    let patterns: Vec<String> = args.into_iter().filter(|a| !a.starts_with('-')).collect();
    let labels_only = !patterns.is_empty() && patterns.iter().all(|p| p.starts_with('@'));
    // All revisions, an explicit `#rev` or a label need the history rows. A
    // bare head print reconstructs the head from the record fields instead.
    let needs_history = all_revs
        || labels_only
        || patterns
            .iter()
            .any(|p| !p.starts_with('@') && split_rev(p).1.is_some());
    // The store already carries full histories, so a store-backed request does
    // not need to hydrate lazy in-memory records first.
    let store_map = print_store_files(state, root, &patterns, labels_only, metadata_store_reads());
    if needs_history && store_map.is_none() {
        let mut targets: Vec<String> = Vec::new();
        {
            let st = state.read_ok();
            if patterns.is_empty() && all_revs {
                targets.extend(st.files.keys().cloned());
            }
            for p in &patterns {
                if let Some(name) = p.strip_prefix('@') {
                    if let Some(map) = st.label_revs.get(name) {
                        targets.extend(map.keys().cloned());
                    } else if let Some(list) = st.labels.get(name) {
                        targets.extend(list.iter().cloned());
                    }
                } else if all_revs || split_rev(p).1.is_some() {
                    let (path, _) = split_rev(p);
                    targets.extend(
                        st.files
                            .keys()
                            .filter(|depot| {
                                depot_matches(path, depot)
                                    || basename(path) == basename(depot)
                                    || path == depot.as_str()
                            })
                            .cloned(),
                    );
                }
            }
        }
        targets.sort();
        targets.dedup();
        hydrate_histories(state, root, &targets);
    }
    let (files, archives, attributes) = {
        let st = state.read_ok();
        let files: HashMap<String, FileRecord> = match store_map {
            Some(files) => files,
            None => st
                .files
                .iter()
                .filter(|(depot, _)| {
                    labels_only
                        || patterns.is_empty()
                        || patterns.iter().any(|p| {
                            let (path, _) = split_rev(p);
                            depot_matches(path, depot)
                                || basename(path) == basename(depot)
                                || path == depot.as_str()
                        })
                })
                .map(|(depot, record)| (depot.clone(), record.without_content()))
                .collect(),
        };
        (files, st.archives.clone(), st.attributes.clone())
    };
    let trait_name = flag_value(&msg.args(), "-T").unwrap_or_default();
    let mut selected: Vec<(String, FileRecord, Option<u32>)> = Vec::new();
    let mut label_error = false;
    if !patterns.is_empty() && patterns.iter().all(|p| p.starts_with('@')) {
        let (label_revs, labels): (HashMap<String, HashMap<String, u32>>, HashMap<String, Vec<String>>) = {
            let st = state.read_ok();
            (st.label_revs.clone_inner(), st.labels.clone_inner())
        };
        for pat in &patterns {
            let name = &pat[1..];
            let known = label_revs.contains_key(name) || labels.contains_key(name);
            if !known {
                send_message_line(stream, "822351973", "Invalid changelist/client/label/date '@%arg%'.", &[("arg", name)])?;
                label_error = true;
                continue;
            }
            let revs: Vec<(String, u32)> = match label_revs.get(name) {
                Some(m) => m.iter().map(|(k, v)| (k.clone(), *v)).collect(),
                None => labels
                    .get(name)
                    .map(|list| list.iter().map(|d| (d.clone(), files.get(d).map(|r| r.head_rev).unwrap_or(1))).collect())
                    .unwrap_or_default(),
            };
            for (depot, rev) in revs {
                if let Some(rec) = files.get(&depot) {
                    selected.push((depot, rec.clone(), Some(rev)));
                }
            }
        }
    } else if patterns.is_empty() {
        selected = files.into_iter().map(|(d, r)| (d, r, None)).collect();
    } else {
        for p in &patterns {
            let (path, rev) = split_rev(p);
            for (depot, rec) in &files {
                if depot_matches(path, depot) || basename(path) == basename(depot) || path == depot {
                    selected.push((depot.clone(), rec.clone(), rev));
                }
            }
        }
    }
    selected.sort_by(|a, b| (a.0.as_str(), a.2).cmp(&(b.0.as_str(), b.2)));
    selected.dedup_by(|a, b| a.0 == b.0 && a.2 == b.2);
    let had_match = !selected.is_empty();
    let mut denied: Vec<String> = Vec::new();
    selected.retain(|(depot, _, _)| {
        let st = state.read_ok();
        if has_read_access(&st, user, depot) {
            true
        } else {
            denied.push(depot.clone());
            false
        }
    });
    for depot in &denied {
        send_message_line(
            stream,
            "554768753",
            "[%argc% - no|No] permission for operation on file(s).",
            &[("argc", depot)],
        )?;
    }
    if selected.is_empty() {
        if label_error || had_match {
            return send_release(stream);
        }
        let path = patterns.first().cloned().unwrap_or_default();
        send_message_line(stream, "554768759", "%path% - no such file(s).", &[("path", &path)])?;
        return send_release(stream);
    }
    for (depot, rec, want_rev) in selected {
        let mut revisions: Vec<Revision> = if all_revs {
            rec.revisions.clone()
        } else {
            let revision = match want_rev {
                Some(r) => rec
                    .revisions
                    .iter()
                    .find(|rv| rv.rev == r)
                    .cloned()
                    .or_else(|| {
                        (rec.history_lazy && r == rec.head_rev).then(|| rec.head_revision())
                    }),
                None => rec
                    .revisions
                    .iter()
                    .find(|rv| rv.rev == rec.head_rev)
                    .cloned()
                    .or_else(|| rec.history_lazy.then(|| rec.head_revision())),
            };
            match revision {
                Some(r) => vec![r],
                None => {
                    send_message_line(stream, "554768759", "%path% - no such file(s).", &[("path", &depot)])?;
                    continue;
                }
            }
        };
        if all_revs {
            revisions.sort_by(|a, b| b.rev.cmp(&a.rev));
        }
        for revision in revisions {
        let rev = format!("#{}", revision.rev);
        let is_head = revision.rev == rec.head_rev;
        let action = if is_head { rec.head_action.clone() } else { revision.action.clone() };
        let change_no = if is_head { rec.head_change } else { revision.change };
        let change = format!("change {}", change_no);
        if !trait_name.is_empty() {
            send_message_line(
                stream,
                "369118356",
                "%depotFile%%depotRev% - %action% %change% (%type%) %trait%",
                &[
                    ("depotFile", &depot),
                    ("depotRev", &rev),
                    ("action", &action),
                    ("change", &change),
                    ("type", &rec.head_type),
                    ("trait", &trait_name),
                ],
            )?;
            let value = attributes
                .get(&depot)
                .and_then(|m| m.get(&trait_name))
                .cloned()
                .unwrap_or_default();
            send_output_text(stream, &value)?;
            send_output_text(stream, "")?;
            continue;
        }
        if !quiet {
            send_message_line(
                stream,
                "352327915",
                "%depotFile%%depotRev% - %action% %change% (%type%)",
                &[
                    ("depotFile", &depot),
                    ("depotRev", &rev),
                    ("action", &action),
                    ("change", &change),
                    ("type", &rec.head_type),
                ],
            )?;
        }
        let archived = archives
            .iter()
            .any(|e| e.depot == depot && e.rev == revision.rev);
        let binary = rec.head_type.starts_with("binary");
        if !archived {
            if binary {
                if content_streams_from_blob(&revision.content, &revision.content_id) {
                    send_output_binary_from_blob(stream, root, &revision.content_id)?;
                } else {
                    send_output_binary_chunked(stream, &revision.content)?;
                }
            } else if !revision.content.is_empty() || revision.content_id.is_empty() {
                send_output_text(stream, &String::from_utf8_lossy(&revision.content))?;
            } else if revision.content_size > max_text_materialize() {
                send_message_line(
                    stream,
                    "819997160",
                    "%depotFile%%depotRev% is too large to print as text (%size% bytes); sync it or print a binary revision.",
                    &[
                        ("depotFile", &depot),
                        ("depotRev", &rev),
                        ("size", &revision.content_size.to_string()),
                    ],
                )?;
            } else {
                // Large text is rare and the text output path needs a string.
                // Documented exception: this is the only print path that loads
                // a lazy body into memory.
                match read_blob(root, &revision.content_id) {
                    Ok(data) => send_output_text(stream, &String::from_utf8_lossy(&data))?,
                    Err(error) => {
                        eprintln!(
                            "forcecraft: cannot print blob {}: {error}",
                            revision.content_id
                        );
                        send_output_text(stream, "")?;
                    }
                }
            }
        }
        if !binary {
            send_output_text(stream, "")?;
        }
        }
    }
    send_release(stream)
}

fn send_filelog(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    root: &str,
    pattern: &str,
    msg: &Message,
    user: &str,
) -> std::io::Result<()> {
    let limit = flag_value(&msg.args(), "-m")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(usize::MAX);
    let selected = if metadata_store_reads() {
        store_access_filtered(state, root, user, std::slice::from_ref(&pattern.to_string()), false)
    } else {
        None
    };
    let (mut selected, changes) = match selected {
        Some(records) => (records, state.read_ok().changes.clone()),
        None => {
            let depots: Vec<String> = {
                let st = state.read_ok();
                st.files
                    .keys()
                    .filter(|depot| {
                        depot_matches(pattern, depot) || basename(pattern) == basename(depot)
                    })
                    .filter(|depot| has_list_access(&st, user, depot))
                    .cloned()
                    .collect()
            };
            hydrate_histories(state, root, &depots);
            let st = state.read_ok();
            let selected: Vec<(String, FileRecord)> = st
                .files
                .iter()
                .filter(|(depot, _)| {
                    depot_matches(pattern, depot) || basename(pattern) == basename(depot)
                })
                .filter(|(depot, _)| has_list_access(&st, user, depot))
                .map(|(depot, record)| (depot.clone(), record.without_content()))
                .collect();
            (selected, st.changes.clone())
        }
    };
    selected.sort_by(|a, b| a.0.cmp(&b.0));
    if selected.is_empty() {
        send_message_line(stream, "822220069", "%path% - no such file(s).", &[("path", pattern)])?;
        return send_release(stream);
    }
    for (depot, rec) in selected {
        send_message_line(stream, "285219047", "%depotFile%", &[("depotFile", &depot)])?;
        for rev in rec.revisions.iter().rev().take(limit) {
            let depot_rev = format!("#{}", rev.rev);
            let change = format!("change {}", rev.change);
            let date = fmt_date(rev.time);
            let (cu, cc, cdesc) = match changes.get(&rev.change) {
                Some(c) => (c.user.clone(), c.client.clone(), format!(" '{}'", c.description)),
                None => (String::new(), String::new(), String::new()),
            };
            send_message_line(
                stream,
                "402725097",
                "%depotRev% %change% %action% on %date% by %user%@%client% (%type%)%description%",
                &[
                    ("depotRev", &depot_rev),
                    ("change", &change),
                    ("action", &rev.action),
                    ("date", &date),
                    ("user", &cu),
                    ("client", &cc),
                    ("type", rec.head_type.as_str()),
                    ("description", &cdesc),
                ],
            )?;
        }
    }
    send_release(stream)
}

fn send_annotate(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    root: &str,
    pattern: &str,
    user: &str,
) -> std::io::Result<()> {
    hydrate_histories(state, root, &[pattern.to_string()]);
    let rec = {
        let st = state.read_ok();
        st.files
            .get(pattern)
            .map(|record| record.without_content())
    };
    let Some(rec) = rec else {
        send_message_line(stream, "822220069", "%path% - no such file(s).", &[("path", pattern)])?;
        return send_release(stream);
    };
    let allowed = {
        let st = state.read_ok();
        has_read_access(&st, user, pattern)
    };
    if !allowed {
        send_message_line(stream, "822220069", "%path% - no such file(s).", &[("path", pattern)])?;
        return send_release(stream);
    }
    let rev = format!("#{}", rec.head_rev);
    let change = format!("change {}", rec.head_change);
    send_message_line(
        stream,
        "352327915",
        "%depotFile%%depotRev% - %action% %change% (%type%)",
        &[
            ("depotFile", pattern),
            ("depotRev", &rev),
            ("action", &rec.head_action),
            ("change", &change),
            ("type", &rec.head_type),
        ],
    )?;
    let mut revisions = rec.revisions.clone();
    revisions.sort_by_key(|revision| revision.rev);
    let binary = rec.head_type.starts_with("binary");
    let mut attribution: Vec<u32> = Vec::new();
    let mut previous: Vec<String> = Vec::new();
    for revision in &revisions {
        let Some(text) = load_text_content(
            root,
            &revision.content,
            revision.content_size,
            &revision.content_id,
            binary,
        ) else {
            send_output_text(stream, "Binary file - no annotate.\n")?;
            return send_release(stream);
        };
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        if attribution.is_empty() {
            attribution = vec![revision.rev; lines.len()];
        } else {
            let matched = lcs_line_matches(&previous, &lines);
            let mut next = vec![revision.rev; lines.len()];
            for (old_index, new_index) in matched {
                next[new_index] = attribution[old_index];
            }
            attribution = next;
        }
        previous = lines;
    }
    let Some(content) = load_text_content(
        root,
        &rec.content,
        rec.content_size,
        &rec.content_id,
        binary,
    ) else {
        send_output_text(stream, "Binary file - no annotate.\n")?;
        return send_release(stream);
    };
    let mut annotated = String::new();
    for (index, line) in content.lines().enumerate() {
        let rev = attribution.get(index).copied().unwrap_or(rec.head_rev);
        annotated.push_str(&format!("{rev}: {line}\n"));
    }
    send_output_text(stream, &annotated)?;
    send_release(stream)
}

/// Longest-common-subsequence alignment used by `annotate` to keep the
/// last-change revision for unchanged lines.
fn lcs_line_matches(old: &[String], new: &[String]) -> Vec<(usize, usize)> {
    let n = old.len();
    let m = new.len();
    if n == 0 || m == 0 {
        return Vec::new();
    }
    if n.saturating_mul(m) > 4_000_000 {
        return (0..n.min(m))
            .filter(|index| old[*index] == new[*index])
            .map(|index| (index, index))
            .collect();
    }
    let mut table = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i][j] = if old[i] == new[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let mut pairs = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if old[i] == new[j] {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if table[i + 1][j] >= table[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

fn filetype_is_exclusive(kind: &str) -> bool {
    kind.split_once('+')
        .map(|(_, modifiers)| modifiers.contains('l'))
        .unwrap_or(false)
}

fn client_owner_name(st: &State, client: &str) -> String {
    st.clients
        .get(client)
        .and_then(|spec| spec_field(spec, "Owner"))
        .unwrap_or_default()
}

/// Return the owner/client of another exclusive open for this depot path.
fn exclusive_open_conflict(st: &State, client: &str, depot: &str) -> Option<(String, String)> {
    for entry in st
        .opened
        .values()
        .filter(|entry| entry.depot_file == depot && entry.client != client)
    {
        let kind = if entry.file_type.is_empty() {
            st.files
                .get(depot)
                .map(|rec| rec.head_type.clone())
                .unwrap_or_default()
        } else {
            entry.file_type.clone()
        };
        if entry.locked || filetype_is_exclusive(&kind) {
            return Some((client_owner_name(st, &entry.client), entry.client.clone()));
        }
    }
    None
}

fn send_opened(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    client: &str,
    user: &str,
    msg: &Message,
) -> std::io::Result<()> {
    let all = msg.args().iter().any(|a| *a == b"-a".as_slice())
        && {
            let st = state.read_ok();
            is_super_user(&st, user)
        };
    let super_user = {
        let st = state.read_ok();
        is_super_user(&st, user)
    };
    let client_filter = flag_value(&msg.args(), "-C")
        .filter(|requested| super_user || requested == client);
    let change_filter = msg
        .args()
        .iter()
        .position(|a| *a == b"-c".as_slice())
        .and_then(|i| msg.args().get(i + 1).copied())
        .and_then(|v| String::from_utf8_lossy(v).parse::<u32>().ok());
    let (mut opened, files): (Vec<OpenedFile>, HashMap<String, FileRecord>) = {
        let st = state.read_ok();
        (
            st.opened
                .values()
                .filter(|o| {
                    client_filter
                        .as_deref()
                        .map(|c| o.client == c)
                        .unwrap_or(all || o.client.is_empty() || o.client == client)
                })
                .filter(|o| change_filter.map(|c| o.change == c).unwrap_or(true))
                .cloned()
                .collect(),
            files_metadata(&st),
        )
    };
    opened.sort_by(|a, b| a.depot_file.cmp(&b.depot_file));
    let empty = opened.is_empty();
    for of in opened {
        let rev = files
            .get(&of.depot_file)
            .map(|r| format!("#{}", r.head_rev))
            .unwrap_or_else(|| "#1".to_string());
        let change = if of.change == 0 {
            "default change".to_string()
        } else {
            format!("change {}", of.change)
        };
        let ftype = if !of.file_type.is_empty() {
            of.file_type.clone()
        } else {
            files.get(&of.depot_file).map(|r| r.head_type.clone()).unwrap_or_else(|| "text".to_string())
        };
        let (code, fmt) = if of.locked && filetype_is_exclusive(&ftype) {
            ("352327984", "%depotFile%%workRev% - %action% %change% (%type%) *exclusive*")
        } else if of.locked {
            ("352327984", "%depotFile%%workRev% - %action% %change% (%type%) *locked*")
        } else {
            ("352327982", "%depotFile%%workRev% - %action% %change% (%type%)")
        };
        send_message_line(
            stream,
            code,
            fmt,
            &[
                ("depotFile", &of.depot_file),
                ("workRev", &rev),
                ("action", &of.action),
                ("change", &change),
                ("type", &ftype),
            ],
        )?;
    }
    if empty {
        let message = if all {
            "File(s) not opened anywhere."
        } else {
            "File(s) not opened on this client."
        };
        // Reference clients print this to stderr with exit 0; keep the
        // warning id for parity and let the GUI classify it as informational.
        send_message_line(stream, "554768759", message, &[])?;
    }
    send_release(stream)
}

fn send_have(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    client: &str,
) -> std::io::Result<()> {
    let prefix = format!("{}\u{1}", client);
    let mut have: Vec<(String, String, u32)> = {
        let st = state.read_ok();
        st.have
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(k, l)| {
                let depot = k[prefix.len()..].to_string();
                let rev = st.have_rev.get(k).copied().unwrap_or(1);
                (depot, l.clone(), rev)
            })
            .collect()
    };
    have.sort();
    for (depot, local, rev) in have {
        send_message_line(
            stream,
            "318773495",
            "%depotFile%%haveRev% - %lp%",
            &[("depotFile", &depot), ("haveRev", &format!("#{}", rev)), ("lp", &local)],
        )?;
    }
    send_release(stream)
}

fn send_where(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    client: &str,
    cwd: &str,
    pattern: &str,
) -> std::io::Result<()> {
    let depot_pat = depot_for(cwd, pattern);
    let files = {
        let st = state.read_ok();
        files_metadata(&st)
    };
    let mut selected: Vec<String> = files
        .keys()
        .filter(|d| depot_matches(&depot_pat, d) || basename(&depot_pat) == basename(d))
        .cloned()
        .collect();
    selected.sort();
    if selected.is_empty() {
        send_message_line(stream, "822220069", "%path% - no such file(s).", &[("path", pattern)])?;
        return send_release(stream);
    }
    for depot in selected {
        let rel = depot.trim_start_matches("//depot/");
        let client_file = VIEW_CTX
            .with(|v| v.borrow().depot_to_client(&depot))
            .unwrap_or_else(|| format!("//{}/{}", client, rel));
        let local = VIEW_CTX
            .with(|v| v.borrow().depot_to_local(&depot))
            .unwrap_or_else(|| format!("{}/{}", cwd, rel));
        send_message_line(
            stream,
            "335550828",
            "%mapFlag%%depotFile% %clientFile% %localPath%",
            &[
                ("mapFlag", ""),
                ("depotFile", &depot),
                ("clientFile", &client_file),
                ("localPath", &local),
            ],
        )?;
    }
    send_release(stream)
}

/// The last positional (non-flag) argument, as text.
fn last_nonflag_arg(msg: &Message) -> Option<String> {
    msg.args()
        .iter()
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .filter(|a| !a.starts_with('-'))
        .last()
}

/// The operands and options of `move`/`rename`. Options that consume a
/// separate value (`-c`, `-t`) and the `--parallel=N` form are skipped so a
/// changelist number or filetype is never mistaken for a path.
struct MoveRequest {
    from: String,
    to: String,
    preview: bool,
    change: Option<u32>,
    filetype: Option<String>,
}

fn parse_move_args(args: &[&[u8]]) -> Option<MoveRequest> {
    let mut positional: Vec<String> = Vec::new();
    let mut request = MoveRequest {
        from: String::new(),
        to: String::new(),
        preview: false,
        change: None,
        filetype: None,
    };
    let mut i = 0;
    while i < args.len() {
        let arg = String::from_utf8_lossy(args[i]).into_owned();
        if arg == "--" {
            positional.extend(
                args[i + 1..]
                    .iter()
                    .map(|a| String::from_utf8_lossy(a).into_owned()),
            );
            break;
        }
        match arg.as_str() {
            "-n" => request.preview = true,
            "-f" | "-k" | "-r" | "-M" => {}
            "-c" => {
                i += 1;
                let value = args.get(i)?;
                match String::from_utf8_lossy(value).parse::<u32>() {
                    Ok(number) if number > 0 => request.change = Some(number),
                    _ => return None,
                }
            }
            "-t" => {
                i += 1;
                request.filetype = args
                    .get(i)
                    .map(|value| String::from_utf8_lossy(value).into_owned());
            }
            value if value.starts_with("--parallel") => {}
            value if value.starts_with('-') && value != "-" => {}
            _ => positional.push(arg),
        }
        i += 1;
    }
    if positional.len() < 2 {
        return None;
    }
    request.from = positional[positional.len() - 2].clone();
    request.to = positional[positional.len() - 1].clone();
    Some(request)
}

/// Convert a command file argument (client or depot path) to a depot path.
/// Map a target path through one branch view line (`source target`).
fn map_branch_path(source: &str, target: &str, path: &str) -> Option<String> {
    let (src, dst) = (source.trim(), target.trim());
    if let Some(dst_prefix) = dst.strip_suffix("...") {
        let dst_prefix = dst_prefix.trim_end_matches('/');
        if let Some(rest) = path.strip_prefix(dst_prefix) {
            if rest.is_empty() || rest.starts_with('/') {
                let src_prefix = src.trim_end_matches("...").trim_end_matches('/');
                return Some(format!("{src_prefix}{rest}"));
            }
        }
        return None;
    }
    if dst == path {
        return Some(src.to_string());
    }
    None
}

fn depot_for(cwd: &str, arg: &str) -> String {
    if let Some(mapped) = VIEW_CTX.with(|v| v.borrow().local_to_depot(arg, cwd)) {
        return mapped;
    }
    if let Some(rest) = arg.strip_prefix("//depot/") {
        return format!("//depot/{}", rest);
    }
    if arg.starts_with("//") {
        return arg.to_string();
    }
    let rel = if arg.starts_with('/') {
        arg.strip_prefix(&format!("{}/", cwd)).unwrap_or(arg)
    } else {
        arg
    };
    format!("//depot/{}", rel.trim_start_matches('/'))
}

/// Convert a command file argument (client or depot path) to a local path.
fn local_for(cwd: &str, arg: &str) -> String {
    if arg.starts_with("//") {
        if let Some(mapped) = VIEW_CTX.with(|v| v.borrow().depot_to_local(arg)) {
            return mapped;
        }
        if let Some(rest) = arg.strip_prefix("//depot/") {
            return format!("{}/{}", cwd, rest);
        }
        return format!("{}/{}", cwd, basename(arg));
    }
    if arg.starts_with('/') {
        arg.to_string()
    } else {
        format!("{}/{}", cwd, arg)
    }
}

/// Normalize a file argument to a depot path.
fn depot_path(file: &str) -> String {
    if file.starts_with("//") {
        file.to_string()
    } else {
        format!("//depot/{}", basename(file))
    }
}

/// Whether a protection rule's user/group field matches `user`.
fn who_matches(st: &State, isgroup: &str, who: &str, user: &str) -> bool {
    if who == "*" || who == user {
        return true;
    }
    if isgroup.starts_with("group") {
        if let Some(g) = st.groups.get(who) {
            if g.users.iter().any(|u| u == user) {
                return true;
            }
            return g
                .subgroups
                .iter()
                .any(|sg| who_matches(st, "group", sg, user));
        }
    }
    false
}

/// Parse the `security` configurable conservatively: a malformed value is
/// reported and treated as level 0 instead of silently disabling auth.
fn configured_security(st: &State) -> u32 {
    let Some(raw) = st.config.get("security") else {
        return 0;
    };
    match raw.trim().parse::<u32>() {
        Ok(level) => level.min(6),
        Err(_) => {
            static WARNED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                eprintln!(
                    "forcecraft: warning: invalid security value '{raw}'; treating it as 0"
                );
            }
            0
        }
    }
}

/// Ordering of protect permission levels. `review` implies read; rights
/// (`=read`, `=write`, ...) are not levels and are ignored here.
fn permission_rank(mode: &str) -> Option<u8> {
    match mode {
        "list" => Some(1),
        "read" | "review" => Some(2),
        "open" => Some(3),
        "write" => Some(4),
        "admin" => Some(5),
        "super" => Some(6),
        _ => None,
    }
}

/// Resolve `user`'s permission for `path`.
///
/// The reference implementation walks the table in order: a matching grant
/// raises the user's level to the highest matching grant, while an
/// exclusionary mapping (`-//path`) lowers it for the lines above it. A later
/// grant below the exclusion can restore access. `=read`/`=open`/`=write`
/// exclusions lower only the named right and leave lesser levels intact.

fn protection_for<'a>(st: &'a State, user: &str, path: &str) -> Option<&'a str> {
    if st.protects.trim().is_empty() {
        // Match the reference: at security 0 an empty table allows ordinary
        // access but does not make every user super. With security enabled it
        // denies until an administrator installs a table.
        return Some(if configured_security(st) == 0 {
            "write"
        } else {
            "none"
        });
    }
    let mut level: u8 = 0;
    for line in st.protects.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 {
            continue;
        }
        let mut mode = parts[0];
        let rule_host = parts[3];
        if !rule_host.is_empty() && rule_host != "*" {
            let host = CLIENT_HOST.with(|h| h.borrow().clone());
            if !host_matches(rule_host, &host) {
                continue;
            }
        }
        if !who_matches(st, parts[1], parts[2], user) {
            continue;
        }
        let raw = parts[4];
        let (pat, path_exclusion) = match raw.strip_prefix('-') {
            Some(pat) => (pat, true),
            None => (raw, false),
        };
        if !depot_matches_strict(pat, path) {
            continue;
        }
        let mode_exclusion = match mode.strip_prefix('-') {
            Some(stripped) => {
                mode = stripped;
                true
            }
            None => false,
        };
        if path_exclusion || mode_exclusion {
            if mode.starts_with('=') {
                // A denied right keeps the levels below it.
                let cap = match mode {
                    "=read" => 1,         // list remains
                    "=open" => 2,         // read/list remain
                    "=write" => 3,        // open/read/list remain
                    _ => level,           // =branch and others do not gate levels
                };
                level = level.min(cap);
            } else {
                // Excluding a level excludes every lesser level too.
                level = 0;
            }
        } else if let Some(rank) = permission_rank(mode) {
            level = level.max(rank);
        }
    }
    Some(match level {
        1 => "list",
        2 => "read",
        3 => "open",
        4 => "write",
        5 => "admin",
        6 => "super",
        _ => "none",
    })
}

/// Whether `user` may open a file for add/edit/delete/integrate.
fn has_open_access(st: &State, user: &str, path: &str) -> bool {
    if is_super_user(st, user) {
        return true;
    }
    matches!(
        protection_for(st, user, path),
        Some("open") | Some("write") | Some("admin") | Some("super")
    )
}

/// Whether `user` may modify `path` (submit revisions).
fn has_write_access(st: &State, user: &str, path: &str) -> bool {
    if is_super_user(st, user) {
        return true;
    }
    matches!(
        protection_for(st, user, path),
        Some("write") | Some("admin") | Some("super")
    )
}

/// Whether `user` has server-administrator (super) access.
///
/// Super is evaluated through the protections table so exclusions and host
/// rules apply. `admin` is not super; it cannot change protections, triggers,
/// configuration, or server specs.
fn is_super_user(st: &State, user: &str) -> bool {
    if let Ok(env) = std::env::var("FORCECRAFT_SUPERUSER") {
        if !env.is_empty() && env == user {
            return true;
        }
    }
    if st.protects.trim().is_empty()
        && configured_security(st) == 0
        && st.bootstrap_super.as_deref() == Some(user)
    {
        return true;
    }
    matches!(protection_for(st, user, "//..."), Some("super"))
}

/// Whether `user` has admin or super access.
fn is_admin_user(st: &State, user: &str) -> bool {
    is_super_user(st, user)
        || matches!(protection_for(st, user, "//..."), Some("admin"))
}

/// Emit a denial and release if `user` is not a server administrator.
fn require_admin(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    user: &str,
) -> std::io::Result<bool> {
    let ok = {
        let st = state.read_ok();
        is_admin_user(&st, user)
    };
    if !ok {
        deny_permission(stream)?;
        send_release(stream)?;
    }
    Ok(ok)
}

/// Emit a denial and release if `user` is not a server super user.
fn require_super(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    user: &str,
) -> std::io::Result<bool> {
    let ok = {
        let st = state.read_ok();
        is_super_user(&st, user)
    };
    if !ok {
        send_message_line(stream, "805705769", "You don't have permission for this operation.", &[])?;
        send_release(stream)?;
    }
    Ok(ok)
}

/// Match a protections `Host` field: exact address, `*`, a comma-separated
/// list, or CIDR notation (IPv4 and IPv6). A `proxy-` prefix is accepted for
/// deployments behind an intermediary.
fn host_matches(rule: &str, client: &str) -> bool {
    if rule.is_empty() || rule == "*" {
        return true;
    }
    let client_ip = client.parse::<std::net::IpAddr>().ok();
    for entry in rule.split(',') {
        let entry = entry.trim();
        let entry = entry.strip_prefix("proxy-").unwrap_or(entry);
        if entry == "*" || entry == client {
            return true;
        }
        if let Some((addr, bits)) = entry.split_once('/') {
            let (Ok(network), Ok(prefix), Some(client_ip)) = (
                addr.parse::<std::net::IpAddr>(),
                bits.parse::<u8>(),
                client_ip,
            ) else {
                continue;
            };
            if ip_in_network(client_ip, network, prefix) {
                return true;
            }
        } else if let Ok(addr) = entry.parse::<std::net::IpAddr>() {
            if Some(addr) == client_ip {
                return true;
            }
        }
    }
    false
}

fn ip_in_network(
    client: std::net::IpAddr,
    network: std::net::IpAddr,
    prefix: u8,
) -> bool {
    match (client, network) {
        (std::net::IpAddr::V4(c), std::net::IpAddr::V4(n)) if prefix <= 32 => {
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - prefix as u32)
            };
            (u32::from(c) & mask) == (u32::from(n) & mask)
        }
        (std::net::IpAddr::V6(c), std::net::IpAddr::V6(n)) if prefix <= 128 => {
            let c = u128::from(c);
            let n = u128::from(n);
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - prefix as u32)
            };
            (c & mask) == (n & mask)
        }
        _ => false,
    }
}

/// Whether `user` holds at least `needed` access anywhere in the server.
///
/// p4 grants non-file commands (spec edits, labels, branches) to users with
/// the required level on at least one file in any depot.
fn has_level_somewhere(st: &State, user: &str, needed: u8) -> bool {
    if is_super_user(st, user) {
        return true;
    }
    for root in ["//...", "//"] {
        if rank_of(st, user, root).map_or(false, |rank| rank >= needed) {
            return true;
        }
    }
    let mut checked = 0usize;
    for path in st.files.keys() {
        if rank_of(st, user, path).map_or(false, |rank| rank >= needed) {
            return true;
        }
        checked += 1;
        if checked >= 4096 {
            break;
        }
    }
    for depot in st.depots.keys() {
        let root = format!("//{depot}/...");
        if rank_of(st, user, &root).map_or(false, |rank| rank >= needed) {
            return true;
        }
    }
    false
}

fn rank_of(st: &State, user: &str, path: &str) -> Option<u8> {
    permission_rank(protection_for(st, user, path)?)
}

/// Send the standard permission denial.
fn deny_permission(stream: &mut impl Write) -> std::io::Result<()> {
    send_message_line(
        stream,
        "805705769",
        "You don't have permission for this operation.",
        &[],
    )
}

/// Whether a protection right (`=read`, `=open`, `=write`, `=branch`) is
/// explicitly denied for `path`. Rights only take effect through an
/// exclusionary mapping.
fn right_denied(st: &State, user: &str, path: &str, right: &str) -> bool {
    let wanted = format!("={right}");
    for line in st.protects.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 || parts[0] != wanted {
            continue;
        }
        let rule_host = parts[3];
        if !rule_host.is_empty() && rule_host != "*" {
            let host = CLIENT_HOST.with(|h| h.borrow().clone());
            if !host_matches(rule_host, &host) {
                continue;
            }
        }
        if !who_matches(st, parts[1], parts[2], user) {
            continue;
        }
        if let Some(pat) = parts[4].strip_prefix('-') {
            if depot_matches(pat, path) {
                return true;
            }
        }
    }
    false
}

/// Whether `user` may see `path` in listings (any permission level).
fn has_list_access(st: &State, user: &str, path: &str) -> bool {
    is_super_user(st, user) || !matches!(protection_for(st, user, path), Some("none"))
}

/// Whether `user` may read file contents.
fn has_read_access(st: &State, user: &str, path: &str) -> bool {
    if is_super_user(st, user) {
        return true;
    }
    matches!(
        protection_for(st, user, path),
        Some("read")
            | Some("review")
            | Some("open")
            | Some("write")
            | Some("admin")
            | Some("super")
    )
}

/// Validate a TypeMap table before it replaces the server policy.
/// Record a changed typemap, keeping a bounded audit trail. No entry is added
/// when the submitted table is identical to the stored one.
fn record_typemap_change(st: &mut State, user: &str, table: String) {
    if st.typemap == table {
        // Identical table: accepted but no state change.
        return;
    }
    note_state_mutation();
    st.typemap_history.push(TypemapAudit {
        time: unix_now(),
        user: user.to_string(),
        previous: st.typemap.clone(),
        next: table.clone(),
    });
    let excess = st.typemap_history.len().saturating_sub(50);
    if excess > 0 {
        st.typemap_history.drain(0..excess);
    }
    st.typemap = table;
}

fn validate_typemap_table(table: &str) -> Result<(), String> {
    const BASE_TYPES: &[&str] = &[
        "text", "binary", "symlink", "apple", "resource", "unicode", "utf8",
        "utf16", "utf16be", "utf16le", "utf32", "utf32be", "utf32le",
    ];
    const MODIFIERS: &[char] = &['l', 'S', 'C', 'w', 'x', 'k', 'm', 'D', 'E', 'F', 'X'];
    let mut patterns: Vec<(String, String)> = Vec::new();
    for (index, line) in table.lines().enumerate() {
        let line = line.trim();
        let number = index + 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() != 2 {
            return Err(format!("line {number}: expected '<filetype> <path pattern>'"));
        }
        let (kind, pattern) = (parts[0], parts[1]);
        let (base, modifiers) = match kind.split_once('+') {
            Some((base, modifiers)) => (base, modifiers),
            None => (kind, ""),
        };
        if !BASE_TYPES.iter().any(|known| base.eq_ignore_ascii_case(known)) {
            return Err(format!("line {number}: unknown base filetype '{base}'"));
        }
        let mut seen = std::collections::HashSet::new();
        let mut chars = modifiers.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == 'k' && chars.peek() == Some(&'o') {
                chars.next();
                if !seen.insert("ko".to_string()) {
                    return Err(format!("line {number}: duplicate +ko modifier"));
                }
                continue;
            }
            if !MODIFIERS.contains(&ch) {
                return Err(format!("line {number}: unsupported modifier '+{ch}'"));
            }
            if !seen.insert(ch.to_string()) {
                return Err(format!("line {number}: duplicate +{ch} modifier"));
            }
        }
        if pattern.is_empty()
            || pattern.chars().any(char::is_whitespace)
            || !(pattern.starts_with("//")
                || pattern.starts_with("....")
                || pattern.contains("...")
                || pattern.contains('*'))
        {
            return Err(format!("line {number}: path pattern '{pattern}' is not a depot pattern"));
        }
        if let Some((other_kind, _)) = patterns
            .iter()
            .find(|(_, existing)| existing.eq_ignore_ascii_case(pattern))
        {
            return Err(format!(
                "line {number}: path pattern '{pattern}' duplicates '{other_kind} {pattern}'"
            ));
        }
        patterns.push((kind.to_string(), pattern.to_string()));
    }
    Ok(())
}

/// Resolve a file type from a typemap table for a depot path.
fn typemap_lookup(table: &str, depot: &str) -> Option<String> {
    for line in table.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(kind) = parts.next() else { continue };
        let Some(pattern) = parts.next() else { continue };
        let matched = if let Some(rest) = pattern.strip_prefix("//depot/") {
            if let Some(stem) = rest.strip_prefix("....") {
                depot.ends_with(&format!(".{}", stem))
            } else if let Some(stem) = rest.strip_suffix("....") {
                depot.contains(&format!("/{}", stem.trim_end_matches('.')))
            } else {
                depot_matches(pattern, depot)
            }
        } else if let Some(stem) = pattern.strip_prefix("....") {
            depot.ends_with(&format!(".{}", stem))
        } else {
            depot_matches(pattern, depot)
        };
        if matched {
            return Some(kind.to_string());
        }
    }
    None
}

/// Match a depot path against a simple depot pattern (`...` and `*`).
/// Protection wildcards are path-segment aware: `*` never crosses `/`, while a
/// trailing `...` remains recursive. Keep this separate from the looser file
/// pattern matcher so protections cannot over-grant nested paths.
fn depot_matches_strict(pattern: &str, path: &str) -> bool {
    fn component_matches(pattern: &str, value: &str) -> bool {
        let pattern = pattern.as_bytes();
        let value = value.as_bytes();
        let (mut p, mut v) = (0usize, 0usize);
        let (mut star, mut mark) = (None, 0usize);
        while v < value.len() {
            if p < pattern.len() && (pattern[p] == b'?' || pattern[p] == value[v]) {
                p += 1;
                v += 1;
            } else if p < pattern.len() && pattern[p] == b'*' {
                star = Some(p);
                p += 1;
                mark = v;
            } else if let Some(position) = star {
                p = position + 1;
                mark += 1;
                v = mark;
            } else {
                return false;
            }
        }
        while p < pattern.len() && pattern[p] == b'*' {
            p += 1;
        }
        p == pattern.len()
    }

    fn walk(pattern: &[&str], path: &[&str]) -> bool {
        if pattern.is_empty() {
            return path.is_empty();
        }
        if pattern[0] == "..." {
            if walk(&pattern[1..], path) {
                return true;
            }
            return !path.is_empty() && walk(pattern, &path[1..]);
        }
        if path.is_empty() {
            return false;
        }
        component_matches(pattern[0], path[0]) && walk(&pattern[1..], &path[1..])
    }

    walk(
        &pattern.split('/').collect::<Vec<_>>(),
        &path.split('/').collect::<Vec<_>>(),
    )
}

fn depot_matches(pattern: &str, path: &str) -> bool {
    if let Some(prefix) = pattern.strip_suffix("...") {
        return path.starts_with(prefix);
    }
    if pattern.contains('*') {
        let mut rest = path;
        for (i, part) in pattern.split('*').enumerate() {
            if part.is_empty() {
                continue;
            }
            if i == 0 {
                if !rest.starts_with(part) {
                    return false;
                }
                rest = &rest[part.len()..];
            } else if let Some(pos) = rest.find(part) {
                rest = &rest[pos + part.len()..];
            } else {
                return false;
            }
        }
        return true;
    }
    pattern == path
}

fn send_users(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    msg: &Message,
) -> std::io::Result<()> {
    let args = msg.args();
    let max = flag_value(&args, "-m").and_then(|v| v.parse::<usize>().ok()).unwrap_or(usize::MAX);
    let mut pattern: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let a = String::from_utf8_lossy(args[i]).into_owned();
        if a == "-m" || a == "-u" {
            i += 2;
            continue;
        }
        if !a.starts_with('-') {
            pattern = Some(a);
        }
        i += 1;
    }
    let (specs, implicit): (HashMap<String, UserRecord>, HashMap<String, String>) = {
        let st = state.read_ok();
        (st.user_specs.clone_inner(), st.users.clone_inner())
    };
    let mut names: Vec<String> = specs.keys().cloned().collect();
    for n in implicit.keys() {
        if !specs.contains_key(n) {
            names.push(n.clone());
        }
    }
    if let Some(p) = &pattern {
        names.retain(|n| n.contains(p.as_str()));
    }
    names.truncate(max);
    names.sort();
    let (_, today) = utc_now();
    for name in names {
        let (email, full_name, access) = match specs.get(&name) {
            Some(u) => (
                u.email.clone(),
                if u.full_name.is_empty() { name.clone() } else { u.full_name.clone() },
                if u.access > 0 { fmt_date(u.access) } else { today.clone() },
            ),
            None => (implicit.get(&name).cloned().unwrap_or_default(), name.clone(), today.clone()),
        };
        send_message_line(
            stream,
            "335550825",
            "%user% <%email%> (%fullName%) accessed %accessDate%",
            &[("user", &name), ("email", &email), ("fullName", &full_name), ("accessDate", &access)],
        )?;
    }
    send_release(stream)
}

fn send_user_spec(stream: &mut impl Write, state: &Arc<RwLock<State>>, name: &str) -> std::io::Result<()> {
    let (spec, email) = {
        let st = state.read_ok();
        (
            st.user_specs.get(name).cloned(),
            st.users.get(name).cloned(),
        )
    };
    if let Some(spec) = spec {
        let data = format!(
            "# A ForceCraft User Specification.\n#\n\
             User:\t{name}\n\nEmail:\t{email}\n\nUpdate:\t{up}\n\nAccess:\t{acc}\n\nFullName:\t{full}\n",
            name = spec.name,
            email = spec.email,
            up = fmt_date_time(spec.update),
            acc = fmt_date_time(spec.access),
            full = spec.full_name,
        );
        return send_spec(stream, &data);
    }
    let email = email.unwrap_or_else(|| format!("{}@unknown", name));
    let (full, _) = utc_now();
    let data = format!(
        "# A ForceCraft User Specification.\n\
         #\n\
         #  User:        The user's user name.\n\
         #  Email:       The user's email address.\n\
         #  FullName:    The user's real name.\n\
         #\n\
         User:\t{name}\n\
         \n\
         Email:\t{email}\n\
         \n\
         Update:\t{full}\n\
         \n\
         Access:\t{full}\n\
         \n\
         FullName:\t{name}\n",
        name = name,
        email = email,
        full = full,
    );
    send_spec(stream, &data)
}

fn send_group_spec(stream: &mut impl Write, state: &Arc<RwLock<State>>, name: &str) -> std::io::Result<()> {
    if name.is_empty() {
        let mut m = Message::new();
        m.put("code0", "805372935")
            .put("fmt0", "Missing/wrong number of arguments.")
            .put("fmt1", "Usage: %'group -o groupname'%")
            .put("func", "client-Message");
        send(stream, &m)?;
        return send_release(stream);
    }
    let existing = { state.read_ok().groups.get(name).cloned() };
    let (desc, max_results, owners, users, subgroups) = match existing {
        Some(g) => (g.description, g.max_results, g.owners, g.users, g.subgroups),
        None => (String::new(), "unset".to_string(), Vec::new(), Vec::new(), Vec::new()),
    };
    let list = |v: &[String]| {
        if v.is_empty() {
            String::new()
        } else {
            v.iter().map(|s| format!("\t{}", s)).collect::<Vec<_>>().join("\n")
        }
    };
    let data = format!(
        "# A ForceCraft Group Specification.\n\
         #\n\
         #  Group:       The group name.\n\
         #  Users:       The users in the group.\n\
         #\n\
         Group:\t{name}\n\
         \n\
         Description:\n\t{desc}\n\
         \n\
         MaxResults:\t{max_results}\n\
         \n\
         MaxScanRows:\tunset\n\
         \n\
         MaxLockTime:\tunset\n\
         \n\
         MaxOpenFiles:\tunset\n\
         \n\
         MaxMemory:\tunset\n\
         \n\
         Timeout:\t43200\n\
         \n\
         IdleTimeout:\tunset\n\
         \n\
         PasswordTimeout:\tunset\n\
         \n\
         Subgroups:\n{subgroups}\n\
         Owners:\n{owners}\n\n\
         Users:\n{users}\n",
        name = name,
        desc = desc,
        max_results = max_results,
        subgroups = list(&subgroups),
        owners = list(&owners),
        users = list(&users),
    );
    send_spec(stream, &data)
}

fn send_counters(stream: &mut impl Write, state: &Arc<RwLock<State>>) -> std::io::Result<()> {
    let mut counters: Vec<(String, String)> = {
        state
            .read()
            .unwrap()
            .counters
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    };
    counters.sort();
    for (name, value) in counters {
        send_message_line(
            stream,
            "301996240",
            "%counterName% = %counterValue%",
            &[("counterName", &name), ("counterValue", &value)],
        )?;
    }
    send_release(stream)
}

fn send_counter(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    user: &str,
    name: &str,
    value: Option<&str>,
) -> std::io::Result<()> {
    {
        let st = state.write_ok();
        if value.is_some() {
            if matches!(name, "change" | "maxCommitChange") {
                drop(st);
                send_message_line(
                    stream,
                    "822220069",
                    "Too dangerous to touch counter '%counterName%'.",
                    &[("counterName", name)],
                )?;
                return send_release(stream);
            }
            // The reference requires admin access to change a counter.
            if !is_admin_user(&st, user) {
                drop(st);
                deny_permission(stream)?;
                return send_release(stream);
            }
        } else if !has_level_somewhere(&st, user, 1) {
            drop(st);
            deny_permission(stream)?;
            return send_release(stream);
        }
    }
    let val = {
        let mut st = state.write_ok();
        if let Some(v) = value {
            st.counters.insert(name.to_string(), v.to_string());
        }
        st.counters.get(name).cloned().unwrap_or_else(|| "0".to_string())
    };
    send_message_line(stream, "285219942", "%counterValue%", &[("counterValue", &val)])?;
    send_release(stream)
}

fn send_sizes(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    msg: &Message,
    user: &str,
) -> std::io::Result<()> {
    let args: Vec<String> = msg
        .args()
        .iter()
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    let summary = args.iter().any(|a| a == "-s");
    let patterns: Vec<String> = args.into_iter().filter(|a| !a.starts_with('-')).collect();
    let mut list: Vec<(String, FileRecord)> = {
        let st = state.read_ok();
        st.files
            .iter()
            .filter(|(depot, _)| {
                patterns.is_empty()
                    || patterns
                        .iter()
                        .any(|p| depot_matches(p, depot) || basename(p) == basename(depot))
            })
            .filter(|(depot, _)| has_list_access(&st, user, depot))
            .map(|(depot, record)| (depot.clone(), record.without_content()))
            .collect()
    };
    list.sort_by(|a, b| a.0.cmp(&b.0));
    if summary {
        let count = list.len().to_string();
        let total: u64 = list
            .iter()
            .map(|(_, r)| stored_size_digest(&r.content, r.content_size, &r.content_digest).0)
            .sum();
        let path = patterns.first().cloned().unwrap_or_default();
        send_message_line(
            stream,
            "335550910",
            "%path% %fileCount% files %fileSize% bytes [%blockCount% blocks]",
            &[
                ("path", &path),
                ("fileCount", &count),
                ("fileSize", &total.to_string()),
                ("blockCount", ""),
            ],
        )?;
    } else {
        for (depot, rec) in list {
            let rev = format!("#{}", rec.head_rev);
            let size = stored_size_digest(&rec.content, rec.content_size, &rec.content_digest)
                .0
                .to_string();
            send_message_line(
                stream,
                "335550918",
                "%depotFile%%depotRev% %fileSize% bytes [%blockCount% blocks]",
                &[
                    ("depotFile", &depot),
                    ("depotRev", &rev),
                    ("fileSize", &size),
                    ("blockCount", ""),
                ],
            )?;
        }
    }
    send_release(stream)
}

#[allow(clippy::too_many_arguments)]
fn send_prompt(
    stream: &mut impl Write,
    fseq: &mut u32,
    code: &str,
    fmt: &str,
    state: &str,
    data2: Option<&str>,
    user: &str,
    confirm: &str,
) -> std::io::Result<()> {
    let mut pr = Message::new();
    pr.put("code0", code)
        .put("fmt0", fmt)
        .put("state", state)
        .put("noecho", "")
        .put("mangle", PASSWORD_MANGLE)
        .put("user", user)
        .put("confirm", confirm);
    if let Some(d2) = data2 {
        pr.put("data2", d2);
    }
    pr.put("func", "client-Prompt");
    send(stream, &pr)?;
    *fseq += 1;
    let mut fl = Message::new();
    fl.put("himark", "0").put("fseq", fseq.to_string()).put("func", "flush1");
    send(stream, &fl)
}

/// Date-only form of a unix timestamp: `YYYY/MM/DD`.
fn fmt_date(secs: i64) -> String {
    let (y, mo, d) = civil_from_days(secs.div_euclid(86_400));
    format!("{y:04}/{mo:02}/{d:02}")
}

/// Full form of a unix timestamp: `YYYY/MM/DD HH:MM:SS`.
fn fmt_date_time(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    format!("{y:04}/{mo:02}/{d:02} {h:02}:{mi:02}:{s:02}")
}

/// Current UTC wall-clock time as `(full, date-only)`.
fn utc_now() -> (String, String) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (y, mo, d) = civil_from_days(days);
    (
        format!("{y:04}/{mo:02}/{d:02} {h:02}:{mi:02}:{s:02}"),
        format!("{y:04}/{mo:02}/{d:02}"),
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian (year, month, day).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097); // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn format_uptime(secs: u64) -> String {
    format!("{:02}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
}

#[cfg(test)]
mod type_lock_tests {
    use super::*;

    #[test]
    fn exclusive_modifier_is_detected() {
        assert!(filetype_is_exclusive("binary+l"));
        assert!(filetype_is_exclusive("text+Sl"));
        assert!(!filetype_is_exclusive("binary"));
        assert!(!filetype_is_exclusive("text+Sw"));
    }

    #[test]
    fn typemap_ignores_comments_and_uses_first_match() {
        let table = "# comment\n\tbinary //depot/....png\n\tbinary+l //depot/.../....png";
        assert_eq!(
            typemap_lookup(table, "//depot/assets/a.png").as_deref(),
            Some("binary")
        );
        assert_eq!(
            typemap_lookup(table, "//depot/a.txt").as_deref(),
            None
        );
    }

    #[test]
    fn deleting_a_client_clears_workspace_state() {
        let mut st = default_state();
        st.clients
            .insert("w1".to_string(), "Client:\tw1\n\nOwner:\tu1\n".to_string());
        st.opened.insert(
            "/ws1/a.bin".to_string(),
            OpenedFile {
                depot_file: "//depot/a.bin".to_string(),
                action: "edit".to_string(),
                local_file: "/ws1/a.bin".to_string(),
                change: 0,
                locked: true,
                client: "w1".to_string(),
                file_type: "binary+l".to_string(),
            },
        );
        st.have.insert(have_key("w1", "//depot/a.bin"), "/ws1/a.bin".to_string());
        st.have_rev.insert(have_key("w1", "//depot/a.bin"), 1);
        assert!(client_has_open_files(&st, "w1"));
        st.clients.remove("w1");
        purge_client_workspace_state(&mut st, "w1");
        assert!(!client_has_open_files(&st, "w1"));
        assert!(st.have.is_empty());
        assert!(st.have_rev.is_empty());
    }

    #[test]
    fn exclusive_conflict_reports_owner_and_client() {
        let mut st = default_state();
        st.clients
            .insert("w1".to_string(), "Client:\tw1\n\nOwner:\tu1\n".to_string());
        st.clients
            .insert("w2".to_string(), "Client:\tw2\n\nOwner:\tu2\n".to_string());
        st.opened.insert(
            "/ws1/a.bin".to_string(),
            OpenedFile {
                depot_file: "//depot/a.bin".to_string(),
                action: "edit".to_string(),
                local_file: "/ws1/a.bin".to_string(),
                change: 0,
                locked: true,
                client: "w1".to_string(),
                file_type: "binary+l".to_string(),
            },
        );
        let conflict = exclusive_open_conflict(&st, "w2", "//depot/a.bin");
        assert_eq!(conflict, Some(("u1".to_string(), "w1".to_string())));
        assert_eq!(exclusive_open_conflict(&st, "w1", "//depot/a.bin"), None);
    }
}

#[cfg(test)]
mod storage_blob_tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("forcecraft-blob-{name}-{nanos}"));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn blob_roundtrip_is_content_addressed() {
        let root = scratch("roundtrip");
        let root_s = root.to_string_lossy().into_owned();
        let one = write_blob(&root_s, b"hello").unwrap();
        let two = write_blob(&root_s, b"hello").unwrap();
        assert_eq!(one, two);
        assert_eq!(read_blob(&root_s, &one).unwrap(), b"hello");
        assert!(blob_path(&root_s, &one).unwrap().is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn manifest_verification_detects_missing_and_corrupt_blobs() {
        let root = scratch("verify");
        let root_s = root.to_string_lossy().into_owned();
        let id = write_blob(&root_s, b"payload").unwrap();
        let manifest = format!("{id} 7\n");
        assert_eq!(verify_blob_manifest(&root_s, &manifest), (1, 0, 0));
        let path = blob_path(&root_s, &id).unwrap();
        std::fs::write(&path, b"broken!").unwrap();
        assert_eq!(verify_blob_manifest(&root_s, &manifest), (1, 0, 1));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(verify_blob_manifest(&root_s, &manifest), (1, 1, 0));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn gc_keeps_referenced_blobs_and_removes_orphans() {
        let root = scratch("gc");
        let root_s = root.to_string_lossy().into_owned();
        let kept = write_blob(&root_s, b"kept").unwrap();
        let orphan = write_blob(&root_s, b"orphan").unwrap();
        let mut st = default_state();
        st.files.insert(
            "//depot/a.txt".to_string(),
            FileRecord {
                head_rev: 1,
                head_action: "add".to_string(),
                head_type: "text".to_string(),
                head_time: 1,
                head_change: 1,
                head_mod_time: 1,
                client_file: String::new(),
                content: Vec::new(),
                content_id: kept.clone(),
                content_size: 0,
                content_digest: String::new(),
                revisions: Vec::new(),
                history_lazy: false,
            },
        );
        let removed = gc_unreferenced_blobs(&root_s, &st, 0).unwrap();
        assert_eq!(removed, 1);
        assert!(blob_path(&root_s, &kept).unwrap().is_file());
        assert!(!blob_path(&root_s, &orphan).unwrap().is_file());
        write_blob_manifest(&root_s, &st).unwrap();
        let manifest = std::fs::read_to_string(root.join("blobs.manifest")).unwrap();
        assert!(manifest.contains(&kept));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn state_serializes_without_revision_content_and_hydrates() {
        let root = scratch("state");
        let root_s = root.to_string_lossy().into_owned();
        let mut st = default_state();
        st.files.insert(
            "//depot/a.txt".to_string(),
            FileRecord {
                head_rev: 1,
                head_action: "add".to_string(),
                head_type: "text".to_string(),
                head_time: 1,
                head_change: 1,
                head_mod_time: 1,
                client_file: "/ws/a.txt".to_string(),
                content: b"payload".to_vec(),
                content_id: String::new(),
                content_size: 0,
                content_digest: String::new(),
                revisions: vec![Revision {
                    rev: 1,
                    action: "add".to_string(),
                    change: 1,
                    time: 1,
                    content: b"payload".to_vec(),
                    content_id: String::new(),
                    content_size: 0,
                    content_digest: String::new(),
                }],
                history_lazy: false,
            },
        );
        store_blobs(&root_s, &mut st).unwrap();
        let json = serde_json::to_string(&st).unwrap();
        assert!(!json.contains("\"content\""));
        let mut loaded: State = serde_json::from_str(&json).unwrap();
        hydrate_blobs(&root_s, &mut loaded);
        let file = loaded.files.get("//depot/a.txt").unwrap();
        assert!(file.content.is_empty());
        assert_eq!(file.content_size, 7);
        assert_eq!(file.content_digest, md5_hex(b"payload"));
        assert_eq!(read_blob(&root_s, &file.content_id).unwrap(), b"payload");
        assert!(file.revisions[0].content.is_empty());
        assert_eq!(
            read_blob(&root_s, &file.revisions[0].content_id).unwrap(),
            b"payload"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn spool_appends_hashes_and_publishes_a_blob() {
        let root = scratch("spool");
        let root_s = root.to_string_lossy().into_owned();
        let mut spool = Spool::create(&root_s).unwrap();
        let temp_path = spool.path.clone();
        assert!(temp_path.is_file());
        spool.append(b"abc").unwrap();
        spool.append(b"def").unwrap();
        assert_eq!(spool.size, 6);
        assert_eq!(spool.digest_hex(), md5_hex(b"abcdef"));
        assert_eq!(spool.sha_id(), sha256_hex(b"abcdef"));

        let snapshot = spool.commit(&root_s).unwrap();
        assert!(snapshot.content.is_empty());
        assert_eq!(snapshot.content_size, 6);
        assert_eq!(snapshot.content_digest, md5_hex(b"abcdef"));
        assert_eq!(read_blob(&root_s, &snapshot.content_id).unwrap(), b"abcdef");
        assert_eq!(snapshot.content_id, sha256_hex(b"abcdef"));
        assert!(blob_path(&root_s, &snapshot.content_id).unwrap().is_file());
        assert!(!temp_path.exists());

        // Publishing identical content again deduplicates the blob.
        let mut duplicate = Spool::create(&root_s).unwrap();
        duplicate.append(b"abcdef").unwrap();
        let second = duplicate.commit(&root_s).unwrap();
        assert_eq!(second.content_id, snapshot.content_id);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dropping_an_uncommitted_spool_removes_its_temp_file() {
        let root = scratch("spool-drop");
        let root_s = root.to_string_lossy().into_owned();
        let temp_path = {
            let mut spool = Spool::create(&root_s).unwrap();
            spool.append(b"uncommitted").unwrap();
            spool.path.clone()
        };
        assert!(!temp_path.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_spool_commits_as_zero_size_without_a_blob() {
        let root = scratch("spool-empty");
        let root_s = root.to_string_lossy().into_owned();
        let temp_path = {
            let spool = Spool::create(&root_s).unwrap();
            let temp_path = spool.path.clone();
            let snapshot = spool.commit(&root_s).unwrap();
            assert!(snapshot.content_id.is_empty());
            assert_eq!(snapshot.content_size, 0);
            assert_eq!(snapshot.content_digest, md5_hex(b""));
            temp_path
        };
        assert!(!temp_path.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn upload_spool_resumes_after_reconnect() {
        let root = scratch("upload-resume");
        let root_s = root.to_string_lossy().into_owned();
        let key = "alice\x01ws\x011\x01//depot/a.bin";
        let digest = md5_hex(b"abcdef");
        {
            let (mut spool, offset) =
                Spool::open_upload(&root_s, key, &digest, 6, 0, false).unwrap();
            assert_eq!(offset, 0);
            spool.append(b"abc").unwrap();
        }
        {
            let (mut spool, offset) =
                Spool::open_upload(&root_s, key, &digest, 6, 0, true).unwrap();
            assert_eq!(offset, 3);
            assert_eq!(spool.size, 3);
            spool.append(b"def").unwrap();
            assert_eq!(spool.digest_hex(), digest);
            let info_path = spool.info.clone().unwrap();
            let snapshot = spool.commit(&root_s).unwrap();
            assert!(snapshot.content.is_empty());
            assert_eq!(snapshot.content_digest, digest);
            assert_eq!(read_blob(&root_s, &snapshot.content_id).unwrap(), b"abcdef");
            assert!(!info_path.exists());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn upload_spool_restarts_when_digest_changes() {
        let root = scratch("upload-restart");
        let root_s = root.to_string_lossy().into_owned();
        let key = "alice\x01ws\x012\x01//depot/a.bin";
        {
            let (mut spool, _) =
                Spool::open_upload(&root_s, key, &md5_hex(b"abc"), 3, 0, false).unwrap();
            spool.append(b"abc").unwrap();
        }
        {
            let (mut spool, offset) =
                Spool::open_upload(&root_s, key, &md5_hex(b"xyz"), 3, 0, true).unwrap();
            assert_eq!(offset, 0);
            assert_eq!(spool.size, 0);
            spool.append(b"xyz").unwrap();
            let snapshot = spool.commit(&root_s).unwrap();
            assert!(snapshot.content.is_empty());
            assert_eq!(read_blob(&root_s, &snapshot.content_id).unwrap(), b"xyz");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn upload_spool_enforces_limit_without_partial_write() {
        let root = scratch("upload-limit");
        let root_s = root.to_string_lossy().into_owned();
        let key = "alice\x01ws\x013\x01//depot/a.bin";
        let (mut spool, _) =
            Spool::open_upload(&root_s, key, &md5_hex(b"abcde"), 5, 4, false).unwrap();
        spool.append(b"abc").unwrap();
        let error = spool.append(b"de").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::FileTooLarge);
        assert_eq!(spool.size, 3);
        assert_eq!(std::fs::read(&spool.path).unwrap(), b"abc");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn upload_spool_resume_at_full_size_returns_offset() {
        let root = scratch("upload-full");
        let root_s = root.to_string_lossy().into_owned();
        let key = "alice\x01ws\x014\x01//depot/a.bin";
        let digest = md5_hex(b"abcdef");
        {
            let (mut spool, _) =
                Spool::open_upload(&root_s, key, &digest, 6, 0, false).unwrap();
            spool.append(b"abcdef").unwrap();
        }
        {
            let (mut spool, offset) =
                Spool::open_upload(&root_s, key, &digest, 6, 0, true).unwrap();
            assert_eq!(offset, 6);
            assert_eq!(spool.size, 6);
            let snapshot = spool.commit(&root_s).unwrap();
            assert!(snapshot.content.is_empty());
            assert_eq!(read_blob(&root_s, &snapshot.content_id).unwrap(), b"abcdef");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn upload_spool_does_not_resume_an_over_limit_part() {
        let root = scratch("upload-stale-limit");
        let root_s = root.to_string_lossy().into_owned();
        let key = "alice\x01ws\x015\x01//depot/a.bin";
        let digest = md5_hex(b"abcdef");
        {
            let (mut spool, _) =
                Spool::open_upload(&root_s, key, &digest, 6, 0, false).unwrap();
            spool.append(b"abcdef").unwrap();
        }
        {
            let (mut spool, offset) =
                Spool::open_upload(&root_s, key, &digest, 6, 4, true).unwrap();
            assert_eq!(offset, 0);
            assert_eq!(spool.size, 0);
            spool.append(b"abcd").unwrap();
            let snapshot = spool.commit(&root_s).unwrap();
            assert!(snapshot.content.is_empty());
            assert_eq!(read_blob(&root_s, &snapshot.content_id).unwrap(), b"abcd");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hydration_keeps_all_blobs_lazy() {
        let root = scratch("hydrate-limit");
        let root_s = root.to_string_lossy().into_owned();
        let large = vec![0x41u8; (INLINE_CONTENT_LIMIT as usize) + 1];
        let large_id = write_blob(&root_s, &large).unwrap();
        let small = b"small payload";
        let small_id = write_blob(&root_s, small).unwrap();

        let mut st = default_state();
        st.files.insert(
            "//depot/large.bin".to_string(),
            FileRecord {
                head_rev: 1,
                head_action: "add".to_string(),
                head_type: "binary".to_string(),
                head_time: 1,
                head_change: 1,
                head_mod_time: 1,
                client_file: String::new(),
                content: Vec::new(),
                content_id: large_id.clone(),
                content_size: 0,
                content_digest: String::new(),
                revisions: Vec::new(),
                history_lazy: false,
            },
        );
        st.files.insert(
            "//depot/small.txt".to_string(),
            FileRecord {
                head_rev: 1,
                head_action: "add".to_string(),
                head_type: "text".to_string(),
                head_time: 1,
                head_change: 1,
                head_mod_time: 1,
                client_file: String::new(),
                content: Vec::new(),
                content_id: small_id.clone(),
                content_size: 0,
                content_digest: String::new(),
                revisions: Vec::new(),
                history_lazy: false,
            },
        );
        hydrate_blobs(&root_s, &mut st);

        let large_rec = st.files.get("//depot/large.bin").unwrap();
        assert!(large_rec.content.is_empty());
        assert_eq!(large_rec.content_size, large.len() as u64);
        assert_eq!(large_rec.content_digest, md5_hex(&large));
        let small_rec = st.files.get("//depot/small.txt").unwrap();
        assert!(small_rec.content.is_empty());
        assert_eq!(small_rec.content_size, small.len() as u64);
        assert_eq!(small_rec.content_digest, md5_hex(small));
        assert_eq!(read_blob(&root_s, &small_rec.content_id).unwrap(), small);

        // Saving a lazy record preserves its metadata; content stays absent.
        store_blobs(&root_s, &mut st).unwrap();
        let large_rec = st.files.get("//depot/large.bin").unwrap();
        assert!(large_rec.content.is_empty());
        assert_eq!(large_rec.content_id, large_id);
        assert_eq!(large_rec.content_size, large.len() as u64);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn store_blobs_fills_size_and_digest_from_content() {
        let root = scratch("store-meta");
        let root_s = root.to_string_lossy().into_owned();
        let mut st = default_state();
        st.files.insert(
            "//depot/a.txt".to_string(),
            FileRecord {
                head_rev: 1,
                head_action: "add".to_string(),
                head_type: "text".to_string(),
                head_time: 1,
                head_change: 1,
                head_mod_time: 1,
                client_file: String::new(),
                content: b"payload".to_vec(),
                content_id: String::new(),
                content_size: 0,
                content_digest: String::new(),
                revisions: vec![Revision {
                    rev: 1,
                    action: "add".to_string(),
                    change: 1,
                    time: 1,
                    content: b"payload".to_vec(),
                    content_id: String::new(),
                    content_size: 0,
                    content_digest: String::new(),
                }],
                history_lazy: false,
            },
        );
        store_blobs(&root_s, &mut st).unwrap();
        let rec = st.files.get("//depot/a.txt").unwrap();
        assert_eq!(rec.content_size, 7);
        assert_eq!(rec.content_digest, md5_hex(b"payload"));
        assert!(!rec.content_id.is_empty());
        assert_eq!(rec.revisions[0].content_size, 7);
        assert_eq!(rec.revisions[0].content_digest, md5_hex(b"payload"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stored_metadata_wins_for_lazy_bodies() {
        let lazy = FileRecord {
            head_rev: 1,
            head_action: "add".to_string(),
            head_type: "binary".to_string(),
            head_time: 1,
            head_change: 1,
            head_mod_time: 1,
            client_file: String::new(),
            content: Vec::new(),
            content_id: "a".repeat(64),
            content_size: 12345,
            content_digest: "ABCDEF0123456789".to_string(),
            revisions: Vec::new(),
            history_lazy: false,
        };
        assert_eq!(
            fstat_size_and_digest(&lazy),
            (12345, "ABCDEF0123456789".to_string())
        );
        assert!(content_streams_from_blob(&lazy.content, &lazy.content_id));
        assert!(!content_streams_from_blob(b"inline", ""));

        let legacy = FileRecord {
            content: b"abc".to_vec(),
            content_id: String::new(),
            content_size: 0,
            content_digest: String::new(),
            ..lazy.clone()
        };
        assert_eq!(
            fstat_size_and_digest(&legacy),
            (3, md5_hex(b"abc"))
        );
    }

    #[test]
    fn trim_releases_large_in_memory_bodies() {
        let mut st = default_state();
        let large = vec![0x42u8; (INLINE_CONTENT_LIMIT as usize) + 1];
        st.files.insert(
            "//depot/large.bin".to_string(),
            FileRecord {
                head_rev: 1,
                head_action: "add".to_string(),
                head_type: "binary".to_string(),
                head_time: 1,
                head_change: 1,
                head_mod_time: 1,
                client_file: String::new(),
                content: large.clone(),
                content_id: "b".repeat(64),
                content_size: large.len() as u64,
                content_digest: md5_hex(&large),
                revisions: Vec::new(),
                history_lazy: false,
            },
        );
        trim_large_content(&mut st);
        let rec = st.files.get("//depot/large.bin").unwrap();
        assert!(rec.content.is_empty());
        assert_eq!(rec.content_size, large.len() as u64);
    }
}

#[cfg(test)]
mod read_only_tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn common_reads_do_not_save_state() {
        for func in [
            "user-info",
            "user-files",
            "user-fstat",
            "user-opened",
            "user-changes",
            "user-clients",
            "user-typemap",
            "user-resolve",
        ] {
            assert!(command_is_read_only(func, &[]), "{func}");
        }
        assert!(command_is_read_only("user-resolve", &args(&["-n"])));
        assert!(command_is_read_only("user-typemap", &args(&["-o"])));
        assert!(command_is_read_only("user-client", &args(&["-o", "w"])));
    }

    #[test]
    fn writes_and_mutations_save_state() {
        for (func, args) in [
            ("user-edit", args(&["a.txt"])),
            ("user-submit", args(&["-d", "x"])),
            ("user-sync", args(&["//depot/..."])),
            ("user-client", args(&["-i"])),
            ("user-typemap", args(&["-i"])),
            ("user-resolve", args(&["-at", "a.txt"])),
            ("unknown-command", args(&[])),
        ] {
            assert!(!command_is_read_only(func, &args), "{func}");
        }
    }

    #[test]
    fn two_read_guards_can_coexist_and_writers_still_exclude() {
        let state = Arc::new(RwLock::new(default_state()));
        // Read-only server work holds shared guards; more than one may be live
        // at the same time instead of serialising behind a single mutex.
        let first = state.read_ok();
        let second = state.read_ok();
        assert_eq!(first.files.len(), second.files.len());
        let before = second.next_change;
        drop(first);
        drop(second);
        // Mutating paths still get exclusive access once readers are gone.
        {
            let mut writer = state.write_ok();
            writer.next_change = before + 1;
        }
        assert_eq!(state.read_ok().next_change, before + 1);
    }

    #[test]
    fn read_only_commands_classify_concurrently() {
        let cases: Vec<(&'static str, Vec<String>)> = vec![
            ("user-files", vec![]),
            ("user-fstat", vec![]),
            ("user-opened", vec![]),
            ("user-changes", vec![]),
            ("user-clients", vec![]),
            ("user-grep", vec![]),
            ("user-diff", vec![]),
            ("user-configure", vec!["show".to_string()]),
            ("user-property", vec!["-l".to_string()]),
        ];
        let handles: Vec<_> = cases
            .into_iter()
            .map(|(func, args)| std::thread::spawn(move || command_is_read_only(func, &args)))
            .collect();
        for handle in handles {
            assert!(handle.join().unwrap());
        }
    }
}

#[cfg(test)]
mod stability_tests {
    use super::*;

    #[test]
    fn send_rejects_oversized_outbound_frames() {
        let mut out = Vec::new();
        let mut message = Message::new();
        message.put(
            "data",
            vec![0u8; forcecraft::protocol::MAX_FRAME_SIZE + 1],
        );
        assert!(send(&mut out, &message).is_err());
        assert!(out.is_empty());
    }

    #[test]
    fn dirty_save_migrates_undo_content_to_blobs() {
        let root = std::env::temp_dir().join(format!("fc-dirty-undo-{}", random_hex(8)));
        std::fs::create_dir_all(&root).unwrap();
        let root_s = root.to_string_lossy().into_owned();
        let mut st = default_state();
        st.undo_content
            .insert("//depot/a.bin".to_string(), b"undo payload".to_vec());
        store_blobs_dirty(&root_s, &mut st).unwrap();
        assert!(st.undo_content.is_empty());
        let blob = st.undo_blobs.get("//depot/a.bin").expect("undo blob");
        assert!(!blob.content_id.is_empty());
        assert_eq!(blob.content_size, 12);
        assert!(blob_path(&root_s, &blob.content_id).unwrap().is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_opens_are_attributed_or_dropped() {
        let mut st = default_state();
        st.clients.insert(
            "w".to_string(),
            "Client:\tw\n\nRoot:\t/ws\n".to_string(),
        );
        st.have.insert(
            have_key("w", "//depot/a"),
            "/ws/a".to_string(),
        );
        st.opened.insert(
            "/ws/a".to_string(),
            OpenedFile {
                depot_file: "//depot/a".to_string(),
                action: "edit".to_string(),
                local_file: "/ws/a".to_string(),
                change: 0,
                locked: false,
                client: String::new(),
                file_type: String::new(),
            },
        );
        st.opened.insert(
            "/orphan/b".to_string(),
            OpenedFile {
                depot_file: "//depot/b".to_string(),
                action: "edit".to_string(),
                local_file: "/orphan/b".to_string(),
                change: 0,
                locked: false,
                client: String::new(),
                file_type: String::new(),
            },
        );
        assert_eq!(normalize_legacy_opens(&mut st), 2);
        assert_eq!(st.opened.get("/ws/a").unwrap().client, "w");
        assert!(st.opened.get("/orphan/b").is_none());
    }

    #[test]
    fn upload_locks_are_exclusive_per_key() {
        let first = UploadLock::acquire("u\x01c\x01//depot/f").unwrap();
        assert!(UploadLock::acquire("u\x01c\x01//depot/f").is_err());
        let other = UploadLock::acquire("u\x01c\x01//depot/g").unwrap();
        drop(other);
        drop(first);
        assert!(UploadLock::acquire("u\x01c\x01//depot/f").is_ok());
    }

    #[test]
    fn poisoned_locks_recover_instead_of_panicking() {
        let lock = RwLock::new(0u32);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = lock.write().unwrap();
            panic!("poison the lock");
        }));
        assert!(lock.read().is_err());
        assert_eq!(*lock.read_ok(), 0);
        *lock.write_ok() = 7;
        assert_eq!(*lock.read_ok(), 7);

        let mutex = Mutex::new(1u32);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = mutex.lock().unwrap();
            panic!("poison the mutex");
        }));
        assert_eq!(*mutex.lock_ok(), 1);
    }
}

#[cfg(test)]
mod typemap_tests {
    use super::*;

    #[test]
    fn valid_typemap_rows_pass() {
        let table = "binary //depot/....png\nbinary+l //depot/....dll\ntext+C //depot/.../....txt";
        assert!(validate_typemap_table(table).is_ok());
    }

    #[test]
    fn comments_and_blank_lines_are_ignored() {
        assert!(validate_typemap_table("# note\n\n\tbinary //depot/....png").is_ok());
    }

    #[test]
    fn typemap_history_records_changes_skips_identical_and_caps() {
        let mut st = default_state();
        record_typemap_change(&mut st, "alice", "binary //depot/....png".to_string());
        assert_eq!(st.typemap, "binary //depot/....png");
        assert_eq!(st.typemap_history.len(), 1);
        assert_eq!(st.typemap_history[0].user, "alice");
        assert_eq!(st.typemap_history[0].previous, "");
        record_typemap_change(&mut st, "alice", "binary //depot/....png".to_string());
        assert_eq!(st.typemap_history.len(), 1);
        for index in 0..60 {
            record_typemap_change(&mut st, "bob", format!("text //depot/.../f{index}.txt"));
        }
        assert_eq!(st.typemap_history.len(), 50);
        assert_eq!(st.typemap_history.last().unwrap().next, "text //depot/.../f59.txt");
    }

    #[test]
    fn malformed_rows_are_rejected_with_line_numbers() {
        assert!(validate_typemap_table("bogus //depot/....png")
            .unwrap_err()
            .contains("unknown base filetype"));
        assert!(validate_typemap_table("binary").unwrap_err().contains("line 1"));
        assert!(validate_typemap_table("binary+n //depot/....png")
            .unwrap_err()
            .contains("unsupported modifier"));
        assert!(validate_typemap_table("binary //depot/....png\ntext //depot/....png")
            .unwrap_err()
            .contains("duplicates"));
    }
}

#[cfg(test)]
mod quota_tests {
    use super::*;

    fn limits(file: u64, user: u64, depot: u64) -> metadata::Limits {
        metadata::Limits {
            max_file_size: file,
            max_user_bytes: user,
            max_depot_bytes: depot,
        }
    }

    fn head(size: u64, change: u32) -> FileRecord {
        FileRecord {
            head_rev: 1,
            head_action: "edit".to_string(),
            head_type: "text".to_string(),
            head_change: change,
            content_size: size,
            ..Default::default()
        }
    }

    fn change(number: u32, user: &str) -> ChangeRecord {
        ChangeRecord {
            number,
            user: user.to_string(),
            client: "ws".to_string(),
            time: 0,
            description: String::new(),
            files: Vec::new(),
            status: "submitted".to_string(),
            shelved: Vec::new(),
            unsubmitted: false,
        }
    }

    fn opened(depot: &str, local: &str, action: &str) -> OpenedFile {
        OpenedFile {
            depot_file: depot.to_string(),
            action: action.to_string(),
            local_file: local.to_string(),
            change: 0,
            locked: false,
            client: "ws".to_string(),
            file_type: "text".to_string(),
        }
    }

    #[test]
    fn depot_root_parses_valid_and_invalid_paths() {
        assert_eq!(depot_root("//depot/a.bin"), "//depot");
        assert_eq!(depot_root("//depot"), "//depot");
        assert_eq!(depot_root("//depot/x/y/z"), "//depot");
        assert_eq!(depot_root("//depot/"), "//depot");
        assert_eq!(depot_root("depot/a"), "//");
        assert_eq!(depot_root(""), "//");
        assert_eq!(depot_root("//"), "//");
        assert_eq!(depot_root("///x"), "//");
    }

    #[test]
    fn quota_violation_allows_under_all_limits() {
        let st = default_state();
        let files = vec![("//depot/new.bin".to_string(), 50u64)];
        assert_eq!(
            quota_violation(&st, "alice", &files, &limits(100, 1000, 1000)),
            None
        );
    }

    #[test]
    fn quota_violation_rejects_oversized_file() {
        let st = default_state();
        let files = vec![("//depot/big.bin".to_string(), 20u64)];
        let message = quota_violation(&st, "alice", &files, &limits(10, 100, 100)).unwrap();
        assert!(message.contains("//depot/big.bin"));
        assert!(message.contains("20 bytes"));
        assert!(message.contains("10 bytes"));
    }

    #[test]
    fn quota_violation_rejects_user_total() {
        let mut st = default_state();
        st.files.insert("//depot/a.bin".to_string(), head(60, 1));
        st.changes.insert(1, change(1, "alice"));
        let files = vec![("//depot/a.bin".to_string(), 120u64)];
        let message = quota_violation(&st, "alice", &files, &limits(0, 100, 0)).unwrap();
        assert!(message.contains("user 'alice'"));
        assert!(message.contains("120 bytes"));
    }

    #[test]
    fn quota_violation_rejects_depot_total() {
        let mut st = default_state();
        st.files.insert("//depot/a.bin".to_string(), head(80, 1));
        st.changes.insert(1, change(1, "alice"));
        let files = vec![("//depot/a.bin".to_string(), 130u64)];
        let message = quota_violation(&st, "alice", &files, &limits(0, 0, 100)).unwrap();
        assert!(message.contains("depot //depot"));
        assert!(message.contains("130 bytes"));
    }

    #[test]
    fn quota_violation_moves_attribution_between_users() {
        let mut st = default_state();
        st.files.insert("//depot/a.bin".to_string(), head(100, 1));
        st.changes.insert(1, change(1, "alice"));
        let files = vec![("//depot/a.bin".to_string(), 100u64)];

        // Alice's usage drops to zero while Bob's rises to exactly the limit.
        assert_eq!(
            quota_violation(&st, "bob", &files, &limits(0, 100, 0)),
            None
        );

        // One byte less and Bob no longer fits.
        let message = quota_violation(&st, "bob", &files, &limits(0, 99, 0)).unwrap();
        assert!(message.contains("user 'bob'"));
        assert!(message.contains("100 bytes"));

        // The old author's bytes really disappear. Alice has 200 bytes in two
        // files; Bob replaces one with 5 bytes (moving 100 bytes away from
        // Alice) and deletes the other. Both users fit under a 50-byte quota
        // only when Alice's old attribution is removed.
        let mut st = default_state();
        st.files.insert("//depot/x".to_string(), head(100, 1));
        st.files.insert("//depot/y".to_string(), head(100, 2));
        st.changes.insert(1, change(1, "alice"));
        st.changes.insert(2, change(2, "alice"));
        let files = vec![
            ("//depot/x".to_string(), 5u64),
            ("//depot/y".to_string(), 0u64),
        ];
        assert_eq!(
            quota_violation(&st, "bob", &files, &limits(0, 50, 0)),
            None
        );
    }

    #[test]
    fn submitted_sizes_handles_add_edit_delete_and_missing_spools() {
        let root = std::env::temp_dir().join(format!("fc-quota-spool-{}", random_hex(8)));
        let root_s = root.to_string_lossy().into_owned();
        let mut st = default_state();
        st.files.insert("//depot/edit.txt".to_string(), head(5, 1));
        st.files.insert("//depot/delete.txt".to_string(), head(9, 1));
        st.files.insert("//depot/undo.txt".to_string(), head(4, 1));
        st.undo_delete.insert("//depot/undo.txt".to_string());
        st.opened.insert(
            "/ws/edit.txt".to_string(),
            opened("//depot/edit.txt", "/ws/edit.txt", "edit"),
        );
        st.opened.insert(
            "/ws/add.txt".to_string(),
            opened("//depot/add.txt", "/ws/add.txt", "add"),
        );
        st.opened.insert(
            "/ws/add2.txt".to_string(),
            opened("//depot/add2.txt", "/ws/add2.txt", "add"),
        );
        st.opened.insert(
            "/ws/delete.txt".to_string(),
            opened("//depot/delete.txt", "/ws/delete.txt", "delete"),
        );
        st.opened.insert(
            "/ws/undo.txt".to_string(),
            opened("//depot/undo.txt", "/ws/undo.txt", "edit"),
        );

        let mut spools = HashMap::new();
        let mut add_spool = Spool::create(&root_s).unwrap();
        add_spool.append(b"1234567").unwrap();
        spools.insert("//depot/add.txt".to_string(), add_spool);
        let mut delete_spool = Spool::create(&root_s).unwrap();
        delete_spool.append(b"0123456789").unwrap();
        spools.insert("//depot/delete.txt".to_string(), delete_spool);

        let files = vec![
            ("//depot/edit.txt".to_string(), "/ws/edit.txt".to_string()),
            ("//depot/add.txt".to_string(), "/ws/add.txt".to_string()),
            ("//depot/add2.txt".to_string(), "/ws/add2.txt".to_string()),
            (
                "//depot/delete.txt".to_string(),
                "/ws/delete.txt".to_string(),
            ),
            ("//depot/undo.txt".to_string(), "/ws/undo.txt".to_string()),
        ];
        assert_eq!(
            submitted_sizes(&st, &files, &spools),
            vec![
                ("//depot/edit.txt".to_string(), 5),
                ("//depot/add.txt".to_string(), 7),
                ("//depot/add2.txt".to_string(), 0),
                ("//depot/delete.txt".to_string(), 0),
                ("//depot/undo.txt".to_string(), 0),
            ]
        );

        drop(spools);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn quota_for_sizes_uses_per_depot_limits() {
        let defaults = metadata::default_limits();
        if defaults != metadata::Limits::default() {
            // Environment overrides would change the projection; the direct
            // quota_violation tests cover the arithmetic without them.
            return;
        }
        let root = std::env::temp_dir().join(format!("fc-quota-depots-{}", random_hex(8)));
        let root_s = root.to_string_lossy().into_owned();
        metadata::set_quota(&root_s, "depot", "//depot-a", 0, 1000).unwrap();
        metadata::set_quota(&root_s, "depot", "//depot-b", 0, 100).unwrap();

        let st = default_state();
        let allowed = vec![
            ("//depot-a/x".to_string(), 500u64),
            ("//depot-b/y".to_string(), 50u64),
        ];
        assert_eq!(quota_for_sizes(&root_s, &st, "alice", &allowed), None);

        let rejected = vec![
            ("//depot-a/x".to_string(), 500u64),
            ("//depot-b/y".to_string(), 200u64),
        ];
        let message = quota_for_sizes(&root_s, &st, "alice", &rejected).unwrap();
        assert!(message.contains("depot //depot-b"));

        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod resolve_tests {
    use super::*;

    fn file_record(content: &[u8], rev: u32) -> FileRecord {
        FileRecord {
            head_rev: rev,
            head_action: "edit".to_string(),
            head_type: "text".to_string(),
            head_time: 0,
            head_change: rev,
            head_mod_time: 0,
            client_file: String::new(),
            content: content.to_vec(),
            content_id: String::new(),
            content_size: 0,
            content_digest: String::new(),
            revisions: vec![Revision {
                rev,
                action: "edit".to_string(),
                change: rev,
                time: 0,
                content: content.to_vec(),
                content_id: String::new(),
                content_size: 0,
                content_digest: String::new(),
            }],
            history_lazy: false,
        }
    }

    fn temp_workspace(tag: &str, content: &str) -> String {
        let dir = std::env::temp_dir().join(format!("fc-resolve-{tag}-{}", random_hex(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("file.txt");
        std::fs::write(&path, content).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn conflicted_state(local_content: &str) -> (State, String) {
        let mut st = default_state();
        st.files
            .insert("//depot/target.txt".to_string(), file_record(b"target head", 2));
        st.files
            .insert("//depot/source.txt".to_string(), file_record(b"source head", 5));
        let local = temp_workspace("conflict", local_content);
        if let Some(parent) = std::path::Path::new(&local).parent() {
            st.clients.insert(
                "ws1".to_string(),
                format!("Client:\tws1\n\nRoot:\t{}\n", parent.display()),
            );
        }
        let created = create_resolve_if_conflict(
            &mut st,
            "ws1",
            &local,
            "//depot/target.txt",
            "//depot/source.txt",
            "branch",
            true,
        );
        assert!(created);
        (st, local)
    }

    #[test]
    fn remote_workspace_never_inspects_or_writes_local_files() {
        let mut st = default_state();
        st.files
            .insert("//depot/target.txt".to_string(), file_record(b"target head", 2));
        st.files
            .insert("//depot/source.txt".to_string(), file_record(b"source head", 5));
        let clean = temp_workspace("remote", "target head");
        // Without local I/O the server cannot prove the workspace is clean, so
        // it records a conflict instead of writing source bytes.
        assert!(create_resolve_if_conflict(
            &mut st,
            "ws1",
            &clean,
            "//depot/target.txt",
            "//depot/source.txt",
            "branch",
            false,
        ));
        assert_eq!(st.resolves.len(), 1);
        let error = accept_resolve(
            &mut st,
            "ws1",
            "//depot/target.txt",
            ResolveChoice::Source,
            "",
            false,
            false,
            false,
        )
        .unwrap_err();
        assert!(error.contains("local workspace access"));
        assert_eq!(std::fs::read_to_string(&clean).unwrap(), "target head");
    }

    #[test]
    fn sync_leaves_opened_files_and_records_a_base_conflict() {
        let mut st = default_state();
        let depot = "//depot/target.txt";
        let local = temp_workspace("syncconflict", "local edit");
        let root = std::path::Path::new(&local)
            .parent()
            .unwrap()
            .to_string_lossy()
            .to_string();
        st.clients.insert(
            "ws1".to_string(),
            format!("Client:\tws1\n\nRoot:\t{root}\n"),
        );
        let mut rec = file_record(b"head2", 2);
        rec.revisions[0].rev = 1;
        rec.revisions[0].content = b"base".to_vec();
        rec.revisions.push(Revision {
            rev: 2,
            ..rec.revisions[0].clone()
        });
        rec.revisions[1].content = b"head2".to_vec();
        st.files.insert(depot.to_string(), rec);
        st.opened.insert(
            local.clone(),
            OpenedFile {
                depot_file: depot.to_string(),
                action: "edit".to_string(),
                local_file: local.clone(),
                change: 0,
                locked: false,
                client: "ws1".to_string(),
                file_type: "text".to_string(),
            },
        );
        assert!(!sync_keeps_opened_file(
            &mut st,
            "ws1",
            "/elsewhere",
            "//depot/other.txt",
            2,
            1
        ));
        assert!(sync_keeps_opened_file(&mut st, "ws1", &local, depot, 2, 1));
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "local edit");
        let record = st
            .resolves
            .get(&resolve_key("ws1", depot))
            .cloned()
            .expect("sync conflict");
        assert_eq!(record.source_rev, 2);
        assert_eq!(record.base_rev, 1);
        assert_eq!(record.target_rev, 1);
        assert!(!record.resolved);

        // An already-current open needs no record.
        let before = st.resolves.len();
        assert!(sync_keeps_opened_file(&mut st, "ws1", &local, depot, 2, 2));
        assert_eq!(st.resolves.len(), before);

        // Safe resolve compares against the recorded base, not the head.
        // Both the workspace and the incoming side changed, so the reference
        // leaves the file unresolved and reports the chunk statistics.
        let done = accept_resolve(
            &mut st,
            "ws1",
            depot,
            ResolveChoice::Safe,
            "",
            true,
            false,
            false,
        )
        .unwrap();
        assert!(done.skipped);
        assert!(!done.record.resolved);
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "local edit");
        let stats = done.stats.unwrap();
        assert_eq!((stats.yours, stats.theirs), (0, 0));
        assert_eq!(stats.conflicting, 1);
        std::fs::write(&local, "base").unwrap();
        let done = accept_resolve(
            &mut st,
            "ws1",
            depot,
            ResolveChoice::Safe,
            "",
            true,
            false,
            false,
        )
        .unwrap();
        assert!(!done.skipped);
        assert_eq!(done.record.accepted, "source");
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "head2");
    }

    #[test]
    fn repeated_head_moves_preview_each_skipped_source() {
        let mut st = default_state();
        let depot = "//depot/target.txt";
        let local = temp_workspace("headmoves", "local edit");
        let root = std::path::Path::new(&local)
            .parent()
            .unwrap()
            .to_string_lossy()
            .to_string();
        st.clients.insert(
            "ws1".to_string(),
            format!("Client:\tws1\n\nRoot:\t{root}\n"),
        );
        st.files.insert(depot.to_string(), file_record(b"head3", 3));
        st.opened.insert(
            local.clone(),
            OpenedFile {
                depot_file: depot.to_string(),
                action: "edit".to_string(),
                local_file: local.clone(),
                change: 0,
                locked: false,
                client: "ws1".to_string(),
                file_type: "text".to_string(),
            },
        );

        // Two head moves while the file stays open: #1 -> #2 -> #3.
        assert!(sync_keeps_opened_file(&mut st, "ws1", &local, depot, 2, 1));
        assert!(sync_keeps_opened_file(&mut st, "ws1", &local, depot, 3, 2));

        let record = st
            .resolves
            .get(&resolve_key("ws1", depot))
            .cloned()
            .expect("sync conflict");
        assert_eq!(record.source_rev, 3);
        assert_eq!(record.pending_sources, vec![2]);
        assert_eq!(record.base_rev, 1);
        assert_eq!(record.target_rev, 1);
        assert!(!record.resolved);
        assert_eq!(st.resolves.len(), 1);

        assert_eq!(
            format_resolve_preview_lines(&record),
            vec![
                format!("{} - merging {depot}#2", record.local),
                format!("{} - merging {depot}#3", record.local),
            ]
        );

        // Accepting one decision resolves the single record and drops history.
        let done = accept_resolve(
            &mut st,
            "ws1",
            depot,
            ResolveChoice::Target,
            "",
            true,
            false,
            false,
        )
        .unwrap();
        assert!(done.record.resolved);
        assert!(done.record.pending_sources.is_empty());
        let stored = st.resolves.get(&resolve_key("ws1", depot)).unwrap();
        assert!(stored.resolved);
        assert!(stored.pending_sources.is_empty());
        assert_eq!(st.resolves.len(), 1);
    }

    #[test]
    fn resolve_pending_sources_round_trip_and_legacy_defaults() {
        let mut st = default_state();
        st.resolves.insert(
            resolve_key("ws1", "//depot/target.txt"),
            ResolveRecord {
                depot: "//depot/target.txt".to_string(),
                client: "ws1".to_string(),
                source_depot: "//depot/target.txt".to_string(),
                source_rev: 4,
                pending_sources: vec![2, 3],
                ..ResolveRecord::default()
            },
        );
        let json = serde_json::to_value(&st).unwrap();
        let decoded: State = serde_json::from_value(json).unwrap();
        let stored = decoded
            .resolves
            .get(&resolve_key("ws1", "//depot/target.txt"))
            .unwrap();
        assert_eq!(stored.source_rev, 4);
        assert_eq!(stored.pending_sources, vec![2, 3]);

        // Records written before the field existed still load the empty list.
        let mut legacy = serde_json::to_value(ResolveRecord::default()).unwrap();
        legacy.as_object_mut().unwrap().remove("pending_sources");
        let decoded: ResolveRecord = serde_json::from_value(legacy).unwrap();
        assert!(decoded.pending_sources.is_empty());
    }

    #[test]
    fn integrate_conflict_records_and_preserves_local_content() {
        let (mut st, local) = conflicted_state("local edit");
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "local edit");

        let rec = st
            .resolves
            .get(&resolve_key("ws1", "//depot/target.txt"))
            .cloned()
            .expect("conflict record");
        assert_eq!(rec.depot, "//depot/target.txt");
        assert_eq!(rec.client, "ws1");
        assert_eq!(rec.action, "branch");
        assert_eq!(rec.source_depot, "//depot/source.txt");
        assert_eq!(rec.source_rev, 5);
        assert_eq!(rec.target_rev, 2);
        assert_eq!(rec.base_rev, 2);
        assert!(!rec.resolved);

        let preview = format_resolve_preview(&rec);
        assert!(preview.starts_with(&rec.local));
        assert!(preview.contains(" - merging //depot/source.txt#5"));

        // A repeated integrate still reports a conflict so source bytes are
        // not written, but updates the existing record instead of duplicating.
        assert!(create_resolve_if_conflict(
            &mut st,
            "ws1",
            &local,
            "//depot/target.txt",
            "//depot/source.txt",
            "branch",
            true,
        ));
        assert_eq!(st.resolves.len(), 1);
    }

    #[test]
    fn clean_or_new_target_does_not_create_a_record() {
        let mut st = default_state();
        st.files
            .insert("//depot/target.txt".to_string(), file_record(b"target head", 2));
        st.files
            .insert("//depot/source.txt".to_string(), file_record(b"source head", 5));

        let clean = temp_workspace("clean", "target head");
        assert!(!create_resolve_if_conflict(
            &mut st,
            "ws1",
            &clean,
            "//depot/target.txt",
            "//depot/source.txt",
            "branch",
            true,
        ));
        assert!(st.resolves.is_empty());

        let new = temp_workspace("new", "different local content");
        assert!(!create_resolve_if_conflict(
            &mut st,
            "ws1",
            &new,
            "//depot/new-target.txt",
            "//depot/source.txt",
            "branch",
            true,
        ));
        assert!(st.resolves.is_empty());
    }

    #[test]
    fn accept_source_writes_source_content_and_marks_resolved() {
        let (mut st, local) = conflicted_state("local edit");
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Source, "", true, false, false).unwrap();

        assert_eq!(std::fs::read_to_string(&local).unwrap(), "source head");
        assert!(done.record.resolved);
        assert_eq!(done.record.accepted, "source");
        let lines = format_resolve_result_lines(&done.record);
        assert_eq!(
            lines[0],
            format!("{} - vs //depot/source.txt#5", done.record.local)
        );
        assert_eq!(
            lines[1],
            "//ws1/file.txt - copy from //depot/source.txt"
        );
        assert_eq!(
            format_resolved_line(&done.record),
            format!("{} - copy from //depot/source.txt#5", done.record.local)
        );

        let stored = st
            .resolves
            .get(&resolve_key("ws1", "//depot/target.txt"))
            .unwrap();
        assert!(stored.resolved);
        assert_eq!(stored.accepted, "source");
        assert_eq!(resolve_records_for(&st, "ws1", Some(true), &[], "").len(), 1);
        assert!(resolve_records_for(&st, "ws1", Some(false), &[], "").is_empty());
    }

    #[test]
    fn accept_target_keeps_the_workspace_and_merged_takes_one_side() {
        let (mut st, local) = conflicted_state("local edit");
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Target, "", true, false, false).unwrap();
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "local edit");
        assert_eq!(done.record.accepted, "target");

        // Both sides changed and overlap: local `-am` leaves the workspace
        // untouched and the record unresolved, matching the reference.
        let (mut st, local) = conflicted_state("local edit");
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Merged, "", true, false, false).unwrap();
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "local edit");
        assert!(done.skipped);
        assert!(!done.record.resolved);
        assert_eq!(done.stats.unwrap().conflicting, 1);
        assert!(!st
            .resolves
            .get(&resolve_key("ws1", "//depot/target.txt"))
            .unwrap()
            .resolved);

        // The workspace is still the base: take the source.
        let (mut st, local) = conflicted_state("local edit");
        std::fs::write(&local, "target head").unwrap();
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Merged, "", true, false, false).unwrap();
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "source head");
        assert_eq!(done.record.accepted, "source");
        assert_eq!(done.stats.unwrap().theirs, 1);

        // The workspace already matches the source: keep it.
        let (mut st, local) = conflicted_state("source head");
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Merged, "", true, false, false).unwrap();
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "source head");
        assert_eq!(done.record.accepted, "merged");

        // Remote client with an unchanged incoming side: keep the workspace.
        let (mut st, local) = conflicted_state("local edit");
        let key = resolve_key("ws1", "//depot/target.txt");
        if let Some(record) = st.resolves.get_mut(&key) {
            record.source_depot = "//depot/target.txt".to_string();
            record.source_rev = record.base_rev;
        }
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Merged, "", false, false, false).unwrap();
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "local edit");
        assert_eq!(done.record.accepted, "merged");
    }

    #[test]
    fn safe_accept_writes_source_only_when_workspace_matches_target() {
        // Both sides changed: `-as` reports the statistics and skips, even
        // though these single-line edits happen to overlap.
        let (mut st, local) = conflicted_state("local edit");
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Safe, "", true, false, false).unwrap();
        assert!(done.skipped);
        assert_eq!(done.stats.unwrap().conflicting, 1);
        assert!(!st
            .resolves
            .get(&resolve_key("ws1", "//depot/target.txt"))
            .unwrap()
            .resolved);
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "local edit");

        let lines = format_resolve_merge_lines(&done.record, done.stats.unwrap(), true);
        assert_eq!(
            lines[0],
            format!("{} - merging //depot/source.txt#5", done.record.local)
        );
        assert_eq!(
            lines[1],
            "Diff chunks: 0 yours + 0 theirs + 0 both + 1 conflicting"
        );
        assert_eq!(lines[2], "//ws1/file.txt - resolve skipped.");

        let (mut st, local) = conflicted_state("local edit");
        std::fs::write(&local, "target head").unwrap();
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Safe, "", true, false, false).unwrap();
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "source head");
        assert_eq!(done.record.accepted, "source");
        assert_eq!(done.stats.unwrap().theirs, 1);
    }

    /// Build a three-way resolve fixture: target#1 is the base, source#2 is the
    /// incoming side and `yours` is the workspace copy.
    fn merge_workspace_state(
        tag: &str,
        base: &str,
        yours: &str,
        theirs: &str,
    ) -> (State, String) {
        let mut st = default_state();
        st.files.insert(
            "//depot/target.txt".to_string(),
            file_record(base.as_bytes(), 1),
        );
        st.files.insert(
            "//depot/source.txt".to_string(),
            file_record(theirs.as_bytes(), 2),
        );
        let local = temp_workspace(tag, yours);
        if let Some(parent) = std::path::Path::new(&local).parent() {
            st.clients.insert(
                "ws1".to_string(),
                format!("Client:\tws1\n\nRoot:\t{}\n", parent.display()),
            );
        }
        st.resolves.insert(
            resolve_key("ws1", "//depot/target.txt"),
            ResolveRecord {
                depot: "//depot/target.txt".to_string(),
                client: "ws1".to_string(),
                local: local.clone(),
                action: "integrate".to_string(),
                source_depot: "//depot/source.txt".to_string(),
                source_rev: 2,
                pending_sources: Vec::new(),
                target_rev: 1,
                base_rev: 1,
                resolved: false,
                accepted: String::new(),
                created: 0,
                note: String::new(),
            },
        );
        (st, local)
    }

    fn target_record(st: &State) -> ResolveRecord {
        st.resolves
            .get(&resolve_key("ws1", "//depot/target.txt"))
            .cloned()
            .unwrap()
    }

    #[test]
    fn safe_resolve_accepts_source_when_only_the_source_changed() {
        let (mut st, local) =
            merge_workspace_state("safe-source", "a\nb\nc\n", "a\nb\nc\n", "a\nb\nS\n");
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Safe, "", true, false, false).unwrap();
        assert!(!done.skipped);
        assert!(done.record.resolved);
        assert_eq!(done.record.accepted, "source");
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "a\nb\nS\n");
        let stats = done.stats.expect("merge statistics");
        assert_eq!(
            stats.reference_line(),
            "Diff chunks: 0 yours + 1 theirs + 0 both + 0 conflicting"
        );
        let lines = format_resolve_merge_lines(&done.record, stats, done.skipped);
        assert_eq!(
            lines[0],
            format!("{} - merging //depot/source.txt#2", done.record.local)
        );
        assert_eq!(lines[2], "//ws1/file.txt - copy from //depot/source.txt");
        let stored = target_record(&st);
        assert!(stored.resolved);
        assert_eq!(stored.accepted, "source");
    }

    #[test]
    fn safe_resolve_accepts_target_when_only_the_workspace_changed() {
        let (mut st, local) =
            merge_workspace_state("safe-target", "a\nb\nc\n", "B\nb\nc\n", "a\nb\nc\n");
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Safe, "", true, false, false).unwrap();
        assert!(!done.skipped);
        assert!(done.record.resolved);
        assert_eq!(done.record.accepted, "target");
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "B\nb\nc\n");
        let stats = done.stats.expect("merge statistics");
        assert_eq!(
            stats.reference_line(),
            "Diff chunks: 1 yours + 0 theirs + 0 both + 0 conflicting"
        );
        let lines = format_resolve_merge_lines(&done.record, stats, done.skipped);
        assert_eq!(lines[2], "//ws1/file.txt - ignored //depot/source.txt");
    }

    #[test]
    fn safe_resolve_skips_a_clean_three_way_merge() {
        let (mut st, local) =
            merge_workspace_state("safe-clean", "a\nb\nc\n", "B\nb\nc\n", "a\nb\nC\n");
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Safe, "", true, false, false).unwrap();
        assert!(done.skipped);
        assert!(!done.record.resolved);
        assert!(done.record.accepted.is_empty());
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "B\nb\nc\n");
        let stats = done.stats.expect("merge statistics");
        assert_eq!(
            stats.reference_line(),
            "Diff chunks: 1 yours + 1 theirs + 0 both + 0 conflicting"
        );
        let lines = format_resolve_merge_lines(&done.record, stats, done.skipped);
        assert_eq!(lines[2], "//ws1/file.txt - resolve skipped.");
        assert!(!target_record(&st).resolved);
    }

    #[test]
    fn safe_resolve_skips_a_conflicting_merge() {
        let (mut st, local) =
            merge_workspace_state("safe-conflict", "a\nb\nc\n", "a\nY\nc\n", "a\nB\nc\n");
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Safe, "", true, false, false).unwrap();
        assert!(done.skipped);
        assert!(!done.record.resolved);
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "a\nY\nc\n");
        let stats = done.stats.expect("merge statistics");
        assert_eq!(
            stats.reference_line(),
            "Diff chunks: 0 yours + 0 theirs + 0 both + 1 conflicting"
        );
        let lines = format_resolve_merge_lines(&done.record, stats, done.skipped);
        assert_eq!(lines[2], "//ws1/file.txt - resolve skipped.");
        assert!(!target_record(&st).resolved);
    }

    #[test]
    fn local_merged_resolve_writes_a_conflict_free_merge() {
        let (mut st, local) =
            merge_workspace_state("am-clean", "a\nb\nc\n", "B\nb\nc\n", "a\nb\nC\n");
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Merged, "", true, false, false).unwrap();
        assert!(!done.skipped);
        assert!(done.record.resolved);
        assert_eq!(done.record.accepted, "merged");
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "B\nb\nC\n");
        let stats = done.stats.expect("merge statistics");
        assert_eq!(
            stats.reference_line(),
            "Diff chunks: 1 yours + 1 theirs + 0 both + 0 conflicting"
        );
        let lines = format_resolve_merge_lines(&done.record, stats, done.skipped);
        assert_eq!(lines[2], "//ws1/file.txt - merge from //depot/source.txt");
        let stored = target_record(&st);
        assert!(stored.resolved);
        assert_eq!(stored.accepted, "merged");
    }

    #[test]
    fn local_merged_resolve_leaves_conflicting_merges_unresolved() {
        let (mut st, local) =
            merge_workspace_state("am-conflict", "a\nb\nc\n", "a\nY\nc\n", "a\nB\nc\n");
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Merged, "", true, false, false).unwrap();
        assert!(done.skipped);
        assert!(!done.record.resolved);
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "a\nY\nc\n");
        let stats = done.stats.expect("merge statistics");
        assert_eq!(stats.conflicting, 1);
        let lines = format_resolve_merge_lines(&done.record, stats, done.skipped);
        assert_eq!(lines[2], "//ws1/file.txt - resolve skipped.");
        assert!(!target_record(&st).resolved);
    }

    #[test]
    fn safe_resolve_falls_back_to_the_target_head_without_a_base_revision() {
        let (mut st, local) =
            merge_workspace_state("safe-nobase", "a\nb\nc\n", "a\nb\nc\n", "a\nb\nS\n");
        let key = resolve_key("ws1", "//depot/target.txt");
        st.resolves.get_mut(&key).unwrap().base_rev = 0;
        let done =
            accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Safe, "", true, false, false).unwrap();
        assert_eq!(done.record.accepted, "source");
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "a\nb\nS\n");
    }

    #[test]
    fn binary_resolve_fails_closed() {
        let (mut st, local) =
            merge_workspace_state("binary", "a\nb\nc\n", "B\nb\nc\n", "a\nb\nC\n");
        st.files
            .get_mut(&"//depot/source.txt".to_string())
            .unwrap()
            .head_type = "binary+l".to_string();
        let error = accept_resolve(
            &mut st,
            "ws1",
            "//depot/target.txt",
            ResolveChoice::Merged,
            "",
            true,
            false,
            false,
        )
        .unwrap_err();
        assert!(error.contains("binary"), "{error}");
        assert!(!target_record(&st).resolved);
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "B\nb\nc\n");
    }

    #[test]
    fn deferred_remote_source_resolve_commits_only_after_streaming() {
        let (mut st, _local) = conflicted_state("local edit");
        let key = resolve_key("ws1", "//depot/target.txt");
        accept_resolve(
            &mut st,
            "ws1",
            "//depot/target.txt",
            ResolveChoice::Source,
            "",
            false,
            true,
            true,
        )
        .unwrap();
        assert!(!st.resolves.get(&key).unwrap().resolved);
        if let Some(record) = st.resolves.get_mut(&key) {
            record.resolved = true;
            record.accepted = "source".to_string();
        }
        assert!(st.resolves.get(&key).unwrap().resolved);
    }

    #[test]
    fn remote_source_resolve_records_without_server_side_write() {
        let (mut st, local) = conflicted_state("local edit");
        let done = accept_resolve(
            &mut st,
            "ws1",
            "//depot/target.txt",
            ResolveChoice::Source,
            "",
            false,
            true,
            false,
        )
        .unwrap();
        assert_eq!(done.record.accepted, "source");
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "local edit");
    }

    #[test]
    fn submit_is_blocked_while_unresolved_and_allowed_after_accept() {
        let (mut st, local) = conflicted_state("local edit");
        let opened = vec![OpenedFile {
            depot_file: "//depot/target.txt".to_string(),
            action: "branch".to_string(),
            local_file: local,
            change: 0,
            locked: false,
            client: "ws1".to_string(),
            file_type: String::new(),
        }];
        assert_eq!(unresolved_for_submit(&st, "ws1", &opened).len(), 1);

        accept_resolve(&mut st, "ws1", "//depot/target.txt", ResolveChoice::Source, "", true, false, false).unwrap();
        assert!(unresolved_for_submit(&st, "ws1", &opened).is_empty());

        // Unrelated records never block a submit.
        let other_local = temp_workspace("unrelated", "other");
        st.resolves.insert(
            resolve_key("ws1", "//depot/other.txt"),
            ResolveRecord {
                depot: "//depot/other.txt".to_string(),
                client: "ws1".to_string(),
                local: other_local,
                resolved: false,
                ..ResolveRecord::default()
            },
        );
        assert!(unresolved_for_submit(&st, "ws1", &opened).is_empty());
    }

    #[test]
    fn revert_and_submit_cleanup_remove_records() {
        let (mut st, local) = conflicted_state("local edit");
        let opened = vec![OpenedFile {
            depot_file: "//depot/target.txt".to_string(),
            action: "branch".to_string(),
            local_file: local,
            change: 0,
            locked: false,
            client: "ws1".to_string(),
            file_type: String::new(),
        }];
        remove_resolves_for_opened(&mut st, "ws1", &opened);
        assert!(st.resolves.is_empty());

        let (mut st, _) = conflicted_state("local edit");
        remove_resolves_for_client(&mut st, "ws1");
        assert!(st.resolves.is_empty());
    }

    #[test]
    fn resolve_records_are_serde_default_safe() {
        let state = default_state();
        let mut value = serde_json::to_value(&state).unwrap();
        value.as_object_mut().unwrap().remove("resolves");
        let decoded: State = serde_json::from_value(value).unwrap();
        assert!(decoded.resolves.is_empty());
    }
}

#[cfg(test)]
mod legacy_open_tests {
    use super::*;

    fn open(local: &str) -> OpenedFile {
        OpenedFile {
            depot_file: "//depot/f.txt".to_string(),
            action: "edit".to_string(),
            local_file: local.to_string(),
            change: 0,
            locked: false,
            client: String::new(),
            file_type: "text".to_string(),
        }
    }

    #[test]
    fn legacy_opens_pick_a_stable_client_and_warn_on_ambiguity() {
        let mut st = default_state();
        st.clients
            .insert("zeta".to_string(), "Client:\tzeta\n\nRoot:\t/ws\n".to_string());
        st.clients.insert(
            "alpha".to_string(),
            "Client:\talpha\n\nRoot:\t/ws\n".to_string(),
        );
        let key = "/ws/f.txt".to_string();
        st.opened.insert(key.clone(), open(&key));
        assert_eq!(normalize_legacy_opens(&mut st), 1);
        assert_eq!(st.opened.get(&key).unwrap().client.as_str(), "alpha");

        // Reset the attribution and verify the same choice again.
        st.opened.get_mut(&key).unwrap().client.clear();
        assert_eq!(normalize_legacy_opens(&mut st), 1);
        assert_eq!(st.opened.get(&key).unwrap().client.as_str(), "alpha");
    }

    #[test]
    fn legacy_opens_prefer_the_have_record_over_roots() {
        let mut st = default_state();
        st.clients.insert(
            "alpha".to_string(),
            "Client:\talpha\n\nRoot:\t/ws\n".to_string(),
        );
        st.clients.insert(
            "zeta".to_string(),
            "Client:\tzeta\n\nRoot:\t/ws\n".to_string(),
        );
        st.have
            .insert(have_key("zeta", "//depot/f.txt"), "/ws/f.txt".to_string());
        let key = "/ws/f.txt".to_string();
        st.opened.insert(key.clone(), open(&key));
        assert_eq!(normalize_legacy_opens(&mut st), 1);
        assert_eq!(st.opened.get(&key).unwrap().client.as_str(), "zeta");
    }
}

#[cfg(test)]
mod cert_map_tests {
    use super::*;

    fn map_path(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "fc-certmap-{tag}-{}-{}.txt",
            std::process::id(),
            random_hex(4)
        ))
    }

    #[test]
    fn cert_map_reloads_and_keeps_the_last_good_entries() {
        let path = map_path("reload");
        let first = format!("{} alice\n", "aa".repeat(32));
        std::fs::write(&path, first).unwrap();
        let map = ClientCertMap::from_env_for_test(&path).unwrap();
        assert_eq!(
            map.current().get(&"aa".repeat(32)).map(String::as_str),
            Some("alice")
        );

        std::thread::sleep(Duration::from_millis(20));
        let second = format!("{} bob\n", "bb".repeat(32));
        std::fs::write(&path, second).unwrap();
        map.force_reload();
        let current = map.current();
        assert_eq!(current.get(&"bb".repeat(32)).map(String::as_str), Some("bob"));
        assert!(current.get(&"aa".repeat(32)).is_none());

        // A corrupt or truncated replacement must not disable the old map.
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&path, "not a fingerprint\n").unwrap();
        map.force_reload();
        assert_eq!(
            map.current().get(&"bb".repeat(32)).map(String::as_str),
            Some("bob")
        );
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod content_cache_tests {
    use super::*;

    fn cache(bytes: usize, entries: usize, entry: usize) -> ContentCache {
        ContentCache {
            map: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            tick: 0,
            max_bytes: bytes,
            max_entries: entries,
            max_entry_bytes: entry,
        }
    }

    #[test]
    fn cache_evicts_least_recently_used_and_stays_bounded() {
        let mut c = cache(12, 10, 64);
        c.put("a", b"aaaa");
        c.put("b", b"bbbb");
        c.put("c", b"cccc");
        assert_eq!(c.bytes, 12);
        assert!(c.get("a").is_some());
        c.put("d", b"dddd");
        // b was the least recently used and the budget is 12 bytes.
        assert!(c.get("b").is_none());
        assert!(c.get("a").is_some());
        assert!(c.get("c").is_some());
        assert!(c.get("d").is_some());
        assert!(c.bytes <= 12);
    }

    #[test]
    fn cache_skips_entries_above_the_entry_cap() {
        let mut c = cache(1024, 10, 4);
        c.put("big", b"12345");
        assert!(c.get("big").is_none());
        assert_eq!(c.bytes, 0);
        c.put("ok", b"1234");
        assert!(c.get("ok").is_some());
        // Re-putting an existing id must not double count.
        c.put("ok", b"1234");
        assert_eq!(c.bytes, 4);
    }

    #[test]
    fn cache_entry_limit_evicts_oldest_keys() {
        let mut c = cache(1024, 2, 64);
        c.put("a", b"a");
        c.put("b", b"b");
        c.put("c", b"c");
        assert!(c.get("a").is_none());
        assert!(c.get("b").is_some());
        assert!(c.get("c").is_some());
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;

    #[test]
    fn workspace_paths_cannot_escape_the_client_root() {
        let root = std::env::temp_dir().join(format!("fc-path-{}", random_hex(6)));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/file.txt"), b"x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc", root.join("link")).unwrap();
        let root_s = root.to_string_lossy().to_string();
        assert!(path_confined_to_root(
            &root_s,
            &format!("{root_s}/sub/file.txt")
        ));
        assert!(path_confined_to_root(&root_s, &format!("{root_s}/new.txt")));
        assert!(!path_confined_to_root(&root_s, &format!("{root_s}/../escape")));
        assert!(!path_confined_to_root(&root_s, "/etc/passwd"));
        #[cfg(unix)]
        assert!(!path_confined_to_root(&root_s, &format!("{root_s}/link/passwd")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn login_backoff_starts_after_five_failures_and_clears() {
        let peer: Option<std::net::SocketAddr> = Some("127.0.0.1:12345".parse().unwrap());
        let user = format!("backoff-{}", random_hex(4));
        for _ in 0..4 {
            record_login_failure(&user, peer);
            assert!(login_backoff(&user, peer).is_none());
        }
        record_login_failure(&user, peer);
        assert!(login_backoff(&user, peer).is_some());
        clear_login_failures(&user, peer);
        assert!(login_backoff(&user, peer).is_none());
    }

    #[test]
    fn empty_protections_allow_write_but_only_bootstrap_is_super() {
        let mut st = default_state();
        assert_eq!(protection_for(&st, "alice", "//depot/a"), Some("write"));
        assert!(has_write_access(&st, "alice", "//depot/a"));
        assert!(!is_super_user(&st, "alice"));
        st.bootstrap_super = Some("alice".to_string());
        assert!(is_super_user(&st, "alice"));
        assert!(!is_super_user(&st, "bob"));
        // Installing a table revokes the hidden bootstrap identity.
        st.protects = "super user bob * //...\n".to_string();
        assert!(!is_super_user(&st, "alice"));
        assert!(is_super_user(&st, "bob"));

        let mut secured = default_state();
        secured
            .config
            .insert("security".to_string(), "1".to_string());
        assert_eq!(protection_for(&secured, "alice", "//depot/a"), Some("none"));
        assert!(!has_write_access(&secured, "alice", "//depot/a"));
    }

    #[test]
    fn password_hash_roundtrips_and_rejects_wrong_secret() {
        let stored = hash_password("secret-value");
        assert!(stored.starts_with("fc1$"));
        assert!(verify_password(&stored, "secret-value"));
        assert!(!verify_password(&stored, "secret-valuX"));
        // Different salts mean the same password hashes differently.
        assert_ne!(stored, hash_password("secret-value"));
    }

    #[test]
    fn legacy_password_records_still_verify() {
        assert!(verify_password("plain-record", "plain-record"));
        assert!(!verify_password("plain-record", "other"));
    }

    #[test]
    fn hex_helpers_roundtrip() {
        let bytes = [0x00u8, 0x1f, 0xa5, 0xff];
        assert_eq!(decode_hex(&hex_bytes(&bytes)).unwrap(), bytes.to_vec());
        assert!(decode_hex("abc").is_err());
        assert!(decode_hex("zz").is_err());
    }

    #[test]
    fn random_bytes_are_not_trivially_repeated() {
        assert_ne!(random_bytes(32), random_bytes(32));
        assert_eq!(random_hex(16).len(), 32);
    }

    fn protected(table: &str) -> State {
        let mut st = default_state();
        st.protects = table.to_string();
        st
    }

    #[test]
    fn exclusion_lowers_the_level_for_earlier_lines() {
        let st = protected(
            "read user * * //...\nread user * * -//depot/secret.txt\n",
        );
        assert_eq!(protection_for(&st, "bob", "//depot/public.txt"), Some("read"));
        assert_eq!(protection_for(&st, "bob", "//depot/secret.txt"), Some("none"));
    }

    #[test]
    fn a_later_grant_can_restore_access_below_an_exclusion() {
        let st = protected(
            "read user * * //...\nread user * * -//depot/secret.txt\nread user bob * //depot/secret.txt\n",
        );
        assert_eq!(protection_for(&st, "bob", "//depot/secret.txt"), Some("read"));
        assert_eq!(protection_for(&st, "carol", "//depot/secret.txt"), Some("none"));
    }

    #[test]
    fn open_only_cannot_write_or_lock() {
        let st = protected(
            "list user * * -//...\nopen user bob * //depot/...\n",
        );
        assert!(has_open_access(&st, "bob", "//depot/a.txt"));
        assert!(has_read_access(&st, "bob", "//depot/a.txt"));
        assert!(!has_write_access(&st, "bob", "//depot/a.txt"));
        assert!(!has_list_access(&st, "bob", "//other/a.txt"));
    }

    #[test]
    fn write_right_denial_keeps_open_access() {
        let st = protected(
            "write user bob * //...\n=write user bob * -//depot/public.txt\n",
        );
        assert_eq!(protection_for(&st, "bob", "//depot/public.txt"), Some("open"));
        assert!(has_open_access(&st, "bob", "//depot/public.txt"));
        assert!(!has_write_access(&st, "bob", "//depot/public.txt"));
        assert!(has_write_access(&st, "bob", "//depot/other.txt"));
    }

    #[test]
    fn host_rules_match_ips_and_cidr() {
        assert!(host_matches("*", "127.0.0.1"));
        assert!(host_matches("127.0.0.1", "127.0.0.1"));
        assert!(!host_matches("10.0.0.1", "127.0.0.1"));
        assert!(host_matches("127.0.0.0/8", "127.0.0.1"));
        assert!(!host_matches("10.0.0.0/8", "127.0.0.1"));
        assert!(host_matches("10.0.0.1,127.0.0.1", "127.0.0.1"));
        assert!(host_matches("proxy-127.0.0.1", "127.0.0.1"));
        assert!(host_matches("::1", "::1"));
        assert!(host_matches("::1/128", "::1"));
        assert!(!host_matches("::1/128", "::2"));
    }

    #[test]
    fn host_rule_gates_protections() {
        let mut st = default_state();
        st.protects = "read user bob 10.0.0.1 //...\n".to_string();
        assert_eq!(protection_for(&st, "bob", "//depot/a.txt"), Some("none"));
        CLIENT_HOST.with(|h| *h.borrow_mut() = "10.0.0.1".to_string());
        assert_eq!(protection_for(&st, "bob", "//depot/a.txt"), Some("read"));
        CLIENT_HOST.with(|h| h.borrow_mut().clear());
    }

    #[test]
    fn official_ticket_response_matches_derived_vectors() {
        // Captured from the shipped p4 2025.2 client at API level 61: the
        // response binds the first digest to the client's daddr.
        assert_eq!(
            official_ticket_response(
                "aa49129cd0e5155c263e4306d23ef608",
                "e6ef3a0c55f0e26247bf190674bbd922",
                "127.0.0.1:24002"
            ),
            "2DB5508FEAAE0FC9FFE3C6AD53ED3CC8"
        );
        assert_eq!(
            official_ticket_response(
                "6d6759372ec17d0689656ba6dbe2754c",
                "6ff3a21fe5c5de1cd10a2632961a62df",
                "127.0.0.1:24006"
            ),
            "EBFA34CB14F341F6CC9554DBF0A49E5A"
        );
        // API <= 28 (no address binding) still produces the first digest.
        assert_eq!(
            official_ticket_response_unbound(
                "TRACE-CHALLENGE-1234",
                "1a0265314eced9dc2195e6e0425878a8"
            ),
            "EDBDA0A086ACD0BBA2EB03FBDDA4D4EA"
        );
        // The original captured sample from the task: serverAddress was
        // 127.0.0.1:1988 but the client's daddr was 127.0.0.1:1989, and the
        // response binds to that daddr.
        assert_eq!(
            official_ticket_response(
                "forcecraft.fixed.ticket.challenge.v1",
                "1a0265314eced9dc2195e6e0425878a8",
                "127.0.0.1:1989"
            ),
            "8CDF2A25F59DA5045946D5581F498306"
        );
    }

    #[test]
    fn describe_summary_classifies_changed_lines() {
        assert_eq!(
            diff_summary_counts("a\nb\nc\n", "a\nB\nc\n"),
            (0, 0, 0, 0, 1, 1, 1)
        );
        assert_eq!(
            diff_summary_counts("a\nc\n", "a\nb\nc\n"),
            (1, 1, 0, 0, 0, 0, 0)
        );
        assert_eq!(
            diff_summary_counts("a\nb\nc\n", "a\nc\n"),
            (0, 0, 1, 1, 0, 0, 0)
        );
    }

    #[test]
    fn annotate_alignment_keeps_unchanged_lines() {
        let old = ["a".to_string(), "b".to_string(), "c".to_string()];
        let new = [
            "a".to_string(),
            "B".to_string(),
            "c".to_string(),
            "d".to_string(),
        ];
        assert_eq!(lcs_line_matches(&old, &new), vec![(0, 0), (2, 2)]);
    }

    #[test]
    fn both_ticket_algorithms_are_accepted() {
        let mut st = default_state();
        st.tickets.insert("bob".to_string(), "ABC123".to_string());
        st.ticket_expiry
            .insert("bob".to_string(), unix_now() + 60);
        let state = Arc::new(RwLock::new(st));
        let challenge = "0123456789abcdef0123456789abcdef";
        let daddr = "127.0.0.1:1666";
        let official = official_ticket_response(challenge, "ABC123", daddr);
        let unbound = official_ticket_response_unbound(challenge, "ABC123");
        let legacy = fcc_ticket_response(challenge, "ABC123");
        assert_ne!(official, unbound);
        assert_ne!(official, legacy);
        assert!(validate_ticket_response(&state, "bob", &official, challenge, daddr));
        // Older clients and fcc (no daddr) are still accepted.
        assert!(validate_ticket_response(&state, "bob", &unbound, challenge, daddr));
        assert!(validate_ticket_response(&state, "bob", &legacy, challenge, ""));
        assert!(!validate_ticket_response(&state, "bob", "00112233", challenge, daddr));
    }

    #[test]
    fn response_captured_under_another_challenge_is_rejected() {
        let mut st = default_state();
        st.tickets.insert("bob".to_string(), "ABC123".to_string());
        st.ticket_expiry
            .insert("bob".to_string(), unix_now() + 60);
        let state = Arc::new(RwLock::new(st));
        let daddr = "127.0.0.1:1666";
        let captured = official_ticket_response("challenge-one", "ABC123", daddr);
        assert!(validate_ticket_response(&state, "bob", &captured, "challenge-one", daddr));
        // Replaying the captured answer against a fresh challenge must fail,
        // even when the client address is the same.
        assert!(!validate_ticket_response(&state, "bob", &captured, "challenge-two", daddr));
        // Same for fcc's derivation.
        let captured_fcc = fcc_ticket_response("challenge-one", "ABC123");
        assert!(validate_ticket_response(&state, "bob", &captured_fcc, "challenge-one", ""));
        assert!(!validate_ticket_response(&state, "bob", &captured_fcc, "challenge-two", ""));
        // A response bound to another address does not validate.
        assert!(!validate_ticket_response(
            &state,
            "bob",
            &captured,
            "challenge-one",
            "127.0.0.1:1667"
        ));
        // Empty challenge or response never authenticates.
        assert!(!validate_ticket_response(&state, "bob", &captured, "", daddr));
        assert!(!validate_ticket_response(&state, "bob", "", "challenge-one", daddr));
    }

    #[test]
    fn empty_or_expired_tickets_fail_closed() {
        let mut st = default_state();
        st.tickets.insert("bob".to_string(), "ABC123".to_string());
        st.ticket_expiry.insert("bob".to_string(), 1);
        let state = Arc::new(RwLock::new(st));
        let challenge = "0123456789abcdef0123456789abcdef";
        let daddr = "127.0.0.1:1666";
        let response = official_ticket_response(challenge, "ABC123", daddr);
        assert!(!validate_ticket_response(&state, "bob", &response, challenge, daddr));
        assert!(!validate_ticket_response(&state, "alice", &response, challenge, daddr));
    }

    #[test]
    fn level_somewhere_works_before_any_files_exist() {
        let st = protected("open user bob * //...\n");
        assert!(has_level_somewhere(&st, "bob", 3));
        assert!(!has_level_somewhere(&st, "carol", 3));
    }

    #[test]
    fn admin_is_not_super() {
        let st = protected("admin user alice * //...\n");
        assert!(is_admin_user(&st, "alice"));
        assert!(!is_super_user(&st, "alice"));
        let st = protected("super user bob * //...\n");
        assert!(is_super_user(&st, "bob"));
    }

    #[test]
    fn exclusions_and_legacy_dashes_revoke_super() {
        let st = protected(
            "super user alice * //...\nsuper user * * -//...\n",
        );
        assert!(!is_super_user(&st, "alice"));
        let st = protected("-super user alice * //...\n");
        assert!(!is_super_user(&st, "alice"));
    }

    #[test]
    fn empty_protections_follow_reference_security_level() {
        let st = default_state();
        assert_eq!(protection_for(&st, "alice", "//depot/x"), Some("write"));
        assert!(has_read_access(&st, "alice", "//depot/x"));
        assert!(!is_super_user(&st, "alice"));

        let mut secured = default_state();
        secured
            .config
            .insert("security".to_string(), "1".to_string());
        assert_eq!(protection_for(&secured, "alice", "//depot/x"), Some("none"));
        assert!(!has_read_access(&secured, "alice", "//depot/x"));
    }

    #[test]
    fn protection_star_does_not_cross_directories() {
        let st = protected("write user bob * //depot/public/*\n");
        assert!(has_write_access(&st, "bob", "//depot/public/a.txt"));
        assert!(!has_write_access(
            &st,
            "bob",
            "//depot/public/secret/a.txt"
        ));
        let st = protected("read user bob * //depot/.../*.txt\n");
        assert!(has_read_access(&st, "bob", "//depot/a/b/c.txt"));
        assert!(!has_read_access(&st, "bob", "//depot/a/b/c.txt.bak"));
        let st = protected("write user bob * //depot/a*\n");
        assert!(has_write_access(&st, "bob", "//depot/abc"));
        assert!(!has_write_access(&st, "bob", "//depot/bc"));
    }

    #[test]
    fn group_owners_are_not_members() {
        let mut st = protected("write group g * //...\n");
        st.groups.insert(
            "g".to_string(),
            GroupRecord {
                name: "g".to_string(),
                description: String::new(),
                max_results: String::new(),
                owners: vec!["alice".to_string()],
                users: vec!["bob".to_string()],
                subgroups: Vec::new(),
            },
        );
        assert_eq!(protection_for(&st, "alice", "//depot/x"), Some("none"));
        assert_eq!(protection_for(&st, "bob", "//depot/x"), Some("write"));
    }

    #[test]
    fn branch_right_denial_is_detected() {
        let st = protected(
            "write user bob * //...\n=branch user bob * -//depot/x\n",
        );
        assert!(right_denied(&st, "bob", "//depot/x", "branch"));
        assert!(!right_denied(&st, "bob", "//depot/y", "branch"));
        assert!(has_write_access(&st, "bob", "//depot/x"));
    }

    #[test]
    fn security_config_is_parsed_strictly() {
        let mut st = default_state();
        st.config.insert("security".to_string(), " 2 ".to_string());
        assert_eq!(configured_security(&st), 2);
        st.config.insert("security".to_string(), "99".to_string());
        assert_eq!(configured_security(&st), 6);
        st.config.insert("security".to_string(), "2x".to_string());
        assert_eq!(configured_security(&st), 0);
        st.config.remove("security");
        assert_eq!(configured_security(&st), 0);
    }

    #[test]
    fn exclusion_cannot_grant_super() {
        let st = protected("super user bob * -//...\n");
        assert!(!is_super_user(&st, "bob"));
    }

    #[test]
    fn list_users_see_names_but_not_contents() {
        let st = protected("list user bob * //...\n");
        assert!(has_list_access(&st, "bob", "//depot/a.txt"));
        assert!(!has_read_access(&st, "bob", "//depot/a.txt"));
    }

    #[test]
    fn unload_and_reload_client_roundtrips_the_spec() {
        let mut st = default_state();
        let spec = "# A ForceCraft Client Specification.\n\nClient:\tws1\n\nOwner:\talice\n\nRoot:\t/work\n";
        st.clients.insert("ws1".to_string(), spec.to_string());
        unload_object(&mut st, UnloadKind::Client, "ws1", "alice").unwrap();
        assert!(!st.clients.contains_key("ws1"));
        assert_eq!(st.archived_clients["ws1"].spec, spec);
        assert_eq!(st.archived_clients["ws1"].owner, "alice");
        reload_object(&mut st, UnloadKind::Client, "ws1", "alice").unwrap();
        assert_eq!(st.clients["ws1"], spec);
        assert!(st.archived_clients.is_empty());
    }

    #[test]
    fn unloading_a_label_keeps_tagged_content_and_revisions() {
        let mut st = default_state();
        st.label_specs.insert(
            "rel".to_string(),
            LabelRecord {
                name: "rel".to_string(),
                owner: "alice".to_string(),
                time: 1,
                description: "release".to_string(),
                options: "unlocked noautoreload".to_string(),
                view: "//depot/...".to_string(),
            },
        );
        st.labels
            .insert("rel".to_string(), vec!["//depot/a.txt".to_string()]);
        st.label_revs.insert(
            "rel".to_string(),
            HashMap::from([("//depot/a.txt".to_string(), 3u32)]),
        );
        unload_object(&mut st, UnloadKind::Label, "rel", "alice").unwrap();
        assert!(!st.label_specs.contains_key("rel"));
        assert!(st.labels.contains_key("rel"));
        assert_eq!(st.label_revs["rel"]["//depot/a.txt"], 3);
        assert_eq!(st.archived_labels["rel"].record.description, "release");
        reload_object(&mut st, UnloadKind::Label, "rel", "alice").unwrap();
        assert_eq!(st.label_specs["rel"].view, "//depot/...");
        assert!(st.labels.contains_key("rel"));
    }

    #[test]
    fn unload_and_reload_stream_roundtrips_the_record() {
        let mut st = default_state();
        st.streams.insert(
            "//depot/dev".to_string(),
            StreamRecord {
                name: "//depot/dev".to_string(),
                owner: "alice".to_string(),
                time: 2,
                description: "dev".to_string(),
                kind: "development".to_string(),
                parent: "//depot/main".to_string(),
                ..StreamRecord::default()
            },
        );
        unload_object(&mut st, UnloadKind::Stream, "//depot/dev", "alice").unwrap();
        assert!(!st.streams.contains_key("//depot/dev"));
        assert_eq!(st.archived_streams["//depot/dev"].record.kind, "development");
        reload_object(&mut st, UnloadKind::Stream, "//depot/dev", "alice").unwrap();
        assert_eq!(st.streams["//depot/dev"].parent, "//depot/main");
        assert!(st.archived_streams.is_empty());
    }

    #[test]
    fn only_the_owner_or_super_user_can_unload_or_reload() {
        let mut st = protected("open user bob * //...\n");
        st.label_specs.insert(
            "rel".to_string(),
            LabelRecord {
                name: "rel".to_string(),
                owner: "alice".to_string(),
                ..LabelRecord::default()
            },
        );
        assert!(unload_object(&mut st, UnloadKind::Label, "rel", "bob").is_err());
        assert!(st.label_specs.contains_key("rel"));
        unload_object(&mut st, UnloadKind::Label, "rel", "alice").unwrap();
        assert!(reload_object(&mut st, UnloadKind::Label, "rel", "bob").is_err());
        assert!(st.archived_labels.contains_key("rel"));
        reload_object(&mut st, UnloadKind::Label, "rel", "alice").unwrap();

        // A super user can act on another owner's object.
        let mut st = protected("super user bob * //...\n");
        st.streams.insert(
            "//depot/dev".to_string(),
            StreamRecord {
                name: "//depot/dev".to_string(),
                owner: "alice".to_string(),
                ..StreamRecord::default()
            },
        );
        unload_object(&mut st, UnloadKind::Stream, "//depot/dev", "bob").unwrap();
        reload_object(&mut st, UnloadKind::Stream, "//depot/dev", "bob").unwrap();
    }

    #[test]
    fn unload_and_reload_reject_duplicate_state() {
        let mut st = default_state();
        st.clients.insert("ws1".to_string(), "Client:\tws1\n\nOwner:\talice\n".to_string());
        assert!(reload_object(&mut st, UnloadKind::Client, "ws1", "alice").is_err());
        unload_object(&mut st, UnloadKind::Client, "ws1", "alice").unwrap();
        assert!(unload_object(&mut st, UnloadKind::Client, "ws1", "alice").is_err());
        assert!(reload_object(&mut st, UnloadKind::Label, "missing", "alice").is_err());
    }
}

#[cfg(test)]
mod audit_tests {
    use super::*;

    /// Audit configuration is process-wide (`FORCECRAFT_AUDIT_LOG` and the
    /// cached file handle), so the audit tests run one at a time. Other tests
    /// that drive `handle_client` must take this lock too.
    pub(super) static AUDIT_TEST_LOCK: Mutex<()> = Mutex::new(());

    struct MemStream {
        input: std::io::Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl Read for MemStream {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for MemStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.output.write(buf)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl ClientIo for MemStream {
        fn finish(&mut self) {}
        fn set_timeout(&mut self, _timeout: Option<Duration>) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "forcecraft-audit-{tag}-{}",
            random_hex(8)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn request(func: &str, user: &str, client: &str) -> Message {
        let mut message = Message::new();
        message.put("func", func).put("user", user).put("client", client);
        message
    }

    /// Run one connection over `messages` and return once it ends.
    fn run(root: &std::path::Path, state: &Arc<RwLock<State>>, messages: &[Message]) {
        let root = root.to_string_lossy().into_owned();
        let mut input = Vec::new();
        for message in messages {
            input.extend(encode(message));
        }
        let stream = MemStream {
            input: std::io::Cursor::new(input),
            output: Vec::new(),
        };
        let (persist, _batches) = spawn_persist_writer(root.clone(), Arc::clone(state));
        let monitors = Arc::new(Mutex::new(Vec::new()));
        let cert_map: Option<Arc<ClientCertMap>> = None;
        let admission = Arc::new(AdmissionStats::default());
        handle_client(
            stream, None, None, &root, state, &monitors, 1, &persist, false, cert_map,
            &admission,
        )
        .unwrap();
    }

    fn audit_lines(path: &std::path::Path) -> Vec<serde_json::Value> {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).expect("audit line is JSON"))
            .collect()
    }

    fn start_audit(log: &std::path::Path) {
        std::env::set_var("FORCECRAFT_AUDIT_LOG", log);
        std::env::remove_var("FORCECRAFT_AUDIT_MAX_BYTES");
        std::env::remove_var("FORCECRAFT_AUDIT_MAX_BACKUPS");
        reset_audit_log_for_tests();
    }

    fn stop_audit() {
        std::env::remove_var("FORCECRAFT_AUDIT_LOG");
        std::env::remove_var("FORCECRAFT_AUDIT_MAX_BYTES");
        std::env::remove_var("FORCECRAFT_AUDIT_MAX_BACKUPS");
        stop_replication_env();
        reset_audit_log_for_tests();
    }

    fn stop_replication_env() {
        std::env::remove_var("FORCECRAFT_ALLOW_PLAIN_REPLICATION");
        std::env::remove_var("FORCECRAFT_REPL_SECRET");
        std::env::remove_var("FORCECRAFT_REPL_ALLOW_LEGACY");
    }

    #[test]
    fn denied_noop_and_applied_requests_get_distinct_results() {
        let _serial = AUDIT_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let root = temp_root("mixed");
        let log = root.join("audit.log");
        start_audit(&log);

        // `alice` is super through the protections table; `bob` may write but
        // may not administer. A legacy plaintext password keeps the login path
        // simple.
        let state = Arc::new(RwLock::new(default_state()));
        {
            let mut st = state.write_ok();
            st.protects = "super user alice * //...\nwrite user bob * //...\n".to_string();
            st.passwords.insert("alice".to_string(), "plain".to_string());
        }

        let valid = "TypeMap:\n\ttext //depot/...\n".to_string();
        let invalid = "TypeMap:\n\tbogus //depot/...\n".to_string();

        let mut denied = request("user-typemap", "bob", "wsb");
        denied.put("", "-i");

        let mut accepted = request("dm-UpdateTypeMapSpec", "alice", "wsa");
        accepted.put("data", valid.as_str());

        // A map-backed accepted mutation (client spec insert).
        let mut client_spec = request("dm-UpdateClientSpec", "alice", "wsa");
        client_spec.put("data", "Client:\twsa\n\nOwner:\talice\n\nRoot:\t/ws/a\n");

        // Rejected by typemap validation before any write.
        let mut rejected = request("dm-UpdateTypeMapSpec", "alice", "wsa");
        rejected.put("data", invalid.as_str());

        let mut login = request("dm-Login", "alice", "wsa");
        login.put("data", "plain");

        // Same table again: accepted but nothing changes.
        let mut noop = request("dm-UpdateTypeMapSpec", "alice", "wsa");
        noop.put("data", valid.as_str());

        // No release frame: the connection simply ends after the last request,
        // whose audit record must still be flushed.
        run(
            &root,
            &state,
            &[denied, accepted, client_spec, rejected, login, noop],
        );

        let lines = audit_lines(&log);
        assert_eq!(lines.len(), 6, "{lines:#?}");
        let func = |index: usize| lines[index]["func"].as_str().unwrap();
        let result = |index: usize| lines[index]["result"].as_str().unwrap();

        assert_eq!(func(0), "user-typemap");
        assert_eq!(lines[0]["user"], "bob");
        assert_eq!(lines[0]["args"], "-i");
        assert_eq!(result(0), AUDIT_NO_STATE_CHANGE);

        assert_eq!(func(1), "dm-UpdateTypeMapSpec");
        assert_eq!(result(1), AUDIT_STATE_CHANGED);

        assert_eq!(func(2), "dm-UpdateClientSpec");
        assert_eq!(result(2), AUDIT_STATE_CHANGED);

        assert_eq!(func(3), "dm-UpdateTypeMapSpec");
        assert_eq!(result(3), AUDIT_NO_STATE_CHANGE);

        assert_eq!(func(4), "login");
        assert_eq!(lines[4]["user"], "alice");
        assert_eq!(result(4), AUDIT_STATE_CHANGED);

        assert_eq!(func(5), "dm-UpdateTypeMapSpec");
        assert_eq!(result(5), AUDIT_NO_STATE_CHANGE);

        // No field values or password material ever reach the positional args.
        assert!(lines
            .iter()
            .all(|line| !line["args"].as_str().unwrap().contains("plain")));
        assert_eq!(state.read_ok().typemap, "text //depot/...");

        stop_audit();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn direct_loadstate_record_carries_a_result_and_no_secret() {
        let _serial = AUDIT_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let root = temp_root("loadstate");
        let log = root.join("audit.log");
        start_audit(&log);
        let secret = "repl-secret-do-not-log";
        std::env::set_var("FORCECRAFT_ALLOW_PLAIN_REPLICATION", "1");
        std::env::set_var("FORCECRAFT_REPL_SECRET", secret);
        std::env::set_var("FORCECRAFT_REPL_ALLOW_LEGACY", "1");

        let state = Arc::new(RwLock::new(default_state()));
        let mut snapshot = default_state();
        snapshot
            .counters
            .insert("change".to_string(), "7".to_string());
        let data = serde_json::to_string(&snapshot).unwrap();
        // The legacy opt-in puts the shared secret on the frame; the audit line
        // must still record only the function name.
        let load = forcecraft::repl::loadstate_request(secret, &data, true);

        run(&root, &state, &[load]);

        let lines = audit_lines(&log);
        assert_eq!(lines.len(), 1, "{lines:#?}");
        assert_eq!(lines[0]["func"], "fc-loadstate");
        assert_eq!(lines[0]["result"], AUDIT_STATE_CHANGED);
        assert_eq!(lines[0]["args"], "");
        let raw = std::fs::read_to_string(&log).unwrap();
        assert!(!raw.contains(secret), "audit log leaked the secret: {raw}");
        assert_eq!(state.read_ok().counters.get("change").unwrap(), "7");

        stop_audit();
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod parity_tests {
    use super::*;

    #[test]
    fn branch_view_maps_exact_and_wildcard_paths() {
        assert_eq!(
            map_branch_path("//depot/a.txt", "//depot/b.txt", "//depot/b.txt"),
            Some("//depot/a.txt".to_string())
        );
        assert_eq!(
            map_branch_path("//depot/main/...", "//depot/dev/...", "//depot/dev/src/x.c"),
            Some("//depot/main/src/x.c".to_string())
        );
        assert_eq!(
            map_branch_path("//depot/main/...", "//depot/dev/...", "//depot/dev"),
            Some("//depot/main".to_string())
        );
        assert_eq!(
            map_branch_path("//depot/main/...", "//depot/dev/...", "//depot/development/x"),
            None
        );
    }

    fn fstat_record(content: &[u8]) -> FileRecord {
        FileRecord {
            head_rev: 3,
            head_action: "edit".to_string(),
            head_type: "text".to_string(),
            head_time: 0,
            head_change: 3,
            head_mod_time: 0,
            client_file: String::new(),
            content: content.to_vec(),
            content_id: String::new(),
            content_size: 0,
            content_digest: String::new(),
            revisions: Vec::new(),
            history_lazy: false,
        }
    }

    fn opened_file(depot: &str, client: &str, local: &str, locked: bool) -> OpenedFile {
        OpenedFile {
            depot_file: depot.to_string(),
            action: "edit".to_string(),
            local_file: local.to_string(),
            change: 0,
            locked,
            client: client.to_string(),
            file_type: String::new(),
        }
    }

    #[test]
    fn move_arguments_skip_option_values_and_use_the_last_two_paths() {
        let args: Vec<&[u8]> = vec![
            b"-c", b"123", b"-t", b"text", b"-f", b"old.txt", b"new.txt",
        ];
        let request = parse_move_args(&args).unwrap();
        assert_eq!(request.from, "old.txt");
        assert_eq!(request.to, "new.txt");
        assert!(!request.preview);
        assert_eq!(request.change, Some(123));
        assert_eq!(request.filetype.as_deref(), Some("text"));

        let args: Vec<&[u8]> = vec![b"-n", b"src/a.c", b"src/b.c"];
        let request = parse_move_args(&args).unwrap();
        assert_eq!(request.from, "src/a.c");
        assert_eq!(request.to, "src/b.c");
        assert!(request.preview);

        let args: Vec<&[u8]> = vec![b"--parallel=4", b"a", b"b", b"c"];
        let request = parse_move_args(&args).unwrap();
        assert_eq!(request.from, "b");
        assert_eq!(request.to, "c");

        let args: Vec<&[u8]> = vec![b"-n", b"only-one"];
        assert!(parse_move_args(&args).is_none());
    }

    #[test]
    fn fstat_size_and_digest_come_from_head_content() {
        let rec = fstat_record(b"abc");
        assert_eq!(fstat_size_and_digest(&rec), (3, "900150983CD24FB0D6963F7D28E17F72".to_string()));
        let empty = fstat_record(b"");
        assert_eq!(fstat_size_and_digest(&empty), (0, "D41D8CD98F00B204E9800998ECF8427E".to_string()));
    }

    #[test]
    fn fstat_have_revision_is_per_client_and_uses_the_stored_revision() {
        let mut have = DirtyMap::new();
        let mut have_rev = DirtyMap::new();
        have.insert(have_key("ws1", "//depot/a.txt"), "/ws1/a.txt".to_string());
        have_rev.insert(have_key("ws1", "//depot/a.txt"), 2);
        have_rev.insert(have_key("ws2", "//depot/a.txt"), 1);
        assert_eq!(fstat_have_rev(&have, &have_rev, "ws1", "//depot/a.txt", 5), Some(2));
        assert_eq!(fstat_have_rev(&have, &have_rev, "ws2", "//depot/a.txt", 5), Some(1));
        assert_eq!(fstat_have_rev(&have, &have_rev, "ws3", "//depot/a.txt", 5), None);
    }

    #[test]
    fn fstat_legacy_have_falls_back_to_head_revision() {
        let mut have = DirtyMap::new();
        have.insert(have_key("ws1", "//depot/a.txt"), "/ws1/a.txt".to_string());
        assert_eq!(
            fstat_have_rev(&have, &DirtyMap::new(), "ws1", "//depot/a.txt", 5),
            Some(5)
        );
    }

    #[test]
    fn fstat_open_report_separates_our_lock_from_other_clients() {
        let mut clients = HashMap::new();
        clients.insert(
            "ws1".to_string(),
            "Client:\tws1\n\nOwner:\talice\n\nRoot:\t/ws1\n".to_string(),
        );
        clients.insert(
            "ws2".to_string(),
            "Client:\tws2\n\nOwner:\tbob\n\nRoot:\t/ws2\n".to_string(),
        );
        let mut opened = HashMap::new();
        opened.insert(
            "/ws1/a.txt".to_string(),
            opened_file("//depot/a.txt", "ws1", "/ws1/a.txt", true),
        );
        opened.insert(
            "/ws2/a.txt".to_string(),
            opened_file("//depot/a.txt", "ws2", "/ws2/a.txt", true),
        );
        opened.insert(
            "/ws2/b.txt".to_string(),
            opened_file("//depot/a.txt", "ws2", "/ws2/b.txt", false),
        );
        let report = opened_report(&opened, &clients, "ws1", "alice", "//depot/a.txt");
        assert!(report.our_lock);
        assert!(report.other_lock);
        assert_eq!(report.other_open, 1);

        let report = opened_report(&opened, &clients, "ws2", "bob", "//depot/a.txt");
        assert!(report.our_lock);
        assert!(report.other_lock);
        assert_eq!(report.other_open, 1);
    }

    #[test]
    fn fstat_open_report_attributes_legacy_records_by_root_or_owner() {
        let mut clients = HashMap::new();
        clients.insert(
            "ws1".to_string(),
            "Client:\tws1\n\nOwner:\talice\n\nRoot:\t/ws1\n".to_string(),
        );
        clients.insert(
            "ws2".to_string(),
            "Client:\tws2\n\nOwner:\tbob\n\nRoot:\t/ws2\n".to_string(),
        );
        let mut opened = HashMap::new();
        opened.insert(
            "/ws1/a.txt".to_string(),
            opened_file("//depot/a.txt", "", "/ws1/a.txt", false),
        );
        opened.insert(
            "/ws2/a.txt".to_string(),
            opened_file("//depot/a.txt", "", "/ws2/a.txt", false),
        );
        let report = opened_report(&opened, &clients, "ws1", "alice", "//depot/a.txt");
        assert!(!report.our_lock);
        assert!(!report.other_lock);
        assert_eq!(report.other_open, 1);

        // With no root match, a single client owned by the user is used.
        let mut opened = HashMap::new();
        opened.insert(
            "/somewhere/a.txt".to_string(),
            opened_file("//depot/a.txt", "", "/somewhere/a.txt", false),
        );
        let report = opened_report(&opened, &clients, "ws2", "bob", "//depot/a.txt");
        assert!(!report.our_lock);
        assert_eq!(report.other_open, 0);
    }
}

#[cfg(test)]
mod metadata_read_tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("forcecraft-reads-{name}-{nanos}"));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn record(rev: u32, change: u32, action: &str, time: i64) -> FileRecord {
        // No blob reference: these tests exercise metadata selection, and an
        // empty body prints without touching the content store.
        let content_id = String::new();
        let content_digest = format!("{rev:032X}");
        FileRecord {
            head_rev: rev,
            head_action: action.to_string(),
            head_type: "text".to_string(),
            head_time: time,
            head_change: change,
            head_mod_time: time,
            content_id: content_id.clone(),
            content_size: 7,
            content_digest: content_digest.clone(),
            revisions: vec![Revision {
                rev,
                action: action.to_string(),
                change,
                time,
                content_id,
                content_size: 7,
                content_digest,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn populated_state() -> State {
        let mut state = default_state();
        state
            .files
            .insert("//depot/a.txt".to_string(), record(1, 1, "add", 1_700_000_001));
        state.files.insert(
            "//depot/dir/b.txt".to_string(),
            record(2, 2, "edit", 1_700_000_002),
        );
        state.files.insert(
            "//depot/dir/c.bin".to_string(),
            record(1, 3, "add", 1_700_000_003),
        );
        state.files.insert(
            "//depot/other/d.txt".to_string(),
            record(1, 4, "add", 1_700_000_004),
        );
        state.labels.insert(
            "rel".to_string(),
            vec!["//depot/a.txt".to_string(), "//depot/dir/b.txt".to_string()],
        );
        state
    }

    fn persisted(name: &str, state: &mut State) -> (std::path::PathBuf, String) {
        let root = scratch(name);
        let root_s = root.to_string_lossy().into_owned();
        metadata::save(&root_s, state).unwrap();
        (root, root_s)
    }

    fn listing(records: &[(String, FileRecord)]) -> Vec<(String, u32, String, u32, String)> {
        records
            .iter()
            .map(|(depot, record)| {
                (
                    depot.clone(),
                    record.head_rev,
                    record.head_action.clone(),
                    record.head_change,
                    record.head_type.clone(),
                )
            })
            .collect()
    }

    fn paths(records: &[(String, FileRecord)]) -> Vec<String> {
        records.iter().map(|(depot, _)| depot.clone()).collect()
    }

    #[test]
    fn store_prefix_and_exact_lookups_match_the_state() {
        let mut state = populated_state();
        let (root, root_s) = persisted("matching", &mut state);
        let state = Arc::new(RwLock::new(state));

        for patterns in [
            vec!["//depot/dir/...".to_string()],
            vec!["//depot/a.txt".to_string()],
            vec![
                "//depot/a.txt".to_string(),
                "//depot/other/...".to_string(),
            ],
        ] {
            let store = read_selected(&state, &root_s, "alice", &patterns, true);
            let legacy = read_selected(&state, &root_s, "alice", &patterns, false);
            assert_eq!(listing(&store), listing(&legacy), "patterns {patterns:?}");
            assert!(!store.is_empty());
        }
        assert!(paths(&read_selected(
            &state,
            &root_s,
            "alice",
            &["//depot/dir/...".to_string()],
            true,
        ))
        .iter()
        .all(|path| path.starts_with("//depot/dir/")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn store_results_are_ordered_and_filtered_by_access() {
        let mut state = populated_state();
        state.protects = "write alice * * //...\nread alice * * -//depot/dir/c.bin\n".to_string();
        let (root, root_s) = persisted("access", &mut state);
        let state = Arc::new(RwLock::new(state));
        let patterns = vec!["//depot/...".to_string()];

        let store = read_selected(&state, &root_s, "alice", &patterns, true);
        let legacy = read_selected(&state, &root_s, "alice", &patterns, false);
        assert_eq!(listing(&store), listing(&legacy));
        assert_eq!(
            paths(&store),
            vec![
                "//depot/a.txt".to_string(),
                "//depot/dir/b.txt".to_string(),
                "//depot/other/d.txt".to_string(),
            ]
        );
        assert!(!paths(&store).contains(&"//depot/dir/c.bin".to_string()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn flag_off_and_missing_store_keep_the_snapshot_path() {
        let previous = std::env::var("FORCECRAFT_METADATA_STORE").ok();
        std::env::remove_var("FORCECRAFT_METADATA_STORE");
        assert!(!metadata_store_reads());
        if let Some(value) = previous {
            std::env::set_var("FORCECRAFT_METADATA_STORE", value);
        }

        let state = populated_state();
        let patterns = vec!["//depot/dir/...".to_string()];
        // No database on disk: the store cannot answer and the snapshot wins.
        let root = scratch("missing");
        let root_s = root.to_string_lossy().into_owned();
        let state = Arc::new(RwLock::new(state));
        let missing = read_selected(&state, &root_s, "alice", &patterns, true);
        assert_eq!(
            paths(&missing),
            vec![
                "//depot/dir/b.txt".to_string(),
                "//depot/dir/c.bin".to_string(),
            ]
        );

        // Flag off after a save still returns exactly the snapshot result.
        let mut state = populated_state();
        let (root, root_s) = persisted("flag-off", &mut state);
        let state = Arc::new(RwLock::new(state));
        assert_eq!(
            listing(&read_selected(&state, &root_s, "alice", &patterns, false)),
            listing(&read_selected(&state, &root_s, "alice", &patterns, true))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn filelog_and_print_metadata_can_come_from_the_store() {
        struct FlagGuard(Option<String>);
        impl Drop for FlagGuard {
            fn drop(&mut self) {
                match self.0.take() {
                    Some(value) => std::env::set_var("FORCECRAFT_METADATA_STORE", value),
                    None => std::env::remove_var("FORCECRAFT_METADATA_STORE"),
                }
            }
        }

        let previous = std::env::var("FORCECRAFT_METADATA_STORE").ok();
        let _guard = FlagGuard(previous);

        let mut state = populated_state();
        let (root, root_s) = persisted("lazy-history", &mut state);
        let flags = metadata::Flags {
            lazy_revisions: true,
            store: true,
            shadow: false,
            shadow_sample: 1,
            shadow_store: false,
            shadow_store_sample: 1,
            stats_secs: 0,
        };
        let mut loaded = metadata::load(&root_s).expect("persisted state");
        assert_eq!(metadata::apply_lazy_revisions(&mut loaded, &flags), 4);
        assert!(loaded
            .files
            .get("//depot/a.txt")
            .unwrap()
            .revisions
            .is_empty());
        let state = Arc::new(RwLock::new(loaded));

        std::env::set_var("FORCECRAFT_METADATA_STORE", "1");
        // The snapshot history is lazy, so these outputs prove the handlers
        // read the store instead of the in-memory records.
        let mut log = Vec::new();
        let mut log_msg = Message::new();
        log_msg.put("", "//depot/a.txt");
        send_filelog(&mut log, &state, &root_s, "//depot/a.txt", &log_msg, "alice").unwrap();
        let log_text = String::from_utf8_lossy(&log);
        assert!(log_text.contains("//depot/a.txt"));
        assert!(log_text.contains("change 1"));

        let mut printed = Vec::new();
        let mut print_msg = Message::new();
        print_msg.put("", "//depot/a.txt");
        send_print(&mut printed, &state, &root_s, "alice", &print_msg).unwrap();
        let print_text = String::from_utf8_lossy(&printed);
        assert!(print_text.contains("//depot/a.txt"));
        assert!(print_text.contains("#1"));

        // Print labels resolve through the store too.
        let print_files = print_store_files(
            &state,
            &root_s,
            &["@rel".to_string()],
            true,
            true,
        )
        .expect("store-backed label");
        assert_eq!(print_files.len(), 2);
        assert!(print_files.contains_key("//depot/dir/b.txt"));

        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod persistence_commit_tests {
    use super::*;
    use std::io::Cursor;

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "forcecraft-commit-{tag}-{}",
            random_hex(8)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A connection stream over an in-memory request and a shared response
    /// buffer so a test can inspect the frames the server wrote.
    struct MemStream {
        input: Cursor<Vec<u8>>,
        output: Arc<Mutex<Vec<u8>>>,
    }

    impl Read for MemStream {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for MemStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.output.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl ClientIo for MemStream {
        fn finish(&mut self) {}
        fn set_timeout(&mut self, _timeout: Option<Duration>) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn decode_all(bytes: &[u8]) -> Vec<Message> {
        let mut reader = Cursor::new(bytes);
        let mut messages = Vec::new();
        while let Some(message) = decode(&mut reader).unwrap() {
            messages.push(message);
        }
        messages
    }

    fn store_typemap(state: &Arc<RwLock<State>>, table: &str) {
        state.write_ok().typemap = table.to_string();
    }

    /// Run one connection over `messages` and return the response frames.
    fn run_connection(
        root: &str,
        state: &Arc<RwLock<State>>,
        persist: &PersistSender,
        messages: &[Message],
    ) -> Vec<u8> {
        let mut input = Vec::new();
        for message in messages {
            input.extend(encode(message));
        }
        let output = Arc::new(Mutex::new(Vec::new()));
        let stream = MemStream {
            input: Cursor::new(input),
            output: Arc::clone(&output),
        };
        let monitors = Arc::new(Mutex::new(Vec::new()));
        let cert_map: Option<Arc<ClientCertMap>> = None;
        let admission = Arc::new(AdmissionStats::default());
        handle_client(
            stream, None, None, root, state, &monitors, 1, persist, false, cert_map,
            &admission,
        )
        .unwrap();
        let bytes = output.lock().unwrap().clone();
        bytes
    }

    /// A release that receives `Ok` from the writer must already have committed
    /// the mutation to SQLite, not merely queued it.
    #[test]
    fn commit_ticket_reports_only_after_the_sqlite_commit() {
        let root = temp_root("durable");
        let root_str = root.to_string_lossy().into_owned();
        let state = Arc::new(RwLock::new(default_state()));
        store_typemap(&state, "text //depot/...");
        let (persist, batches) =
            spawn_persist_writer_with_window(root_str.clone(), Arc::clone(&state), Duration::ZERO);

        let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
        persist.send(PersistRequest::Commit(ack_tx)).unwrap();
        assert_eq!(
            ack_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            CommitOutcome::Committed,
            "the commit ticket must succeed"
        );

        let loaded = metadata::load(&root_str).expect("state is durable after Ok");
        assert_eq!(loaded.typemap, "text //depot/...");
        assert_eq!(batches.load(Ordering::Relaxed), 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A mutating request that never sends `release` is persisted by the
    /// connection-end save, and it must not enqueue a dispatch-time wake.
    #[test]
    fn mutating_request_without_release_persists_at_connection_end() {
        // `handle_client` writes to the process-wide audit log when it is
        // configured, so serialise with the audit tests.
        let _serial = super::audit_tests::AUDIT_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let root = temp_root("connection-end");
        let root_str = root.to_string_lossy().into_owned();
        let state = Arc::new(RwLock::new(default_state()));
        state
            .write_ok()
            .passwords
            .insert("alice".to_string(), "plain".to_string());
        let (persist, batches) =
            spawn_persist_writer_with_window(root_str.clone(), Arc::clone(&state), Duration::ZERO);

        // The plaintext login issues a ticket and continues without a release;
        // the connection ends on the next read.
        let mut login = Message::new();
        login
            .put("func", "dm-Login")
            .put("user", "alice")
            .put("client", "wsa")
            .put("data", "plain");
        let output = run_connection(&root_str, &state, &persist, &[login]);
        let frames = decode_all(&output);
        assert!(
            !frames.iter().any(|frame| frame.func() == Some("release")),
            "the login path must not send a release in this test"
        );

        assert_eq!(
            batches.load(Ordering::Relaxed),
            0,
            "dispatch must not enqueue a wake that saves separately from the release"
        );
        let loaded = metadata::load(&root_str).expect("connection-end save wrote the ticket");
        assert!(
            loaded.tickets.contains_key("alice"),
            "the issued login ticket must survive the connection-end save"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The release frame is written only after the commit result is known, and
    /// a successful release leaves no persistence warning.
    #[test]
    fn send_release_commits_before_writing_the_release_frame() {
        let root = temp_root("release");
        let root_str = root.to_string_lossy().into_owned();
        let state = Arc::new(RwLock::new(default_state()));
        store_typemap(&state, "text //depot/...");
        let (persist, _batches) =
            spawn_persist_writer_with_window(root_str.clone(), Arc::clone(&state), Duration::ZERO);
        PERSIST_REQUESTS.with(|slot| *slot.borrow_mut() = Some(persist));
        PERSIST_DIRTY.with(|dirty| dirty.set(true));

        let mut out = Vec::new();
        send_release(&mut out).unwrap();

        let messages = decode_all(&out);
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert_eq!(messages[0].func(), Some("release"));
        let loaded = metadata::load(&root_str).expect("release proves the commit");
        assert_eq!(loaded.typemap, "text //depot/...");
        assert!(!PERSIST_DIRTY.with(|dirty| dirty.get()), "a successful save clears the flag");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Several concurrent releases share one save instead of one fsync each.
    #[test]
    fn group_commit_coalesces_concurrent_tickets_into_one_save() {
        let root = temp_root("coalesce");
        let root_str = root.to_string_lossy().into_owned();
        let state = Arc::new(RwLock::new(default_state()));
        // A long window makes the batch deterministic: all tickets are queued
        // while the writer is asleep, and the held write lock makes it wait
        // until the whole burst has arrived.
        let (persist, batches) = spawn_persist_writer_with_window(
            root_str.clone(),
            Arc::clone(&state),
            Duration::from_millis(50),
        );
        let guard = state.write_ok();
        let mut receivers = Vec::new();
        for _ in 0..8 {
            let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
            persist.send(PersistRequest::Commit(ack_tx)).unwrap();
            receivers.push(ack_rx);
        }
        drop(guard);
        for ack in receivers {
            assert_eq!(
                ack.recv_timeout(Duration::from_secs(5)).unwrap(),
                CommitOutcome::Committed,
                "every ticket shares the batch result"
            );
        }
        assert_eq!(
            batches.load(Ordering::Relaxed),
            1,
            "eight concurrent tickets must coalesce into one durable save"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A busy state lock defers the ticket quickly (no 5 s stall) and the
    /// writer still commits on its own once the lock is free.
    #[test]
    fn busy_state_lock_defers_the_ticket_then_saves_in_the_background() {
        let root = temp_root("defer");
        let root_str = root.to_string_lossy().into_owned();
        let state = Arc::new(RwLock::new(default_state()));
        store_typemap(&state, "text //depot/...");
        let (persist, batches) =
            spawn_persist_writer_with_window(root_str.clone(), Arc::clone(&state), Duration::ZERO);

        let guard = state.write_ok();
        let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
        let started = Instant::now();
        persist.send(PersistRequest::Commit(ack_tx)).unwrap();
        let outcome = ack_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(outcome, CommitOutcome::Deferred);
        assert!(
            started.elapsed() < PERSIST_COMMIT_WAIT,
            "the release must not wait for the full commit timeout"
        );
        drop(guard);

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let durable = metadata::load(&root_str)
                .map(|loaded| loaded.typemap == "text //depot/...")
                .unwrap_or(false);
            if durable {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the deferred save never completed in the background"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(batches.load(Ordering::Relaxed) >= 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Several threads mutate and release against a temp root; every release
    /// succeeds and all mutations survive a reload from SQLite.
    #[test]
    fn concurrent_mutations_and_releases_all_persist() {
        // `handle_client` writes to the process-wide audit log when it is
        // configured, so serialise with the audit tests.
        let _serial = super::audit_tests::AUDIT_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let root = temp_root("concurrent");
        let root_str = root.to_string_lossy().into_owned();
        let state = Arc::new(RwLock::new(default_state()));
        state.write_ok().protects = "super user alice * //...\n".to_string();
        let (persist, batches) = spawn_persist_writer_with_window(
            root_str.clone(),
            Arc::clone(&state),
            Duration::from_millis(2),
        );

        const THREADS: usize = 8;
        let mut handles = Vec::new();
        for index in 0..THREADS {
            let persist = persist.clone();
            let state = Arc::clone(&state);
            let root = root_str.clone();
            handles.push(std::thread::spawn(move || {
                let client = format!("ws{index}");
                let mut message = Message::new();
                message
                    .put("func", "dm-UpdateClientSpec")
                    .put("user", "alice")
                    .put("client", client.as_str())
                    .put(
                        "data",
                        format!(
                            "Client:\t{client}\n\nOwner:\talice\n\nRoot:\t/ws/{index}\n"
                        ),
                    );
                let mut input = Vec::new();
                input.extend(encode(&message));
                let output = Arc::new(Mutex::new(Vec::new()));
                let stream = MemStream {
                    input: Cursor::new(input),
                    output: Arc::clone(&output),
                };
                let monitors = Arc::new(Mutex::new(Vec::new()));
                let cert_map: Option<Arc<ClientCertMap>> = None;
                let admission = Arc::new(AdmissionStats::default());
                handle_client(
                    stream, None, None, &root, &state, &monitors, index as u32 + 1,
                    &persist, false, cert_map, &admission,
                )
                .unwrap();
                let bytes = output.lock().unwrap().clone();
                let text = String::from_utf8_lossy(&bytes).into_owned();
                assert!(
                    !text.contains("could not be persisted"),
                    "{client} reported a persistence failure"
                );
                assert!(text.contains("saved."), "{client} did not report a save");
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }

        let loaded = metadata::load(&root_str).expect("concurrent state reloads");
        for index in 0..THREADS {
            let client = format!("ws{index}");
            assert!(
                loaded.clients.contains_key(&client),
                "client {client} missing after reload"
            );
        }
        assert!(
            batches.load(Ordering::Relaxed) >= 1,
            "at least one durable commit is expected"
        );
        assert!(
            batches.load(Ordering::Relaxed) <= THREADS,
            "one release ticket per connection means no wake-triggered extra saves"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A save failure is reported to the release path instead of claiming
    /// durability; the client sees the existing persistence warning.
    #[test]
    fn failed_commit_reports_an_error_and_warns_before_release() {
        let root = temp_root("failure");
        let root_str = root.to_string_lossy().into_owned();
        // A non-SQLite file at the database path makes every save fail.
        std::fs::write(root.join("metadata.db"), b"not a database").unwrap();
        let state = Arc::new(RwLock::new(default_state()));
        store_typemap(&state, "text //depot/...");
        let (persist, batches) =
            spawn_persist_writer_with_window(root_str.clone(), Arc::clone(&state), Duration::ZERO);

        PERSIST_REQUESTS.with(|slot| *slot.borrow_mut() = Some(persist));
        PERSIST_DIRTY.with(|dirty| dirty.set(true));
        let mut out = Vec::new();
        send_release(&mut out).unwrap();

        let messages = decode_all(&out);
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert_eq!(messages[0].func(), Some("client-Message"));
        assert_eq!(messages[0].get_str("code0"), Some("819997153"));
        assert_eq!(messages[1].func(), Some("release"));
        assert_eq!(batches.load(Ordering::Relaxed), 1);
        assert!(
            PERSIST_DIRTY.with(|dirty| dirty.get()),
            "a failed save must stay dirty for the next flush"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod tls_material_tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "forcecraft-tls-{tag}-{}",
            random_hex(8)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn openssl_available() -> bool {
        Command::new("openssl")
            .arg("version")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }

    /// Write a fresh self-signed certificate/key pair over the given paths.
    fn write_pair(cert: &Path, key: &Path, tag: &str) {
        let subject = format!("/CN=forcecraft-tls-test-{tag}");
        let output = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-days",
                "1",
                "-subj",
                &subject,
                "-keyout",
                key.to_str().unwrap(),
                "-out",
                cert.to_str().unwrap(),
            ])
            .output()
            .expect("run openssl");
        assert!(
            output.status.success(),
            "openssl failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn reload_reads_rotated_material_from_the_same_paths() {
        let dir = temp_dir("rotate");
        if !openssl_available() {
            eprintln!(
                "skipping TLS rotation test: openssl is not available on PATH"
            );
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let cert = dir.join("server.pem");
        let key = dir.join("server.key");

        write_pair(&cert, &key, "A");
        let (first_certs, _first_key) =
            load_tls_material(&cert, &key).expect("load certificate/key pair A");
        assert!(!first_certs.is_empty(), "pair A must contain a certificate");

        // Rotation replaces the files in place; the next load must observe the
        // new material instead of a cached copy.
        write_pair(&cert, &key, "B");
        let (second_certs, _second_key) =
            load_tls_material(&cert, &key).expect("load certificate/key pair B");
        assert!(!second_certs.is_empty(), "pair B must contain a certificate");

        assert_ne!(
            first_certs[0].as_ref(),
            second_certs[0].as_ref(),
            "the served leaf certificate must change after rotation"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failures_name_the_file_without_echoing_pem_or_key_material() {
        let dir = temp_dir("errors");
        let marker = "FORCECRAFT_TEST_SECRET_MATERIAL_MARKER";
        let missing_cert = dir.join("absent-cert.pem");
        let missing_key = dir.join("absent-key.pem");

        let error = load_tls_material(&missing_cert, &missing_key)
            .expect_err("missing certificate must fail")
            .to_string();
        assert!(error.contains("absent-cert.pem"), "{error}");

        let invalid_cert = dir.join("invalid-cert.pem");
        std::fs::write(
            &invalid_cert,
            format!("-----BEGIN CERTIFICATE-----\n{marker}\n-----END CERTIFICATE-----\n"),
        )
        .unwrap();
        let error = load_tls_material(&invalid_cert, &missing_key)
            .expect_err("invalid certificate must fail")
            .to_string();
        assert!(error.contains("invalid-cert.pem"), "{error}");
        assert!(error.contains("certificate"), "{error}");
        assert!(!error.contains(marker), "error leaked PEM contents: {error}");
        assert!(
            !error.contains("BEGIN CERTIFICATE"),
            "error leaked PEM header: {error}"
        );

        if !openssl_available() {
            eprintln!(
                "skipping key-file failure cases: openssl is not available on PATH"
            );
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }

        let cert = dir.join("server.pem");
        let key = dir.join("server.key");
        write_pair(&cert, &key, "errors");

        let error = load_tls_material(&cert, &missing_key)
            .expect_err("missing key must fail")
            .to_string();
        assert!(error.contains("absent-key.pem"), "{error}");
        assert!(error.contains("key"), "{error}");

        let invalid_key = dir.join("invalid.key");
        std::fs::write(
            &invalid_key,
            format!("-----BEGIN PRIVATE KEY-----\n{marker}\n-----END PRIVATE KEY-----\n"),
        )
        .unwrap();
        let error = load_tls_material(&cert, &invalid_key)
            .expect_err("invalid key must fail")
            .to_string();
        assert!(error.contains("invalid.key"), "{error}");
        assert!(error.contains("private key"), "{error}");
        assert!(!error.contains(marker), "error leaked key contents: {error}");
        assert!(
            !error.contains("BEGIN PRIVATE KEY"),
            "error leaked key PEM header: {error}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod admission_stats_tests {
    use super::*;

    #[test]
    fn snapshot_reports_every_admission_reason_and_active_count() {
        let stats = AdmissionStats::default();
        stats.accepted.fetch_add(2, Ordering::Relaxed);
        stats.rejected_global.fetch_add(1, Ordering::Relaxed);
        stats.rejected_per_ip.fetch_add(3, Ordering::Relaxed);
        stats.tls_failures.fetch_add(4, Ordering::Relaxed);
        stats.auth_failures.fetch_add(5, Ordering::Relaxed);
        stats.idle_timeouts.fetch_add(6, Ordering::Relaxed);
        stats.disconnects.fetch_add(7, Ordering::Relaxed);

        let text = stats.snapshot(9);
        assert_eq!(
            text,
            "accepted=2 rejected_global=1 rejected_per_ip=3 tls_failures=4 \
             auth_failures=5 idle_timeouts=6 disconnects=7 active=9"
        );
    }

    #[test]
    fn stats_interval_defaults_to_a_minute_and_can_be_disabled() {
        assert_eq!(parse_admission_stats_secs(None), 60);
        assert_eq!(parse_admission_stats_secs(Some("")), 60);
        assert_eq!(parse_admission_stats_secs(Some("0")), 0);
        assert_eq!(parse_admission_stats_secs(Some("15")), 15);
    }
}

#[cfg(test)]
mod sysinfo_tests {
    use super::*;

    #[test]
    fn sysinfo_reports_version_transport_state_and_admission() {
        let lines = sysinfo_lines(
            "/var/lib/forcecraft",
            true,
            false,
            3723,
            12,
            3,
            2,
            4,
            "accepted=9 rejected_global=1 rejected_per_ip=2 tls_failures=0 \
             auth_failures=0 idle_timeouts=0 disconnects=7 active=2",
        );
        assert!(lines[0].contains(SERVER_VERSION));
        assert!(lines.iter().any(|line| line == "Server root: /var/lib/forcecraft"));
        assert!(lines.iter().any(|line| line == "Transport: TLS"));
        assert!(lines.iter().any(|line| line == "Replica: no"));
        assert!(lines.iter().any(|line| line == "Uptime: 01:02:03"));
        assert!(lines.iter().any(|line| line == "State: files=12 changes=3 clients=2 users=4"));
        assert!(lines.iter().any(|line| line.contains("accepted=9")));
    }

    #[test]
    fn sysinfo_does_not_leak_secret_fields() {
        let text = sysinfo_lines("/srv/fc", false, true, 1, 0, 0, 0, 0, "active=0").join("\n");
        for forbidden in ["password", "ticket", "secret", "private key", "token"] {
            assert!(
                !text.to_ascii_lowercase().contains(forbidden),
                "sysinfo leaked {forbidden}: {text}"
            );
        }
        assert!(text.contains("Replica: yes"));
        assert!(text.contains("Transport: plain"));
    }
}

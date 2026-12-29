//! Local disk operations for opt-in hosted search and review state.
//!
//! This module is deliberately standard-library only: it never opens a network
//! connection, never invents a default remote host, and never removes live
//! state. All filesystem work stays under the configured server root and is
//! bounded in size and entry count. Hosted features stay off unless the
//! operator explicitly opts in with `FORCECRAFT_SEARCH_INDEX=1` or
//! `FORCECRAFT_REVIEW_SERVICE=1`; local search remains the default fallback.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

/// Directory holding the optional hosted search index snapshot.
pub const INDEX_DIR: &str = "search-index";
/// File holding the optional hosted review store.
pub const REVIEWS_FILE: &str = "reviews.json";
/// Directory holding bounded, verified local backup copies.
pub const BACKUP_DIR: &str = "hosted-backups";
/// Default number of backup copies retained by status reporting.
pub const DEFAULT_MAX_BACKUPS: usize = 3;
/// Default byte ceiling for one backup directory and for the whole backup set.
pub const DEFAULT_MAX_BACKUP_BYTES: u64 = 64 * 1024 * 1024;

const SEARCH_OPT_IN_ENV: &str = "FORCECRAFT_SEARCH_INDEX";
const REVIEW_OPT_IN_ENV: &str = "FORCECRAFT_REVIEW_SERVICE";
const INDEX_FILE: &str = "index.dat";
const MANIFEST_FILE: &str = "manifest.json";
const VERSION_FILE: &str = "hosted-state-version";

const MAX_INDEX_FILES: usize = 4096;
const MAX_SCAN_ENTRIES: usize = 8192;
const MAX_INDEX_DEPTH: usize = 8;
const MAX_BACKUP_DIRS: usize = 4096;
const MAX_VERSION_FILE_BYTES: u64 = 64 * 1024;
const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";
const LOCAL_FALLBACK: &str = "local search (Find File, fcc grep, History filter) remains available; no remote action was performed";

/// One backup copy, identified by a deterministic numeric id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupRecord {
    /// Monotonic id assigned from the highest existing numeric backup + 1.
    pub id: u64,
    /// Logical names of hosted state files included in the backup.
    pub files: Vec<String>,
    /// Total bytes of all regular files stored in the backup directory,
    /// including `manifest.json`.
    pub bytes: u64,
}

impl BackupRecord {
    /// Directory name of this backup inside [`BACKUP_DIR`].
    pub fn dir_name(&self) -> String {
        self.id.to_string()
    }

    /// True when no hosted state files existed at backup time.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// Read-only view of opt-in configuration and on-disk hosted state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostedOpsStatus {
    /// `FORCECRAFT_SEARCH_INDEX=1` is set (explicit opt-in).
    pub search_enabled: bool,
    /// `FORCECRAFT_REVIEW_SERVICE=1` is set (explicit opt-in).
    pub review_enabled: bool,
    /// Total size of regular files under `search-index`.
    pub index_bytes: u64,
    /// Number of regular files under `search-index`.
    pub index_files: usize,
    /// Size of `reviews.json`, or 0 when absent.
    pub reviews_bytes: u64,
    /// Number of valid backup directories.
    pub backups: usize,
    /// Sum of the recorded sizes of valid backups.
    pub backup_bytes: u64,
    /// Backups currently beyond the default retention limits and eligible for
    /// removal; `status` itself never deletes them.
    pub retention_removed: usize,
    /// First bounded scan or manifest problem encountered, if any.
    pub last_error: Option<String>,
}

/// True when either hosted feature has been explicitly enabled in the environment.
pub fn enabled_from_env() -> bool {
    env_is_one(SEARCH_OPT_IN_ENV) || env_is_one(REVIEW_OPT_IN_ENV)
}

/// Inspect hosted state without modifying or removing anything.
pub fn status(root: &str) -> HostedOpsStatus {
    let mut last_error: Option<String>;
    let mut index_bytes = 0u64;
    let mut index_files = 0usize;
    let mut reviews_bytes = 0u64;
    let mut backups = 0usize;
    let mut backup_bytes = 0u64;
    let mut retention_removed = 0usize;

    let root_path = match check_root(root) {
        Ok(path) => path,
        Err(err) => {
            return HostedOpsStatus {
                search_enabled: env_is_one(SEARCH_OPT_IN_ENV),
                review_enabled: env_is_one(REVIEW_OPT_IN_ENV),
                index_bytes,
                index_files,
                reviews_bytes,
                backups,
                backup_bytes,
                retention_removed,
                last_error: Some(err),
            };
        }
    };

    match scan_index_dir(&root_path.join(INDEX_DIR)) {
        Ok((bytes, files, err)) => {
            index_bytes = bytes;
            index_files = files;
            last_error = err;
        }
        Err(err) => last_error = Some(err),
    }

    match regular_file_len(&root_path.join(REVIEWS_FILE)) {
        Ok(len) => reviews_bytes = len,
        Err(err) => {
            if last_error.is_none() {
                last_error = Some(err);
            }
        }
    }

    match list_backups(root) {
        Ok(records) => {
            backups = records.len();
            backup_bytes = records.iter().map(|r| r.bytes).sum();
            retention_removed = prune_candidates(&records, DEFAULT_MAX_BACKUPS, DEFAULT_MAX_BACKUP_BYTES).len();
        }
        Err(err) => {
            if last_error.is_none() {
                last_error = Some(err);
            }
        }
    }

    HostedOpsStatus {
        search_enabled: env_is_one(SEARCH_OPT_IN_ENV),
        review_enabled: env_is_one(REVIEW_OPT_IN_ENV),
        index_bytes,
        index_files,
        reviews_bytes,
        backups,
        backup_bytes,
        retention_removed,
        last_error,
    }
}

/// Copy existing hosted state files into a new numbered backup directory.
///
/// Missing state files are skipped. The returned [`BackupRecord`] carries the
/// total size of the backup directory, including its `manifest.json`. On Unix
/// every file written by this function has mode 0600. No current state file is
/// modified or removed, and a backup exceeding [`DEFAULT_MAX_BACKUP_BYTES`] is
/// refused before any directory is created.
pub fn create_backup(root: &str) -> Result<BackupRecord, String> {
    let root_path = check_root(root)?;
    let backup_root = root_path.join(BACKUP_DIR);
    let existing = list_backups(root)?;
    let max_id = existing.iter().map(|r| r.id).max().unwrap_or(0);
    let id = max_id.checked_add(1).ok_or_else(|| {
        ops_err("hosted backup id counter overflowed; choose a fresh server root")
    })?;

    let mut payload: Vec<(String, Vec<u8>, String)> = Vec::new();
    let mut total_bytes = 0u64;
    for name in state_file_names() {
        let path = root_path.join(&name);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(ops_err(&format!(
                    "cannot inspect hosted state file '{}': {err}",
                    path.display()
                )));
            }
        };
        if !meta.file_type().is_file() {
            return Err(ops_err(&format!(
                "hosted state path '{}' is not a regular file and was left untouched",
                path.display()
            )));
        }
        let size = meta.len();
        if size > DEFAULT_MAX_BACKUP_BYTES {
            return Err(ops_err(&format!(
                "hosted state file '{}' is {} bytes, above the {} byte backup limit",
                path.display(),
                size,
                DEFAULT_MAX_BACKUP_BYTES
            )));
        }
        total_bytes = total_bytes.saturating_add(size);
        if total_bytes > DEFAULT_MAX_BACKUP_BYTES {
            return Err(ops_err(&format!(
                "hosted state exceeds the {} byte backup limit",
                DEFAULT_MAX_BACKUP_BYTES
            )));
        }
        let mut data = Vec::with_capacity(size as usize);
        File::open(&path)
            .and_then(|mut file| file.read_to_end(&mut data))
            .map_err(|err| {
                ops_err(&format!("cannot read hosted state file '{}': {err}", path.display()))
            })?;
        if data.len() as u64 != size {
            return Err(ops_err(&format!(
                "hosted state file '{}' changed while reading",
                path.display()
            )));
        }
        let digest = sha256_hex(&data);
        payload.push((name, data, digest));
    }

    let mut entries = Vec::with_capacity(payload.len());
    for (name, data, digest) in &payload {
        entries.push(format!(
            "{{\"name\":{},\"bytes\":{},\"sha256\":{}}}",
            json_string(name),
            data.len(),
            json_string(digest)
        ));
    }
    let payload_bytes = payload.iter().map(|(_, data, _)| data.len() as u64).sum::<u64>();
    let file_list = entries.join(",");
    let mut final_bytes = payload_bytes;
    let mut manifest = String::new();
    // The byte total includes manifest.json itself, so settle the digit count.
    for _ in 0..4 {
        let candidate = format!(
            "{{\"version\":1,\"id\":{id},\"bytes\":{},\"files\":[{file_list}]}}",
            final_bytes
        );
        let next = payload_bytes.saturating_add(candidate.len() as u64);
        if next == final_bytes && manifest == candidate {
            break;
        }
        final_bytes = next;
        manifest = candidate;
    }
    if final_bytes > DEFAULT_MAX_BACKUP_BYTES {
        return Err(ops_err(&format!(
            "backup manifest would make the backup {} bytes, above the {} byte limit",
            final_bytes, DEFAULT_MAX_BACKUP_BYTES
        )));
    }

    let dir = backup_root.join(id.to_string());
    fs::create_dir_all(&dir).map_err(|err| {
        ops_err(&format!("cannot create backup directory '{}': {err}", dir.display()))
    })?;
    let result = write_backup_files(&dir, &payload, &manifest);
    if let Err(err) = result.as_ref() {
        // Only the freshly created backup directory is removed; live state stays.
        let _ = fs::remove_dir_all(&dir);
        return Err(err.clone());
    }
    Ok(BackupRecord {
        id,
        files: payload.into_iter().map(|(name, _, _)| name).collect(),
        bytes: final_bytes,
    })
}

/// List valid backup copies in ascending id order.
pub fn list_backups(root: &str) -> Result<Vec<BackupRecord>, String> {
    let root_path = check_root(root)?;
    let backup_root = root_path.join(BACKUP_DIR);
    let entries = match fs::read_dir(&backup_root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => {
            return Err(ops_err(&format!(
                "cannot read backup directory '{}': {err}",
                backup_root.display()
            )));
        }
    };

    let mut ids = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| {
            ops_err(&format!("cannot list entries in '{}': {err}", backup_root.display()))
        })?;
        let meta = entry.metadata().map_err(|err| {
            ops_err(&format!("cannot inspect '{}': {err}", entry.path().display()))
        })?;
        if !meta.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name = match name.to_str() {
            Some(name) => name,
            None => continue,
        };
        if let Ok(id) = name.parse::<u64>() {
            if name == id.to_string() {
                ids.push(id);
            }
        }
        if ids.len() > MAX_BACKUP_DIRS {
            return Err(ops_err(&format!(
                "backup directory '{}' exceeds the {} entry scan limit",
                backup_root.display(),
                MAX_BACKUP_DIRS
            )));
        }
    }
    ids.sort_unstable();
    ids.dedup();

    let mut records = Vec::with_capacity(ids.len());
    for id in ids {
        let dir = backup_root.join(id.to_string());
        let manifest_path = dir.join(MANIFEST_FILE);
        let manifest = parse_manifest(&manifest_path, id)?;
        records.push(BackupRecord {
            id,
            files: manifest.files.into_iter().map(|f| f.name).collect(),
            bytes: manifest.bytes,
        });
    }
    Ok(records)
}

/// Verify file sizes and SHA-256 digests recorded in one backup's manifest.
///
/// Returns `Ok(true)` for an intact backup, `Ok(false)` when the backup or its
/// manifest is absent or when stored bytes do not match the manifest, and
/// `Err` when the exact problem cannot be established safely (for example a
/// malformed manifest or an unreadable file). A failed verification never
/// modifies or deletes the backup.
pub fn verify_backup(root: &str, id: u64) -> Result<bool, String> {
    let root_path = check_root(root)?;
    let dir = root_path.join(BACKUP_DIR).join(id.to_string());
    let manifest_path = dir.join(MANIFEST_FILE);
    if !dir.is_dir() || !manifest_path.is_file() {
        return Ok(false);
    }
    let manifest = match parse_manifest(&manifest_path, id) {
        Ok(manifest) => manifest,
        Err(err) => return Err(err),
    };

    let manifest_bytes = fs::read(&manifest_path)
        .map_err(|err| ops_err(&format!("cannot read '{}': {err}", manifest_path.display())))?;
    let manifest_len = manifest_bytes.len() as u64;
    let mut expected: Vec<(String, u64, String)> = manifest
        .files
        .iter()
        .map(|f| (f.name.clone(), f.bytes, f.sha256.clone()))
        .collect();
    expected.push((
        MANIFEST_FILE.to_string(),
        manifest_len,
        sha256_hex(&manifest_bytes),
    ));
    let expected_total = manifest.files.iter().map(|f| f.bytes).sum::<u64>() + manifest_len;

    let mut found = Vec::new();
    match collect_backup_files(&dir, &dir, 0, &mut found) {
        Ok(true) => {}
        Ok(false) => return Ok(false),
        Err(err) => return Err(err),
    }
    if found.len() != expected.len() {
        return Ok(false);
    }
    if expected_total != manifest.bytes {
        return Ok(false);
    }
    for (name, bytes, digest) in expected {
        if !found.iter().any(|(found_name, found_bytes)| *found_name == name && *found_bytes == bytes) {
            return Ok(false);
        }
        let content = fs::read(dir.join(&name))
            .map_err(|err| ops_err(&format!("cannot read backup file '{}': {err}", name)))?;
        if sha256_hex(&content) != digest {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Remove the oldest backups beyond `max_backups` or `max_backup_bytes`.
///
/// The newest backup is always kept. Current `search-index` and `reviews.json`
/// are never touched. Returns the number of backup directories removed.
pub fn prune(root: &str, max_backups: usize, max_backup_bytes: u64) -> Result<usize, String> {
    if max_backups == 0 {
        return Err(ops_err("retention limit max_backups=0 is invalid; at least one backup must be kept"));
    }
    let root_path = check_root(root)?;
    let records = list_backups(root)?;
    let remove_ids = prune_candidates(&records, max_backups, max_backup_bytes);
    let backup_root = root_path.join(BACKUP_DIR);
    let mut removed = 0usize;
    for id in remove_ids {
        let dir = backup_root.join(id.to_string());
        match fs::symlink_metadata(&dir) {
            Ok(meta) if meta.file_type().is_dir() => {}
            _ => {
                return Err(ops_err(&format!(
                    "backup directory '{}' is missing or is not a real directory; remaining backups were kept",
                    dir.display()
                )));
            }
        }
        fs::remove_dir_all(&dir).map_err(|err| {
            ops_err(&format!(
                "cannot remove expired backup '{}': {err}; remaining backups were kept",
                dir.display()
            ))
        })?;
        removed += 1;
    }
    Ok(removed)
}

/// Validate the optional state version manifest without changing any data.
///
/// A fresh root (no `hosted-state-version` file) and integer version 1 both
/// report `"version 1 ok"`. Any higher, lower, unknown or unreadable version is
/// refused with an explicit error; no migration or deletion is attempted.
pub fn check_upgrade(root: &str) -> Result<String, String> {
    let root_path = check_root(root)?;
    let version_path = root_path.join(VERSION_FILE);
    let meta = match fs::symlink_metadata(&version_path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok("version 1 ok".to_string()),
        Err(err) => {
            return Err(ops_err(&format!(
                "cannot inspect '{}': {err}",
                version_path.display()
            )));
        }
    };
    if !meta.file_type().is_file() {
        return Err(ops_err(&format!(
            "'{}' is not a regular file and was left untouched",
            version_path.display()
        )));
    }
    if meta.len() > MAX_VERSION_FILE_BYTES {
        return Err(ops_err(&format!(
            "'{}' is {} bytes, above the {} byte version manifest limit; no data was changed",
            version_path.display(),
            meta.len(),
            MAX_VERSION_FILE_BYTES
        )));
    }
    let text = fs::read_to_string(&version_path).map_err(|err| {
        ops_err(&format!(
            "cannot read '{}': {err}; no data was changed",
            version_path.display()
        ))
    })?;
    let trimmed = text.trim();
    let version = if let Ok(value) = trimmed.parse::<i64>() {
        value
    } else if let Ok(Json::Object(fields)) = parse_json(trimmed) {
        match lookup(&fields, "version") {
            Some(Json::Number(number)) => match number.parse::<i64>() {
                Ok(value) => value,
                Err(_) => {
                    return Err(ops_err(&format!(
                        "'{}' has a non-integer version field; expected integer version 1; no data was changed",
                        version_path.display()
                    )));
                }
            },
            _ => {
                return Err(ops_err(&format!(
                    "'{}' has no integer version field; expected integer version 1; no data was changed",
                    version_path.display()
                )));
            }
        }
    } else {
        return Err(ops_err(&format!(
            "'{}' is not a version manifest; expected integer version 1; no data was changed",
            version_path.display()
        )));
    };
    if version == 1 {
        Ok("version 1 ok".to_string())
    } else {
        Err(ops_err(&format!(
            "'{}' declares version {}, expected integer version 1; no migration or deletion was performed",
            version_path.display(),
            version
        )))
    }
}

/// Build the user-facing message for an unavailable hosted feature.
///
/// The message names the feature, the exact reason, the local search fallback
/// and the fact that no remote action was performed.
pub fn failure_mode_message(feature: &str, reason: &str) -> String {
    let feature = if feature.trim().is_empty() {
        "hosted service"
    } else {
        feature.trim()
    };
    let reason = if reason.trim().is_empty() {
        "state is unavailable"
    } else {
        reason.trim()
    };
    format!(
        "{feature} is unavailable: {reason}. {LOCAL_FALLBACK}; hosted controls stay disabled with this reason."
    )
}

// ---------- internal helpers ----------

fn env_is_one(key: &str) -> bool {
    std::env::var(key).map(|value| value == "1").unwrap_or(false)
}

fn ops_err(problem: &str) -> String {
    format!("{problem}; {LOCAL_FALLBACK}")
}

fn check_root(root: &str) -> Result<PathBuf, String> {
    if root.trim().is_empty() {
        return Err(ops_err("hosted operations root is empty"));
    }
    if root.contains('\0') {
        return Err(ops_err("hosted operations root contains a NUL byte"));
    }
    Ok(PathBuf::from(root))
}

fn state_file_names() -> Vec<String> {
    vec![format!("{INDEX_DIR}/{INDEX_FILE}"), REVIEWS_FILE.to_string()]
}

fn allowed_state_name(name: &str) -> bool {
    state_file_names().iter().any(|allowed| allowed == name)
}

fn open_private(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    opts.open(path)
}

fn write_backup_files(
    dir: &Path,
    payload: &[(String, Vec<u8>, String)],
    manifest: &str,
) -> Result<(), String> {
    for (name, data, _) in payload {
        let target = dir.join(name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                ops_err(&format!("cannot create backup subdir '{}': {err}", parent.display()))
            })?;
        }
        let mut file = open_private(&target).map_err(|err| {
            ops_err(&format!("cannot create backup file '{}': {err}", target.display()))
        })?;
        file.write_all(data).map_err(|err| {
            ops_err(&format!("cannot write backup file '{}': {err}", target.display()))
        })?;
        file.flush().map_err(|err| {
            ops_err(&format!("cannot flush backup file '{}': {err}", target.display()))
        })?;
    }
    let manifest_path = dir.join(MANIFEST_FILE);
    let mut file = open_private(&manifest_path).map_err(|err| {
        ops_err(&format!("cannot create '{}': {err}", manifest_path.display()))
    })?;
    file.write_all(manifest.as_bytes()).map_err(|err| {
        ops_err(&format!("cannot write '{}': {err}", manifest_path.display()))
    })?;
    file.flush().map_err(|err| {
        ops_err(&format!("cannot flush '{}': {err}", manifest_path.display()))
    })?;
    Ok(())
}

fn regular_file_len(path: &Path) -> Result<u64, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => {
            return Err(ops_err(&format!(
                "cannot inspect '{}': {err}",
                path.display()
            )));
        }
    };
    if !meta.file_type().is_file() {
        return Err(ops_err(&format!(
            "'{}' is not a regular file and was left untouched",
            path.display()
        )));
    }
    Ok(meta.len())
}

fn scan_index_dir(dir: &Path) -> Result<(u64, usize, Option<String>), String> {
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    let mut bytes = 0u64;
    let mut files = 0usize;
    let mut entries_seen = 0usize;
    let mut last_error = None;

    while let Some((current, depth)) = stack.pop() {
        let listing = match fs::read_dir(&current) {
            Ok(listing) => listing,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => {
                if last_error.is_none() {
                    last_error = Some(ops_err(&format!(
                        "cannot read index directory '{}': {err}",
                        current.display()
                    )));
                }
                continue;
            }
        };
        for entry in listing {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    if last_error.is_none() {
                        last_error = Some(ops_err(&format!(
                            "cannot list index directory '{}': {err}",
                            current.display()
                        )));
                    }
                    continue;
                }
            };
            entries_seen += 1;
            if entries_seen > MAX_SCAN_ENTRIES || files >= MAX_INDEX_FILES {
                if last_error.is_none() {
                    last_error = Some(ops_err(&format!(
                        "index directory '{}' exceeded the bounded scan limit; hosted controls stay disabled",
                        dir.display()
                    )));
                }
                return Ok((bytes, files, last_error));
            }
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(err) => {
                    if last_error.is_none() {
                        last_error = Some(ops_err(&format!(
                            "cannot inspect '{}': {err}",
                            entry.path().display()
                        )));
                    }
                    continue;
                }
            };
            let is_symlink = fs::symlink_metadata(entry.path())
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false);
            if is_symlink {
                if last_error.is_none() {
                    last_error = Some(ops_err(&format!(
                        "skipped symbolic link '{}' under the hosted index",
                        entry.path().display()
                    )));
                }
                continue;
            }
            if meta.is_file() {
                files += 1;
                bytes = bytes.saturating_add(meta.len());
            } else if meta.is_dir() && depth + 1 <= MAX_INDEX_DEPTH {
                stack.push((entry.path(), depth + 1));
            }
        }
    }
    Ok((bytes, files, last_error))
}

/// Collect relative names and sizes of regular files inside one backup.
/// Returns `Ok(false)` when unexpected links or special entries appear.
fn collect_backup_files(
    base: &Path,
    dir: &Path,
    depth: usize,
    files: &mut Vec<(String, u64)>,
) -> Result<bool, String> {
    let mut stack = vec![(dir.to_path_buf(), depth)];
    let mut seen = 0usize;
    while let Some((current, current_depth)) = stack.pop() {
        let listing = fs::read_dir(&current).map_err(|err| {
            ops_err(&format!("cannot read backup directory '{}': {err}", current.display()))
        })?;
        for entry in listing {
            let entry = entry.map_err(|err| {
                ops_err(&format!("cannot list entries in '{}': {err}", current.display()))
            })?;
            seen += 1;
            if seen > MAX_SCAN_ENTRIES || current_depth > MAX_INDEX_DEPTH {
                return Err(ops_err(&format!(
                    "backup directory '{}' exceeded the bounded scan limit",
                    base.display()
                )));
            }
            let name = match entry.file_name().into_string() {
                Ok(name) => name,
                Err(_) => return Ok(false),
            };
            let rel = match current.strip_prefix(base) {
                Ok(rel) if rel.as_os_str().is_empty() => name.clone(),
                Ok(rel) => format!("{}/{}", rel.to_string_lossy(), name),
                Err(_) => return Err(ops_err("backup path escaped its directory")),
            };
            let meta = match fs::symlink_metadata(entry.path()) {
                Ok(meta) => meta,
                Err(_) => return Ok(false),
            };
            if meta.file_type().is_symlink() {
                return Ok(false);
            }
            if meta.is_file() {
                files.push((rel, meta.len()));
            } else if meta.is_dir() {
                stack.push((entry.path(), current_depth + 1));
            } else {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn prune_candidates(records: &[BackupRecord], max_backups: usize, max_backup_bytes: u64) -> Vec<u64> {
    if max_backups == 0 || records.is_empty() {
        return Vec::new();
    }
    let mut total: u64 = records.iter().map(|r| r.bytes).sum();
    let mut candidates = Vec::new();
    for (idx, record) in records.iter().enumerate() {
        let is_newest = idx + 1 == records.len();
        let over_count = records.len() - idx > max_backups;
        let over_bytes = total > max_backup_bytes;
        if !is_newest && (over_count || over_bytes) {
            candidates.push(record.id);
            total = total.saturating_sub(record.bytes);
        }
    }
    candidates
}

struct ManifestEntry {
    name: String,
    bytes: u64,
    sha256: String,
}

struct ParsedManifest {
    bytes: u64,
    files: Vec<ManifestEntry>,
}

fn parse_manifest(path: &Path, expected_id: u64) -> Result<ParsedManifest, String> {
    let text = fs::read_to_string(path).map_err(|err| {
        ops_err(&format!("cannot read backup manifest '{}': {err}", path.display()))
    })?;
    let value = parse_json(&text).map_err(|err| {
        ops_err(&format!(
            "malformed backup manifest '{}': {err}; backup was left untouched",
            path.display()
        ))
    })?;
    let fields = match value {
        Json::Object(fields) => fields,
        _ => {
            return Err(ops_err(&format!(
                "backup manifest '{}' is not a JSON object; backup was left untouched",
                path.display()
            )))
        }
    };
    if lookup(&fields, "version") != Some(&Json::Number("1".to_string())) {
        return Err(ops_err(&format!(
            "backup manifest '{}' has an unsupported version; backup was left untouched",
            path.display()
        )));
    }
    match lookup(&fields, "id") {
        Some(Json::Number(number)) if number.parse::<u64>().ok() == Some(expected_id) => {}
        _ => {
            return Err(ops_err(&format!(
                "backup manifest '{}' id does not match directory {}",
                path.display(),
                expected_id
            )))
        }
    }
    let bytes = match lookup(&fields, "bytes") {
        Some(Json::Number(number)) => number.parse::<u64>().map_err(|_| {
            ops_err(&format!(
                "backup manifest '{}' has an invalid byte total",
                path.display()
            ))
        })?,
        _ => {
            return Err(ops_err(&format!(
                "backup manifest '{}' has no byte total",
                path.display()
            )))
        }
    };
    let files = match lookup(&fields, "files") {
        Some(Json::Array(items)) => items,
        _ => {
            return Err(ops_err(&format!(
                "backup manifest '{}' has no file list",
                path.display()
            )))
        }
    };
    let mut parsed = Vec::with_capacity(files.len());
    for item in files {
        let entry_fields = match item {
            Json::Object(fields) => fields,
            _ => {
                return Err(ops_err(&format!(
                    "backup manifest '{}' has a malformed file entry",
                    path.display()
                )))
            }
        };
        let name = match lookup(&entry_fields, "name") {
            Some(Json::Str(name)) => name.clone(),
            _ => {
                return Err(ops_err(&format!(
                    "backup manifest '{}' has a file entry without a name",
                    path.display()
                )))
            }
        };
        if !allowed_state_name(&name) {
            return Err(ops_err(&format!(
                "backup manifest '{}' lists disallowed path '{name}'",
                path.display()
            )));
        }
        let size = match lookup(&entry_fields, "bytes") {
            Some(Json::Number(number)) => number.parse::<u64>().map_err(|_| {
                ops_err(&format!(
                    "backup manifest '{}' has an invalid size for '{name}'",
                    path.display()
                ))
            })?,
            _ => {
                return Err(ops_err(&format!(
                    "backup manifest '{}' has no size for '{name}'",
                    path.display()
                )))
            }
        };
        let digest = match lookup(&entry_fields, "sha256") {
            Some(Json::Str(digest)) if digest.len() == 64 && digest.bytes().all(|b| HEX_LOWER.contains(&b)) => {
                digest.clone()
            }
            _ => {
                return Err(ops_err(&format!(
                    "backup manifest '{}' has an invalid sha256 digest for '{name}'",
                    path.display()
                )))
            }
        };
        if parsed.iter().any(|existing: &ManifestEntry| existing.name == name) {
            return Err(ops_err(&format!(
                "backup manifest '{}' lists '{name}' twice",
                path.display()
            )));
        }
        parsed.push(ManifestEntry { name, bytes: size, sha256: digest });
    }
    Ok(ParsedManifest { bytes, files: parsed })
}

fn lookup<'a>(fields: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
    fields.iter().find(|(name, _)| name == key).map(|(_, value)| value)
}

fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(String),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

fn parse_json(text: &str) -> Result<Json, String> {
    let bytes = text.as_bytes();
    let mut pos = 0usize;
    let value = parse_json_value(bytes, &mut pos, 0)?;
    skip_ws(bytes, &mut pos);
    if pos != bytes.len() {
        return Err(format!("unexpected trailing bytes at offset {pos}"));
    }
    Ok(value)
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
        *pos += 1;
    }
}

fn parse_json_value(bytes: &[u8], pos: &mut usize, depth: usize) -> Result<Json, String> {
    if depth > 32 {
        return Err("JSON nesting limit exceeded".to_string());
    }
    skip_ws(bytes, pos);
    if *pos >= bytes.len() {
        return Err("unexpected end of JSON".to_string());
    }
    match bytes[*pos] {
        b'"' => parse_json_string(bytes, pos).map(Json::Str),
        b'{' => {
            *pos += 1;
            let mut fields = Vec::new();
            skip_ws(bytes, pos);
            if *pos < bytes.len() && bytes[*pos] == b'}' {
                *pos += 1;
                return Ok(Json::Object(fields));
            }
            loop {
                skip_ws(bytes, pos);
                let key = parse_json_string(bytes, pos)?;
                skip_ws(bytes, pos);
                if *pos >= bytes.len() || bytes[*pos] != b':' {
                    return Err(format!("expected ':' at offset {pos}"));
                }
                *pos += 1;
                let value = parse_json_value(bytes, pos, depth + 1)?;
                fields.push((key, value));
                skip_ws(bytes, pos);
                if *pos >= bytes.len() {
                    return Err("unterminated JSON object".to_string());
                }
                match bytes[*pos] {
                    b',' => *pos += 1,
                    b'}' => {
                        *pos += 1;
                        return Ok(Json::Object(fields));
                    }
                    _ => return Err(format!("expected ',' or '}}' at offset {pos}")),
                }
            }
        }
        b'[' => {
            *pos += 1;
            let mut items = Vec::new();
            skip_ws(bytes, pos);
            if *pos < bytes.len() && bytes[*pos] == b']' {
                *pos += 1;
                return Ok(Json::Array(items));
            }
            loop {
                items.push(parse_json_value(bytes, pos, depth + 1)?);
                skip_ws(bytes, pos);
                if *pos >= bytes.len() {
                    return Err("unterminated JSON array".to_string());
                }
                match bytes[*pos] {
                    b',' => *pos += 1,
                    b']' => {
                        *pos += 1;
                        return Ok(Json::Array(items));
                    }
                    _ => return Err(format!("expected ',' or ']' at offset {pos}")),
                }
            }
        }
        b't' if bytes.len().saturating_sub(*pos) >= 4 && &bytes[*pos..*pos + 4] == b"true" => {
            *pos += 4;
            Ok(Json::Bool(true))
        }
        b'f' if bytes.len().saturating_sub(*pos) >= 5 && &bytes[*pos..*pos + 5] == b"false" => {
            *pos += 5;
            Ok(Json::Bool(false))
        }
        b'n' if bytes.len().saturating_sub(*pos) >= 4 && &bytes[*pos..*pos + 4] == b"null" => {
            *pos += 4;
            Ok(Json::Null)
        }
        b'-' | b'0'..=b'9' => {
            let start = *pos;
            while *pos < bytes.len() && matches!(bytes[*pos], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') {
                *pos += 1;
            }
            let number = std::str::from_utf8(&bytes[start..*pos])
                .map_err(|_| format!("invalid number at offset {start}"))?;
            Ok(Json::Number(number.to_string()))
        }
        _ => Err(format!("unexpected byte at offset {pos}")),
    }
}

fn parse_json_string(bytes: &[u8], pos: &mut usize) -> Result<String, String> {
    if *pos >= bytes.len() || bytes[*pos] != b'"' {
        return Err(format!("expected string at offset {pos}"));
    }
    *pos += 1;
    let mut out = String::new();
    while *pos < bytes.len() {
        let b = bytes[*pos];
        *pos += 1;
        match b {
            b'"' => return Ok(out),
            b'\\' => {
                if *pos >= bytes.len() {
                    return Err("unterminated escape".to_string());
                }
                let esc = bytes[*pos];
                *pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        if bytes.len().saturating_sub(*pos) < 4 {
                            return Err("short unicode escape".to_string());
                        }
                        let hex = std::str::from_utf8(&bytes[*pos..*pos + 4])
                            .map_err(|_| "invalid unicode escape".to_string())?;
                        *pos += 4;
                        let code = u32::from_str_radix(hex, 16)
                            .map_err(|_| "invalid unicode escape".to_string())?;
                        let ch = char::from_u32(code)
                            .ok_or_else(|| "invalid unicode scalar".to_string())?;
                        out.push(ch);
                    }
                    _ => return Err("invalid escape in JSON string".to_string()),
                }
            }
            _ => {
                let start = *pos - 1;
                while *pos < bytes.len() && bytes[*pos] >= 0x20 && bytes[*pos] != b'"' && bytes[*pos] != b'\\' {
                    *pos += 1;
                }
                let slice = std::str::from_utf8(&bytes[start..*pos])
                    .map_err(|_| "invalid UTF-8 in JSON string".to_string())?;
                out.push_str(slice);
            }
        }
    }
    Err("unterminated JSON string".to_string())
}

/// FIPS 180-4 SHA-256 digest, lowercase hex, implemented with `std` only.
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        for shift in [28, 24, 20, 16, 12, 8, 4, 0] {
            out.push(HEX_LOWER[((word >> shift) & 0xf) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    static ROOT_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let n = ROOT_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "fc-hosted-ops-{}-{nanos}-{n}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp root");
            TempRoot(path)
        }

        fn path(&self) -> &str {
            self.0.to_str().expect("utf-8 temp path")
        }

        fn write(&self, rel: &str, bytes: &[u8]) {
            let target = self.0.join(rel);
            fs::create_dir_all(target.parent().unwrap()).expect("create parent");
            fs::write(&target, bytes).expect("write test file");
        }

        fn read(&self, rel: &str) -> Vec<u8> {
            fs::read(self.0.join(rel)).expect("read test file")
        }

        fn make_backup(&self, tag: &str) -> BackupRecord {
            self.write("search-index/index.dat", format!("{{\"tag\":\"{tag}\"}}").as_bytes());
            self.write(REVIEWS_FILE, format!("reviews:{tag}").as_bytes());
            create_backup(self.path()).expect("create backup")
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sha256_matches_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn status_with_no_files_is_zeroed_and_fail_closed() {
        let _guard = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var(SEARCH_OPT_IN_ENV);
        std::env::remove_var(REVIEW_OPT_IN_ENV);
        let root = TempRoot::new();
        let st = status(root.path());
        assert_eq!(
            st,
            HostedOpsStatus {
                search_enabled: false,
                review_enabled: false,
                index_bytes: 0,
                index_files: 0,
                reviews_bytes: 0,
                backups: 0,
                backup_bytes: 0,
                retention_removed: 0,
                last_error: None,
            }
        );
        assert_eq!(enabled_from_env(), false);
    }

    #[test]
    fn enabled_from_env_requires_explicit_opt_in() {
        let _guard = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var(SEARCH_OPT_IN_ENV);
        std::env::remove_var(REVIEW_OPT_IN_ENV);
        assert!(!enabled_from_env());
        std::env::set_var(SEARCH_OPT_IN_ENV, "0");
        assert!(!enabled_from_env());
        std::env::set_var(SEARCH_OPT_IN_ENV, "1");
        assert!(enabled_from_env());
        let st = status("/nonexistent-hosted-ops-root");
        assert!(st.search_enabled && !st.review_enabled);
        std::env::remove_var(SEARCH_OPT_IN_ENV);
        std::env::set_var(REVIEW_OPT_IN_ENV, "1");
        assert!(enabled_from_env());
        let st = status("/nonexistent-hosted-ops-root");
        assert!(!st.search_enabled && st.review_enabled);
        std::env::remove_var(REVIEW_OPT_IN_ENV);
    }

    #[test]
    fn backup_copies_index_and_reviews_with_manifest_and_ids() {
        let root = TempRoot::new();
        let first = root.make_backup("one");
        let second = root.make_backup("two");
        assert_eq!(first.id, 1);
        assert_eq!(second.id, 2);
        assert_eq!(
            first.files,
            vec![format!("{INDEX_DIR}/{INDEX_FILE}"), REVIEWS_FILE.to_string()]
        );
        assert_eq!(first.dir_name(), "1");
        assert!(!first.is_empty());

        let copied = root.read("hosted-backups/1/search-index/index.dat");
        assert_eq!(copied, b"{\"tag\":\"one\"}");
        let manifest = String::from_utf8(root.read("hosted-backups/1/manifest.json")).unwrap();
        assert!(manifest.contains("\"version\":1"));
        assert!(manifest.contains("\"id\":1"));
        assert!(manifest.contains(&sha256_hex(b"{\"tag\":\"one\"}")));
        assert!(manifest.contains(&sha256_hex(b"reviews:one")));
        assert!(manifest.contains(&format!("\"bytes\":{}", first.bytes)));
        assert_eq!(verify_backup(root.path(), 1), Ok(true));
        assert_eq!(verify_backup(root.path(), 2), Ok(true));
        assert_eq!(list_backups(root.path()).unwrap(), vec![first, second]);
    }

    #[cfg(unix)]
    #[test]
    fn backup_files_have_private_mode_on_unix() {
        use std::os::unix::fs::PermissionsExt;
        let root = TempRoot::new();
        root.make_backup("mode");
        for rel in [
            "hosted-backups/1/manifest.json",
            "hosted-backups/1/search-index/index.dat",
            "hosted-backups/1/reviews.json",
        ] {
            let meta = fs::metadata(root.0.join(rel)).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, 0o600, "mode for {rel}");
        }
    }

    #[test]
    fn missing_state_files_are_skipped_gracefully() {
        let root = TempRoot::new();
        let empty = create_backup(root.path()).unwrap();
        assert_eq!(empty.id, 1);
        assert!(empty.is_empty());
        assert_eq!(verify_backup(root.path(), 1), Ok(true));

        root.write("search-index/index.dat", b"only-index");
        let index_only = create_backup(root.path()).unwrap();
        assert_eq!(index_only.id, 2);
        assert_eq!(index_only.files, vec![format!("{INDEX_DIR}/{INDEX_FILE}")]);
        assert_eq!(verify_backup(root.path(), 2), Ok(true));

        fs::remove_file(root.0.join("search-index/index.dat")).unwrap();
        root.write(REVIEWS_FILE, b"only-reviews");
        let reviews_only = create_backup(root.path()).unwrap();
        assert_eq!(reviews_only.id, 3);
        assert_eq!(reviews_only.files, vec![REVIEWS_FILE.to_string()]);
        assert_eq!(verify_backup(root.path(), 3), Ok(true));
    }

    #[test]
    fn verify_backup_detects_tampered_missing_and_corrupt_manifest() {
        let root = TempRoot::new();
        root.make_backup("integrity");
        assert_eq!(verify_backup(root.path(), 1), Ok(true));

        // Same-length tampering still fails the SHA-256 check.
        let path = root.0.join("hosted-backups/1/reviews.json");
        let mut bytes = fs::read(&path).unwrap();
        bytes[0] ^= 0x01;
        fs::write(&path, &bytes).unwrap();
        assert_eq!(verify_backup(root.path(), 1), Ok(false));

        // Missing backup returns false, not a panic or silent success.
        assert_eq!(verify_backup(root.path(), 999), Ok(false));

        let manifest = root.0.join("hosted-backups/1/manifest.json");
        fs::write(&manifest, b"{not json").unwrap();
        let err = verify_backup(root.path(), 1).unwrap_err();
        assert!(err.contains("malformed backup manifest"), "{err}");
        assert!(err.contains(LOCAL_FALLBACK), "{err}");
    }

    #[test]
    fn verify_backup_refuses_unsafe_manifest_paths() {
        let root = TempRoot::new();
        root.make_backup("safe");
        let manifest = root.0.join("hosted-backups/1/manifest.json");
        fs::write(
            &manifest,
            "{\"version\":1,\"id\":1,\"bytes\":10,\"files\":[{\"name\":\"../outside\",\"bytes\":10,\"sha256\":\"0000000000000000000000000000000000000000000000000000000000000000\"}]}",
        )
        .unwrap();
        let err = verify_backup(root.path(), 1).unwrap_err();
        assert!(err.contains("disallowed path"), "{err}");
    }

    #[test]
    fn retention_count_cap_removes_oldest_backups() {
        let root = TempRoot::new();
        for i in 1..=5 {
            root.make_backup(&format!("b{i}"));
        }
        assert_eq!(prune(root.path(), 2, DEFAULT_MAX_BACKUP_BYTES), Ok(3));
        assert_eq!(
            list_backups(root.path()).unwrap().iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![4, 5]
        );
        assert_eq!(prune(root.path(), 2, DEFAULT_MAX_BACKUP_BYTES), Ok(0));
    }

    #[test]
    fn retention_byte_cap_removes_oldest_and_keeps_newest() {
        let root = TempRoot::new();
        let records: Vec<BackupRecord> = (1..=5).map(|i| root.make_backup(&format!("cap{i}"))).collect();
        let newest_bytes = records.last().unwrap().bytes;
        let limit = newest_bytes + records[3].bytes + 32;
        let removed = prune(root.path(), 10, limit).unwrap();
        assert!(removed >= 3, "expected at least three backups removed, got {removed}");
        let remaining = list_backups(root.path()).unwrap();
        assert_eq!(remaining.last().unwrap().id, 5);
        assert!(remaining.iter().map(|r| r.bytes).sum::<u64>() <= limit);
    }

    #[test]
    fn prune_rejects_zero_max_backups_explicitly() {
        let root = TempRoot::new();
        root.make_backup("zero");
        let err = prune(root.path(), 0, DEFAULT_MAX_BACKUP_BYTES).unwrap_err();
        assert!(err.contains("max_backups=0"), "{err}");
        assert!(err.contains(LOCAL_FALLBACK), "{err}");
        assert_eq!(list_backups(root.path()).unwrap().len(), 1);
    }

    #[test]
    fn current_state_files_are_never_pruned() {
        let root = TempRoot::new();
        for i in 1..=4 {
            root.make_backup(&format!("live{i}"));
        }
        assert_eq!(prune(root.path(), 1, DEFAULT_MAX_BACKUP_BYTES), Ok(3));
        assert_eq!(root.read("search-index/index.dat"), b"{\"tag\":\"live4\"}");
        assert_eq!(root.read(REVIEWS_FILE), b"reviews:live4");
        assert_eq!(list_backups(root.path()).unwrap()[0].id, 4);
        assert_eq!(verify_backup(root.path(), 4), Ok(true));
    }

    #[test]
    fn backup_refuses_state_above_size_limit() {
        let root = TempRoot::new();
        let path = root.0.join(REVIEWS_FILE);
        let file = File::create(&path).unwrap();
        file.set_len(DEFAULT_MAX_BACKUP_BYTES + 1).unwrap();
        let err = create_backup(root.path()).unwrap_err();
        assert!(err.contains("backup limit"), "{err}");
        assert!(!root.0.join(BACKUP_DIR).exists());
        assert_eq!(fs::metadata(&path).unwrap().len(), DEFAULT_MAX_BACKUP_BYTES + 1);
    }

    #[test]
    fn status_reports_state_backups_and_retention_candidates() {
        let root = TempRoot::new();
        for i in 1..=5 {
            root.make_backup(&format!("status{i}"));
        }
        root.write("search-index/index.dat", b"abc");
        root.write("search-index/nested/child.bin", b"12345");
        root.write(REVIEWS_FILE, b"review-bytes");
        let st = status(root.path());
        assert_eq!(st.index_files, 2);
        assert_eq!(st.index_bytes, 8);
        assert_eq!(st.reviews_bytes, 12);
        assert_eq!(st.backups, 5);
        assert_eq!(st.retention_removed, 2);
        assert!(st.backup_bytes > 0);
        assert_eq!(st.last_error, None);
    }

    #[test]
    fn check_upgrade_accepts_fresh_and_version_one_without_deleting_state() {
        let root = TempRoot::new();
        root.write("search-index/index.dat", b"keep-index");
        root.write(REVIEWS_FILE, b"keep-reviews");
        assert_eq!(check_upgrade(root.path()), Ok("version 1 ok".to_string()));
        root.write(VERSION_FILE, b"1\n");
        assert_eq!(check_upgrade(root.path()), Ok("version 1 ok".to_string()));
        root.write(VERSION_FILE, b"{\"version\": 1}\n");
        assert_eq!(check_upgrade(root.path()), Ok("version 1 ok".to_string()));
        assert_eq!(root.read("search-index/index.dat"), b"keep-index");
        assert_eq!(root.read(REVIEWS_FILE), b"keep-reviews");
    }

    #[test]
    fn check_upgrade_refuses_higher_unknown_and_malformed_versions() {
        let root = TempRoot::new();
        root.write("search-index/index.dat", b"still-here");
        for content in [b"2\n".as_slice(), b"{\"version\": 7}\n", b"unknown", b"{\"version\": \"1\"}"] {
            root.write(VERSION_FILE, content);
            let err = check_upgrade(root.path()).unwrap_err();
            assert!(err.contains("expected integer version 1"), "{err}");
            assert!(err.contains("no migration or deletion") || err.contains("no data was changed"), "{err}");
            assert!(err.contains(LOCAL_FALLBACK), "{err}");
            assert_eq!(root.read("search-index/index.dat"), b"still-here");
        }
    }

    #[test]
    fn failure_mode_message_names_feature_reason_fallback_and_no_remote_action() {
        let msg = failure_mode_message("hosted search index", "index file is corrupt");
        assert!(msg.contains("hosted search index"));
        assert!(msg.contains("index file is corrupt"));
        assert!(msg.contains("Find File"));
        assert!(msg.contains("fcc grep"));
        assert!(msg.contains("History filter"));
        assert!(msg.contains("no remote action was performed"));
        assert!(msg.contains("hosted controls stay disabled"));
    }
}

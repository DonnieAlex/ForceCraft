//! Content-addressed file cache for the reference-protocol proxy.
//!
//! The p4 server tells a downloading client the digest of each file in a
//! `client-OpenFile` message. The proxy uses that digest as the cache key and
//! stores the bytes streamed in the following `client-WriteFile` frames. A
//! later transfer with the same digest can be satisfied from local storage
//! without reading the file body from the upstream server.
//!
//! The cache never serves a partially written object: writes go to a temporary
//! file in the destination directory, are fsynced, and are renamed into place
//! atomically. The proxy additionally compares the stored size against the
//! `serverSize` advertised by the server before using an entry, so a truncated
//! or mismatched object is discarded instead of delivered to a client.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

/// Largest object the proxy will cache. Hits are streamed from disk, so this is
/// a disk-usage policy rather than a memory bound. Override with
/// `FORCECRAFT_PROXY_MAX_CACHE_OBJECT_BYTES`; 0 removes the per-object cap.
const DEFAULT_MAX_CACHE_OBJECT: u64 = 8 * 1024 * 1024 * 1024;
/// Bodies this large are never loaded into memory by `get` (a few diagnostic
/// callers use it); proxy hits stream with `lookup` instead.
const MAX_MEMORY_OBJECT: u64 = 64 * 1024 * 1024;

pub fn max_cache_object() -> u64 {
    static LIMIT: OnceLock<u64> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        match std::env::var("FORCECRAFT_PROXY_MAX_CACHE_OBJECT_BYTES")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
        {
            Some(0) => u64::MAX,
            Some(value) => value,
            None => DEFAULT_MAX_CACHE_OBJECT,
        }
    })
}

/// Counters exposed by the proxy's monitor output.
#[derive(Default)]
pub struct CacheStats {
    pub hits: AtomicU64,
    pub misses: AtomicU64,
    pub bytes_served: AtomicU64,
    pub bytes_stored: AtomicU64,
    pub files_stored: AtomicU64,
    pub files_evicted: AtomicU64,
    pub bytes_evicted: AtomicU64,
    pub errors: AtomicU64,
    pub bytes_on_disk: AtomicU64,
    pub files_on_disk: AtomicU64,
}

impl CacheStats {
    pub fn snapshot(&self) -> StatsSnapshot {
        StatsSnapshot {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            bytes_served: self.bytes_served.load(Ordering::Relaxed),
            bytes_stored: self.bytes_stored.load(Ordering::Relaxed),
            files_stored: self.files_stored.load(Ordering::Relaxed),
            files_evicted: self.files_evicted.load(Ordering::Relaxed),
            bytes_evicted: self.bytes_evicted.load(Ordering::Relaxed),
            errors: self.errors.load(Ordering::Relaxed),
            bytes_on_disk: self.bytes_on_disk.load(Ordering::Relaxed),
            files_on_disk: self.files_on_disk.load(Ordering::Relaxed),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct StatsSnapshot {
    pub hits: u64,
    pub misses: u64,
    pub bytes_served: u64,
    pub bytes_stored: u64,
    pub files_stored: u64,
    pub files_evicted: u64,
    pub bytes_evicted: u64,
    pub errors: u64,
    pub bytes_on_disk: u64,
    pub files_on_disk: u64,
}

/// Coordinates concurrent fetches of the same digest so only one client writes
/// a given cache object at a time.
pub struct Gate {
    in_flight: Mutex<HashSet<String>>,
    ready: Condvar,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            in_flight: Mutex::new(HashSet::new()),
            ready: Condvar::new(),
        }
    }
}

/// RAII ownership of one digest. Dropping it wakes waiters.
pub struct GateGuard<'a> {
    gate: &'a Gate,
    digest: String,
}

impl Gate {
    /// Wait until no other transfer owns `digest`, then take ownership.
    pub fn acquire(&self, digest: &str) -> GateGuard<'_> {
        self.acquire_timeout(digest, Duration::from_secs(86_400))
            .expect("unbounded gate wait cannot time out")
    }

    /// Wait up to `timeout` for ownership. Returns `None` when another transfer
    /// still owns the digest; the caller then fetches without coordination
    /// rather than blocking the connection (and the gate) forever.
    pub fn acquire_timeout(
        &self,
        digest: &str,
        timeout: Duration,
    ) -> Option<GateGuard<'_>> {
        let digest = digest.to_ascii_lowercase();
        let deadline = std::time::Instant::now() + timeout;
        let mut in_flight = self
            .in_flight
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        while in_flight.contains(&digest) {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let (guard, _) = self
                .ready
                .wait_timeout(in_flight, remaining)
                .unwrap_or_else(|error| error.into_inner());
            in_flight = guard;
        }
        in_flight.insert(digest.clone());
        Some(GateGuard { gate: self, digest })
    }
}

impl Drop for GateGuard<'_> {
    fn drop(&mut self) {
        let mut in_flight = self
            .gate
            .in_flight
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        in_flight.remove(&self.digest);
        self.gate.ready.notify_all();
    }
}

/// One cache object found by the accounting scan.
struct ObjectEntry {
    path: PathBuf,
    size: u64,
    last_use: SystemTime,
}

/// On-disk cache.
pub struct Cache {
    root: PathBuf,
    min_size: u64,
    max_size: Option<u64>,
    max_total: Option<u64>,
    pub stats: Arc<CacheStats>,
    gate: Gate,
    case_insensitive: AtomicBool,
}

impl Cache {
    /// Open (and account for) a cache directory.
    ///
    /// * `min_size` / `max_size` apply to a single stored body (`-e` and the
    ///   ForceCraft `proxy.maxfilesize` extension).
    /// * `max_total` bounds the whole cache and enables oldest-first eviction
    ///   (ForceCraft `proxy.maxcachesize` extension). The reference proxy does
    ///   not manage disk space itself; this is an additive safety policy.
    pub fn open(
        root: impl Into<PathBuf>,
        min_size: u64,
        max_size: Option<u64>,
        max_total: Option<u64>,
    ) -> io::Result<Self> {
        let root = root.into();
        fs::create_dir_all(root.join("objects"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&root)?.permissions();
            permissions.set_mode(0o700);
            let _ = fs::set_permissions(&root, permissions);
        }
        let cache = Self {
            root,
            min_size,
            max_size,
            max_total,
            stats: Arc::new(CacheStats::default()),
            gate: Gate::default(),
            case_insensitive: AtomicBool::new(true),
        };
        cache.remove_stale_temps()?;
        cache.rebuild_accounting()?;
        cache.evict(None)?;
        Ok(cache)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn stats(&self) -> Arc<CacheStats> {
        Arc::clone(&self.stats)
    }

    /// `lbr.proxy.case=1` folds case unconditionally, `3` never folds, and `2`
    /// follows the upstream server (the relay sets this after learning the
    /// server's case handling; the safe default is case-sensitive).
    pub fn set_case_insensitive(&self, value: bool) {
        self.case_insensitive.store(value, Ordering::Relaxed);
    }

    pub fn case_insensitive(&self) -> bool {
        self.case_insensitive.load(Ordering::Relaxed)
    }

    pub fn should_cache_size(&self, size: u64) -> bool {
        if size > max_cache_object() {
            return false;
        }
        if size < self.min_size {
            return false;
        }
        if let Some(max) = self.max_size {
            if size > max {
                return false;
            }
        }
        if let Some(max) = self.max_total {
            if size > max {
                return false;
            }
        }
        true
    }

    fn normalize_digest(&self, digest: &str) -> Option<String> {
        let digest = if self.case_insensitive() {
            digest.to_ascii_lowercase()
        } else {
            digest.to_string()
        };
        if digest.len() < 4 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        Some(digest)
    }

    /// Wait for any in-flight writer of `digest` and take ownership.
    pub fn acquire(&self, digest: &str) -> GateGuard<'_> {
        self.gate.acquire(digest)
    }

    pub fn acquire_timeout(
        &self,
        digest: &str,
        timeout: Duration,
    ) -> Option<GateGuard<'_>> {
        self.gate.acquire_timeout(digest, timeout)
    }

    /// Size of a cached object without reading its contents.
    pub fn object_size(&self, digest: &str) -> Option<u64> {
        let path = self.object_path(digest)?;
        fs::metadata(path).ok().map(|meta| meta.len())
    }

    /// A cache hit that can be streamed from disk without loading the object.
    pub fn lookup(&self, digest: &str) -> Option<(PathBuf, u64)> {
        let path = self.object_path(digest)?;
        let meta = fs::metadata(&path).ok()?;
        if !meta.is_file() {
            return None;
        }
        Some((path, meta.len()))
    }

    pub fn get(&self, digest: &str) -> io::Result<Option<Vec<u8>>> {
        let Some(path) = self.object_path(digest) else {
            return Ok(None);
        };
        match fs::metadata(&path) {
            Ok(meta) if meta.len() > MAX_MEMORY_OBJECT => return Ok(None),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        match fs::read(&path) {
            Ok(data) => Ok(Some(data)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Start streaming a cache miss into a temporary object.
    ///
    /// The caller forwards each `client-WriteFile` chunk to the client and
    /// appends it here; nothing is buffered in memory. `commit` verifies the
    /// advertised size and MD5 before publishing the object.
    pub fn begin<'a>(&'a self, digest: &str) -> io::Result<Option<CacheWriter<'a>>> {
        let Some(path) = self.object_path(digest) else {
            return Ok(None);
        };
        let Some(parent) = path.parent() else {
            return Ok(None);
        };
        fs::create_dir_all(parent)?;
        let tmp = temp_path(parent, &digest_for_name(digest), "part");
        let body = TempBody::create(tmp, self.object_limit())?;
        Ok(Some(CacheWriter {
            cache: self,
            body,
            path,
        }))
    }

    /// Start a body whose digest is only known once it is complete (a client
    /// submit). Nothing is written into the object tree until `commit_as`
    /// verifies the advertised size and P4 MD5; dropping the writer removes
    /// the temporary file.
    pub fn begin_anonymous(&self) -> io::Result<AnonymousCacheWriter<'_>> {
        let dir = self.root.join("incoming");
        fs::create_dir_all(&dir)?;
        let tmp = temp_path(&dir, "submit", "part");
        let body = TempBody::create(tmp, self.object_limit())?;
        Ok(AnonymousCacheWriter { cache: self, body })
    }

    /// Largest body this cache is willing to write, used to stop a stream as
    /// soon as it can no longer be stored.
    fn object_limit(&self) -> u64 {
        let mut limit = self.max_size.unwrap_or(u64::MAX).min(max_cache_object());
        if let Some(total) = self.max_total {
            limit = limit.min(total);
        }
        limit
    }

    /// Atomically publish a fully written temporary file as the object for
    /// `path` and update the accounting. The temporary file is removed when
    /// the rename fails.
    fn publish(&self, tmp: &Path, path: &Path, bytes: u64) -> io::Result<()> {
        let previous = fs::metadata(path).ok().map(|meta| meta.len());
        if let Err(error) = fs::rename(tmp, path) {
            let _ = fs::remove_file(tmp);
            self.stats.errors.fetch_add(1, Ordering::Relaxed);
            return Err(error);
        }
        self.stats.bytes_stored.fetch_add(bytes, Ordering::Relaxed);
        self.stats.files_stored.fetch_add(1, Ordering::Relaxed);
        if let Some(previous) = previous {
            // Replacing an object must not double-count its bytes or files.
            let on_disk = self.stats.bytes_on_disk.load(Ordering::Relaxed);
            self.stats
                .bytes_on_disk
                .store(on_disk.saturating_sub(previous), Ordering::Relaxed);
        } else {
            self.stats.files_on_disk.fetch_add(1, Ordering::Relaxed);
        }
        self.stats
            .bytes_on_disk
            .fetch_add(bytes, Ordering::Relaxed);
        if let Err(error) = self.evict(Some(path)) {
            self.stats.errors.fetch_add(1, Ordering::Relaxed);
            let _ = error;
        }
        Ok(())
    }

    pub fn put(&self, digest: &str, data: &[u8]) -> io::Result<bool> {
        if !self.should_cache_size(data.len() as u64) {
            return Ok(false);
        }
        let Some(path) = self.object_path(digest) else {
            return Ok(false);
        };
        let Some(parent) = path.parent() else {
            return Ok(false);
        };
        fs::create_dir_all(parent)?;
        let tmp = temp_path(parent, &digest_for_name(digest), "tmp");
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = match options.open(&tmp) {
            Ok(file) => file,
            Err(error) => {
                self.stats.errors.fetch_add(1, Ordering::Relaxed);
                return Err(error);
            }
        };
        if let Err(error) = file.write_all(data).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&tmp);
            self.stats.errors.fetch_add(1, Ordering::Relaxed);
            return Err(error);
        }
        drop(file);
        self.publish(&tmp, &path, data.len() as u64)?;
        Ok(true)
    }

}

/// A temporary object on disk plus the running MD5 and size. Neither the
/// digest nor the destination path is known here; the owning writer decides
/// where (and whether) to publish it.
struct TempBody {
    tmp: PathBuf,
    file: Option<std::fs::File>,
    md5: md5::Context,
    bytes: u64,
    head: [u8; 2],
    head_len: usize,
    limit: u64,
    done: bool,
}

impl TempBody {
    fn create(tmp: PathBuf, limit: u64) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&tmp)?;
        Ok(Self {
            tmp,
            file: Some(file),
            md5: md5::Context::new(),
            bytes: 0,
            head: [0u8; 2],
            head_len: 0,
            limit,
            done: false,
        })
    }

    /// Append one chunk. Returns `false` when the object exceeds the cache
    /// ceiling; the temporary file has then been removed.
    fn append(&mut self, data: &[u8]) -> io::Result<bool> {
        if self.bytes.saturating_add(data.len() as u64) > self.limit {
            self.abort();
            return Ok(false);
        }
        let Some(file) = self.file.as_mut() else {
            return Ok(false);
        };
        file.write_all(data)?;
        self.md5.consume(data);
        self.bytes += data.len() as u64;
        if self.head_len < 2 {
            let take = (2 - self.head_len).min(data.len());
            self.head[self.head_len..self.head_len + take].copy_from_slice(&data[..take]);
            self.head_len += take;
        }
        Ok(true)
    }

    /// Flush the completed body to stable storage.
    fn seal(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.take() {
            file.sync_all()?;
            drop(file);
        }
        Ok(())
    }

    fn digest_hex(&self) -> String {
        format!("{:X}", self.md5.clone().compute())
    }

    fn is_gzip(&self) -> bool {
        self.head_len == 2 && self.head == [0x1f, 0x8b]
    }

    fn abort(&mut self) {
        self.done = true;
        self.file.take();
        let _ = fs::remove_file(&self.tmp);
    }
}

impl Drop for TempBody {
    fn drop(&mut self) {
        if !self.done {
            self.done = true;
            self.file.take();
            let _ = fs::remove_file(&self.tmp);
        }
    }
}

/// Streaming writer for one cache miss. Dropping it without `commit` removes
/// the temporary object; `commit` verifies size and MD5 first.
pub struct CacheWriter<'a> {
    cache: &'a Cache,
    body: TempBody,
    path: PathBuf,
}

impl CacheWriter<'_> {
    /// Append one chunk. Returns `false` when the object exceeds the cache
    /// ceiling; the caller should stop caching and keep relaying.
    pub fn append(&mut self, data: &[u8]) -> io::Result<bool> {
        self.body.append(data)
    }

    /// Publish the object when it is complete and valid.
    pub fn commit(mut self, digest: &str, expected_size: u64) -> io::Result<bool> {
        self.body.seal()?;
        let bytes = self.body.bytes;
        let size_ok = expected_size == 0 || bytes == expected_size;
        // The proxy may cache a compressed body when the link is compressed;
        // anything else must match the digest the server advertised.
        let digest_ok = self.body.is_gzip()
            || self.body.digest_hex().eq_ignore_ascii_case(digest);
        // Apply the same stored-size policy as `put` and `commit_as`. The
        // relay checks the advertised size before calling `begin`, but the
        // cache API must not publish a body the policy rejects.
        if bytes == 0 || !size_ok || !digest_ok || !self.cache.should_cache_size(bytes) {
            self.body.abort();
            return Ok(false);
        }
        let result = self.cache.publish(&self.body.tmp, &self.path, bytes);
        // `publish` removes the temporary file on failure.
        self.body.done = true;
        result.map(|()| true)
    }
}

/// Streaming writer for a body whose digest is unknown until the end (a client
/// submit). Dropping it without `commit_as` removes the temporary file.
pub struct AnonymousCacheWriter<'a> {
    cache: &'a Cache,
    body: TempBody,
}

impl AnonymousCacheWriter<'_> {
    /// Append one chunk. Returns `false` when the object exceeds the cache
    /// ceiling; the caller should stop caching and keep relaying.
    pub fn append(&mut self, data: &[u8]) -> io::Result<bool> {
        self.body.append(data)
    }

    /// Publish the body under `digest` when it is complete and valid.
    ///
    /// The P4 MD5 is compared case-insensitively and the observed size must
    /// equal `expected_size` (`0` means "not advertised"). A gzip body is the
    /// representation the upstream may transfer, so its digest need not match
    /// the advertised content digest; this mirrors `CacheWriter::commit`. Any
    /// other mismatch discards the temporary file and returns `false`. The
    /// object must also still satisfy the cache's size policy.
    pub fn commit_as(mut self, digest: &str, expected_size: u64) -> io::Result<bool> {
        self.body.seal()?;
        let bytes = self.body.bytes;
        let Some(path) = self.cache.object_path(digest) else {
            self.body.abort();
            return Ok(false);
        };
        let digest_ok = self.body.is_gzip()
            || self.body.digest_hex().eq_ignore_ascii_case(digest);
        let valid = bytes > 0
            && (expected_size == 0 || bytes == expected_size)
            && digest_ok
            && self.cache.should_cache_size(bytes);
        if !valid {
            self.body.abort();
            return Ok(false);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let result = self.cache.publish(&self.body.tmp, &path, bytes);
        // `publish` removes the temporary file on failure.
        self.body.done = true;
        result.map(|()| true)
    }

    /// Discard the pending object and remove its temporary file.
    pub fn abort(&mut self) {
        self.body.abort();
    }
}

impl Cache {
    /// Delete a cache entry that failed validation (for example a size
    /// mismatch against the server's `serverSize`).
    pub fn discard(&self, digest: &str) -> io::Result<bool> {
        let Some(path) = self.object_path(digest) else {
            return Ok(false);
        };
        match fs::metadata(&path) {
            Ok(metadata) => {
                fs::remove_file(&path)?;
                let on_disk = self.stats.bytes_on_disk.load(Ordering::Relaxed);
                self.stats
                    .bytes_on_disk
                    .store(on_disk.saturating_sub(metadata.len()), Ordering::Relaxed);
                let files = self.stats.files_on_disk.load(Ordering::Relaxed);
                self.stats.files_on_disk.store(files.saturating_sub(1), Ordering::Relaxed);
                Ok(true)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Remove cached objects whose last access (or modification, on file
    /// systems without atime) is older than `days`.
    ///
    /// A threshold of zero means "disabled", matching
    /// `proxy.clearcachethresh`. `--cache-purge` in the reference proxy is an
    /// explicit maintenance command, not an automatic daemon timer.
    pub fn purge(&self, days: u64) -> io::Result<u64> {
        if days == 0 {
            return Ok(0);
        }
        let cutoff = SystemTime::now()
            .checked_sub(Duration::from_secs(days.saturating_mul(86_400)))
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let mut removed = 0u64;
        for entry in self.objects()? {
            if entry.last_use < cutoff {
                if fs::remove_file(&entry.path).is_ok() {
                    removed += 1;
                    self.stats.files_evicted.fetch_add(1, Ordering::Relaxed);
                    self.stats
                        .bytes_evicted
                        .fetch_add(entry.size, Ordering::Relaxed);
                    self.note_removed(entry.size);
                }
            }
        }
        Ok(removed)
    }

    /// Evict oldest objects until the cache fits in `max_total`. The object at
    /// `keep` (the one just written) is retained when possible.
    pub fn evict(&self, keep: Option<&Path>) -> io::Result<()> {
        let Some(limit) = self.max_total else {
            return Ok(());
        };
        if self.stats.bytes_on_disk.load(Ordering::Relaxed) <= limit {
            return Ok(());
        }
        let mut entries = self.objects()?;
        entries.sort_by_key(|entry| entry.last_use);
        let mut removed_bytes = 0u64;
        let mut removed_files = 0u64;
        for entry in entries {
            if self.stats.bytes_on_disk.load(Ordering::Relaxed) <= limit {
                break;
            }
            if keep.is_some_and(|path| path == entry.path) {
                continue;
            }
            if fs::remove_file(&entry.path).is_ok() {
                removed_bytes += entry.size;
                removed_files += 1;
                self.note_removed(entry.size);
            }
        }
        if removed_files > 0 {
            self.stats
                .files_evicted
                .fetch_add(removed_files, Ordering::Relaxed);
            self.stats
                .bytes_evicted
                .fetch_add(removed_bytes, Ordering::Relaxed);
        }
        Ok(())
    }

    pub fn object_path(&self, digest: &str) -> Option<PathBuf> {
        let digest = self.normalize_digest(digest)?;
        Some(
            self.root
                .join("objects")
                .join(&digest[0..2])
                .join(&digest[2..4])
                .join(&digest),
        )
    }

    /// Read a cache object into `sink`, returning the number of bytes copied.
    pub fn copy_to(&self, digest: &str, sink: &mut impl Write) -> io::Result<Option<u64>> {
        let Some(path) = self.object_path(digest) else {
            return Ok(None);
        };
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut reader = io::BufReader::new(file);
        let copied = io::copy(&mut reader, sink)?;
        Ok(Some(copied))
    }

    fn objects(&self) -> io::Result<Vec<ObjectEntry>> {
        let mut out = Vec::new();
        let objects = self.root.join("objects");
        let read = match fs::read_dir(&objects) {
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(out),
            Err(error) => return Err(error),
        };
        for entry in read {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            for sub in fs::read_dir(entry.path())? {
                let sub = sub?;
                if !sub.file_type()?.is_dir() {
                    continue;
                }
                for file in fs::read_dir(sub.path())? {
                    let file = file?;
                    let name = file.file_name();
                    if name.to_string_lossy().starts_with('.') {
                        // In-progress temporary files are never cache objects.
                        continue;
                    }
                    let metadata = match file.metadata() {
                        Ok(metadata) => metadata,
                        Err(_) => continue,
                    };
                    if !metadata.is_file() {
                        continue;
                    }
                    out.push(ObjectEntry {
                        path: file.path(),
                        size: metadata.len(),
                        last_use: last_use_time(&metadata),
                    });
                }
            }
        }
        Ok(out)
    }

    fn rebuild_accounting(&self) -> io::Result<()> {
        let objects = self.objects()?;
        let bytes: u64 = objects.iter().map(|entry| entry.size).sum();
        self.stats.bytes_on_disk.store(bytes, Ordering::Relaxed);
        self.stats
            .files_on_disk
            .store(objects.len() as u64, Ordering::Relaxed);
        Ok(())
    }

    /// Keep the on-disk counters in sync after a removal.
    fn note_removed(&self, bytes: u64) {
        let on_disk = self.stats.bytes_on_disk.load(Ordering::Relaxed);
        self.stats
            .bytes_on_disk
            .store(on_disk.saturating_sub(bytes), Ordering::Relaxed);
        let files = self.stats.files_on_disk.load(Ordering::Relaxed);
        self.stats
            .files_on_disk
            .store(files.saturating_sub(1), Ordering::Relaxed);
    }

    fn remove_stale_temps(&self) -> io::Result<()> {
        let cutoff = SystemTime::now()
            .checked_sub(Duration::from_secs(3_600))
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let objects = self.root.join("objects");
        match fs::read_dir(&objects) {
            Ok(read) => {
                for entry in read {
                    let entry = entry?;
                    if !entry.file_type()?.is_dir() {
                        continue;
                    }
                    for sub in fs::read_dir(entry.path())? {
                        let sub = sub?;
                        if !sub.file_type()?.is_dir() {
                            continue;
                        }
                        remove_stale_temp_files(&sub.path(), cutoff)?;
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        // Bodies whose digest is assigned at commit time are staged outside
        // the object tree.
        remove_stale_temp_files(&self.root.join("incoming"), cutoff)?;
        Ok(())
    }
}

/// Remove abandoned `.tmp`/`.part` files older than `cutoff` from `dir`.
fn remove_stale_temp_files(dir: &Path, cutoff: SystemTime) -> io::Result<()> {
    let read = match fs::read_dir(dir) {
        Ok(read) => read,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for file in read {
        let file = file?;
        let name = file.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with('.') || !(name.ends_with(".tmp") || name.ends_with(".part")) {
            continue;
        }
        if let Ok(metadata) = file.metadata() {
            if last_use_time(&metadata) < cutoff {
                let _ = fs::remove_file(file.path());
            }
        }
    }
    Ok(())
}

/// Unique name for an in-progress object in `parent`.
fn temp_path(parent: &Path, prefix: &str, extension: &str) -> PathBuf {
    parent.join(format!(
        ".{}.{}.{}.{}",
        prefix,
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        extension
    ))
}

fn last_use_time(metadata: &fs::Metadata) -> SystemTime {
    metadata
        .accessed()
        .or_else(|_| metadata.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

fn digest_for_name(digest: &str) -> String {
    digest
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .take(16)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn temp_root(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "forcecraft-cache-test-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        path
    }

    fn leftover_temp_files(root: &Path) -> Vec<PathBuf> {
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

    /// Ground truth on disk: every published object and its length.
    fn object_map(cache: &Cache) -> BTreeMap<PathBuf, u64> {
        cache
            .objects()
            .unwrap()
            .into_iter()
            .map(|entry| (entry.path, entry.size))
            .collect()
    }

    /// Compare the live counters against a fresh directory scan and, when
    /// given, the configured total-size ceiling.
    fn assert_accounting(cache: &Cache, limit: Option<u64>) {
        let map = object_map(cache);
        let bytes: u64 = map.values().sum();
        let files = map.len() as u64;
        let snapshot = cache.stats().snapshot();
        assert_eq!(
            snapshot.bytes_on_disk, bytes,
            "bytes_on_disk does not match the object tree"
        );
        assert_eq!(
            snapshot.files_on_disk, files,
            "files_on_disk does not match the object tree"
        );
        if let Some(limit) = limit {
            assert!(
                bytes <= limit,
                "cache uses {bytes} bytes, above the {limit}-byte ceiling"
            );
        }
    }

    /// Bodies that the per-object policy rejects must leave the cache exactly
    /// as it was: no object, no temporary file, no counter movement.
    #[test]
    fn per_object_limit_bypasses_without_leaking_state() {
        let root = temp_root("object-limit-soak");
        let cache = Cache::open(&root, 0, Some(16), Some(1024)).unwrap();
        let baseline = cache.stats().snapshot();
        let data = vec![7u8; 17];
        let digest = format!("{:X}", md5::compute(&data));

        assert!(!cache.put(&digest, &data).unwrap());
        assert!(cache.get(&digest).unwrap().is_none());
        assert!(cache.lookup(&digest).is_none());
        assert!(leftover_temp_files(&root).is_empty());

        // The streaming path stops at the same ceiling and removes its part.
        {
            let mut writer = cache.begin(&digest).unwrap().expect("writer");
            assert!(!writer.append(&data).unwrap());
        }
        assert!(cache.get(&digest).unwrap().is_none());
        assert!(leftover_temp_files(&root).is_empty());

        // Repeated rejections under load must not accumulate anything.
        for _ in 0..64 {
            assert!(!cache.put(&digest, &data).unwrap());
        }

        let after = cache.stats().snapshot();
        assert_eq!(after.bytes_on_disk, baseline.bytes_on_disk);
        assert_eq!(after.files_on_disk, baseline.files_on_disk);
        assert_eq!(after.bytes_stored, baseline.bytes_stored);
        assert_eq!(after.files_stored, baseline.files_stored);
        assert_eq!(after.files_evicted, baseline.files_evicted);
        assert_eq!(after.bytes_evicted, baseline.bytes_evicted);
        assert_eq!(after.errors, baseline.errors);
        assert_accounting(&cache, Some(1024));
        assert!(leftover_temp_files(&root).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    /// A streaming writer must apply the same stored-size policy as `put` and
    /// `commit_as`; a body below the minimum is discarded at commit time.
    #[test]
    fn streaming_writer_rejects_body_below_minimum_size() {
        let root = temp_root("stream-min");
        let cache = Cache::open(&root, 16, None, Some(1024)).unwrap();
        let data = b"tiny";
        let digest = format!("{:X}", md5::compute(data));

        let mut writer = cache.begin(&digest).unwrap().expect("writer");
        assert!(writer.append(data).unwrap());
        assert!(
            !writer.commit(&digest, data.len() as u64).unwrap(),
            "a body below the minimum size must not be published"
        );
        assert!(cache.get(&digest).unwrap().is_none());
        assert_accounting(&cache, Some(1024));
        assert!(leftover_temp_files(&root).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    /// Hundreds of inserts into a small cache: every write evicts the oldest
    /// objects, the accounting tracks the object tree exactly, and eviction
    /// counters match the files that actually disappeared.
    #[test]
    fn soak_insertion_evicts_oldest_and_keeps_accounting() {
        let root = temp_root("soak-evict");
        let per_object = 128u64;
        let total = 4096u64;
        let cache = Cache::open(&root, 0, Some(per_object), Some(total)).unwrap();
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let count = 300u64;
        let mut inserted: Vec<(String, u64)> = Vec::with_capacity(count as usize);
        let mut previous = object_map(&cache);

        for i in 0..count {
            let size = 24 + (i % 56) as usize; // 24..=79, all below the per-object cap
            let mut data = vec![0u8; size];
            data[..8].copy_from_slice(&i.to_be_bytes());
            let digest = format!("{:X}", md5::compute(&data));

            let before_stats = cache.stats().snapshot();
            assert!(cache.put(&digest, &data).unwrap());

            // Give the new object a deterministic position in the age order.
            let path = cache.object_path(&digest).unwrap();
            set_times(&path, base + Duration::from_secs(i));

            let current = object_map(&cache);
            let evicted: Vec<u64> = previous
                .iter()
                .filter(|(path, _)| !current.contains_key(*path))
                .map(|(_, size)| *size)
                .collect();
            let after_stats = cache.stats().snapshot();
            assert_eq!(
                after_stats.files_stored - before_stats.files_stored,
                1,
                "iteration {i}"
            );
            assert_eq!(
                after_stats.bytes_stored - before_stats.bytes_stored,
                size as u64,
                "iteration {i}"
            );
            assert_eq!(
                after_stats.files_evicted - before_stats.files_evicted,
                evicted.len() as u64,
                "iteration {i}: files_evicted must match removed files"
            );
            assert_eq!(
                after_stats.bytes_evicted - before_stats.bytes_evicted,
                evicted.iter().sum::<u64>(),
                "iteration {i}: bytes_evicted must match removed bytes"
            );

            inserted.push((digest, size as u64));
            previous = current;
            assert_accounting(&cache, Some(total));
            assert!(
                leftover_temp_files(&root).is_empty(),
                "temporary file left after iteration {i}"
            );
        }

        // With 300 objects averaging ~51 bytes into a 4 KiB cache, the oldest
        // entries must have been forced out.
        let snapshot = cache.stats().snapshot();
        assert!(snapshot.files_evicted > 0);
        assert_eq!(
            snapshot.files_on_disk,
            snapshot.files_stored - snapshot.files_evicted,
            "no replacements or discards happened, so stored - evicted must be resident"
        );
        assert_eq!(
            snapshot.bytes_on_disk,
            snapshot.bytes_stored - snapshot.bytes_evicted,
            "no replacements or discards happened, so stored - evicted must be resident"
        );

        // Hits and misses: `lookup` is the hit primitive the relay counts. A
        // hit must agree with `get`, and oldest-first eviction leaves a suffix
        // of the insertion order resident.
        let present: Vec<bool> = inserted
            .iter()
            .map(|(digest, _)| cache.lookup(digest).is_some())
            .collect();
        for ((digest, _), hit) in inserted.iter().zip(&present) {
            assert_eq!(
                cache.get(digest).unwrap().is_some(),
                *hit,
                "get and lookup disagree for {digest}"
            );
        }
        let first_present = present
            .iter()
            .position(|hit| *hit)
            .expect("the newest object must remain");
        assert!(first_present > 0, "the oldest objects must be evicted");
        assert!(
            present[..first_present].iter().all(|hit| !*hit),
            "evicted objects must be a prefix of the insertion order"
        );
        assert!(
            present[first_present..].iter().all(|hit| *hit),
            "retained objects must be a suffix of the insertion order"
        );
        assert!(*present.last().unwrap(), "the newest object must remain");

        let hits = present.iter().filter(|hit| **hit).count() as u64;
        let misses = present.len() as u64 - hits;
        assert_eq!(hits + misses, count);
        assert_eq!(hits, snapshot.files_on_disk, "one hit per resident object");
        assert_eq!(
            snapshot.bytes_on_disk,
            inserted
                .iter()
                .zip(&present)
                .filter(|(_, hit)| **hit)
                .map(|((_, size), _)| *size)
                .sum::<u64>(),
            "resident bytes must be the retained insertions"
        );

        // Rebuilding the counters from the directory must agree with the live
        // ones and must not evict anything further.
        drop(cache);
        let reopened = Cache::open(&root, 0, Some(per_object), Some(total)).unwrap();
        let rebuilt = reopened.stats().snapshot();
        assert_eq!(rebuilt.bytes_on_disk, snapshot.bytes_on_disk);
        assert_eq!(rebuilt.files_on_disk, snapshot.files_on_disk);
        assert_accounting(&reopened, Some(total));
        let _ = fs::remove_dir_all(root);
    }

    /// Replacement and discard churn against a small cache. Each step checks
    /// the eviction counters against the files that actually vanished, and the
    /// final counters against the directory scan.
    #[test]
    fn soak_replace_and_discard_churn_keeps_accounting() {
        let root = temp_root("soak-churn");
        let per_object = 256u64;
        let total = 4096u64;
        let cache = Cache::open(&root, 0, Some(per_object), Some(total)).unwrap();
        // Drive `put` directly: the same-digest, different-length case is the
        // replacement path that must not double-count bytes or files.
        let digests: Vec<String> = (0..80u64)
            .map(|i| format!("{:X}", md5::compute(format!("seed-{i}"))))
            .collect();
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let start = cache.stats().snapshot();
        let mut previous = object_map(&cache);
        let mut new_publishes = 0u64;
        let mut discards = 0u64;

        for i in 0..500u64 {
            let rotated = &digests[((i * 7) % digests.len() as u64) as usize];
            let before_stats = cache.stats().snapshot();
            let before_map = previous;

            // On a discard turn, pick a digest that is actually resident so
            // the churn also removes live entries rather than only missing.
            let discard_target = if i % 9 == 0 {
                digests
                    .iter()
                    .find(|digest| cache.lookup(digest.as_str()).is_some())
            } else {
                None
            };

            if let Some(digest) = discard_target {
                let removed = cache.discard(digest).unwrap();
                assert!(removed, "the chosen discard target must be resident");
                discards += 1;
                let after_map = object_map(&cache);
                let after_stats = cache.stats().snapshot();
                assert_eq!(
                    after_stats.files_evicted, before_stats.files_evicted,
                    "discard must not count as eviction"
                );
                assert_eq!(
                    after_stats.bytes_evicted, before_stats.bytes_evicted,
                    "discard must not count as eviction"
                );
                let removed_bytes: u64 = before_map
                    .iter()
                    .filter(|(path, _)| !after_map.contains_key(*path))
                    .map(|(_, size)| *size)
                    .sum();
                assert_eq!(
                    after_stats.bytes_on_disk + removed_bytes,
                    before_stats.bytes_on_disk,
                    "iteration {i}: discard accounting"
                );
                previous = after_map;
            } else {
                let digest = rotated;
                let size = 40 + (i as usize % 89); // 40..=128, below the per-object cap
                let mut data = vec![(i % 251) as u8; size];
                data[..8].copy_from_slice(&i.to_be_bytes());
                let existed = cache.lookup(digest).is_some();
                assert!(cache.put(digest, &data).unwrap());
                if !existed {
                    new_publishes += 1;
                }
                let path = cache.object_path(digest).unwrap();
                set_times(&path, base + Duration::from_secs(i));

                let after_map = object_map(&cache);
                let evicted: Vec<u64> = before_map
                    .iter()
                    .filter(|(path, _)| !after_map.contains_key(*path))
                    .map(|(_, size)| *size)
                    .collect();
                let after_stats = cache.stats().snapshot();
                assert_eq!(
                    after_stats.files_stored - before_stats.files_stored,
                    1,
                    "iteration {i}"
                );
                assert_eq!(
                    after_stats.bytes_stored - before_stats.bytes_stored,
                    size as u64,
                    "iteration {i}"
                );
                assert_eq!(
                    after_stats.files_evicted - before_stats.files_evicted,
                    evicted.len() as u64,
                    "iteration {i}: files_evicted must match removed files"
                );
                assert_eq!(
                    after_stats.bytes_evicted - before_stats.bytes_evicted,
                    evicted.iter().sum::<u64>(),
                    "iteration {i}: bytes_evicted must match removed bytes"
                );
                previous = after_map;
            }

            assert_accounting(&cache, Some(total));
            assert!(
                leftover_temp_files(&root).is_empty(),
                "temporary file left after iteration {i}"
            );
        }

        let end = cache.stats().snapshot();
        assert!(end.files_evicted > start.files_evicted, "churn must evict");
        assert!(discards > 0, "churn must discard");
        assert_eq!(
            end.files_on_disk as i64 - start.files_on_disk as i64,
            new_publishes as i64
                - (end.files_evicted - start.files_evicted) as i64
                - discards as i64,
            "every new file must be accounted for by eviction or discard"
        );
        assert_accounting(&cache, Some(total));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn per_object_limit_bypasses_the_cache() {
        let root = temp_root("object-limit");
        let cache = Cache::open(&root, 0, Some(4), None).unwrap();
        assert!(cache.should_cache_size(4));
        assert!(!cache.should_cache_size(5));
    }

    #[test]
    fn stores_and_reads_by_digest() {
        let root = temp_root("store");
        let cache = Cache::open(&root, 0, None, None).unwrap();
        let digest = "0123456789abcdef0123456789abcdef";
        assert!(cache.get(digest).unwrap().is_none());
        assert!(cache.put(digest, b"hello").unwrap());
        assert_eq!(cache.get(digest).unwrap().unwrap(), b"hello");
        assert_eq!(cache.stats().snapshot().bytes_on_disk, 5);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn lookup_returns_a_streamable_hit_without_reading() {
        let root = temp_root("lookup");
        let cache = Cache::open(&root, 0, None, None).unwrap();
        let data = b"streamable";
        let digest = format!("{:X}", md5::compute(data));
        assert!(cache.put(&digest, data).unwrap());
        let (path, size) = cache.lookup(&digest).expect("hit");
        assert_eq!(size, data.len() as u64);
        assert!(path.is_file());
        assert!(cache.get(&digest).unwrap().is_some());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cache_accepts_objects_above_the_old_memory_ceiling() {
        let root = temp_root("large-policy");
        let cache = Cache::open(&root, 0, None, None).unwrap();
        assert!(cache.should_cache_size(128 * 1024 * 1024));
        let limited = Cache::open(&root, 0, Some(1024), None).unwrap();
        assert!(!limited.should_cache_size(2048));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn streaming_writer_publishes_after_commit() {
        let root = temp_root("stream");
        let cache = Cache::open(&root, 0, None, None).unwrap();
        let data = b"streamed body";
        let digest = format!("{:X}", md5::compute(data));
        let mut writer = cache.begin(&digest).unwrap().expect("writer");
        assert!(writer.append(&data[..5]).unwrap());
        assert!(writer.append(&data[5..]).unwrap());
        assert!(writer.commit(&digest, data.len() as u64).unwrap());
        assert_eq!(cache.get(&digest).unwrap().unwrap(), data);
        assert_eq!(cache.stats().snapshot().bytes_on_disk, data.len() as u64);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn streaming_writer_rejects_bad_digest_and_size() {
        let root = temp_root("stream-bad");
        let cache = Cache::open(&root, 0, None, None).unwrap();
        let data = b"streamed body";
        let digest = format!("{:X}", md5::compute(data));

        let mut wrong_digest = cache.begin(&digest).unwrap().unwrap();
        wrong_digest.append(data).unwrap();
        assert!(!wrong_digest
            .commit("00000000000000000000000000000000", data.len() as u64)
            .unwrap());
        assert!(cache.get(&digest).unwrap().is_none());

        let mut wrong_size = cache.begin(&digest).unwrap().unwrap();
        wrong_size.append(data).unwrap();
        assert!(!wrong_size.commit(&digest, data.len() as u64 + 1).unwrap());
        assert!(cache.get(&digest).unwrap().is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn dropping_a_streaming_writer_leaves_no_temp_file() {
        let root = temp_root("stream-drop");
        let cache = Cache::open(&root, 0, None, None).unwrap();
        let digest = format!("{:X}", md5::compute(b"partial"));
        {
            let mut writer = cache.begin(&digest).unwrap().unwrap();
            writer.append(b"partial").unwrap();
        }
        assert!(cache.get(&digest).unwrap().is_none());
        assert!(leftover_temp_files(&root).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn anonymous_writer_publishes_after_commit() {
        let root = temp_root("anonymous");
        let cache = Cache::open(&root, 0, None, None).unwrap();
        let data = b"submitted body";
        let digest = format!("{:X}", md5::compute(data));
        let mut writer = cache.begin_anonymous().unwrap();
        assert!(writer.append(&data[..5]).unwrap());
        assert!(writer.append(&data[5..]).unwrap());
        // The P4 digest is requested in upper case and matched case-insensitively.
        assert!(writer.commit_as(&digest, data.len() as u64).unwrap());
        assert_eq!(cache.get(&digest).unwrap().unwrap(), data);
        let snapshot = cache.stats().snapshot();
        assert_eq!(snapshot.bytes_on_disk, data.len() as u64);
        assert_eq!(snapshot.files_on_disk, 1);
        assert_eq!(snapshot.files_stored, 1);
        assert_eq!(snapshot.bytes_stored, data.len() as u64);
        assert!(leftover_temp_files(&root).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn anonymous_writer_rejects_bad_size_and_digest() {
        let root = temp_root("anonymous-bad");
        let cache = Cache::open(&root, 0, None, None).unwrap();
        let data = b"submitted body";
        let digest = format!("{:X}", md5::compute(data));

        let mut wrong_digest = cache.begin_anonymous().unwrap();
        wrong_digest.append(data).unwrap();
        assert!(!wrong_digest
            .commit_as("00000000000000000000000000000000", data.len() as u64)
            .unwrap());
        assert!(cache.get(&digest).unwrap().is_none());

        let mut wrong_size = cache.begin_anonymous().unwrap();
        wrong_size.append(data).unwrap();
        assert!(!wrong_size
            .commit_as(&digest, data.len() as u64 + 1)
            .unwrap());
        assert!(cache.get(&digest).unwrap().is_none());

        assert!(leftover_temp_files(&root).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn dropping_an_anonymous_writer_leaves_no_temp_file() {
        let root = temp_root("anonymous-drop");
        let cache = Cache::open(&root, 0, None, None).unwrap();
        {
            let mut writer = cache.begin_anonymous().unwrap();
            writer.append(b"partial").unwrap();
            assert_eq!(leftover_temp_files(&root).len(), 1);
        }
        assert!(leftover_temp_files(&root).is_empty());

        // An explicit abort behaves like a drop.
        let mut writer = cache.begin_anonymous().unwrap();
        writer.append(b"partial").unwrap();
        writer.abort();
        assert!(leftover_temp_files(&root).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn anonymous_writer_stops_above_the_size_ceiling() {
        let root = temp_root("anonymous-limit");
        let cache = Cache::open(&root, 0, Some(4), None).unwrap();
        let digest = format!("{:X}", md5::compute(b"12345"));
        let mut writer = cache.begin_anonymous().unwrap();
        assert!(!writer.append(b"12345").unwrap());
        assert!(leftover_temp_files(&root).is_empty());
        drop(writer);
        assert!(cache.get(&digest).unwrap().is_none());

        // A body that only fails the policy at commit time is also discarded.
        let cache = Cache::open(&root, 10, None, None).unwrap();
        let digest = format!("{:X}", md5::compute(b"tiny"));
        let mut writer = cache.begin_anonymous().unwrap();
        assert!(writer.append(b"tiny").unwrap());
        assert!(!writer.commit_as(&digest, 4).unwrap());
        assert!(cache.get(&digest).unwrap().is_none());
        assert!(leftover_temp_files(&root).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn streaming_writer_stops_above_the_size_ceiling() {
        let root = temp_root("stream-limit");
        let cache = Cache::open(&root, 0, Some(4), None).unwrap();
        let digest = format!("{:X}", md5::compute(b"12345"));
        let mut writer = cache.begin(&digest).unwrap().unwrap();
        assert!(!writer.append(b"12345").unwrap());
        assert!(cache.get(&digest).unwrap().is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn replacing_an_object_keeps_accounting_stable() {
        let root = temp_root("replace");
        let cache = Cache::open(&root, 0, None, None).unwrap();
        let digest = "abcdefabcdefabcdefabcdefabcdef12";
        assert!(cache.put(digest, b"hello").unwrap());
        assert!(cache.put(digest, b"hello world").unwrap());
        let snapshot = cache.stats().snapshot();
        assert_eq!(snapshot.files_on_disk, 1);
        assert_eq!(snapshot.bytes_on_disk, 11);
        assert_eq!(cache.get(digest).unwrap().unwrap(), b"hello world");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn gate_wait_times_out_instead_of_wedging() {
        let gate = Gate::default();
        let held = gate.acquire("abc");
        assert!(gate
            .acquire_timeout("abc", Duration::from_millis(30))
            .is_none());
        drop(held);
        assert!(gate
            .acquire_timeout("abc", Duration::from_millis(30))
            .is_some());
    }

    #[test]
    fn respects_size_limits() {
        let root = temp_root("size");
        let cache = Cache::open(&root, 10, Some(20), None).unwrap();
        assert!(!cache.should_cache_size(9));
        assert!(cache.should_cache_size(10));
        assert!(cache.should_cache_size(20));
        assert!(!cache.should_cache_size(21));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn evicts_oldest_objects_to_fit_total_size() {
        let root = temp_root("evict");
        let cache = Cache::open(&root, 0, None, Some(40)).unwrap();
        let a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let c = "cccccccccccccccccccccccccccccccc";
        assert!(cache.put(a, &[0u8; 20]).unwrap());
        std::thread::sleep(Duration::from_millis(20));
        assert!(cache.put(b, &[1u8; 20]).unwrap());
        std::thread::sleep(Duration::from_millis(20));
        assert!(cache.put(c, &[2u8; 20]).unwrap());
        // Making room for 60 bytes in a 40-byte cache evicts the oldest entry.
        assert!(cache.get(a).unwrap().is_none());
        assert!(cache.get(b).unwrap().is_some());
        assert!(cache.get(c).unwrap().is_some());
        let snapshot = cache.stats().snapshot();
        assert_eq!(snapshot.files_on_disk, 2);
        assert_eq!(snapshot.bytes_on_disk, 40);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn case_mode_changes_the_key_not_the_content() {
        let root = temp_root("case");
        let cache = Cache::open(&root, 0, None, None).unwrap();
        let upper = "ABCDEFABCDEFABCDEFABCDEFABCDEF12";
        let lower = upper.to_ascii_lowercase();
        // Case-insensitive (the default for lbr.proxy.case=1) folds the key.
        assert!(cache.put(upper, b"data").unwrap());
        assert_eq!(cache.get(&lower).unwrap().unwrap(), b"data");
        cache.set_case_insensitive(false);
        // The entry was stored under the folded name. On case-sensitive
        // filesystems a differently-cased key no longer resolves; Windows
        // normalises the path at the filesystem layer, so it still does.
        // Changing the mode requires clearing the cache, as the reference
        // documentation warns.
        #[cfg(not(windows))]
        assert!(cache.get(upper).unwrap().is_none());
        #[cfg(windows)]
        assert!(cache.get(upper).unwrap().is_some());
        assert_eq!(cache.get(&lower).unwrap().unwrap(), b"data");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn purge_removes_old_entries_and_updates_accounting() {
        let root = temp_root("purge");
        let cache = Cache::open(&root, 0, None, None).unwrap();
        let digest = "dddddddddddddddddddddddddddddddd";
        assert!(cache.put(digest, &[7u8; 32]).unwrap());
        let path = cache.object_path(digest).unwrap();
        let old = SystemTime::now() - Duration::from_secs(4 * 86_400);
        set_times(&path, old);
        assert_eq!(cache.purge(1).unwrap(), 1);
        assert_eq!(cache.stats().snapshot().files_on_disk, 0);
        assert_eq!(cache.stats().snapshot().bytes_on_disk, 0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn discard_removes_an_entry() {
        let root = temp_root("discard");
        let cache = Cache::open(&root, 0, None, None).unwrap();
        let digest = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
        assert!(cache.put(digest, b"1234").unwrap());
        assert!(cache.discard(digest).unwrap());
        assert!(cache.get(digest).unwrap().is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn gate_serialises_same_digest() {
        let gate = Gate::default();
        let first = gate.acquire("abc");
        drop(first);
        let _second = gate.acquire("abc");
    }

    fn set_times(path: &Path, time: SystemTime) {
        let file = OpenOptions::new().write(true).open(path).unwrap();
        let times = std::fs::FileTimes::new()
            .set_accessed(time)
            .set_modified(time);
        file.set_times(times).unwrap();
    }
}

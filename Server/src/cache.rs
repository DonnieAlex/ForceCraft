//! Content-addressed file cache for the P4 proxy.
//!
//! The p4 server tells a downloading client the digest of each file in a
//! `client-OpenFile` message. The proxy uses that digest as the cache key and
//! stores the bytes streamed in the following `client-WriteFile` frames. A
//! later transfer with the same digest can be satisfied from local storage
//! without reading the file body from the upstream server.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime};

/// Counters exposed by the proxy's monitor output.
#[derive(Default)]
pub struct CacheStats {
    pub hits: AtomicU64,
    pub misses: AtomicU64,
    pub bytes_served: AtomicU64,
    pub bytes_stored: AtomicU64,
    pub files_stored: AtomicU64,
    pub errors: AtomicU64,
}

impl CacheStats {
    pub fn snapshot(&self) -> StatsSnapshot {
        StatsSnapshot {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            bytes_served: self.bytes_served.load(Ordering::Relaxed),
            bytes_stored: self.bytes_stored.load(Ordering::Relaxed),
            files_stored: self.files_stored.load(Ordering::Relaxed),
            errors: self.errors.load(Ordering::Relaxed),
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
    pub errors: u64,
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
        let digest = digest.to_ascii_lowercase();
        let mut in_flight = self.in_flight.lock().unwrap();
        while in_flight.contains(&digest) {
            in_flight = self.ready.wait(in_flight).unwrap();
        }
        in_flight.insert(digest.clone());
        GateGuard { gate: self, digest }
    }
}

impl Drop for GateGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut in_flight) = self.gate.in_flight.lock() {
            in_flight.remove(&self.digest);
            self.gate.ready.notify_all();
        }
    }
}

/// On-disk cache.
pub struct Cache {
    root: PathBuf,
    min_size: u64,
    max_size: Option<u64>,
    pub stats: Arc<CacheStats>,
    gate: Gate,
}

impl Cache {
    pub fn open(root: impl Into<PathBuf>, min_size: u64, max_size: Option<u64>) -> io::Result<Self> {
        let root = root.into();
        fs::create_dir_all(root.join("objects"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&root)?.permissions();
            permissions.set_mode(0o700);
            let _ = fs::set_permissions(&root, permissions);
        }
        Ok(Self {
            root,
            min_size,
            max_size,
            stats: Arc::new(CacheStats::default()),
            gate: Gate::default(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn stats(&self) -> Arc<CacheStats> {
        Arc::clone(&self.stats)
    }

    pub fn should_cache_size(&self, size: u64) -> bool {
        if size < self.min_size {
            return false;
        }
        if let Some(max) = self.max_size {
            if size > max {
                return false;
            }
        }
        true
    }

    /// Wait for any in-flight writer of `digest` and take ownership.
    pub fn acquire(&self, digest: &str) -> GateGuard<'_> {
        self.gate.acquire(digest)
    }

    pub fn get(&self, digest: &str) -> io::Result<Option<Vec<u8>>> {
        let Some(path) = self.object_path(digest) else {
            return Ok(None);
        };
        match fs::read(&path) {
            Ok(data) => Ok(Some(data)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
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
        let tmp = parent.join(format!(
            ".{}.{}.{}.tmp",
            digest_for_name(digest),
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let result = (|| -> io::Result<()> {
            let mut file = {
                let mut options = OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                options.open(&tmp)?
            };
            file.write_all(data)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, &path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
            self.stats.errors.fetch_add(1, Ordering::Relaxed);
            return result.map(|()| false);
        }
        self.stats
            .bytes_stored
            .fetch_add(data.len() as u64, Ordering::Relaxed);
        self.stats.files_stored.fetch_add(1, Ordering::Relaxed);
        Ok(true)
    }

    /// Remove cached objects whose last modification is older than `days`.
    /// A threshold of zero means "disabled", matching `proxy.clearcachethresh`.
    pub fn purge(&self, days: u64) -> io::Result<u64> {
        if days == 0 {
            return Ok(0);
        }
        let cutoff = SystemTime::now()
            .checked_sub(Duration::from_secs(days.saturating_mul(86_400)))
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let mut removed = 0u64;
        let objects = self.root.join("objects");
        for entry in fs::read_dir(&objects)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                for sub in fs::read_dir(&path)? {
                    let sub = sub?;
                    let sub_path = sub.path();
                    if sub_path.is_dir() {
                        for file in fs::read_dir(&sub_path)? {
                            let file = file?;
                            let file_path = file.path();
                            let metadata = file.metadata()?;
                            if metadata.is_file()
                                && metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH) < cutoff
                            {
                                fs::remove_file(&file_path)?;
                                removed += 1;
                            }
                        }
                    }
                }
            }
        }
        Ok(removed)
    }

    pub fn object_path(&self, digest: &str) -> Option<PathBuf> {
        let digest = digest.to_ascii_lowercase();
        if digest.len() < 4 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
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

    fn temp_root(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "forcecraft-cache-test-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        path
    }

    #[test]
    fn stores_and_reads_by_digest() {
        let root = temp_root("store");
        let cache = Cache::open(&root, 0, None).unwrap();
        let digest = "0123456789abcdef0123456789abcdef";
        assert!(cache.get(digest).unwrap().is_none());
        assert!(cache.put(digest, b"hello").unwrap());
        assert_eq!(cache.get(digest).unwrap().unwrap(), b"hello");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn respects_size_limits() {
        let root = temp_root("size");
        let cache = Cache::open(&root, 10, Some(20)).unwrap();
        assert!(!cache.should_cache_size(9));
        assert!(cache.should_cache_size(10));
        assert!(cache.should_cache_size(20));
        assert!(!cache.should_cache_size(21));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn gate_serialises_same_digest() {
        let gate = Gate::default();
        let first = gate.acquire("abc");
        drop(first);
        let _second = gate.acquire("abc");
    }
}

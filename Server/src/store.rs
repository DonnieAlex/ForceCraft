//! Crash-consistent persistence for legacy JSON server state and named
//! snapshots.
//!
//! `state.json` was the primary snapshot before the SQLite metadata cutover;
//! it is still read as migration input and written for named snapshots
//! (checkpoints/journals). The primary snapshot (`state.json`) is replaced
//! atomically and the previous good snapshot is kept as `state.json.prev`. Both
//! files are flushed with `fsync` before the rename and the containing directory
//! is fsynced after it, so a crash cannot leave a torn snapshot in place of the
//! last committed one. A sidecar `.md5` records the checksum of each file;
//! loading prefers a file that parses as JSON and falls back to the previous
//! snapshot if the primary is missing or unreadable.
//!
//! Named JSON snapshots (journals and legacy checkpoints) use the same durable
//! write path but keep no previous generation. New `admin checkpoint` files are
//! SQLite snapshots handled by [`crate::metadata`].

use serde::de::DeserializeOwned;
use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// MD5 of a byte slice, upper-case hex (matches the historical sidecar format).
pub fn checksum(bytes: &[u8]) -> String {
    format!("{:X}", md5::compute(bytes))
}

fn snapshot_path(root: &Path, name: &str) -> PathBuf {
    root.join(name)
}

fn md5_path(root: &Path, name: &str) -> PathBuf {
    root.join(format!("{name}.md5"))
}

fn parse_snapshot<T: DeserializeOwned>(path: &Path, sidecar: &Path) -> Option<T> {
    let bytes = fs::read(path).ok()?;
    // A present sidecar is an integrity gate. A missing sidecar is accepted for
    // legacy snapshots, but a mismatch is never silently rewritten.
    if sidecar.exists() && !sidecar_matches(sidecar, &bytes) {
        eprintln!(
            "forcecraft: ignoring {} because its checksum sidecar does not match",
            path.display()
        );
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn sidecar_matches(path: &Path, bytes: &[u8]) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    text.split_whitespace()
        .next()
        .map(|value| value.eq_ignore_ascii_case(&checksum(bytes)))
        .unwrap_or(false)
}

/// Load the newest parseable snapshot: `state.json`, then `state.json.prev`.
pub fn load<T: DeserializeOwned>(root: &Path) -> Option<T> {
    let primary = snapshot_path(root, "state.json");
    let previous = snapshot_path(root, "state.json.prev");
    if let Some(value) = parse_snapshot::<T>(&primary, &md5_path(root, "state.json")) {
        return Some(value);
    }
    parse_snapshot::<T>(&previous, &md5_path(root, "state.json.prev"))
}

fn write_sidecar(root: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let path = md5_path(root, name);
    let tmp = root.join(format!("{name}.md5.tmp"));
    let body = format!("{} {}\n", checksum(bytes), name);
    durable_write(&tmp, body.as_bytes())?;
    fs::rename(&tmp, &path)?;
    sync_dir(root)
}

/// Write `bytes` to `path` durably: create with 0600, write all, fsync.
fn durable_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = open_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn open_new(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

fn ensure_root(root: &Path) -> io::Result<()> {
    fs::create_dir_all(root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(root, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Atomically replace the primary state snapshot, keeping the previous one.
#[allow(dead_code)]
pub fn save_primary<T: Serialize>(root: &Path, value: &T) -> io::Result<()> {
    ensure_root(root)?;
    let json = serde_json::to_vec_pretty(value)
        .map_err(|error| io::Error::new(io::ErrorKind::Other, error))?;

    let primary = snapshot_path(root, "state.json");
    let previous = snapshot_path(root, "state.json.prev");
    let staged = root.join("state.json.new");

    // Preserve the current committed snapshot before touching it.
    if let Ok(old) = fs::read(&primary) {
        durable_write(&previous, &old)?;
        let _ = write_sidecar(root, "state.json.prev", &old);
    }

    // Stage the new snapshot, flush it, then publish it atomically.
    durable_write(&staged, &json)?;
    fs::rename(&staged, &primary)?;
    write_sidecar(root, "state.json", &json)?;
    sync_dir(root)
}


/// Durably write a named snapshot (checkpoint, journal) without rotation.
pub fn save_named<T: Serialize>(root: &Path, name: &str, value: &T) -> io::Result<()> {
    ensure_root(root)?;
    let json = serde_json::to_vec_pretty(value)
        .map_err(|error| io::Error::new(io::ErrorKind::Other, error))?;
    let target = snapshot_path(root, name);
    let staged = root.join(format!("{name}.new"));
    durable_write(&staged, &json)?;
    fs::rename(&staged, &target)?;
    write_sidecar(root, name, &json)?;
    sync_dir(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Doc {
        value: String,
        count: u32,
    }

    fn scratch(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("forcecraft-store-{name}-{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn roundtrip_primary() {
        let root = scratch("roundtrip");
        let doc = Doc { value: "a".into(), count: 1 };
        save_primary(&root, &doc).unwrap();
        assert_eq!(load::<Doc>(&root), Some(doc));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn falls_back_to_previous_when_primary_is_torn() {
        let root = scratch("fallback");
        let first = Doc { value: "first".into(), count: 1 };
        let second = Doc { value: "second".into(), count: 2 };
        save_primary(&root, &first).unwrap();
        save_primary(&root, &second).unwrap();
        fs::write(root.join("state.json"), b"{not json").unwrap();
        assert_eq!(load::<Doc>(&root), Some(first));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn accepts_primary_without_sidecar() {
        let root = scratch("no-sidecar");
        let doc = Doc { value: "ok".into(), count: 7 };
        save_primary(&root, &doc).unwrap();
        let _ = fs::remove_file(root.join("state.json.md5"));
        assert_eq!(load::<Doc>(&root), Some(doc));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mismatched_sidecar_is_rejected_without_rewriting_it() {
        let root = scratch("bad-sidecar");
        let first = Doc { value: "first".into(), count: 1 };
        let second = Doc { value: "second".into(), count: 2 };
        save_primary(&root, &first).unwrap();
        save_primary(&root, &second).unwrap();
        let sidecar_before = fs::read_to_string(root.join("state.json.md5")).unwrap();
        let tampered = Doc { value: "tampered".into(), count: 3 };
        fs::write(root.join("state.json"), serde_json::to_vec(&tampered).unwrap()).unwrap();
        assert_eq!(load::<Doc>(&root), Some(first));
        assert_eq!(
            fs::read_to_string(root.join("state.json.md5")).unwrap(),
            sidecar_before
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn named_snapshot_roundtrip() {
        let root = scratch("named");
        let doc = Doc { value: "checkpoint".into(), count: 9 };
        save_named(&root, "checkpoint.1", &doc).unwrap();
        let bytes = fs::read(root.join("checkpoint.1")).unwrap();
        assert!(sidecar_matches(&root.join("checkpoint.1.md5"), &bytes));
        let _ = fs::remove_dir_all(&root);
    }
}

//! Authoritative SQLite metadata store.
//!
//! File and revision metadata live in normalized tables so a save writes only
//! the entries a command touched. Everything else (clients, changes, opened
//! files, have/rev maps, specs, counters, ...) is still serialized as one JSON
//! value in `meta('state')`; that row is deliberately temporary and keeps the
//! first cutover small. Content remains in the content-addressed blob store;
//! the database stores only ids/sizes/digests.
//!
//! `state.json`/`state.json.prev` are read-only migration inputs after the
//! cutover. Named checkpoints/journals continue to use JSON snapshots.

use crate::{DirtyMap, FileRecord, Revision, State};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS files (
    depot          TEXT PRIMARY KEY,
    body           TEXT NOT NULL,
    head_rev       INTEGER NOT NULL DEFAULT 0,
    head_type      TEXT NOT NULL DEFAULT '',
    content_id     TEXT NOT NULL DEFAULT '',
    content_size   INTEGER NOT NULL DEFAULT 0,
    content_digest TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS revisions (
    depot          TEXT NOT NULL,
    rev            INTEGER NOT NULL,
    body           TEXT NOT NULL,
    change         INTEGER NOT NULL DEFAULT 0,
    action         TEXT NOT NULL DEFAULT '',
    content_id     TEXT NOT NULL DEFAULT '',
    content_size   INTEGER NOT NULL DEFAULT 0,
    content_digest TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (depot, rev)
);
CREATE TABLE IF NOT EXISTS meta (
    key  TEXT PRIMARY KEY,
    body TEXT NOT NULL
);
";

fn secure_db_files(root: &str) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let db = db_path(root);
        for path in [
            db.clone(),
            std::path::PathBuf::from(format!("{}-wal", db.display())),
            std::path::PathBuf::from(format!("{}-shm", db.display())),
        ] {
            if path.exists() {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            }
        }
    }
}

pub fn db_path(root: &str) -> PathBuf {
    Path::new(root).join("metadata.db")
}


fn io_err(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::Other, error.to_string())
}

/// Open the database, switch it to a durable WAL configuration and make sure
/// the schema exists. `synchronous=FULL` favours crash safety over throughput,
/// matching the old fsync-per-save behaviour.
fn open(root: &str) -> io::Result<Connection> {
    std::fs::create_dir_all(root)?;
    let conn = Connection::open(db_path(root)).map_err(io_err)?;
    secure_db_files(root);
    conn.busy_timeout(Duration::from_secs(30)).map_err(io_err)?;
    // journal_mode returns the resulting mode, so query it instead of using
    // `pragma_update`.
    let _mode: String = conn
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .map_err(io_err)?;
    conn.pragma_update(None, "synchronous", "FULL")
        .map_err(io_err)?;
    conn.execute_batch(SCHEMA).map_err(io_err)?;
    Ok(conn)
}

/// Load the authoritative metadata store, or `None` when it does not exist (or
/// cannot be read). The caller falls back to the legacy JSON snapshot and
/// migrates it.
#[cfg(test)]
fn exists(root: &str) -> bool {
    db_path(root).exists()
}

pub fn load(root: &str) -> Option<State> {
    let path = db_path(root);
    if !path.is_file() {
        return None;
    }
    secure_db_files(root);
    match load_from(&path) {
        Ok(Some(state)) => Some(state),
        Ok(None) => {
            eprintln!(
                "forcecraft: {} has no state row; falling back to state.json",
                path.display()
            );
            None
        }
        Err(error) => {
            eprintln!(
                "forcecraft: failed to read {}: {error}; falling back to state.json",
                path.display()
            );
            None
        }
    }
}

fn load_from(path: &Path) -> io::Result<Option<State>> {
    let conn = Connection::open(path).map_err(io_err)?;
    let meta: Option<String> = conn
        .query_row("SELECT body FROM meta WHERE key = 'state'", [], |row| {
            row.get(0)
        })
        .optional()
        .map_err(io_err)?;
    let Some(meta) = meta else {
        return Ok(None);
    };
    // The JSON row intentionally omits `files`; `State::files` defaults empty.
    let mut state: State = serde_json::from_str(&meta).map_err(io_err)?;

    let mut files: HashMap<String, FileRecord> = HashMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT depot, body, head_rev, head_type, content_id, content_size, content_digest \
                 FROM files",
            )
            .map_err(io_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, String>(6)?,
                ))
            })
            .map_err(io_err)?;
        for row in rows {
            let (depot, body, head_rev, head_type, content_id, content_size, content_digest) =
                row.map_err(io_err)?;
            let mut record: FileRecord = if body.trim().is_empty() {
                FileRecord::default()
            } else {
                serde_json::from_str(&body).map_err(io_err)?
            };
            // Revisions are their own rows; never trust a duplicated list.
            record.revisions.clear();
            // Fall back to the indexed columns when an older/minimal body
            // omitted a field.
            if record.head_rev == 0 {
                record.head_rev = head_rev.max(0) as u32;
            }
            if record.head_type.is_empty() {
                record.head_type = head_type;
            }
            if record.content_id.is_empty() {
                record.content_id = content_id;
            }
            if record.content_size == 0 {
                record.content_size = content_size.max(0) as u64;
            }
            if record.content_digest.is_empty() {
                record.content_digest = content_digest;
            }
            files.insert(depot, record);
        }
    }
    {
        let mut stmt = conn
            .prepare(
                "SELECT depot, body, rev, change, action, content_id, content_size, content_digest \
                 FROM revisions ORDER BY depot, rev",
            )
            .map_err(io_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, String>(7)?,
                ))
            })
            .map_err(io_err)?;
        for row in rows {
            let (depot, body, rev, change, action, content_id, content_size, content_digest) =
                row.map_err(io_err)?;
            let mut revision: Revision = if body.trim().is_empty() {
                Revision::default()
            } else {
                serde_json::from_str(&body).map_err(io_err)?
            };
            if revision.rev == 0 {
                revision.rev = rev.max(0) as u32;
            }
            if revision.change == 0 {
                revision.change = change.max(0) as u32;
            }
            if revision.action.is_empty() {
                revision.action = action;
            }
            if revision.content_id.is_empty() {
                revision.content_id = content_id;
            }
            if revision.content_size == 0 {
                revision.content_size = content_size.max(0) as u64;
            }
            if revision.content_digest.is_empty() {
                revision.content_digest = content_digest;
            }
            files
                .entry(depot)
                .or_default()
                .revisions
                .push(revision);
        }
    }

    state.files = DirtyMap::from_inner(files);
    Ok(Some(state))
}

/// The JSON body of a file row: the full record without its revision list.
fn file_body(record: &FileRecord) -> io::Result<String> {
    let mut value = serde_json::to_value(record).map_err(io_err)?;
    if let Some(object) = value.as_object_mut() {
        object.remove("revisions");
    }
    serde_json::to_string(&value).map_err(io_err)
}

/// Persist one transaction: the meta row, every dirty file plus its complete
/// revision list, and deletions for removed files. Tracking is cleared only
/// after the transaction commits.
pub fn save(root: &str, state: &mut State) -> io::Result<()> {
    let dirty: Vec<String> = state.files.dirty_keys().iter().cloned().collect();
    let removed: Vec<String> = state.files.removed_keys().iter().cloned().collect();

    let mut conn = open(root)?;
    let tx = conn.transaction().map_err(io_err)?;

    // Serialize the meta row without walking the (potentially large) file map:
    // temporarily take it out, serialize the remaining State, then restore it
    // with its dirty/removed sets intact.
    let files = std::mem::take(&mut state.files);
    let meta = (|| -> io::Result<String> {
        let mut value = serde_json::to_value(&*state).map_err(io_err)?;
        if let Some(object) = value.as_object_mut() {
            object.remove("files");
        }
        serde_json::to_string(&value).map_err(io_err)
    })();
    state.files = files;
    let meta_json = meta?;
    tx.execute(
        "INSERT OR REPLACE INTO meta(key, body) VALUES('state', ?1)",
        params![meta_json],
    )
    .map_err(io_err)?;

    for depot in &removed {
        tx.execute("DELETE FROM revisions WHERE depot = ?1", params![depot])
            .map_err(io_err)?;
        tx.execute("DELETE FROM files WHERE depot = ?1", params![depot])
            .map_err(io_err)?;
    }

    for depot in &dirty {
        let Some(record) = state.files.get(depot) else {
            continue;
        };
        let body = file_body(record)?;
        tx.execute(
            "INSERT OR REPLACE INTO files\
             (depot, body, head_rev, head_type, content_id, content_size, content_digest)\
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                depot,
                body,
                record.head_rev as i64,
                record.head_type,
                record.content_id,
                record.content_size as i64,
                record.content_digest
            ],
        )
        .map_err(io_err)?;
        // A dirty file row always owns the complete revision list so removed
        // revisions cannot linger.
        tx.execute("DELETE FROM revisions WHERE depot = ?1", params![depot])
            .map_err(io_err)?;
        for revision in &record.revisions {
            let revision_body = serde_json::to_string(revision).map_err(io_err)?;
            tx.execute(
                "INSERT OR REPLACE INTO revisions\
                 (depot, rev, body, change, action, content_id, content_size, content_digest)\
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    depot,
                    revision.rev as i64,
                    revision_body,
                    revision.change as i64,
                    revision.action,
                    revision.content_id,
                    revision.content_size as i64,
                    revision.content_digest
                ],
            )
            .map_err(io_err)?;
        }
    }

    tx.commit().map_err(io_err)?;
    secure_db_files(root);
    state.files.clear_tracking();
    Ok(())
}

/// One-time (or repair) import from the legacy JSON state: everything is dirty.
pub fn migrate_from_json(root: &str, state: &mut State) -> io::Result<()> {
    state.files.mark_all_dirty();
    save(root, state)
}

/// Consistent point-in-time SQLite snapshot for `admin checkpoint`.
pub fn checkpoint(root: &str, destination: &Path) -> io::Result<()> {
    if destination.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("checkpoint already exists: {}", destination.display()),
        ));
    }
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let destination = destination
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "non-UTF-8 checkpoint path"))?;
    let conn = open(root)?;
    // VACUUM INTO writes a compact, internally consistent database and includes
    // the current WAL contents.
    conn.execute("VACUUM INTO ?1", params![destination])
        .map_err(io_err)?;
    Ok(())
}

/// Content ids referenced by a metadata database (used to protect blobs that
/// are only reachable from a checkpoint).
pub fn blob_ids_from_db(path: &Path) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    let Ok(conn) = Connection::open(path) else {
        return ids;
    };
    let Ok(mut stmt) =
        conn.prepare("SELECT content_id FROM files UNION SELECT content_id FROM revisions")
    else {
        return ids;
    };
    if let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) {
        for id in rows.flatten() {
            if !id.is_empty() {
                ids.insert(id);
            }
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::default_state;

    fn scratch(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("forcecraft-meta-{name}-{nanos}"));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn record(rev: u32, content_id: &str, digest: &str) -> FileRecord {
        FileRecord {
            head_rev: rev,
            head_action: "add".to_string(),
            head_type: "text".to_string(),
            content_id: content_id.to_string(),
            content_size: 7,
            content_digest: digest.to_string(),
            revisions: vec![Revision {
                rev,
                action: "add".to_string(),
                change: rev,
                content_id: content_id.to_string(),
                content_size: 7,
                content_digest: digest.to_string(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn dirty_map_tracks_mutations_and_clones_clean() {
        let mut map: DirtyMap<String, u32> = DirtyMap::new();
        map.insert("a".to_string(), 1);
        map.insert("b".to_string(), 2);
        assert!(map.dirty_keys().contains("a"));
        assert!(map.dirty_keys().contains("b"));

        let clean = map.clone();
        assert!(clean.dirty_keys().is_empty());
        assert!(clean.removed_keys().is_empty());
        assert_eq!(clean.get("a"), Some(&1));

        map.get_mut(&"a".to_string()).unwrap();
        assert!(map.dirty_keys().contains("a"));

        map.remove(&"b".to_string());
        assert!(!map.dirty_keys().contains("b"));
        assert!(map.removed_keys().contains("b"));
        assert!(map.get("b").is_none());

        // Bulk mutation marks every remaining entry.
        map.insert("c".to_string(), 3);
        map.insert("d".to_string(), 4);
        map.take_dirty();
        for value in map.values_mut() {
            *value += 1;
        }
        assert!(map.dirty_keys().contains("a"));
        assert!(map.dirty_keys().contains("c"));
        assert!(map.dirty_keys().contains("d"));

        // Re-inserting a removed key cancels the pending delete.
        map.insert("b".to_string(), 9);
        assert!(!map.removed_keys().contains("b"));
        assert!(map.dirty_keys().contains("b"));

        map.clear_tracking();
        assert!(map.dirty_keys().is_empty());
        assert!(map.removed_keys().is_empty());
    }

    #[test]
    fn metadata_roundtrip_updates_and_removes_files() {
        let root = scratch("roundtrip");
        let root_s = root.to_string_lossy().into_owned();
        let mut state = default_state();
        state.typemap = "binary //depot/....png".to_string();
        state.next_change = 42;
        state
            .users
            .insert("alice".to_string(), "alice@example.com".to_string());
        state.files.insert(
            "//depot/a.txt".to_string(),
            record(1, &"a".repeat(64), "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
        );
        state.files.insert(
            "//depot/b.bin".to_string(),
            record(1, &"b".repeat(64), "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"),
        );

        save(&root_s, &mut state).unwrap();
        assert!(state.files.dirty_keys().is_empty());
        assert!(state.files.removed_keys().is_empty());

        let loaded = load(&root_s).expect("metadata db");
        assert_eq!(loaded.typemap, "binary //depot/....png");
        assert_eq!(loaded.next_change, 42);
        assert_eq!(
            loaded.users.get("alice").map(String::as_str),
            Some("alice@example.com")
        );
        assert_eq!(loaded.files.len(), 2);
        let a = loaded.files.get("//depot/a.txt").unwrap();
        assert_eq!(a.head_rev, 1);
        assert_eq!(a.content_id, "a".repeat(64));
        assert_eq!(a.content_size, 7);
        assert_eq!(a.content_digest, "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
        assert_eq!(a.revisions.len(), 1);
        assert_eq!(a.revisions[0].content_id, "a".repeat(64));
        assert_eq!(a.revisions[0].content_size, 7);

        // A dirty update rewrites only that file; a removal deletes the row and
        // its revisions.
        let mut loaded = loaded;
        loaded
            .files
            .get_mut(&"//depot/a.txt".to_string())
            .unwrap()
            .head_rev = 2;
        loaded.files.remove(&"//depot/b.bin".to_string());
        assert!(loaded.files.dirty_keys().contains("//depot/a.txt"));
        assert!(loaded.files.removed_keys().contains("//depot/b.bin"));
        save(&root_s, &mut loaded).unwrap();
        assert!(loaded.files.dirty_keys().is_empty());
        assert!(loaded.files.removed_keys().is_empty());

        let reopened = load(&root_s).expect("metadata db after update");
        assert_eq!(reopened.files.len(), 1);
        assert_eq!(reopened.files.get("//depot/a.txt").unwrap().head_rev, 2);
        assert!(!reopened.files.contains_key("//depot/b.bin"));
        assert_eq!(reopened.typemap, "binary //depot/....png");

        let conn = Connection::open(db_path(&root_s)).unwrap();
        let (id, size, digest): (String, i64, String) = conn
            .query_row(
                "SELECT content_id, content_size, content_digest FROM files WHERE depot = ?1",
                params!["//depot/a.txt"],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(id, "a".repeat(64));
        assert_eq!(size, 7);
        assert_eq!(digest, "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
        let revision_rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM revisions WHERE depot = ?1",
                params!["//depot/b.bin"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(revision_rows, 0);
        let meta_body: String = conn
            .query_row("SELECT body FROM meta WHERE key = 'state'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(!meta_body.contains("\"files\""));
        let file_body: String = conn
            .query_row(
                "SELECT body FROM files WHERE depot = ?1",
                params!["//depot/a.txt"],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!file_body.contains("\"revisions\""));
        assert!(!file_body.contains("\"content\""));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wal_mode_survives_reopen_and_integrity_is_ok() {
        let root = scratch("wal");
        let root_s = root.to_string_lossy().into_owned();
        let mut state = default_state();
        state.files.insert(
            "//depot/a.txt".to_string(),
            record(1, &"c".repeat(64), "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC"),
        );
        save(&root_s, &mut state).unwrap();
        drop(state);

        let reopened = load(&root_s).expect("reopen");
        assert_eq!(reopened.files.len(), 1);

        let conn = Connection::open(db_path(&root_s)).unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_lowercase(), "wal");
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn migration_from_existing_state_json_preserves_data() {
        let root = scratch("migrate");
        let root_s = root.to_string_lossy().into_owned();
        let content_id = crate::write_blob(&root_s, b"payload").unwrap();
        let mut state: State = default_state();
        state.typemap = "text".to_string();
        state
            .clients
            .insert("ws".to_string(), "Client:\tws\n".to_string());
        state.files.insert(
            "//depot/migrated.txt".to_string(),
            record(3, &content_id, "DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD"),
        );
        std::fs::create_dir_all(&root).unwrap();
        crate::store::save_primary(&root, &state).unwrap();
        assert!(!exists(&root_s));

        let loaded = crate::load_state(&root_s);
        assert!(exists(&root_s));
        assert_eq!(loaded.files.len(), 1);
        assert_eq!(
            loaded
                .files
                .get("//depot/migrated.txt")
                .unwrap()
                .revisions[0]
                .rev,
            3
        );
        // The JSON snapshot remains as a read-only fallback/migration input.
        assert!(root.join("state.json").is_file());

        let from_db = load(&root_s).expect("migrated db");
        assert_eq!(from_db.typemap, "text");
        assert_eq!(
            from_db.clients.get("ws").map(String::as_str),
            Some("Client:\tws\n")
        );
        assert_eq!(
            from_db
                .files
                .get("//depot/migrated.txt")
                .unwrap()
                .content_id,
            content_id
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}


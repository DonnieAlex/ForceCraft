//! Optional tamper-evident hash chain for local audit JSON lines.
//!
//! When `FORCECRAFT_AUDIT_CHAIN=1` and a local `FORCECRAFT_AUDIT_LOG` file is
//! configured, every record written by the server gains three members:
//!
//! - `seq`: 1-based position inside the current file (a rotation starts a new
//!   segment),
//! - `prev`: the `hash` of the previous record, or [`GENESIS_HASH`] for the
//!   first record of a segment,
//! - `hash`: SHA-256 of this record, defined below.
//!
//! The digest covers a canonical form, not the bytes as stored, so whitespace
//! or member order in a hand-edited file does not change the result:
//!
//! ```text
//! body  = compact JSON object with "prev" and "hash" removed, keys sorted
//! hash  = SHA-256("forcecraft-audit-chain-v1\n" + prev + "\n" + body)
//! ```
//!
//! `prev` is part of the input separately and is also removed from `body`, so
//! it is never hashed twice. The canonical form is what `serde_json` produces
//! for an object: compact separators and lexicographically ordered keys.
//!
//! The writer also maintains a small anchor file next to the log
//! (`<log>.head`) with the newest `hash` and record count. The anchor is what
//! makes an otherwise valid but shortened file detectable: without it a
//! verifier can prove that the records present are internally consistent, but
//! cannot tell whether more records existed. The anchor is a local file with
//! the same owner as the log; an attacker who can rewrite both can also rewrite
//! the anchor. Ship lines to an external collector when the threat model
//! includes that attacker.
//!
//! Rotation renames the active file and starts a new chain segment at
//! [`GENESIS_HASH`] in the new active file. The rotated file's anchor moves
//! with it to the matching backup name (`audit.log.1.head` beside
//! `audit.log.1`), so a rotated segment is verified against its own anchor; the
//! new active file starts a fresh anchor. Both segments are verified on their
//! own.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

/// Domain separator so an audit digest cannot be confused with another
/// SHA-256 use in the server.
const DOMAIN: &str = "forcecraft-audit-chain-v1";

/// `prev` value of the first record in a chain segment.
pub const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// A record is a chain record only when these members are present.
const PREV_FIELD: &str = "prev";
const HASH_FIELD: &str = "hash";
const SEQ_FIELD: &str = "seq";

/// True when `value` is 64 lowercase or uppercase hex characters.
pub fn is_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Compute the digest of `record` linked to `prev`.
///
/// `record` may contain `prev`/`hash`/`seq`; `prev` and `hash` are removed
/// before the canonical body is produced. The caller owns `seq` and any other
/// members and must set them before calling.
pub fn record_hash(prev: &str, record: &Value) -> Result<String, String> {
    if !is_hash(prev) {
        return Err("previous hash is not 64 hex characters".to_string());
    }
    let mut canonical = record.clone();
    let Some(object) = canonical.as_object_mut() else {
        return Err("audit record is not a JSON object".to_string());
    };
    object.remove(PREV_FIELD);
    object.remove(HASH_FIELD);
    let body = serde_json::to_string(&canonical)
        .map_err(|error| format!("cannot canonicalize audit record: {error}"))?;
    let mut hasher = Sha256::new();
    hasher.update(DOMAIN.as_bytes());
    hasher.update(b"\n");
    hasher.update(prev.as_bytes());
    hasher.update(b"\n");
    hasher.update(body.as_bytes());
    Ok(hex(hasher.finalize().as_slice()))
}

/// Add `prev` and `hash` to a record whose `seq` is already set.
///
/// Returns the new hash. Any pre-existing `prev`/`hash` members are replaced.
pub fn seal(prev: &str, record: &mut Value) -> Result<String, String> {
    {
        let Some(object) = record.as_object_mut() else {
            return Err("audit record is not a JSON object".to_string());
        };
        object.remove(HASH_FIELD);
        object.insert(PREV_FIELD.to_string(), Value::String(prev.to_string()));
    }
    let hash = record_hash(prev, record)?;
    let Some(object) = record.as_object_mut() else {
        return Err("audit record is not a JSON object".to_string());
    };
    object.insert(HASH_FIELD.to_string(), Value::String(hash.clone()));
    Ok(hash)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The newest record known to the writer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub hash: String,
    pub records: u64,
}

/// Path of the anchor sidecar for `log`.
pub fn anchor_path(log: &Path) -> PathBuf {
    let mut name = log.as_os_str().to_os_string();
    name.push(".head");
    PathBuf::from(name)
}

/// Read the anchor sidecar. A missing file is `None`; a malformed file is an
/// error so callers do not silently fall back to an unanchored check.
pub fn read_anchor(log: &Path) -> std::io::Result<Option<Anchor>> {
    let path = anchor_path(log);
    let mut file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    let value: Value = serde_json::from_str(text.trim())
        .map_err(|error| invalid_data(format!("malformed anchor {}: {error}", path.display())))?;
    let hash = value
        .get(HASH_FIELD)
        .and_then(Value::as_str)
        .filter(|hash| is_hash(hash))
        .ok_or_else(|| invalid_data(format!("anchor {} has no valid hash", path.display())))?;
    let records = value
        .get("records")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid_data(format!("anchor {} has no record count", path.display())))?;
    Ok(Some(Anchor {
        hash: hash.to_string(),
        records,
    }))
}

fn invalid_data(message: String) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message)
}

/// Replace the anchor sidecar with `anchor`.
///
/// The new value is written to a temporary file and renamed into place so a
/// crash cannot leave a half-written anchor. Unix replacement is atomic;
/// Windows needs the destination removed first because `rename` refuses to
/// overwrite there.
pub fn write_anchor(log: &Path, anchor: &Anchor) -> std::io::Result<()> {
    let target = anchor_path(log);
    let mut temporary = target.as_os_str().to_os_string();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let line = serde_json::to_vec(&serde_json::json!({
        HASH_FIELD: anchor.hash,
        "records": anchor.records,
    }))
    .map_err(|error| std::io::Error::new(std::io::ErrorKind::Other, error.to_string()))?;
    {
        let mut options = std::fs::OpenOptions::new();
        options.create(true).write(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(&line)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
    }
    match std::fs::rename(&temporary, &target) {
        Ok(()) => Ok(()),
        Err(_) => {
            let _ = std::fs::remove_file(&target);
            std::fs::rename(&temporary, &target)
        }
    }
}

/// The first integrity problem found while walking a chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// 1-based physical line in the file, or `None` for a problem that is only
    /// visible at the end (a truncated tail or an anchor mismatch).
    pub line: Option<usize>,
    pub message: String,
}

/// Result of verifying one file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerifyReport {
    /// Number of chained records that were accepted.
    pub records: u64,
    /// `hash` of the last accepted record, when the file has a chain.
    pub last_hash: Option<String>,
    /// True when the writer's anchor sidecar was found and compared.
    pub anchored: bool,
    /// First problem, or `None` when the chain is intact.
    pub failure: Option<Failure>,
}

impl VerifyReport {
    pub fn ok(&self) -> bool {
        self.failure.is_none()
    }
}

/// Verify a log file and its `<log>.head` anchor when present.
pub fn verify_path(log: impl AsRef<Path>) -> std::io::Result<VerifyReport> {
    let log = log.as_ref();
    let anchor = read_anchor(log)?;
    let file = std::fs::File::open(log)?;
    Ok(verify_reader(BufReader::new(file), anchor))
}

/// Verify already-open lines. Split out so tests can feed records directly.
pub fn verify_reader<R: BufRead>(reader: R, anchor: Option<Anchor>) -> VerifyReport {
    let mut report = VerifyReport {
        anchored: anchor.is_some(),
        ..VerifyReport::default()
    };
    let mut expected_prev = GENESIS_HASH.to_string();
    let mut expected_seq = 1u64;
    let mut started = false;
    let mut physical_line = 0usize;

    for line in reader.lines() {
        physical_line += 1;
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                report.failure = Some(Failure {
                    line: Some(physical_line),
                    message: format!("cannot read line: {error}"),
                });
                return report;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let value: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(error) => {
                report.failure = Some(Failure {
                    line: Some(physical_line),
                    message: format!("not JSON: {error}"),
                });
                return report;
            }
        };
        let Some(object) = value.as_object() else {
            report.failure = Some(Failure {
                line: Some(physical_line),
                message: "record is not a JSON object".to_string(),
            });
            return report;
        };
        let prev = object.get(PREV_FIELD).and_then(Value::as_str);
        let hash = object.get(HASH_FIELD).and_then(Value::as_str);
        let seq = object.get(SEQ_FIELD).and_then(Value::as_u64);

        if prev.is_none() && hash.is_none() && seq.is_none() {
            // A pre-chain line from a log that was already in use when the
            // chain was enabled. Allowed only before the chain begins.
            if started {
                report.failure = Some(Failure {
                    line: Some(physical_line),
                    message: "unchained record after the chain started".to_string(),
                });
                return report;
            }
            continue;
        }
        let (Some(prev), Some(hash), Some(seq)) = (prev, hash, seq) else {
            report.failure = Some(Failure {
                line: Some(physical_line),
                message: "partial chain record (needs prev, hash and seq)".to_string(),
            });
            return report;
        };
        if !is_hash(prev) || !is_hash(hash) {
            report.failure = Some(Failure {
                line: Some(physical_line),
                message: "chain hash is not 64 hex characters".to_string(),
            });
            return report;
        }
        if seq == 0 {
            report.failure = Some(Failure {
                line: Some(physical_line),
                message: "chain sequence starts at zero".to_string(),
            });
            return report;
        }
        if !started {
            if prev != GENESIS_HASH {
                report.failure = Some(Failure {
                    line: Some(physical_line),
                    message: "first chained record does not use the genesis hash".to_string(),
                });
                return report;
            }
        } else if prev != expected_prev {
            report.failure = Some(Failure {
                line: Some(physical_line),
                message: format!(
                    "previous hash mismatch: expected {expected_prev}, found {prev}"
                ),
            });
            return report;
        }
        if seq != expected_seq {
            report.failure = Some(Failure {
                line: Some(physical_line),
                message: format!("sequence mismatch: expected {expected_seq}, found {seq}"),
            });
            return report;
        }
        let computed = match record_hash(prev, &value) {
            Ok(computed) => computed,
            Err(error) => {
                report.failure = Some(Failure {
                    line: Some(physical_line),
                    message: error,
                });
                return report;
            }
        };
        if computed != hash {
            report.failure = Some(Failure {
                line: Some(physical_line),
                message: format!("record hash mismatch: expected {computed}, found {hash}"),
            });
            return report;
        }

        started = true;
        report.records += 1;
        report.last_hash = Some(hash.to_string());
        expected_prev = hash.to_string();
        expected_seq = seq + 1;
    }

    let Some(anchor) = anchor else {
        // Structural validity only. Without the writer's anchor a shortened
        // tail is indistinguishable from a complete chain.
        return report;
    };
    if !started {
        if anchor.records == 0 && anchor.hash == GENESIS_HASH {
            return report;
        }
        report.failure = Some(Failure {
            line: None,
            message: format!(
                "anchor expects {} record(s) but the file has no chain",
                anchor.records
            ),
        });
        return report;
    }
    if anchor.records > report.records {
        report.failure = Some(Failure {
            line: Some(report.records as usize + 1),
            message: format!(
                "truncated tail: anchor has {} record(s), file has {}",
                anchor.records, report.records
            ),
        });
        return report;
    }
    if anchor.records == report.records && report.last_hash.as_deref() != Some(anchor.hash.as_str())
    {
        report.failure = Some(Failure {
            line: None,
            message: format!(
                "anchor hash mismatch: expected {}, file ends at {}",
                anchor.hash,
                report.last_hash.as_deref().unwrap_or("<none>")
            ),
        });
    }
    // An anchor with fewer records than the file is not tampering: the log line
    // is written and flushed before the anchor is replaced, so a crash between
    // the two leaves the anchor one or more records behind.
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sealed(prev: &str, seq: u64, func: &str) -> Value {
        let mut value = json!({"time": 1, "func": func, "seq": seq});
        seal(prev, &mut value).unwrap();
        value
    }

    fn lines(values: &[Value]) -> String {
        values
            .iter()
            .map(|value| serde_json::to_string(value).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    }

    #[test]
    fn valid_chain_verifies_and_links_records() {
        let first = sealed(GENESIS_HASH, 1, "alpha");
        let first_hash = first["hash"].as_str().unwrap().to_string();
        let second = sealed(&first_hash, 2, "beta");
        let text = lines(&[first, second]);

        let report = verify_reader(text.as_bytes(), None);
        assert!(report.ok(), "{report:?}");
        assert_eq!(report.records, 2);
        assert!(!report.anchored);
    }

    #[test]
    fn edited_record_breaks_its_own_hash() {
        let first = sealed(GENESIS_HASH, 1, "alpha");
        let text = lines(&[first]);
        let edited = text.replace("\"alpha\"", "\"omega\"");
        let report = verify_reader(edited.as_bytes(), None);
        assert!(!report.ok());
        assert_eq!(report.failure.unwrap().line, Some(1));
    }

    #[test]
    fn reordered_records_break_the_previous_link() {
        let first = sealed(GENESIS_HASH, 1, "alpha");
        let first_hash = first["hash"].as_str().unwrap().to_string();
        let second = sealed(&first_hash, 2, "beta");
        let text = lines(&[second, first]);
        let report = verify_reader(text.as_bytes(), None);
        assert!(!report.ok());
        assert_eq!(report.failure.unwrap().line, Some(1));
    }

    #[test]
    fn anchor_detects_a_truncated_tail() {
        let first = sealed(GENESIS_HASH, 1, "alpha");
        let first_hash = first["hash"].as_str().unwrap().to_string();
        let second = sealed(&first_hash, 2, "beta");
        let anchor = Anchor {
            hash: second["hash"].as_str().unwrap().to_string(),
            records: 2,
        };
        let truncated = lines(&[first]);
        let report = verify_reader(truncated.as_bytes(), Some(anchor));
        assert!(!report.ok());
        let failure = report.failure.unwrap();
        assert!(failure.message.contains("truncated tail"), "{failure:?}");
    }

    #[test]
    fn anchor_detects_a_rewritten_chain() {
        let first = sealed(GENESIS_HASH, 1, "alpha");
        let anchor = Anchor {
            hash: "1".repeat(64),
            records: 1,
        };
        let report = verify_reader(lines(&[first]).as_bytes(), Some(anchor));
        assert!(!report.ok());
        assert!(report
            .failure
            .unwrap()
            .message
            .contains("anchor hash mismatch"));
    }

    #[test]
    fn unchained_prefix_is_accepted_before_the_chain_starts() {
        let first = sealed(GENESIS_HASH, 1, "alpha");
        let text = format!("{{\"legacy\":true}}\n{}", lines(&[first]));
        let report = verify_reader(text.as_bytes(), None);
        assert!(report.ok(), "{report:?}");
        assert_eq!(report.records, 1);
    }

    #[test]
    fn verify_path_reads_the_anchor_and_reports_a_shortened_file() {
        let root = std::env::temp_dir().join(format!(
            "forcecraft-auditchain-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let log = root.join("audit.log");

        let first = sealed(GENESIS_HASH, 1, "alpha");
        let first_hash = first["hash"].as_str().unwrap().to_string();
        let second = sealed(&first_hash, 2, "beta");
        let second_hash = second["hash"].as_str().unwrap().to_string();
        std::fs::write(&log, lines(&[first.clone(), second.clone()])).unwrap();
        write_anchor(
            &log,
            &Anchor {
                hash: second_hash,
                records: 2,
            },
        )
        .unwrap();

        let complete = verify_path(&log).unwrap();
        assert!(complete.ok(), "{complete:?}");
        assert!(complete.anchored);
        assert_eq!(complete.records, 2);

        std::fs::write(&log, lines(&[first])).unwrap();
        let shortened = verify_path(&log).unwrap();
        assert!(!shortened.ok());
        assert!(shortened
            .failure
            .unwrap()
            .message
            .contains("truncated tail"));

        let _ = std::fs::remove_dir_all(&root);
    }
}

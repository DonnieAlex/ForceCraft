//! Content-addressed blob transfer for replica peers.
//!
//! `p4 pull`/`p4 push` already exchange the signed state snapshot, but the CAS
//! bodies live only on the originating server. This module defines the wire
//! primitives that move one immutable blob between replicas:
//!
//! 1. the pulling side asks for one object with a signed `fc-fetchblob`
//!    request (see [`fetch_request`]),
//! 2. the serving side streams an `fc-blob` header, zero or more
//!    `fc-blobchunk` frames of at most [`CHUNK_SIZE`] bytes, and an
//!    `fc-blobend` frame,
//! 3. the pulling side verifies the id, declared size, chunk framing and
//!    SHA-256 digest before renaming a private temporary into the CAS.
//!
//! Objects are addressed exactly like the server's local store:
//!
//! ```text
//! <root>/blobs/<first two hex digits>/<next two hex digits>/<full id>
//! ```
//!
//! where `id` is the 64-character lowercase (or uppercase) hex SHA-256 of the
//! content. All bodies use [`crate::protocol::Message`] frames, so the same
//! framing/checksum logic as the rest of the server applies. Nothing here ever
//! puts the replication secret on the wire; only the derived MAC does.

use crate::protocol::{decode, encode, Message};
use crate::repl::{compute_mac, now_unix, verify_mac};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Number of content bytes carried by one `fc-blobchunk` frame.
pub const CHUNK_SIZE: usize = 64 * 1024;

/// `func` of the frame that introduces one blob body.
pub const BLOB_FUNC: &str = "fc-blob";
/// `func` of a content chunk frame.
pub const BLOB_CHUNK_FUNC: &str = "fc-blobchunk";
/// `func` of the frame that terminates a blob body.
pub const BLOB_END_FUNC: &str = "fc-blobend";
/// `func` of a signed fetch request.
pub const FETCH_FUNC: &str = "fc-fetchblob";
/// Literal prefix of the bytes covered by a fetch request MAC.
///
/// The signed payload is exactly `fc-fetchblob:<id>` (no separator after the
/// id, no JSON, no secret). The id itself is validated before signing and
/// before verification, so the prefix plus 64 hex characters is unambiguous.
pub const FETCH_PAYLOAD_PREFIX: &str = "fc-fetchblob:";

/// Number of hex characters in a SHA-256 blob id.
pub const BLOB_ID_LEN: usize = 64;

/// True when `id` is exactly 64 ASCII hex characters (either case).
///
/// Path separators, dots, whitespace and other characters are rejected, so an
/// id can never escape the `<root>/blobs/<aa>/<bb>/` shard directory.
pub fn is_valid_blob_id(id: &str) -> bool {
    id.len() == BLOB_ID_LEN && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Canonical (lowercase) form of a blob id, or `None` when it is invalid.
///
/// CAS file names are written lowercase by the server's local store; accepting
/// uppercase ids on the wire and normalizing them keeps lookups case-insensitive
/// without changing the on-disk layout.
pub fn canonical_blob_id(id: &str) -> Option<String> {
    if is_valid_blob_id(id) {
        Some(id.to_ascii_lowercase())
    } else {
        None
    }
}

/// Marker for a chunked-body manifest id. A plain blob id is 64 hex
/// characters; this prefix plus a dot makes the two shapes disjoint.
pub const MANIFEST_PREFIX: &str = "c1.";

/// True when `id` is a chunked-body manifest id (`c1.` plus 64 hex).
pub fn is_valid_manifest_id(id: &str) -> bool {
    match id.strip_prefix(MANIFEST_PREFIX) {
        Some(hex) => hex.len() == BLOB_ID_LEN && hex.bytes().all(|byte| byte.is_ascii_hexdigit()),
        None => false,
    }
}

/// True when `id` names any stored object: a whole blob/chunk (64 hex) or a
/// chunked-body manifest (`c1.<64 hex>`). The manifest's own SHA-256 is the
/// hex part; the prefix only distinguishes it from a whole body.
pub fn is_valid_object_id(id: &str) -> bool {
    is_valid_blob_id(id) || is_valid_manifest_id(id)
}

/// Hex digest part of an object id.
pub fn object_hex(id: &str) -> &str {
    id.strip_prefix(MANIFEST_PREFIX).unwrap_or(id)
}

/// Canonical (lowercase) form of an object id, or `None` when invalid.
pub fn canonical_object_id(id: &str) -> Option<String> {
    if is_valid_manifest_id(id) {
        return Some(format!(
            "{MANIFEST_PREFIX}{}",
            object_hex(id).to_ascii_lowercase()
        ));
    }
    canonical_blob_id(id)
}

/// CAS path for `id`: `<root>/blobs/<aa>/<bb>/<id>`.
///
/// Returns `None` for an invalid id. The returned path always uses the
/// canonical lowercase id, matching the local blob store.
pub fn blob_path(root: &str, id: &str) -> Option<PathBuf> {
    let id = canonical_object_id(id)?;
    Some(path_for_canonical(root, &id))
}

fn path_for_canonical(root: &str, canonical_id: &str) -> PathBuf {
    let hex = object_hex(canonical_id);
    Path::new(root)
        .join("blobs")
        .join(&hex[0..2])
        .join(&hex[2..4])
        .join(canonical_id)
}

/// Bytes covered by an `fc-fetchblob` MAC: `fc-fetchblob:<id>`.
///
/// The caller is responsible for validating `id` first (the request builder and
/// verifier both do); this function only renders the documented literal.
pub fn fetch_payload(id: &str) -> String {
    format!("{FETCH_PAYLOAD_PREFIX}{id}")
}

/// Build a signed `fc-fetchblob` request for one object.
///
/// The message contains only `func`, `id`, `ts` and `mac`; the shared secret is
/// never included. The MAC covers [`fetch_payload`] under the timestamp
/// encoding defined by [`crate::repl`]. An invalid id or an unconfigured secret
/// is rejected before a request is produced.
pub fn fetch_request(secret: &str, id: &str) -> io::Result<Message> {
    let id = canonical_object_id(id).ok_or_else(invalid_blob_id)?;
    if secret.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "replication secret is not configured",
        ));
    }
    let timestamp = now_unix();
    let mac = compute_mac(secret, timestamp, &fetch_payload(&id));
    let mut request = Message::new();
    request
        .put("func", FETCH_FUNC)
        .put("id", id.as_str())
        .put("ts", timestamp.to_string())
        .put("mac", mac);
    Ok(request)
}

/// Verify a signed `fc-fetchblob` request and return the canonical blob id.
///
/// Rejects a different `func`, a missing or invalid id, a missing `ts`/`mac`,
/// a MAC mismatch, a timestamp outside `window_seconds`, and an unconfigured
/// secret. Errors are coarse and never contain the secret. There is no legacy
/// unsigned path: blob fetches are always authenticated.
pub fn verify_fetch_request(
    secret: &str,
    request: &Message,
    window_seconds: u64,
) -> Result<String, String> {
    if request.func() != Some(FETCH_FUNC) {
        return Err("not a blob fetch request".to_string());
    }
    let id = request
        .get_str("id")
        .ok_or_else(|| "missing blob id".to_string())?;
    let id = canonical_object_id(id).ok_or_else(|| "invalid blob id".to_string())?;
    let timestamp = request.get_str("ts").unwrap_or_default();
    let mac = request.get_str("mac").unwrap_or_default();
    verify_mac(secret, timestamp, &fetch_payload(&id), mac, window_seconds)?;
    Ok(id)
}

/// Stream the blob `id` from the local CAS to `stream`.
///
/// The body is:
///
/// ```text
/// fc-blob       id, size (decimal u64), sha256 (digest hex)
/// fc-blobchunk  size (decimal byte count), data (raw bytes)   [0..n frames]
/// fc-blobend    id, size, sha256
/// ```
///
/// A missing object, an invalid id, or a non-file CAS entry is rejected before
/// any frame is written. The digest is computed while streaming, so a corrupt
/// on-disk object is detected before `fc-blobend` is sent (the receiver sees a
/// truncated body and keeps no partial object). Bodies are never loaded into
/// memory; only one [`CHUNK_SIZE`] buffer is used.
pub fn send_blob(stream: &mut impl Write, root: &str, id: &str) -> io::Result<()> {
    let id = canonical_object_id(id).ok_or_else(invalid_blob_id)?;
    let path = path_for_canonical(root, &id);
    let mut file = File::open(&path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("blob {id} is not present in the content store"),
            )
        } else {
            error
        }
    })?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("blob {id} is not a regular file"),
        ));
    }
    let size = metadata.len();

    let mut header = Message::new();
    header
        .put("func", BLOB_FUNC)
        .put("id", id.as_str())
        .put("size", size.to_string())
        .put("sha256", id.as_str());
    stream.write_all(&encode(&header))?;

    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; CHUNK_SIZE];
    let mut sent = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        let mut chunk = Message::new();
        chunk
            .put("func", BLOB_CHUNK_FUNC)
            .put("size", (read as u64).to_string())
            .put("data", &buffer[..read]);
        stream.write_all(&encode(&chunk))?;
        sent = sent.checked_add(read as u64).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "blob size overflow")
        })?;
    }

    if sent != size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("blob {id} changed size while it was being sent"),
        ));
    }
    let digest = hex_sha256(hasher.finalize().as_slice());
    if digest != object_hex(&id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("blob {id} does not match its content address"),
        ));
    }

    let mut end = Message::new();
    end.put("func", BLOB_END_FUNC)
        .put("id", id.as_str())
        .put("size", size.to_string())
        .put("sha256", digest.as_str());
    stream.write_all(&encode(&end))?;
    stream.flush()
}

/// Receive one blob body from `stream` into the CAS rooted at `root`.
///
/// `expected_id` is the object the caller asked for; the header id and the
/// trailing digest must both match it. Every chunk must declare its exact byte
/// count, fit in [`CHUNK_SIZE`], and fit inside the header's `u64` size. The
/// whole body is hashed; SHA-256 must equal the id. Truncation (EOF before
/// `fc-blobend`), an early end (underflow), chunks past the declared size,
/// wrong ids/digests and unexpected frames are all errors.
///
/// Content is written to a private `0600` temporary in the destination shard,
/// fsynced, and atomically renamed. If the object already exists, the incoming
/// body is still consumed and verified but the temporary is discarded. On any
/// failure the temporary is removed. Returns the number of content bytes.
pub fn receive_blob(
    stream: &mut impl Read,
    root: &str,
    expected_id: &str,
) -> io::Result<u64> {
    let expected = canonical_object_id(expected_id).ok_or_else(invalid_blob_id)?;

    let header = decode(stream)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "blob stream ended before the fc-blob header",
        )
    })?;
    if header.func() != Some(BLOB_FUNC) {
        return Err(unexpected_frame("blob stream does not start with fc-blob"));
    }

    let id = header
        .get_str("id")
        .ok_or_else(|| invalid_frame("blob header is missing id"))?;
    let id = canonical_object_id(id)
        .ok_or_else(|| invalid_frame("blob header has an invalid id"))?;
    if id != expected {
        return Err(invalid_frame("blob id does not match the requested object"));
    }

    let sha = header
        .get_str("sha256")
        .ok_or_else(|| invalid_frame("blob header is missing sha256"))?;
    let sha = canonical_blob_id(sha)
        .ok_or_else(|| invalid_frame("blob header has an invalid sha256"))?;
    if sha != object_hex(&id) {
        return Err(invalid_frame("blob digest does not match its id"));
    }

    let declared_size = parse_u64_field(&header, "size")?;
    let final_path = path_for_canonical(root, &id);
    if let Some(parent) = final_path.parent() {
        fs::create_dir_all(parent)?;
    }

    // An object already in place needs no temporary; the incoming frames are
    // still read and verified so the connection stays in sync.
    let mut temp = if final_path.is_file() {
        None
    } else {
        Some(TempFile::create(&final_path)?)
    };

    let mut hasher = Sha256::new();
    let mut received = 0u64;
    loop {
        let frame = decode(stream)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "blob stream ended before fc-blobend",
            )
        })?;
        match frame.func().unwrap_or("") {
            BLOB_CHUNK_FUNC => {
                let declared = parse_u64_field(&frame, "size")?;
                let data = frame
                    .get(b"data")
                    .ok_or_else(|| invalid_frame("blob chunk is missing data"))?;
                if declared != data.len() as u64 {
                    return Err(invalid_frame(
                        "blob chunk size does not match its data length",
                    ));
                }
                if declared == 0 {
                    return Err(invalid_frame("blob chunk is empty"));
                }
                if declared > CHUNK_SIZE as u64 {
                    return Err(invalid_frame(
                        "blob chunk exceeds the 64 KiB frame limit",
                    ));
                }
                let next = received.checked_add(declared).ok_or_else(|| {
                    invalid_frame("blob size overflow")
                })?;
                if next > declared_size {
                    return Err(invalid_frame(
                        "blob chunk overruns the declared blob size",
                    ));
                }
                if let Some(temp) = temp.as_mut() {
                    temp.file
                        .as_mut()
                        .expect("temporary file stays open until commit")
                        .write_all(data)?;
                }
                hasher.update(data);
                received = next;
            }
            BLOB_END_FUNC => {
                if let Some(end_id) = frame.get_str("id") {
                    if canonical_object_id(end_id).as_deref() != Some(id.as_str()) {
                        return Err(invalid_frame(
                            "blob end frame has a mismatched id",
                        ));
                    }
                }
                if let Some(end_size) = frame.get_str("size") {
                    if end_size.trim().parse::<u64>().ok() != Some(declared_size) {
                        return Err(invalid_frame(
                            "blob end frame has a mismatched size",
                        ));
                    }
                }
                if let Some(end_sha) = frame.get_str("sha256") {
                    if canonical_blob_id(end_sha).as_deref() != Some(object_hex(&id)) {
                        return Err(invalid_frame(
                            "blob end frame has a mismatched digest",
                        ));
                    }
                }
                if received != declared_size {
                    return Err(invalid_frame(format!(
                        "blob stream ended after {received} of {declared_size} bytes"
                    )));
                }
                let digest = hex_sha256(hasher.finalize().as_slice());
                if digest != object_hex(&id) {
                    return Err(invalid_frame(
                        "blob content does not match its content address",
                    ));
                }
                if let Some(mut temp) = temp.take() {
                    temp.sync_and_close()?;
                    if final_path.is_file() {
                        // Another writer won the race; drop removes the temp.
                        drop(temp);
                    } else {
                        match fs::rename(&temp.path, &final_path) {
                            Ok(()) => {
                                temp.disarm();
                                sync_parent_dir(&final_path);
                            }
                            Err(_error) if final_path.is_file() => {
                                // Concurrent identical object; discard ours.
                                drop(temp);
                            }
                            Err(error) => return Err(error),
                        }
                    }
                }
                return Ok(received);
            }
            _ => {
                return Err(unexpected_frame(
                    "unexpected frame in blob stream",
                ));
            }
        }
    }
}

fn invalid_blob_id() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "invalid blob id (expected 64 hex characters)",
    )
}

fn invalid_frame(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn unexpected_frame(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn parse_u64_field(message: &Message, key: &str) -> io::Result<u64> {
    let text = message
        .get_str(key)
        .ok_or_else(|| invalid_frame(format!("blob frame is missing {key}")))?;
    text.trim()
        .parse::<u64>()
        .map_err(|_| invalid_frame(format!("blob frame has an invalid {key}")))
}

fn hex_sha256(digest: &[u8]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sync_parent_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Private temporary in the destination shard, removed on drop unless the
/// rename into the CAS succeeded.
struct TempFile {
    path: PathBuf,
    file: Option<File>,
    committed: bool,
}

impl TempFile {
    fn create(final_path: &Path) -> io::Result<Self> {
        let parent = final_path.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "blob path has no parent")
        })?;
        let file_name = final_path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "blob path has no file name")
            })?;
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        for _ in 0..16 {
            let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(
                ".{file_name}.tmp-{}-{nanos}-{sequence}",
                std::process::id()
            ));
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&candidate) {
                Ok(file) => {
                    return Ok(Self {
                        path: candidate,
                        file: Some(file),
                        committed: false,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not create a unique blob temporary",
        ))
    }

    /// Flush the content to stable storage and close the descriptor.
    fn sync_and_close(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.take() {
            file.sync_all()?;
        }
        Ok(())
    }

    /// The temporary no longer exists under `path` (rename succeeded).
    fn disarm(&mut self) {
        self.committed = true;
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        // Close before unlinking so Windows can remove the file too.
        self.file.take();
        if !self.committed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::time::{SystemTime, UNIX_EPOCH};

    const SECRET: &str = "unit-test-repl-secret";

    struct TempRoot {
        path: PathBuf,
    }

    impl TempRoot {
        fn new(tag: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "forcecraft-blobtransfer-{tag}-{}-{nanos}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).expect("create temporary test root");
            Self { path }
        }

        fn root(&self) -> &str {
            self.path.to_str().expect("UTF-8 temporary root")
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn sha256_hex(data: &[u8]) -> String {
        Sha256::digest(data)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn store_blob(root: &str, data: &[u8]) -> String {
        let id = sha256_hex(data);
        let path = blob_path(root, &id).expect("valid blob path");
        fs::create_dir_all(path.parent().unwrap()).expect("create shard");
        fs::write(&path, data).expect("write blob");
        id
    }

    fn send_to_vec(root: &str, id: &str) -> Vec<u8> {
        let mut out = Vec::new();
        send_blob(&mut out, root, id).expect("send blob");
        out
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|index| (index % 251) as u8).collect()
    }

    fn header_frame(id: &str, size: u64, sha256: &str) -> Vec<u8> {
        let mut frame = Message::new();
        frame
            .put("func", BLOB_FUNC)
            .put("id", id)
            .put("size", size.to_string())
            .put("sha256", sha256);
        encode(&frame)
    }

    fn chunk_frame(data: &[u8], declared_size: u64) -> Vec<u8> {
        let mut frame = Message::new();
        frame
            .put("func", BLOB_CHUNK_FUNC)
            .put("size", declared_size.to_string())
            .put("data", data);
        encode(&frame)
    }

    fn end_frame(id: &str, size: u64, sha256: &str) -> Vec<u8> {
        let mut frame = Message::new();
        frame
            .put("func", BLOB_END_FUNC)
            .put("id", id)
            .put("size", size.to_string())
            .put("sha256", sha256);
        encode(&frame)
    }

    fn assert_no_temp_files(root: &str, id: &str) {
        let path = blob_path(root, id).expect("valid blob path");
        let parent = path.parent().expect("shard directory");
        let Ok(entries) = fs::read_dir(parent) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(
                !name.contains(".tmp-"),
                "temporary file was left behind: {name}"
            );
        }
    }

    fn receive(bytes: &[u8], root: &str, expected: &str) -> io::Result<u64> {
        let mut cursor = Cursor::new(bytes.to_vec());
        receive_blob(&mut cursor, root, expected)
    }

    #[test]
    fn validates_blob_ids_and_cas_paths() {
        let lower = "ab".repeat(32);
        let upper = lower.to_ascii_uppercase();
        assert!(is_valid_blob_id(&lower));
        assert!(is_valid_blob_id(&upper));
        assert_eq!(canonical_blob_id(&upper).as_deref(), Some(lower.as_str()));

        assert!(!is_valid_blob_id(""));
        assert!(!is_valid_blob_id(&"a".repeat(63)));
        assert!(!is_valid_blob_id(&"a".repeat(65)));
        assert!(!is_valid_blob_id(&"g".repeat(64)));
        assert!(!is_valid_blob_id(&"../".repeat(22)));
        assert!(blob_path("/tmp/root", "not-hex").is_none());

        let path = blob_path("/tmp/root", &upper).expect("valid path");
        assert_eq!(
            path,
            Path::new("/tmp/root")
                .join("blobs")
                .join("ab")
                .join("ab")
                .join(&lower)
        );
    }

    #[test]
    fn fetch_request_roundtrips_without_the_secret() {
        let id = sha256_hex(b"fetch me");
        let request = fetch_request(SECRET, &id).expect("build fetch request");
        assert_eq!(request.func(), Some(FETCH_FUNC));
        assert_eq!(request.get_str("id"), Some(id.as_str()));
        assert!(
            request.get(b"secret").is_none(),
            "signed fetch never carries the secret"
        );
        let ts = request.get_str("ts").expect("timestamp");
        let mac = request.get_str("mac").expect("mac");
        assert_eq!(mac.len(), 64);
        assert_eq!(
            verify_fetch_request(SECRET, &request, 300),
            Ok(id.clone())
        );
        // The MAC covers exactly the documented literal, not another field.
        assert_eq!(
            mac,
            compute_mac(SECRET, ts.parse().unwrap(), &format!("fc-fetchblob:{id}"))
        );

        // Uppercase ids normalize to the same canonical object.
        let upper = fetch_request(SECRET, &id.to_ascii_uppercase()).expect("uppercase id");
        assert_eq!(verify_fetch_request(SECRET, &upper, 300), Ok(id));
    }

    #[test]
    fn fetch_request_rejects_bad_ids_mac_and_stale_timestamp() {
        let id = sha256_hex(b"target");
        let other = sha256_hex(b"other");
        assert!(fetch_request("", &id).is_err());
        assert!(fetch_request(SECRET, "not-an-id").is_err());

        let request = fetch_request(SECRET, &id).expect("build request");

        let mut bad_mac = Message::new();
        bad_mac
            .put("func", FETCH_FUNC)
            .put("id", id.as_str())
            .put("ts", request.get_str("ts").unwrap())
            .put("mac", "0".repeat(64));
        let error = verify_fetch_request(SECRET, &bad_mac, 300).unwrap_err();
        assert!(error.contains("MAC mismatch"), "{error}");

        // Rebinding the MAC to a different id is rejected.
        let mut swapped = request.clone();
        swapped.put("id", other.as_str());
        assert!(verify_fetch_request(SECRET, &swapped, 300).is_err());

        // A correctly signed but stale request is rejected by the window.
        let stale = now_unix().saturating_sub(1_000);
        let stale_mac = compute_mac(SECRET, stale, &fetch_payload(&id));
        let mut old = Message::new();
        old.put("func", FETCH_FUNC)
            .put("id", id.as_str())
            .put("ts", stale.to_string())
            .put("mac", stale_mac);
        let error = verify_fetch_request(SECRET, &old, 300).unwrap_err();
        assert!(error.contains("window"), "{error}");

        // Missing fields and the wrong function are rejected too.
        let mut missing = Message::new();
        missing.put("func", FETCH_FUNC).put("id", id.as_str());
        assert!(verify_fetch_request(SECRET, &missing, 300).is_err());
        let mut wrong_func = request;
        wrong_func.put("func", "fc-dumpstate");
        assert!(verify_fetch_request(SECRET, &wrong_func, 300).is_err());
    }

    #[test]
    fn send_missing_or_invalid_blob_errors_before_writing() {
        let root = TempRoot::new("send-missing");
        let mut out = Vec::new();
        let error = send_blob(&mut out, root.root(), &"a".repeat(64)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(out.is_empty(), "no header may precede a missing blob");

        let mut out = Vec::new();
        let error = send_blob(&mut out, root.root(), "invalid").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(out.is_empty());
    }

    #[test]
    fn roundtrips_a_blob_through_the_wire_frames() {
        let root = TempRoot::new("roundtrip");
        let data = pattern(4_321);
        let id = store_blob(root.root(), &data);
        let wire = send_to_vec(root.root(), &id);

        let dest = TempRoot::new("roundtrip-dest");
        assert_eq!(receive(&wire, dest.root(), &id).unwrap(), data.len() as u64);

        let path = blob_path(dest.root(), &id).expect("received blob path");
        assert_eq!(fs::read(&path).expect("read received blob"), data);
        assert_no_temp_files(dest.root(), &id);
    }

    #[test]
    fn receive_does_not_rewrite_an_existing_valid_object() {
        let root = TempRoot::new("idempotent");
        let data = pattern(8_193);
        let id = store_blob(root.root(), &data);
        let wire = send_to_vec(root.root(), &id);

        assert_eq!(receive(&wire, root.root(), &id).unwrap(), data.len() as u64);
        let path = blob_path(root.root(), &id).expect("received blob path");
        let first = fs::metadata(&path).expect("first receive metadata");
        #[cfg(unix)]
        let first_inode = {
            use std::os::unix::fs::MetadataExt;
            first.ino()
        };
        let first_modified = first.modified().expect("first receive mtime");

        // A second identical body is fully consumed and verified, then
        // discarded: the immutable object keeps its bytes and inode.
        assert_eq!(receive(&wire, root.root(), &id).unwrap(), data.len() as u64);
        let second = fs::metadata(&path).expect("second receive metadata");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(second.ino(), first_inode, "valid object was rewritten");
        }
        assert_eq!(
            second.modified().expect("second receive mtime"),
            first_modified,
            "valid object was rewritten"
        );
        assert_eq!(fs::read(&path).expect("read received blob"), data);
        assert_no_temp_files(root.root(), &id);

        // Exactly one CAS object exists for the shard, not a duplicate.
        let shard = path.parent().expect("shard directory");
        let objects: Vec<_> = fs::read_dir(shard)
            .expect("read shard")
            .flatten()
            .filter(|entry| entry.file_type().map(|kind| kind.is_file()).unwrap_or(false))
            .collect();
        assert_eq!(objects.len(), 1, "duplicate blob objects were created");
    }

    #[test]
    fn roundtrips_a_multi_chunk_body() {
        let root = TempRoot::new("multi-chunk");
        let data = pattern(CHUNK_SIZE * 3 + 17);
        let id = store_blob(root.root(), &data);
        let wire = send_to_vec(root.root(), &id);

        // More than three full chunks plus a tail must arrive byte-for-byte.
        let dest = TempRoot::new("multi-chunk-dest");
        assert_eq!(receive(&wire, dest.root(), &id).unwrap(), data.len() as u64);
        let path = blob_path(dest.root(), &id).expect("received blob path");
        assert_eq!(fs::metadata(&path).unwrap().len(), data.len() as u64);
        assert_eq!(fs::read(&path).expect("read received blob"), data);
        assert_no_temp_files(dest.root(), &id);
    }

    #[test]
    fn roundtrips_an_empty_blob() {
        let root = TempRoot::new("empty");
        let id = store_blob(root.root(), b"");
        let wire = send_to_vec(root.root(), &id);

        let dest = TempRoot::new("empty-dest");
        assert_eq!(receive(&wire, dest.root(), &id).unwrap(), 0);
        let path = blob_path(dest.root(), &id).expect("received blob path");
        assert_eq!(fs::read(&path).expect("read received blob"), b"");
        assert_no_temp_files(dest.root(), &id);
    }

    #[test]
    fn accepts_uppercase_ids_on_the_wire() {
        let root = TempRoot::new("uppercase");
        let data = pattern(1_000);
        let id = store_blob(root.root(), &data);
        let wire = send_to_vec(root.root(), &id.to_ascii_uppercase());

        let dest = TempRoot::new("uppercase-dest");
        assert_eq!(
            receive(&wire, dest.root(), &id.to_ascii_uppercase()).unwrap(),
            data.len() as u64
        );
        assert!(blob_path(dest.root(), &id).unwrap().is_file());
    }

    #[test]
    fn rejects_a_different_requested_id() {
        let root = TempRoot::new("wrong-id");
        let data = pattern(512);
        let id = store_blob(root.root(), &data);
        let wire = send_to_vec(root.root(), &id);
        let dest = TempRoot::new("wrong-id-dest");
        let expected = sha256_hex(b"something else");

        let error = receive(&wire, dest.root(), &expected).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(!blob_path(dest.root(), &id).unwrap().exists());
        assert_no_temp_files(dest.root(), &id);
    }

    #[test]
    fn rejects_a_tampered_body_and_keeps_no_temp() {
        let _root = TempRoot::new("tampered");
        let data = pattern(1_000);
        let id = sha256_hex(&data);

        let mut wire = header_frame(&id, data.len() as u64, &id);
        let mut tampered = data.clone();
        tampered[17] ^= 0xff;
        wire.extend(chunk_frame(&tampered, tampered.len() as u64));
        wire.extend(end_frame(&id, data.len() as u64, &id));

        let dest = TempRoot::new("tampered-dest");
        let error = receive(&wire, dest.root(), &id).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("content address"), "{error}");
        assert!(!blob_path(dest.root(), &id).unwrap().exists());
        assert_no_temp_files(dest.root(), &id);
    }

    #[test]
    fn rejects_a_wrong_header_digest() {
        let _root = TempRoot::new("header-digest");
        let data = b"some bytes";
        let id = sha256_hex(data);
        let other = sha256_hex(b"other bytes");
        let mut wire = header_frame(&id, data.len() as u64, &other);
        wire.extend(chunk_frame(data, data.len() as u64));
        wire.extend(end_frame(&id, data.len() as u64, &other));

        let dest = TempRoot::new("header-digest-dest");
        let error = receive(&wire, dest.root(), &id).unwrap_err();
        assert!(error.to_string().contains("digest"), "{error}");
        assert!(!blob_path(dest.root(), &id).unwrap().exists());
        assert_no_temp_files(dest.root(), &id);
    }

    #[test]
    fn rejects_a_truncated_stream() {
        let root = TempRoot::new("truncated");
        let data = pattern(CHUNK_SIZE + 50);
        let id = store_blob(root.root(), &data);
        let wire = send_to_vec(root.root(), &id);

        for cut in [wire.len() - 1, wire.len() / 2, 1] {
            let dest = TempRoot::new("truncated-dest");
            let error = receive(&wire[..cut], dest.root(), &id).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
            assert!(!blob_path(dest.root(), &id).unwrap().exists());
            assert_no_temp_files(dest.root(), &id);
        }
    }

    #[test]
    fn rejects_oversized_underflowing_and_empty_chunks() {
        // A chunk whose declared size does not match its data is rejected.
        let id = sha256_hex(b"abc");
        let mut wire = header_frame(&id, 3, &id);
        wire.extend(chunk_frame(b"abc", 4));
        let dest = TempRoot::new("underflow-chunk");
        let error = receive(&wire, dest.root(), &id).unwrap_err();
        assert!(error.to_string().contains("does not match"), "{error}");
        assert_no_temp_files(dest.root(), &id);

        // A chunk that runs past the header size is rejected.
        let mut wire = header_frame(&id, 3, &id);
        wire.extend(chunk_frame(b"abcd", 4));
        let dest = TempRoot::new("oversized-chunk");
        let error = receive(&wire, dest.root(), &id).unwrap_err();
        assert!(error.to_string().contains("overruns"), "{error}");
        assert_no_temp_files(dest.root(), &id);

        // Too few bytes before fc-blobend is an underflow.
        let mut wire = header_frame(&id, 3, &id);
        wire.extend(chunk_frame(b"ab", 2));
        wire.extend(end_frame(&id, 3, &id));
        let dest = TempRoot::new("short-body");
        let error = receive(&wire, dest.root(), &id).unwrap_err();
        assert!(error.to_string().contains("2 of 3"), "{error}");
        assert_no_temp_files(dest.root(), &id);

        // Zero-length chunks are never emitted and are rejected.
        let mut wire = header_frame(&id, 3, &id);
        wire.extend(chunk_frame(b"", 0));
        let dest = TempRoot::new("empty-chunk");
        let error = receive(&wire, dest.root(), &id).unwrap_err();
        assert!(error.to_string().contains("empty"), "{error}");
        assert_no_temp_files(dest.root(), &id);
    }

    #[test]
    fn rejects_a_chunk_larger_than_the_frame_limit() {
        let data = vec![7u8; CHUNK_SIZE + 1];
        let id = sha256_hex(&data);
        let mut wire = header_frame(&id, data.len() as u64, &id);
        wire.extend(chunk_frame(&data, data.len() as u64));
        let dest = TempRoot::new("large-chunk");
        let error = receive(&wire, dest.root(), &id).unwrap_err();
        let text = error.to_string();
        assert!(text.contains("64 KiB"), "{text}");
        assert!(text.contains("frame limit"), "{text}");
        assert_no_temp_files(dest.root(), &id);
    }

    #[test]
    fn rejects_unexpected_frames() {
        let root = TempRoot::new("unexpected");
        let data = pattern(64);
        let id = store_blob(root.root(), &data);
        let wire = send_to_vec(root.root(), &id);

        let mut stray = Message::new();
        stray.put("func", "fc-state").put("data", "{}");

        // Put the stray frame before fc-blobend by stripping the real tail.
        let mut interrupted = wire.clone();
        let end_len = encode(&{
            let mut end = Message::new();
            end.put("func", BLOB_END_FUNC)
                .put("id", id.as_str())
                .put("size", data.len().to_string())
                .put("sha256", id.as_str());
            end
        })
        .len();
        interrupted.truncate(wire.len() - end_len);
        interrupted.extend(encode(&stray));

        let dest = TempRoot::new("unexpected-dest");
        let error = receive(&interrupted, dest.root(), &id).unwrap_err();
        assert!(error.to_string().contains("unexpected"), "{error}");
        assert_no_temp_files(dest.root(), &id);

        // A body must start with fc-blob, not an arbitrary frame.
        let mut wrong_header = Message::new();
        wrong_header.put("func", "fc-state");
        let dest = TempRoot::new("wrong-header-dest");
        let error = receive(&encode(&wrong_header), dest.root(), &id).unwrap_err();
        assert!(error.to_string().contains("fc-blob"), "{error}");
    }

    #[test]
    fn deduplicates_when_the_object_already_exists() {
        let root = TempRoot::new("dedup");
        let data = pattern(2_000);
        let id = store_blob(root.root(), &data);
        let wire = send_to_vec(root.root(), &id);

        // Second receive targets the same root: it must consume the body,
        // verify it, discard the temporary, and leave the existing object.
        assert_eq!(receive(&wire, root.root(), &id).unwrap(), data.len() as u64);
        assert_eq!(
            fs::read(blob_path(root.root(), &id).unwrap()).unwrap(),
            data
        );
        assert_no_temp_files(root.root(), &id);

        // Repeating the transfer is still a success.
        assert_eq!(receive(&wire, root.root(), &id).unwrap(), data.len() as u64);
        assert_no_temp_files(root.root(), &id);
    }

    #[test]
    fn send_reports_a_corrupt_cas_object() {
        let root = TempRoot::new("corrupt-cas");
        let original = b"correct content";
        let id = sha256_hex(original);
        let path = blob_path(root.root(), &id).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"different content").unwrap();

        let mut out = Vec::new();
        let error = send_blob(&mut out, root.root(), &id).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        // The header and chunks may already be on the wire, but no end frame
        // is emitted, so a receiver cannot commit a partial object.
        assert!(!out.is_empty());
    }
}

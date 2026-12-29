//! Replay and tamper protection for the internal replication endpoints.
//!
//! `fc-dumpstate`/`fc-loadstate` used to authenticate with a static shared
//! secret. A passive attacker (or a compromised peer log) could replay a
//! captured `fc-loadstate` body forever. Every signed replication body now
//! carries a timestamp and an HMAC-SHA256 tag over that timestamp and the
//! payload:
//!
//! ```text
//! signed_input = ASCII(decimal timestamp) || 0x3A (":") || payload bytes
//! mac          = HMAC-SHA256(key = FORCECRAFT_REPL_SECRET, signed_input)
//! ```
//!
//! `timestamp` and `mac` travel as separate wire fields so the exact payload
//! bytes are hashed without re-serializing JSON. The payload is the JSON `data`
//! for state frames and the fixed literal [`DUMP_REQUEST_PAYLOAD`] for
//! `fc-dumpstate` requests. The tag is lowercase hex (64 characters). Receivers
//! also require the timestamp to be within [`window_seconds_from_env`] seconds
//! of their own clock. **Signed frames never carry the shared secret.**
//!
//! Legacy unsigned frames (which do carry the plain secret) can be accepted
//! temporarily with `FORCECRAFT_REPL_ALLOW_LEGACY=1`. They cannot be
//! authenticated, so receivers admit them only on a fresh root and permit only
//! an identical body afterwards; a root that has already accepted a signed
//! snapshot never accepts an unsigned one.

use crate::protocol::Message;
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

/// Default accepted clock skew, in seconds, for signed replication frames.
pub const DEFAULT_WINDOW_SECONDS: u64 = 300;

/// Fixed payload signed by an `fc-dumpstate` request.
///
/// The request has no state body of its own, so it signs this literal string
/// instead. The MAC therefore never covers (and the frame never carries) the
/// shared secret.
pub const DUMP_REQUEST_PAYLOAD: &str = "fc-dumpstate";

/// Current Unix time in whole seconds.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Accepted timestamp window, in seconds. `FORCECRAFT_REPL_WINDOW_SECONDS`
/// overrides the 300-second default; unparsable values keep the default.
pub fn window_seconds_from_env() -> u64 {
    std::env::var("FORCECRAFT_REPL_WINDOW_SECONDS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_WINDOW_SECONDS)
}

/// Digest of the exact signed payload bytes.
///
/// A receiver stores this alongside the accepted timestamp so it can tell an
/// idempotent re-send of the same body from a different snapshot presented
/// with an equal timestamp. Hashing the bytes as signed avoids any dependence
/// on JSON field order or re-serialization.
pub fn payload_digest(payload: &str) -> String {
    let digest = Sha256::digest(payload.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Build the exact bytes covered by the MAC.
///
/// The timestamp is rendered as plain decimal ASCII followed by one colon
/// byte; the payload (JSON `data` or the fixed dump literal) follows. Because
/// the timestamp is decimal digits only, the first colon is an unambiguous
/// delimiter.
pub fn signed_input(timestamp: u64, payload: &str) -> Vec<u8> {
    let mut input = timestamp.to_string().into_bytes();
    input.push(b':');
    input.extend_from_slice(payload.as_bytes());
    input
}

/// Compute the lowercase-hex HMAC-SHA256 tag for one replication frame.
pub fn compute_mac(secret: &str, timestamp: u64, payload: &str) -> String {
    let tag = hmac_sha256(secret.as_bytes(), &signed_input(timestamp, payload));
    tag.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Timestamp and MAC to attach to a replication frame carrying `payload`.
///
/// Callers put the returned values in the frame's `ts` and `mac` fields next to
/// the payload they signed. This is the one place that decides what "now"
/// means; it is shared by the dump snapshot, the outgoing loadstate, and the
/// inbound verifier.
pub fn sign_frame(secret: &str, payload: &str) -> (u64, String) {
    let timestamp = now_unix();
    (timestamp, compute_mac(secret, timestamp, payload))
}

/// Longest accepted replica identifier. Replica identifiers are lowercase hex
/// when ForceCraft generates them, but an operator may pin a readable name.
pub const MAX_REPLICA_ID_BYTES: usize = 128;

/// Whether `replica` is a safe identifier for the forwarding counter store and
/// the signed input.
///
/// The MAC input joins the identifier, counter, timestamp and payload with
/// colons, so the identifier itself must not contain one: only ASCII letters,
/// digits, `.`, `-` and `_` are accepted.
pub fn valid_replica_id(replica: &str) -> bool {
    !replica.is_empty()
        && replica.len() <= MAX_REPLICA_ID_BYTES
        && replica
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

/// Generate a fresh replica identifier from the operating-system random
/// source. A failure is returned rather than replaced with a predictable value.
pub fn random_replica_id() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|_| "operating-system randomness is unavailable".to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Build the exact bytes covered by the MAC of a forwarded replica frame:
///
/// ```text
/// replica || ":" || counter || ":" || timestamp || ":" || payload
/// ```
///
/// The replica identifier is validated separately and cannot contain `:`;
/// the counter and timestamp are decimal digits, so each delimiter is
/// unambiguous. Binding the counter here is what makes a captured frame
/// unusable after the commit server has advanced past it.
pub fn forward_signed_input(
    replica: &str,
    counter: u64,
    timestamp: u64,
    payload: &str,
) -> Vec<u8> {
    let mut input = Vec::with_capacity(replica.len() + payload.len() + 48);
    input.extend_from_slice(replica.as_bytes());
    input.push(b':');
    input.extend_from_slice(counter.to_string().as_bytes());
    input.push(b':');
    input.extend_from_slice(timestamp.to_string().as_bytes());
    input.push(b':');
    input.extend_from_slice(payload.as_bytes());
    input
}

/// Lowercase-hex HMAC-SHA256 tag for one forwarded replica frame.
pub fn compute_forward_mac(
    secret: &str,
    replica: &str,
    counter: u64,
    timestamp: u64,
    payload: &str,
) -> String {
    let tag = hmac_sha256(
        secret.as_bytes(),
        &forward_signed_input(replica, counter, timestamp, payload),
    );
    tag.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Timestamp and MAC for a forwarded frame carrying `payload` as replica
/// `replica` at counter `counter`.
pub fn sign_forward_frame(
    secret: &str,
    replica: &str,
    counter: u64,
    payload: &str,
) -> (u64, String) {
    let timestamp = now_unix();
    (
        timestamp,
        compute_forward_mac(secret, replica, counter, timestamp, payload),
    )
}

/// Verify the signature and clock window of one forwarded replica frame.
///
/// The counter is part of the signed input, so changing either the counter or
/// the replica identifier invalidates the MAC. Counter monotonicity itself is a
/// receiver-side decision and lives with the persisted store, not here.
pub fn verify_forward_frame(
    secret: &str,
    replica: &str,
    counter: u64,
    timestamp: &str,
    mac: &str,
    payload: &str,
    window_seconds: u64,
) -> Result<(), String> {
    if secret.is_empty() {
        return Err("replication secret is not configured".to_string());
    }
    if !valid_replica_id(replica) {
        return Err("invalid forwarded replica identifier".to_string());
    }
    if counter == 0 {
        return Err("forwarded counter must be positive".to_string());
    }
    let timestamp_text = timestamp.trim();
    if timestamp_text.is_empty() {
        return Err("missing replication timestamp".to_string());
    }
    let timestamp_value: u64 = timestamp_text
        .parse()
        .map_err(|_| "invalid replication timestamp".to_string())?;
    let mac = mac.trim();
    if mac.is_empty() {
        return Err("missing replication MAC".to_string());
    }
    let received = decode_hex_32(mac).ok_or_else(|| "invalid replication MAC".to_string())?;
    let expected_hex = compute_forward_mac(secret, replica, counter, timestamp_value, payload);
    let expected = decode_hex_32(&expected_hex).expect("computed MAC is always 64 hex digits");
    if !constant_time_eq(&expected, &received) {
        return Err("replication MAC mismatch".to_string());
    }
    let now = now_unix();
    if now.abs_diff(timestamp_value) > window_seconds {
        return Err(format!(
            "replication timestamp is outside the {window_seconds}s window"
        ));
    }
    Ok(())
}

/// Joiner for the signed input of a journal request.
///
/// Journal requests carry no state body. They bind the source journal, the
/// follower identity, its durable cursor and the digest of the entry at that
/// cursor. A captured request therefore cannot be re-labelled with a later
/// cursor or a different source.
pub const JOURNAL_REQUEST_DOMAIN: &str = "fc-journal-request:";

/// Joiner for the signed input of one journal entry.
///
/// The entry body itself is bound by its SHA-256 digest; this domain binds that
/// digest to its chain position and timestamp. See [`journal_entry_mac`].
pub const JOURNAL_ENTRY_DOMAIN: &str = "fc-journal-entry:";

/// Exact bytes covered by a journal request MAC.
pub fn journal_request_signed_input(
    journal: &str,
    replica: &str,
    cursor: u64,
    head: &str,
    timestamp: u64,
) -> Vec<u8> {
    let mut input = JOURNAL_REQUEST_DOMAIN.as_bytes().to_vec();
    input.extend_from_slice(journal.as_bytes());
    input.push(b':');
    input.extend_from_slice(replica.as_bytes());
    input.push(b':');
    input.extend_from_slice(cursor.to_string().as_bytes());
    input.push(b':');
    input.extend_from_slice(head.as_bytes());
    input.push(b':');
    input.extend_from_slice(timestamp.to_string().as_bytes());
    input
}

/// MAC for a signed `fc-journal` request.
pub fn journal_request_mac(
    secret: &str,
    journal: &str,
    replica: &str,
    cursor: u64,
    head: &str,
    timestamp: u64,
) -> String {
    let tag = hmac_sha256(
        secret.as_bytes(),
        &journal_request_signed_input(journal, replica, cursor, head, timestamp),
    );
    tag.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Exact bytes covered by one journal entry MAC.
pub fn journal_entry_signed_input(
    journal: &str,
    replica: &str,
    sequence: u64,
    previous: &str,
    timestamp: u64,
    digest: &str,
) -> Vec<u8> {
    let mut input = JOURNAL_ENTRY_DOMAIN.as_bytes().to_vec();
    input.extend_from_slice(journal.as_bytes());
    input.push(b':');
    input.extend_from_slice(replica.as_bytes());
    input.push(b':');
    input.extend_from_slice(sequence.to_string().as_bytes());
    input.push(b':');
    input.extend_from_slice(previous.as_bytes());
    input.push(b':');
    input.extend_from_slice(timestamp.to_string().as_bytes());
    input.push(b':');
    input.extend_from_slice(digest.as_bytes());
    input
}

/// MAC for one journal entry. `digest` is the SHA-256 of the exact body bytes.
pub fn journal_entry_mac(
    secret: &str,
    journal: &str,
    replica: &str,
    sequence: u64,
    previous: &str,
    timestamp: u64,
    digest: &str,
) -> String {
    let tag = hmac_sha256(
        secret.as_bytes(),
        &journal_entry_signed_input(journal, replica, sequence, previous, timestamp, digest),
    );
    tag.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Verify a signed journal request, including its clock window.
///
/// The chain digest may be empty only at cursor zero. An empty source id is
/// allowed on a follower's first request, before it knows which journal it is
/// following; every later request must name the same source.
pub fn verify_journal_request(
    secret: &str,
    journal: &str,
    replica: &str,
    cursor: &str,
    head: &str,
    timestamp: &str,
    mac: &str,
    window_seconds: u64,
) -> Result<u64, String> {
    if secret.is_empty() {
        return Err("replication secret is not configured".to_string());
    }
    if !journal.is_empty() && !valid_replica_id(journal) {
        return Err("invalid journal source identifier".to_string());
    }
    if !valid_replica_id(replica) {
        return Err("invalid journal follower identifier".to_string());
    }
    if !head.is_empty() && decode_hex_32(head).is_none() {
        return Err("invalid journal chain digest".to_string());
    }
    let cursor_value: u64 = cursor
        .trim()
        .parse()
        .map_err(|_| "invalid journal cursor".to_string())?;
    if cursor_value == 0 && !head.is_empty() {
        return Err("a cursor-zero journal request must have no chain digest".to_string());
    }
    let timestamp_value: u64 = timestamp
        .trim()
        .parse()
        .map_err(|_| "invalid replication timestamp".to_string())?;
    let expected = journal_request_mac(
        secret,
        journal,
        replica,
        cursor_value,
        head,
        timestamp_value,
    );
    let expected = decode_hex_32(&expected).expect("computed MAC is always 64 hex digits");
    let received =
        decode_hex_32(mac.trim()).ok_or_else(|| "invalid replication MAC".to_string())?;
    if !constant_time_eq(&expected, &received) {
        return Err("replication MAC mismatch".to_string());
    }
    if now_unix().abs_diff(timestamp_value) > window_seconds {
        return Err(format!(
            "replication timestamp is outside the {window_seconds}s window"
        ));
    }
    Ok(cursor_value)
}

/// Verify one signed journal entry against the follower's expected chain.
///
/// Callers compare `sequence`, `previous` and `digest` with the durable cursor
/// before applying the body. This function only proves that those values were
/// signed by a peer holding the shared secret and that the frame is fresh.
#[allow(clippy::too_many_arguments)]
pub fn verify_journal_entry(
    secret: &str,
    journal: &str,
    replica: &str,
    sequence: u64,
    previous: &str,
    timestamp: &str,
    digest: &str,
    mac: &str,
    window_seconds: u64,
) -> Result<u64, String> {
    if secret.is_empty() {
        return Err("replication secret is not configured".to_string());
    }
    if !valid_replica_id(journal) || !valid_replica_id(replica) {
        return Err("invalid journal entry identifier".to_string());
    }
    if sequence == 0 {
        return Err("journal sequence must be positive".to_string());
    }
    let previous = previous.trim();
    if !previous.is_empty() && decode_hex_32(previous).is_none() {
        return Err("invalid journal chain digest".to_string());
    }
    if sequence == 1 && !previous.is_empty() {
        return Err("the first journal entry must have no chain digest".to_string());
    }
    if decode_hex_32(digest).is_none() {
        return Err("invalid journal payload digest".to_string());
    }
    let timestamp_value: u64 = timestamp
        .trim()
        .parse()
        .map_err(|_| "invalid replication timestamp".to_string())?;
    let expected = journal_entry_mac(
        secret,
        journal,
        replica,
        sequence,
        previous,
        timestamp_value,
        digest,
    );
    let expected = decode_hex_32(&expected).expect("computed MAC is always 64 hex digits");
    let received =
        decode_hex_32(mac.trim()).ok_or_else(|| "invalid replication MAC".to_string())?;
    if !constant_time_eq(&expected, &received) {
        return Err("replication MAC mismatch".to_string());
    }
    if now_unix().abs_diff(timestamp_value) > window_seconds {
        return Err(format!(
            "replication timestamp is outside the {window_seconds}s window"
        ));
    }
    Ok(timestamp_value)
}

/// Joiner for the signed input of one standby topology registration.
///
/// Registration is metadata only: a standby announces its identity, address,
/// epoch and applied journal cursor to the commit server. The signed input binds
/// every field and the timestamp:
///
/// ```text
/// "fc-register:" || name || "\n" || address || "\n" || role || "\n"
///                || epoch || "\n" || cursor || "\n" || timestamp
/// ```
///
/// Names are validated identifiers and the address rejects whitespace and
/// control bytes, so the newline separators cannot be shifted between fields.
pub const REGISTRATION_DOMAIN: &str = "fc-register:";

/// Fields accepted from a verified standby registration frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationClaims {
    pub name: String,
    pub address: String,
    pub role: String,
    pub epoch: u64,
    pub cursor: u64,
}

/// Exact bytes covered by a registration MAC.
pub fn registration_signed_input(
    name: &str,
    address: &str,
    role: &str,
    epoch: u64,
    cursor: u64,
    timestamp: u64,
) -> Vec<u8> {
    let mut input = REGISTRATION_DOMAIN.as_bytes().to_vec();
    input.extend_from_slice(name.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(address.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(role.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(epoch.to_string().as_bytes());
    input.push(b'\n');
    input.extend_from_slice(cursor.to_string().as_bytes());
    input.push(b'\n');
    input.extend_from_slice(timestamp.to_string().as_bytes());
    input
}

/// Lowercase-hex HMAC for one standby registration frame.
pub fn registration_mac(
    secret: &str,
    name: &str,
    address: &str,
    role: &str,
    epoch: u64,
    cursor: u64,
    timestamp: u64,
) -> String {
    let tag = hmac_sha256(
        secret.as_bytes(),
        &registration_signed_input(name, address, role, epoch, cursor, timestamp),
    );
    tag.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Verify the signature, shape and clock window of one standby registration.
///
/// Only the standby role is accepted here; the commit server owns its own
/// identity record and does not register through this endpoint. A missing
/// secret, malformed field or out-of-window frame fails closed.
#[allow(clippy::too_many_arguments)]
pub fn verify_registration(
    secret: &str,
    name: &str,
    address: &str,
    role: &str,
    epoch: &str,
    cursor: &str,
    timestamp: &str,
    mac: &str,
    window_seconds: u64,
) -> Result<RegistrationClaims, String> {
    if secret.is_empty() {
        return Err("replication secret is not configured".to_string());
    }
    if !valid_replica_id(name) {
        return Err("invalid registered server name".to_string());
    }
    if role != "standby" {
        return Err("registration role must be 'standby'".to_string());
    }
    if address.is_empty()
        || address.len() > 256
        || address != address.trim()
        || address.bytes().any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
    {
        return Err("invalid registered server address".to_string());
    }
    let epoch_value: u64 = epoch
        .trim()
        .parse()
        .map_err(|_| "invalid registered epoch".to_string())?;
    let cursor_value: u64 = cursor
        .trim()
        .parse()
        .map_err(|_| "invalid registered journal cursor".to_string())?;
    let timestamp_value: u64 = timestamp
        .trim()
        .parse()
        .map_err(|_| "invalid replication timestamp".to_string())?;
    let expected = registration_mac(
        secret,
        name,
        address,
        role,
        epoch_value,
        cursor_value,
        timestamp_value,
    );
    let expected = decode_hex_32(&expected).expect("computed MAC is always 64 hex digits");
    let received =
        decode_hex_32(mac.trim()).ok_or_else(|| "invalid replication MAC".to_string())?;
    if !constant_time_eq(&expected, &received) {
        return Err("replication MAC mismatch".to_string());
    }
    if now_unix().abs_diff(timestamp_value) > window_seconds {
        return Err(format!(
            "replication timestamp is outside the {window_seconds}s window"
        ));
    }
    Ok(RegistrationClaims {
        name: name.to_string(),
        address: address.to_string(),
        role: role.to_string(),
        epoch: epoch_value,
        cursor: cursor_value,
    })
}

/// Fixed payload signed by an `fc-fencestate` request.
///
/// Failover catch-up asks the old master for a signed statement that it is
/// fenced at a given epoch before pulling the final snapshot. The request is a
/// read-only metadata query and signs this literal string.
pub const FENCE_STATE_REQUEST_PAYLOAD: &str = "fc-fencestate";

/// Joiner for the signed statement of a server's current fence state.
///
/// The response binds the server name, role, address, epoch, fence flag and
/// timestamp:
///
/// ```text
/// "fc-fencestate:" || name || "\n" || role || "\n" || address || "\n"
///                  || epoch || "\n" || fenced || "\n" || timestamp
/// ```
///
/// `fenced` is `1` or `0`. Identifiers and the address reject whitespace and
/// control bytes, so the newline separators cannot be shifted.
pub const FENCE_STATE_DOMAIN: &str = "fc-fencestate:";

/// Fields from a verified server fence-state statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FenceStateClaims {
    pub name: String,
    pub role: String,
    pub address: String,
    pub epoch: u64,
    pub fenced: bool,
}

fn valid_server_field(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| !byte.is_ascii_control() && !byte.is_ascii_whitespace())
}

fn valid_server_address(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value == value.trim()
        && !value
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
}

/// Exact bytes covered by one fence-state statement MAC.
pub fn fence_state_signed_input(
    name: &str,
    role: &str,
    address: &str,
    epoch: u64,
    fenced: bool,
    timestamp: u64,
) -> Vec<u8> {
    let mut input = FENCE_STATE_DOMAIN.as_bytes().to_vec();
    input.extend_from_slice(name.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(role.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(address.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(epoch.to_string().as_bytes());
    input.push(b'\n');
    input.push(if fenced { b'1' } else { b'0' });
    input.push(b'\n');
    input.extend_from_slice(timestamp.to_string().as_bytes());
    input
}

/// Lowercase-hex HMAC for one fence-state statement.
pub fn fence_state_mac(
    secret: &str,
    name: &str,
    role: &str,
    address: &str,
    epoch: u64,
    fenced: bool,
    timestamp: u64,
) -> String {
    let tag = hmac_sha256(
        secret.as_bytes(),
        &fence_state_signed_input(name, role, address, epoch, fenced, timestamp),
    );
    tag.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Verify a signed fence-state statement, including shape and clock window.
#[allow(clippy::too_many_arguments)]
pub fn verify_fence_state(
    secret: &str,
    name: &str,
    role: &str,
    address: &str,
    epoch: &str,
    fenced: &str,
    timestamp: &str,
    mac: &str,
    window_seconds: u64,
) -> Result<FenceStateClaims, String> {
    if secret.is_empty() {
        return Err("replication secret is not configured".to_string());
    }
    if !valid_replica_id(name) {
        return Err("invalid fence-state server name".to_string());
    }
    if !valid_server_field(role) {
        return Err("invalid fence-state server role".to_string());
    }
    if !valid_server_address(address) {
        return Err("invalid fence-state server address".to_string());
    }
    let epoch_value: u64 = epoch
        .trim()
        .parse()
        .map_err(|_| "invalid fence-state epoch".to_string())?;
    let fenced_value = match fenced.trim() {
        "1" => true,
        "0" => false,
        _ => return Err("invalid fence-state flag".to_string()),
    };
    let timestamp_value: u64 = timestamp
        .trim()
        .parse()
        .map_err(|_| "invalid replication timestamp".to_string())?;
    let expected = fence_state_mac(
        secret,
        name,
        role,
        address,
        epoch_value,
        fenced_value,
        timestamp_value,
    );
    let expected = decode_hex_32(&expected).expect("computed MAC is always 64 hex digits");
    let received =
        decode_hex_32(mac.trim()).ok_or_else(|| "invalid replication MAC".to_string())?;
    if !constant_time_eq(&expected, &received) {
        return Err("replication MAC mismatch".to_string());
    }
    if now_unix().abs_diff(timestamp_value) > window_seconds {
        return Err(format!(
            "replication timestamp is outside the {window_seconds}s window"
        ));
    }
    Ok(FenceStateClaims {
        name: name.to_string(),
        role: role.to_string(),
        address: address.to_string(),
        epoch: epoch_value,
        fenced: fenced_value,
    })
}

/// Build a signed `fc-fencestate` request. No secret travels on the wire.
pub fn fence_state_request(secret: &str) -> Message {
    let mut request = Message::new();
    request.put("func", "fc-fencestate");
    if !secret.is_empty() {
        let (ts, mac) = sign_frame(secret, FENCE_STATE_REQUEST_PAYLOAD);
        request.put("ts", ts.to_string()).put("mac", mac);
    }
    request
}

/// Joiner for the signed failover notice sent to the fenced old master.
///
/// ```text
/// "fc-failover-notice:" || new_name || "\n" || new_address || "\n"
///                       || new_epoch || "\n" || timestamp
/// ```
pub const FAILOVER_NOTICE_DOMAIN: &str = "fc-failover-notice:";

/// Fields from a verified failover notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailoverNoticeClaims {
    pub new_name: String,
    pub new_address: String,
    pub new_epoch: u64,
}

/// Exact bytes covered by one failover notice MAC.
pub fn failover_notice_signed_input(
    new_name: &str,
    new_address: &str,
    new_epoch: u64,
    timestamp: u64,
) -> Vec<u8> {
    let mut input = FAILOVER_NOTICE_DOMAIN.as_bytes().to_vec();
    input.extend_from_slice(new_name.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(new_address.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(new_epoch.to_string().as_bytes());
    input.push(b'\n');
    input.extend_from_slice(timestamp.to_string().as_bytes());
    input
}

/// Lowercase-hex HMAC for one failover notice.
pub fn failover_notice_mac(
    secret: &str,
    new_name: &str,
    new_address: &str,
    new_epoch: u64,
    timestamp: u64,
) -> String {
    let tag = hmac_sha256(
        secret.as_bytes(),
        &failover_notice_signed_input(new_name, new_address, new_epoch, timestamp),
    );
    tag.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Verify a signed failover notice, including shape and clock window.
pub fn verify_failover_notice(
    secret: &str,
    new_name: &str,
    new_address: &str,
    new_epoch: &str,
    timestamp: &str,
    mac: &str,
    window_seconds: u64,
) -> Result<FailoverNoticeClaims, String> {
    if secret.is_empty() {
        return Err("replication secret is not configured".to_string());
    }
    if !valid_replica_id(new_name) {
        return Err("invalid failover notice server name".to_string());
    }
    if !valid_server_address(new_address) {
        return Err("invalid failover notice server address".to_string());
    }
    let epoch_value: u64 = new_epoch
        .trim()
        .parse()
        .map_err(|_| "invalid failover notice epoch".to_string())?;
    if epoch_value == 0 {
        return Err("failover notice epoch must be positive".to_string());
    }
    let timestamp_value: u64 = timestamp
        .trim()
        .parse()
        .map_err(|_| "invalid replication timestamp".to_string())?;
    let expected = failover_notice_mac(
        secret,
        new_name,
        new_address,
        epoch_value,
        timestamp_value,
    );
    let expected = decode_hex_32(&expected).expect("computed MAC is always 64 hex digits");
    let received =
        decode_hex_32(mac.trim()).ok_or_else(|| "invalid replication MAC".to_string())?;
    if !constant_time_eq(&expected, &received) {
        return Err("replication MAC mismatch".to_string());
    }
    if now_unix().abs_diff(timestamp_value) > window_seconds {
        return Err(format!(
            "replication timestamp is outside the {window_seconds}s window"
        ));
    }
    Ok(FailoverNoticeClaims {
        new_name: new_name.to_string(),
        new_address: new_address.to_string(),
        new_epoch: epoch_value,
    })
}

/// Fixed payload signed by an `fc-resyncstate` request.
///
/// Reverse resync asks the promoted commit server for one signed statement of
/// its identity, epoch, journal position and exact state snapshot. The request
/// is read-only and signs this literal string.
pub const RESYNC_STATE_REQUEST_PAYLOAD: &str = "fc-resyncstate";

/// Joiner for the signed resync statement of a promoted commit server.
///
/// ```text
/// "fc-resyncstate:" || name || "\n" || role || "\n" || address || "\n"
///                   || epoch || "\n" || journal || "\n" || cursor || "\n"
///                   || head || "\n" || state_ts || "\n" || state_digest
///                   || "\n" || timestamp
/// ```
///
/// `head` is the digest of the journal entry at `cursor` (empty at cursor
/// zero), `state_ts` is the target's last replicated stamp when it has one and
/// `state_digest` is the SHA-256 of the exact state snapshot body.
pub const RESYNC_STATE_DOMAIN: &str = "fc-resyncstate:";

/// Fields from a verified resync state statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResyncStateClaims {
    pub name: String,
    pub role: String,
    pub address: String,
    pub epoch: u64,
    pub journal: String,
    pub cursor: u64,
    pub head: String,
    pub state_ts: u64,
    pub state_digest: String,
}

fn valid_digest_field(value: &str, allow_empty: bool) -> bool {
    if value.is_empty() {
        return allow_empty;
    }
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Exact bytes covered by one resync state statement MAC.
#[allow(clippy::too_many_arguments)]
pub fn resync_state_signed_input(
    name: &str,
    role: &str,
    address: &str,
    epoch: u64,
    journal: &str,
    cursor: u64,
    head: &str,
    state_ts: u64,
    state_digest: &str,
    timestamp: u64,
) -> Vec<u8> {
    let mut input = RESYNC_STATE_DOMAIN.as_bytes().to_vec();
    input.extend_from_slice(name.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(role.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(address.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(epoch.to_string().as_bytes());
    input.push(b'\n');
    input.extend_from_slice(journal.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(cursor.to_string().as_bytes());
    input.push(b'\n');
    input.extend_from_slice(head.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(state_ts.to_string().as_bytes());
    input.push(b'\n');
    input.extend_from_slice(state_digest.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(timestamp.to_string().as_bytes());
    input
}

/// Lowercase-hex HMAC for one resync state statement.
#[allow(clippy::too_many_arguments)]
pub fn resync_state_mac(
    secret: &str,
    name: &str,
    role: &str,
    address: &str,
    epoch: u64,
    journal: &str,
    cursor: u64,
    head: &str,
    state_ts: u64,
    state_digest: &str,
    timestamp: u64,
) -> String {
    let tag = hmac_sha256(
        secret.as_bytes(),
        &resync_state_signed_input(
            name,
            role,
            address,
            epoch,
            journal,
            cursor,
            head,
            state_ts,
            state_digest,
            timestamp,
        ),
    );
    tag.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Verify a signed resync state statement, including shape and clock window.
#[allow(clippy::too_many_arguments)]
pub fn verify_resync_state(
    secret: &str,
    name: &str,
    role: &str,
    address: &str,
    epoch: &str,
    journal: &str,
    cursor: &str,
    head: &str,
    state_ts: &str,
    state_digest: &str,
    timestamp: &str,
    mac: &str,
    window_seconds: u64,
) -> Result<ResyncStateClaims, String> {
    if secret.is_empty() {
        return Err("replication secret is not configured".to_string());
    }
    if !valid_replica_id(name) {
        return Err("invalid resync-state server name".to_string());
    }
    if !valid_server_field(role) {
        return Err("invalid resync-state server role".to_string());
    }
    if !valid_server_address(address) {
        return Err("invalid resync-state server address".to_string());
    }
    if !journal.is_empty() && !valid_replica_id(journal) {
        return Err("invalid resync-state journal identifier".to_string());
    }
    if !valid_digest_field(head, true) {
        return Err("invalid resync-state journal head digest".to_string());
    }
    if !valid_digest_field(state_digest, false) {
        return Err("invalid resync-state snapshot digest".to_string());
    }
    let epoch_value: u64 = epoch
        .trim()
        .parse()
        .map_err(|_| "invalid resync-state epoch".to_string())?;
    let cursor_value: u64 = cursor
        .trim()
        .parse()
        .map_err(|_| "invalid resync-state journal cursor".to_string())?;
    if cursor_value == 0 && !head.is_empty() {
        return Err("a cursor-zero resync state must have no journal head digest".to_string());
    }
    if cursor_value > 0 && head.is_empty() {
        return Err("a nonzero resync-state cursor needs its journal head digest".to_string());
    }
    let state_ts_value: u64 = state_ts
        .trim()
        .parse()
        .map_err(|_| "invalid resync-state snapshot timestamp".to_string())?;
    let timestamp_value: u64 = timestamp
        .trim()
        .parse()
        .map_err(|_| "invalid replication timestamp".to_string())?;
    let expected = resync_state_mac(
        secret,
        name,
        role,
        address,
        epoch_value,
        journal,
        cursor_value,
        head,
        state_ts_value,
        state_digest,
        timestamp_value,
    );
    let expected = decode_hex_32(&expected).expect("computed MAC is always 64 hex digits");
    let received =
        decode_hex_32(mac.trim()).ok_or_else(|| "invalid replication MAC".to_string())?;
    if !constant_time_eq(&expected, &received) {
        return Err("replication MAC mismatch".to_string());
    }
    if now_unix().abs_diff(timestamp_value) > window_seconds {
        return Err(format!(
            "replication timestamp is outside the {window_seconds}s window"
        ));
    }
    Ok(ResyncStateClaims {
        name: name.to_string(),
        role: role.to_string(),
        address: address.to_string(),
        epoch: epoch_value,
        journal: journal.to_string(),
        cursor: cursor_value,
        head: head.to_string(),
        state_ts: state_ts_value,
        state_digest: state_digest.to_string(),
    })
}

/// Build a signed `fc-resyncstate` request. No secret travels on the wire.
pub fn resync_state_request(secret: &str) -> Message {
    let mut request = Message::new();
    request.put("func", "fc-resyncstate");
    if !secret.is_empty() {
        let (ts, mac) = sign_frame(secret, RESYNC_STATE_REQUEST_PAYLOAD);
        request.put("ts", ts.to_string()).put("mac", mac);
    }
    request
}

/// Build an `fc-dumpstate` request.
///
/// Signed mode sends only `func`, `ts`, and `mac`; the MAC covers
/// [`DUMP_REQUEST_PAYLOAD`]. `secret` is added **only** when `allow_legacy` is
/// set so an old peer that still checks the plain secret can serve the request.
pub fn dump_request(secret: &str, allow_legacy: bool) -> Message {
    let mut request = Message::new();
    request.put("func", "fc-dumpstate");
    if !secret.is_empty() {
        let (ts, mac) = sign_frame(secret, DUMP_REQUEST_PAYLOAD);
        request.put("ts", ts.to_string()).put("mac", mac);
    }
    if allow_legacy {
        request.put("secret", secret);
    }
    request
}

/// Build an `fc-loadstate` request carrying `payload` (the snapshot JSON).
///
/// Signed mode sends only `data`, `func`, `ts`, and `mac`, with the MAC over the
/// exact payload bytes. `secret` is added only for the mixed-version legacy
/// opt-in.
pub fn loadstate_request(secret: &str, payload: &str, allow_legacy: bool) -> Message {
    let mut request = Message::new();
    request.put("data", payload).put("func", "fc-loadstate");
    if !secret.is_empty() {
        let (ts, mac) = sign_frame(secret, payload);
        request.put("ts", ts.to_string()).put("mac", mac);
    }
    if allow_legacy {
        request.put("secret", secret);
    }
    request
}

/// How an inbound replication frame was authenticated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameAuth {
    /// `ts`/`mac` were present and verified.
    Signed,
    /// No signature fields were present and the legacy opt-in allowed them.
    LegacyUnsigned,
}

/// Apply the shared signing policy to an inbound replication frame.
///
/// A frame with `ts` and/or `mac` is always verified (a partial signature is an
/// error, never a downgrade). A frame with neither is accepted only when
/// `allow_legacy` is set. An unconfigured secret fails closed.
pub fn verify_frame(
    secret: &str,
    timestamp: &str,
    mac: &str,
    payload: &str,
    window_seconds: u64,
    allow_legacy: bool,
) -> Result<FrameAuth, String> {
    if secret.is_empty() {
        return Err("replication secret is not configured".to_string());
    }
    if !timestamp.trim().is_empty() || !mac.trim().is_empty() {
        verify_mac(secret, timestamp, payload, mac, window_seconds)?;
        Ok(FrameAuth::Signed)
    } else if allow_legacy {
        Ok(FrameAuth::LegacyUnsigned)
    } else {
        Err("missing replication signature (ts/mac)".to_string())
    }
}

/// Verify a signed replication frame.
///
/// Rejects an empty secret, a missing or malformed timestamp, a missing or
/// malformed 64-digit MAC, a MAC mismatch (compared in constant time), and a
/// timestamp outside `window_seconds` on either side of local time. Errors are
/// deliberately coarse and never contain the secret.
pub fn verify_mac(
    secret: &str,
    timestamp: &str,
    payload: &str,
    mac: &str,
    window_seconds: u64,
) -> Result<(), String> {
    if secret.is_empty() {
        return Err("replication secret is not configured".to_string());
    }
    let timestamp = timestamp.trim();
    if timestamp.is_empty() {
        return Err("missing replication timestamp".to_string());
    }
    let timestamp: u64 = timestamp
        .parse()
        .map_err(|_| "invalid replication timestamp".to_string())?;
    let mac = mac.trim();
    if mac.is_empty() {
        return Err("missing replication MAC".to_string());
    }
    let received = decode_hex_32(mac).ok_or_else(|| "invalid replication MAC".to_string())?;
    let expected_hex = compute_mac(secret, timestamp, payload);
    let expected = decode_hex_32(&expected_hex).expect("computed MAC is always 64 hex digits");
    if !constant_time_eq(&expected, &received) {
        return Err("replication MAC mismatch".to_string());
    }
    let now = now_unix();
    if now.abs_diff(timestamp) > window_seconds {
        return Err(format!(
            "replication timestamp is outside the {window_seconds}s window"
        ));
    }
    Ok(())
}

/// HMAC-SHA256 (RFC 2104) over SHA-256 (FIPS 180-4). Implemented locally so
/// the replication path does not need another crate.
fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        key_block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut inner_pad = [0x36u8; BLOCK];
    let mut outer_pad = [0x5cu8; BLOCK];
    for index in 0..BLOCK {
        inner_pad[index] ^= key_block[index];
        outer_pad[index] ^= key_block[index];
    }

    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(message);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner_digest);
    let digest = outer.finalize();
    let mut tag = [0u8; 32];
    tag.copy_from_slice(&digest);
    tag
}

fn decode_hex_32(text: &str) -> Option<[u8; 32]> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (index, pair) in bytes.chunks_exact(2).enumerate() {
        out[index] = (hex_nibble(pair[0])? << 4) | hex_nibble(pair[1])?;
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Compare fixed-size tags without an early-exit timing side channel.
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_matches_rfc_4231_case_2() {
        // RFC 4231, test case 2.
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        let hex: String = mac.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            hex,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn signed_input_is_decimal_timestamp_colon_payload() {
        assert_eq!(signed_input(1700000000, "{\"a\":1}"), b"1700000000:{\"a\":1}");
    }

    #[test]
    fn payload_digest_binds_the_exact_signed_bytes() {
        let first = payload_digest("{\"next_change\":7}");
        assert_eq!(first.len(), 64);
        assert_eq!(first, payload_digest("{\"next_change\":7}"));
        assert_ne!(first, payload_digest("{\"next_change\":8}"));
        assert_ne!(first, payload_digest("{\"next_change\":7} "));
    }

    #[test]
    fn compute_uses_the_documented_hmac_input() {
        let timestamp = 1_700_000_000u64;
        let payload = "{\"next_change\":7}";
        let expected: String = hmac_sha256(
            b"unit-test-secret",
            format!("{timestamp}:{payload}").as_bytes(),
        )
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
        assert_eq!(
            compute_mac("unit-test-secret", timestamp, payload),
            expected
        );
    }

    #[test]
    fn accepts_a_fresh_signed_frame() {
        let now = now_unix();
        let payload = "{\"hello\":\"world\"}";
        let mac = compute_mac("s3cret", now, payload);
        assert_eq!(
            verify_mac("s3cret", &now.to_string(), payload, &mac, 300),
            Ok(())
        );
    }

    #[test]
    fn rejects_tampered_payload() {
        let now = now_unix();
        let mac = compute_mac("s3cret", now, "{\"change\":1}");
        assert!(verify_mac("s3cret", &now.to_string(), "{\"change\":2}", &mac, 300).is_err());
    }

    #[test]
    fn rejects_tampered_timestamp_and_wrong_secret() {
        let now = now_unix();
        let mac = compute_mac("s3cret", now, "payload");
        assert!(verify_mac("s3cret", &(now + 1).to_string(), "payload", &mac, 300).is_err());
        assert!(verify_mac("other", &now.to_string(), "payload", &mac, 300).is_err());
    }

    #[test]
    fn rejects_stale_and_future_timestamps() {
        let now = now_unix();
        let payload = "payload";
        let stale = now.saturating_sub(301);
        let mac = compute_mac("s3cret", stale, payload);
        let error = verify_mac("s3cret", &stale.to_string(), payload, &mac, 300)
            .expect_err("stale frame must be rejected");
        assert!(error.contains("window"), "{error}");

        let future = now + 301;
        let mac = compute_mac("s3cret", future, payload);
        assert!(verify_mac("s3cret", &future.to_string(), payload, &mac, 300).is_err());

        // The same stale frame is acceptable only with a wide enough window.
        let mac = compute_mac("s3cret", stale, payload);
        assert_eq!(
            verify_mac("s3cret", &stale.to_string(), payload, &mac, 86_400),
            Ok(())
        );
    }

    #[test]
    fn rejects_missing_or_malformed_fields() {
        let now = now_unix();
        let payload = "payload";
        let mac = compute_mac("s3cret", now, payload);
        assert!(verify_mac("s3cret", "", payload, &mac, 300).is_err());
        assert!(verify_mac("s3cret", "not-a-number", payload, &mac, 300).is_err());
        assert!(verify_mac("s3cret", &now.to_string(), payload, "", 300).is_err());
        assert!(verify_mac("s3cret", &now.to_string(), payload, "abcd", 300).is_err());
        assert!(verify_mac("", &now.to_string(), payload, &mac, 300).is_err());
    }

    #[test]
    fn frame_policy_accepts_signed_and_gates_legacy() {
        let payload = "{\"change\":1}";
        let (ts, mac) = sign_frame("s3cret", payload);
        assert_eq!(
            verify_frame("s3cret", &ts.to_string(), &mac, payload, 300, false),
            Ok(FrameAuth::Signed)
        );

        // Unsigned frames are rejected by default and accepted only by opt-in.
        assert!(verify_frame("s3cret", "", "", payload, 300, false).is_err());
        assert_eq!(
            verify_frame("s3cret", "", "", payload, 300, true),
            Ok(FrameAuth::LegacyUnsigned)
        );

        // A partial signature is never downgraded to legacy.
        assert!(verify_frame("s3cret", &ts.to_string(), "", payload, 300, true).is_err());
        assert!(verify_frame("s3cret", "", &mac, payload, 300, true).is_err());
    }

    #[test]
    fn accepts_uppercase_hex_mac() {
        let now = now_unix();
        let payload = "payload";
        let mac = compute_mac("s3cret", now, payload).to_ascii_uppercase();
        assert_eq!(
            verify_mac("s3cret", &now.to_string(), payload, &mac, 300),
            Ok(())
        );
    }

    #[test]
    fn dump_request_signs_fixed_payload_without_secret() {
        let request = dump_request("s3cret", false);
        assert_eq!(request.get_str("func"), Some("fc-dumpstate"));
        assert!(request.get(b"secret").is_none(), "signed dump must not carry the secret");
        let ts = request.get_str("ts").expect("dump request timestamp");
        let mac = request.get_str("mac").expect("dump request mac");
        assert_eq!(
            verify_frame("s3cret", ts, mac, DUMP_REQUEST_PAYLOAD, 300, false),
            Ok(FrameAuth::Signed)
        );
        // The signature is bound to the fixed dump payload, not to a message
        // field an attacker could vary.
        assert!(verify_frame("s3cret", ts, mac, "fc-dumpstate ", 300, false).is_err());
    }

    #[test]
    fn signed_loadstate_request_omits_secret() {
        let payload = "{\"next_change\":7}";
        let request = loadstate_request("s3cret", payload, false);
        assert!(request.get(b"secret").is_none());
        let ts = request.get_str("ts").expect("loadstate timestamp");
        let mac = request.get_str("mac").expect("loadstate mac");
        assert_eq!(
            verify_frame("s3cret", ts, mac, payload, 300, false),
            Ok(FrameAuth::Signed)
        );
    }

    #[test]
    fn legacy_requests_include_secret_alongside_signature() {
        let dump = dump_request("s3cret", true);
        assert_eq!(dump.get_str("secret"), Some("s3cret"));
        assert!(dump.get_str("mac").is_some());

        let load = loadstate_request("s3cret", "payload", true);
        assert_eq!(load.get_str("secret"), Some("s3cret"));
        assert!(load.get_str("mac").is_some());
    }

    #[test]
    fn forward_signed_input_binds_replica_counter_timestamp_and_payload() {
        assert_eq!(
            forward_signed_input("replica-a", 7, 1_700_000_000, "{\"a\":1}"),
            b"replica-a:7:1700000000:{\"a\":1}"
        );
        // The signature covers the identifier and counter, not only the body.
        let base = compute_forward_mac("s3cret", "replica-a", 7, 1_700_000_000, "body");
        assert_ne!(
            base,
            compute_forward_mac("s3cret", "replica-b", 7, 1_700_000_000, "body")
        );
        assert_ne!(
            base,
            compute_forward_mac("s3cret", "replica-a", 8, 1_700_000_000, "body")
        );
        assert_ne!(
            base,
            compute_forward_mac("s3cret", "replica-a", 7, 1_700_000_001, "body")
        );
        assert_ne!(
            base,
            compute_forward_mac("s3cret", "replica-a", 7, 1_700_000_000, "other")
        );
    }

    #[test]
    fn forward_frame_roundtrip_and_counter_substitution() {
        let now = now_unix();
        let payload = "{\"change\":1}";
        let mac = compute_forward_mac("s3cret", "replica-a", 11, now, payload);
        assert_eq!(
            verify_forward_frame(
                "s3cret",
                "replica-a",
                11,
                &now.to_string(),
                &mac,
                payload,
                300
            ),
            Ok(())
        );
        // A stale counter cannot be re-labelled as a fresh one.
        assert!(verify_forward_frame(
            "s3cret",
            "replica-a",
            12,
            &now.to_string(),
            &mac,
            payload,
            300
        )
        .is_err());
        assert!(verify_forward_frame(
            "s3cret",
            "replica-b",
            11,
            &now.to_string(),
            &mac,
            payload,
            300
        )
        .is_err());
    }

    #[test]
    fn forward_frame_rejects_bad_fields_and_window() {
        let now = now_unix();
        let payload = "body";
        let mac = compute_forward_mac("s3cret", "replica-a", 1, now, payload);
        assert!(verify_forward_frame(
            "s3cret",
            "",
            1,
            &now.to_string(),
            &mac,
            payload,
            300
        )
        .is_err());
        assert!(verify_forward_frame(
            "s3cret",
            "replica:a",
            1,
            &now.to_string(),
            &mac,
            payload,
            300
        )
        .is_err());
        assert!(verify_forward_frame(
            "s3cret",
            "replica-a",
            0,
            &now.to_string(),
            &mac,
            payload,
            300
        )
        .is_err());
        let stale = now.saturating_sub(301);
        let stale_mac = compute_forward_mac("s3cret", "replica-a", 1, stale, payload);
        let error = verify_forward_frame(
            "s3cret",
            "replica-a",
            1,
            &stale.to_string(),
            &stale_mac,
            payload,
            300,
        )
        .expect_err("out-of-window frame must be rejected");
        assert!(error.contains("window"), "{error}");
        assert!(verify_forward_frame(
            "",
            "replica-a",
            1,
            &now.to_string(),
            &mac,
            payload,
            300
        )
        .is_err());
    }

    #[test]
    fn generated_replica_ids_are_valid_and_distinct() {
        let first = random_replica_id().expect("generate replica id");
        let second = random_replica_id().expect("generate replica id");
        assert!(valid_replica_id(&first));
        assert!(valid_replica_id(&second));
        assert_ne!(first, second);
        assert!(!valid_replica_id(""));
        assert!(!valid_replica_id("with space"));
        assert!(!valid_replica_id("with:colon"));
        assert!(!valid_replica_id(&"a".repeat(MAX_REPLICA_ID_BYTES + 1)));
    }

    #[test]
    fn signs_and_verifies_an_in_tree_frame() {
        // Mirrors what push_remote_state sends and pull_remote_state accepts.
        let payload = "{\"next_change\":7}";
        let (ts, mac) = sign_frame("unit-test-secret", payload);
        assert_eq!(
            verify_frame(
                "unit-test-secret",
                &ts.to_string(),
                &mac,
                payload,
                300,
                false
            ),
            Ok(FrameAuth::Signed)
        );
    }

    #[test]
    fn replication_journal_request_signature_binds_every_field() {
        let now = now_unix();
        let head = payload_digest("entry-one");
        let mac = journal_request_mac("s3cret", "source-journal", "follower", 3, &head, now);
        assert_eq!(
            verify_journal_request(
                "s3cret",
                "source-journal",
                "follower",
                "3",
                &head,
                &now.to_string(),
                &mac,
                300
            ),
            Ok(3)
        );
        assert!(verify_journal_request(
            "s3cret",
            "other-journal",
            "follower",
            "3",
            &head,
            &now.to_string(),
            &mac,
            300
        )
        .is_err());
        assert!(verify_journal_request(
            "s3cret",
            "source-journal",
            "follower",
            "4",
            &head,
            &now.to_string(),
            &mac,
            300
        )
        .is_err());
        assert!(verify_journal_request(
            "s3cret",
            "source-journal",
            "follower",
            "3",
            &payload_digest("other"),
            &now.to_string(),
            &mac,
            300
        )
        .is_err());
    }

    #[test]
    fn replication_journal_entry_signature_binds_chain_and_payload_digest() {
        let now = now_unix();
        let head = payload_digest("entry-one");
        let body = "{\"change\":2}";
        let digest = payload_digest(body);
        let mac = journal_entry_mac("s3cret", "source-journal", "follower", 2, &head, now, &digest);
        assert_eq!(
            verify_journal_entry(
                "s3cret",
                "source-journal",
                "follower",
                2,
                &head,
                &now.to_string(),
                &digest,
                &mac,
                300
            ),
            Ok(now)
        );
        assert_ne!(digest, payload_digest("{\"change\":3}"));
        assert!(verify_journal_entry(
            "s3cret",
            "source-journal",
            "follower",
            2,
            &head,
            &now.to_string(),
            &payload_digest("{\"change\":3}"),
            &mac,
            300
        )
        .is_err());
        assert!(verify_journal_entry(
            "s3cret",
            "source-journal",
            "follower",
            3,
            &head,
            &now.to_string(),
            &digest,
            &mac,
            300
        )
        .is_err());
        assert!(verify_journal_entry(
            "s3cret",
            "source-journal",
            "follower",
            2,
            &payload_digest("other"),
            &now.to_string(),
            &digest,
            &mac,
            300
        )
        .is_err());
    }

    #[test]
    fn replication_journal_frames_reject_unsigned_or_stale_inputs() {
        let now = now_unix();
        let stale = now.saturating_sub(301);
        let mac = journal_request_mac("s3cret", "source-journal", "follower", 0, "", stale);
        let error = verify_journal_request(
            "s3cret",
            "source-journal",
            "follower",
            "0",
            "",
            &stale.to_string(),
            &mac,
            300,
        )
        .expect_err("stale journal request must be refused");
        assert!(error.contains("window"), "{error}");
        assert!(verify_journal_request(
            "",
            "source-journal",
            "follower",
            "0",
            "",
            &now.to_string(),
            &mac,
            300
        )
        .is_err());
        assert!(verify_journal_request(
            "s3cret",
            "source-journal",
            "follower:bad",
            "0",
            "",
            &now.to_string(),
            &mac,
            300
        )
        .is_err());
        // A partial signature is never treated as an unsigned journal frame.
        assert!(verify_journal_request(
            "s3cret",
            "source-journal",
            "follower",
            "0",
            "",
            &now.to_string(),
            "",
            300
        )
        .is_err());
    }

    #[test]
    fn fence_state_signature_binds_identity_epoch_flag_and_window() {
        let now = now_unix();
        let mac = fence_state_mac(
            "s3cret",
            "master-node",
            "fenced",
            "127.0.0.1:1666",
            4,
            true,
            now,
        );
        assert_eq!(
            verify_fence_state(
                "s3cret",
                "master-node",
                "fenced",
                "127.0.0.1:1666",
                "4",
                "1",
                &now.to_string(),
                &mac,
                300,
            ),
            Ok(FenceStateClaims {
                name: "master-node".to_string(),
                role: "fenced".to_string(),
                address: "127.0.0.1:1666".to_string(),
                epoch: 4,
                fenced: true,
            })
        );
        for (name, role, address, epoch, fenced) in [
            ("other-node", "fenced", "127.0.0.1:1666", "4", "1"),
            ("master-node", "commit", "127.0.0.1:1666", "4", "1"),
            ("master-node", "fenced", "127.0.0.1:1667", "4", "1"),
            ("master-node", "fenced", "127.0.0.1:1666", "5", "1"),
            ("master-node", "fenced", "127.0.0.1:1666", "4", "0"),
        ] {
            assert!(
                verify_fence_state(
                    "s3cret",
                    name,
                    role,
                    address,
                    epoch,
                    fenced,
                    &now.to_string(),
                    &mac,
                    300,
                )
                .is_err(),
                "tampered fence state was accepted: {name} {role} {address} {epoch} {fenced}"
            );
        }
        assert!(verify_fence_state(
            "s3cret",
            "master-node",
            "fenced",
            "127.0.0.1:1666",
            "4",
            "1",
            &now.saturating_sub(301).to_string(),
            &mac,
            300,
        )
        .is_err());
        assert!(verify_fence_state(
            "s3cret",
            "master-node",
            "fenced",
            "127.0.0.1:1666",
            "4",
            "yes",
            &now.to_string(),
            &mac,
            300,
        )
        .is_err());
    }

    #[test]
    fn failover_notice_signature_binds_new_commit_and_window() {
        let now = now_unix();
        let mac = failover_notice_mac("s3cret", "new-node", "127.0.0.1:1667", 2, now);
        assert_eq!(
            verify_failover_notice(
                "s3cret",
                "new-node",
                "127.0.0.1:1667",
                "2",
                &now.to_string(),
                &mac,
                300,
            ),
            Ok(FailoverNoticeClaims {
                new_name: "new-node".to_string(),
                new_address: "127.0.0.1:1667".to_string(),
                new_epoch: 2,
            })
        );
        for (name, address, epoch) in [
            ("other-node", "127.0.0.1:1667", "2"),
            ("new-node", "127.0.0.1:1668", "2"),
            ("new-node", "127.0.0.1:1667", "3"),
        ] {
            assert!(verify_failover_notice(
                "s3cret",
                name,
                address,
                epoch,
                &now.to_string(),
                &mac,
                300,
            )
            .is_err());
        }
        assert!(verify_failover_notice(
            "s3cret",
            "new-node",
            "127.0.0.1:1667",
            "2",
            &now.saturating_sub(301).to_string(),
            &mac,
            300,
        )
        .is_err());
        assert!(verify_failover_notice(
            "",
            "new-node",
            "127.0.0.1:1667",
            "2",
            &now.to_string(),
            &mac,
            300,
        )
        .is_err());
    }

    #[test]
    fn resync_state_signature_binds_identity_position_and_snapshot_digest() {
        let now = now_unix();
        let state_digest = "a".repeat(64);
        let other_digest = "c".repeat(64);
        let head = "b".repeat(64);
        let other_head = "c".repeat(64);
        let mac = resync_state_mac(
            "s3cret",
            "new-master",
            "commit",
            "127.0.0.1:1667",
            2,
            "journal-source",
            5,
            &head,
            1234,
            &state_digest,
            now,
        );
        assert_eq!(
            verify_resync_state(
                "s3cret",
                "new-master",
                "commit",
                "127.0.0.1:1667",
                "2",
                "journal-source",
                "5",
                &head,
                "1234",
                &state_digest,
                &now.to_string(),
                &mac,
                300,
            ),
            Ok(ResyncStateClaims {
                name: "new-master".to_string(),
                role: "commit".to_string(),
                address: "127.0.0.1:1667".to_string(),
                epoch: 2,
                journal: "journal-source".to_string(),
                cursor: 5,
                head: head.clone(),
                state_ts: 1234,
                state_digest: state_digest.clone(),
            })
        );
        for (name, role, address, epoch, journal, cursor, head, state_ts, digest) in [
            ("other-master", "commit", "127.0.0.1:1667", "2", "journal-source", "5", head.as_str(), "1234", state_digest.as_str()),
            ("new-master", "standby", "127.0.0.1:1667", "2", "journal-source", "5", head.as_str(), "1234", state_digest.as_str()),
            ("new-master", "commit", "127.0.0.1:1668", "2", "journal-source", "5", head.as_str(), "1234", state_digest.as_str()),
            ("new-master", "commit", "127.0.0.1:1667", "3", "journal-source", "5", head.as_str(), "1234", state_digest.as_str()),
            ("new-master", "commit", "127.0.0.1:1667", "2", "other-journal", "5", head.as_str(), "1234", state_digest.as_str()),
            ("new-master", "commit", "127.0.0.1:1667", "2", "journal-source", "6", head.as_str(), "1234", state_digest.as_str()),
            ("new-master", "commit", "127.0.0.1:1667", "2", "journal-source", "5", other_head.as_str(), "1234", state_digest.as_str()),
            ("new-master", "commit", "127.0.0.1:1667", "2", "journal-source", "5", head.as_str(), "1235", state_digest.as_str()),
            ("new-master", "commit", "127.0.0.1:1667", "2", "journal-source", "5", head.as_str(), "1234", other_digest.as_str()),
        ] {
            assert!(
                verify_resync_state(
                    "s3cret",
                    name,
                    role,
                    address,
                    epoch,
                    journal,
                    cursor,
                    head,
                    state_ts,
                    digest,
                    &now.to_string(),
                    &mac,
                    300,
                )
                .is_err(),
                "tampered resync state was accepted: {name} {role} {address} {epoch} {journal} {cursor}"
            );
        }
        assert!(verify_resync_state(
            "s3cret",
            "new-master",
            "commit",
            "127.0.0.1:1667",
            "2",
            "journal-source",
            "5",
            &head,
            "1234",
            &state_digest,
            &now.saturating_sub(301).to_string(),
            &mac,
            300,
        )
        .is_err());
        // Cursor zero must carry no chain digest, while a nonzero cursor needs one.
        let zero_mac = resync_state_mac(
            "s3cret",
            "new-master",
            "commit",
            "127.0.0.1:1667",
            2,
            "",
            0,
            "",
            0,
            &state_digest,
            now,
        );
        assert!(verify_resync_state(
            "s3cret",
            "new-master",
            "commit",
            "127.0.0.1:1667",
            "2",
            "",
            "0",
            "",
            "0",
            &state_digest,
            &now.to_string(),
            &zero_mac,
            300,
        )
        .is_ok());
        assert!(verify_resync_state(
            "s3cret",
            "new-master",
            "commit",
            "127.0.0.1:1667",
            "2",
            "",
            "0",
            &head,
            "0",
            &state_digest,
            &now.to_string(),
            &zero_mac,
            300,
        )
        .is_err());
    }

    #[test]
    fn topology_registration_signature_binds_every_field_and_window() {
        let now = now_unix();
        let mac = registration_mac(
            "s3cret",
            "standby-node",
            "127.0.0.1:1667",
            "standby",
            3,
            12,
            now,
        );
        assert_eq!(
            verify_registration(
                "s3cret",
                "standby-node",
                "127.0.0.1:1667",
                "standby",
                "3",
                "12",
                &now.to_string(),
                &mac,
                300,
            ),
            Ok(RegistrationClaims {
                name: "standby-node".to_string(),
                address: "127.0.0.1:1667".to_string(),
                role: "standby".to_string(),
                epoch: 3,
                cursor: 12,
            })
        );
        for (name, address, role, epoch, cursor) in [
            ("other-node", "127.0.0.1:1667", "standby", "3", "12"),
            ("standby-node", "127.0.0.1:1668", "standby", "3", "12"),
            ("standby-node", "127.0.0.1:1667", "commit", "3", "12"),
            ("standby-node", "127.0.0.1:1667", "standby", "4", "12"),
            ("standby-node", "127.0.0.1:1667", "standby", "3", "13"),
        ] {
            assert!(
                verify_registration(
                    "s3cret",
                    name,
                    address,
                    role,
                    epoch,
                    cursor,
                    &now.to_string(),
                    &mac,
                    300,
                )
                .is_err(),
                "tampered registration was accepted: {name} {address} {role} {epoch} {cursor}"
            );
        }
        assert!(verify_registration(
            "s3cret",
            "standby-node",
            "127.0.0.1:1667",
            "standby",
            "3",
            "12",
            &now.saturating_sub(301).to_string(),
            &mac,
            300,
        )
        .is_err());
        assert!(verify_registration(
            "",
            "standby-node",
            "127.0.0.1:1667",
            "standby",
            "3",
            "12",
            &now.to_string(),
            &mac,
            300,
        )
        .is_err());
        assert!(verify_registration(
            "s3cret",
            "bad name",
            "127.0.0.1:1667",
            "standby",
            "3",
            "12",
            &now.to_string(),
            &mac,
            300,
        )
        .is_err());
        assert!(verify_registration(
            "s3cret",
            "standby-node",
            "127.0.0.1:1667",
            "standby",
            "not-a-number",
            "12",
            &now.to_string(),
            &mac,
            300,
        )
        .is_err());
    }
}

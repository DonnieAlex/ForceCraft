//! Server-side multi-factor authentication for password logins.
//!
//! The only supported factor is a time-based one-time password (TOTP) as
//! described by RFC 6238 with the RFC 4226 HMAC-SHA-1 construction. Recovery
//! codes are a single-use fallback. A record is opt-in per user: an account
//! without a record logs in exactly as before.
//!
//! The TOTP secret is stored in server state because the server must be able to
//! derive the next code. Recovery codes are stored as salted one-way hashes and
//! removed when used. The last accepted counter is persisted so a captured code
//! cannot be replayed on another connection.
//!
//! This module is self-contained on purpose: it uses the SHA-1 primitive that
//! the published TOTP test vectors require, without adding a dependency to the
//! workspace lockfile. The SHA-1 and HMAC code is exercised against the RFC
//! 6238 vectors in the tests below.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::State;

/// One user's MFA state. `enabled` stays false between `enroll` and `confirm`.
#[derive(Clone, Serialize, Deserialize, Default)]
pub(crate) struct MfaRecord {
    /// Base32 TOTP secret. It is only displayed during enrollment.
    #[serde(default)]
    pub(crate) secret: String,
    #[serde(default)]
    pub(crate) enabled: bool,
    /// Highest time step already accepted from this user. A code at or below
    /// this counter is a replay.
    #[serde(default)]
    pub(crate) last_counter: u64,
    /// Salted hashes of the unused recovery codes.
    #[serde(default)]
    pub(crate) recovery: Vec<String>,
    #[serde(default)]
    pub(crate) created: i64,
}

/// Result of checking a code supplied at the login challenge.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MfaOutcome {
    Accepted,
    /// The code is valid for a time step that was already accepted.
    Replay,
    /// Wrong code, wrong shape, or outside the accepted time window.
    Invalid,
}

/// Values shown once when enrollment starts.
pub(crate) struct Enrollment {
    pub(crate) secret: String,
    pub(crate) recovery_codes: Vec<String>,
}

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const RECOVERY_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const TOTP_STEP_SECS: i64 = 30;
const TOTP_DIGITS: u32 = 6;
const RECOVERY_CODE_LEN: usize = 10;

/// Lowercase hex, local to this module so it does not depend on a caller.
fn hex(data: &[u8]) -> String {
    data.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks(2) {
        let hi = (pair[0] as char).to_digit(16)? as u8;
        let lo = (pair[1] as char).to_digit(16)? as u8;
        out.push(hi << 4 | lo);
    }
    Some(out)
}

/// One SHA-1 digest, implemented from FIPS 180-1. It is only used for the
/// TOTP HMAC construction; the tests check the published RFC 6238 vectors.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut state: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.chunks_exact(64) {
        let mut words = [0u32; 80];
        for (index, word) in words.iter_mut().take(16).enumerate() {
            let offset = index * 4;
            *word = u32::from_be_bytes([
                block[offset],
                block[offset + 1],
                block[offset + 2],
                block[offset + 3],
            ]);
        }
        for index in 16..80 {
            words[index] = (words[index - 3]
                ^ words[index - 8]
                ^ words[index - 14]
                ^ words[index - 16])
                .rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) =
            (state[0], state[1], state[2], state[3], state[4]);
        for (index, word) in words.iter().enumerate() {
            let (f, k) = match index {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
    }

    let mut out = [0u8; 20];
    for (index, word) in state.iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// HMAC-SHA-1 with the standard 64-byte block size.
fn hmac_sha1(key: &[u8], message: &[u8]) -> [u8; 20] {
    let mut block = [0u8; 64];
    if key.len() > block.len() {
        block[..20].copy_from_slice(&sha1(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }

    let mut inner = Vec::with_capacity(64 + message.len());
    inner.extend(block.iter().map(|byte| byte ^ 0x36));
    inner.extend_from_slice(message);
    let inner = sha1(&inner);

    let mut outer = Vec::with_capacity(64 + 20);
    outer.extend(block.iter().map(|byte| byte ^ 0x5c));
    outer.extend_from_slice(&inner);
    sha1(&outer)
}

fn base32_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 8 + 4) / 5);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in data {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32_ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32_ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn base32_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 5 / 8);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for character in text.chars() {
        if character == '=' || character.is_whitespace() {
            continue;
        }
        let value = BASE32_ALPHABET
            .iter()
            .position(|candidate| *candidate == character.to_ascii_uppercase() as u8)?
            as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1u32 << bits).wrapping_sub(1);
        }
    }
    Some(out)
}

/// Generate a 160-bit base32 secret (the size recommended for TOTP).
fn generate_secret() -> Result<String, crate::RandomError> {
    Ok(base32_encode(&crate::random_bytes(20)?))
}

/// A TOTP value for one counter. The caller supplies the counter so tests can
/// use published vectors and the verifier can try adjacent steps.
pub(crate) fn totp_code(secret: &str, counter: u64) -> Option<String> {
    let key = base32_decode(secret)?;
    let digest = hmac_sha1(&key, &counter.to_be_bytes());
    let offset = usize::from(digest[19] & 0x0f);
    let binary = (u32::from(digest[offset] & 0x7f) << 24)
        | (u32::from(digest[offset + 1]) << 16)
        | (u32::from(digest[offset + 2]) << 8)
        | u32::from(digest[offset + 3]);
    Some(format!(
        "{:0width$}",
        binary % 10u32.pow(TOTP_DIGITS),
        width = TOTP_DIGITS as usize
    ))
}

/// The code for the wall-clock step containing `now`. Test and enrollment
/// helpers use this; login verification works from a counter directly.
#[cfg(test)]
pub(crate) fn totp_code_for_time(secret: &str, now: i64) -> Option<String> {
    let counter = now.div_euclid(TOTP_STEP_SECS);
    u64::try_from(counter).ok().and_then(|counter| totp_code(secret, counter))
}

fn normalize_totp(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(6);
    for character in raw.chars() {
        if character == ' ' || character == '-' {
            continue;
        }
        if !character.is_ascii_digit() {
            return None;
        }
        out.push(character);
    }
    (out.len() == TOTP_DIGITS as usize).then_some(out)
}

/// Accept the current step and one adjacent step for modest clock skew.
/// Return the highest matching counter so replay tracking stays monotonic.
fn matching_counter(secret: &str, code: &str, now: i64) -> Option<u64> {
    let current = now.div_euclid(TOTP_STEP_SECS);
    for delta in [1i64, 0, -1] {
        let counter = current.checked_add(delta)?;
        if counter < 0 {
            continue;
        }
        let counter = u64::try_from(counter).ok()?;
        if let Some(candidate) = totp_code(secret, counter) {
            if crate::constant_time_eq(candidate.as_bytes(), code.as_bytes()) {
                return Some(counter);
            }
        }
    }
    None
}

fn generate_recovery_codes() -> Result<Vec<String>, crate::RandomError> {
    let random = crate::random_bytes(10 * RECOVERY_CODE_LEN)?;
    let mut codes = Vec::with_capacity(10);
    for chunk in random.chunks(RECOVERY_CODE_LEN) {
        let mut code = String::with_capacity(RECOVERY_CODE_LEN + 1);
        for (index, byte) in chunk.iter().enumerate() {
            if index == 5 {
                code.push('-');
            }
            code.push(RECOVERY_ALPHABET[usize::from(*byte & 31)] as char);
        }
        codes.push(code);
    }
    Ok(codes)
}

fn normalize_recovery(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(RECOVERY_CODE_LEN);
    for character in raw.chars() {
        if character == '-' || character == ' ' {
            continue;
        }
        let upper = character.to_ascii_uppercase();
        if !upper.is_ascii_alphanumeric() {
            return None;
        }
        out.push(upper);
    }
    (out.len() == RECOVERY_CODE_LEN).then_some(out)
}

/// A recovery code is high-entropy, so one salted SHA-256 digest is enough and
/// keeps a wrong code from running the much slower password stretch function.
fn hash_recovery_code(normalized: &str) -> Result<String, crate::RandomError> {
    let salt = crate::random_bytes(16)?;
    let mut hash = Sha256::new();
    hash.update(&salt);
    hash.update(normalized.as_bytes());
    Ok(format!(
        "rc1${}${}",
        hex(&salt),
        hex(hash.finalize().as_slice())
    ))
}

fn verify_recovery_hash(stored: &str, normalized: &str) -> bool {
    let Some(rest) = stored.strip_prefix("rc1$") else {
        return false;
    };
    let Some((salt, expected)) = rest.split_once('$') else {
        return false;
    };
    let (Some(salt), Some(expected)) = (unhex(salt), unhex(expected)) else {
        return false;
    };
    let mut hash = Sha256::new();
    hash.update(&salt);
    hash.update(normalized.as_bytes());
    crate::constant_time_eq(hash.finalize().as_slice(), &expected)
}

/// True when the account has an active MFA record.
pub(crate) fn is_enabled(state: &State, user: &str) -> bool {
    state
        .mfa
        .get(user)
        .map(|record| record.enabled && !record.secret.is_empty())
        .unwrap_or(false)
}

/// True when enrollment started but has not been confirmed.
pub(crate) fn is_pending(state: &State, user: &str) -> bool {
    state
        .mfa
        .get(user)
        .map(|record| !record.enabled && !record.secret.is_empty())
        .unwrap_or(false)
}

pub(crate) fn remaining_recovery_codes(state: &State, user: &str) -> usize {
    state
        .mfa
        .get(user)
        .map(|record| record.recovery.len())
        .unwrap_or(0)
}

/// Start (or restart) enrollment. An existing active record is not replaced
/// here; callers refuse that so enabling cannot silently rotate the secret.
pub(crate) fn start_enrollment(
    state: &mut State,
    user: &str,
    now: i64,
) -> Result<Enrollment, crate::RandomError> {
    let secret = generate_secret()?;
    let recovery_codes = generate_recovery_codes()?;
    let recovery = recovery_codes
        .iter()
        .filter_map(|code| normalize_recovery(code))
        .map(|code| hash_recovery_code(&code))
        .collect::<Result<Vec<_>, _>>()?;
    state.mfa.insert(
        user.to_string(),
        MfaRecord {
            secret: secret.clone(),
            enabled: false,
            last_counter: 0,
            recovery,
            created: now,
        },
    );
    Ok(Enrollment {
        secret,
        recovery_codes,
    })
}

/// Confirm a pending enrollment with a current code. The code's counter becomes
/// the replay floor, so the same code cannot immediately be used to log in.
pub(crate) fn confirm_enrollment(state: &mut State, user: &str, code: &str, now: i64) -> bool {
    let Some(normalized) = normalize_totp(code) else {
        return false;
    };
    let Some(record) = state.mfa.get_mut(&user.to_string()) else {
        return false;
    };
    if record.enabled {
        return false;
    }
    let Some(counter) = matching_counter(&record.secret, &normalized, now) else {
        return false;
    };
    record.enabled = true;
    record.last_counter = counter;
    true
}

/// Remove an MFA record. The caller decides whether a code is required.
pub(crate) fn disable(state: &mut State, user: &str) -> bool {
    state.mfa.remove(user).is_some()
}

/// Check a code at the login challenge. Recovery codes are single-use; TOTP
/// codes must advance beyond the persisted counter.
pub(crate) fn verify_login_code(state: &mut State, user: &str, raw: &str, now: i64) -> MfaOutcome {
    let Some(record) = state.mfa.get_mut(&user.to_string()) else {
        return MfaOutcome::Invalid;
    };
    if !record.enabled || record.secret.is_empty() {
        return MfaOutcome::Invalid;
    }

    if let Some(normalized) = normalize_recovery(raw) {
        if let Some(position) = record
            .recovery
            .iter()
            .position(|stored| verify_recovery_hash(stored, &normalized))
        {
            record.recovery.remove(position);
            return MfaOutcome::Accepted;
        }
    }

    let Some(normalized) = normalize_totp(raw) else {
        return MfaOutcome::Invalid;
    };
    let Some(counter) = matching_counter(&record.secret, &normalized, now) else {
        return MfaOutcome::Invalid;
    };
    if counter <= record.last_counter {
        return MfaOutcome::Replay;
    }
    record.last_counter = counter;
    MfaOutcome::Accepted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::default_state;

    /// RFC 6238 Appendix B uses the ASCII secret `12345678901234567890` for the
    /// SHA-1 rows. Its base32 form is the value below.
    const RFC_SECRET: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

    fn code_at(now: i64) -> String {
        totp_code_for_time(RFC_SECRET, now).expect("valid base32 secret")
    }

    fn wrong_code(now: i64) -> String {
        let current = code_at(now);
        if current == "000000" {
            "000001".to_string()
        } else {
            "000000".to_string()
        }
    }

    fn enabled_state(user: &str, now: i64) -> (State, Vec<String>, String) {
        let mut state = default_state();
        let enrollment = start_enrollment(&mut state, user, now).unwrap();
        let code = totp_code_for_time(&enrollment.secret, now).unwrap();
        assert!(confirm_enrollment(&mut state, user, &code, now));
        (state, enrollment.recovery_codes.clone(), enrollment.secret)
    }

    #[test]
    fn base32_roundtrips_a_random_secret() {
        let bytes = crate::random_bytes(20).unwrap();
        let encoded = base32_encode(&bytes);
        assert_eq!(encoded.len(), 32);
        assert_eq!(base32_decode(&encoded).unwrap(), bytes);
    }

    #[test]
    fn totp_matches_the_rfc_6238_sha1_vectors() {
        // Six-digit forms of the published eight-digit values.
        let vectors = [
            (59i64, "287082"),
            (1111111109, "081804"),
            (1111111111, "050471"),
            (1234567890, "005924"),
            (2000000000, "279037"),
            (20000000000, "353130"),
        ];
        for (now, expected) in vectors {
            assert_eq!(code_at(now), expected, "counter at {now}");
        }
    }

    #[test]
    fn enrollment_confirms_once_and_sets_the_replay_floor() {
        let now = 1_700_000_000i64;
        let mut state = default_state();
        let enrollment = start_enrollment(&mut state, "alice", now).unwrap();
        assert!(is_pending(&state, "alice"));
        assert!(!is_enabled(&state, "alice"));
        assert_eq!(enrollment.recovery_codes.len(), 10);
        assert_eq!(remaining_recovery_codes(&state, "alice"), 10);

        let code = totp_code_for_time(&enrollment.secret, now).unwrap();
        assert!(confirm_enrollment(&mut state, "alice", &code, now));
        assert!(is_enabled(&state, "alice"));
        assert!(!is_pending(&state, "alice"));

        // The confirmation code is replay, not a second login.
        assert_eq!(
            verify_login_code(&mut state, "alice", &code, now),
            MfaOutcome::Replay
        );
        // A code from the next step is accepted.
        let next = totp_code_for_time(&enrollment.secret, now + TOTP_STEP_SECS).unwrap();
        assert_eq!(
            verify_login_code(&mut state, "alice", &next, now + TOTP_STEP_SECS),
            MfaOutcome::Accepted
        );
    }

    #[test]
    fn wrong_and_expired_codes_are_rejected() {
        let now = 1_700_000_000i64;
        let (mut state, _, _) = enabled_state("bob", now);
        assert_eq!(
            verify_login_code(&mut state, "bob", &wrong_code(now), now),
            MfaOutcome::Invalid
        );
        let expired = totp_code(&RFC_SECRET, (now / TOTP_STEP_SECS) as u64 - 10).unwrap();
        assert_eq!(
            verify_login_code(&mut state, "bob", &expired, now),
            MfaOutcome::Invalid
        );
        assert!(is_enabled(&state, "bob"));
    }

    #[test]
    fn replaying_the_same_code_is_rejected() {
        let now = 1_700_000_000i64;
        let (mut state, _, secret) = enabled_state("carol", now);
        // Move past the confirmation step before using this code to log in.
        let code = totp_code_for_time(&secret, now + TOTP_STEP_SECS).unwrap();
        assert_eq!(
            verify_login_code(&mut state, "carol", &code, now + TOTP_STEP_SECS),
            MfaOutcome::Accepted
        );
        assert_eq!(
            verify_login_code(&mut state, "carol", &code, now + TOTP_STEP_SECS),
            MfaOutcome::Replay
        );
    }

    #[test]
    fn recovery_codes_work_once_and_are_removed() {
        let now = 1_700_000_000i64;
        let (mut state, codes, _) = enabled_state("dave", now);
        let first = normalize_recovery(&codes[0]).unwrap();
        assert_eq!(
            verify_login_code(&mut state, "dave", &first, now),
            MfaOutcome::Accepted
        );
        assert_eq!(remaining_recovery_codes(&state, "dave"), 9);
        assert_eq!(
            verify_login_code(&mut state, "dave", &first, now),
            MfaOutcome::Invalid
        );
        assert_eq!(remaining_recovery_codes(&state, "dave"), 9);
    }

    #[test]
    fn records_survive_a_json_roundtrip() {
        let now = 1_700_000_000i64;
        let (state, _, _) = enabled_state("erin", now);
        let encoded = serde_json::to_string(&state).unwrap();
        let decoded: State = serde_json::from_str(&encoded).unwrap();
        assert!(is_enabled(&decoded, "erin"));
        assert_eq!(remaining_recovery_codes(&decoded, "erin"), 10);
    }
}

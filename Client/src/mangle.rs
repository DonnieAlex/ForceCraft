//! Password mangling compatible with the official `p4` client.
//!
//! The server sends a `mangle` field in its `client-Prompt` message (and, for
//! password prompts, a `user` field naming the account). The client derives a
//! key from those two values and transforms the typed password before sending
//! it. This module reproduces that transformation; `MANGLE.md` records how the
//! behavior was derived.
//!
//! Shape of the transformation, as observed:
//!
//! * `key = MD5(mangle_hex + user)`, rendered as uppercase hex.
//! * Only the first 16 hex characters of that digest are used, as ASCII bytes.
//! * The password is processed in independent 16-byte blocks, zero padded.
//! * Each block is encrypted by a 16-round Feistel network over 128 bits and
//!   the result is rendered as uppercase hex, so the output is always 32 hex
//!   characters per input block.
//!
//! Nothing here is copied from vendor source; the tables and round structure
//! were derived from observed binary behavior and checked against the samples
//! in the client test suite.

/// Fixed substitution/permutation tables used by the block function.
///
/// Laid out as the binary uses them:
/// `[0..8)` selects the bit position written for output bit `j`,
/// `[8..16)` selects which f-function bit is XORed for output bit `j`,
/// `[16..32)` and `[32..48)` are the two nibble substitutions. The reference
/// client keeps eight more entries after these, used by other modes; the
/// encryption path for passwords only reaches `[0..48)`.
const TABLES: [u8; 48] = [
    7, 6, 2, 1, 5, 0, 3, 4, //
    2, 5, 4, 0, 3, 1, 7, 6, //
    12, 15, 7, 10, 14, 13, 11, 0, 2, 6, 3, 1, 9, 4, 5, 8, //
    7, 2, 14, 9, 3, 11, 0, 4, 12, 13, 1, 10, 6, 15, 8, 5, //
];

/// Mangle `password` for `user` using the server-supplied `mangle` seed.
///
/// `mangle` is the hex string from the prompt (for the ForceCraft server and
/// for the official server this is `A1B2C3D4E5F60718293A4B5C6D7E8F90`). An
/// empty password produces an empty string, matching the reference client.
///
/// This convenience wrapper is used by the tests; the session calls
/// [`mangle_bytes`] so it can honor the prompt's `truncate` field.
#[allow(dead_code)]
pub fn mangle(password: &str, user: &str, mangle: &str) -> String {
    mangle_bytes(password.as_bytes(), user, mangle)
}

/// Byte-oriented variant used when the prompt requests truncation.
///
/// The reference client truncates the password buffer to 16 bytes when the
/// server sets the `truncate` field; truncating here on a byte boundary keeps
/// behavior identical for non-ASCII passwords too.
pub fn mangle_bytes(password: &[u8], user: &str, mangle: &str) -> String {
    let digest = md5_upper(format!("{mangle}{user}").as_bytes());
    // The reference client copies at most 16 bytes of the digest string.
    let key = &digest.as_bytes()[..16];

    let mut out = String::with_capacity(password.len().div_ceil(16) * 32);
    for chunk in password.chunks(16) {
        let mut block = [0u8; 16];
        block[..chunk.len()].copy_from_slice(chunk);
        let encrypted = encrypt_block(key, &block);
        for byte in encrypted {
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

fn md5_upper(data: &[u8]) -> String {
    md5::compute(data)
        .0
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}

fn encrypt_block(key: &[u8], block: &[u8; 16]) -> [u8; 16] {
    let mut data = [0u8; 128];
    let mut round_key = [0u8; 128];
    for (i, byte) in block.iter().enumerate() {
        for bit in 0..8 {
            data[i * 8 + bit] = (byte >> bit) & 1;
        }
    }
    for (i, byte) in key.iter().enumerate() {
        for bit in 0..8 {
            round_key[i * 8 + bit] = (byte >> bit) & 1;
        }
    }

    // The halves read/write alternate each round: first the high 64 bits feed
    // the f-function while the low 64 bits are updated, then vice versa.
    let mut read_high = true;
    for round in 0..16 {
        // Each round consumes one rotated byte group of the key.
        let key_base = (56 * round) & 127;
        let read_half = if read_high { 64 } else { 0 };
        let write_offset = if read_high { 0 } else { 8 };

        for sub in 0..8 {
            let at = read_half + sub * 8;
            let mut hi = 0u8;
            let mut lo = 0u8;
            for bit in 0..4 {
                lo |= data[at + bit] << bit;
                hi |= data[at + 4 + bit] << bit;
            }

            // The f-function bits come from the same round's key group; the
            // per-sub key bits advance by eight while the selector bit advances
            // by one.
            let selector = round_key[(key_base + sub) & 127];
            let a = TABLES[32 + lo as usize] * 16 + TABLES[16 + hi as usize];
            let b = TABLES[32 + hi as usize] * 16 + TABLES[16 + lo as usize];
            let f = if selector == 0 { a } else { b };

            let xor_base = (key_base + sub * 8) & 127;
            for j in 0..8 {
                let target = j
                    + 8 * ((((TABLES[j] as usize) + sub) & 7) + write_offset);
                let source = TABLES[8 + j] as usize;
                data[target] ^=
                    ((f >> source) & 1) ^ round_key[(xor_base + source) & 127];
            }
        }

        read_high = !read_high;
    }

    // Undo the final half swap: the Feistel output is the swapped halves.
    let mut swapped = [0u8; 128];
    for i in 0..64 {
        swapped[i] = data[i + 64];
        swapped[i + 64] = data[i];
    }

    let mut out = [0u8; 16];
    for (i, byte) in out.iter_mut().enumerate() {
        for bit in 0..8 {
            *byte |= swapped[i * 8 + bit] << bit;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: &str = "A1B2C3D4E5F60718293A4B5C6D7E8F90";

    fn m(password: &str) -> String {
        mangle(password, "testuser", SEED)
    }

    #[test]
    fn user_samples() {
        // Every confirmed sample from docs/agent-status.md (user `testuser`).
        assert_eq!(m("a"), "4CC2866265AEB84A73E5ABBF5F780B51");
        assert_eq!(m("secret123"), "C9CB88AD27F6EFDAF2F46CC9E9A201D0");
        assert_eq!(m("abcdefgh"), "4A1842957AA6BEF1253469B9BEA36C55");
        assert_eq!(m("Passw0rd!"), "245B91C07A256431BC8E592DE25390F0");
        assert_eq!(m("1234567890123456"), "047C4C7C4E105FF2B2B7C2AFD4E6A46C");
        assert_eq!(m("0123456789abcdef"), "6DADA28F0DB3EF995197FCA5534D8410");
        assert_eq!(m("0123456789abcdeX"), "95D8DE36979A11B25696138C41B0AE3D");
    }

    #[test]
    fn key_depends_on_user() {
        // Same password, different account, captured from the official client.
        assert_eq!(
            mangle("a", "alice", SEED),
            "F5E823E1A16075547374B023C667F2F3"
        );
        assert_ne!(mangle("a", "alice", SEED), m("a"));
    }

    #[test]
    fn one_full_block() {
        assert_eq!(
            m("0123456789abcdef"),
            "6DADA28F0DB3EF995197FCA5534D8410"
        );
    }

    #[test]
    fn seventeen_bytes_are_two_blocks() {
        // 17 bytes -> one full block plus a one-byte zero-padded block.
        assert_eq!(
            m("0123456789abcdefg"),
            concat!(
                "6DADA28F0DB3EF995197FCA5534D8410",
                "8FC2B332D3EF5AB1335C38C9691D8F42"
            )
        );
    }

    #[test]
    fn single_byte_block_is_zero_padded() {
        assert_eq!(m("g"), "8FC2B332D3EF5AB1335C38C9691D8F42");
    }

    #[test]
    fn empty_password_stays_empty() {
        assert_eq!(m(""), "");
    }

    #[test]
    fn byte_variant_handles_non_ascii_passwords() {
        // Value captured from the official p4 client for this UTF-8 input.
        assert_eq!(
            mangle_bytes("pässwörd".as_bytes(), "testuser", SEED),
            "F1B17630C0F4B492F20E2DE120B8232D"
        );
        // Truncation is done by the caller on a byte boundary; this 16-byte
        // cut splits the two-byte `ä`. Captured from p4 with a prompt carrying
        // `truncate`.
        assert_eq!(
            mangle_bytes(&"0123456789abcdeä".as_bytes()[..16], "testuser", SEED),
            "070236DCB78B3E21C0C002CC5132F4E3"
        );
    }

    #[test]
    fn official_edge_samples() {
        // Captured from the official client's `dm-Passwd` packets on the wire.
        assert_eq!(m("0123456789abcde"), "C537B919E1735CE84C5728096266AE33");
        assert_eq!(m("%%%abc%%%"), "14758AE338049FFB5D968FDF430F738A");
    }

    #[test]
    fn nul_byte_is_data_not_a_terminator() {
        // A CLI password cannot contain NUL, but the byte-oriented helper must
        // not truncate at one.
        assert_eq!(
            mangle_bytes(b"a\0b", "testuser", SEED),
            "F616C9C333302C75CC74B6DEBE71D9C2"
        );
    }
}

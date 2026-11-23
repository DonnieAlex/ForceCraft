//! Wire protocol framing for the p4 client/server protocol.
//!
//! Clean-room: this is derived from observing the client/server exchange on
//! the wire (black-box), not from any decompiled source.
//!
//! A packet on the wire is:
//!
//! ```text
//! [ checksum: u8 ][ length: u32 little-endian ][ payload ]
//! ```
//!
//! where `checksum` is the XOR of the four length bytes. The payload is a
//! sequence of records, each:
//!
//! ```text
//! key \0   value_len: u32 LE   value   \0
//! ```
//!
//! An empty key denotes a positional argument. The `func` field names the RPC
//! function; a message ends when the sender has nothing more to add (there is
//! no record count — records are parsed until the payload is consumed).

use std::io::{self, Read};

/// Hard cap on a single wire frame to prevent unauthenticated memory exhaustion.
pub const MAX_FRAME_SIZE: usize = 256 * 1024 * 1024;

/// One RPC message: an ordered list of key/value pairs.
///
/// Keys may repeat and order is significant; an empty key marks a positional
/// argument.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    pub fields: Vec<(Vec<u8>, Vec<u8>)>,
}

impl Message {
    pub fn new() -> Self {
        Self { fields: Vec::new() }
    }

    /// Append a `key`/`value` pair and return `self` for chaining.
    pub fn put(&mut self, key: impl Into<Vec<u8>>, value: impl Into<Vec<u8>>) -> &mut Self {
        self.fields.push((key.into(), value.into()));
        self
    }

    /// Last value recorded for `key`, if any.
    pub fn get(&self, key: &[u8]) -> Option<&[u8]> {
        self.fields
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_slice())
    }

    /// Last value for `key` as UTF-8 text, if any.
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key.as_bytes())
            .and_then(|v| std::str::from_utf8(v).ok())
    }

    /// Positional arguments (empty-keyed values) in order.
    #[allow(dead_code)] // used by the next command implementations (e.g. `user-client -o`)
    pub fn args(&self) -> Vec<&[u8]> {
        self.fields
            .iter()
            .filter(|(k, _)| k.is_empty())
            .map(|(_, v)| v.as_slice())
            .collect()
    }

    /// The RPC function name (`func`), if present.
    pub fn func(&self) -> Option<&str> {
        self.get_str("func")
    }
}

/// Serialize a message into a single wire packet.
pub fn encode(msg: &Message) -> Vec<u8> {
    let mut body = Vec::new();
    for (key, value) in &msg.fields {
        body.extend_from_slice(key);
        body.push(0);
        body.extend_from_slice(&(value.len() as u32).to_le_bytes());
        body.extend_from_slice(value);
        body.push(0);
    }

    let len = body.len() as u32;
    let bytes = len.to_le_bytes();
    let checksum = bytes[0] ^ bytes[1] ^ bytes[2] ^ bytes[3];

    let mut out = Vec::with_capacity(body.len() + 5);
    out.push(checksum);
    out.extend_from_slice(&bytes);
    out.extend_from_slice(&body);
    out
}

/// Read and decode exactly one packet.
///
/// Returns `Ok(None)` on a clean end-of-stream (no bytes read).
pub fn decode(reader: &mut impl Read) -> io::Result<Option<Message>> {
    let mut header = [0u8; 5];
    let mut read = 0usize;
    while read < header.len() {
        let n = reader.read(&mut header[read..])?;
        if n == 0 {
            if read == 0 {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated packet header",
            ));
        }
        read += n;
    }

    let bytes = [header[1], header[2], header[3], header[4]];
    let checksum = bytes[0] ^ bytes[1] ^ bytes[2] ^ bytes[3];
    if checksum != header[0] {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "packet checksum mismatch",
        ));
    }

    let len = u32::from_le_bytes(bytes) as usize;
    if len > MAX_FRAME_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "wire frame exceeds the maximum permitted size",
        ));
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    Ok(Some(parse_body(&body)))
}

pub(crate) fn parse_body(body: &[u8]) -> Message {
    let mut msg = Message::new();
    let mut i = 0usize;
    while i < body.len() {
        // key (NUL-terminated)
        let nul = match body[i..].iter().position(|&b| b == 0) {
            Some(p) => i + p,
            None => break,
        };
        let key = body[i..nul].to_vec();
        i = nul + 1;

        // value length (4 bytes LE)
        if i + 4 > body.len() {
            break;
        }
        let vlen = u32::from_le_bytes([body[i], body[i + 1], body[i + 2], body[i + 3]]) as usize;
        i += 4;

        // value bytes
        if i + vlen > body.len() {
            break;
        }
        let value = body[i..i + vlen].to_vec();
        i += vlen + 1; // skip the trailing NUL

        msg.fields.push((key, value));
    }
    msg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut m = Message::new();
        m.put("cmpfile", "").put("api", "99999").put("func", "protocol");
        m.put("", "positional-arg");

        let bytes = encode(&m);
        let len = u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]) as usize;
        assert_eq!(bytes.len(), len + 5);
        assert_eq!(bytes[0], bytes[1] ^ bytes[2] ^ bytes[3] ^ bytes[4]);

        let mut cursor = io::Cursor::new(bytes);
        let decoded = decode(&mut cursor).unwrap().unwrap();
        assert_eq!(decoded, m);
    }

    #[test]
    fn decodes_a_captured_release_frame() {
        // A real `func=release` packet captured from a running server.
        let hex = "111100000066756e63000700000072656c6561736500";
        let raw: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let m = decode(&mut io::Cursor::new(raw)).unwrap().unwrap();
        assert_eq!(m.func(), Some("release"));
    }

    #[test]
    fn rejects_oversized_frame_before_allocating() {
        let len = (MAX_FRAME_SIZE as u32 + 1).to_le_bytes();
        let mut raw = vec![len[0] ^ len[1] ^ len[2] ^ len[3]];
        raw.extend_from_slice(&len);
        let err = decode(&mut io::Cursor::new(raw)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn rejects_bad_checksum() {
        let mut m = Message::new();
        m.put("func", "release");
        let mut bytes = encode(&m);
        bytes[0] ^= 0xff;
        let err = decode(&mut io::Cursor::new(bytes)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}

//! Clean-room wire framing, written independently for the client.
//!
//! Observed on the wire: a packet is
//!
//! ```text
//! [ checksum: u8 ][ length: u32 little-endian ][ payload ]
//! ```
//!
//! where the checksum is the XOR of the four length bytes. The payload is a
//! sequence of records:
//!
//! ```text
//! key \0   value_len: u32 LE   value   \0
//! ```
//!
//! An empty key carries a positional argument. There is no record count;
//! records are consumed until the payload ends.

use std::io::{self, Read};

/// Refuse absurd frames before allocating from a possibly hostile peer.
pub const MAX_FRAME_SIZE: usize = 256 * 1024 * 1024;

/// One RPC message: ordered key/value pairs. Empty keys are positional args.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    pub fields: Vec<(Vec<u8>, Vec<u8>)>,
}

impl Message {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(&mut self, key: impl Into<Vec<u8>>, value: impl Into<Vec<u8>>) -> &mut Self {
        self.fields.push((key.into(), value.into()));
        self
    }

    pub fn get(&self, key: &[u8]) -> Option<&[u8]> {
        self.fields
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_slice())
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key.as_bytes())
            .and_then(|v| std::str::from_utf8(v).ok())
    }

    pub fn func(&self) -> Option<&str> {
        self.get_str("func")
    }

    /// Positional arguments in order.
    #[allow(dead_code)]
    pub fn args(&self) -> Vec<&[u8]> {
        self.fields
            .iter()
            .filter(|(k, _)| k.is_empty())
            .map(|(_, v)| v.as_slice())
            .collect()
    }
}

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

/// Read one packet. `Ok(None)` means a clean end of stream.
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
    if bytes[0] ^ bytes[1] ^ bytes[2] ^ bytes[3] != header[0] {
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

fn parse_body(body: &[u8]) -> Message {
    let mut msg = Message::new();
    let mut i = 0usize;
    while i < body.len() {
        let Some(nul) = body[i..].iter().position(|&b| b == 0) else {
            break;
        };
        let key = body[i..i + nul].to_vec();
        i += nul + 1;

        if i + 4 > body.len() {
            break;
        }
        let vlen = u32::from_le_bytes([body[i], body[i + 1], body[i + 2], body[i + 3]]) as usize;
        i += 4;
        if i + vlen > body.len() {
            break;
        }
        let value = body[i..i + vlen].to_vec();
        i += vlen + 1;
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
        m.put("func", "user-files").put("", "//depot/...");
        let bytes = encode(&m);
        let len = u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]) as usize;
        assert_eq!(bytes.len(), len + 5);
        assert_eq!(decode(&mut io::Cursor::new(bytes)).unwrap().unwrap(), m);
    }

    #[test]
    fn rejects_bad_checksum() {
        let mut m = Message::new();
        m.put("func", "release");
        let mut bytes = encode(&m);
        bytes[0] ^= 0xff;
        assert!(decode(&mut io::Cursor::new(bytes)).is_err());
    }

    #[test]
    fn rejects_oversized_frame() {
        let len = (MAX_FRAME_SIZE as u32 + 1).to_le_bytes();
        let mut raw = vec![len[0] ^ len[1] ^ len[2] ^ len[3]];
        raw.extend_from_slice(&len);
        assert_eq!(
            decode(&mut io::Cursor::new(raw)).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

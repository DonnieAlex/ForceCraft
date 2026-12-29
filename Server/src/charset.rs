//! Bounded text-body character-set conversion for one connection.
//!
//! Stored text is always UTF-8. The negotiated wire marker names the encoding
//! of text bodies on a connection: `1` is UTF-8 and `2` is ISO-8859-1. The
//! supported set is deliberately small: ISO-8859-1 maps every byte to one
//! Unicode scalar in U+0000..U+00FF and back, so no replacement policy and no
//! large table are needed.

use std::fmt;

/// Marker accepted for UTF-8. Absent and `0` mean the same default.
pub const UTF8_MARKER: &str = "1";
/// Marker accepted for ISO-8859-1.
pub const ISO8859_1_MARKER: &str = "2";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charset {
    Utf8,
    Iso8859_1,
}

impl Charset {
    pub const fn marker(self) -> &'static str {
        match self {
            Self::Utf8 => UTF8_MARKER,
            Self::Iso8859_1 => ISO8859_1_MARKER,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Iso8859_1 => "iso8859-1",
        }
    }

    pub const fn is_utf8(self) -> bool {
        matches!(self, Self::Utf8)
    }

    /// Parse the numeric wire marker. Unknown values are refused rather than
    /// silently treated as UTF-8, so the marker stays truthful.
    pub fn from_marker(value: Option<&str>) -> Result<Self, String> {
        match value.map(str::trim) {
            None | Some("") | Some("0") | Some("1") => Ok(Self::Utf8),
            Some("2") => Ok(Self::Iso8859_1),
            Some(other) => Err(format!(
                "Unsupported wire character-set marker '{other}': this server converts \
                 text bodies only for charset=1 (UTF-8) and charset=2 (ISO-8859-1)."
            )),
        }
    }

    /// Parse a user-facing character-set name.
    pub fn from_name(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "utf8" | "utf-8" => Some(Self::Utf8),
            "iso8859-1" | "iso-8859-1" | "latin1" | "latin-1" => Some(Self::Iso8859_1),
            _ => None,
        }
    }

    /// Convert stored UTF-8 bytes to the connection encoding. The UTF-8 path
    /// returns the bytes unchanged, including malformed text, to keep the
    /// default path byte-identical.
    pub fn encode_utf8(self, bytes: &[u8]) -> Result<Vec<u8>, CharsetError> {
        let mut encoder = Encoder::new(self);
        let mut out = Vec::new();
        encoder.push(bytes, &mut out)?;
        encoder.finish(&mut out)?;
        Ok(out)
    }

    /// Convert wire bytes in this character set to stored UTF-8. ISO-8859-1 is
    /// total on bytes, so every byte maps to U+0000..U+00FF without loss.
    pub fn decode_to_utf8(self, bytes: &[u8]) -> Result<Vec<u8>, CharsetError> {
        match self {
            Self::Utf8 => Ok(bytes.to_vec()),
            Self::Iso8859_1 => Ok(latin1_to_utf8(bytes)),
        }
    }
}

impl fmt::Display for Charset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Incremental UTF-8 to wire-encoding converter. Chunk boundaries may split a
/// UTF-8 sequence; `pending` carries the partial sequence into the next push.
pub struct Encoder {
    charset: Charset,
    pending: Vec<u8>,
    pending_offset: usize,
}

impl Encoder {
    pub fn new(charset: Charset) -> Self {
        Self {
            charset,
            pending: Vec::new(),
            pending_offset: 0,
        }
    }

    pub fn push(&mut self, input: &[u8], out: &mut Vec<u8>) -> Result<(), CharsetError> {
        if self.charset.is_utf8() {
            out.extend_from_slice(input);
            return Ok(());
        }
        let combined = if self.pending.is_empty() {
            input.to_vec()
        } else {
            let mut combined = Vec::with_capacity(self.pending.len() + input.len());
            combined.extend_from_slice(&self.pending);
            combined.extend_from_slice(input);
            combined
        };
        let base = self.pending_offset;
        let index = 0usize;
        self.pending.clear();
        loop {
            if index == combined.len() {
                self.pending_offset = base + combined.len();
                return Ok(());
            }
            let slice = &combined[index..];
            match std::str::from_utf8(slice) {
                Ok(text) => {
                    for (relative, ch) in text.char_indices() {
                        let code = ch as u32;
                        if code > 0xFF {
                            return Err(CharsetError::Unrepresentable {
                                charset: self.charset,
                                character: ch,
                                offset: base + index + relative,
                            });
                        }
                        out.push(code as u8);
                    }
                    self.pending_offset = base + combined.len();
                    return Ok(());
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    if valid > 0 {
                        let text = std::str::from_utf8(&slice[..valid])
                            .expect("from_utf8 reported a valid prefix");
                        for (relative, ch) in text.char_indices() {
                            let code = ch as u32;
                            if code > 0xFF {
                                return Err(CharsetError::Unrepresentable {
                                    charset: self.charset,
                                    character: ch,
                                    offset: base + index + relative,
                                });
                            }
                            out.push(code as u8);
                        }
                    }
                    match error.error_len() {
                        Some(_) => {
                            return Err(CharsetError::InvalidUtf8 {
                                charset: self.charset,
                                offset: base + index + valid,
                            });
                        }
                        None => {
                            let keep = slice[valid..].to_vec();
                            self.pending_offset = base + index + valid;
                            self.pending = keep;
                            return Ok(());
                        }
                    }
                }
            }
        }
    }

    pub fn finish(&mut self, out: &mut Vec<u8>) -> Result<(), CharsetError> {
        if !self.pending.is_empty() {
            let offset = self.pending_offset;
            self.pending.clear();
            return Err(CharsetError::InvalidUtf8 {
                charset: self.charset,
                offset,
            });
        }
        let _ = out;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CharsetError {
    InvalidUtf8 { charset: Charset, offset: usize },
    Unrepresentable {
        charset: Charset,
        character: char,
        offset: usize,
    },
}

impl fmt::Display for CharsetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUtf8 { charset, offset } => write!(
                f,
                "cannot convert text body to {charset}: stored text is not valid UTF-8 at byte {offset}"
            ),
            Self::Unrepresentable {
                charset,
                character,
                offset,
            } => write!(
                f,
                "cannot convert text body to {charset}: character U+{:04X} at byte {offset} is not representable",
                *character as u32
            ),
        }
    }
}

impl std::error::Error for CharsetError {}

fn latin1_to_utf8(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + bytes.len() / 8);
    for &byte in bytes {
        if byte < 0x80 {
            out.push(byte);
        } else {
            out.push(0xC0 | (byte >> 6));
            out.push(0x80 | (byte & 0x3F));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_are_bounded_and_unknown_values_are_refused() {
        assert_eq!(Charset::from_marker(None), Ok(Charset::Utf8));
        assert_eq!(Charset::from_marker(Some("0")), Ok(Charset::Utf8));
        assert_eq!(Charset::from_marker(Some("1")), Ok(Charset::Utf8));
        assert_eq!(Charset::from_marker(Some("2")), Ok(Charset::Iso8859_1));
        let error = Charset::from_marker(Some("3")).unwrap_err();
        assert!(error.contains("Unsupported wire character-set marker '3'"), "{error}");
        assert!(error.contains("charset=1"), "{error}");
        assert!(error.contains("charset=2"), "{error}");
    }

    #[test]
    fn names_parse_case_insensitively_and_unknown_names_are_none() {
        for name in ["utf8", "UTF-8", " utf8 "] {
            assert_eq!(Charset::from_name(name), Some(Charset::Utf8));
        }
        for name in ["iso8859-1", "ISO-8859-1", "latin1", "Latin-1"] {
            assert_eq!(Charset::from_name(name), Some(Charset::Iso8859_1));
        }
        for name in ["cp1252", "shift_jis", "utf16"] {
            assert_eq!(Charset::from_name(name), None);
        }
    }

    #[test]
    fn utf8_path_is_byte_identical_even_for_non_utf8_bytes() {
        let raw = b"caf\xe9\xff\x00";
        assert_eq!(Charset::Utf8.encode_utf8(raw).unwrap(), raw);
        assert_eq!(Charset::Utf8.decode_to_utf8(raw).unwrap(), raw);
    }

    #[test]
    fn iso8859_1_round_trips_every_byte() {
        let all: Vec<u8> = (0u8..=255).collect();
        let stored = Charset::Iso8859_1.decode_to_utf8(&all).unwrap();
        assert_eq!(Charset::Iso8859_1.encode_utf8(&stored).unwrap(), all);
        assert_eq!(
            Charset::Iso8859_1
                .encode_utf8("caf\u{e9}".as_bytes())
                .unwrap(),
            b"caf\xe9".to_vec()
        );
        assert_eq!(
            Charset::Iso8859_1.decode_to_utf8(b"caf\xe9").unwrap(),
            "caf\u{e9}".as_bytes()
        );
    }

    #[test]
    fn unmappable_character_is_refused_with_position() {
        let input = "a\u{20ac}b".as_bytes();
        let error = Charset::Iso8859_1.encode_utf8(input).unwrap_err();
        match error {
            CharsetError::Unrepresentable {
                charset,
                character,
                offset,
            } => {
                assert_eq!(charset, Charset::Iso8859_1);
                assert_eq!(character, '\u{20ac}');
                assert_eq!(offset, 1);
            }
            other => panic!("unexpected error: {other}"),
        }
        let text = Charset::Iso8859_1.encode_utf8(input).unwrap_err().to_string();
        assert!(text.contains("iso8859-1"), "{text}");
        assert!(text.contains("U+20AC"), "{text}");
        assert!(!text.contains('\u{FFFD}'), "{text}");
    }

    #[test]
    fn invalid_utf8_is_refused_in_iso_mode() {
        let error = Charset::Iso8859_1.encode_utf8(b"ok\xff!").unwrap_err();
        assert!(matches!(
            error,
            CharsetError::InvalidUtf8 {
                charset: Charset::Iso8859_1,
                offset: 2
            }
        ));
    }

    #[test]
    fn streaming_encoder_carries_split_sequences() {
        let mut encoder = Encoder::new(Charset::Iso8859_1);
        let input = "a\u{e9}\u{ff}b".as_bytes();
        let mut out = Vec::new();
        for chunk in input.chunks(1) {
            encoder.push(chunk, &mut out).unwrap();
        }
        encoder.finish(&mut out).unwrap();
        assert_eq!(out, vec![b'a', 0xE9, 0xFF, b'b']);
    }
}

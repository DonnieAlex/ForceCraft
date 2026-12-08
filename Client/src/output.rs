//! Machine-readable output formats for the `fcc` command-line client.
//!
//! The formats deliberately keep one record per output unit so a reader can
//! process stdout and stderr without a parser that understands the wire
//! protocol. JSON records use one object per line; tagged records use
//! `field value` lines and a blank line between records; marshalled records use
//! the small Python `marshal` subset that scripts already consume.
//!
//! Field values are strings, including numeric fields, because the wire records
//! carry their text form. This keeps a value such as `#3` or `change 12`
//! unchanged while still giving consumers stable names.

use serde_json::{Map, Value};
use std::fmt::Write as _;
use std::io::{self, Write};

/// Selected representation for command output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// Original line-oriented text. The default and byte-stable path.
    #[default]
    Human,
    /// One JSON object per line (`-Mj`).
    Json,
    /// `field value` lines and a blank separator (`-z`).
    Tagged,
    /// Python-compatible `marshal` dictionaries (`-G`).
    Marshalled,
}

/// Global output controls that do not change command execution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutputOptions {
    pub format: Format,
    /// Prefix each human output line with its message type (`-s`).
    pub message_tags: bool,
    /// Write transfer progress to stderr (`-I`).
    pub progress: bool,
}

impl OutputOptions {
    pub fn is_machine(self) -> bool {
        self.format != Format::Human
    }
}

/// One output unit. Field order is preserved for tagged and marshalled output;
/// JSON sorts the keys for a stable representation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Record {
    fields: Vec<(String, String)>,
}

impl Record {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn field(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.fields.push((name.into(), value.into()));
        self
    }

    pub fn push(&mut self, name: impl Into<String>, value: impl Into<String>) {
        self.fields.push((name.into(), value.into()));
    }

    /// Test-only accessor: production callers render records through [`render`]
    /// or [`write_record`] instead of inspecting the field list.
    #[cfg(test)]
    pub fn fields(&self) -> &[(String, String)] {
        &self.fields
    }

    /// A record for one raw output frame. Valid UTF-8 stays readable; other
    /// bytes are base64 so the record remains valid text in every format.
    pub fn data(data: &[u8]) -> Self {
        match std::str::from_utf8(data) {
            Ok(text) => Self::new()
                .field("recordType", "data")
                .field("encoding", "utf8")
                .field("data", text),
            Err(_) => Self::new()
                .field("recordType", "data")
                .field("encoding", "base64")
                .field("data", base64(data)),
        }
    }

    pub fn spec(spec: &str) -> Self {
        Self::new()
            .field("recordType", "spec")
            .field("spec", spec)
    }

    pub fn error(message: &str) -> Self {
        Self::new()
            .field("recordType", "error")
            .field("severity", "error")
            .field("error", message)
    }

    pub fn warning(message: &str) -> Self {
        Self::new()
            .field("recordType", "warning")
            .field("severity", "warning")
            .field("warning", message)
    }
}

/// Render one record, including its trailing newline (and, for tagged output,
/// the blank line that separates records).
pub fn render(format: Format, record: &Record) -> Vec<u8> {
    match format {
        Format::Json => render_json(record).into_bytes(),
        Format::Tagged => render_tagged(record).into_bytes(),
        Format::Marshalled => render_marshalled(record),
        Format::Human => Vec::new(),
    }
}

fn render_json(record: &Record) -> String {
    let mut object = Map::new();
    for (name, value) in &record.fields {
        object.insert(name.clone(), Value::String(value.clone()));
    }
    let mut line = serde_json::to_string(&Value::Object(object))
        .expect("serializing string fields cannot fail");
    line.push('\n');
    line
}

fn render_tagged(record: &Record) -> String {
    let mut out = String::new();
    for (name, value) in &record.fields {
        let _ = writeln!(out, "{name} {}", escape_tag(value));
    }
    out.push('\n');
    out
}

/// Make one line-oriented value safe for a terminal. Newline and tab keep their
/// layout role; every other Unicode control character is written as a visible
/// escape so an ESC/OSC sequence in server text cannot reach the terminal.
pub fn sanitize_terminal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '\n' || ch == '\t' {
            out.push(ch);
        } else if ch.is_control() {
            let value = ch as u32;
            if value <= 0xff {
                let _ = write!(out, "\\x{value:02x}");
            } else {
                let _ = write!(out, "\\u{{{value:04x}}}");
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn escape_tag(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            other if other.is_control() => {
                let value = other as u32;
                if value <= 0xff {
                    let _ = write!(out, "\\x{value:02x}");
                } else {
                    let _ = write!(out, "\\u{{{value:04x}}}");
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Marshal version 2 dictionaries with string values. Python's
/// `marshal.load` reads this subset; each record is self-delimiting, so a
/// stream of records can be read with repeated loads until EOF.
fn render_marshalled(record: &Record) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(b'{');
    for (name, value) in &record.fields {
        marshal_string(&mut out, name);
        marshal_string(&mut out, value);
    }
    out.push(b'0');
    out
}

fn marshal_string(out: &mut Vec<u8>, value: &str) {
    out.push(b'u');
    out.extend_from_slice(&(value.len() as u32).to_le_bytes());
    out.extend_from_slice(value.as_bytes());
}

/// Standard base64 with padding, used only for non-UTF-8 payload records.
pub fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((triple >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Write one rendered record to a sink. Callers choose stdout for data and
/// stderr for error records, so the two streams stay independently parsable.
pub fn write_record(out: &mut impl Write, format: Format, record: &Record) -> io::Result<()> {
    out.write_all(&render(format, record))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_records_are_one_valid_object_per_line() {
        let record = Record::new()
            .field("recordType", "data")
            .field("data", "first\nsecond")
            .field("path", "//depot/a.txt");
        let rendered = String::from_utf8(render(Format::Json, &record)).unwrap();
        assert_eq!(rendered.lines().count(), 1);
        let parsed: Value = serde_json::from_str(rendered.trim_end()).unwrap();
        assert_eq!(parsed["data"], "first\nsecond");
        assert_eq!(parsed["path"], "//depot/a.txt");
    }

    #[test]
    fn tagged_records_use_field_value_lines_and_a_blank_separator() {
        let record = Record::new()
            .field("depotFile", "//depot/a.txt")
            .field("description", "two\nlines");
        assert_eq!(
            String::from_utf8(render(Format::Tagged, &record)).unwrap(),
            "depotFile //depot/a.txt\ndescription two\\nlines\n\n"
        );
    }

    #[test]
    fn terminal_text_does_not_relay_escape_sequences() {
        let text = "safe\x1b]0;owned\x07\ttab\nnext\r";
        assert_eq!(
            sanitize_terminal(text),
            "safe\\x1b]0;owned\\x07\ttab\nnext\\x0d"
        );
        let record = Record::new().field("log", "line\x1b[2J");
        assert_eq!(
            String::from_utf8(render(Format::Tagged, &record)).unwrap(),
            "log line\\x1b[2J\n\n"
        );
        // JSON already escapes control characters and keeps one record per line.
        let rendered = String::from_utf8(render(Format::Json, &record)).unwrap();
        assert!(rendered.contains("\\u001b"), "{rendered}");
    }

    #[test]
    fn marshalled_records_match_pythons_version_two_layout() {
        let record = Record::new()
            .field("depotFile", "//depot/a.txt")
            .field("rev", "#1");
        assert_eq!(
            render(Format::Marshalled, &record),
            b"{\x75\x09\x00\x00\x00depotFile\x75\x0d\x00\x00\x00//depot/a.txt\x75\x03\x00\x00\x00rev\x75\x02\x00\x00\x00#10".to_vec()
        );
    }

    #[test]
    fn binary_data_is_base64_in_text_records() {
        let record = Record::data(&[0xff, 0x00, 0x01]);
        assert_eq!(record.fields()[1].1, "base64");
        assert_eq!(record.fields()[2].1, "/wAB");
    }

    #[test]
    fn base64_pads_the_final_group() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
    }
}

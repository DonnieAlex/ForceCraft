//! Bounded character-set names shared by the client entry points.
//!
//! The supported wire markers match the server convention: `1` is UTF-8 and
//! `2` is ISO-8859-1. Names outside this set are refused before connecting.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Charset {
    #[default]
    Utf8,
    Iso8859_1,
}

impl Charset {
    /// Numeric marker written in command frames.
    pub const fn marker(self) -> &'static str {
        match self {
            Self::Utf8 => "1",
            Self::Iso8859_1 => "2",
        }
    }

    /// Canonical lower-case name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Iso8859_1 => "iso8859-1",
        }
    }

    /// Display label for status text.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Iso8859_1 => "ISO-8859-1",
        }
    }

    /// Parse one supported spelling, case-insensitively.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "utf8" | "utf-8" => Some(Self::Utf8),
            "iso8859-1" | "iso-8859-1" | "latin1" | "latin-1" => Some(Self::Iso8859_1),
            _ => None,
        }
    }

    pub const fn is_utf8(self) -> bool {
        matches!(self, Self::Utf8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_names_and_markers_are_fixed() {
        assert_eq!(Charset::default(), Charset::Utf8);
        assert_eq!(Charset::Utf8.marker(), "1");
        assert_eq!(Charset::Iso8859_1.marker(), "2");
        for name in ["utf8", "UTF-8", " utf-8 "] {
            assert_eq!(Charset::parse(name), Some(Charset::Utf8));
        }
        for name in ["iso8859-1", "ISO-8859-1", "latin1", "Latin-1"] {
            assert_eq!(Charset::parse(name), Some(Charset::Iso8859_1));
        }
        for name in ["cp1252", "shift_jis", "utf-16", ""] {
            assert_eq!(Charset::parse(name), None);
        }
    }
}

//! Depot record parsing helpers shared across ForceCraft front ends.
//!
//! These parsers operate on the tagged text lines emitted by the client core
//! (such as `fstat` field lines) without depending on any GUI toolkit.

/// Fields requested for GUI property and submit checks. `fileSize` and `digest`
/// are server extensions, so they must be asked for explicitly; the default
/// `fstat` field set stays reference-compatible.
pub const FSTAT_FIELDS: &str = "depotFile,clientFile,isMapped,headAction,headType,headTime,headRev,headChange,headModTime,haveRev,fileSize,digest,otherOpen,otherLock,action,change,type,actionOwner,workRev,ourLock,attr-*,openattr-*";

/// Parse one `fstat` field line (the client prints `... key value`).
pub fn parse_fstat_field(line: &str) -> Option<(String, String)> {
    let rest = line.trim().strip_prefix("... ")?;
    let (key, value) = rest.split_once(' ').unwrap_or((rest, ""));
    Some((key.trim().to_string(), value.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_fstat_key_value_lines() {
        assert_eq!(
            parse_fstat_field("... depotFile //depot/main/a.txt"),
            Some(("depotFile".to_string(), "//depot/main/a.txt".to_string()))
        );
        assert_eq!(
            parse_fstat_field("... headRev 4"),
            Some(("headRev".to_string(), "4".to_string()))
        );
        assert_eq!(
            parse_fstat_field("... attr-thumb 89504e47"),
            Some(("attr-thumb".to_string(), "89504e47".to_string()))
        );
        assert_eq!(
            parse_fstat_field("... openattr-review passed"),
            Some(("openattr-review".to_string(), "passed".to_string()))
        );
    }

    #[test]
    fn preserves_spaces_inside_values_and_trims_edges() {
        assert_eq!(
            parse_fstat_field("... clientFile /ws/My Dir/hello world.txt"),
            Some((
                "clientFile".to_string(),
                "/ws/My Dir/hello world.txt".to_string()
            ))
        );
        assert_eq!(
            parse_fstat_field("  ... headType   text+x  \n"),
            Some(("headType".to_string(), "text+x".to_string()))
        );
        assert_eq!(
            parse_fstat_field("...  value"),
            Some((String::new(), "value".to_string()))
        );
    }

    #[test]
    fn parses_presence_only_fields_with_empty_value() {
        assert_eq!(
            parse_fstat_field("... isMapped "),
            Some(("isMapped".to_string(), String::new()))
        );
        assert_eq!(
            parse_fstat_field("... ourLock"),
            Some(("ourLock".to_string(), String::new()))
        );
    }

    #[test]
    fn rejects_non_fstat_and_blank_lines() {
        for line in [
            "",
            "   ",
            "...",
            "... ",
            "...depotFile //depot/a.txt",
            ".. depotFile //depot/a.txt",
            "//depot/a.txt#1 - add change 1 (text)",
        ] {
            assert_eq!(
                parse_fstat_field(line),
                None,
                "expected None for {line:?}"
            );
        }
    }

    #[test]
    fn fstat_fields_include_core_and_extension_keys() {
        let fields: Vec<&str> = FSTAT_FIELDS.split(',').collect();
        for required in [
            "depotFile",
            "clientFile",
            "headRev",
            "haveRev",
            "fileSize",
            "digest",
            "attr-*",
            "openattr-*",
        ] {
            assert!(
                fields.contains(&required),
                "FSTAT_FIELDS missing {required}"
            );
        }
    }
}

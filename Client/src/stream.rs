//! Stream-form helpers shared by the terminal and desktop clients.
//!
//! A stream's identity is its depot path. The server keeps every stream in a
//! depot at the depot's configured depth, and a child must sit at the same
//! depth as its parent. Both clients therefore derive the short `Name` field
//! and the proposed child target from that path instead of inventing their own
//! layout.

/// Last component of a stream path, used for the identity `Name` field.
pub fn short_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

/// Proposed target for a new child of `parent`.
///
/// Appending a component to the parent path would place the child one level
/// below its parent, which the server refuses because parent and child must
/// have the same depth. Replacing the final component keeps the candidate at
/// the parent's depth and unique enough to edit before saving.
pub fn child_candidate(parent: &str) -> Option<String> {
    let parent = parent.trim().trim_end_matches('/');
    let (base, _) = parent.rsplit_once('/')?;
    if !base.starts_with("//") || base.trim_start_matches("//").is_empty() {
        return None;
    }
    Some(format!("{base}/newstream"))
}

/// Fields prefilled after a child-stream template arrives. The terminal path
/// asks the server for the same target with `-t development -P <parent>`; the
/// desktop editor applies these presets because it reuses one template flow.
pub fn child_presets(parent: &str, target: &str) -> [(&'static str, String); 3] {
    [
        ("Parent", parent.trim().to_string()),
        ("Type", "development".to_string()),
        ("Name", short_name(target).to_string()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_candidate_stays_at_the_parent_depth() {
        assert_eq!(
            child_candidate("//streams/dev").as_deref(),
            Some("//streams/newstream")
        );
        assert_eq!(
            child_candidate("//proj/1/main").as_deref(),
            Some("//proj/1/newstream")
        );
        assert_eq!(child_candidate("//streams"), None);
        assert_eq!(child_candidate("not-a-stream"), None);
    }

    #[test]
    fn child_presets_name_the_target_and_keep_the_parent() {
        let presets = child_presets("//streams/dev", "//streams/livechild");
        assert_eq!(presets[0].0, "Parent");
        assert_eq!(presets[0].1, "//streams/dev");
        assert_eq!(presets[1], ("Type", "development".to_string()));
        assert_eq!(presets[2], ("Name", "livechild".to_string()));
    }
}

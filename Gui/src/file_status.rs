//! File status model and overlay icon names.
//!
//! This module is intentionally dependency-free (`std` only) so the pure status
//! logic can be unit-tested without pulling in the GUI stack. The returned icon
//! names correspond to SVGs in `assets/icons/` and are meant to be passed to the
//! GUI's `icon_image`/`icon_button` helpers.

/// Per-file state shown in depot, workspace and pending views.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileStatus {
    /// No known base revision and no pending action.
    Untracked,
    /// Base revision matches the latest revision and there is no pending action.
    Current,
    /// A base revision exists but is not the latest revision.
    NotLatest,
    /// A base revision is checked out (or has an edit/open pending action).
    CheckedOut,
    /// A pending "add" action is scheduled.
    MarkedAdd,
    /// A pending "delete" action is scheduled.
    MarkedDelete,
}

/// Icon stem for the status overlay, or `None` when no overlay is drawn.
///
/// The returned name is the SVG file stem in `assets/icons/` (without `.svg`).
pub fn overlay_icon(status: FileStatus) -> Option<&'static str> {
    match status {
        FileStatus::Untracked => None,
        FileStatus::Current => Some("status_current"),
        FileStatus::NotLatest => Some("status_not_latest"),
        FileStatus::CheckedOut => Some("status_checked_out"),
        FileStatus::MarkedAdd => Some("status_add"),
        FileStatus::MarkedDelete => Some("status_delete"),
    }
}

/// Combine a base file state with an optional pending action and freshness flag.
///
/// Pending actions take precedence over the base state. `"add"` and `"delete"`
/// map to their respective marks; any other action (`"edit"`, `"open"`, ...)
/// means the file is checked out. Without a pending action, a missing base
/// state is untracked, a non-current base is not latest, and everything else is
/// current.
pub fn combine(base: Option<FileStatus>, pending_action: Option<&str>, current: bool) -> FileStatus {
    match pending_action {
        Some("add") => FileStatus::MarkedAdd,
        Some("delete") => FileStatus::MarkedDelete,
        Some(_) => FileStatus::CheckedOut,
        None => match base {
            None => FileStatus::Untracked,
            Some(_) if !current => FileStatus::NotLatest,
            Some(_) => FileStatus::Current,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_add_marks_add() {
        assert_eq!(
            combine(Some(FileStatus::Current), Some("add"), true),
            FileStatus::MarkedAdd
        );
        assert_eq!(combine(None, Some("add"), false), FileStatus::MarkedAdd);
    }

    #[test]
    fn pending_delete_marks_delete() {
        assert_eq!(
            combine(Some(FileStatus::Current), Some("delete"), true),
            FileStatus::MarkedDelete
        );
        assert_eq!(
            combine(None, Some("delete"), false),
            FileStatus::MarkedDelete
        );
    }

    #[test]
    fn other_pending_action_is_checked_out() {
        for action in ["edit", "open", "integrate", ""] {
            assert_eq!(
                combine(Some(FileStatus::Current), Some(action), true),
                FileStatus::CheckedOut,
                "action {action:?} should be checked out"
            );
        }
        assert_eq!(combine(None, Some("edit"), true), FileStatus::CheckedOut);
    }

    #[test]
    fn pending_action_overrides_base_and_freshness() {
        assert_eq!(
            combine(Some(FileStatus::NotLatest), Some("add"), false),
            FileStatus::MarkedAdd
        );
        assert_eq!(
            combine(Some(FileStatus::CheckedOut), Some("delete"), false),
            FileStatus::MarkedDelete
        );
        assert_eq!(
            combine(Some(FileStatus::MarkedAdd), Some("edit"), true),
            FileStatus::CheckedOut
        );
    }

    #[test]
    fn no_pending_and_no_base_is_untracked() {
        assert_eq!(combine(None, None, true), FileStatus::Untracked);
        assert_eq!(combine(None, None, false), FileStatus::Untracked);
    }

    #[test]
    fn no_pending_stale_base_is_not_latest() {
        assert_eq!(
            combine(Some(FileStatus::Current), None, false),
            FileStatus::NotLatest
        );
        assert_eq!(
            combine(Some(FileStatus::NotLatest), None, false),
            FileStatus::NotLatest
        );
    }

    #[test]
    fn no_pending_fresh_base_is_current() {
        assert_eq!(
            combine(Some(FileStatus::Current), None, true),
            FileStatus::Current
        );
        assert_eq!(
            combine(Some(FileStatus::NotLatest), None, true),
            FileStatus::Current
        );
        assert_eq!(
            combine(Some(FileStatus::Untracked), None, true),
            FileStatus::Current
        );
    }

    #[test]
    fn overlay_icon_mapping() {
        assert_eq!(overlay_icon(FileStatus::Untracked), None);
        assert_eq!(overlay_icon(FileStatus::Current), Some("status_current"));
        assert_eq!(
            overlay_icon(FileStatus::NotLatest),
            Some("status_not_latest")
        );
        assert_eq!(
            overlay_icon(FileStatus::CheckedOut),
            Some("status_checked_out")
        );
        assert_eq!(overlay_icon(FileStatus::MarkedAdd), Some("status_add"));
        assert_eq!(
            overlay_icon(FileStatus::MarkedDelete),
            Some("status_delete")
        );
    }

    #[test]
    fn status_is_copy_and_comparable() {
        let status = FileStatus::NotLatest;
        let copy = status;
        assert_eq!(status, copy);
        assert_ne!(FileStatus::MarkedAdd, FileStatus::MarkedDelete);
    }
}

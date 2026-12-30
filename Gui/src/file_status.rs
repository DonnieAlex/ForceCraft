//! Overlay icon names for file status values.
//!
//! The pure status model (`FileStatus` and `combine`) lives in
//! `forcecraft_client::file_status`. The returned icon names correspond to SVGs
//! in `assets/icons/` and are meant to be passed to the GUI's
//! `icon_image`/`icon_button` helpers.

use forcecraft_client::file_status::FileStatus;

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

#[cfg(test)]
mod tests {
    use super::*;
    use forcecraft_client::file_status::combine;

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
    fn overlay_icon_follows_shared_combine() {
        assert_eq!(overlay_icon(combine(None, None, true)), None);
        assert_eq!(
            overlay_icon(combine(Some(FileStatus::Current), None, true)),
            Some("status_current")
        );
        assert_eq!(
            overlay_icon(combine(Some(FileStatus::Current), None, false)),
            Some("status_not_latest")
        );
        assert_eq!(
            overlay_icon(combine(Some(FileStatus::Current), Some("edit"), true)),
            Some("status_checked_out")
        );
        assert_eq!(
            overlay_icon(combine(None, Some("add"), false)),
            Some("status_add")
        );
        assert_eq!(
            overlay_icon(combine(Some(FileStatus::Current), Some("delete"), true)),
            Some("status_delete")
        );
    }
}

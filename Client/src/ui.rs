//! Output sink used by a client session.
//!
//! The CLI writes to stdout/stderr and prompts on the terminal; the GUI sends
//! events to its UI thread. Keeping this abstraction in the core means both
//! front ends share exactly the same protocol, transfer, and ticket logic.

/// A destination for session output and password prompts.
pub trait Ui {
    /// One informational or error line, already rendered.
    fn line(&mut self, text: &str, error: bool);

    /// Raw output bytes (file content, diffs, command output streams).
    fn text(&mut self, data: &[u8]);

    /// Raw bytes for an error record. Machine formats use this to keep stderr
    /// independently parsable instead of wrapping a record in a text line.
    fn error_text(&mut self, data: &[u8]) {
        let text = String::from_utf8_lossy(data);
        self.line(text.trim_end_matches('\n'), true);
    }

    /// A warning line. It uses stderr like an error but keeps its own message
    /// type when the CLI tags output.
    fn warning(&mut self, text: &str) {
        self.line(text, true);
    }

    /// Verbose protocol trace (stderr in the CLI).
    fn debug(&mut self, text: &str);

    /// Read a password for a server prompt.
    fn password(&mut self, prompt: &str) -> Result<String, String>;
}

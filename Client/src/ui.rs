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

    /// Verbose protocol trace (stderr in the CLI).
    fn debug(&mut self, text: &str);

    /// Read a password for a server prompt.
    fn password(&mut self, prompt: &str) -> Result<String, String>;
}

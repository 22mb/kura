use std::fs::File;
use std::io::{self, Write};
use std::os::fd::{AsFd, OwnedFd};

use rustix::io::dup;
use rustix::stdio::dup2_stdout;

/// `ratatui`'s inline viewport queries cursor position via `io::stdout()`,
/// which would leak terminal escape sequences into shell command substitution
/// unless fd 1 points at `/dev/tty` for the duration of the UI.
pub struct StdoutGuard {
    saved: OwnedFd,
}

impl StdoutGuard {
    pub fn redirect_to(tty: &File) -> Result<Self, String> {
        let _ = io::stdout().flush();
        let saved = dup(io::stdout().as_fd()).map_err(|e| format!("failed to dup stdout: {e}"))?;
        dup2_stdout(tty).map_err(|e| format!("failed to redirect stdout to terminal: {e}"))?;
        Ok(Self { saved })
    }
}

impl Drop for StdoutGuard {
    fn drop(&mut self) {
        let _ = io::stdout().flush();
        let _ = dup2_stdout(&self.saved);
    }
}

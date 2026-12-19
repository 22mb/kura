use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::spec::Target;

/// `create` is meant for brand-new repositories; reusing an existing
/// directory would silently mask typos.
pub fn run(root: &Path, target: &Target) -> Result<PathBuf, String> {
    let mut dest = root.join(&target.host);
    for part in &target.path {
        dest.push(part);
    }

    if dest.exists() {
        return Err(format!("destination already exists: {}", dest.display()));
    }

    fs::create_dir_all(&dest)
        .map_err(|e| format!("failed to create directory {}: {e}", dest.display()))?;

    // Stdout must contain only the created path for shell command substitution.
    let status = Command::new("git")
        .arg("init")
        .arg("--quiet")
        .arg(&dest)
        .status()
        .map_err(|e| format!("failed to invoke git init: {e}"))?;

    if !status.success() {
        // Leaving the empty directory behind would block retries at the existence check.
        let _ = fs::remove_dir_all(&dest);
        return Err(format!(
            "git init exited with status {}",
            status.code().unwrap_or(-1)
        ));
    }
    Ok(dest)
}

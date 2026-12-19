use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::scan::is_repository;
use crate::spec::Target;

pub fn run(root: &Path, target: &Target) -> Result<PathBuf, String> {
    let mut dest = root.join(&target.host);
    for part in &target.path {
        dest.push(part);
    }

    // `git clone` fails on an existing directory, and `get` must be idempotent.
    if is_repository(&dest) {
        return Ok(dest);
    }
    if dest.exists() {
        return Err(format!(
            "path exists and is not a git repository: {}",
            dest.display()
        ));
    }

    let parent = dest
        .parent()
        .ok_or_else(|| format!("destination has no parent directory: {}", dest.display()))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("failed to create directory {}: {e}", parent.display()))?;

    // HTTPS lets git's credential helper handle authentication without
    // requiring kura-specific SSH or protocol configuration.
    let status = Command::new("git")
        .arg("clone")
        .arg(target.https_url())
        .arg(&dest)
        .status();

    match status {
        Ok(status) if status.success() => Ok(dest),
        Ok(status) => Err(format!(
            "git clone exited with status {}",
            status.code().unwrap_or(-1)
        )),
        Err(e) => Err(format!("failed to invoke git clone: {e}")),
    }
}

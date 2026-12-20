use std::path::Path;
use std::process::Command;

pub fn run(repo: &Path, args: &[&str]) -> Result<String, String> {
    // Taking the index lock would make a concurrent git command in the same
    // repository fail.
    let out = Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|e| format!("failed to invoke git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

pub struct Worktree {
    pub path: String,
    pub branch: Option<String>,
    pub locked: bool,
    pub prunable: bool,
}

pub fn worktrees(repo: &Path) -> Result<Vec<Worktree>, String> {
    let out = run(repo, &["worktree", "list", "--porcelain"])?;
    Ok(out
        .split("\n\n")
        .filter_map(|block| {
            let mut lines = block.lines();
            let mut worktree = Worktree {
                path: lines.next()?.strip_prefix("worktree ")?.to_string(),
                branch: None,
                locked: false,
                prunable: false,
            };
            for line in lines {
                let (key, value) = line.split_once(' ').unwrap_or((line, ""));
                match key {
                    "branch" => worktree.branch = Some(value.to_string()),
                    "locked" => worktree.locked = true,
                    "prunable" => worktree.prunable = true,
                    _ => {}
                }
            }
            Some(worktree)
        })
        .collect())
}

pub fn uncommitted_changes(worktree: &Path) -> Result<usize, String> {
    Ok(run(worktree, &["status", "--porcelain"])?.lines().count())
}

/// Fetching would fail offline, so remote-tracking refs are trusted as of the
/// last fetch.
pub fn commits_on_no_remote(repo: &Path, revs: &[&str]) -> Result<usize, String> {
    let mut args = vec!["rev-list", "--count"];
    args.extend(revs);
    args.extend(["--not", "--remotes"]);
    run(repo, &args)?
        .trim()
        .parse()
        .map_err(|e| format!("unexpected git rev-list output: {e}"))
}

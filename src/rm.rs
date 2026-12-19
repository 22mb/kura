use std::fs;
use std::path::Path;
use std::process::Command;

use crate::scan::is_repository;
use crate::spec::Target;

pub fn run(root: &Path, target: &Target) -> Result<(), String> {
    let dest = target.dest(root);
    let name = target.rel_path();

    // Symlinked directories are ignored by `kura list`, and removing one
    // would delete only the link while leaving its target intact.
    let is_real_dir = fs::symlink_metadata(&dest).is_ok_and(|m| m.is_dir());
    if !is_real_dir || !is_repository(&dest) {
        return Err(format!("no repository at {name}"));
    }

    let unsaved = unsaved_work(&dest)?;
    if !unsaved.is_empty() {
        return Err(format!("not removing {name}: {}", unsaved.join(", ")));
    }

    fs::remove_dir_all(&dest).map_err(|e| format!("failed to remove {name}: {e}"))?;
    remove_empty_parents(root, &dest);
    Ok(())
}

/// Fetching would fail offline, so remote-tracking refs are trusted as of
/// the last fetch.
fn unsaved_work(repo: &Path) -> Result<Vec<String>, String> {
    let mut unsaved = Vec::new();

    let changes = count_lines(&git(repo, &["status", "--porcelain"])?);
    if changes > 0 {
        unsaved.push(count(changes, "uncommitted change", "uncommitted changes"));
    }

    let commits = commits_on_no_remote(repo)?;
    if commits > 0 {
        unsaved.push(count(commits, "unpushed commit", "unpushed commits"));
    }

    let stashes = count_lines(&git(repo, &["stash", "list"])?);
    if stashes > 0 {
        unsaved.push(count(stashes, "stash", "stashes"));
    }

    let worktrees = git(repo, &["worktree", "list", "--porcelain"])?
        .lines()
        .filter(|l| l.starts_with("worktree "))
        .count();
    if worktrees > 1 {
        unsaved.push(count(worktrees - 1, "other worktree", "other worktrees"));
    }

    Ok(unsaved)
}

/// A detached `HEAD` can hold commits unreachable from any branch, whereas
/// naming `HEAD` in a repository with no commits causes `git rev-list` to fail.
fn commits_on_no_remote(repo: &Path) -> Result<usize, String> {
    let has_head = git(repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok();
    let mut args = vec!["rev-list", "--count", "--branches"];
    if has_head {
        args.push("HEAD");
    }
    args.extend(["--not", "--remotes"]);
    git(repo, &args)?
        .trim()
        .parse()
        .map_err(|e| format!("unexpected git rev-list output: {e}"))
}

fn remove_empty_parents(root: &Path, removed: &Path) {
    for dir in removed.ancestors().skip(1) {
        if !dir.starts_with(root) || dir == root || fs::remove_dir(dir).is_err() {
            break;
        }
    }
}

fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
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

fn count_lines(s: &str) -> usize {
    s.lines().filter(|l| !l.is_empty()).count()
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

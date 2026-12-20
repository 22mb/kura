use std::fs;
use std::path::Path;

use crate::git;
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

fn unsaved_work(repo: &Path) -> Result<Vec<String>, String> {
    let mut unsaved = Vec::new();

    let changes = git::uncommitted_changes(repo)?;
    if changes > 0 {
        unsaved.push(count(changes, "uncommitted change", "uncommitted changes"));
    }

    let commits = git::commits_on_no_remote(repo, &branches_and_head(repo))?;
    if commits > 0 {
        unsaved.push(count(commits, "unpushed commit", "unpushed commits"));
    }

    let stashes = git::run(repo, &["stash", "list"])?.lines().count();
    if stashes > 0 {
        unsaved.push(count(stashes, "stash", "stashes"));
    }

    let others = git::worktrees(repo)?.len().saturating_sub(1);
    if others > 0 {
        unsaved.push(count(others, "other worktree", "other worktrees"));
    }

    Ok(unsaved)
}

/// A detached `HEAD` can hold commits unreachable from any branch, whereas
/// naming `HEAD` in a repository with no commits causes `git rev-list` to fail.
fn branches_and_head(repo: &Path) -> Vec<&'static str> {
    if git::run(repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok() {
        vec!["--branches", "HEAD"]
    } else {
        vec!["--branches"]
    }
}

fn remove_empty_parents(root: &Path, removed: &Path) {
    for dir in removed.ancestors().skip(1) {
        if !dir.starts_with(root) || dir == root || fs::remove_dir(dir).is_err() {
            break;
        }
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

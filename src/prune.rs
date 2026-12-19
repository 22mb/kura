use std::io::{self, Write};
use std::num::NonZero;
use std::panic;
use std::path::Path;
use std::thread;

use crate::git;
use crate::scan::{self, Repo};

pub enum Outcome {
    Done,
    Declined,
    Failed,
}

struct Finished<'a> {
    repo: &'a Repo,
    branch: String,
    /// Waiting for confirmation leaves a window for new commits, so `remove`
    /// checks this tip before deleting.
    tip: String,
    worktree: Option<String>,
}

struct Worktree {
    path: String,
    branch: Option<String>,
    removable: bool,
}

pub fn run(root: &Path) -> Result<Outcome, String> {
    let mut failed = false;
    // A linked worktree has a `.git` file and would report its main
    // repository's branches and worktrees a second time.
    let repos: Vec<Repo> = scan::scan(root)
        .into_iter()
        .filter(|r| r.abs_path.join(".git").is_dir())
        .collect();
    let mut finished = Vec::new();
    for (repo, result) in repos.iter().zip(parallel_map(&repos, find_finished)) {
        match result {
            Ok(found) => finished.extend(found),
            Err(e) => {
                eprintln!("kura: {}: {e}", repo.rel_path);
                failed = true;
            }
        }
    }

    if !finished.is_empty() {
        print_list(&finished);
        if !confirm()? {
            return Ok(Outcome::Declined);
        }
        for f in &finished {
            if let Err(e) = remove(f) {
                eprintln!("kura: {}: {e}", f.repo.rel_path);
                failed = true;
            }
        }
    }

    Ok(if failed {
        Outcome::Failed
    } else {
        Outcome::Done
    })
}

/// A branch with a gone upstream can still hold unpushed commits; checking
/// against every remote rather than only the default branch preserves work
/// pushed anywhere.
fn find_finished(repo: &Repo) -> Result<Vec<Finished<'_>>, String> {
    let dir = &repo.abs_path;
    let refs = git::run(
        dir,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(upstream:track)%00%(worktreepath)",
            "refs/heads",
        ],
    )?;
    let gone: Vec<(&str, &str, &str)> = refs
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\0');
            match (fields.next(), fields.next(), fields.next(), fields.next()) {
                (Some(refname), Some(tip), Some("[gone]"), Some(worktree)) => {
                    Some((refname, tip, worktree))
                }
                _ => None,
            }
        })
        .collect();
    // Listing worktrees costs an extra git process per repository and is only
    // needed to check main, locked, or prunable state when a gone branch is
    // checked out.
    let worktrees = if gone.iter().any(|(_, _, worktree)| !worktree.is_empty()) {
        worktrees(dir)?
    } else {
        Vec::new()
    };

    let mut found = Vec::new();
    for (refname, tip, _) in gone {
        if commits_on_no_remote(dir, tip)? > 0 {
            continue;
        }

        let mut finished = Finished {
            repo,
            branch: refname.trim_start_matches("refs/heads/").to_string(),
            tip: tip.to_string(),
            worktree: None,
        };
        match worktrees
            .iter()
            .position(|w| w.branch.as_deref() == Some(refname))
        {
            None => found.push(finished),
            // The main worktree (always listed first) cannot be removed, nor can
            // its checked-out branch be deleted.
            Some(0) => {}
            Some(i) => {
                let w = &worktrees[i];
                if w.removable && is_clean(Path::new(&w.path))? {
                    finished.worktree = Some(w.path.clone());
                    found.push(finished);
                }
            }
        }
    }
    Ok(found)
}

/// Spawning `git` sequentially for every repository makes a sweep over a
/// large root take seconds.
fn parallel_map<'a, T: Sync, R: Send>(items: &'a [T], f: impl Fn(&'a T) -> R + Sync) -> Vec<R> {
    let threads = thread::available_parallelism().map_or(1, NonZero::get);
    let chunk = items.len().div_ceil(threads).max(1);
    let f = &f;
    thread::scope(|s| {
        let handles: Vec<_> = items
            .chunks(chunk)
            .map(|c| s.spawn(move || c.iter().map(f).collect::<Vec<_>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_else(|e| panic::resume_unwind(e)))
            .collect()
    })
}

fn worktrees(repo: &Path) -> Result<Vec<Worktree>, String> {
    let out = git::run(repo, &["worktree", "list", "--porcelain"])?;
    Ok(out
        .split("\n\n")
        .filter_map(|block| {
            let mut lines = block.lines();
            let path = lines.next()?.strip_prefix("worktree ")?.to_string();
            let mut branch = None;
            let mut removable = true;
            for line in lines {
                if let Some(b) = line.strip_prefix("branch ") {
                    branch = Some(b.to_string());
                // Locked worktrees are pinned by the user, and prunable ones no
                // longer have a directory on disk.
                } else if line.starts_with("locked") || line.starts_with("prunable") {
                    removable = false;
                }
            }
            Some(Worktree {
                path,
                branch,
                removable,
            })
        })
        .collect())
}

fn commits_on_no_remote(repo: &Path, tip: &str) -> Result<usize, String> {
    git::run(repo, &["rev-list", "--count", tip, "--not", "--remotes"])?
        .trim()
        .parse()
        .map_err(|e| format!("unexpected git rev-list output: {e}"))
}

fn is_clean(worktree: &Path) -> Result<bool, String> {
    Ok(git::run(worktree, &["status", "--porcelain"])?.is_empty())
}

fn print_list(finished: &[Finished]) {
    let mut last_repo = None;
    for f in finished {
        if last_repo != Some(&f.repo.rel_path) {
            println!("{}", f.repo.rel_path);
            last_repo = Some(&f.repo.rel_path);
        }
        match &f.worktree {
            Some(path) => {
                let shown = Path::new(path)
                    .strip_prefix(&f.repo.abs_path)
                    .map_or_else(|_| path.clone(), |p| p.display().to_string());
                println!("  worktree {shown} (branch {})", f.branch);
            }
            None => println!("  branch {}", f.branch),
        }
    }
}

fn confirm() -> Result<bool, String> {
    eprint!("Remove the listed items? [y/N] ");
    let _ = io::stderr().flush();
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|e| format!("failed to read answer: {e}"))?;
    let answer = answer.trim();
    Ok(answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes"))
}

fn remove(f: &Finished) -> Result<(), String> {
    let refname = format!("refs/heads/{}", f.branch);
    let tip = git::run(
        &f.repo.abs_path,
        &["rev-parse", "--verify", "--quiet", &refname],
    )
    .unwrap_or_default();
    if tip.trim() != f.tip {
        return Err(format!("branch {} changed after it was listed", f.branch));
    }
    // Uncommitted changes added after listing would be lost under `--force`,
    // so plain `worktree remove` lets git reject them.
    if let Some(path) = &f.worktree {
        git::run(&f.repo.abs_path, &["worktree", "remove", path])?;
    }
    // Every commit is on a remote, yet with the upstream gone `branch -d`
    // checks against local `HEAD`, which may not contain those commits.
    git::run(&f.repo.abs_path, &["branch", "-D", &f.branch])?;
    Ok(())
}

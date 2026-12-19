use std::fs::{self, DirEntry};
use std::path::{Path, PathBuf};

pub struct Repo {
    pub abs_path: PathBuf,
    pub rel_path: String,
}

/// Descending past a repository root would walk large working trees and pick
/// up nested submodules or vendored repos.
pub fn scan(root: &Path) -> Vec<Repo> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        if is_repository(&dir) {
            if let Some(rel_path) = relative(root, &dir) {
                found.push(Repo {
                    abs_path: dir,
                    rel_path,
                });
            }
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        stack.extend(
            entries
                .flatten()
                .filter(is_dir_not_symlink)
                .map(|e| e.path()),
        );
    }

    found.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    found
}

/// Linked worktrees use a `.git` file rather than a directory, so checking
/// for a directory alone would miss them.
pub fn is_repository(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join(".git")).is_ok()
}

/// Following a symlink could loop the walk or list a repository twice.
fn is_dir_not_symlink(entry: &DirEntry) -> bool {
    entry.file_type().is_ok_and(|t| t.is_dir())
}

fn relative(root: &Path, dir: &Path) -> Option<String> {
    let rel = dir.strip_prefix(root).ok()?;
    let s = rel.to_string_lossy().into_owned();
    if s.is_empty() { None } else { Some(s) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn mkrepo(root: &Path, rel: &str) {
        fs::create_dir_all(root.join(rel).join(".git")).unwrap();
    }

    fn mkworktree(root: &Path, rel: &str) {
        let dir = root.join(rel);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(".git"), "gitdir: /elsewhere/.git/worktrees/wt\n").unwrap();
    }

    fn rels(root: &Path) -> Vec<String> {
        scan(root).into_iter().map(|r| r.rel_path).collect()
    }

    #[test]
    fn finds_repos_sorted() {
        let tmp = tempfile::tempdir().unwrap();
        mkrepo(tmp.path(), "github.com/foo/zebra");
        mkrepo(tmp.path(), "github.com/foo/apple");
        mkrepo(tmp.path(), "gitlab.com/bar/baz");
        assert_eq!(
            rels(tmp.path()),
            [
                "github.com/foo/apple",
                "github.com/foo/zebra",
                "gitlab.com/bar/baz"
            ]
        );
    }

    #[test]
    fn abs_path_is_root_joined_rel_path() {
        let tmp = tempfile::tempdir().unwrap();
        mkrepo(tmp.path(), "github.com/foo/bar");
        let repos = scan(tmp.path());
        assert_eq!(repos[0].abs_path, tmp.path().join("github.com/foo/bar"));
    }

    #[test]
    fn detects_deeper_subgroups() {
        let tmp = tempfile::tempdir().unwrap();
        mkrepo(tmp.path(), "gitlab.com/group/sub/repo");
        assert_eq!(rels(tmp.path()), ["gitlab.com/group/sub/repo"]);
    }

    #[test]
    fn repo_nested_in_a_repo_stays_hidden() {
        let tmp = tempfile::tempdir().unwrap();
        mkrepo(tmp.path(), "github.com/foo/outer");
        mkrepo(tmp.path(), "github.com/foo/outer/vendor/inner");
        assert_eq!(rels(tmp.path()), ["github.com/foo/outer"]);
    }

    #[test]
    fn worktree_is_found_and_not_descended_into() {
        let tmp = tempfile::tempdir().unwrap();
        mkworktree(tmp.path(), "github.com/foo/wt");
        mkrepo(tmp.path(), "github.com/foo/wt/vendor/inner");
        assert_eq!(rels(tmp.path()), ["github.com/foo/wt"]);
    }

    #[test]
    fn ignores_dirs_without_dot_git() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("github.com/foo/not-a-repo")).unwrap();
        assert!(rels(tmp.path()).is_empty());
    }

    #[test]
    fn ignores_plain_files_alongside_repositories() {
        let tmp = tempfile::tempdir().unwrap();
        mkrepo(tmp.path(), "github.com/foo/bar");
        fs::write(tmp.path().join("github.com/foo/README"), "").unwrap();
        fs::write(tmp.path().join("notes.txt"), "").unwrap();
        assert_eq!(rels(tmp.path()), ["github.com/foo/bar"]);
    }

    #[test]
    fn does_not_follow_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tempfile::tempdir().unwrap();
        mkrepo(real.path(), "github.com/foo/linked");
        std::os::unix::fs::symlink(real.path(), tmp.path().join("link")).unwrap();
        assert!(rels(tmp.path()).is_empty());
    }

    #[test]
    fn skips_unreadable_dirs() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        mkrepo(tmp.path(), "github.com/foo/visible");
        let locked = tmp.path().join("locked.example");
        fs::create_dir_all(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

        let result = rels(tmp.path());

        // `TempDir` cleanup cannot remove a `0o000` directory on drop.
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(result, ["github.com/foo/visible"]);
    }

    #[test]
    fn missing_root_is_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("no-such-dir");
        assert!(scan(&missing).is_empty());
    }
}

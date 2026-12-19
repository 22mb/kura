//! Each case needs its own process because mutating `KURA_ROOT`, `HOME`, or
//! git config in-process would race across test threads. Interactive selector
//! rendering requires a real TTY, so it cannot be exercised over piped stdio.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_kura");

/// The host user's `HOME` and global/system git config would otherwise leak
/// into test outcomes.
fn run(home: &Path, kura_root: Option<&Path>, args: &[&str]) -> Output {
    kura(home, kura_root, args)
        .output()
        .expect("failed to run binary")
}

fn kura(home: &Path, kura_root: Option<&Path>, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env("HOME", home)
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig-test"))
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("KURA_ROOT");
    if let Some(root) = kura_root {
        cmd.env("KURA_ROOT", root);
    }
    cmd
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn mkrepo(root: &Path, rel: &str) {
    fs::create_dir_all(root.join(rel).join(".git")).unwrap();
}

fn mkworktree(root: &Path, rel: &str) -> PathBuf {
    let dir = root.join(rel);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(".git"), "gitdir: /elsewhere/.git/worktrees/wt\n").unwrap();
    dir
}

#[test]
fn version_prints_package_version() {
    let tmp = tempfile::tempdir().unwrap();
    for flag in ["--version", "-V"] {
        let out = run(tmp.path(), Some(tmp.path()), &[flag]);
        assert_eq!(out.status.code(), Some(0), "{flag}");
        assert_eq!(
            stdout(&out),
            format!("kura {}\n", env!("CARGO_PKG_VERSION")),
            "{flag}"
        );
    }
}

#[test]
fn top_level_help_prints_usage() {
    let tmp = tempfile::tempdir().unwrap();
    for arg in ["-h", "--help", "help"] {
        let out = run(tmp.path(), Some(tmp.path()), &[arg]);
        assert_eq!(out.status.code(), Some(0), "{arg}");
        assert!(stdout(&out).contains("Usage:"), "{arg}");
    }
}

#[test]
fn unknown_subcommand_is_error_with_usage() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run(tmp.path(), Some(tmp.path()), &["frobnicate"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout(&out), "");
    assert!(stderr(&out).contains("unrecognized command or option: frobnicate"));
    assert!(stderr(&out).contains("Usage:"));
}

#[test]
fn query_without_a_value_or_with_two_is_error() {
    // Headless CI has no `/dev/tty`, so invalid `-q` arity must fail during
    // argument parsing before entering the selector.
    let tmp = tempfile::tempdir().unwrap();
    for args in [&["-q"][..], &["--query"], &["-q", "a", "b"]] {
        let out = run(tmp.path(), Some(tmp.path()), args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert_eq!(stdout(&out), "", "{args:?}");
    }
}

#[test]
fn list_outputs_rel_sorted() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    mkrepo(&root, "github.com/foo/zebra");
    mkrepo(&root, "github.com/foo/apple");
    mkrepo(&root, "gitlab.com/group/sub/repo");

    let out = run(tmp.path(), Some(&root), &["list"]);
    assert!(out.status.success());
    assert_eq!(
        stdout(&out),
        "github.com/foo/apple\ngithub.com/foo/zebra\ngitlab.com/group/sub/repo\n"
    );
}

#[test]
fn list_full_path_outputs_abs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    mkrepo(&root, "github.com/foo/bar");

    for flag in ["-p", "--full-path"] {
        let out = run(tmp.path(), Some(&root), &["list", flag]);
        assert!(out.status.success());
        let line = stdout(&out);
        assert_eq!(
            line.trim_end(),
            root.join("github.com/foo/bar").to_str().unwrap()
        );
        assert!(Path::new(line.trim_end()).is_absolute());
    }
}

#[test]
fn list_empty_root_is_ok_and_silent() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("no-such-root");

    let out = run(tmp.path(), Some(&root), &["list"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(stdout(&out), "");
}

#[test]
fn list_closed_pipe_exits_0_without_panicking() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    // Output under the 64 KiB OS pipe buffer would finish before the closed
    // pipe triggers `EPIPE`.
    for i in 0..1000 {
        mkrepo(
            &root,
            &format!("github.com/owner-with-a-long-name-{i}/repository-with-a-long-name-{i}"),
        );
    }

    let mut child = Command::new(BIN)
        .arg("list")
        .env("HOME", tmp.path())
        .env("GIT_CONFIG_GLOBAL", tmp.path().join("gitconfig-test"))
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("KURA_ROOT", &root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let status = child.wait().unwrap();

    assert_eq!(status.code(), Some(0), "stderr: {err}");
    assert!(!err.contains("panicked"), "stderr: {err}");
}

#[test]
fn list_unknown_flag_is_error() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run(tmp.path(), Some(tmp.path()), &["list", "--bogus"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("--bogus"));
}

#[test]
fn subcommand_help_prints_usage() {
    let tmp = tempfile::tempdir().unwrap();
    for sub in ["list", "get", "create", "rm", "prune", "root"] {
        for flag in ["-h", "--help"] {
            let out = run(tmp.path(), Some(tmp.path()), &[sub, flag]);
            assert_eq!(out.status.code(), Some(0), "{sub} {flag}");
            assert!(stdout(&out).contains("Usage:"), "{sub} {flag}");
        }
    }
}

#[test]
fn selector_with_zero_repos_exits_1() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("empty");
    fs::create_dir_all(&root).unwrap();

    let out = run(tmp.path(), Some(&root), &[]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stdout(&out), "");
    assert!(stderr(&out).contains("no repositories found"));
}

#[test]
fn root_uses_kura_root_env() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("custom");

    let out = run(tmp.path(), Some(&root), &["root"]);
    assert!(out.status.success());
    assert_eq!(stdout(&out).trim_end(), root.to_str().unwrap());
}

#[test]
fn root_expands_tilde_in_env() {
    let tmp = tempfile::tempdir().unwrap();

    let mut cmd = Command::new(BIN);
    let out = cmd
        .arg("root")
        .env("HOME", tmp.path())
        .env("GIT_CONFIG_GLOBAL", tmp.path().join("gitconfig-test"))
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("KURA_ROOT", "~/repos")
        .output()
        .unwrap();
    assert_eq!(
        stdout(&out).trim_end(),
        tmp.path().join("repos").to_str().unwrap()
    );
}

#[test]
fn root_tilde_alone_is_home() {
    let tmp = tempfile::tempdir().unwrap();
    let out = Command::new(BIN)
        .arg("root")
        .env("HOME", tmp.path())
        .env("GIT_CONFIG_GLOBAL", tmp.path().join("gitconfig-test"))
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("KURA_ROOT", "~")
        .output()
        .unwrap();
    assert_eq!(stdout(&out).trim_end(), tmp.path().to_str().unwrap());
}

#[test]
fn root_folds_dotdot_in_an_absolute_env_path() {
    let tmp = tempfile::tempdir().unwrap();
    for value in ["~/a/../b", &format!("{}/a/./../b", tmp.path().display())] {
        let out = Command::new(BIN)
            .arg("root")
            .env("HOME", tmp.path())
            .env("GIT_CONFIG_GLOBAL", tmp.path().join("gitconfig-test"))
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("KURA_ROOT", value)
            .output()
            .unwrap();
        assert_eq!(
            stdout(&out).trim_end(),
            tmp.path().join("b").to_str().unwrap(),
            "{value}"
        );
    }
}

#[test]
fn root_folds_dotdot_in_a_relative_env_path() {
    let tmp = tempfile::tempdir().unwrap();
    let out = Command::new(BIN)
        .arg("root")
        .current_dir(tmp.path())
        .env("HOME", tmp.path())
        .env("GIT_CONFIG_GLOBAL", tmp.path().join("gitconfig-test"))
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("KURA_ROOT", "sub/../rel")
        .output()
        .unwrap();
    let printed = stdout(&out);
    let printed = Path::new(printed.trim_end());
    assert_eq!(printed.file_name().unwrap(), "rel");
    assert_eq!(
        printed.parent().unwrap().canonicalize().unwrap(),
        tmp.path().canonicalize().unwrap()
    );
}

#[test]
fn root_without_home_and_config_is_error() {
    let tmp = tempfile::tempdir().unwrap();
    let out = Command::new(BIN)
        .arg("root")
        .env_remove("HOME")
        .env_remove("KURA_ROOT")
        .env("GIT_CONFIG_GLOBAL", tmp.path().join("gitconfig-test"))
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout(&out), "");
    assert!(stderr(&out).contains("home directory"));
}

#[test]
fn root_defaults_to_home_kura() {
    let tmp = tempfile::tempdir().unwrap();

    let out = run(tmp.path(), None, &["root"]);
    assert!(out.status.success());
    assert_eq!(
        stdout(&out).trim_end(),
        tmp.path().join("kura").to_str().unwrap()
    );
}

#[test]
fn root_reads_git_config_kura_root() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(
        tmp.path().join("gitconfig-test"),
        "[kura]\n\troot = ~/from-config\n",
    )
    .unwrap();

    let out = run(tmp.path(), None, &["root"]);
    assert!(out.status.success());
    // `git config --type=path` expands `~` using `HOME` rather than the
    // system user database, so the isolated `HOME` controls the result.
    assert_eq!(
        stdout(&out).trim_end(),
        tmp.path().join("from-config").to_str().unwrap()
    );
}

#[test]
fn root_normalizes_relative_config_path() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(
        tmp.path().join("gitconfig-test"),
        "[kura]\n\troot = rel-root\n",
    )
    .unwrap();

    let mut cmd = Command::new(BIN);
    let out = cmd
        .arg("root")
        .current_dir(tmp.path())
        .env("HOME", tmp.path())
        .env("GIT_CONFIG_GLOBAL", tmp.path().join("gitconfig-test"))
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("KURA_ROOT")
        .output()
        .unwrap();
    assert!(out.status.success());
    let printed = stdout(&out);
    let printed = Path::new(printed.trim_end());
    assert!(printed.is_absolute());
    // OS tempdir locations (such as `/var` on macOS) may traverse symlinks
    // that `current_dir()` inside the child resolves.
    assert_eq!(
        printed.parent().unwrap().canonicalize().unwrap(),
        tmp.path().canonicalize().unwrap()
    );
    assert_eq!(printed.file_name().unwrap(), "rel-root");
}

#[test]
fn empty_kura_root_falls_back_to_git_config() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(
        tmp.path().join("gitconfig-test"),
        "[kura]\n\troot = ~/from-config\n",
    )
    .unwrap();

    let mut cmd = Command::new(BIN);
    let out = cmd
        .arg("root")
        .env("HOME", tmp.path())
        .env("GIT_CONFIG_GLOBAL", tmp.path().join("gitconfig-test"))
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("KURA_ROOT", "")
        .output()
        .unwrap();
    assert_eq!(
        stdout(&out).trim_end(),
        tmp.path().join("from-config").to_str().unwrap()
    );
}

#[test]
fn kura_root_env_wins_over_git_config() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(
        tmp.path().join("gitconfig-test"),
        "[kura]\n\troot = ~/from-config\n",
    )
    .unwrap();
    let root = tmp.path().join("from-env");

    let out = run(tmp.path(), Some(&root), &["root"]);
    assert_eq!(stdout(&out).trim_end(), root.to_str().unwrap());
}

#[test]
fn get_existing_repo_prints_path_without_cloning() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    mkrepo(&root, "github.com/cli/cli");

    let out = run(tmp.path(), Some(&root), &["get", "cli/cli"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        stdout(&out).trim_end(),
        root.join("github.com/cli/cli").to_str().unwrap()
    );
}

#[test]
fn get_existing_repo_accepts_url_and_scp_specs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    mkrepo(&root, "github.com/cli/cli");
    mkrepo(&root, "gitlab.com/group/sub/repo");

    for (spec, rel) in [
        ("https://github.com/cli/cli", "github.com/cli/cli"),
        ("https://github.com/cli/cli.git", "github.com/cli/cli"),
        ("git@github.com:cli/cli.git", "github.com/cli/cli"),
        ("gitlab.com/group/sub/repo", "gitlab.com/group/sub/repo"),
        (
            "ssh://git@gitlab.com/group/sub/repo.git",
            "gitlab.com/group/sub/repo",
        ),
    ] {
        let out = run(tmp.path(), Some(&root), &["get", spec]);
        assert_eq!(out.status.code(), Some(0), "spec: {spec}");
        assert_eq!(
            stdout(&out).trim_end(),
            root.join(rel).to_str().unwrap(),
            "spec: {spec}"
        );
    }
}

#[test]
fn get_existing_worktree_prints_path_without_cloning() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let wt = mkworktree(&root, "github.com/cli/wt");

    let out = run(tmp.path(), Some(&root), &["get", "cli/wt"]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out).trim_end(), wt.to_str().unwrap());
}

#[test]
fn get_directory_without_dot_git_is_error() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    fs::create_dir_all(root.join("github.com/cli/cli")).unwrap();

    let out = run(tmp.path(), Some(&root), &["get", "cli/cli"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout(&out), "");
    assert!(stderr(&out).contains("not a git repository"));
}

#[test]
fn get_dotless_three_parts_is_error() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run(tmp.path(), Some(tmp.path()), &["get", "foo/bar/baz"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout(&out), "");
}

#[test]
fn get_without_spec_is_error() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run(tmp.path(), Some(tmp.path()), &["get"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn get_with_two_specs_is_error() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run(tmp.path(), Some(tmp.path()), &["get", "a/b", "c/d"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn get_leading_dash_component_is_error() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run(tmp.path(), Some(tmp.path()), &["get", "-foo/bar"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout(&out), "");
}

#[test]
fn create_inits_repo_and_prints_path() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");

    let out = run(tmp.path(), Some(&root), &["create", "22mb/newrepo"]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    let dest = root.join("github.com/22mb/newrepo");
    assert_eq!(stdout(&out).trim_end(), dest.to_str().unwrap());
    assert!(dest.join(".git").is_dir());
}

#[test]
fn create_appears_in_list() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");

    run(tmp.path(), Some(&root), &["create", "22mb/newrepo"]);
    let out = run(tmp.path(), Some(&root), &["list"]);
    assert_eq!(stdout(&out), "github.com/22mb/newrepo\n");
}

#[test]
fn create_accepts_url_and_scp_specs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    for (spec, rel) in [
        (
            "https://gitlab.com/group/sub/repo.git",
            "gitlab.com/group/sub/repo",
        ),
        ("git@github.com:22mb/scp.git", "github.com/22mb/scp"),
    ] {
        let out = run(tmp.path(), Some(&root), &["create", spec]);
        assert_eq!(out.status.code(), Some(0), "{spec}: {}", stderr(&out));
        assert_eq!(stdout(&out).trim_end(), root.join(rel).to_str().unwrap());
        assert!(root.join(rel).join(".git").is_dir(), "{spec}");
    }
}

#[test]
fn create_leading_dash_component_is_error_and_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    fs::create_dir_all(&root).unwrap();
    let out = run(tmp.path(), Some(&root), &["create", "-foo/bar"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout(&out), "");
    assert!(!root.join("github.com").exists());
}

#[test]
fn create_with_two_specs_is_error() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run(tmp.path(), Some(tmp.path()), &["create", "a/b", "c/d"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn create_existing_is_error() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    mkrepo(&root, "github.com/22mb/taken");

    let out = run(tmp.path(), Some(&root), &["create", "22mb/taken"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout(&out), "");
    assert!(stderr(&out).contains("destination already exists"));
}

#[test]
fn create_dotless_three_parts_is_error() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run(tmp.path(), Some(tmp.path()), &["create", "foo/bar/baz"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn create_with_dotdot_component_is_error_and_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    fs::create_dir_all(&root).unwrap();

    // If a leading `..` in a multi-segment spec were accepted as a host,
    // `create` would escape the root.
    let out = run(tmp.path(), Some(&root), &["create", "../escaped/x/y"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout(&out), "");
    assert!(!tmp.path().join("escaped").exists());
}

#[test]
fn create_without_spec_is_error() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run(tmp.path(), Some(tmp.path()), &["create"]);
    assert_eq!(out.status.code(), Some(2));
}

// Multi-match `-q` queries open the interactive TTY selector, which cannot
// run in headless subprocess tests.

#[test]
fn query_with_single_match_prints_path_without_terminal() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    mkrepo(&root, "github.com/foo/zod");
    mkrepo(&root, "github.com/foo/apple");

    let out = run(tmp.path(), Some(&root), &["-q", "zod"]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert_eq!(
        stdout(&out).trim_end(),
        root.join("github.com/foo/zod").to_str().unwrap()
    );
}

#[test]
fn query_value_may_contain_spaces() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    mkrepo(&root, "github.com/foo/zod");
    mkrepo(&root, "github.com/bar/zod");

    // Without a second term to narrow the two `zod` matches to one, `-q`
    // would try to open `/dev/tty`.
    let out = run(tmp.path(), Some(&root), &["--query", "bar zod"]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert_eq!(
        stdout(&out).trim_end(),
        root.join("github.com/bar/zod").to_str().unwrap()
    );
}

#[test]
fn query_with_no_repositories_exits_1() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("empty");
    fs::create_dir_all(&root).unwrap();

    let out = run(tmp.path(), Some(&root), &["-q", "zod"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stdout(&out), "");
}

#[test]
fn query_flag_takes_exactly_one_value() {
    let tmp = tempfile::tempdir().unwrap();
    for args in [&["-q"][..], &["-q", "a", "b"][..]] {
        let out = run(tmp.path(), Some(tmp.path()), args);
        assert_eq!(out.status.code(), Some(2), "args: {args:?}");
        assert_eq!(stdout(&out), "", "args: {args:?}");
    }
}

#[test]
fn unknown_subcommand_is_error() {
    let tmp = tempfile::tempdir().unwrap();
    // Queries must go through `-q` explicitly so typos in subcommand names
    // fail instead of launching the selector.
    for arg in ["bogus", "--bogus"] {
        let out = run(tmp.path(), Some(tmp.path()), &[arg]);
        assert_eq!(out.status.code(), Some(2), "arg: {arg}");
        assert!(stderr(&out).contains(arg), "arg: {arg}");
    }
}

#[test]
fn help_and_version_exit_0() {
    let tmp = tempfile::tempdir().unwrap();
    for arg in ["--help", "--version"] {
        let out = run(tmp.path(), Some(tmp.path()), &[arg]);
        assert_eq!(out.status.code(), Some(0), "arg: {arg}");
        assert!(!stdout(&out).is_empty());
    }
}

/// Global/system config is cleared so host settings (such as GPG signing)
/// cannot affect commits, and `main` is pinned for branch-switching tests.
fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=kura", "-c", "user.email=kura@example.com"])
        .args([
            "-c",
            "init.defaultBranch=main",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} in {}", dir.display());
}

fn commit(repo: &Path, file: &str) {
    fs::write(repo.join(file), file).unwrap();
    git(repo, &["add", file]);
    git(repo, &["commit", "--quiet", "-m", file]);
}

/// `rm` runs real `git` checks and refuses unpushed commits, so refusal
/// tests need a clone whose initial commit is already on a remote.
fn pushed_clone(tmp: &Path, root: &Path, rel: &str) -> PathBuf {
    let remote = tmp.join("remotes").join(rel.replace('/', "_"));
    let dest = root.join(rel);
    fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "--quiet", "--bare"]);
    git(
        tmp,
        &[
            "clone",
            "--quiet",
            remote.to_str().unwrap(),
            dest.to_str().unwrap(),
        ],
    );
    commit(&dest, "a");
    git(&dest, &["push", "--quiet", "origin", "HEAD"]);
    dest
}

fn assert_refused(out: &Output, dest: &Path, reason: &str) {
    assert_eq!(out.status.code(), Some(2), "stderr: {}", stderr(out));
    assert!(stderr(out).contains(reason), "stderr: {}", stderr(out));
    assert!(dest.is_dir());
}

#[test]
fn rm_removes_a_pushed_clone_and_its_emptied_parents() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    pushed_clone(tmp.path(), &root, "github.com/a/b");
    mkrepo(&root, "github.com/c/d");

    let out = run(tmp.path(), Some(&root), &["rm", "a/b"]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out), "");
    assert!(!root.join("github.com/a").exists());
    assert!(root.join("github.com/c/d").is_dir());
}

#[test]
fn rm_keeps_the_root_when_it_empties() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    pushed_clone(tmp.path(), &root, "github.com/a/b");

    let out = run(tmp.path(), Some(&root), &["rm", "github.com/a/b"]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert!(!root.join("github.com").exists());
    assert!(root.is_dir());
}

#[test]
fn rm_removes_an_empty_created_repo() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    run(tmp.path(), Some(&root), &["create", "a/b"]);

    let out = run(tmp.path(), Some(&root), &["rm", "a/b"]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert!(!root.join("github.com/a/b").exists());
}

#[test]
fn rm_ignores_ignored_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let dest = pushed_clone(tmp.path(), &root, "github.com/a/b");
    fs::write(dest.join(".gitignore"), "target/\n").unwrap();
    git(&dest, &["add", ".gitignore"]);
    git(&dest, &["commit", "--quiet", "-m", "ignore"]);
    git(&dest, &["push", "--quiet", "origin", "HEAD"]);
    fs::create_dir(dest.join("target")).unwrap();
    fs::write(dest.join("target/out"), "").unwrap();

    let out = run(tmp.path(), Some(&root), &["rm", "a/b"]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert!(!dest.exists());
}

#[test]
fn rm_refuses_uncommitted_and_untracked_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let dest = pushed_clone(tmp.path(), &root, "github.com/a/b");
    fs::write(dest.join("a"), "edited").unwrap();
    fs::write(dest.join("new"), "").unwrap();

    let out = run(tmp.path(), Some(&root), &["rm", "a/b"]);
    assert_refused(&out, &dest, "2 uncommitted changes");
}

#[test]
fn rm_refuses_an_unpushed_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let dest = pushed_clone(tmp.path(), &root, "github.com/a/b");
    commit(&dest, "b");

    let out = run(tmp.path(), Some(&root), &["rm", "a/b"]);
    assert_refused(&out, &dest, "1 unpushed commit");
}

#[test]
fn rm_refuses_a_commit_on_another_local_branch() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let dest = pushed_clone(tmp.path(), &root, "github.com/a/b");
    git(&dest, &["switch", "--quiet", "-c", "feature"]);
    commit(&dest, "b");
    git(&dest, &["switch", "--quiet", "main"]);

    let out = run(tmp.path(), Some(&root), &["rm", "a/b"]);
    assert_refused(&out, &dest, "1 unpushed commit");
}

#[test]
fn rm_refuses_a_commit_only_on_a_detached_head() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let dest = pushed_clone(tmp.path(), &root, "github.com/a/b");
    git(&dest, &["switch", "--quiet", "--detach"]);
    commit(&dest, "b");

    let out = run(tmp.path(), Some(&root), &["rm", "a/b"]);
    assert_refused(&out, &dest, "1 unpushed commit");
}

#[test]
fn rm_refuses_commits_in_a_repo_without_remote() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    run(tmp.path(), Some(&root), &["create", "a/b"]);
    let dest = root.join("github.com/a/b");
    commit(&dest, "a");
    commit(&dest, "b");

    let out = run(tmp.path(), Some(&root), &["rm", "a/b"]);
    assert_refused(&out, &dest, "2 unpushed commits");
}

#[test]
fn rm_refuses_a_stash() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let dest = pushed_clone(tmp.path(), &root, "github.com/a/b");
    fs::write(dest.join("a"), "edited").unwrap();
    git(&dest, &["stash", "push", "--quiet"]);

    let out = run(tmp.path(), Some(&root), &["rm", "a/b"]);
    assert_refused(&out, &dest, "1 stash");
}

#[test]
fn rm_refuses_while_another_worktree_exists() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let dest = pushed_clone(tmp.path(), &root, "github.com/a/b");
    let wt = tmp.path().join("wt");
    git(
        &dest,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            wt.to_str().unwrap(),
        ],
    );

    let out = run(tmp.path(), Some(&root), &["rm", "a/b"]);
    assert_refused(&out, &dest, "1 other worktree");
}

#[test]
fn rm_lists_every_reason() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let dest = pushed_clone(tmp.path(), &root, "github.com/a/b");
    commit(&dest, "b");
    fs::write(dest.join("new"), "").unwrap();

    let out = run(tmp.path(), Some(&root), &["rm", "a/b"]);
    assert_refused(&out, &dest, "1 uncommitted change, 1 unpushed commit");
}

#[test]
fn rm_missing_or_non_repository_is_error() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    fs::create_dir_all(root.join("github.com/c/d")).unwrap();
    for spec in ["a/b", "c/d"] {
        let out = run(tmp.path(), Some(&root), &["rm", spec]);
        assert_eq!(out.status.code(), Some(2), "spec: {spec}");
        assert!(stderr(&out).contains("no repository"), "spec: {spec}");
    }
    assert!(root.join("github.com/c/d").is_dir());
}

#[test]
fn rm_refuses_a_symlinked_repo_and_keeps_its_target() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    // Place a clean target outside `root` so refusal comes only from the symlink check.
    let real = pushed_clone(tmp.path(), tmp.path(), "real");
    fs::create_dir_all(root.join("github.com/a")).unwrap();
    std::os::unix::fs::symlink(&real, root.join("github.com/a/b")).unwrap();

    let out = run(tmp.path(), Some(&root), &["rm", "a/b"]);
    assert_eq!(out.status.code(), Some(2), "stderr: {}", stderr(&out));
    assert!(real.join(".git").is_dir());
    assert!(root.join("github.com/a/b").is_symlink());
}

#[test]
fn rm_takes_exactly_one_spec() {
    let tmp = tempfile::tempdir().unwrap();
    for args in [&["rm"][..], &["rm", "a/b", "c/d"][..]] {
        let out = run(tmp.path(), Some(tmp.path()), args);
        assert_eq!(out.status.code(), Some(2), "args: {args:?}");
    }
}

fn prune(home: &Path, root: &Path, answer: &str) -> Output {
    let mut child = kura(home, Some(root), &["prune"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(answer.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn has_branch(repo: &Path, branch: &str) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--verify", "--quiet"])
        .arg(format!("refs/heads/{branch}"))
        .stdout(Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// `prune` skips a `[gone]` branch unless its commits live on some remote, so
/// simulating a merge pushes to `origin/main` before deleting the branch and
/// pruning.
fn merge_and_delete_upstream(repo: &Path, branch: &str) {
    git(
        repo,
        &["push", "--quiet", "origin", &format!("{branch}:main")],
    );
    git(repo, &["push", "--quiet", "origin", "--delete", branch]);
    git(repo, &["fetch", "--quiet", "--prune"]);
}

fn finished_branch(repo: &Path, branch: &str) {
    git(
        repo,
        &[
            "switch",
            "--quiet",
            "--no-track",
            "-c",
            branch,
            "origin/main",
        ],
    );
    commit(repo, branch);
    git(repo, &["push", "--quiet", "-u", "origin", branch]);
    git(repo, &["switch", "--quiet", "main"]);
    merge_and_delete_upstream(repo, branch);
}

fn finished_worktree(repo: &Path, branch: &str) -> PathBuf {
    let wt = repo.join(".worktrees").join(branch);
    let wt_str = wt.to_str().unwrap();
    git(
        repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "--no-track",
            "-b",
            branch,
            wt_str,
            "origin/main",
        ],
    );
    commit(&wt, branch);
    git(&wt, &["push", "--quiet", "-u", "origin", branch]);
    merge_and_delete_upstream(repo, branch);
    wt
}

#[test]
fn prune_removes_finished_worktrees_and_branches_after_yes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let repo = pushed_clone(tmp.path(), &root, "github.com/a/b");
    let wt = finished_worktree(&repo, "done-wt");
    finished_branch(&repo, "done-branch");

    let out = prune(tmp.path(), &root, "y\n");
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    let listed = stdout(&out);
    assert!(listed.contains("github.com/a/b"), "{listed}");
    assert!(listed.contains(".worktrees/done-wt"), "{listed}");
    assert!(listed.contains("done-branch"), "{listed}");
    assert!(!wt.exists());
    assert!(!has_branch(&repo, "done-wt"));
    assert!(!has_branch(&repo, "done-branch"));
    assert!(has_branch(&repo, "main"));
}

#[test]
fn prune_keeps_everything_unless_the_answer_is_yes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let repo = pushed_clone(tmp.path(), &root, "github.com/a/b");
    let wt = finished_worktree(&repo, "done-wt");
    finished_branch(&repo, "done-branch");

    for answer in ["", "n\n", "\n", "yy\n"] {
        let out = prune(tmp.path(), &root, answer);
        assert_eq!(out.status.code(), Some(1), "answer: {answer:?}");
        assert!(wt.is_dir(), "answer: {answer:?}");
        assert!(has_branch(&repo, "done-wt"), "answer: {answer:?}");
        assert!(has_branch(&repo, "done-branch"), "answer: {answer:?}");
    }
}

#[test]
fn prune_with_nothing_finished_prints_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    pushed_clone(tmp.path(), &root, "github.com/a/b");

    let out = prune(tmp.path(), &root, "");
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out), "");
    assert_eq!(stderr(&out), "");
}

fn assert_nothing_to_prune(tmp: &Path, root: &Path) {
    let out = prune(tmp, root, "y\n");
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out), "");
}

#[test]
fn prune_keeps_a_branch_with_a_live_or_no_upstream() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let repo = pushed_clone(tmp.path(), &root, "github.com/a/b");
    git(&repo, &["switch", "--quiet", "-c", "live"]);
    commit(&repo, "live");
    git(&repo, &["push", "--quiet", "-u", "origin", "live"]);
    git(&repo, &["switch", "--quiet", "main"]);
    git(&repo, &["branch", "local"]);

    assert_nothing_to_prune(tmp.path(), &root);
    assert!(has_branch(&repo, "live"));
    assert!(has_branch(&repo, "local"));
}

#[test]
fn prune_keeps_a_gone_branch_with_a_commit_on_no_remote() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let repo = pushed_clone(tmp.path(), &root, "github.com/a/b");
    finished_branch(&repo, "later");
    git(&repo, &["switch", "--quiet", "later"]);
    commit(&repo, "extra");
    git(&repo, &["switch", "--quiet", "main"]);

    assert_nothing_to_prune(tmp.path(), &root);
    assert!(has_branch(&repo, "later"));
}

#[test]
fn prune_keeps_a_gone_branch_checked_out_in_the_main_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let repo = pushed_clone(tmp.path(), &root, "github.com/a/b");
    finished_branch(&repo, "current");
    git(&repo, &["switch", "--quiet", "current"]);

    assert_nothing_to_prune(tmp.path(), &root);
    assert!(has_branch(&repo, "current"));
}

#[test]
fn prune_keeps_a_dirty_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let repo = pushed_clone(tmp.path(), &root, "github.com/a/b");
    let wt = finished_worktree(&repo, "dirty");
    fs::write(wt.join("new"), "").unwrap();

    assert_nothing_to_prune(tmp.path(), &root);
    assert!(wt.join("new").exists());
}

#[test]
fn prune_keeps_a_locked_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let repo = pushed_clone(tmp.path(), &root, "github.com/a/b");
    let wt = finished_worktree(&repo, "locked");
    git(&repo, &["worktree", "lock", wt.to_str().unwrap()]);

    assert_nothing_to_prune(tmp.path(), &root);
    assert!(wt.is_dir());
}

#[test]
fn prune_removes_a_worktree_holding_only_ignored_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let repo = pushed_clone(tmp.path(), &root, "github.com/a/b");
    fs::write(repo.join(".gitignore"), "target/\n.worktrees/\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "--quiet", "-m", "ignore"]);
    git(&repo, &["push", "--quiet", "origin", "HEAD"]);
    git(&repo, &["fetch", "--quiet"]);
    let wt = finished_worktree(&repo, "built");
    fs::create_dir(wt.join("target")).unwrap();
    fs::write(wt.join("target/out"), "").unwrap();

    let out = prune(tmp.path(), &root, "y\n");
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert!(!wt.exists());
}

#[test]
fn prune_skips_a_branch_that_moved_while_listed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let repo = pushed_clone(tmp.path(), &root, "github.com/a/b");
    let wt = finished_worktree(&repo, "busy");

    let mut child = kura(tmp.path(), Some(&root), &["prune"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut listed = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    // Waiting for the listed line ensures `prune` has already recorded the
    // initial tip before the new commit races with it.
    while !line.contains("busy") {
        line.clear();
        assert_ne!(
            listed.read_line(&mut line).unwrap(),
            0,
            "busy was not listed"
        );
    }
    commit(&wt, "late");
    child.stdin.take().unwrap().write_all(b"y\n").unwrap();
    let out = child.wait_with_output().unwrap();

    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("busy"), "stderr: {}", stderr(&out));
    assert!(wt.join("late").exists());
    assert!(has_branch(&repo, "busy"));
}

#[test]
fn prune_takes_no_arguments() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run(tmp.path(), Some(tmp.path()), &["prune", "x"]);
    assert_eq!(out.status.code(), Some(2));
}

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A fresh root may not exist on disk yet; `get` and `create` create
/// directories on demand.
pub fn resolve() -> Result<PathBuf, String> {
    if let Some(v) = env::var_os("KURA_ROOT") {
        let s = v.to_string_lossy().into_owned();
        if !s.is_empty() {
            return normalize(&s);
        }
    }

    if let Some(s) = git_config_kura_root() {
        return normalize(&s);
    }

    let home = home_dir()
        .ok_or_else(|| "HOME is unset or empty; cannot resolve home directory".to_string())?;
    Ok(home.join("kura"))
}

fn git_config_kura_root() -> Option<String> {
    let out = Command::new("git")
        .args(["config", "--get", "--type=path", "kura.root"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

fn normalize(s: &str) -> Result<PathBuf, String> {
    let expanded = expand_tilde(s)?;
    let absolute = if expanded.is_absolute() {
        expanded
    } else {
        env::current_dir()
            .map_err(|e| format!("failed to read working directory: {e}"))?
            .join(expanded)
    };
    Ok(fold_dots(&absolute))
}

fn expand_tilde(s: &str) -> Result<PathBuf, String> {
    let home = || {
        home_dir()
            .ok_or_else(|| "HOME is unset or empty; cannot resolve home directory".to_string())
    };
    if s == "~" {
        home()
    } else if let Some(rest) = s.strip_prefix("~/") {
        Ok(home()?.join(rest))
    } else {
        Ok(PathBuf::from(s))
    }
}

/// `fs::canonicalize` fails when the root directory does not exist yet.
fn fold_dots(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Mutating `HOME` or `KURA_ROOT` in-process would race across parallel test
    // threads, so environment-dependent cases belong in `tests/cli.rs`.

    #[test]
    fn fold_dots_folds_dot_and_dotdot() {
        assert_eq!(
            fold_dots(Path::new("/a/b/../c/./d")),
            PathBuf::from("/a/c/d")
        );
    }

    #[test]
    fn fold_dots_keeps_plain_path() {
        assert_eq!(fold_dots(Path::new("/a/b/c")), PathBuf::from("/a/b/c"));
    }

    #[test]
    fn fold_dots_does_not_escape_root() {
        assert_eq!(fold_dots(Path::new("/../../a")), PathBuf::from("/a"));
    }
}

use std::path::{Path, PathBuf};

pub struct Target {
    pub host: String,
    /// Nested groups (such as `group/sub/repo`) cannot fit in a fixed
    /// `(owner, repo)` pair.
    pub path: Vec<String>,
}

impl Target {
    pub fn path_str(&self) -> String {
        self.path.join("/")
    }

    pub fn https_url(&self) -> String {
        format!("https://{}/{}", self.host, self.path_str())
    }

    pub fn rel_path(&self) -> String {
        format!("{}/{}", self.host, self.path_str())
    }

    pub fn dest(&self, root: &Path) -> PathBuf {
        root.join(&self.host)
            .join(self.path.iter().collect::<PathBuf>())
    }
}

pub fn parse(spec: &str) -> Result<Target, String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("repository spec cannot be empty".to_string());
    }

    if let Some(rest) = strip_url_scheme(spec) {
        return from_parts(&split(strip_user(rest)), spec, true);
    }

    if let Some((host, path)) = split_scp_form(spec) {
        let mut parts = vec![host.to_string()];
        parts.extend(split(path));
        return from_parts(&parts, spec, true);
    }

    from_parts(&split(spec), spec, false)
}

fn strip_url_scheme(spec: &str) -> Option<&str> {
    ["https://", "http://", "ssh://", "git://"]
        .iter()
        .find_map(|scheme| spec.strip_prefix(scheme))
}

fn strip_user(s: &str) -> &str {
    match s.split_once('@') {
        Some((user, rest)) if !user.contains('/') => rest,
        _ => s,
    }
}

fn split_scp_form(spec: &str) -> Option<(&str, &str)> {
    let (user_and_host, path) = spec.split_once(':')?;
    if user_and_host.contains('/') || path.starts_with('/') {
        return None;
    }
    Some((strip_user(user_and_host), path))
}

fn split(s: &str) -> Vec<String> {
    s.trim_matches('/')
        .split('/')
        .filter(|p| !p.is_empty())
        .map(|p| p.to_string())
        .collect()
}

fn from_parts(parts: &[String], spec: &str, host_is_explicit: bool) -> Result<Target, String> {
    let mut parts = parts.to_vec();
    if let Some(last) = parts.last_mut()
        && let Some(stripped) = last.strip_suffix(".git")
    {
        *last = stripped.to_string();
    }
    parts.retain(|p| !p.is_empty());

    // `.` or `..` segments would allow a spec to escape the root directory.
    if parts.iter().any(|p| p == "." || p == "..") {
        return Err(format!(
            "relative traversal segment (`.` or `..`) is not allowed: {spec}"
        ));
    }

    // Segments starting with `-` could otherwise be mistaken for flags by `git`.
    if let Some(bad) = parts.iter().find(|p| p.starts_with('-')) {
        return Err(format!("path segment cannot begin with '-': {bad}"));
    }

    if host_is_explicit {
        if parts.len() < 3 {
            return Err(format!("expected at least host/owner/repo in spec: {spec}"));
        }
        let host = parts.remove(0);
        return Ok(Target { host, path: parts });
    }

    match parts.len() {
        0 | 1 => Err(format!("expected owner/repo in spec: {spec}")),
        2 => Ok(Target {
            host: "github.com".to_string(),
            path: parts,
        }),
        _ if !looks_like_host(&parts[0]) => {
            Err(format!("implicit host segment must contain '.': {spec}"))
        }
        _ => {
            let host = parts.remove(0);
            Ok(Target { host, path: parts })
        }
    }
}

/// Without requiring a dot, a three-part typo like `owner/repo/extra` would
/// be treated as host `owner`.
fn looks_like_host(component: &str) -> bool {
    component.contains('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(spec: &str) -> (String, String) {
        let t = parse(spec).expect(spec);
        let path = t.path_str();
        (t.host, path)
    }

    #[test]
    fn owner_repo() {
        assert_eq!(ok("cli/cli"), ("github.com".into(), "cli/cli".into()));
    }

    #[test]
    fn host_owner_repo() {
        assert_eq!(
            ok("gitlab.com/foo/bar"),
            ("gitlab.com".into(), "foo/bar".into())
        );
    }

    #[test]
    fn subgroup_keeps_depth() {
        assert_eq!(
            ok("gitlab.com/group/sub/repo"),
            ("gitlab.com".into(), "group/sub/repo".into())
        );
    }

    #[test]
    fn https_url() {
        assert_eq!(
            ok("https://github.com/cli/cli"),
            ("github.com".into(), "cli/cli".into())
        );
    }

    #[test]
    fn scp_url() {
        assert_eq!(
            ok("git@github.com:cli/cli.git"),
            ("github.com".into(), "cli/cli".into())
        );
    }

    #[test]
    fn ssh_url() {
        assert_eq!(
            ok("ssh://git@gitlab.com/group/sub/repo.git"),
            ("gitlab.com".into(), "group/sub/repo".into())
        );
    }

    #[test]
    fn dotless_three_parts_is_error() {
        assert!(parse("foo/bar/baz").is_err());
    }

    #[test]
    fn single_part_is_error() {
        assert!(parse("cli").is_err());
    }

    #[test]
    fn http_and_git_schemes_are_accepted() {
        assert_eq!(
            ok("http://github.com/cli/cli"),
            ("github.com".into(), "cli/cli".into())
        );
        assert_eq!(
            ok("git://github.com/cli/cli.git"),
            ("github.com".into(), "cli/cli".into())
        );
    }

    #[test]
    fn ssh_url_without_user() {
        assert_eq!(
            ok("ssh://gitlab.com/group/sub/repo"),
            ("gitlab.com".into(), "group/sub/repo".into())
        );
    }

    #[test]
    fn scp_form_without_user() {
        assert_eq!(
            ok("github.com:cli/cli"),
            ("github.com".into(), "cli/cli".into())
        );
    }

    #[test]
    fn surrounding_whitespace_and_trailing_slash_are_ignored() {
        assert_eq!(ok("  cli/cli  "), ("github.com".into(), "cli/cli".into()));
        assert_eq!(
            ok(" https://github.com/cli/cli/ "),
            ("github.com".into(), "cli/cli".into())
        );
    }

    #[test]
    fn dot_git_is_stripped_from_the_last_component_only() {
        assert_eq!(
            ok("github.com/own.git/repo.git"),
            ("github.com".into(), "own.git/repo".into())
        );
    }

    #[test]
    fn host_may_carry_a_port() {
        let t = parse("https://git.example.com:8443/a/b").unwrap();
        assert_eq!(t.host, "git.example.com:8443");
        assert_eq!(t.https_url(), "https://git.example.com:8443/a/b");
    }

    #[test]
    fn url_with_fewer_than_three_parts_is_error() {
        assert!(parse("https://github.com/cli").is_err());
        assert!(parse("git@github.com:cli").is_err());
    }

    #[test]
    fn empty_or_blank_spec_is_error() {
        assert!(parse("").is_err());
        assert!(parse("   ").is_err());
    }

    #[test]
    fn leading_dash_in_any_component_is_error() {
        assert!(parse("-a/b").is_err());
        assert!(parse("cli/-x").is_err());
        assert!(parse("https://github.com/cli/-x").is_err());
    }

    #[test]
    fn dot_components_are_errors() {
        for spec in [
            "../a/b",
            "a/..",
            "gitlab.com/../b",
            "gitlab.com/./b",
            "../a/b.git",
        ] {
            assert!(parse(spec).is_err(), "{spec}");
        }
    }
}

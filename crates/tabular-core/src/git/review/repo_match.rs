//! Mencocokkan merge request dengan repository yang dikenal Tabular (port
//! `utils/repoMatching.ts`). URL remote dinormalkan oleh
//! [`crate::repo_scan::repo_key`] (`host/group/repo`, huruf kecil), jadi di
//! sini hanya URL web MR yang perlu diurai.

/// Kunci repository yang punya remote jaringan (bukan `file:` atau `path:`).
pub fn is_remote_key(key: &str) -> bool {
    !key.starts_with("file:") && !key.starts_with("path:")
}

/// Path project MR (`group/sub/repo`, huruf kecil) dari URL web-nya: dipotong
/// di `/-/`, `/pull/` atau `/merge_requests/`. URL yang tidak terbaca jatuh ke
/// `repo_full_name`.
pub fn mr_project_path(url: &str, repo_full_name: &str) -> String {
    let from_url = url.split_once("://").and_then(|(_, rest)| {
        let (_, path) = rest.split_once('/')?;
        let path = path.split(['?', '#']).next().unwrap_or(path);
        let end = ["/-/", "/pull/", "/merge_requests/"]
            .iter()
            .filter_map(|m| path.find(m))
            .min()
            .unwrap_or(path.len());
        let project = path[..end].trim_matches('/');
        project.contains('/').then(|| project.to_lowercase())
    });
    from_url.unwrap_or_else(|| repo_full_name.trim_matches('/').to_lowercase())
}

/// MR milik salah satu repository `keys` (kunci `host/path`). Host tidak
/// dibandingkan: host SSH GitLab bisa berbeda dari host web-nya, dan GitLab
/// bisa dilayani di sub-path (`host/gitlab/group/repo`).
pub fn is_mr_in_repos<'a>(
    url: &str,
    repo_full_name: &str,
    keys: impl IntoIterator<Item = &'a str>,
) -> bool {
    let project = mr_project_path(url, repo_full_name);
    if project.is_empty() {
        return false;
    }
    let suffix = format!("/{project}");
    keys.into_iter()
        .any(|k| is_remote_key(k) && k.ends_with(&suffix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo_scan::repo_key;

    #[test]
    fn project_path_from_web_urls() {
        for (url, want) in [
            ("https://github.com/Owner/Repo/pull/12", "owner/repo"),
            (
                "https://gitlab.com/group/sub/repo/-/merge_requests/3",
                "group/sub/repo",
            ),
            (
                "https://gitlab.old/group/repo/merge_requests/3",
                "group/repo",
            ),
        ] {
            assert_eq!(mr_project_path(url, "x/y"), want);
        }
        assert_eq!(mr_project_path("not a url", "A/B"), "a/b");
    }

    #[test]
    fn matches_every_remote_form() {
        let mr = "https://gitlab.example.com/g/s/r/-/merge_requests/1";
        for remote in [
            "git@gitlab.example.com:G/s/r.git",
            "https://user:tok@gitlab.example.com/g/s/r.git",
            "https://gitlab.example.com/g/s/r/",
            "ssh://git@gitlab.example.com:2222/g/s/r.git",
            "https://gitlab.example.com/gitlab/g/s/r.git",
        ] {
            let key = repo_key(remote).expect(remote);
            assert!(is_mr_in_repos(mr, "", [key.as_str()]), "{remote}");
        }
    }

    #[test]
    fn matches_whole_path_segments_only() {
        let keys = ["github.com/owner/repo"];
        let hit = |url: &str| is_mr_in_repos(url, "", keys);
        assert!(hit("https://github.com/owner/repo/pull/1"));
        assert!(!hit("https://github.com/owner/other/pull/1"));
        assert!(!hit("https://github.com/wner/repo/pull/1"));
        assert!(!is_mr_in_repos(
            "https://github.com/owner/repo/pull/1",
            "",
            []
        ));
        assert!(!is_mr_in_repos("", "", keys));
        assert!(!is_mr_in_repos(
            "https://github.com/owner/repo/pull/1",
            "",
            ["file:/tmp/owner/repo", "path:/tmp/owner/repo"]
        ));
    }
}

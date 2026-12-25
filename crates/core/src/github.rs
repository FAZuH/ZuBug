//! The one reader of the ways a github.com repository or owner is written.

/// What follows the host in a reference to github.com: `https://`, `http://`
/// or no scheme, with or without `www.` and `:443`, or the `git@` and `ssh://`
/// clone forms. None for any other text.
pub fn path(text: &str) -> Option<&str> {
    if let Some(path) = ["git@github.com:", "ssh://git@github.com/"]
        .iter()
        .find_map(|prefix| strip(text, prefix))
    {
        return Some(path);
    }
    let rest = ["https://", "http://"]
        .iter()
        .find_map(|scheme| strip(text, scheme))
        .unwrap_or(text);
    let rest = strip(strip(rest, "www.").unwrap_or(rest), "github.com")?;
    rest.strip_prefix(":443").unwrap_or(rest).strip_prefix('/')
}

fn strip<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        .then(|| &text[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_recognised_form_leaves_the_path() {
        for host in [
            "github.com/",
            "https://github.com/",
            "http://github.com/",
            "www.github.com/",
            "github.com:443/",
            "HTTPS://WWW.GitHub.com:443/",
            "git@github.com:",
            "ssh://git@github.com/",
        ] {
            let text = format!("{host}Org-Alpha/Sample.git/");
            assert_eq!(path(&text), Some("Org-Alpha/Sample.git/"), "{text}");
        }
    }

    #[test]
    fn other_text_is_not_a_github_reference() {
        for text in [
            "",
            "org-alpha/sample",
            "github.com",
            "github.com:443",
            "github.com:8443/org-alpha/sample",
            "github.com.example.net/org-alpha/sample",
            "gist.github.com/org-alpha/sample",
            "git://github.com/org-alpha/sample",
            "git+https://github.com/org-alpha/sample",
            "https://user@github.com/org-alpha/sample",
            "git@www.github.com:org-alpha/sample",
            "wwwé.github.com/org-alpha/sample",
        ] {
            assert_eq!(path(text), None, "{text}");
        }
    }

    #[test]
    fn a_host_with_nothing_after_it_has_an_empty_path() {
        assert_eq!(path("https://github.com/"), Some(""));
    }
}

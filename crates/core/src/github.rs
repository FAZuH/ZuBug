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

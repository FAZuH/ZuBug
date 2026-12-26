//! The one gate for reviewer sessions: a route and method a reviewer may call.
//! Anything not listed is admin-only until someone adds it here.

use crate::httpd;
use crate::web::err_response;
use crate::webauth::Account;
use crate::webauth::Role;

/// Whether `segments` name an exact three-part finding ref after decoding.
pub(crate) fn three_part_ref(parts: &[&str]) -> bool {
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && *part != "." && *part != ".." && !part.contains('/'))
}

/// The reviewer route list from the #375 design. A route pair missing here is
/// refused for reviewers, so every new route is admin-only until listed.
pub(crate) fn reviewer_allowed(method: &str, segments: &[&str]) -> bool {
    match (method, segments) {
        ("GET", ["api", "auth", "me"]) => true,
        ("POST", ["api", "auth", "logout"]) => true,
        ("POST", ["api", "auth", "password"]) => true,
        ("GET", ["api", "findings"]) => true,
        ("GET", ["api", "findings", platform, handle, slug]) => {
            three_part_ref(&[*platform, *handle, *slug])
        }
        ("GET", ["api", "findings", platform, handle, slug, "review"]) => {
            three_part_ref(&[*platform, *handle, *slug])
        }
        ("GET" | "PUT", ["api", "files", "finding", platform, handle, slug]) => {
            three_part_ref(&[*platform, *handle, *slug])
        }
        _ => false,
    }
}

/// The single gate after a session check. Admin sessions pass every route; a
/// reviewer session passes only the listed route and method pairs.
pub(crate) fn gate(account: &Account, method: &str, path: &str) -> Result<(), httpd::Response> {
    if account.role == Role::Admin {
        return Ok(());
    }
    let owned = crate::web::path_segments(path);
    let segments: Vec<&str> = owned.iter().map(String::as_str).collect();
    if reviewer_allowed(method, &segments) {
        Ok(())
    } else {
        Err(err_response(403, "forbidden"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewer_route_list_is_method_and_ref_exact() {
        assert!(reviewer_allowed("GET", &["api", "auth", "me"]));
        assert!(!reviewer_allowed("POST", &["api", "auth", "me"]));
        assert!(reviewer_allowed("POST", &["api", "auth", "logout"]));
        assert!(reviewer_allowed("GET", &["api", "findings"]));
        assert!(reviewer_allowed(
            "GET",
            &["api", "findings", "hackerone", "acme", "leak"]
        ));
        assert!(!reviewer_allowed(
            "GET",
            &["api", "findings", "by-id", "abc"]
        ));
        assert!(!reviewer_allowed("GET", &["api", "findings", "leak"]));
        assert!(reviewer_allowed(
            "GET",
            &["api", "findings", "hackerone", "acme", "leak", "review"]
        ));
        assert!(reviewer_allowed(
            "GET",
            &["api", "files", "finding", "hackerone", "acme", "leak"]
        ));
        assert!(reviewer_allowed(
            "PUT",
            &["api", "files", "finding", "hackerone", "acme", "leak"]
        ));
        assert!(!reviewer_allowed(
            "POST",
            &["api", "files", "finding", "hackerone", "acme", "leak"]
        ));
        assert!(!reviewer_allowed(
            "GET",
            &["api", "files", "finding", "leak"]
        ));
        assert!(!reviewer_allowed(
            "GET",
            &["api", "findings", "hackerone/acme", "leak", "x"]
        ));
        assert!(!reviewer_allowed(
            "GET",
            &["api", "findings", ".", "acme", "leak"]
        ));
        assert!(!reviewer_allowed(
            "GET",
            &["api", "findings", "hackerone", "..", "leak"]
        ));
        assert!(!reviewer_allowed(
            "GET",
            &["api", "files", "finding", "hackerone/acme", "leak", "x"]
        ));
        assert!(!reviewer_allowed(
            "GET",
            &[
                "api",
                "findings",
                "hackerone",
                "acme",
                "leak",
                "evidence-zip"
            ]
        ));
        assert!(!reviewer_allowed("POST", &["api", "settings", "mcp-token"]));
        assert!(!reviewer_allowed("GET", &["api", "stats"]));
        assert!(!reviewer_allowed("GET", &["api", "auth", "check"]));
        assert!(!reviewer_allowed("GET", &["api", "some", "new", "route"]));
    }
}

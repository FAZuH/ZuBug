use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

use crate::git::git_line;
use crate::secrets::refuse_secrets;
use crate::store::{check_component, Store};
use crate::util::*;
use crate::{check_pos_count, leaf_help, parse_leaf, req_opt, zb, ParseErr, Spec, EMPTY_SPEC};

pub const WIKI_UPSTREAM: &str = "https://github.com/daffainfo/AllAboutBugBounty.git";
const WIKI_CLONE_NAME: &str = "all-about-bug-bounty";
const SEARCH_CAP: usize = 100;
const SEARCH_LINE_LIMIT: usize = 200;

pub fn resolve_cache_root() -> PathBuf {
    if let Ok(v) = std::env::var("ZUBUG_CACHE") {
        if !v.is_empty() {
            return resolve_path(Path::new(&v));
        }
    }
    resolve_path(&home_dir().join(".cache").join("zubug"))
}

pub fn wiki_clone_dir() -> PathBuf {
    resolve_cache_root().join("wiki").join(WIKI_CLONE_NAME)
}

pub fn slugify(stem: &str) -> String {
    stem.chars()
        .map(|c| c.to_ascii_lowercase())
        .collect::<String>()
        .replace(' ', "-")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiEntry {
    pub slug: String,
    pub path: String,
    pub category: String,
}

fn collect_markdown(dir: &Path, root: &Path, root_canon: Option<&Path>, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let is_dir = path
            .symlink_metadata()
            .map(|m| m.file_type().is_dir())
            .unwrap_or(false);
        if is_dir {
            if name != ".git" {
                collect_markdown(&path, root, root_canon, out);
            }
        } else if name.to_lowercase().ends_with(".md") {
            // Exclude symlinks escaping the clone root (same canonical-within rule as show).
            let is_symlink = path
                .symlink_metadata()
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false);
            if is_symlink {
                let escapes = match (std::fs::canonicalize(&path), root_canon) {
                    (Ok(canon), Some(rc)) => !canon.starts_with(rc),
                    _ => true,
                };
                if escapes {
                    continue;
                }
            }
            out.push(path.strip_prefix(root).unwrap_or(&path).to_path_buf());
        }
    }
}

pub fn list_markdown(root: &Path) -> Vec<WikiEntry> {
    let mut rels = vec![];
    if root.is_dir() {
        let root_canon = std::fs::canonicalize(root).ok();
        collect_markdown(root, root, root_canon.as_deref(), &mut rels);
    }
    let mut entries: Vec<WikiEntry> = rels
        .iter()
        .map(|rel| {
            let rel_str = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let file_name = rel
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let stem = file_name
                .strip_suffix(".md")
                .or_else(|| file_name.strip_suffix(".MD"))
                .unwrap_or(&file_name);
            let category = if rel.components().count() > 1 {
                rel.components()
                    .next()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .unwrap_or_else(|| "class".to_string())
            } else {
                "class".to_string()
            };
            WikiEntry {
                slug: slugify(stem),
                path: rel_str,
                category,
            }
        })
        .collect();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries
}

pub fn resolve_relpath(root: &Path, input: &str) -> Res<PathBuf> {
    let root_norm = normalize_lexical(&resolve_path(root));
    let text = input.trim();
    if text.is_empty() {
        return zb_err("empty wiki path");
    }
    if text.contains('\\') {
        return zb_err(format!(
            "invalid wiki path: {} (backslash separators are not allowed)",
            mask_value_str(text)
        ));
    }
    let rel = Path::new(text);
    if rel.is_absolute() {
        return zb_err(format!(
            "invalid wiki path: {} (absolute paths are not allowed)",
            mask_value_str(text)
        ));
    }
    for component in rel.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir => {
                return zb_err(format!(
                    "invalid wiki path: {} ('..' segments are not allowed)",
                    mask_value_str(text)
                ));
            }
            Component::RootDir | Component::Prefix(_) => {
                return zb_err(format!(
                    "invalid wiki path: {} (absolute paths are not allowed)",
                    mask_value_str(text)
                ));
            }
        }
    }
    let joined = normalize_lexical(&root_norm.join(rel));
    if !joined.starts_with(&root_norm) {
        return zb_err(format!(
            "invalid wiki path: {} (escapes the wiki clone)",
            mask_value_str(text)
        ));
    }
    Ok(joined)
}

fn canonical_within(root: &Path, candidate: &Path) -> Res<PathBuf> {
    let root_canon = std::fs::canonicalize(root)
        .map_err(|e| format!("{}: {}", root.display(), os_error_text(&e)))?;
    let canon = std::fs::canonicalize(candidate)
        .map_err(|e| format!("{}: {}", candidate.display(), os_error_text(&e)))?;
    if !canon.starts_with(&root_canon) {
        return zb_err(format!(
            "refusing to read {}: it resolves outside the wiki clone",
            candidate.display()
        ));
    }
    Ok(canon)
}

fn strip_md_suffix(text: &str) -> &str {
    let bytes = text.as_bytes();
    if bytes.len() >= 3 && bytes[bytes.len() - 3..].eq_ignore_ascii_case(b".md") {
        &text[..text.len() - 3]
    } else {
        text
    }
}

pub fn resolve_show_target(root: &Path, input: &str) -> Res<PathBuf> {
    if !root.is_dir() {
        return zb_err(format!(
            "wiki clone not present at {}; run zb wiki init first",
            root.display()
        ));
    }
    let text = input.trim();
    if text.contains('/') {
        let candidate = resolve_relpath(root, text)?;
        if !candidate.is_file() {
            return zb_err(format!(
                "wiki file not found: {} (try zb wiki list)",
                mask_value_str(text)
            ));
        }
        return canonical_within(root, &candidate);
    }
    let want = slugify(strip_md_suffix(text));
    let entries = list_markdown(root);
    let matches: Vec<&WikiEntry> = entries.iter().filter(|e| e.slug == want).collect();
    match matches.len() {
        0 => zb_err(format!(
            "wiki file not found: {} (try zb wiki list)",
            mask_value_str(text)
        )),
        1 => canonical_within(root, &root.join(&matches[0].path)),
        _ => {
            let paths: Vec<&str> = matches.iter().map(|e| e.path.as_str()).collect();
            zb_err(format!(
                "ambiguous wiki slug: {} matches {}",
                mask_value_str(text),
                paths.join(", ")
            ))
        }
    }
}

fn truncate_for_search(line: &str, match_char_pos: usize) -> String {
    if line.chars().count() <= SEARCH_LINE_LIMIT {
        return line.to_string();
    }
    let chars: Vec<char> = line.chars().collect();
    let start = match_char_pos
        .saturating_sub(60)
        .min(chars.len().saturating_sub(SEARCH_LINE_LIMIT));
    let end = (start + SEARCH_LINE_LIMIT).min(chars.len());
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}

pub fn search_markdown(root: &Path, query: &str) -> Res<(Vec<String>, usize)> {
    if query.is_empty() {
        return zb_err("empty search query");
    }
    let needle = query.to_lowercase();
    let mut hits: Vec<String> = vec![];
    let mut total: usize = 0;
    for entry in list_markdown(root) {
        let path = root.join(&entry.path);
        let Ok(canon) = canonical_within(root, &path) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&canon) else {
            continue;
        };
        for (idx, line) in text.lines().enumerate() {
            let lower = line.to_lowercase();
            if let Some(byte_pos) = lower.find(&needle) {
                total += 1;
                if hits.len() < SEARCH_CAP {
                    let char_pos = lower[..byte_pos].chars().count();
                    let shown = truncate_for_search(line, char_pos);
                    hits.push(format!("{}:{}:{}", entry.path, idx + 1, shown));
                }
            }
        }
    }
    Ok((hits, total))
}

fn is_git_repo(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let Ok(top) = git_line(dir, &["rev-parse", "--show-toplevel"]) else {
        return false;
    };
    match (std::fs::canonicalize(dir), std::fs::canonicalize(&top)) {
        (Ok(d), Ok(t)) => d == t,
        _ => false,
    }
}

fn dir_is_empty(dir: &Path) -> bool {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_none(),
        Err(_) => false,
    }
}

pub fn wiki_status_value(dir: &Path) -> Value {
    let abs = resolve_path(dir);
    let present = is_git_repo(&abs);
    let commit = if present {
        git_line(&abs, &["rev-parse", "HEAD"]).ok()
    } else {
        None
    };
    let commit_short = if present {
        git_line(&abs, &["rev-parse", "--short", "HEAD"]).ok()
    } else {
        None
    };
    let remote = if present {
        git_line(&abs, &["remote", "get-url", "origin"]).ok()
    } else {
        None
    };
    let dirty = if present {
        git_line(&abs, &["status", "--porcelain"])
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    } else {
        false
    };
    json!({
        "present": present,
        "path": abs.display().to_string(),
        "commit": commit,
        "commit_short": commit_short,
        "remote": remote,
        "dirty": dirty,
        "files": list_markdown(&abs).len(),
    })
}

fn unique_tmp_name() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(".all-about-bug-bounty.tmp-{}-{}", std::process::id(), nanos)
}

pub fn wiki_init_into(clone_dir: &Path, upstream: &str) -> Res<Value> {
    let target = resolve_path(clone_dir);
    if is_git_repo(&target) {
        return Ok(wiki_status_value(&target));
    }
    if target.exists() && !(target.is_dir() && dir_is_empty(&target)) {
        return zb_err(format!(
            "refusing to clone wiki into {}: path exists and is not a wiki git clone; move or remove it, or point ZUBUG_CACHE elsewhere",
            target.display()
        ));
    }
    let parent = target
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&parent).map_err(|e| os_error_text(&e))?;
    let tmp_name = unique_tmp_name();
    let clone_result = git_line(&parent, &["clone", upstream, &tmp_name]);
    let tmp_dir = parent.join(&tmp_name);
    if let Err(e) = clone_result {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return zb_err(format!("wiki clone failed: {}", e));
    }
    match std::fs::rename(&tmp_dir, &target) {
        Ok(()) => Ok(wiki_status_value(&target)),
        Err(_) => {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            if is_git_repo(&target) {
                return Ok(wiki_status_value(&target));
            }
            zb_err(format!(
                "wiki clone failed: cannot move clone into {}",
                target.display()
            ))
        }
    }
}

pub fn wiki_pull_in(clone_dir: &Path) -> Res<Value> {
    let target = resolve_path(clone_dir);
    if !is_git_repo(&target) {
        return zb_err(format!(
            "wiki clone not present at {}; run zb wiki init first",
            target.display()
        ));
    }
    let porcelain = git_line(&target, &["status", "--porcelain"])?;
    if !porcelain.trim().is_empty() {
        return zb_err(format!(
            "wiki clone at {} is dirty; refusing to pull (no force)",
            target.display()
        ));
    }
    git_line(&target, &["pull", "--ff-only"])?;
    Ok(wiki_status_value(&target))
}

fn notes_dir(store: &Store) -> PathBuf {
    store.root.join("wiki-notes")
}

fn note_path(dir: &Path, slug: &str) -> Res<PathBuf> {
    let slug = check_component("slug", slug)?;
    Ok(dir.join(format!("{}.md", slug)))
}

pub fn note_add(dir: &Path, slug: &str, text: &str, now: &str) -> Res<PathBuf> {
    let path = note_path(dir, slug)?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return zb_err("empty wiki note text");
    }
    refuse_secrets(&Value::String(trimmed.to_string()))?;
    std::fs::create_dir_all(dir).map_err(|e| os_error_text(&e))?;
    let mut existing = if path.is_file() {
        std::fs::read_to_string(&path).map_err(|e| os_error_text(&e))?
    } else {
        String::new()
    };
    if !existing.is_empty() && !existing.ends_with('\n') {
        existing.push('\n');
    }
    existing.push_str(&format!("- {} {}\n", now, trimmed));
    atomic_write(&path, &existing)?;
    Ok(path)
}

pub fn note_list(dir: &Path) -> Vec<String> {
    let mut slugs = vec![];
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(stem) = name.strip_suffix(".md") {
                slugs.push(stem.to_string());
            }
        }
    }
    slugs.sort();
    slugs
}

pub fn note_read(dir: &Path, slug: &str) -> Res<String> {
    let path = note_path(dir, slug)?;
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            zb_err(format!("wiki note not found: {}", mask_value_str(slug)))
        }
        Err(e) => zb_err(format!("{}: {}", path.display(), os_error_text(&e))),
    }
}

pub fn note_remove(dir: &Path, slug: &str) -> Res<PathBuf> {
    let path = note_path(dir, slug)?;
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            zb_err(format!("wiki note not found: {}", mask_value_str(slug)))
        }
        Err(e) => zb_err(format!("{}: {}", path.display(), os_error_text(&e))),
    }
}

const JSON_SPEC: Spec = Spec {
    values: &[],
    bools: &["json"],
    multis: &[],
};

fn wiki_group_help() -> String {
    crate::help_text(
        "wiki [-h] {status,init,pull,list,show,search,note} ...",
        "wiki subcommands: status, init, pull, list, show, search, note",
        "  status              clone presence and pin (JSON; absent clone exits 0)\n  init                clone the upstream wiki if absent (idempotent)\n  pull                fast-forward the clone (refuses dirty/diverged)\n  list                markdown files as {slug, path, category} JSON\n  show <slug-or-path> print one wiki file verbatim\n  search <query>      case-insensitive substring search (path:line:match)\n  note add|list|show|remove   own-words notes under <store>/wiki-notes/\n",
    )
}

fn cmd_wiki_status() -> Res<i32> {
    print_json(&wiki_status_value(&wiki_clone_dir()));
    Ok(0)
}

fn cmd_wiki_init() -> Res<i32> {
    print_json(&wiki_init_into(&wiki_clone_dir(), WIKI_UPSTREAM)?);
    Ok(0)
}

fn cmd_wiki_pull() -> Res<i32> {
    print_json(&wiki_pull_in(&wiki_clone_dir())?);
    Ok(0)
}

fn cmd_wiki_list() -> Res<i32> {
    let dir = wiki_clone_dir();
    if !dir.is_dir() {
        eprintln!(
            "zb: wiki clone not present at {}; run zb wiki init",
            dir.display()
        );
        println!("[]");
        return Ok(0);
    }
    let entries: Vec<Value> = list_markdown(&dir)
        .iter()
        .map(|e| json!({"slug": e.slug, "path": e.path, "category": e.category}))
        .collect();
    print_json(&Value::Array(entries));
    Ok(0)
}

fn cmd_wiki_show(target: &str) -> Res<i32> {
    let dir = wiki_clone_dir();
    let path = resolve_show_target(&dir, target)?;
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("{}: {}", path.display(), os_error_text(&e)))?;
    print!("{}", text);
    Ok(0)
}

fn cmd_wiki_search(query: &str) -> Res<i32> {
    let dir = wiki_clone_dir();
    if !dir.is_dir() {
        return zb_err(format!(
            "wiki clone not present at {}; run zb wiki init first",
            dir.display()
        ));
    }
    let (hits, total) = search_markdown(&dir, query)?;
    for hit in &hits {
        println!("{}", hit);
    }
    if total > hits.len() {
        println!(
            "... and {} more matches ({} total, showing first {})",
            total - hits.len(),
            total,
            hits.len()
        );
    }
    Ok(0)
}

fn cmd_wiki_note(store: &Store, rest: &[String]) -> Result<i32, ParseErr> {
    if rest.is_empty() {
        return Err(ParseErr::Error(
            "the following arguments are required: subcommand".to_string(),
        ));
    }
    if rest[0] == "-h" || rest[0] == "--help" {
        return Err(ParseErr::Help(leaf_help(
            "wiki note",
            "{add,list,show,remove} ...",
            "  Own-words overlay notes at <store>/wiki-notes/<slug>.md.\n",
        )));
    }
    let sub = rest[0].clone();
    let sub_rest: Vec<String> = rest[1..].to_vec();
    let dir = notes_dir(store);
    match sub.as_str() {
        "add" => {
            let spec = Spec {
                values: &["text"],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help("wiki note add", "slug --text TEXT", ""),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["slug"])?;
            let text = req_opt(&parsed, "text")?;
            zb((|| -> Res<i32> {
                let slug = check_component("slug", &parsed.pos[0])?;
                let path = note_add(&dir, &slug, &text, &utc_now())?;
                print_json(&json!({"slug": slug, "path": path.display().to_string()}));
                Ok(0)
            })())
        }
        "list" => {
            let parsed = parse_leaf(
                &sub_rest,
                JSON_SPEC,
                leaf_help("wiki note list", "[--json]", ""),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb((|| -> Res<i32> {
                let notes: Vec<Value> = note_list(&dir).iter().map(|slug| json!({"slug": slug, "path": dir.join(format!("{}.md", slug)).display().to_string()})).collect();
                print_json(&Value::Array(notes));
                Ok(0)
            })())
        }
        "show" => {
            let parsed = parse_leaf(
                &sub_rest,
                EMPTY_SPEC,
                leaf_help("wiki note show", "slug", ""),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["slug"])?;
            zb((|| -> Res<i32> {
                print!("{}", note_read(&dir, &parsed.pos[0])?);
                Ok(0)
            })())
        }
        "remove" => {
            let parsed = parse_leaf(
                &sub_rest,
                JSON_SPEC,
                leaf_help("wiki note remove", "slug", ""),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["slug"])?;
            zb((|| -> Res<i32> {
                let slug = check_component("slug", &parsed.pos[0])?;
                note_remove(&dir, &slug)?;
                print_json(&json!({"slug": slug, "removed": true}));
                Ok(0)
            })())
        }
        _ => Err(ParseErr::Error(format!(
            "argument note_command: invalid choice: {}",
            crate::echo_mask(&sub)
        ))),
    }
}

pub fn cmd_wiki(store: &Store, rest: &[String]) -> Result<i32, ParseErr> {
    if rest.is_empty() {
        return Err(ParseErr::Error(
            "the following arguments are required: subcommand".to_string(),
        ));
    }
    if rest[0] == "-h" || rest[0] == "--help" {
        return Err(ParseErr::Help(wiki_group_help()));
    }
    let sub = rest[0].clone();
    let sub_rest: Vec<String> = rest[1..].to_vec();
    match sub.as_str() {
        "status" => {
            let parsed = parse_leaf(
                &sub_rest,
                JSON_SPEC,
                leaf_help("wiki status", "[--json]", ""),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_wiki_status())
        }
        "init" => {
            let parsed = parse_leaf(&sub_rest, JSON_SPEC, leaf_help("wiki init", "[--json]", ""))?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_wiki_init())
        }
        "pull" => {
            let parsed = parse_leaf(&sub_rest, JSON_SPEC, leaf_help("wiki pull", "[--json]", ""))?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_wiki_pull())
        }
        "list" => {
            let parsed = parse_leaf(&sub_rest, JSON_SPEC, leaf_help("wiki list", "[--json]", ""))?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_wiki_list())
        }
        "show" => {
            let parsed = parse_leaf(
                &sub_rest,
                EMPTY_SPEC,
                leaf_help("wiki show", "slug-or-relpath", ""),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["slug-or-relpath"])?;
            zb(cmd_wiki_show(&parsed.pos[0]))
        }
        "search" => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help("wiki search", "query", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["query"])?;
            zb(cmd_wiki_search(&parsed.pos[0]))
        }
        "note" => cmd_wiki_note(store, &sub_rest),
        _ => {
            if sub.starts_with('-') {
                Err(ParseErr::Error(format!(
                    "unrecognized arguments: {}",
                    crate::echo_mask(&sub)
                )))
            } else {
                Err(ParseErr::Error(format!(
                    "argument wiki_command: invalid choice: {}",
                    crate::echo_mask(&sub)
                )))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn scratch(tag: &str) -> PathBuf {
        static CTR: AtomicU64 = AtomicU64::new(0);
        let n = CTR.fetch_add(1, Ordering::SeqCst);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/wiki-unit")
            .join(format!("{}-{}-{}", tag, std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn fixture_clone(tag: &str) -> PathBuf {
        let root = scratch(tag);
        std::fs::create_dir_all(root.join("Misc")).unwrap();
        std::fs::write(
            root.join("Insecure Direct Object References.md"),
            "# Insecure Direct Object References\n\nSwap the id.\n",
        )
        .unwrap();
        std::fs::write(root.join("README.md"), "# Wiki\n").unwrap();
        std::fs::write(
            root.join("Misc/JWT Vulnerabilities.md"),
            "# JWT\ntokens tokens\n",
        )
        .unwrap();
        git(&root, &["init", "-q"]);
        root
    }

    #[test]
    fn slugify_lowercases_and_dashes_spaces() {
        assert_eq!(slugify("SQL Injection"), "sql-injection");
        assert_eq!(slugify("CVE-2021-36873"), "cve-2021-36873");
        assert_eq!(
            slugify("Insecure Direct Object References"),
            "insecure-direct-object-references"
        );
    }

    #[test]
    fn resolve_relpath_accepts_inside_and_refuses_escapes() {
        let root = PathBuf::from("/wiki-root");
        assert_eq!(
            resolve_relpath(&root, "Misc/JWT Vulnerabilities.md").unwrap(),
            PathBuf::from("/wiki-root/Misc/JWT Vulnerabilities.md")
        );
        assert!(resolve_relpath(&root, "./README.md").is_ok());
        for bad in [
            "/etc/passwd",
            "../secret.md",
            "Misc/../../secret.md",
            "..",
            "",
            "Misc\\..\\secret.md",
        ] {
            assert!(
                resolve_relpath(&root, bad).is_err(),
                "must refuse {:?}",
                bad
            );
        }
    }

    #[test]
    fn list_markdown_enumerates_slug_path_category() {
        let root = fixture_clone("list");
        let entries = list_markdown(&root);
        assert_eq!(entries.len(), 3, "{:?}", entries);
        let idor = entries
            .iter()
            .find(|e| e.slug == "insecure-direct-object-references")
            .expect("idor entry");
        assert_eq!(idor.path, "Insecure Direct Object References.md");
        assert_eq!(idor.category, "class");
        let jwt = entries
            .iter()
            .find(|e| e.slug == "jwt-vulnerabilities")
            .unwrap();
        assert_eq!(jwt.category, "Misc");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn show_resolves_slug_and_relpath_and_refuses_traversal() {
        let root = fixture_clone("show");
        let by_slug = resolve_show_target(&root, "insecure-direct-object-references").unwrap();
        assert!(by_slug.ends_with("Insecure Direct Object References.md"));
        let by_path = resolve_show_target(&root, "Misc/JWT Vulnerabilities.md").unwrap();
        assert!(by_path.ends_with("JWT Vulnerabilities.md"));
        let err = resolve_show_target(&root, "../outside.md").unwrap_err();
        assert!(err.contains(".."), "{}", err);
        let err = resolve_show_target(&root, "no-such-slug").unwrap_err();
        assert!(err.contains("not found"), "{}", err);
        let absent = scratch("show-absent");
        let _ = std::fs::remove_dir_all(&absent);
        let err = resolve_show_target(&absent, "readme").unwrap_err();
        assert!(err.contains("not present"), "{}", err);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn show_refuses_symlink_escaping_clone() {
        let root = fixture_clone("symlink");
        let outside = scratch("symlink-outside");
        std::fs::write(outside.join("secret.md"), "secret\n").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.md"), root.join("Linked.md")).unwrap();
        let slugs: Vec<String> = list_markdown(&root)
            .iter()
            .map(|e| e.slug.clone())
            .collect();
        assert!(
            !slugs.iter().any(|s| s == "linked"),
            "escaping symlink excluded from list: {:?}",
            slugs
        );
        let err = resolve_show_target(&root, "linked").unwrap_err();
        assert!(err.contains("not found"), "{}", err);
        let err = resolve_show_target(&root, "./Linked.md").unwrap_err();
        assert!(err.contains("outside"), "{}", err);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn search_caps_at_100_and_reports_total() {
        let root = scratch("search");
        let mut body = String::from("# Many\n");
        for i in 0..150 {
            body.push_str(&format!("line {} needle here\n", i));
        }
        body.push_str(&"x".repeat(300));
        body.push_str(" needle tail\n");
        std::fs::write(root.join("Many.md"), body).unwrap();
        let (hits, total) = search_markdown(&root, "NEEDLE").unwrap();
        assert_eq!(total, 151);
        assert_eq!(hits.len(), 100);
        assert!(hits[0].starts_with("Many.md:2:"), "{}", hits[0]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn status_absent_is_present_false() {
        let dir = scratch("status-absent").join("missing");
        let value = wiki_status_value(&dir);
        assert_eq!(value["present"], json!(false));
        assert!(value["path"].as_str().unwrap().ends_with("missing"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn init_failure_leaves_no_partial_clone() {
        let base = scratch("init-fail");
        let target = base.join("wiki").join("all-about-bug-bounty");
        let err = wiki_init_into(&target, "file:///nonexistent-wiki-upstream.git").unwrap_err();
        assert!(err.contains("clone failed"), "{}", err);
        assert!(!target.exists());
        let leftovers: Vec<_> = std::fs::read_dir(target.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            leftovers.iter().all(|n| !n.contains(".tmp-")),
            "{:?}",
            leftovers
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn init_existing_clone_is_idempotent_report() {
        let root = fixture_clone("init-present");
        let value = wiki_init_into(&root, "file:///nonexistent-wiki-upstream.git").unwrap();
        assert_eq!(value["present"], json!(true));
        assert_eq!(value["files"], json!(3));
        let _ = std::fs::remove_dir_all(&root);
    }

    fn make_source_repo(base: &Path) -> PathBuf {
        let source = base.join("source");
        std::fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q"]);
        std::fs::write(source.join("A.md"), "# A\n").unwrap();
        git(&source, &["add", "-A"]);
        git(
            &source,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-qm",
                "one",
            ],
        );
        source
    }

    #[test]
    fn init_clones_into_existing_empty_dir() {
        let base = scratch("init-empty");
        let source = make_source_repo(&base);
        let target = base.join("wiki").join("all-about-bug-bounty");
        std::fs::create_dir_all(&target).unwrap();
        let value = wiki_init_into(&target, source.to_str().unwrap()).unwrap();
        assert_eq!(value["present"], json!(true));
        assert!(target.join("A.md").is_file());
        assert!(target.join(".git").is_dir());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn init_refuses_nonrepo_dir_and_regular_file() {
        let base = scratch("init-refuse");
        let source = make_source_repo(&base);
        let dir_target = base.join("wiki").join("occupied");
        std::fs::create_dir_all(&dir_target).unwrap();
        std::fs::write(dir_target.join("keep.md"), "# keep\n").unwrap();
        let err = wiki_init_into(&dir_target, source.to_str().unwrap()).unwrap_err();
        assert!(err.contains("ZUBUG_CACHE"), "{}", err);
        assert_eq!(
            std::fs::read_to_string(dir_target.join("keep.md")).unwrap(),
            "# keep\n"
        );
        assert!(!dir_target.join(".git").exists());

        let file_target = base.join("wiki").join("a-file");
        std::fs::create_dir_all(file_target.parent().unwrap()).unwrap();
        std::fs::write(&file_target, "not a dir\n").unwrap();
        let err = wiki_init_into(&file_target, source.to_str().unwrap()).unwrap_err();
        assert!(err.contains("ZUBUG_CACHE"), "{}", err);
        assert_eq!(
            std::fs::read_to_string(&file_target).unwrap(),
            "not a dir\n"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn pull_refuses_plain_subdir_inside_parent_repo_without_touching_parent() {
        let base = scratch("pull-parent");
        let plain = base.join("all-about-bug-bounty");
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::write(plain.join("keep.md"), "# keep\n").unwrap();
        git(&base, &["init", "-q"]);
        std::fs::write(base.join("top.md"), "# top\n").unwrap();
        git(&base, &["add", "-A"]);
        git(
            &base,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-qm",
                "one",
            ],
        );
        let head_before = git_line(&base, &["rev-parse", "HEAD"]).unwrap();
        let status_before = git_line(&base, &["status", "--porcelain"]).unwrap_or_default();
        let err = wiki_pull_in(&plain).unwrap_err();
        assert!(err.contains("not present"), "{}", err);
        assert!(err.contains("wiki init"), "{}", err);
        assert_eq!(
            git_line(&base, &["rev-parse", "HEAD"]).unwrap(),
            head_before
        );
        assert_eq!(
            git_line(&base, &["status", "--porcelain"]).unwrap_or_default(),
            status_before
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn status_plain_dir_without_repo_is_not_present() {
        let root = scratch("status-plain");
        std::fs::write(root.join("README.md"), "# Wiki\n").unwrap();
        let value = wiki_status_value(&root);
        assert_eq!(value["present"], json!(false));
        assert_eq!(value["commit"], Value::Null);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn show_ambiguous_slug_names_both_matches() {
        let root = scratch("ambiguous");
        std::fs::create_dir_all(root.join("Alpha")).unwrap();
        std::fs::create_dir_all(root.join("Beta")).unwrap();
        std::fs::write(root.join("Alpha/Thing.md"), "# Alpha\n").unwrap();
        std::fs::write(root.join("Beta/Thing.md"), "# Beta\n").unwrap();
        let err = resolve_show_target(&root, "thing").unwrap_err();
        assert!(err.contains("ambiguous"), "{}", err);
        assert!(err.contains("Alpha/Thing.md"), "{}", err);
        assert!(err.contains("Beta/Thing.md"), "{}", err);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pull_refuses_absent_and_dirty_and_fast_forwards() {
        let absent_base = scratch("pull-absent");
        let absent = absent_base.join("missing");
        let err = wiki_pull_in(&absent).unwrap_err();
        assert!(err.contains("wiki init"), "{}", err);
        let _ = std::fs::remove_dir_all(&absent_base);

        let base = scratch("pull");
        let source = base.join("source");
        std::fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q"]);
        std::fs::write(source.join("A.md"), "# A\n").unwrap();
        git(&source, &["add", "-A"]);
        git(
            &source,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-qm",
                "one",
            ],
        );
        let clone = base.join("clone");
        let out = std::process::Command::new("git")
            .args([
                "clone",
                "-q",
                source.to_str().unwrap(),
                clone.to_str().unwrap(),
            ])
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .expect("git clone");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );

        std::fs::write(clone.join("A.md"), "# dirty\n").unwrap();
        let err = wiki_pull_in(&clone).unwrap_err();
        assert!(err.contains("dirty"), "{}", err);
        git(&clone, &["checkout", "-q", "--", "A.md"]);

        std::fs::write(source.join("B.md"), "# B\n").unwrap();
        git(&source, &["add", "-A"]);
        git(
            &source,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-qm",
                "two",
            ],
        );
        let value = wiki_pull_in(&clone).unwrap();
        assert_eq!(value["present"], json!(true));
        assert!(clone.join("B.md").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn notes_crud_roundtrip_on_isolated_dir() {
        let dir = scratch("notes").join("wiki-notes");
        let path = note_add(&dir, "idor", "first observation", "2026-01-01T00:00:00Z").unwrap();
        assert!(path.ends_with("idor.md"));
        note_add(&dir, "idor", "second observation", "2026-01-02T00:00:00Z").unwrap();
        let text = note_read(&dir, "idor").unwrap();
        assert!(
            text.contains("- 2026-01-01T00:00:00Z first observation"),
            "{}",
            text
        );
        assert!(
            text.contains("- 2026-01-02T00:00:00Z second observation"),
            "{}",
            text
        );
        assert_eq!(note_list(&dir), vec!["idor".to_string()]);
        note_remove(&dir, "idor").unwrap();
        assert!(note_read(&dir, "idor").is_err());
        assert!(note_remove(&dir, "idor").is_err());
        assert!(note_add(&dir, "../escape", "x", "2026-01-01T00:00:00Z").is_err());
        assert!(note_add(&dir, "ok-slug", "   ", "2026-01-01T00:00:00Z").is_err());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(test)]
mod tear_tests {
    use super::*;
    use tear_pbt::prelude::*;

    fn notes_prop_dir() -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/tear-pbt/wiki-notes-prop");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tear_pbt::test]
    fn slugify_is_idempotent_and_normalized() {
        let gen = gens::string().max_len(24);
        property(gen, |cx, s: String| {
            cx.collect(format!("{}", s.chars().count()));
            let once = slugify(&s);
            prop_assert_eq!(slugify(&once), once);
            prop_assert!(!once.contains(' '));
            prop_assert_eq!(once.chars().all(|c| !c.is_ascii_uppercase()), true);
        })
        .check();
    }

    #[tear_pbt::test]
    fn resolve_relpath_never_escapes_root() {
        let root = PathBuf::from("/wiki-root");
        let gen = gens::one_of([
            gens::string().max_len(24),
            gens::constant_from([
                "../secret.md",
                "/etc/passwd",
                "Misc/../../secret.md",
                "..",
                "a/b.md",
                "README.md",
            ])
            .map(|s| s.to_string()),
            gens::tuple((gens::string().max_len(6), gens::string().max_len(6)))
                .map(|(a, b)| format!("{}/{}", a, b)),
        ]);
        property(gen, |cx, s: String| {
            cx.collect(format!("{}", s.len()));
            for bad in ["../secret.md", "/etc/passwd", "Misc/../../secret.md", ".."] {
                prop_assert!(resolve_relpath(&root, bad).is_err());
            }
            if let Ok(path) = resolve_relpath(&root, &s) {
                prop_assert!(path.starts_with("/wiki-root"));
                prop_assert!(!path.components().any(|c| matches!(c, Component::ParentDir)));
            }
        })
        .check();
    }

    #[tear_pbt::test]
    fn note_add_remove_roundtrip_invariant() {
        let slug_gen = gens::one_of([
            gens::constant_from(["idor", "sql-injection", "x"]).map(|s| s.to_string()),
            gens::alphanumeric().max_len(8).map(|s| format!("n{}", s)),
        ]);
        let text_gen = gens::one_of([
            gens::constant_from(["observed token in id param", "second probe differs"])
                .map(|s| s.to_string()),
            gens::alphanumeric()
                .max_len(10)
                .map(|s| format!("probe{}", s)),
        ]);
        let gen = gens::tuple((slug_gen, text_gen.clone(), text_gen));
        property(
            gen,
            |cx, (slug, first, second): (String, String, String)| {
                cx.collect(slug.clone());
                let dir = notes_prop_dir();
                note_add(&dir, &slug, &first, "2026-01-01T00:00:00Z").unwrap();
                let shown = note_read(&dir, &slug).unwrap();
                prop_assert!(shown.contains(first.trim()));
                note_add(&dir, &slug, &second, "2026-01-02T00:00:00Z").unwrap();
                let shown = note_read(&dir, &slug).unwrap();
                prop_assert!(shown.contains(first.trim()));
                prop_assert!(shown.contains(second.trim()));
                prop_assert_eq!(note_list(&dir), vec![slug.clone()]);
                note_remove(&dir, &slug).unwrap();
                prop_assert!(note_read(&dir, &slug).is_err());
                prop_assert!(note_remove(&dir, &slug).is_err());
                prop_assert!(note_list(&dir).is_empty());
            },
        )
        .check();
    }
}

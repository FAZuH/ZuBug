use serde_json::Value;
use std::collections::BTreeSet;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use crate::git::git_line;
use crate::misc::{load_config, save_config};
use crate::store::*;
use crate::util::*;

pub const WORKSPACE_LINKS: &[(&str, &str)] = &[
    ("AGENTS.md", "AGENTS.md"),
    (".opencode/agents", "agents"),
    (".opencode/commands", "commands"),
    (".opencode/plugins", "plugins"),
    (".agents/skills", "skills"),
];

pub const FULL_PROFILE: &str = "full";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileDef {
    pub name: String,
    pub files: Vec<String>,
    pub agents: Vec<String>,
    pub commands: Vec<String>,
    pub plugins: Vec<String>,
    pub skills: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileSelection {
    Full,
    Named(ProfileDef),
}

impl ProfileSelection {
    pub fn name(&self) -> &str {
        match self {
            ProfileSelection::Full => FULL_PROFILE,
            ProfileSelection::Named(def) => &def.name,
        }
    }

    pub fn is_full(&self) -> bool {
        matches!(self, ProfileSelection::Full)
    }
}

pub fn valid_profile_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

pub fn resolve_profile_name(
    explicit: Option<&str>,
    env: Option<&str>,
    marker: Option<&str>,
    config: Option<&str>,
) -> String {
    for candidate in [explicit, env, marker, config] {
        if let Some(value) = candidate {
            if !value.is_empty() {
                return value.to_string();
            }
        }
    }
    FULL_PROFILE.to_string()
}

pub fn requested_profile_env() -> Option<String> {
    std::env::var("ZB_PROFILE")
        .ok()
        .filter(|value| !value.is_empty())
}

fn stored_marker_profile(workspace: &Path) -> Option<String> {
    let marker = workspace.join(".zubug");
    if !marker.is_file() {
        return None;
    }
    get_str(&marker_data(&marker), "profile").filter(|value| !value.is_empty())
}

pub fn stored_selection(
    store: &Store,
    config: &Value,
    workspace: Option<&Path>,
) -> Res<ProfileSelection> {
    let marker = workspace.and_then(stored_marker_profile);
    let config_profile = get_str(config, "profile").filter(|value| !value.is_empty());
    let name = resolve_profile_name(None, None, marker.as_deref(), config_profile.as_deref());
    selection_from_name(store, &name)
}

fn validate_rel_entry(profile: &str, field: &str, entry: &str) -> Res<()> {
    let path = Path::new(entry);
    let bad_component = path.components().any(|component| {
        matches!(
            component,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    });
    if entry.is_empty() || path.is_absolute() || entry.contains('\\') || bad_component {
        return zb_err(format!(
            "profile {}: {} entry '{}' must be a relative path without '..'",
            profile, field, entry
        ));
    }
    Ok(())
}

pub fn parse_profile_def(text: &str, name: &str) -> Res<ProfileDef> {
    let value: Value =
        serde_json::from_str(text).map_err(|e| format!("profile {}: invalid JSON: {}", name, e))?;
    let Some(obj) = value.as_object() else {
        return zb_err(format!("profile {}: must be a JSON object", name));
    };
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "name" | "files" | "agents" | "commands" | "plugins" | "skills"
        ) {
            return zb_err(format!("profile {}: unknown key '{}'", name, key));
        }
    }
    if let Some(given) = obj.get("name") {
        match given.as_str() {
            Some(given_name) if given_name == name => {}
            _ => {
                return zb_err(format!(
                    "profile {}: \"name\" does not match the profile file name",
                    name
                ))
            }
        }
    }
    fn string_list(
        obj: &serde_json::Map<String, Value>,
        profile: &str,
        field: &str,
    ) -> Res<Vec<String>> {
        let Some(raw) = obj.get(field) else {
            return Ok(vec![]);
        };
        let Some(items) = raw.as_array() else {
            return zb_err(format!(
                "profile {}: {} must be an array of strings",
                profile, field
            ));
        };
        let mut out: Vec<String> = vec![];
        for item in items {
            let Some(entry) = item.as_str() else {
                return zb_err(format!(
                    "profile {}: {} entries must be strings",
                    profile, field
                ));
            };
            validate_rel_entry(profile, field, entry)?;
            if out.iter().any(|existing| existing == entry) {
                return zb_err(format!(
                    "profile {}: {} entry '{}' is listed twice",
                    profile, field, entry
                ));
            }
            out.push(entry.to_string());
        }
        Ok(out)
    }
    Ok(ProfileDef {
        name: name.to_string(),
        files: string_list(obj, name, "files")?,
        agents: string_list(obj, name, "agents")?,
        commands: string_list(obj, name, "commands")?,
        plugins: string_list(obj, name, "plugins")?,
        skills: string_list(obj, name, "skills")?,
    })
}

pub fn load_profile(store: &Store, name: &str) -> Res<ProfileDef> {
    if !valid_profile_name(name) {
        return zb_err(format!(
            "invalid profile name '{}': use letters, digits, '-', '_' or '.', not starting with '.'",
            name
        ));
    }
    let path = store
        .root
        .join("configs")
        .join("current")
        .join("profiles")
        .join(format!("{}.json", name));
    let text = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!(
                "unknown profile '{}': {} not found (profiles live under configs/profiles/)",
                name,
                path.display()
            )
        } else {
            format!("{}: {}", path.display(), os_error_text(&e))
        }
    })?;
    parse_profile_def(&text, name)
}

pub fn selection_from_name(store: &Store, name: &str) -> Res<ProfileSelection> {
    if name.is_empty() || name == FULL_PROFILE {
        return Ok(ProfileSelection::Full);
    }
    Ok(ProfileSelection::Named(load_profile(store, name)?))
}

fn collect_files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for path in walk_all(dir) {
        let is_file = std::fs::symlink_metadata(&path)
            .map(|m| m.file_type().is_file())
            .unwrap_or(false);
        if is_file {
            if let Ok(rel) = path.strip_prefix(dir) {
                out.push(rel.to_path_buf());
            }
        }
    }
    out.sort();
    out
}

pub fn expand_profile_links(
    store: &Store,
    workspace: &Path,
    def: &ProfileDef,
) -> Res<Vec<(PathBuf, PathBuf)>> {
    let current = store.root.join("configs").join("current");
    let mut out: Vec<(PathBuf, PathBuf)> = vec![];
    let mut push_file = |link: PathBuf, target: PathBuf| -> Res<()> {
        if !target.is_file() {
            return zb_err(format!(
                "profile {}: listed file is missing from the installed release: {}",
                def.name,
                target.display()
            ));
        }
        out.push((link, target));
        Ok(())
    };
    for entry in &def.files {
        push_file(workspace.join(entry), current.join(entry))?;
    }
    for (entries, dest_dir, src_dir) in [
        (&def.agents, ".opencode/agents", "agents"),
        (&def.commands, ".opencode/commands", "commands"),
        (&def.plugins, ".opencode/plugins", "plugins"),
    ] {
        for entry in entries.iter() {
            push_file(
                workspace.join(dest_dir).join(entry),
                current.join(src_dir).join(entry),
            )?;
        }
    }
    for skill in &def.skills {
        let src_dir = current.join("skills").join(skill);
        if !src_dir.is_dir() {
            return zb_err(format!(
                "profile {}: listed skill is missing from the installed release: {}",
                def.name,
                src_dir.display()
            ));
        }
        for rel in collect_files_under(&src_dir) {
            out.push((
                workspace.join(".agents/skills").join(skill).join(&rel),
                src_dir.join(&rel),
            ));
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

pub fn expected_workspace_links(
    store: &Store,
    workspace: &Path,
    selection: &ProfileSelection,
) -> Res<Vec<(PathBuf, PathBuf)>> {
    match selection {
        ProfileSelection::Full => Ok(workspace_links(store, workspace)),
        ProfileSelection::Named(def) => expand_profile_links(store, workspace, def),
    }
}

pub fn stale_managed_links(
    existing_managed: &BTreeSet<PathBuf>,
    desired: &BTreeSet<PathBuf>,
) -> Vec<PathBuf> {
    existing_managed.difference(desired).cloned().collect()
}

fn is_managed_symlink(store: &Store, link: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(link) else {
        return false;
    };
    if !meta.file_type().is_symlink() {
        return false;
    }
    let Ok(target) = std::fs::read_link(link) else {
        return false;
    };
    let absolute = if target.is_absolute() {
        target
    } else {
        link.parent().unwrap_or(Path::new(".")).join(target)
    };
    let resolved = resolve_path(&absolute);
    let current = resolve_path(&store.root.join("configs").join("current"));
    let releases = resolve_path(&store.root.join("configs").join("releases"));
    is_relative_to(&resolved, &current) || is_relative_to(&resolved, &releases)
}

pub fn repo_path(explicit: Option<&str>) -> Option<PathBuf> {
    let candidate = if let Some(e) = explicit {
        if e.is_empty() {
            None
        } else {
            Some(resolve_path(Path::new(e)))
        }
    } else {
        // Walk current_exe ancestors for a dir containing BOTH configs/ and tools/
        let exe = std::env::current_exe().ok()?;
        let mut found: Option<PathBuf> = None;
        let mut cur = exe.parent().map(|p| p.to_path_buf());
        while let Some(dir) = cur {
            if dir.join("configs").is_dir() && dir.join("tools").is_dir() {
                found = Some(dir);
                break;
            }
            cur = dir.parent().map(|p| p.to_path_buf());
        }
        found
    };
    match candidate {
        Some(c) if c.join("configs").is_dir() => Some(c),
        _ => None,
    }
}

pub fn find_repo(explicit: Option<&str>) -> Res<PathBuf> {
    match repo_path(explicit) {
        Some(r) => Ok(r),
        None => zb_err("no repo with configs/ found; pass --repo PATH"),
    }
}

pub fn workspace_links(store: &Store, workspace: &Path) -> Vec<(PathBuf, PathBuf)> {
    let current = store.root.join("configs").join("current");
    WORKSPACE_LINKS
        .iter()
        .map(|(link, target)| (workspace.join(link), current.join(target)))
        .collect()
}

fn resolved_within(store: &Store, base: &Path, path: &Path, desired: &BTreeSet<PathBuf>) -> bool {
    let base = resolve_path(base);
    // A managed symlink that this selection drops is removed before linking, so
    // anything created under it lands inside the workspace afterwards.
    let mut ancestor = path.to_path_buf();
    loop {
        if ancestor == base {
            break;
        }
        if is_managed_symlink(store, &ancestor) && !desired.contains(&ancestor) {
            return true;
        }
        match ancestor.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => ancestor = parent.to_path_buf(),
            _ => break,
        }
    }
    let mut existing = path.to_path_buf();
    let mut rest: Vec<std::ffi::OsString> = vec![];
    while !existing.exists() {
        let Some(name) = existing.file_name().map(|n| n.to_os_string()) else {
            return false;
        };
        rest.push(name);
        match existing.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => existing = parent.to_path_buf(),
            _ => return false,
        }
    }
    let mut resolved = resolve_path(&existing);
    for name in rest.iter().rev() {
        resolved.push(name);
    }
    is_relative_to(&resolved, &base)
}

pub fn check_links_within_workspace(store: &Store, workspace: &Path, links: &[PathBuf]) -> Res<()> {
    let desired: BTreeSet<PathBuf> = links.iter().cloned().collect();
    for link in links {
        if let Some(parent) = link.parent() {
            if !resolved_within(store, workspace, parent, &desired) {
                return zb_err(format!(
                    "refusing to link through {}: it resolves outside the workspace {}",
                    parent.display(),
                    workspace.display()
                ));
            }
        }
    }
    Ok(())
}

pub fn check_workspace_targets(
    workspace: &Path,
    store_root: &Path,
    selection: &ProfileSelection,
) -> Res<()> {
    if paths_overlap(workspace, store_root) {
        return zb_err(format!(
            "workspace {} overlaps the store {}",
            workspace.display(),
            store_root.display()
        ));
    }
    let store = Store::new(store_root.to_path_buf());
    let desired: Vec<PathBuf> = expected_workspace_links(&store, workspace, selection)?
        .into_iter()
        .map(|(link, _)| link)
        .collect();
    check_links_within_workspace(&store, workspace, &desired)?;
    for (relative, _) in WORKSPACE_LINKS {
        let path = workspace.join(relative);
        let meta = std::fs::symlink_metadata(&path);
        if meta.is_ok() && meta.unwrap().file_type().is_symlink() {
            continue;
        }
        if !path.exists() {
            continue;
        }
        if path.is_dir() {
            if desired.iter().any(|link| link == &path) {
                let unmanaged = unmanaged_entries_under(&store, &path);
                if let Some(first) = unmanaged.first() {
                    return zb_err(format!(
                        "refusing to replace {} with a symlink: it contains unmanaged file {}; remove it or keep the current profile",
                        path.display(),
                        first.display()
                    ));
                }
                continue;
            }
            let conflict = desired
                .iter()
                .filter(|link| link.starts_with(&path))
                .find(|link| {
                    std::fs::symlink_metadata(link)
                        .map(|m| !m.file_type().is_symlink() && link.exists())
                        .unwrap_or(false)
                });
            if conflict.is_none() {
                continue;
            }
        }
        return zb_err(format!(
            "refusing to replace {}: exists and is not a symlink",
            path.display()
        ));
    }
    let marker = workspace.join(".zubug");
    if !marker.exists() {
        return Ok(());
    }
    if !marker.is_file() {
        return zb_err(format!(
            "refusing to replace {}: it is not a file",
            marker.display()
        ));
    }
    let data = marker_data(&marker);
    if get_str(&data, "role").as_deref() != Some(WORKSPACE_ROLE) {
        return zb_err(format!(
            "refusing to overwrite {}: it is not a workspace marker",
            marker.display()
        ));
    }
    if let Some(store_field) = get_str(&data, "store") {
        if !store_field.is_empty()
            && resolve_path(&expanduser_str(&store_field)) != resolve_path(store_root)
        {
            return zb_err(format!(
                "{} is a workspace for {}, not {}",
                workspace.display(),
                path_text_str(&store_field),
                store_root.display()
            ));
        }
    }
    Ok(())
}

fn dir_is_empty(path: &Path) -> bool {
    match std::fs::read_dir(path) {
        Ok(mut it) => it.next().is_none(),
        Err(_) => true,
    }
}

fn selection_for_init(
    store: &Store,
    config: &Value,
    profile_arg: Option<&str>,
    candidate: &Path,
) -> Res<ProfileSelection> {
    let marker = stored_marker_profile(candidate);
    let config_profile = get_str(config, "profile").filter(|value| !value.is_empty());
    let env = requested_profile_env();
    let name = resolve_profile_name(
        profile_arg,
        env.as_deref(),
        marker.as_deref(),
        config_profile.as_deref(),
    );
    selection_from_name(store, &name)
}

pub fn resolve_init_workspace(
    store: &Store,
    config: &Value,
    dir_arg: Option<&str>,
    profile_arg: Option<&str>,
) -> Res<(PathBuf, ProfileSelection)> {
    let pointer = get_str(config, "workspace");
    if dir_arg.is_none() {
        let Some(ptr) = pointer else {
            return zb_err(
                "first install needs a workspace directory: run install.sh DIR, then zb init DIR",
            );
        };
        let workspace = expanduser_str(&ptr);
        if workspace.exists() && !workspace.is_dir() {
            return zb_err(format!(
                "workspace is not a directory: {}",
                workspace.display()
            ));
        }
        let selection = selection_for_init(store, config, profile_arg, &workspace)?;
        check_workspace_targets(&workspace, &store.root, &selection)?;
        if workspace.is_dir() && !dir_is_empty(&workspace) {
            let marker = workspace.join(".zubug");
            let data = if marker.is_file() {
                marker_data(&marker)
            } else {
                Value::Object(serde_json::Map::new())
            };
            if get_str(&data, "role").as_deref() != Some(WORKSPACE_ROLE) {
                return zb_err(format!("{} is not empty and has no workspace marker; pass it as DIR to adopt it or run zb workspace move", workspace.display()));
            }
        }
        return Ok((resolve_path(&workspace), selection));
    }
    let dir_arg = dir_arg.unwrap();
    let given = resolve_path(&expanduser_str(dir_arg));
    if let Some(ptr) = &pointer {
        if !ptr.is_empty() && given != resolve_path(&expanduser_str(ptr)) {
            return zb_err(format!(
                "workspace is already {}; to change it run: zb workspace move {}",
                ptr, dir_arg
            ));
        }
    }
    if given.exists() {
        if !given.is_dir() {
            return zb_err(format!(
                "workspace path is not a directory: {}",
                given.display()
            ));
        }
        let has_pointer = pointer.as_ref().map(|p| !p.is_empty()).unwrap_or(false);
        if !has_pointer && !dir_is_empty(&given) {
            return zb_err(format!(
                "workspace directory must be empty: {}",
                given.display()
            ));
        }
    }
    let selection = selection_for_init(store, config, profile_arg, &given)?;
    check_workspace_targets(&given, &store.root, &selection)?;
    Ok((given, selection))
}

fn collect_managed_symlinks(store: &Store, path: &Path, out: &mut BTreeSet<PathBuf>) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        if is_managed_symlink(store, path) {
            out.insert(path.to_path_buf());
        }
        return;
    }
    if meta.is_dir() {
        fn rec(store: &Store, dir: &Path, out: &mut BTreeSet<PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let child = entry.path();
                let Ok(child_meta) = std::fs::symlink_metadata(&child) else {
                    continue;
                };
                if child_meta.file_type().is_symlink() {
                    if is_managed_symlink(store, &child) {
                        out.insert(child);
                    }
                } else if child_meta.is_dir() {
                    rec(store, &child, out);
                }
            }
        }
        rec(store, path, out);
    }
}

fn unmanaged_entries_under(store: &Store, dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    fn rec(store: &Store, dir: &Path, out: &mut Vec<PathBuf>) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        let mut children: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        children.sort();
        let mut found = false;
        for child in children {
            let Ok(meta) = std::fs::symlink_metadata(&child) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                if !is_managed_symlink(store, &child) {
                    out.push(child);
                }
                found = true;
            } else if meta.is_dir() {
                if rec(store, &child, out) {
                    found = true;
                } else {
                    // An empty directory subtree is user content, never ours to delete.
                    out.push(child);
                    found = true;
                }
            } else {
                out.push(child);
                found = true;
            }
        }
        found
    }
    rec(store, dir, &mut out);
    out
}

fn prune_emptied_parents(roots: &[PathBuf], removed: &[PathBuf]) {
    for link in removed {
        let mut dir = link.parent().map(|p| p.to_path_buf());
        while let Some(d) = dir {
            if !roots.iter().any(|root| d == *root || d.starts_with(root)) {
                break;
            }
            if std::fs::remove_dir(&d).is_err() {
                break;
            }
            dir = d.parent().map(|p| p.to_path_buf());
        }
    }
}

pub fn ensure_workspace(store: &Store, workspace: &Path, selection: &ProfileSelection) -> Res<()> {
    std::fs::create_dir_all(workspace).map_err(|e| os_error_text(&e))?;
    let desired_links = expected_workspace_links(store, workspace, selection)?;
    let desired: BTreeSet<PathBuf> = desired_links.iter().map(|(link, _)| link.clone()).collect();
    check_links_within_workspace(
        store,
        workspace,
        &desired.iter().cloned().collect::<Vec<_>>(),
    )?;
    let roots: Vec<PathBuf> = WORKSPACE_LINKS
        .iter()
        .map(|(relative, _)| workspace.join(relative))
        .collect();

    for root in &roots {
        let Ok(meta) = std::fs::symlink_metadata(root) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if !meta.is_dir() {
            continue;
        }
        let desired_at_root = desired.contains(root);
        let desired_under_root = desired.iter().any(|link| link.starts_with(root));
        if desired_at_root {
            let unmanaged = unmanaged_entries_under(store, root);
            if let Some(first) = unmanaged.first() {
                return zb_err(format!(
                    "refusing to replace {} with a symlink: it contains unmanaged file {}; remove it or keep the current profile",
                    root.display(),
                    first.display()
                ));
            }
        }
        if desired_under_root {
            for link in desired
                .iter()
                .filter(|link| link.starts_with(root) && link.as_path() != root.as_path())
            {
                let Ok(link_meta) = std::fs::symlink_metadata(link) else {
                    continue;
                };
                if !link_meta.file_type().is_symlink() && link.exists() {
                    return zb_err(format!(
                        "refusing to replace {}: exists and is not a symlink",
                        link.display()
                    ));
                }
            }
        }
    }

    let mut existing_managed: BTreeSet<PathBuf> = BTreeSet::new();
    for root in &roots {
        collect_managed_symlinks(store, root, &mut existing_managed);
    }
    let stale = stale_managed_links(&existing_managed, &desired);
    for path in &stale {
        std::fs::remove_file(path).map_err(|e| os_error_text(&e))?;
    }
    prune_emptied_parents(&roots, &stale);

    for (link, target) in &desired_links {
        if let Some(parent) = link.parent() {
            std::fs::create_dir_all(parent).map_err(|e| os_error_text(&e))?;
        }
        let is_link = std::fs::symlink_metadata(link)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        if is_link {
            let tmp = link
                .parent()
                .unwrap()
                .join(format!(".zb-link-{}", rand_hex8()));
            std::os::unix::fs::symlink(target, &tmp).map_err(|e| os_error_text(&e))?;
            std::fs::rename(&tmp, link).map_err(|e| os_error_text(&e))?;
        } else if link.exists() {
            return zb_err(format!(
                "refusing to replace {}: exists and is not a symlink",
                link.display()
            ));
        } else {
            std::os::unix::fs::symlink(target, link).map_err(|e| os_error_text(&e))?;
        }
    }
    let mut pairs = vec![
        ("role", Value::String(WORKSPACE_ROLE.to_string())),
        ("store", Value::String(store.root.display().to_string())),
    ];
    if !selection.is_full() {
        pairs.push(("profile", Value::String(selection.name().to_string())));
    }
    let marker = make_obj(pairs);
    atomic_write(&workspace.join(".zubug"), &json_dumps(&marker))
}

fn rand_hex8() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:016x}", (n as u64) ^ ((std::process::id() as u64) << 32))
}

pub fn rerender_release(store: &Store, old: Option<&str>, new: &str) -> Res<i32> {
    let current = store.root.join("configs").join("current");
    let Some(old_s) = old else { return Ok(0) };
    if old_s.is_empty() || !current.exists() || old_s == new {
        return Ok(0);
    }
    let resolved = resolve_path(&current);
    // Python: re.sub(re.escape(old) + r'(?![A-Za-z0-9._-])', new, text) -- manual
    // replacement because the regex crate has no look-around.
    let replace_old = |text: &str| -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(idx) = rest.find(old_s) {
            let after = idx + old_s.len();
            let next_ok = rest[after..]
                .chars()
                .next()
                .map(|c| !(c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-'))
                .unwrap_or(true);
            out.push_str(&rest[..idx]);
            if next_ok {
                out.push_str(new);
                rest = &rest[after..];
            } else {
                out.push_str(old_s);
                rest = &rest[after..];
            }
        }
        out.push_str(rest);
        out
    };
    let mut changed = 0;
    for path in walk_all(&resolved) {
        if !path.is_file() {
            continue;
        }
        let Ok(data) = std::fs::read(&path) else {
            continue;
        };
        let Ok(text) = String::from_utf8(data) else {
            continue;
        };
        let updated = replace_old(&text);
        if updated == text {
            continue;
        }
        let mode = std::fs::metadata(&path).map(|m| m.mode()).unwrap_or(0o644);
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode | 0o200));
        let write_result = std::fs::write(&path, updated.as_bytes());
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode));
        write_result.map_err(|e| os_error_text(&e))?;
        changed += 1;
    }
    Ok(changed)
}

pub fn link_zb_binary(store: &Store) -> Option<String> {
    let target = store
        .root
        .join("configs")
        .join("current")
        .join("bin")
        .join("zb");
    let link = home_dir().join(".local").join("bin").join("zb");
    if let Some(parent) = link.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return Some(format!("cannot create {}: {}", parent.display(), e));
        }
    }
    let meta = std::fs::symlink_metadata(&link);
    if let Ok(m) = &meta {
        if m.file_type().is_symlink() {
            let resolved_link = resolve_path(&link);
            let resolved_target = resolve_path(&target);
            if resolved_link == resolved_target {
                return None;
            }
            let releases = store.root.join("configs").join("releases");
            let releases_resolved = resolve_path(&releases);
            let link_exists = link.exists();
            if !link_exists || is_relative_to(&resolved_link, &releases_resolved) {
                let _ = std::fs::remove_file(&link);
                if let Err(e) = std::os::unix::fs::symlink(&target, &link) {
                    return Some(format!("cannot create {}: {}", link.display(), e));
                }
                return None;
            }
            let readlink = std::fs::read_link(&link)
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            return Some(format!(
                "{} points elsewhere ({}); leaving it",
                link.display(),
                readlink
            ));
        }
    }
    if link.exists() {
        return Some(format!("{} exists; leaving it", link.display()));
    }
    match std::os::unix::fs::symlink(&target, &link) {
        Ok(()) => None,
        Err(e) => Some(format!("cannot create {}: {}", link.display(), e)),
    }
}

pub fn swap_current(store: &Store, release: &str) -> Res<()> {
    let configs = store.root.join("configs");
    std::fs::create_dir_all(&configs).map_err(|e| os_error_text(&e))?;
    let current = configs.join("current");
    if current.exists()
        && !std::fs::symlink_metadata(&current)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
    {
        return zb_err(format!("{} exists and is not a symlink", current.display()));
    }
    let temporary = configs.join(format!(".current-{}", &rand_hex8()[..12]));
    std::os::unix::fs::symlink(Path::new("releases").join(release), &temporary)
        .map_err(|e| os_error_text(&e))?;
    std::fs::rename(&temporary, &current).map_err(|e| os_error_text(&e))
}

pub fn rollback_release(store: &Store, config: &mut Value) -> Res<i32> {
    let releases: Vec<Value> = config
        .get("releases")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let installed = config.get("installed").cloned().unwrap_or(Value::Null);
    let current = installed
        .get("release")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let Some(current_id) = current else {
        return zb_err("no recorded release to roll back from");
    };
    let ids: Vec<Option<String>> = releases
        .iter()
        .map(|r| {
            r.get("release")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .collect();
    let Some(index) = ids
        .iter()
        .position(|x| x.as_deref() == Some(current_id.as_str()))
    else {
        return zb_err("no recorded release to roll back from");
    };
    if index == 0 {
        return zb_err(format!("no release before {}", current_id));
    }
    let previous = releases[index - 1].clone();
    let previous_id = previous
        .get("release")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    swap_current(store, &previous_id)?;
    let workspace = get_str(config, "workspace");
    if let Some(ws) = &workspace {
        let prev_ws = previous
            .get("workspace")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        rerender_release(store, prev_ws.as_deref(), ws)?;
        // update workspace field on the previous entry inside config.releases
        if let Some(Value::Array(arr)) = config.get_mut("releases") {
            arr[index - 1]
                .as_object_mut()
                .map(|o| o.insert("workspace".to_string(), Value::String(ws.clone())));
        }
        for (relative, target) in WORKSPACE_LINKS {
            let link = expanduser_str(ws).join(relative);
            if !store
                .root
                .join("configs")
                .join("current")
                .join(target)
                .exists()
                && std::fs::symlink_metadata(&link)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false)
            {
                let _ = std::fs::remove_file(&link);
            }
        }
    }
    let previous_from_config = config
        .get("releases")
        .and_then(|v| v.as_array())
        .and_then(|a| a.get(index - 1))
        .cloned()
        .unwrap_or(previous.clone());
    obj_mut(config)?.insert("installed".to_string(), previous_from_config.clone());
    save_config(store, config)?;
    println!("release:   {}", previous_id);
    println!(
        "commit:    {}",
        previous
            .get("commit")
            .and_then(|v| v.as_str())
            .unwrap_or("")
    );
    Ok(0)
}

pub fn maybe_reexec_install(store: &Store) {
    if std::env::var("ZUBUG_INSTALL_REEXEC")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
    {
        return;
    }
    let new_zb = store
        .root
        .join("configs")
        .join("current")
        .join("bin")
        .join("zb");
    if !new_zb.is_file() {
        return;
    }
    let releases = resolve_path(&store.root.join("configs").join("releases"));
    let current_zb = resolve_path(&new_zb);
    let argv0 = std::env::args().next().unwrap_or_default();
    let invoked = resolve_path(Path::new(&argv0));
    if invoked == current_zb {
        return;
    }
    if !is_relative_to(&invoked, &releases) {
        return;
    }
    let mut envs: Vec<(String, String)> = std::env::vars().collect();
    envs.push(("ZUBUG_INSTALL_REEXEC".to_string(), "1".to_string()));
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Spawn the new binary with the same args and exit with its status.
    let status = std::process::Command::new(&new_zb)
        .args(&args)
        .envs(envs.iter().cloned())
        .status();
    if let Ok(st) = status {
        std::process::exit(st.code().unwrap_or(1));
    }
}

pub fn cmd_init(
    store: &Store,
    dir: Option<String>,
    rollback: bool,
    profile_arg: Option<String>,
) -> Res<i32> {
    if rollback {
        if profile_arg.is_some() {
            return zb_err("--profile cannot be used with --rollback".to_string());
        }
        let mut config = load_config(store)?;
        return rollback_release(store, &mut config);
    }
    store.init()?;
    let mut config = load_config(store)?;
    let has_pointer = get_str(&config, "workspace")
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    if dir.is_none() && !has_pointer {
        let env = requested_profile_env();
        let config_name = get_str(&config, "profile").filter(|value| !value.is_empty());
        let name = resolve_profile_name(
            profile_arg.as_deref(),
            env.as_deref(),
            None,
            config_name.as_deref(),
        );
        let stored = get_str(&config, "profile").filter(|value| !value.is_empty());
        if name == FULL_PROFILE {
            if stored.is_some() {
                obj_mut(&mut config)?.remove("profile");
                save_config(store, &config)?;
            }
        } else {
            if !store.root.join("configs").join("current").exists() {
                return zb_err(format!(
                    "no installed release in {}; run install.sh first, then zb init --profile {}",
                    store.root.display(),
                    name
                ));
            }
            let def = load_profile(store, &name)?;
            obj_mut(&mut config)?.insert("profile".to_string(), Value::String(def.name));
            save_config(store, &config)?;
        }
        println!("{}", store.root.display());
        return Ok(0);
    }
    let current = store.root.join("configs").join("current");
    if !current.exists() {
        return zb_err(format!(
            "no installed release in {}; run install.sh first, then zb init",
            store.root.display()
        ));
    }
    let (workspace, selection) =
        resolve_init_workspace(store, &config, dir.as_deref(), profile_arg.as_deref())?;
    ensure_workspace(store, &workspace, &selection)?;
    if let Some(warning) = link_zb_binary(store) {
        eprintln!("zb: warning: {}", warning);
    }
    let config_obj = obj_mut(&mut config)?;
    config_obj.insert(
        "workspace".to_string(),
        Value::String(workspace.display().to_string()),
    );
    if selection.is_full() {
        config_obj.remove("profile");
    } else {
        config_obj.insert(
            "profile".to_string(),
            Value::String(selection.name().to_string()),
        );
    }
    save_config(store, &config)?;
    println!("workspace: {}", workspace.display());
    maybe_reexec_install(store);
    Ok(0)
}

fn rendered_workspace_problems(store: &Store, config: &Value, repo: &Path) -> Vec<String> {
    let current = store.root.join("configs").join("current");
    let Some(workspace) = get_str(config, "workspace") else {
        return vec![];
    };
    if workspace.is_empty() || !current.is_dir() {
        return vec![];
    }
    let mut problems = vec![];
    let repo_configs = repo.join("configs");
    for template in walk_all(&repo_configs) {
        if !template.is_file() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&template) else {
            continue;
        };
        if !text.contains("{{ZUBUG_WORKSPACE}}") {
            continue;
        }
        let Ok(rel) = template.strip_prefix(&repo_configs) else {
            continue;
        };
        let target = current.join(rel);
        if !target.is_file() {
            problems.push(format!("{}: missing rendered file", target.display()));
            continue;
        }
        let rendered = std::fs::read_to_string(&target).unwrap_or_else(|_| {
            String::from_utf8_lossy(&std::fs::read(&target).unwrap_or_default()).to_string()
        });
        if !rendered.contains(&workspace) {
            problems.push(format!(
                "{}: does not name workspace {}",
                target.display(),
                workspace
            ));
        }
    }
    problems
}

pub fn workspace_problems(
    store: &Store,
    config: &Value,
    repo_arg: Option<&str>,
) -> Res<(Vec<String>, Vec<String>)> {
    let mut errors: Vec<String> = vec![];
    let mut warnings: Vec<String> = vec![];
    let pointer = get_str(config, "workspace");
    let Some(pointer_s) = pointer.filter(|s| !s.is_empty()) else {
        errors.push(
            "workspace pointer is not set (run install.sh DIR, then zb init DIR)".to_string(),
        );
        return Ok((errors, warnings));
    };
    let workspace = expanduser_str(&pointer_s);
    if !workspace.is_dir() {
        errors.push(format!("workspace does not exist: {}", workspace.display()));
        return Ok((errors, warnings));
    }
    match stored_selection(store, config, Some(&workspace)) {
        Ok(selection) => match expected_workspace_links(store, &workspace, &selection) {
            Ok(expected) => {
                for (link, target) in expected {
                    if !target.exists() {
                        continue;
                    }
                    let is_link = std::fs::symlink_metadata(&link)
                        .map(|m| m.file_type().is_symlink())
                        .unwrap_or(false);
                    if !is_link {
                        errors.push(format!("{}: missing or not a symlink", link.display()));
                    } else if !link.exists() {
                        errors.push(format!("{}: broken symlink", link.display()));
                    } else if resolve_path(&link) != resolve_path(&target) {
                        let rl = std::fs::read_link(&link)
                            .map(|p| p.display().to_string())
                            .unwrap_or_default();
                        errors.push(format!(
                            "{}: points to {}, expected {}",
                            link.display(),
                            rl,
                            target.display()
                        ));
                    }
                }
            }
            Err(e) => errors.push(e),
        },
        Err(e) => errors.push(e),
    }
    let marker = workspace.join(".zubug");
    if !marker.is_file() {
        errors.push(format!("{}: missing", marker.display()));
    } else {
        let data = marker_data(&marker);
        let role = get_str(&data, "role");
        let store_field = get_str(&data, "store").unwrap_or_default();
        if role.as_deref() != Some(WORKSPACE_ROLE) {
            let role_v = obj_get(&data, "role").cloned().unwrap_or(Value::Null);
            errors.push(format!(
                "{}: role is {}, expected \'workspace\'",
                marker.display(),
                mask_value(&role_v)
            ));
        } else if store_field.is_empty() {
            errors.push(format!("{}: store is empty", marker.display()));
        } else if resolve_path(&expanduser_str(&store_field)) != resolve_path(&store.root) {
            errors.push(format!(
                "{}: store is \'{}\', expected \'{}\'",
                marker.display(),
                path_text_str(&store_field),
                store.root.display()
            ));
        }
    }
    let installed = config.get("installed").cloned().unwrap_or(Value::Null);
    let current = store.root.join("configs").join("current");
    let current_is_link = std::fs::symlink_metadata(&current)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if !current_is_link || !current.exists() {
        errors.push(format!("{}: missing or broken", current.display()));
    }
    let repo: Option<PathBuf> = if let Some(r) = repo_arg {
        Some(find_repo(Some(r))?)
    } else {
        repo_path(None)
    };
    if let Some(repo) = repo {
        if let Some(commit) = installed.get("commit").and_then(|v| v.as_str()) {
            if !commit.is_empty() {
                if let Ok(head) = git_line(&repo, &["rev-parse", "HEAD"]) {
                    if commit != head {
                        let c12: String = commit.chars().take(12).collect();
                        let h12: String = head.chars().take(12).collect();
                        errors.push(format!(
                            "installed release commit {} != repo HEAD {}",
                            name_text_str(&c12),
                            h12
                        ));
                    }
                }
            }
        }
        errors.extend(rendered_workspace_problems(store, config, &repo));
    }
    if installed.get("dirty").and_then(|v| v.as_bool()) == Some(true) {
        warnings.push("installed release was built from a dirty tree".to_string());
    }
    Ok((errors, warnings))
}

pub fn cmd_workspace(
    store: &Store,
    sub: &str,
    repo: Option<String>,
    dir: Option<String>,
) -> Res<i32> {
    let mut config = load_config(store)?;
    match sub {
        "show" => {
            let installed = config.get("installed").cloned().unwrap_or(Value::Null);
            let ws = get_str(&config, "workspace")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "(none)".to_string());
            println!("workspace: {}", ws);
            println!("store:     {}", store.root.display());
            let rel = installed
                .get("release")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("(none)");
            println!("release:   {}", rel);
            let marker_profile = get_str(&config, "workspace")
                .filter(|s| !s.is_empty())
                .and_then(|pointer| stored_marker_profile(&expanduser_str(&pointer)));
            let profile = marker_profile
                .or_else(|| get_str(&config, "profile"))
                .filter(|s| !s.is_empty() && s != FULL_PROFILE);
            if let Some(profile_name) = profile {
                println!("profile:   {}", profile_name);
            }
            Ok(0)
        }
        "check" => {
            let (errors, warnings) = workspace_problems(store, &config, repo.as_deref())?;
            for m in &warnings {
                println!("WARN {}", m);
            }
            for m in &errors {
                println!("ERROR {}", m);
            }
            println!(
                "workspace: {} errors, {} warnings",
                errors.len(),
                warnings.len()
            );
            Ok(if errors.is_empty() { 0 } else { 1 })
        }
        "move" => {
            if !store.root.join("configs").join("current").exists() {
                return zb_err("nothing installed; run install.sh first");
            }
            let old = get_str(&config, "workspace");
            let target = resolve_path(&expanduser_str(&dir.unwrap()));
            if target.exists() {
                if !target.is_dir() {
                    return zb_err(format!("not a directory: {}", target.display()));
                }
                if !dir_is_empty(&target) {
                    return zb_err(format!(
                        "workspace directory must be empty: {}",
                        target.display()
                    ));
                }
            }
            let old_workspace = old.as_ref().map(|pointer| expanduser_str(pointer));
            let selection = stored_selection(store, &config, old_workspace.as_deref())?;
            check_workspace_targets(&target, &store.root, &selection)?;
            ensure_workspace(store, &target, &selection)?;
            rerender_release(store, old.as_deref(), &target.display().to_string())?;
            let installed_id = config
                .get("installed")
                .and_then(|v| v.get("release"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            if let Some(id) = &installed_id {
                if let Some(Value::Array(arr)) = config.get_mut("releases") {
                    for entry in arr.iter_mut() {
                        if entry
                            .as_object()
                            .and_then(|o| o.get("release"))
                            .and_then(|v| v.as_str())
                            == Some(id.as_str())
                        {
                            obj_mut(entry)?.insert(
                                "workspace".to_string(),
                                Value::String(target.display().to_string()),
                            );
                        }
                    }
                }
            }
            obj_mut(&mut config)?.insert(
                "workspace".to_string(),
                Value::String(target.display().to_string()),
            );
            save_config(store, &config)?;
            println!("workspace: {}", target.display());
            if let Some(o) = &old {
                if !o.is_empty() {
                    println!("old workspace left in place: {}", o);
                }
            }
            Ok(0)
        }
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_store(tag: &str) -> Store {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/profile")
            .join(format!("{}-{}-{}", tag, std::process::id(), n));
        let _ = std::fs::remove_dir_all(&root);
        for rel in [
            "configs/current/agents",
            "configs/current/commands",
            "configs/current/plugins",
            "configs/current/skills/zubug-data",
            "configs/current/skills/poc-video-production/scripts",
            "configs/current/profiles",
        ] {
            std::fs::create_dir_all(root.join(rel)).expect("create fixture dir");
        }
        for rel in [
            "configs/current/AGENTS.md",
            "configs/current/agents/critic.md",
            "configs/current/agents/hunter.md",
            "configs/current/commands/check-scope.md",
            "configs/current/plugins/discord-notify.ts",
            "configs/current/skills/zubug-data/SKILL.md",
            "configs/current/skills/poc-video-production/SKILL.md",
            "configs/current/skills/poc-video-production/scripts/check.sh",
        ] {
            std::fs::write(root.join(rel), "fixture\n").expect("write fixture");
        }
        Store::new(root)
    }

    const REVIEWER_JSON: &str = r#"{
        "name": "reviewer",
        "files": ["AGENTS.md"],
        "agents": ["critic.md"],
        "commands": ["check-scope.md"],
        "plugins": [],
        "skills": ["zubug-data", "poc-video-production"]
    }"#;

    #[test]
    fn parse_profile_def_accepts_reviewer_shape() {
        let def = parse_profile_def(REVIEWER_JSON, "reviewer").expect("valid profile");
        assert_eq!(def.agents, vec!["critic.md".to_string()]);
        assert_eq!(def.plugins, Vec::<String>::new());
        assert_eq!(def.skills.len(), 2);
    }

    #[test]
    fn parse_profile_def_rejects_bad_shapes() {
        for bad in [
            r#"{"agents": "critic.md"}"#,
            r#"{"agents": [42]}"#,
            r#"{"agents": ["../critic.md"]}"#,
            r#"{"agents": ["/abs/critic.md"]}"#,
            r#"{"agents": ["critic.md", "critic.md"]}"#,
            r#"{"bogus": []}"#,
            r#"{"name": "other", "agents": []}"#,
            r#"not json"#,
            r#"[]"#,
        ] {
            assert!(
                parse_profile_def(bad, "reviewer").is_err(),
                "must reject: {}",
                bad
            );
        }
    }

    #[test]
    fn load_profile_reports_unknown_and_invalid_names() {
        let store = temp_store("load");
        let err = load_profile(&store, "nope").expect_err("unknown profile must fail");
        assert!(err.contains("unknown profile 'nope'"), "{}", err);
        for invalid in ["", "../escape", "a/b", ".hidden", "with space"] {
            assert!(
                load_profile(&store, invalid).is_err(),
                "must reject name: {:?}",
                invalid
            );
        }
        assert!(valid_profile_name("reviewer"));
        assert!(valid_profile_name("full"));
        let _ = std::fs::remove_dir_all(&store.root);
    }

    #[test]
    fn expand_profile_links_selects_only_listed_entries() {
        let store = temp_store("expand");
        std::fs::write(
            store.root.join("configs/current/profiles/reviewer.json"),
            REVIEWER_JSON,
        )
        .expect("write profile");
        let def = load_profile(&store, "reviewer").expect("load profile");
        let workspace = Path::new("/ws");
        let links = expand_profile_links(&store, workspace, &def).expect("expand");
        let current = store.root.join("configs/current");
        let expected = vec![
            (PathBuf::from("/ws/AGENTS.md"), current.join("AGENTS.md")),
            (
                PathBuf::from("/ws/.opencode/agents/critic.md"),
                current.join("agents/critic.md"),
            ),
            (
                PathBuf::from("/ws/.opencode/commands/check-scope.md"),
                current.join("commands/check-scope.md"),
            ),
            (
                PathBuf::from("/ws/.agents/skills/zubug-data/SKILL.md"),
                current.join("skills/zubug-data/SKILL.md"),
            ),
            (
                PathBuf::from("/ws/.agents/skills/poc-video-production/SKILL.md"),
                current.join("skills/poc-video-production/SKILL.md"),
            ),
            (
                PathBuf::from("/ws/.agents/skills/poc-video-production/scripts/check.sh"),
                current.join("skills/poc-video-production/scripts/check.sh"),
            ),
        ];
        let mut sorted_expected = expected.clone();
        sorted_expected.sort();
        assert_eq!(links, sorted_expected);
        assert!(
            !links.iter().any(|(link, _)| link.ends_with("hunter.md")),
            "hunter.md exists in the release but is not selected"
        );
        let _ = std::fs::remove_dir_all(&store.root);
    }

    #[test]
    fn expand_profile_links_errors_on_listed_but_missing_file() {
        let store = temp_store("missing");
        let def = ProfileDef {
            name: "reviewer".to_string(),
            files: vec![],
            agents: vec!["ghost.md".to_string()],
            commands: vec![],
            plugins: vec![],
            skills: vec![],
        };
        let err = expand_profile_links(&store, Path::new("/ws"), &def)
            .expect_err("missing listed file must fail");
        assert!(err.contains("ghost.md"), "{}", err);
        let _ = std::fs::remove_dir_all(&store.root);
    }

    #[test]
    fn init_without_workspace_validates_and_clears_stored_profile() {
        let store = temp_store("nodir");
        std::fs::write(
            store.root.join("configs/current/profiles/reviewer.json"),
            REVIEWER_JSON,
        )
        .expect("write profile");
        let stored_profile = |store: &Store| -> Option<String> {
            let text = std::fs::read_to_string(store.root.join("config.json")).ok()?;
            let config: Value = serde_json::from_str(&text).ok()?;
            config
                .get("profile")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        };

        let err =
            cmd_init(&store, None, false, Some("ghost".to_string())).expect_err("unknown profile");
        assert!(err.contains("unknown profile 'ghost'"), "{}", err);
        assert_eq!(stored_profile(&store), None, "nothing stored on failure");

        cmd_init(&store, None, false, Some("reviewer".to_string())).expect("named profile");
        assert_eq!(stored_profile(&store), Some("reviewer".to_string()));

        cmd_init(&store, None, false, Some("full".to_string())).expect("full profile");
        assert_eq!(
            stored_profile(&store),
            None,
            "full clears the stored profile"
        );

        let _ = std::fs::remove_dir_all(&store.root);
    }

    #[test]
    fn resolve_profile_name_precedence_flag_env_marker_config() {
        assert_eq!(
            resolve_profile_name(
                Some("full"),
                Some("reviewer"),
                Some("reviewer"),
                Some("reviewer")
            ),
            "full"
        );
        assert_eq!(
            resolve_profile_name(None, Some("reviewer"), Some("full"), None),
            "reviewer"
        );
        assert_eq!(
            resolve_profile_name(None, None, Some("reviewer"), Some("full")),
            "reviewer"
        );
        assert_eq!(
            resolve_profile_name(None, None, None, Some("reviewer")),
            "reviewer"
        );
        assert_eq!(resolve_profile_name(None, None, None, None), "full");
        assert_eq!(
            resolve_profile_name(Some(""), Some(""), Some(""), Some("")),
            "full"
        );
    }
}

#[cfg(test)]
mod tear_tests {
    use super::*;
    use tear_pbt::prelude::*;

    const UNIVERSE: [&str; 6] = [
        "critic.md",
        "video-review.md",
        "review-desk.md",
        "hunter.md",
        "poc.md",
        "drafter.md",
    ];

    #[tear_pbt::test]
    fn stale_managed_links_are_exactly_the_unselected_and_idempotent() {
        property(gens::vec(gens::bool(), 6..=6), |cx, flags| {
            let desired: BTreeSet<PathBuf> = UNIVERSE
                .iter()
                .zip(flags.iter())
                .filter(|(_, keep)| **keep)
                .map(|(name, _)| PathBuf::from(format!("/ws/.opencode/agents/{}", name)))
                .collect();
            let existing: BTreeSet<PathBuf> = UNIVERSE
                .iter()
                .map(|name| PathBuf::from(format!("/ws/.opencode/agents/{}", name)))
                .collect();
            let stale = stale_managed_links(&existing, &desired);
            let stale_set: BTreeSet<PathBuf> = stale.iter().cloned().collect();
            prop_assert_eq!(stale_set.is_disjoint(&desired), true);
            prop_assert_eq!(
                stale_set.union(&desired).cloned().collect::<BTreeSet<_>>(),
                existing
            );
            let remaining: BTreeSet<PathBuf> = existing.difference(&stale_set).cloned().collect();
            prop_assert_eq!(stale_managed_links(&remaining, &desired).is_empty(), true);
            cx.collect(format!("selected {}", desired.len()));
        })
        .check();
    }

    fn decode_choice(code: &str) -> Option<&'static str> {
        match code {
            "unset" => None,
            "empty" => Some(""),
            "full" => Some("full"),
            "reviewer" => Some("reviewer"),
            other => panic!("unknown choice {}", other),
        }
    }

    #[tear_pbt::test]
    fn resolve_profile_name_matches_precedence_oracle() {
        property(
            gens::tuple((
                gens::constant_from(["unset", "empty", "full", "reviewer"]),
                gens::constant_from(["unset", "empty", "full", "reviewer"]),
                gens::constant_from(["unset", "empty", "full", "reviewer"]),
                gens::constant_from(["unset", "empty", "full", "reviewer"]),
            )),
            |cx, (flag, env, marker, config)| {
                let oracle = [flag, env, marker, config]
                    .iter()
                    .filter_map(|code| decode_choice(code))
                    .find(|value| !value.is_empty())
                    .unwrap_or("full");
                cx.collect(oracle.to_string());
                prop_assert_eq!(
                    resolve_profile_name(
                        decode_choice(flag),
                        decode_choice(env),
                        decode_choice(marker),
                        decode_choice(config),
                    ),
                    oracle.to_string()
                );
            },
        )
        .check();
    }
}

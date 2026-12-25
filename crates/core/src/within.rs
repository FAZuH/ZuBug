//! Keeping a path inside the folder it belongs to once links are followed.

use std::path::Path;
use std::path::PathBuf;

use crate::store::Store;
use crate::util::*;

/// Canonical form of the deepest existing ancestor of a path, without
/// creating anything.
fn existing_ancestor(path: &Path) -> Res<PathBuf> {
    let mut current = path;
    while !current.exists() {
        current = current
            .parent()
            .ok_or_else(|| format!("no existing ancestor for {}", path.display()))?;
    }
    current
        .canonicalize()
        .map_err(|e| format!("{}: {}", current.display(), os_error_text(&e)))
}

/// Refuse a path that links lead out of `base`. The part of the path that does
/// not exist yet has no links to follow.
pub fn require_inside(path: &Path, base: &Path, label: &str) -> Res<()> {
    let canon = base
        .canonicalize()
        .map_err(|e| format!("{} {}: {}", label, base.display(), os_error_text(&e)))?;
    if !is_relative_to(&existing_ancestor(path)?, &canon) {
        return zb_err(format!(
            "{} escapes {}: {}",
            label,
            base.display(),
            path.display()
        ));
    }
    Ok(())
}

/// The record folder that a file under the store root belongs to, if any.
pub fn record_dir_of(store: &Store, file: &Path) -> Option<PathBuf> {
    let parts: Vec<_> = file.strip_prefix(&store.root).ok()?.iter().collect();
    let depth = match parts.first()?.to_str()? {
        "findings" => 4,
        "hunts" => 2,
        "programs" => 3,
        _ => return None,
    };
    (parts.len() > depth).then(|| store.root.join(parts[..depth].iter().collect::<PathBuf>()))
}

fn in_git(path: &Path) -> bool {
    path.iter().any(|part| part.eq_ignore_ascii_case(".git"))
}

/// The record folder of a store-relative path that a lane may name: a file of
/// one finding, hunt or program, outside its git repository. The store's own
/// secrets and state are in no record folder. Looks at the name only.
pub fn lane_record_dir(store: &Store, rel: &str) -> Res<PathBuf> {
    let dir = record_dir_of(store, &store.root.join(rel)).ok_or_else(|| {
        format!(
            "not a file of a finding, hunt or program: {}",
            mask_value_str(rel)
        )
    })?;
    if in_git(Path::new(rel)) {
        return zb_err(format!(
            "lane files may not be inside .git: {}",
            mask_value_str(rel)
        ));
    }
    Ok(dir)
}

/// [`lane_record_dir`] for a file about to be read or written: links must not
/// lead it out of that folder. Returns its path.
pub fn lane_store_file(store: &Store, rel: &str) -> Res<PathBuf> {
    let dir = lane_record_dir(store, rel)?;
    let canon = |path: &Path| {
        path.canonicalize()
            .map_err(|e| format!("{}: {}", mask_value_str(rel), os_error_text(&e)))
    };
    let store_canon = Store::new(canon(&store.root)?);
    let dir_canon = canon(&dir)?;
    let full = store.root.join(rel);
    let reached = existing_ancestor(&full)?;
    // The record folder may itself be a link: what it leads to must still be a
    // record folder of this store.
    let is_record =
        record_dir_of(&store_canon, &dir_canon.join("file")).as_ref() == Some(&dir_canon);
    match reached.strip_prefix(&dir_canon) {
        Ok(inner) if is_record && !in_git(inner) => Ok(full),
        _ => zb_err(format!(
            "path escapes its record folder: {}",
            mask_value_str(rel)
        )),
    }
}

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::store::{marker_data, MARKER, WORKSPACE_ROLE};
use crate::util::{get_str, home_dir, resolve_path};

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.filter(|v| !v.trim().is_empty())
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn expand_with_home(value: &str, home: &Path) -> PathBuf {
    if value == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = value.strip_prefix("~/") {
        return home.join(rest);
    }
    PathBuf::from(value)
}

/// The `.zubug` markers from the current directory upwards, nearest first.
fn markers() -> impl Iterator<Item = (PathBuf, Value)> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    std::iter::successors(Some(resolve_path(&cwd)), |dir| {
        dir.parent().map(Path::to_path_buf)
    })
    .filter_map(|dir| {
        let marker = dir.join(MARKER);
        marker.is_file().then(|| (dir, marker_data(&marker)))
    })
}

fn is_workspace(data: &Value) -> bool {
    get_str(data, "role").as_deref() == Some(WORKSPACE_ROLE)
}

/// The workspace the current directory is in, if its nearest marker is one.
pub fn enclosing_workspace() -> Option<PathBuf> {
    markers()
        .next()
        .filter(|(_, data)| is_workspace(data))
        .map(|(dir, _)| dir)
}

fn find_store_marker(home: &Path) -> Option<PathBuf> {
    for (dir, data) in markers() {
        if !is_workspace(&data) {
            return Some(dir);
        }
        if let Some(store) = get_str(&data, "store").filter(|s| !s.is_empty()) {
            let store = expand_with_home(&store, home);
            return Some(if store.is_absolute() {
                store
            } else {
                dir.join(store)
            });
        }
    }
    None
}

/// Store root resolution:
/// --root > ZUBUG_DATA > nearest .zubug marker >
/// XDG_DATA_HOME/zubug > HOME/.local/share/zubug.
pub fn store_root_from(
    root_arg: Option<&str>,
    zubug_data: Option<&str>,
    marker_root: Option<&Path>,
    xdg_data_home: Option<&str>,
    home: &Path,
) -> PathBuf {
    if let Some(r) = nonempty(root_arg) {
        return expand_with_home(r, home);
    }
    if let Some(d) = nonempty(zubug_data) {
        return expand_with_home(d, home);
    }
    if let Some(m) = marker_root {
        return m.to_path_buf();
    }
    if let Some(xdg) = nonempty(xdg_data_home) {
        return expand_with_home(xdg, home).join("zubug");
    }
    home.join(".local").join("share").join("zubug")
}

pub fn store_root(root_arg: Option<&str>) -> PathBuf {
    let zubug_data = env("ZUBUG_DATA");
    let home = home_dir();
    let marker = if nonempty(root_arg).is_none() && nonempty(zubug_data.as_deref()).is_none() {
        find_store_marker(&home)
    } else {
        None
    };
    let xdg = env("XDG_DATA_HOME");
    resolve_path(&store_root_from(
        root_arg,
        zubug_data.as_deref(),
        marker.as_deref(),
        xdg.as_deref(),
        &home,
    ))
}

/// Config directory resolution:
/// ZUBUG_CONFIG_DIR > XDG_CONFIG_HOME/zubug > HOME/.config/zubug.
pub fn config_dir_from(
    zubug_config_dir: Option<&str>,
    xdg_config_home: Option<&str>,
    home: &Path,
) -> PathBuf {
    if let Some(dir) = nonempty(zubug_config_dir) {
        return expand_with_home(dir, home);
    }
    if let Some(xdg) = nonempty(xdg_config_home) {
        return expand_with_home(xdg, home).join("zubug");
    }
    home.join(".config").join("zubug")
}

pub fn config_dir() -> PathBuf {
    let home = home_dir();
    let zubug = env("ZUBUG_CONFIG_DIR");
    let xdg = env("XDG_CONFIG_HOME");
    config_dir_from(zubug.as_deref(), xdg.as_deref(), &home)
}

/// Cache/wiki root resolution:
/// ZUBUG_CACHE > XDG_CACHE_HOME/zubug > HOME/.cache/zubug.
pub fn cache_root_from(
    zubug_cache: Option<&str>,
    xdg_cache_home: Option<&str>,
    home: &Path,
) -> PathBuf {
    if let Some(dir) = nonempty(zubug_cache) {
        return expand_with_home(dir, home);
    }
    if let Some(xdg) = nonempty(xdg_cache_home) {
        return expand_with_home(xdg, home).join("zubug");
    }
    home.join(".cache").join("zubug")
}

pub fn cache_root() -> PathBuf {
    let home = home_dir();
    let zubug = env("ZUBUG_CACHE");
    let xdg = env("XDG_CACHE_HOME");
    resolve_path(&cache_root_from(
        zubug.as_deref(),
        xdg.as_deref(),
        &home,
    ))
}

/// Install bin directory resolution:
/// ZUBUG_BIN_DIR > XDG_BIN_HOME > HOME/.local/bin.
pub fn bin_dir_from(
    zubug_bin_dir: Option<&str>,
    xdg_bin_home: Option<&str>,
    home: &Path,
) -> PathBuf {
    if let Some(dir) = nonempty(zubug_bin_dir) {
        return expand_with_home(dir, home);
    }
    if let Some(xdg) = nonempty(xdg_bin_home) {
        return expand_with_home(xdg, home);
    }
    home.join(".local").join("bin")
}

pub fn bin_dir() -> PathBuf {
    let home = home_dir();
    let zubug = env("ZUBUG_BIN_DIR");
    let xdg = env("XDG_BIN_HOME");
    bin_dir_from(zubug.as_deref(), xdg.as_deref(), &home)
}

/// Web state directory: ZUBUG_WEB_DATA_DIR > store root.
/// Returns the resolved directory and whether it came from the env override.
pub fn web_data_dir(store_root: &Path) -> (PathBuf, bool) {
    let override_dir = env("ZUBUG_WEB_DATA_DIR");
    if nonempty(override_dir.as_deref()).is_some() {
        (
            web_data_dir_from(override_dir.as_deref(), store_root, &home_dir()),
            true,
        )
    } else {
        (store_root.to_path_buf(), false)
    }
}

pub fn web_data_dir_from(
    zubug_web_data_dir: Option<&str>,
    store_root: &Path,
    home: &Path,
) -> PathBuf {
    if let Some(dir) = nonempty(zubug_web_data_dir) {
        return expand_with_home(dir, home);
    }
    store_root.to_path_buf()
}

/// Snapshot file resolution:
/// ZUBUG_SNAPSHOT > ZUBUG_WEB_DATA_DIR/snapshot.db > store root/web-snapshot.db.
pub fn snapshot_path_from(
    zubug_snapshot: Option<&str>,
    zubug_web_data_dir: Option<&str>,
    store_root: &Path,
    home: &Path,
) -> PathBuf {
    if let Some(file) = nonempty(zubug_snapshot) {
        return expand_with_home(file, home);
    }
    if let Some(dir) = nonempty(zubug_web_data_dir) {
        return expand_with_home(dir, home).join("snapshot.db");
    }
    store_root.join("web-snapshot.db")
}

pub fn snapshot_path(store_root: &Path) -> PathBuf {
    let snapshot = env("ZUBUG_SNAPSHOT");
    let web_dir = env("ZUBUG_WEB_DATA_DIR");
    snapshot_path_from(snapshot.as_deref(), web_dir.as_deref(), store_root, &home_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/home/tester";

    fn home() -> PathBuf {
        PathBuf::from(HOME)
    }

    #[test]
    fn store_root_precedence_is_root_then_data_then_marker_then_xdg_then_home() {
        let marker = PathBuf::from("/mnt/zubug");
        let xdg = Some("/xdg-data");

        assert_eq!(
            store_root_from(
                Some("/flag/store"),
                Some("/env/store"),
                Some(&marker),
                xdg,
                &home()
            ),
            PathBuf::from("/flag/store")
        );
        assert_eq!(
            store_root_from(None, Some("/env/store"), Some(&marker), xdg, &home()),
            PathBuf::from("/env/store")
        );
        assert_eq!(
            store_root_from(None, None, Some(&marker), xdg, &home()),
            marker
        );
        assert_eq!(
            store_root_from(None, None, None, xdg, &home()),
            PathBuf::from("/xdg-data/zubug")
        );
        assert_eq!(
            store_root_from(None, None, None, None, &home()),
            PathBuf::from("/home/tester/.local/share/zubug")
        );
    }

    #[test]
    fn store_root_treats_empty_and_whitespace_overrides_as_unset() {
        assert_eq!(
            store_root_from(Some("  "), Some(""), None, Some(""), &home()),
            PathBuf::from("/home/tester/.local/share/zubug")
        );
        assert_eq!(
            store_root_from(None, Some(""), Some(Path::new("/marker/store")), None, &home()),
            PathBuf::from("/marker/store")
        );
    }

    #[test]
    fn config_dir_precedence_is_config_then_xdg_then_home() {
        assert_eq!(
            config_dir_from(Some("/custom/config"), Some("/xdg-config"), &home()),
            PathBuf::from("/custom/config")
        );
        assert_eq!(
            config_dir_from(None, Some("/xdg-config"), &home()),
            PathBuf::from("/xdg-config/zubug")
        );
        assert_eq!(
            config_dir_from(None, None, &home()),
            PathBuf::from("/home/tester/.config/zubug")
        );
    }

    #[test]
    fn config_dir_treats_empty_and_whitespace_overrides_as_unset() {
        assert_eq!(
            config_dir_from(Some(""), Some(""), &home()),
            PathBuf::from("/home/tester/.config/zubug")
        );
        assert_eq!(
            config_dir_from(Some("  "), Some("/xdg-config"), &home()),
            PathBuf::from("/xdg-config/zubug")
        );
    }

    #[test]
    fn cache_root_precedence_is_cache_then_xdg_then_home() {
        assert_eq!(
            cache_root_from(Some("/custom/cache"), Some("/xdg-cache"), &home()),
            PathBuf::from("/custom/cache")
        );
        assert_eq!(
            cache_root_from(None, Some("/xdg-cache"), &home()),
            PathBuf::from("/xdg-cache/zubug")
        );
        assert_eq!(
            cache_root_from(None, None, &home()),
            PathBuf::from("/home/tester/.cache/zubug")
        );
    }

    #[test]
    fn cache_root_treats_empty_and_whitespace_overrides_as_unset() {
        assert_eq!(
            cache_root_from(Some(""), Some(""), &home()),
            PathBuf::from("/home/tester/.cache/zubug")
        );
        assert_eq!(
            cache_root_from(Some("  "), Some("/xdg-cache"), &home()),
            PathBuf::from("/xdg-cache/zubug")
        );
    }

    #[test]
    fn bin_dir_precedence_is_override_then_xdg_bin_home_then_home_local_bin() {
        assert_eq!(
            bin_dir_from(Some("/custom/bin"), Some("/xdg-bin"), &home()),
            PathBuf::from("/custom/bin")
        );
        assert_eq!(
            bin_dir_from(None, Some("/xdg-bin"), &home()),
            PathBuf::from("/xdg-bin")
        );
        assert_eq!(
            bin_dir_from(None, None, &home()),
            PathBuf::from("/home/tester/.local/bin")
        );
    }

    #[test]
    fn bin_dir_treats_empty_and_whitespace_overrides_as_unset() {
        assert_eq!(
            bin_dir_from(Some(""), Some(""), &home()),
            PathBuf::from("/home/tester/.local/bin")
        );
        assert_eq!(
            bin_dir_from(Some(" "), Some("/xdg-bin"), &home()),
            PathBuf::from("/xdg-bin")
        );
    }

    #[test]
    fn web_data_dir_override_replaces_store_root_and_empty_falls_back() {
        let store = Path::new("/srv/store");
        assert_eq!(
            web_data_dir_from(Some("/srv/web-state"), store, &home()),
            PathBuf::from("/srv/web-state")
        );
        assert_eq!(web_data_dir_from(None, store, &home()), store.to_path_buf());
        assert_eq!(web_data_dir_from(Some(""), store, &home()), store.to_path_buf());
        assert_eq!(
            web_data_dir_from(Some("  "), store, &home()),
            store.to_path_buf()
        );
    }

    #[test]
    fn snapshot_precedence_is_file_override_then_web_data_dir_then_store_default() {
        let store = Path::new("/srv/store");
        assert_eq!(
            snapshot_path_from(
                Some("/srv/custom.sqlite"),
                Some("/srv/web-state"),
                store,
                &home()
            ),
            PathBuf::from("/srv/custom.sqlite")
        );
        assert_eq!(
            snapshot_path_from(None, Some("/srv/web-state"), store, &home()),
            PathBuf::from("/srv/web-state/snapshot.db")
        );
        assert_eq!(
            snapshot_path_from(None, None, store, &home()),
            PathBuf::from("/srv/store/web-snapshot.db")
        );
    }

    #[test]
    fn snapshot_empty_overrides_fall_back_to_store_default() {
        let store = Path::new("/srv/store");
        assert_eq!(
            snapshot_path_from(Some("  "), Some(""), store, &home()),
            PathBuf::from("/srv/store/web-snapshot.db")
        );
    }

    #[test]
    fn tilde_overrides_expand_against_the_given_home() {
        let store = Path::new("/srv/store");
        assert_eq!(
            config_dir_from(Some("~/custom-zubug"), None, &home()),
            PathBuf::from("/home/tester/custom-zubug")
        );
        assert_eq!(
            cache_root_from(Some("~/cache"), None, &home()),
            PathBuf::from("/home/tester/cache")
        );
        assert_eq!(
            bin_dir_from(Some("~/.bin"), None, &home()),
            PathBuf::from("/home/tester/.bin")
        );
        assert_eq!(
            web_data_dir_from(Some("~/web-state"), store, &home()),
            PathBuf::from("/home/tester/web-state")
        );
        assert_eq!(
            snapshot_path_from(Some("~/custom.sqlite"), Some("~/web-state"), store, &home()),
            PathBuf::from("/home/tester/custom.sqlite")
        );
        assert_eq!(
            snapshot_path_from(None, Some("~/web-state"), store, &home()),
            PathBuf::from("/home/tester/web-state/snapshot.db")
        );
        assert_eq!(
            snapshot_path_from(Some("~"), None, store, &home()),
            home()
        );
        assert_eq!(web_data_dir_from(Some("~"), store, &home()), home());
    }
}

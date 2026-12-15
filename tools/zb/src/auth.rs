use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{BufRead, IsTerminal, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::util::*;

const CREDENTIALS_VERSION: i64 = 1;

pub fn config_dir_from(xdg: Option<&str>, home: &Path) -> PathBuf {
    if let Some(dir) = xdg.filter(|s| !s.is_empty()) {
        return PathBuf::from(dir).join("zubug");
    }
    home.join(".config").join("zubug")
}

pub fn config_dir() -> PathBuf {
    config_dir_from(
        std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
        &home_dir(),
    )
}

pub fn credentials_path() -> PathBuf {
    config_dir().join("credentials.json")
}

fn private_mode(path: &Path) -> Res<()> {
    // symlink_metadata: a symlink is refused rather than followed, so a
    // planted link cannot redirect the token read somewhere else.
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("{}: {}", path.display(), os_error_text(&e)))?;
    if meta.file_type().is_symlink() {
        return zb_err(format!(
            "{}: must not be a symlink; pass the real file",
            path.display()
        ));
    }
    if !meta.is_file() {
        return zb_err(format!("{}: not a regular file", path.display()));
    }
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return zb_err(format!(
            "{}: must be mode 0600 (not readable by group or others); found {:03o} - run chmod 600 {}",
            path.display(),
            mode,
            path.display()
        ));
    }
    let uid = meta.uid();
    let euid = unsafe { libc::geteuid() };
    if uid != euid {
        return zb_err(format!(
            "{}: must be owned by the current user (uid {}); found uid {}",
            path.display(),
            euid,
            uid
        ));
    }
    Ok(())
}

/// Reads a bearer token from a private (0600) file, trimming ends.
pub fn load_server_token(path: &Path) -> Res<String> {
    private_mode(path)?;
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("{}: {}", path.display(), os_error_text(&e)))?;
    let token = text.trim().to_string();
    if token.is_empty() {
        return zb_err(format!("{}: token file is empty", path.display()));
    }
    Ok(token)
}

/// Atomically replaces the server token file with a new token: temp file
/// in the same directory created mode 0600, fsynced, renamed over the
/// target, directory fsynced. The token value is never logged.
pub fn write_server_token(path: &Path, token: &str) -> Res<()> {
    let parent = path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    if !parent.as_os_str().is_empty() {
        std::fs::create_dir_all(&parent).map_err(|e| os_error_text(&e))?;
    }
    let tmp = parent.join(format!(
        ".serve-token-tmp-{}-{}",
        std::process::id(),
        rand_hex(4)
    ));
    let write_tmp = |tmp: &Path| -> Res<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(tmp)
            .map_err(|e| os_error_text(&e))?;
        file.write_all(format!("{token}\n").as_bytes())
            .map_err(|e| os_error_text(&e))?;
        file.sync_all().map_err(|e| os_error_text(&e))?;
        drop(file);
        std::fs::set_permissions(tmp, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| os_error_text(&e))?;
        std::fs::rename(tmp, path).map_err(|e| os_error_text(&e))?;
        if let Ok(dir) = std::fs::File::open(&parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    };
    let result = write_tmp(&tmp);
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

pub fn hash_token(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// Constant-time bearer check: both sides are hashed to a fixed width first,
/// so neither the token's length nor its first differing byte leaks timing.
pub fn token_matches(expected: &[u8; 32], presented: Option<&str>) -> bool {
    let Some(presented) = presented else {
        return false;
    };
    let got = hash_token(presented);
    let mut diff = 0u8;
    for (a, b) in expected.iter().zip(got.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

fn empty_credentials() -> Value {
    json!({"version": CREDENTIALS_VERSION, "servers": {}})
}

pub fn load_credentials_at(path: &Path) -> Res<Value> {
    if !path.exists() {
        return Ok(empty_credentials());
    }
    private_mode(path)?;
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("{}: {}", path.display(), os_error_text(&e)))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| format!("{}: invalid JSON: {}", path.display(), e))?;
    let Some(root) = value.as_object() else {
        return zb_err(format!(
            "{}: credentials must be a JSON object",
            path.display()
        ));
    };
    if root.get("version").and_then(|v| v.as_i64()) != Some(CREDENTIALS_VERSION) {
        return zb_err(format!(
            "{}: unsupported credentials version (expected {})",
            path.display(),
            CREDENTIALS_VERSION
        ));
    }
    let Some(servers) = root.get("servers").and_then(|s| s.as_object()) else {
        return zb_err(format!("{}: servers must be a JSON object", path.display()));
    };
    for (url, entry) in servers {
        let ok = entry
            .as_object()
            .map(|e| e.get("token").map(|t| t.is_string()).unwrap_or(false))
            .unwrap_or(false);
        if !ok {
            return zb_err(format!(
                "{}: server {} must be an object with a token string",
                path.display(),
                name_text_str(url)
            ));
        }
    }
    Ok(value)
}

pub fn save_credentials_at(path: &Path, credentials: &Value) -> Res<()> {
    let parent = path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&parent).map_err(|e| os_error_text(&e))?;
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("{}: {}", parent.display(), os_error_text(&e)))?;
    let tmp = parent.join(format!(".credentials-tmp-{}", std::process::id()));
    let result = (|| -> Res<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("{}: {}", tmp.display(), os_error_text(&e)))?;
        file.write_all(json_dumps(credentials).as_bytes())
            .map_err(|e| os_error_text(&e))?;
        file.sync_all().map_err(|e| os_error_text(&e))?;
        drop(file);
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| os_error_text(&e))?;
        std::fs::rename(&tmp, path).map_err(|e| os_error_text(&e))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

pub fn load_credentials() -> Res<Value> {
    load_credentials_at(&credentials_path())
}

pub fn save_credentials(credentials: &Value) -> Res<()> {
    save_credentials_at(&credentials_path(), credentials)
}

pub fn saved_token(server: &str) -> Res<Option<String>> {
    let credentials = load_credentials()?;
    Ok(credentials
        .get("servers")
        .and_then(|s| s.get(server))
        .and_then(|e| e.get("token"))
        .and_then(|t| t.as_str())
        .map(|t| t.to_string()))
}

fn read_token_file(path: &Path) -> Res<String> {
    private_mode(path)?;
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("{}: {}", path.display(), os_error_text(&e)))?;
    let token = text.trim().to_string();
    if token.is_empty() {
        return zb_err(format!("{}: token file is empty", path.display()));
    }
    Ok(token)
}

fn read_token_stdin() -> Res<String> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        let mut text = String::new();
        stdin
            .lock()
            .read_to_string(&mut text)
            .map_err(|e| os_error_text(&e))?;
        let token = text.lines().next().unwrap_or("").trim().to_string();
        if token.is_empty() {
            return zb_err("no token on stdin");
        }
        return Ok(token);
    }
    eprint!("token: ");
    std::io::stderr().flush().map_err(|e| os_error_text(&e))?;
    let echo_off = std::process::Command::new("stty").arg("-echo").status();
    match echo_off {
        Ok(status) if status.success() => {}
        _ => {
            return zb_err(
                "cannot disable terminal echo (stty failed); pipe the token on stdin or use --token-file",
            )
        }
    }
    let mut line = String::new();
    let read = stdin.lock().read_line(&mut line);
    let _ = std::process::Command::new("stty").arg("echo").status();
    eprintln!();
    read.map_err(|e| os_error_text(&e))?;
    let token = line.trim().to_string();
    if token.is_empty() {
        return zb_err("no token entered");
    }
    Ok(token)
}

pub fn cmd_login(url: &str, token_file: Option<&str>) -> Res<i32> {
    let parsed = crate::client::parse_url(url)?;
    let key = parsed.key();
    let token = match token_file {
        Some(path) => read_token_file(&expanduser_str(path))?,
        None => read_token_stdin()?,
    };
    let mut credentials = load_credentials()?;
    let Some(servers) = credentials
        .get_mut("servers")
        .and_then(|s| s.as_object_mut())
    else {
        return zb_err("credentials file has no servers object");
    };
    servers.insert(key.clone(), json!({"token": token, "saved_at": utc_now()}));
    save_credentials(&credentials)?;
    println!(
        "credential saved for {} at {}",
        key,
        credentials_path().display()
    );
    Ok(0)
}

pub fn cmd_logout(url: Option<&str>) -> Res<i32> {
    let mut credentials = load_credentials()?;
    let Some(servers) = credentials
        .get_mut("servers")
        .and_then(|s| s.as_object_mut())
    else {
        return zb_err("credentials file has no servers object");
    };
    match url {
        Some(url) => {
            let key = crate::client::parse_url(url)?.key();
            if servers.remove(&key).is_some() {
                save_credentials(&credentials)?;
                println!("credential removed for {}", key);
            } else {
                println!("no saved credential for {}", key);
            }
        }
        None => {
            let count = servers.len();
            servers.clear();
            save_credentials(&credentials)?;
            println!("removed {} saved credential(s)", count);
        }
    }
    Ok(0)
}

pub fn cmd_status(url: Option<&str>, as_json: bool) -> Res<i32> {
    let path = credentials_path();
    let credentials = load_credentials()?;
    let filter = match url {
        Some(url) => Some(crate::client::parse_url(url)?.key()),
        None => None,
    };
    let servers = credentials
        .get("servers")
        .and_then(|s| s.as_object())
        .cloned()
        .unwrap_or_default();
    let mut keys: Vec<String> = servers.keys().cloned().collect();
    keys.sort();
    let entries: Vec<Value> = keys
        .iter()
        .filter(|key| filter.as_ref().map(|f| f == *key).unwrap_or(true))
        .map(|key| {
            json!({
                "url": key,
                "saved": true,
                "saved_at": servers.get(key).and_then(|e| e.get("saved_at")).cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    if as_json {
        print_json(&json!({
            "credentials_file": path.display().to_string(),
            "servers": entries,
        }));
        return Ok(0);
    }
    println!("credentials: {}", path.display());
    if entries.is_empty() {
        match &filter {
            Some(key) => println!("not logged in for {}", key),
            None => println!("no saved credentials"),
        }
    }
    for entry in &entries {
        let url = entry.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let saved_at = entry.get("saved_at").and_then(|v| v.as_str()).unwrap_or("");
        if saved_at.is_empty() {
            println!("{}: saved (token ****)", url);
        } else {
            println!("{}: saved {} (token ****)", url, saved_at);
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(name: &str) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/zb-tests/auth")
                .join(format!("{}-{}-{}", name, std::process::id(), n));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            TempDir { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn write_mode(path: &Path, text: &str, mode: u32) {
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn config_dir_prefers_nonempty_xdg() {
        let home = Path::new("/home/tester");
        assert_eq!(
            config_dir_from(Some("/xdg"), home),
            PathBuf::from("/xdg/zubug")
        );
        assert_eq!(
            config_dir_from(Some(""), home),
            PathBuf::from("/home/tester/.config/zubug")
        );
        assert_eq!(
            config_dir_from(None, home),
            PathBuf::from("/home/tester/.config/zubug")
        );
    }

    #[test]
    fn server_token_requires_private_regular_file() {
        let dir = TempDir::new("server-token");
        let good = dir.path.join("good");
        write_mode(&good, "  secret-token  \n", 0o600);
        assert_eq!(load_server_token(&good).unwrap(), "secret-token");

        let loose = dir.path.join("loose");
        write_mode(&loose, "secret-token\n", 0o644);
        let err = load_server_token(&loose).unwrap_err();
        assert!(err.contains("0600"), "{}", err);
        assert!(
            !err.contains("secret-token"),
            "must not leak the token: {}",
            err
        );

        let group = dir.path.join("group");
        write_mode(&group, "secret-token\n", 0o640);
        assert!(load_server_token(&group).is_err());

        let empty = dir.path.join("empty");
        write_mode(&empty, "  \n", 0o600);
        assert!(load_server_token(&empty).unwrap_err().contains("empty"));

        let missing = dir.path.join("missing");
        assert!(load_server_token(&missing).is_err());
        assert!(load_server_token(&dir.path).is_err());

        let link = dir.path.join("link");
        std::os::unix::fs::symlink(&good, &link).unwrap();
        let err = load_server_token(&link).unwrap_err();
        assert!(err.contains("symlink"), "{}", err);
        assert!(!err.contains("secret-token"), "must not leak: {}", err);
    }

    #[test]
    fn token_matching_is_exact_and_rejects_absent() {
        let expected = hash_token("correct horse battery staple");
        assert!(token_matches(
            &expected,
            Some("correct horse battery staple")
        ));
        assert!(!token_matches(
            &expected,
            Some("correct horse battery stapl")
        ));
        assert!(!token_matches(&expected, Some("")));
        assert!(!token_matches(&expected, None));
        assert!(!token_matches(
            &expected,
            Some("Correct horse battery staple")
        ));
    }

    #[test]
    fn credentials_roundtrip_is_private() {
        let dir = TempDir::new("credentials");
        let path = dir.path.join("credentials.json");
        assert_eq!(load_credentials_at(&path).unwrap(), empty_credentials());
        let mut creds = empty_credentials();
        creds["servers"]["http://127.0.0.1:8765"] =
            json!({"token": "tok-a", "saved_at": "2026-01-01T00:00:00Z"});
        creds["servers"]["http://127.0.0.1:9999"] = json!({"token": "tok-b"});
        save_credentials_at(&path, &creds).unwrap();
        let loaded = load_credentials_at(&path).unwrap();
        assert_eq!(loaded, creds);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = std::fs::metadata(&dir.path).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
    }

    #[test]
    fn credentials_reader_refuses_loose_permissions_and_bad_shapes() {
        let dir = TempDir::new("credentials-bad");
        let loose = dir.path.join("loose.json");
        write_mode(&loose, "{\"version\":1,\"servers\":{}}", 0o644);
        let err = load_credentials_at(&loose).unwrap_err();
        assert!(err.contains("0600"), "{}", err);

        let bad_version = dir.path.join("version.json");
        write_mode(&bad_version, "{\"version\":2,\"servers\":{}}", 0o600);
        assert!(load_credentials_at(&bad_version)
            .unwrap_err()
            .contains("version"));

        let bad_servers = dir.path.join("servers.json");
        write_mode(
            &bad_servers,
            "{\"version\":1,\"servers\":{\"http://h\":{}}}",
            0o600,
        );
        assert!(load_credentials_at(&bad_servers)
            .unwrap_err()
            .contains("token"));

        let bad_json = dir.path.join("json.json");
        write_mode(&bad_json, "{", 0o600);
        assert!(load_credentials_at(&bad_json)
            .unwrap_err()
            .contains("invalid JSON"));
    }

    #[tear_pbt::test]
    fn token_compare_matches_only_the_exact_token() {
        use tear_pbt::prelude::*;
        let gen = gens::tuple((
            gens::alphanumeric().max_len(11).map(|s| format!("t{s}")),
            gens::u8_range(0..=255),
        ));
        property(gen, |_cx, (token, pick): (String, u8)| {
            let expected = hash_token(&token);
            prop_assert!(token_matches(&expected, Some(&token)), "token-matches-itself");
            prop_assert!(!token_matches(&expected, Some("")), "empty-token-never-matches");
            prop_assert!(!token_matches(&expected, None), "missing-token-never-matches");
            let mut mutated = token.clone();
            let idx = (pick as usize) % mutated.len();
            let orig = mutated.as_bytes()[idx];
            let repl = if orig == b'x' { b'y' } else { b'x' };
            mutated.replace_range(idx..idx + 1, &(repl as char).to_string());
            prop_assert!(mutated != token, "mutation-changes-token");
            prop_assert!(
                !token_matches(&expected, Some(&mutated)),
                "one-char-mutated-token-never-matches"
            );
        })
        .example(("a".to_string(), 0u8))
        .example(("token-123".to_string(), 3u8))
        .check();
    }

}

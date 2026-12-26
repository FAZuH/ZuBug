use std::io::BufRead;
use std::io::IsTerminal;
use std::io::Read;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;

use serde_json::json;
use serde_json::Value;
use zb_server::auth::private_mode;

use crate::util::*;

const CREDENTIALS_VERSION: i64 = 1;

#[cfg(test)]
pub fn config_dir_from(xdg: Option<&str>, home: &Path) -> PathBuf {
    crate::dirs::config_dir_from(None, xdg, home)
}

pub fn config_dir() -> PathBuf {
    crate::dirs::config_dir()
}

pub fn credentials_path() -> PathBuf {
    config_dir().join("credentials.json")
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

fn read_secret_stdin(
    prompt: &str,
    trim: bool,
    empty_piped: &str,
    empty_tty: &str,
    stty_hint: &str,
) -> Res<String> {
    let stdin = std::io::stdin();
    let clean_line = |line: &str| -> String {
        if trim {
            line.trim().to_string()
        } else {
            line.trim_end_matches(['\n', '\r']).to_string()
        }
    };
    if !stdin.is_terminal() {
        let mut text = String::new();
        stdin
            .lock()
            .read_to_string(&mut text)
            .map_err(|e| os_error_text(&e))?;
        let value = clean_line(text.lines().next().unwrap_or(""));
        if value.is_empty() {
            return zb_err(empty_piped);
        }
        return Ok(value);
    }
    eprint!("{prompt}");
    std::io::stderr().flush().map_err(|e| os_error_text(&e))?;
    let echo_off = std::process::Command::new("stty").arg("-echo").status();
    match echo_off {
        Ok(status) if status.success() => {}
        _ => return zb_err(stty_hint),
    }
    let mut line = String::new();
    let read = stdin.lock().read_line(&mut line);
    let _ = std::process::Command::new("stty").arg("echo").status();
    eprintln!();
    read.map_err(|e| os_error_text(&e))?;
    let value = clean_line(&line);
    if value.is_empty() {
        return zb_err(empty_tty);
    }
    Ok(value)
}

fn read_token_stdin() -> Res<String> {
    read_secret_stdin(
        "token: ",
        true,
        "no token on stdin",
        "no token entered",
        "cannot disable terminal echo (stty failed); pipe the token on stdin or use --token-file",
    )
}

/// The new password for `zb account reset-password`: read from a prompt or
/// stdin, never from argv.
pub fn read_password_stdin() -> Res<String> {
    read_secret_stdin(
        "new password: ",
        false,
        "no password on stdin",
        "no password entered",
        "cannot disable terminal echo (stty failed); pipe the password on stdin",
    )
}

/// Set an account's password in the server's auth.db, end its sessions, and
/// for `admin` update the rollback credential copy.
pub fn cmd_account_reset_password(
    store: &crate::store::Store,
    name: &str,
    password: &str,
) -> Res<i32> {
    let (web_dir, _) = crate::dirs::web_data_dir(&store.root);
    let db = zb_server::webauth::AuthDb::open(&web_dir)
        .map_err(|e| format!("cannot open auth database: {e}"))?;
    use zb_server::webauth::AuthErr;
    match db.reset_password(name, password) {
        Ok(()) => {
            println!("password reset for {}", name);
            Ok(0)
        }
        Err(AuthErr::TooShort) => zb_err(format!(
            "password must be at least {} characters",
            zb_server::webauth::MIN_PASSWORD_LEN
        )),
        Err(AuthErr::NotFound) => zb_err(format!("account not found: {}", name_text_str(name))),
        Err(AuthErr::InvalidName) => zb_err("invalid account name"),
        Err(
            AuthErr::InvalidCredentials
            | AuthErr::AlreadyExists
            | AuthErr::NotAllowed
            | AuthErr::Disabled,
        ) => {
            zb_err("account cannot be reset")
        }
        Err(AuthErr::Internal(msg)) => zb_err(msg),
    }
}

pub fn cmd_login(url: &str, token_file: Option<&str>) -> Res<i32> {
    let key = crate::client::parse_origin_key(url)?;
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
            let key = crate::client::parse_origin_key(url)?;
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
        Some(url) => Some(crate::client::parse_origin_key(url)?),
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

fn git_credential_input() -> Res<Vec<(String, String)>> {
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let mut pairs = vec![];
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).map_err(|e| os_error_text(&e))?;
        if read == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((key, value)) = trimmed.split_once('=') {
            pairs.push((key.to_string(), value.to_string()));
        }
    }
    Ok(pairs)
}

pub fn cmd_git_credential(action: &str) -> Res<i32> {
    let pairs = git_credential_input()?;
    match action {
        "get" => {
            let protocol = pairs
                .iter()
                .find(|(key, _)| key == "protocol")
                .map(|(_, value)| value.trim().to_ascii_lowercase());
            let host = pairs
                .iter()
                .find(|(key, _)| key == "host")
                .map(|(_, value)| value.trim().to_string());
            let (Some(protocol), Some(host)) = (protocol, host) else {
                return Ok(0);
            };
            if (protocol != "http" && protocol != "https") || host.is_empty() {
                return Ok(0);
            }
            let Ok(origin) = crate::client::parse_origin(&format!("{}://{}", protocol, host))
            else {
                return Ok(0);
            };
            let key = origin.key();
            let Some(token) = saved_token(&key)? else {
                return Ok(0);
            };
            if token.is_empty() || token.chars().any(|c| c.is_control()) {
                return zb_err(
                    "saved credential is malformed (empty or control characters); run: zb auth login",
                );
            }
            println!("username=zb");
            println!("password={}", token);
            Ok(0)
        }
        "store" | "erase" => Ok(0),
        other => zb_err(format!(
            "unknown git credential action: {} (expected get, store or erase)",
            name_text_str(other)
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::Ordering;

    use super::*;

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
}

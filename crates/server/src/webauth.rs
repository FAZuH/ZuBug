use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use argon2::password_hash::SaltString;
use argon2::Argon2;
use argon2::PasswordHash;
use argon2::PasswordHasher;
use argon2::PasswordVerifier;
use rand_core::OsRng;
use rusqlite::params;
use rusqlite::Connection;
use rusqlite::OpenFlags;
use rusqlite::OptionalExtension;
use sha2::Digest;
use sha2::Sha256;

use crate::util::*;

pub const SESSION_COOKIE: &str = "zb_session";
pub const SESSION_TTL_SECS: i64 = 7 * 24 * 3600;
pub const MIN_PASSWORD_LEN: usize = 8;

#[derive(Debug, PartialEq, Eq)]
pub enum AuthErr {
    AlreadyExists,
    TooShort,
    InvalidCredentials,
    Internal(String),
}

type AuthResult<T> = Result<T, AuthErr>;

fn internal(msg: impl Into<String>) -> AuthErr {
    AuthErr::Internal(msg.into())
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Strict /dev/urandom read: session and token material must not fall back
/// to a predictable source when the OS RNG is unavailable.
pub fn random_bytes(n: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; n];
    let mut f = std::fs::File::open("/dev/urandom").map_err(|e| os_error_text(&e))?;
    f.read_exact(&mut buf).map_err(|e| os_error_text(&e))?;
    Ok(buf)
}

fn b64url_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(n >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[n as usize & 63] as char);
        }
    }
    out
}

fn hex_encode(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

fn session_token_hash(token: &str) -> String {
    hex_encode(&Sha256::digest(token.as_bytes()))
}

/// Set behind a TLS proxy. It cannot be detected: the proxy may be two hops
/// away, and this server only sees plain HTTP.
fn secure_attribute() -> &'static str {
    match std::env::var("ZUBUG_WEB_SECURE_COOKIE") {
        Ok(value) if value == "1" => "; Secure",
        _ => "",
    }
}

pub fn session_cookie_header(token: &str) -> String {
    format!(
        "{SESSION_COOKIE}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={SESSION_TTL_SECS}{}",
        secure_attribute()
    )
}

pub fn clear_cookie_header() -> String {
    format!(
        "{SESSION_COOKIE}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0{}",
        secure_attribute()
    )
}

/// The web login database: one argon2id credential plus hashed session
/// tokens, in <web data dir>/auth.db (default <root>/auth.db), separate
/// from the store database. Only the serve process opens it.
#[derive(Clone, Debug)]
pub struct AuthDb {
    path: PathBuf,
}

impl AuthDb {
    pub fn open(root: &Path) -> Result<Self, String> {
        let db = AuthDb {
            path: root.join("auth.db"),
        };
        db.init()?;
        Ok(db)
    }

    fn init(&self) -> Result<(), String> {
        let conn = self.conn()?;
        conn.busy_timeout(Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS credential (                 id INTEGER PRIMARY KEY CHECK (id = 1),                  salt TEXT NOT NULL,                  password_hash TEXT NOT NULL,                  created_at INTEGER NOT NULL);             CREATE TABLE IF NOT EXISTS sessions (                 token_hash TEXT PRIMARY KEY,                  expires_at INTEGER NOT NULL,                  created_at INTEGER NOT NULL);             CREATE TABLE IF NOT EXISTS token_resets (                 id INTEGER PRIMARY KEY AUTOINCREMENT,                  created_at INTEGER NOT NULL);",
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn conn(&self) -> Result<Connection, String> {
        // auth.db holds the password hash and session hashes: create/touch
        // it 0600 (no world-readable window on recreate), enforce 0600 on
        // existing files, and surface any failure instead of ignoring it.
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .mode(0o600)
            .open(&self.path)
            .map_err(|e| format!("{}: {}", self.path.display(), e))?;
        std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("{}: {}", self.path.display(), e))?;
        let conn = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )
        .map_err(|e| format!("{}: {}", self.path.display(), e))?;
        conn.busy_timeout(Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        Ok(conn)
    }

    pub fn has_credential(&self) -> AuthResult<bool> {
        let conn = self.conn().map_err(internal)?;
        let found: Option<i64> = conn
            .query_row("SELECT id FROM credential WHERE id = 1", [], |r| r.get(0))
            .optional()
            .map_err(|e| internal(e.to_string()))?;
        Ok(found.is_some())
    }

    /// First-run setup: store the credential and mint a session. Fails with
    /// AlreadyExists once a credential is set (setup runs exactly once).
    pub fn create_credential(&self, password: &str) -> AuthResult<String> {
        if password.chars().count() < MIN_PASSWORD_LEN {
            return Err(AuthErr::TooShort);
        }
        if self.has_credential()? {
            return Err(AuthErr::AlreadyExists);
        }
        let salt = SaltString::generate(&mut OsRng);
        let hash = Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map_err(|e| internal(e.to_string()))?;
        let conn = self.conn().map_err(internal)?;
        let inserted = conn
            .execute(
                "INSERT OR IGNORE INTO credential (id, salt, password_hash, created_at) VALUES (1, ?1, ?2, ?3)",
                params![salt.as_str(), hash.to_string(), now_secs()],
            )
            .map_err(|e| internal(e.to_string()))?;
        if inserted == 0 {
            return Err(AuthErr::AlreadyExists);
        }
        drop(conn);
        self.create_session()
    }

    pub fn verify_password(&self, password: &str) -> AuthResult<String> {
        let conn = self.conn().map_err(internal)?;
        let stored: Option<String> = conn
            .query_row(
                "SELECT password_hash FROM credential WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| internal(e.to_string()))?;
        drop(conn);
        let Some(stored) = stored else {
            return Err(AuthErr::InvalidCredentials);
        };
        let parsed = PasswordHash::new(&stored).map_err(|_| AuthErr::InvalidCredentials)?;
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .map_err(|_| AuthErr::InvalidCredentials)?;
        self.create_session()
    }

    pub fn create_session(&self) -> AuthResult<String> {
        let token = b64url_encode(&random_bytes(32).map_err(internal)?);
        let now = now_secs();
        let conn = self.conn().map_err(internal)?;
        conn.execute(
            "INSERT INTO sessions (token_hash, expires_at, created_at) VALUES (?1, ?2, ?3)",
            params![session_token_hash(&token), now + SESSION_TTL_SECS, now],
        )
        .map_err(|e| internal(e.to_string()))?;
        Ok(token)
    }

    /// Whether the presented cookie token names a live session. Expired
    /// sessions are deleted as a side effect.
    pub fn validate_session(&self, token: Option<&str>) -> AuthResult<bool> {
        let Some(token) = token else {
            return Ok(false);
        };
        if token.is_empty() {
            return Ok(false);
        }
        let hash = session_token_hash(token);
        let conn = self.conn().map_err(internal)?;
        let expires: Option<i64> = conn
            .query_row(
                "SELECT expires_at FROM sessions WHERE token_hash = ?1",
                params![hash],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| internal(e.to_string()))?;
        let Some(expires) = expires else {
            return Ok(false);
        };
        if expires <= now_secs() {
            let _ = conn.execute("DELETE FROM sessions WHERE token_hash = ?1", params![hash]);
            return Ok(false);
        }
        Ok(true)
    }

    pub fn delete_session(&self, token: Option<&str>) -> AuthResult<()> {
        let Some(token) = token.filter(|t| !t.is_empty()) else {
            return Ok(());
        };
        let conn = self.conn().map_err(internal)?;
        conn.execute(
            "DELETE FROM sessions WHERE token_hash = ?1",
            params![session_token_hash(token)],
        )
        .map_err(|e| internal(e.to_string()))?;
        Ok(())
    }

    /// Audit marker for an MCP token reset: timestamp only, never the value.
    pub fn record_token_reset(&self) -> Result<(), String> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO token_resets (created_at) VALUES (?1)",
            params![now_secs()],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// New MCP bearer token material: 32 random bytes, hex.
pub fn generate_mcp_token() -> Result<String, String> {
    Ok(hex_encode(&random_bytes(32)?))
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
                .join("../../target/zb-tests/webauth")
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

    #[test]
    fn credential_lifecycle_setup_verify_and_wrong_password() {
        let dir = TempDir::new("lifecycle");
        let db = AuthDb::open(&dir.path).unwrap();
        assert!(!db.has_credential().unwrap());
        assert_eq!(
            db.verify_password("correct horse battery"),
            Err(AuthErr::InvalidCredentials)
        );

        assert_eq!(db.create_credential("short"), Err(AuthErr::TooShort));
        assert!(!db.has_credential().unwrap());

        let session = db.create_credential("correct horse battery").unwrap();
        assert!(db.has_credential().unwrap());
        assert!(db.validate_session(Some(&session)).unwrap());
        assert_eq!(
            db.create_credential("another password"),
            Err(AuthErr::AlreadyExists)
        );

        assert_eq!(
            db.verify_password("wrong password"),
            Err(AuthErr::InvalidCredentials)
        );
        let session2 = db.verify_password("correct horse battery").unwrap();
        assert!(db.validate_session(Some(&session2)).unwrap());

        db.delete_session(Some(&session2)).unwrap();
        assert!(!db.validate_session(Some(&session2)).unwrap());
        assert!(!db.validate_session(None).unwrap());
        assert!(!db.validate_session(Some("bogus")).unwrap());
    }

    #[test]
    fn expired_sessions_are_rejected_and_pruned() {
        let dir = TempDir::new("expiry");
        let db = AuthDb::open(&dir.path).unwrap();
        let session = db.create_credential("correct horse battery").unwrap();
        let conn = db.conn().unwrap();
        conn.execute(
            "UPDATE sessions SET expires_at = ?1",
            params![now_secs() - 1],
        )
        .unwrap();
        drop(conn);
        assert!(!db.validate_session(Some(&session)).unwrap());
        let conn = db.conn().unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "expired row pruned on validate");
    }

    #[test]
    fn stored_session_is_hashed_not_plaintext_and_file_is_private() {
        let dir = TempDir::new("hashing");
        let db = AuthDb::open(&dir.path).unwrap();
        let session = db.create_credential("correct horse battery").unwrap();
        assert_eq!(session.len(), 43, "32 bytes base64url without padding");
        let conn = db.conn().unwrap();
        let stored: String = conn
            .query_row("SELECT token_hash FROM sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, session_token_hash(&session));
        assert_ne!(stored, session);
        let phc: String = conn
            .query_row("SELECT password_hash FROM credential", [], |r| r.get(0))
            .unwrap();
        assert!(phc.starts_with("$argon2id$"), "{}", phc);
        assert!(!phc.contains("correct horse"));
        drop(conn);
        let mode = std::fs::metadata(&db.path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[tear_pbt::test]
    fn session_lifecycle_for_generated_passwords() {
        use tear_pbt::prelude::*;
        // Argon2 per hash/verify is slow: cap runs modestly (see .runs(20)).
        property(gens::alphanumeric().max_len(12), |_cx, password: String| {
            let dir = TempDir::new("pbt-session");
            let db = AuthDb::open(&dir.path).unwrap();
            if password.chars().count() < MIN_PASSWORD_LEN {
                prop_assert_eq!(
                    db.create_credential(&password),
                    Err(AuthErr::TooShort),
                    "short-password-rejected"
                );
                prop_assert!(
                    !db.has_credential().unwrap(),
                    "short-password-stores-nothing"
                );
                return;
            }
            let session = db.create_credential(&password).expect("setup succeeds");
            prop_assert!(
                db.validate_session(Some(&session)).unwrap(),
                "setup-session-validates"
            );
            prop_assert_eq!(
                db.create_credential(&password),
                Err(AuthErr::AlreadyExists),
                "second-setup-rejected"
            );
            let mut mutated = password.clone();
            let last = mutated.chars().last().unwrap();
            let repl = if last == 'x' { "y" } else { "x" };
            mutated.replace_range(mutated.len() - last.len_utf8().., repl);
            prop_assert_eq!(
                db.verify_password(&mutated),
                Err(AuthErr::InvalidCredentials),
                "mutated-password-never-logs-in"
            );
            let login_session = db
                .verify_password(&password)
                .expect("exact password logs in");
            prop_assert!(
                db.validate_session(Some(&login_session)).unwrap(),
                "login-session-validates"
            );
            db.delete_session(Some(&login_session)).unwrap();
            prop_assert!(
                !db.validate_session(Some(&login_session)).unwrap(),
                "session-invalid-after-logout"
            );
        })
        .runs(20)
        // Slower CI runners: argon2 trials can exceed the 2s pr-profile slow_case budget.
        .slow_case_ms(Some(10_000))
        // Argon2 trials on slower CI runners blow the pr profile's 30s Phase 3
        // budget (TooSlow at ~14-20 trials); 180s keeps the run count while
        // still bounding a genuine hang.
        .total_generation_timeout_ms(Some(180_000))
        .example(String::new())
        .example("short".to_string())
        .example("1234567".to_string())
        .example("12345678".to_string())
        .example("correct horse battery".to_string())
        .check();
    }


    #[tear_pbt::test]
    fn session_expiry_boundary_for_generated_offsets() {
        use tear_pbt::prelude::*;
        // Argon2 setup per run: modest run count.
        property(
            gens::constant_from([-120i64, -1, 0, 120]),
            |_cx, offset: i64| {
                let dir = TempDir::new("pbt-expiry");
                let db = AuthDb::open(&dir.path).unwrap();
                let session = db
                    .create_credential("correct horse battery")
                    .expect("setup succeeds");
                {
                    let conn = db.conn().unwrap();
                    conn.execute(
                        "UPDATE sessions SET expires_at = ?1",
                        params![now_secs() + offset],
                    )
                    .unwrap();
                }
                let valid = db.validate_session(Some(&session)).unwrap();
                if offset > 0 {
                    prop_assert!(valid, "session-valid-before-expiry");
                } else {
                    prop_assert!(!valid, "session-invalid-at-or-after-expiry");
                    let conn = db.conn().unwrap();
                    let count: i64 = conn
                        .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
                        .unwrap();
                    prop_assert_eq!(count, 0, "expired-session-pruned");
                }
            },
        )
        .runs(20)
        // Slower CI runners: argon2 trials can exceed the 2s pr-profile slow_case budget.
        .slow_case_ms(Some(10_000))
        .example(-120i64)
        .example(-1i64)
        .example(0i64)
        .example(120i64)
        .check();
    }

    #[tear_pbt::test]
    fn password_edges_unicode_whitespace_and_length() {
        use tear_pbt::prelude::*;
        // Argon2 per setup/verify: modest run count.
        let edges = gens::constant_from([
            "        ",
            "       ",
            "\u{e9}\u{e9}\u{e9}\u{e9}",
            "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
            "\u{1f511}\u{1f511}\u{1f511}\u{1f511}\u{1f511}\u{1f511}\u{1f511}\u{1f511}",
        ])
        .map(|s: &str| s.to_string());
        let gen = gens::one_of([
            gens::string().max_len(20),
            gens::alphanumeric().max_len(20),
            edges,
        ]);
        property(gen, |_cx, password: String| {
            let dir = TempDir::new("pbt-password");
            let db = AuthDb::open(&dir.path).unwrap();
            let chars = password.chars().count();
            if chars < MIN_PASSWORD_LEN {
                prop_assert_eq!(
                    db.create_credential(&password),
                    Err(AuthErr::TooShort),
                    "password-under-8-chars-rejected"
                );
                prop_assert!(
                    !db.has_credential().unwrap(),
                    "under-minimum-stores-nothing"
                );
                return;
            }
            let session = db.create_credential(&password).expect("setup succeeds");
            prop_assert!(
                db.validate_session(Some(&session)).unwrap(),
                "edge-password-session-validates"
            );
            let login = db
                .verify_password(&password)
                .expect("exact password logs in");
            prop_assert!(
                db.validate_session(Some(&login)).unwrap(),
                "exact-password-roundtrips"
            );
            let mut mutated = password.clone();
            let last = mutated.chars().last().unwrap();
            let repl = if last == 'x' { "y" } else { "x" };
            mutated.replace_range(mutated.len() - last.len_utf8().., repl);
            prop_assert_eq!(
                db.verify_password(&mutated),
                Err(AuthErr::InvalidCredentials),
                "mutated-password-never-logs-in-any-charset"
            );
            prop_assert_eq!(
                db.verify_password("x"),
                Err(AuthErr::InvalidCredentials),
                "login-gate-is-equality-not-length"
            );
        })
        .runs(20)
        // Slower CI runners: argon2 trials can exceed the 2s pr-profile slow_case budget.
        .slow_case_ms(Some(10_000))
        // Argon2 trials on slower CI runners blow the pr profile's 30s Phase 3
        // budget (TooSlow at ~14-20 trials); 180s keeps the run count while
        // still bounding a genuine hang.
        .total_generation_timeout_ms(Some(180_000))
        .example("        ".to_string())
        .example("       ".to_string())
        .example("\u{e9}\u{e9}\u{e9}\u{e9}".to_string())
        .example("\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}".to_string())
        .example("a".repeat(200))
        .check();
    }

}

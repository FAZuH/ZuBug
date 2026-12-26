use std::collections::BTreeSet;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;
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
use rusqlite::TransactionBehavior;
use sha2::Digest;
use sha2::Sha256;

use crate::util::*;

pub const SESSION_COOKIE: &str = "zb_session";
pub const SESSION_TTL_SECS: i64 = 7 * 24 * 3600;
pub const MIN_PASSWORD_LEN: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Admin,
    Reviewer,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Reviewer => "reviewer",
        }
    }

    fn parse(value: &str) -> Option<Role> {
        match value {
            "admin" => Some(Role::Admin),
            "reviewer" => Some(Role::Reviewer),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: i64,
    pub name: String,
    pub role: Role,
    pub disabled: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub name: String,
    pub assigned_by: String,
    pub assigned_at: i64,
    pub removed_by: Option<String>,
    pub removed_at: Option<i64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AuthErr {
    AlreadyExists,
    TooShort,
    InvalidCredentials,
    InvalidName,
    NotFound,
    NotAllowed,
    Disabled,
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

/// Deterministic test seams: pause a caller after its read/verify and before
/// its Immediate transaction, so a concurrency unit test can commit a racing
/// write in the gap. Only armed for one test database path.
#[cfg(test)]
mod test_hooks {
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    use std::sync::Arc;
    use std::sync::Mutex;

    struct Pause {
        path: PathBuf,
        arrivals: Arc<AtomicUsize>,
        released: Arc<AtomicBool>,
    }

    static OWN_PASSWORD: Mutex<Option<Pause>> = Mutex::new(None);
    static LOGIN: Mutex<Option<Pause>> = Mutex::new(None);

    fn arm(target: &Mutex<Option<Pause>>, path: &Path) -> (Arc<AtomicUsize>, Arc<AtomicBool>) {
        let arrivals = Arc::new(AtomicUsize::new(0));
        let released = Arc::new(AtomicBool::new(false));
        *target.lock().unwrap_or_else(|p| p.into_inner()) = Some(Pause {
            path: path.to_path_buf(),
            arrivals: Arc::clone(&arrivals),
            released: Arc::clone(&released),
        });
        (arrivals, released)
    }

    fn disarm(target: &Mutex<Option<Pause>>) {
        *target.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    fn pause(target: &Mutex<Option<Pause>>, path: &Path) {
        let state = {
            let guard = target.lock().unwrap_or_else(|p| p.into_inner());
            match guard.as_ref() {
                Some(state) if state.path == path => {
                    Some((Arc::clone(&state.arrivals), Arc::clone(&state.released)))
                }
                _ => None,
            }
        };
        if let Some((arrivals, released)) = state {
            arrivals.fetch_add(1, Ordering::SeqCst);
            while !released.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }

    pub fn arm_own_password(path: &Path) -> (Arc<AtomicUsize>, Arc<AtomicBool>) {
        arm(&OWN_PASSWORD, path)
    }
    pub fn disarm_own_password() {
        disarm(&OWN_PASSWORD);
    }
    pub fn pause_own_password(path: &Path) {
        pause(&OWN_PASSWORD, path);
    }
    pub fn arm_login(path: &Path) -> (Arc<AtomicUsize>, Arc<AtomicBool>) {
        arm(&LOGIN, path)
    }
    pub fn disarm_login() {
        disarm(&LOGIN);
    }
    pub fn pause_login(path: &Path) {
        pause(&LOGIN, path);
    }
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

/// Whether `name` is a valid reviewer account name: lower-case letters,
/// digits, `_` and `-`, at most 32 characters, and not a reserved name.
pub fn valid_account_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let Some(first) = bytes.first() else {
        return false;
    };
    if bytes.len() > 32 || !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
    {
        return false;
    }
    !matches!(name, "admin" | "operator" | "agent")
}

fn make_hash(password: &str) -> AuthResult<(String, String)> {
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| internal(e.to_string()))?;
    Ok((salt.as_str().to_string(), hash.to_string()))
}

fn verify_hash(password: &str, stored: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// A valid hash verified for a name that does not exist, so an unknown name
/// takes the same argon2 work as a wrong password.
fn dummy_hash() -> &'static str {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(b"zb-invalid-login-dummy-password", &salt)
            .map(|hash| hash.to_string())
            .unwrap_or_default()
    })
}

fn insert_session(conn: &Connection, account_id: i64) -> AuthResult<String> {
    let token = b64url_encode(&random_bytes(32).map_err(internal)?);
    let now = now_secs();
    conn.execute(
        "INSERT INTO account_sessions (token_hash, account_id, expires_at, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![session_token_hash(&token), account_id, now + SESSION_TTL_SECS, now],
    )
    .map_err(|e| internal(e.to_string()))?;
    Ok(token)
}

fn parse_account(
    id: i64,
    name: String,
    role: String,
    disabled: bool,
    created_at: i64,
) -> AuthResult<Account> {
    let role =
        Role::parse(&role).ok_or_else(|| internal(format!("invalid account role: {role}")))?;
    Ok(Account {
        id,
        name,
        role,
        disabled,
        created_at,
    })
}

/// The web login database: accounts, hashed session tokens and the legacy
/// token-reset audit, in <web data dir>/auth.db (default <root>/auth.db),
/// separate from the store database. Only the serve process and the local
/// `zb account` command open it.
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
        let mut conn = self.conn()?;
        conn.busy_timeout(Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS credential (                 id INTEGER PRIMARY KEY CHECK (id = 1),                  salt TEXT NOT NULL,                  password_hash TEXT NOT NULL,                  created_at INTEGER NOT NULL);             CREATE TABLE IF NOT EXISTS sessions (                 token_hash TEXT PRIMARY KEY,                  expires_at INTEGER NOT NULL,                  created_at INTEGER NOT NULL);             CREATE TABLE IF NOT EXISTS token_resets (                 id INTEGER PRIMARY KEY AUTOINCREMENT,                  created_at INTEGER NOT NULL);             CREATE TABLE IF NOT EXISTS accounts (                 id INTEGER PRIMARY KEY AUTOINCREMENT,                  name TEXT NOT NULL UNIQUE,                  role TEXT NOT NULL CHECK (role IN ('admin', 'reviewer')),                  password_hash TEXT NOT NULL,                  disabled INTEGER NOT NULL DEFAULT 0 CHECK (disabled IN (0, 1)),                  created_at INTEGER NOT NULL);             CREATE TABLE IF NOT EXISTS account_sessions (                 token_hash TEXT PRIMARY KEY,                  account_id INTEGER NOT NULL REFERENCES accounts(id),                  expires_at INTEGER NOT NULL,                  created_at INTEGER NOT NULL);             CREATE TABLE IF NOT EXISTS assignments (                 id INTEGER PRIMARY KEY AUTOINCREMENT,                  finding TEXT NOT NULL,                  account_id INTEGER NOT NULL REFERENCES accounts(id),                  assigned_by TEXT NOT NULL,                  assigned_at INTEGER NOT NULL,                  removed_by TEXT,                  removed_at INTEGER);             CREATE UNIQUE INDEX IF NOT EXISTS assignments_active ON assignments(finding, account_id) WHERE removed_at IS NULL;",
        )
        .map_err(|e| e.to_string())?;
        // Sessions minted before accounts existed are never valid now.
        tx.execute("DELETE FROM sessions", [])
            .map_err(|e| e.to_string())?;
        let credential: Option<(String, String, i64)> = tx
            .query_row(
                "SELECT salt, password_hash, created_at FROM credential WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let admin: Option<(String, i64)> = tx
            .query_row(
                "SELECT password_hash, created_at FROM accounts WHERE name = 'admin'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        match (admin, credential) {
            (None, Some((_, hash, created_at))) => {
                tx.execute(
                    "INSERT OR IGNORE INTO accounts (name, role, password_hash, disabled, created_at) VALUES ('admin', 'admin', ?1, 0, ?2)",
                    params![hash, created_at],
                )
                .map_err(|e| e.to_string())?;
            }
            (Some((hash, created_at)), None) => {
                // Keep the rollback copy of the admin password.
                tx.execute(
                    "INSERT INTO credential (id, salt, password_hash, created_at) VALUES (1, '', ?1, ?2)",
                    params![hash, created_at],
                )
                .map_err(|e| e.to_string())?;
            }
            _ => {}
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    fn conn(&self) -> Result<Connection, String> {
        // auth.db holds the password hashes and session hashes: create/touch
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
        let found: i64 = conn
            .query_row(
                "SELECT (SELECT EXISTS(SELECT 1 FROM accounts WHERE name = 'admin' AND role = 'admin')) OR (SELECT EXISTS(SELECT 1 FROM credential WHERE id = 1))",
                [],
                |r| r.get(0),
            )
            .map_err(|e| internal(e.to_string()))?;
        Ok(found != 0)
    }

    /// First-run setup: create the `admin` account and its credential copy,
    /// then mint an admin session. Fails with AlreadyExists once setup ran.
    pub fn setup_admin(&self, password: &str) -> AuthResult<String> {
        if password.chars().count() < MIN_PASSWORD_LEN {
            return Err(AuthErr::TooShort);
        }
        let (salt, hash) = make_hash(password)?;
        let mut conn = self.conn().map_err(internal)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| internal(e.to_string()))?;
        let exists: i64 = tx
            .query_row(
                "SELECT (SELECT EXISTS(SELECT 1 FROM accounts WHERE name = 'admin')) OR (SELECT EXISTS(SELECT 1 FROM credential WHERE id = 1))",
                [],
                |r| r.get(0),
            )
            .map_err(|e| internal(e.to_string()))?;
        if exists != 0 {
            return Err(AuthErr::AlreadyExists);
        }
        let now = now_secs();
        tx.execute(
            "INSERT INTO accounts (name, role, password_hash, disabled, created_at) VALUES ('admin', 'admin', ?1, 0, ?2)",
            params![hash, now],
        )
        .map_err(|e| internal(e.to_string()))?;
        let account_id = tx.last_insert_rowid();
        // Rollback compatibility: an older server reads this row.
        tx.execute(
            "INSERT INTO credential (id, salt, password_hash, created_at) VALUES (1, ?1, ?2, ?3)",
            params![salt, hash, now],
        )
        .map_err(|e| internal(e.to_string()))?;
        let token = insert_session(&tx, account_id)?;
        tx.commit().map_err(|e| internal(e.to_string()))?;
        Ok(token)
    }

    pub fn account_by_name(&self, name: &str) -> AuthResult<Option<Account>> {
        let conn = self.conn().map_err(internal)?;
        self.account_on(&conn, name)
    }

    fn account_on(&self, conn: &Connection, name: &str) -> AuthResult<Option<Account>> {
        let row: Option<(i64, String, String, i64, i64)> = conn
            .query_row(
                "SELECT id, name, role, disabled, created_at FROM accounts WHERE name = ?1",
                params![name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(|e| internal(e.to_string()))?;
        match row {
            None => Ok(None),
            Some((id, name, role, disabled, created_at)) => Ok(Some(parse_account(
                id,
                name,
                role,
                disabled != 0,
                created_at,
            )?)),
        }
    }

    /// Create a reviewer account with its first password.
    pub fn create_reviewer(&self, name: &str, password: &str) -> AuthResult<Account> {
        if !valid_account_name(name) {
            return Err(AuthErr::InvalidName);
        }
        if password.chars().count() < MIN_PASSWORD_LEN {
            return Err(AuthErr::TooShort);
        }
        let (_, hash) = make_hash(password)?;
        let mut conn = self.conn().map_err(internal)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| internal(e.to_string()))?;
        let exists: i64 = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM accounts WHERE name = ?1)",
                params![name],
                |r| r.get(0),
            )
            .map_err(|e| internal(e.to_string()))?;
        if exists != 0 {
            return Err(AuthErr::AlreadyExists);
        }
        let now = now_secs();
        tx.execute(
            "INSERT INTO accounts (name, role, password_hash, disabled, created_at) VALUES (?1, 'reviewer', ?2, 0, ?3)",
            params![name, hash, now],
        )
        .map_err(|e| internal(e.to_string()))?;
        let id = tx.last_insert_rowid();
        tx.commit().map_err(|e| internal(e.to_string()))?;
        Ok(Account {
            id,
            name: name.to_string(),
            role: Role::Reviewer,
            disabled: false,
            created_at: now,
        })
    }

    /// Disable or re-enable an account. Disabling ends its sessions at once;
    /// `admin` is never changed here. The returned account is the state this
    /// call wrote, read inside the same transaction.
    pub fn set_disabled(&self, name: &str, disabled: bool) -> AuthResult<Account> {
        let mut conn = self.conn().map_err(internal)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| internal(e.to_string()))?;
        let row: Option<(i64, String, String, i64)> = tx
            .query_row(
                "SELECT id, name, role, created_at FROM accounts WHERE name = ?1",
                params![name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| internal(e.to_string()))?;
        let Some((id, name, role, created_at)) = row else {
            return Err(AuthErr::NotFound);
        };
        if role == "admin" {
            return Err(AuthErr::NotAllowed);
        }
        tx.execute(
            "UPDATE accounts SET disabled = ?1 WHERE id = ?2",
            params![if disabled { 1 } else { 0 }, id],
        )
        .map_err(|e| internal(e.to_string()))?;
        if disabled {
            tx.execute(
                "DELETE FROM account_sessions WHERE account_id = ?1",
                params![id],
            )
            .map_err(|e| internal(e.to_string()))?;
        }
        let account = parse_account(id, name, role, disabled, created_at)?;
        tx.commit().map_err(|e| internal(e.to_string()))?;
        Ok(account)
    }

    /// Every account, oldest first.
    pub fn list_accounts(&self) -> AuthResult<Vec<Account>> {
        let conn = self.conn().map_err(internal)?;
        let mut stmt = conn
            .prepare("SELECT id, name, role, disabled, created_at FROM accounts ORDER BY id")
            .map_err(|e| internal(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .map_err(|e| internal(e.to_string()))?;
        let mut accounts = Vec::new();
        for row in rows {
            let (id, name, role, disabled, created_at) =
                row.map_err(|e| internal(e.to_string()))?;
            accounts.push(parse_account(id, name, role, disabled != 0, created_at)?);
        }
        Ok(accounts)
    }

    /// The side effects after an account password row changes: end every
    /// session of the account and keep the admin rollback copy in step.
    fn finish_password_update(
        tx: &Connection,
        id: i64,
        role: &str,
        salt: &str,
        hash: &str,
    ) -> AuthResult<()> {
        tx.execute(
            "DELETE FROM account_sessions WHERE account_id = ?1",
            params![id],
        )
        .map_err(|e| internal(e.to_string()))?;
        if role == "admin" {
            let updated = tx
                .execute(
                    "UPDATE credential SET salt = ?1, password_hash = ?2 WHERE id = 1",
                    params![salt, hash],
                )
                .map_err(|e| internal(e.to_string()))?;
            if updated == 0 {
                tx.execute(
                    "INSERT INTO credential (id, salt, password_hash, created_at) VALUES (1, ?1, ?2, ?3)",
                    params![salt, hash, now_secs()],
                )
                .map_err(|e| internal(e.to_string()))?;
            }
        }
        Ok(())
    }

    /// Set a new password for an account and end all of its sessions. For
    /// `admin` the legacy credential row is updated to the same hash, so an
    /// old server still accepts the current password after a rollback.
    pub fn reset_password(&self, name: &str, password: &str) -> AuthResult<()> {
        if password.chars().count() < MIN_PASSWORD_LEN {
            return Err(AuthErr::TooShort);
        }
        let (salt, hash) = make_hash(password)?;
        let mut conn = self.conn().map_err(internal)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| internal(e.to_string()))?;
        let row: Option<(i64, String)> = tx
            .query_row(
                "SELECT id, role FROM accounts WHERE name = ?1",
                params![name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| internal(e.to_string()))?;
        let Some((id, role)) = row else {
            return Err(AuthErr::NotFound);
        };
        tx.execute(
            "UPDATE accounts SET password_hash = ?1 WHERE id = ?2",
            params![hash, id],
        )
        .map_err(|e| internal(e.to_string()))?;
        Self::finish_password_update(&tx, id, &role, &salt, &hash)?;
        tx.commit().map_err(|e| internal(e.to_string()))?;
        Ok(())
    }

    /// Change an account's own password after checking the current one.
    /// The update applies only while the verified hash is still stored and
    /// the account is enabled, so a concurrent admin reset or disable is never
    /// overwritten. Every session of the account ends; the caller gets a fresh
    /// session token. For `admin` the credential rollback copy moves too.
    pub fn change_own_password(
        &self,
        account: &Account,
        current_password: &str,
        new_password: &str,
    ) -> AuthResult<String> {
        if account.disabled {
            return Err(AuthErr::NotAllowed);
        }
        let mut conn = self.conn().map_err(internal)?;
        let expected_hash: Option<String> = conn
            .query_row(
                "SELECT password_hash FROM accounts WHERE id = ?1",
                params![account.id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| internal(e.to_string()))?;
        let Some(expected_hash) = expected_hash else {
            return Err(AuthErr::NotFound);
        };
        if !verify_hash(current_password, &expected_hash) {
            return Err(AuthErr::InvalidCredentials);
        }
        if new_password.chars().count() < MIN_PASSWORD_LEN {
            return Err(AuthErr::TooShort);
        }
        let (salt, hash) = make_hash(new_password)?;
        #[cfg(test)]
        test_hooks::pause_own_password(&self.path);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| internal(e.to_string()))?;
        let updated = tx
            .execute(
                "UPDATE accounts SET password_hash = ?1 WHERE id = ?2 AND password_hash = ?3 AND disabled = 0",
                params![hash, account.id, expected_hash],
            )
            .map_err(|e| internal(e.to_string()))?;
        if updated == 0 {
            let row: Option<(String, i64)> = tx
                .query_row(
                    "SELECT role, disabled FROM accounts WHERE id = ?1",
                    params![account.id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| internal(e.to_string()))?;
            return match row {
                None => Err(AuthErr::NotFound),
                Some((_, disabled)) if disabled != 0 => Err(AuthErr::NotAllowed),
                Some(_) => Err(AuthErr::InvalidCredentials),
            };
        }
        let role: String = tx
            .query_row(
                "SELECT role FROM accounts WHERE id = ?1",
                params![account.id],
                |r| r.get(0),
            )
            .map_err(|e| internal(e.to_string()))?;
        Self::finish_password_update(&tx, account.id, &role, &salt, &hash)?;
        let token = insert_session(&tx, account.id)?;
        tx.commit().map_err(|e| internal(e.to_string()))?;
        Ok(token)
    }

    /// Log in with an optional name (no or empty name means `admin`). An
    /// unknown name, a wrong password and a disabled account all give the
    /// same InvalidCredentials after similar argon2 work. The session is
    /// minted in the same Immediate transaction that re-checks the password
    /// hash and disabled flag, so a racing reset or disable cannot leave a
    /// stale-password session behind.
    pub fn login(&self, name: Option<&str>, password: &str) -> AuthResult<(String, Account)> {
        let name = name
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or("admin");
        let mut conn = self.conn().map_err(internal)?;
        let row: Option<(i64, String, String, String, i64, i64)> = conn
            .query_row(
                "SELECT id, name, role, password_hash, disabled, created_at FROM accounts WHERE name = ?1",
                params![name],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| internal(e.to_string()))?;
        let Some((id, name, role, password_hash, disabled, created_at)) = row else {
            let _ = verify_hash(password, dummy_hash());
            return Err(AuthErr::InvalidCredentials);
        };
        let verified = verify_hash(password, &password_hash);
        if disabled != 0 || !verified {
            return Err(AuthErr::InvalidCredentials);
        }
        #[cfg(test)]
        test_hooks::pause_login(&self.path);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| internal(e.to_string()))?;
        let current: Option<(String, i64)> = tx
            .query_row(
                "SELECT password_hash, disabled FROM accounts WHERE id = ?1 AND name = ?2",
                params![id, &name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| internal(e.to_string()))?;
        let Some((current_hash, current_disabled)) = current else {
            return Err(AuthErr::InvalidCredentials);
        };
        if current_hash != password_hash || current_disabled != 0 {
            return Err(AuthErr::InvalidCredentials);
        }
        let account = parse_account(id, name, role, false, created_at)?;
        let token = insert_session(&tx, id)?;
        tx.commit().map_err(|e| internal(e.to_string()))?;
        Ok((token, account))
    }

    fn exact_finding_ref(reference: &str) -> bool {
        let parts: Vec<&str> = reference.split('/').collect();
        parts.len() == 3
            && parts
                .iter()
                .all(|part| !part.is_empty() && *part != "." && *part != "..")
    }

    /// The active finding refs of one account, loaded once for a request that
    /// checks many findings.
    pub fn active_assignments(&self, account_id: i64) -> AuthResult<BTreeSet<String>> {
        let conn = self.conn().map_err(internal)?;
        let mut stmt = conn
            .prepare(
                "SELECT finding FROM assignments WHERE account_id = ?1 AND removed_at IS NULL",
            )
            .map_err(|e| internal(e.to_string()))?;
        let rows = stmt
            .query_map(params![account_id], |r| r.get::<_, String>(0))
            .map_err(|e| internal(e.to_string()))?;
        let mut active = BTreeSet::new();
        for row in rows {
            active.insert(row.map_err(|e| internal(e.to_string()))?);
        }
        Ok(active)
    }

    /// The one per-finding visibility rule: admins see every finding; an
    /// enabled reviewer needs the exact three-part ref to be in the account's
    /// active assignments.
    pub fn may_see_among(account: &Account, reference: &str, active: &BTreeSet<String>) -> bool {
        if account.disabled {
            return false;
        }
        match account.role {
            Role::Admin => true,
            Role::Reviewer => Self::exact_finding_ref(reference) && active.contains(reference),
        }
    }

    /// Whether this account may see this finding. Admins see every finding;
    /// a reviewer needs an enabled account, the exact three-part
    /// `platform/handle/slug` reference and an active assignment row.
    pub fn may_see(&self, account: &Account, reference: &str) -> bool {
        if account.disabled {
            return false;
        }
        let active = if account.role == Role::Reviewer {
            match self.active_assignments(account.id) {
                Ok(active) => active,
                Err(e) => {
                    eprintln!("zb serve: assignments lookup: {e:?}");
                    return false;
                }
            }
        } else {
            BTreeSet::new()
        };
        Self::may_see_among(account, reference, &active)
    }

    fn assignments_on(&self, conn: &Connection, reference: &str) -> AuthResult<Vec<Assignment>> {
        let mut stmt = conn
            .prepare(
                "SELECT a.name, s.assigned_by, s.assigned_at, s.removed_by, s.removed_at FROM assignments s JOIN accounts a ON a.id = s.account_id WHERE s.finding = ?1 ORDER BY s.id",
            )
            .map_err(|e| internal(e.to_string()))?;
        let rows = stmt
            .query_map(params![reference], |r| {
                Ok(Assignment {
                    name: r.get(0)?,
                    assigned_by: r.get(1)?,
                    assigned_at: r.get(2)?,
                    removed_by: r.get(3)?,
                    removed_at: r.get(4)?,
                })
            })
            .map_err(|e| internal(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| internal(e.to_string()))?);
        }
        Ok(out)
    }

    /// The assignment history of one finding, active rows and removed ones.
    pub fn assignments(&self, reference: &str) -> AuthResult<Vec<Assignment>> {
        let conn = self.conn().map_err(internal)?;
        self.assignments_on(&conn, reference)
    }

    /// Assign a reviewer to a finding. Assigning the same active reviewer
    /// again keeps the existing row. A disabled account or `admin` is refused.
    pub fn assign(
        &self,
        reference: &str,
        name: &str,
        assigned_by: &str,
    ) -> AuthResult<Vec<Assignment>> {
        let mut conn = self.conn().map_err(internal)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| internal(e.to_string()))?;
        let row: Option<(i64, String, i64)> = tx
            .query_row(
                "SELECT id, role, disabled FROM accounts WHERE name = ?1",
                params![name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| internal(e.to_string()))?;
        let Some((account_id, role, disabled)) = row else {
            return Err(AuthErr::NotFound);
        };
        if role == "admin" {
            return Err(AuthErr::NotAllowed);
        }
        if disabled != 0 {
            return Err(AuthErr::Disabled);
        }
        let active: i64 = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM assignments WHERE finding = ?1 AND account_id = ?2 AND removed_at IS NULL)",
                params![reference, account_id],
                |r| r.get(0),
            )
            .map_err(|e| internal(e.to_string()))?;
        if active == 0 {
            tx.execute(
                "INSERT INTO assignments (finding, account_id, assigned_by, assigned_at) VALUES (?1, ?2, ?3, ?4)",
                params![reference, account_id, assigned_by, now_secs()],
            )
            .map_err(|e| internal(e.to_string()))?;
        }
        let list = self.assignments_on(&tx, reference)?;
        tx.commit().map_err(|e| internal(e.to_string()))?;
        Ok(list)
    }

    /// Take an assignment back: mark the row, never delete it. Not assigned
    /// (never assigned, already taken back, or unknown account) is NotFound.
    pub fn remove_assignment(
        &self,
        reference: &str,
        name: &str,
        removed_by: &str,
    ) -> AuthResult<Vec<Assignment>> {
        let mut conn = self.conn().map_err(internal)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| internal(e.to_string()))?;
        let account_id: Option<i64> = tx
            .query_row(
                "SELECT id FROM accounts WHERE name = ?1",
                params![name],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| internal(e.to_string()))?;
        let Some(account_id) = account_id else {
            return Err(AuthErr::NotFound);
        };
        let row_id: Option<i64> = tx
            .query_row(
                "SELECT id FROM assignments WHERE finding = ?1 AND account_id = ?2 AND removed_at IS NULL",
                params![reference, account_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| internal(e.to_string()))?;
        let Some(row_id) = row_id else {
            return Err(AuthErr::NotFound);
        };
        tx.execute(
            "UPDATE assignments SET removed_by = ?1, removed_at = ?2 WHERE id = ?3 AND removed_at IS NULL",
            params![removed_by, now_secs(), row_id],
        )
        .map_err(|e| internal(e.to_string()))?;
        let list = self.assignments_on(&tx, reference)?;
        tx.commit().map_err(|e| internal(e.to_string()))?;
        Ok(list)
    }

    /// The account of a live session, if the cookie token still names one.
    /// Expired sessions and sessions of a disabled account are deleted.
    pub fn validate_session(&self, token: Option<&str>) -> AuthResult<Option<Account>> {
        let Some(token) = token else {
            return Ok(None);
        };
        if token.is_empty() {
            return Ok(None);
        }
        let hash = session_token_hash(token);
        let conn = self.conn().map_err(internal)?;
        let row: Option<(i64, String, String, i64, i64, i64)> = conn
            .query_row(
                "SELECT a.id, a.name, a.role, a.disabled, a.created_at, s.expires_at FROM account_sessions s JOIN accounts a ON a.id = s.account_id WHERE s.token_hash = ?1",
                params![hash],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| internal(e.to_string()))?;
        let Some((id, name, role, disabled, created_at, expires_at)) = row else {
            return Ok(None);
        };
        if expires_at <= now_secs() || disabled != 0 {
            let _ = conn.execute(
                "DELETE FROM account_sessions WHERE token_hash = ?1",
                params![hash],
            );
            return Ok(None);
        }
        Ok(Some(parse_account(
            id,
            name,
            role,
            disabled != 0,
            created_at,
        )?))
    }

    /// End one session (logout).
    pub fn delete_session(&self, token: Option<&str>) -> AuthResult<()> {
        let Some(token) = token.filter(|t| !t.is_empty()) else {
            return Ok(());
        };
        let conn = self.conn().map_err(internal)?;
        conn.execute(
            "DELETE FROM account_sessions WHERE token_hash = ?1",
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
            db.login(None, "correct horse battery"),
            Err(AuthErr::InvalidCredentials)
        );

        assert_eq!(db.setup_admin("short"), Err(AuthErr::TooShort));
        assert!(!db.has_credential().unwrap());

        let session = db.setup_admin("correct horse battery").unwrap();
        assert!(db.has_credential().unwrap());
        assert!(db.validate_session(Some(&session)).unwrap().is_some());
        assert_eq!(
            db.setup_admin("another password"),
            Err(AuthErr::AlreadyExists)
        );

        assert_eq!(
            db.login(None, "wrong password"),
            Err(AuthErr::InvalidCredentials)
        );
        let (session2, admin) = db.login(None, "correct horse battery").unwrap();
        assert_eq!(admin.name, "admin");
        assert_eq!(admin.role, Role::Admin);
        assert!(db.validate_session(Some(&session2)).unwrap().is_some());

        db.delete_session(Some(&session2)).unwrap();
        assert!(!db.validate_session(Some(&session2)).unwrap().is_some());
        assert!(!db.validate_session(None).unwrap().is_some());
        assert!(!db.validate_session(Some("bogus")).unwrap().is_some());
    }

    #[test]
    fn expired_sessions_are_rejected_and_pruned() {
        let dir = TempDir::new("expiry");
        let db = AuthDb::open(&dir.path).unwrap();
        let session = db.setup_admin("correct horse battery").unwrap();
        let conn = db.conn().unwrap();
        conn.execute(
            "UPDATE account_sessions SET expires_at = ?1",
            params![now_secs() - 1],
        )
        .unwrap();
        drop(conn);
        assert!(!db.validate_session(Some(&session)).unwrap().is_some());
        let conn = db.conn().unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM account_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "expired row pruned on validate");
    }

    #[test]
    fn stored_session_is_hashed_not_plaintext_and_file_is_private() {
        let dir = TempDir::new("hashing");
        let db = AuthDb::open(&dir.path).unwrap();
        let session = db.setup_admin("correct horse battery").unwrap();
        assert_eq!(session.len(), 43, "32 bytes base64url without padding");
        let conn = db.conn().unwrap();
        let stored: String = conn
            .query_row("SELECT token_hash FROM account_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, session_token_hash(&session));
        assert_ne!(stored, session);
        let phc: String = conn
            .query_row(
                "SELECT password_hash FROM accounts WHERE name = 'admin'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(phc.starts_with("$argon2id$"), "{}", phc);
        assert!(!phc.contains("correct horse"));
        let rollback: String = conn
            .query_row(
                "SELECT password_hash FROM credential WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rollback, phc, "credential keeps the admin password copy");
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
                    db.setup_admin(&password),
                    Err(AuthErr::TooShort),
                    "short-password-rejected"
                );
                prop_assert!(
                    !db.has_credential().unwrap(),
                    "short-password-stores-nothing"
                );
                return;
            }
            let session = db.setup_admin(&password).expect("setup succeeds");
            prop_assert!(
                db.validate_session(Some(&session)).unwrap().is_some(),
                "setup-session-validates"
            );
            prop_assert_eq!(
                db.setup_admin(&password),
                Err(AuthErr::AlreadyExists),
                "second-setup-rejected"
            );
            let mut mutated = password.clone();
            let last = mutated.chars().last().unwrap();
            let repl = if last == 'x' { "y" } else { "x" };
            mutated.replace_range(mutated.len() - last.len_utf8().., repl);
            prop_assert_eq!(
                db.login(None, &mutated),
                Err(AuthErr::InvalidCredentials),
                "mutated-password-never-logs-in"
            );
            let (login_session, login_account) =
                db.login(None, &password).expect("exact password logs in");
            prop_assert_eq!(login_account.role, Role::Admin, "login-defaults-to-admin");
            prop_assert!(
                db.validate_session(Some(&login_session)).unwrap().is_some(),
                "login-session-validates"
            );
            db.delete_session(Some(&login_session)).unwrap();
            prop_assert!(
                !db.validate_session(Some(&login_session)).unwrap().is_some(),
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
                    .setup_admin("correct horse battery")
                    .expect("setup succeeds");
                {
                    let conn = db.conn().unwrap();
                    conn.execute(
                        "UPDATE account_sessions SET expires_at = ?1",
                        params![now_secs() + offset],
                    )
                    .unwrap();
                }
                let valid = db.validate_session(Some(&session)).unwrap().is_some();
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
                    db.setup_admin(&password),
                    Err(AuthErr::TooShort),
                    "password-under-8-chars-rejected"
                );
                prop_assert!(
                    !db.has_credential().unwrap(),
                    "under-minimum-stores-nothing"
                );
                return;
            }
            let session = db.setup_admin(&password).expect("setup succeeds");
            prop_assert!(
                db.validate_session(Some(&session)).unwrap().is_some(),
                "edge-password-session-validates"
            );
            let (login, login_account) = db.login(None, &password).expect("exact password logs in");
            prop_assert_eq!(login_account.role, Role::Admin, "login-defaults-to-admin");
            prop_assert!(
                db.validate_session(Some(&login)).unwrap().is_some(),
                "exact-password-roundtrips"
            );
            let mut mutated = password.clone();
            let last = mutated.chars().last().unwrap();
            let repl = if last == 'x' { "y" } else { "x" };
            mutated.replace_range(mutated.len() - last.len_utf8().., repl);
            prop_assert_eq!(
                db.login(None, &mutated),
                Err(AuthErr::InvalidCredentials),
                "mutated-password-never-logs-in-any-charset"
            );
            prop_assert_eq!(
                db.login(None, "x"),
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

    #[test]
    fn old_password_and_old_sessions_move_to_the_admin_account() {
        let dir = TempDir::new("migration");
        let db = AuthDb::open(&dir.path).unwrap();
        let old_session = db.setup_admin("correct horse battery").unwrap();
        let stored_hash: String = {
            let conn = db.conn().unwrap();
            conn.query_row(
                "SELECT password_hash FROM accounts WHERE name = 'admin'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        // Rewind auth.db to the pre-accounts schema's data: only the
        // credential row and a legacy session.
        {
            let conn = db.conn().unwrap();
            conn.execute("DELETE FROM account_sessions", []).unwrap();
            conn.execute("DELETE FROM accounts", []).unwrap();
            conn.execute(
                "INSERT INTO sessions (token_hash, expires_at, created_at) VALUES ('legacy', ?1, ?2)",
                params![now_secs() + 3600, now_secs()],
            )
            .unwrap();
        }
        let db = AuthDb::open(&dir.path).unwrap();
        assert!(db.has_credential().unwrap());
        let conn = db.conn().unwrap();
        let legacy_sessions: i64 = conn
            .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(legacy_sessions, 0, "old sessions are deleted");
        let (hash, rollback): (String, String) = conn
            .query_row(
                "SELECT a.password_hash, c.password_hash FROM accounts a JOIN credential c ON c.id = 1 WHERE a.name = 'admin'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        drop(conn);
        assert_eq!(hash, stored_hash, "same hash moved, not rehashed");
        assert_eq!(rollback, stored_hash, "credential keeps the admin copy");
        assert!(!db.validate_session(Some(&old_session)).unwrap().is_some());
        let (token, account) = db.login(None, "correct horse battery").unwrap();
        assert_eq!(account.name, "admin");
        assert_eq!(account.role, Role::Admin);
        assert!(db.validate_session(Some(&token)).unwrap().is_some());
    }

    #[test]
    fn migration_restores_a_missing_credential_copy() {
        let dir = TempDir::new("credential-copy");
        let db = AuthDb::open(&dir.path).unwrap();
        db.setup_admin("correct horse battery").unwrap();
        {
            let conn = db.conn().unwrap();
            conn.execute("DELETE FROM credential", []).unwrap();
        }
        let db = AuthDb::open(&dir.path).unwrap();
        let account_hash: String = {
            let conn = db.conn().unwrap();
            conn.query_row(
                "SELECT password_hash FROM accounts WHERE name = 'admin'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        let conn = db.conn().unwrap();
        let credential_hash: String = conn
            .query_row(
                "SELECT password_hash FROM credential WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(credential_hash, account_hash);
    }

    #[test]
    fn concurrent_opens_migrate_once_and_never_look_unset_up() {
        use std::sync::Arc;
        let dir = TempDir::new("concurrent-open");
        let db = AuthDb::open(&dir.path).unwrap();
        db.setup_admin("correct horse battery").unwrap();
        {
            let conn = db.conn().unwrap();
            conn.execute("DELETE FROM account_sessions", []).unwrap();
            conn.execute("DELETE FROM accounts", []).unwrap();
        }
        let root = Arc::new(dir.path.clone());
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let root = Arc::clone(&root);
                std::thread::spawn(move || {
                    let db = AuthDb::open(&root).unwrap();
                    assert!(db.has_credential().unwrap());
                    let (token, account) = db.login(None, "correct horse battery").unwrap();
                    assert_eq!(account.name, "admin");
                    assert!(db.validate_session(Some(&token)).unwrap().is_some());
                })
            })
            .collect();
        for handle in handles {
            handle.join().expect("open thread");
        }
        let conn = rusqlite::Connection::open(dir.path.join("auth.db")).unwrap();
        let admins: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM accounts WHERE name = 'admin' AND role = 'admin'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let credentials: i64 = conn
            .query_row("SELECT COUNT(*) FROM credential", [], |r| r.get(0))
            .unwrap();
        assert_eq!(admins, 1);
        assert_eq!(credentials, 1);
    }

    #[test]
    fn unknown_wrong_and_disabled_logins_are_the_same_refusal() {
        let dir = TempDir::new("login-refusals");
        let db = AuthDb::open(&dir.path).unwrap();
        db.setup_admin("correct horse battery").unwrap();
        let dana = db.create_reviewer("dana", "reviewer password").unwrap();
        assert_eq!(dana.role, Role::Reviewer);
        assert_eq!(
            db.login(Some("nobody"), "correct horse battery"),
            Err(AuthErr::InvalidCredentials)
        );
        assert_eq!(
            db.login(Some("dana"), "wrong password"),
            Err(AuthErr::InvalidCredentials)
        );
        assert_eq!(
            db.login(None, "wrong password"),
            Err(AuthErr::InvalidCredentials)
        );
        db.set_disabled("dana", true).unwrap();
        assert_eq!(
            db.login(Some("dana"), "reviewer password"),
            Err(AuthErr::InvalidCredentials)
        );
    }

    #[test]
    fn disabling_or_resetting_an_account_ends_its_sessions() {
        let dir = TempDir::new("sessions-die");
        let db = AuthDb::open(&dir.path).unwrap();
        db.setup_admin("correct horse battery").unwrap();
        db.create_reviewer("dana", "reviewer password").unwrap();
        let (session, account) = db.login(Some("dana"), "reviewer password").unwrap();
        assert!(db.validate_session(Some(&session)).unwrap().is_some());

        db.set_disabled("dana", true).unwrap();
        assert!(db.validate_session(Some(&session)).unwrap().is_none());
        assert_eq!(
            db.login(Some("dana"), "reviewer password"),
            Err(AuthErr::InvalidCredentials)
        );
        db.set_disabled("dana", false).unwrap();
        let (session2, _) = db.login(Some("dana"), "reviewer password").unwrap();
        assert_eq!(account.role, Role::Reviewer);
        assert!(db.validate_session(Some(&session2)).unwrap().is_some());

        db.reset_password("dana", "new reviewer password").unwrap();
        assert!(db.validate_session(Some(&session2)).unwrap().is_none());
        assert_eq!(
            db.login(Some("dana"), "reviewer password"),
            Err(AuthErr::InvalidCredentials)
        );
        let (session3, _) = db.login(Some("dana"), "new reviewer password").unwrap();
        assert!(db.validate_session(Some(&session3)).unwrap().is_some());

        let (admin_session, _) = db.login(None, "correct horse battery").unwrap();
        db.reset_password("admin", "new admin password").unwrap();
        assert!(db.validate_session(Some(&admin_session)).unwrap().is_none());
        assert_eq!(
            db.login(None, "correct horse battery"),
            Err(AuthErr::InvalidCredentials)
        );
        let (admin_session2, admin) = db.login(None, "new admin password").unwrap();
        assert_eq!(admin.role, Role::Admin);
        assert!(db
            .validate_session(Some(&admin_session2))
            .unwrap()
            .is_some());
        let (account_hash, credential_hash): (String, String) = {
            let conn = db.conn().unwrap();
            conn.query_row(
                "SELECT a.password_hash, c.password_hash FROM accounts a JOIN credential c ON c.id = 1 WHERE a.name = 'admin'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        assert_eq!(
            credential_hash, account_hash,
            "admin reset updates rollback copy"
        );
        let parsed = PasswordHash::new(&credential_hash).unwrap();
        assert!(Argon2::default()
            .verify_password(b"new admin password", &parsed)
            .is_ok());
    }

    #[test]
    fn assignments_control_may_see_until_taken_back_and_keep_history() {
        let dir = TempDir::new("assignments");
        let db = AuthDb::open(&dir.path).unwrap();
        db.setup_admin("correct horse battery").unwrap();
        let dana = db.create_reviewer("dana", "reviewer password").unwrap();
        let reference = "hackerone/acme/leak";
        assert!(!db.may_see(&dana, reference));
        assert_eq!(db.assignments(reference).unwrap(), vec![]);

        let list = db.assign(reference, "dana", "admin").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "dana");
        assert_eq!(list[0].assigned_by, "admin");
        assert!(list[0].removed_by.is_none() && list[0].removed_at.is_none());
        assert!(db.may_see(&dana, reference));
        assert!(!db.may_see(&dana, "hackerone/acme/other"));
        let active = db.active_assignments(dana.id).unwrap();
        assert!(active.contains(reference));
        assert!(!active.contains("hackerone/acme/other"));
        for bad in [
            "hackerone/./leak",
            "hackerone/../leak",
            "../acme/leak",
            "hackerone/acme/..",
            "hackerone/acme/leak/extra",
            "hackerone/acme/",
            "./acme/leak",
        ] {
            assert!(!db.may_see(&dana, bad), "ref {bad:?}");
        }

        // Assigning again keeps the one active row.
        assert_eq!(db.assign(reference, "dana", "admin").unwrap().len(), 1);

        let removed = db.remove_assignment(reference, "dana", "admin").unwrap();
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].removed_by.as_deref(), Some("admin"));
        assert!(removed[0].removed_at.is_some());
        assert!(!db.may_see(&dana, reference));
        assert_eq!(
            db.remove_assignment(reference, "dana", "admin"),
            Err(AuthErr::NotFound)
        );

        // A later assignment adds a new active row, keeping the history.
        let list = db.assign(reference, "dana", "admin").unwrap();
        assert_eq!(list.len(), 2);
        assert!(list[0].removed_at.is_some());
        assert!(list[1].removed_at.is_none());
        assert!(db.may_see(&dana, reference));

        // Disabled accounts lose the access even with an active row.
        let disabled = db.set_disabled("dana", true).unwrap();
        assert!(disabled.disabled);
        assert!(!db.may_see(&disabled, reference));
        assert_eq!(
            db.assign(reference, "dana", "admin"),
            Err(AuthErr::Disabled)
        );
        assert_eq!(
            db.assign(reference, "admin", "admin"),
            Err(AuthErr::NotAllowed)
        );
        assert_eq!(
            db.assign(reference, "nobody", "admin"),
            Err(AuthErr::NotFound)
        );
        assert_eq!(db.set_disabled("admin", false), Err(AuthErr::NotAllowed));
    }

    #[test]
    fn own_password_change_rotates_the_session_and_moves_the_admin_copy() {
        let dir = TempDir::new("own-password");
        let db = AuthDb::open(&dir.path).unwrap();
        let admin_session = db.setup_admin("correct horse battery").unwrap();
        let (admin_other, admin) = db.login(None, "correct horse battery").unwrap();
        assert_eq!(
            db.change_own_password(&admin, "wrong password", "new admin password"),
            Err(AuthErr::InvalidCredentials)
        );
        assert_eq!(
            db.change_own_password(&admin, "correct horse battery", "short"),
            Err(AuthErr::TooShort)
        );
        assert!(db
            .validate_session(Some(&admin_session))
            .unwrap()
            .is_some());
        let rotated = db
            .change_own_password(&admin, "correct horse battery", "new admin password")
            .unwrap();
        assert_ne!(rotated, admin_session);
        assert!(db.validate_session(Some(&admin_session)).unwrap().is_none());
        assert!(db.validate_session(Some(&admin_other)).unwrap().is_none());
        assert!(db.validate_session(Some(&rotated)).unwrap().is_some());
        assert_eq!(
            db.login(None, "correct horse battery"),
            Err(AuthErr::InvalidCredentials)
        );
        let (_, relogin) = db.login(None, "new admin password").unwrap();
        assert_eq!(relogin.name, "admin");
        let conn = db.conn().unwrap();
        let (account_hash, credential_hash): (String, String) = conn
            .query_row(
                "SELECT a.password_hash, c.password_hash FROM accounts a JOIN credential c ON c.id = 1 WHERE a.name = 'admin'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(credential_hash, account_hash);
    }

    #[test]
    fn own_password_change_loses_cleanly_to_a_concurrent_admin_reset() {
        use std::sync::atomic::Ordering;
        let dir = TempDir::new("own-password-race");
        let db = AuthDb::open(&dir.path).unwrap();
        db.setup_admin("correct horse battery").unwrap();
        db.create_reviewer("dana", "reviewer password").unwrap();
        let (session, account) = db.login(Some("dana"), "reviewer password").unwrap();
        let (arrivals, released) = super::test_hooks::arm_own_password(&db.path);
        let root = dir.path.clone();
        let caller_account = account.clone();
        let handle = std::thread::spawn(move || {
            let db = AuthDb::open(&root).unwrap();
            db.change_own_password(&caller_account, "reviewer password", "dana chosen password")
        });
        let arrived = (0..5000).any(|_| {
            if arrivals.load(Ordering::SeqCst) == 1 {
                true
            } else {
                std::thread::sleep(std::time::Duration::from_millis(1));
                false
            }
        });
        if !arrived {
            released.store(true, Ordering::SeqCst);
            super::test_hooks::disarm_own_password();
            let _ = handle.join();
            panic!("own password caller never reached the pause");
        }
        db.reset_password("dana", "admin reset password").unwrap();
        released.store(true, Ordering::SeqCst);
        let result = handle.join().unwrap();
        super::test_hooks::disarm_own_password();
        assert_eq!(result, Err(AuthErr::InvalidCredentials));
        assert!(db.validate_session(Some(&session)).unwrap().is_none());
        assert_eq!(
            db.login(Some("dana"), "reviewer password"),
            Err(AuthErr::InvalidCredentials)
        );
        assert_eq!(
            db.login(Some("dana"), "dana chosen password"),
            Err(AuthErr::InvalidCredentials)
        );
        let (fresh, _) = db.login(Some("dana"), "admin reset password").unwrap();
        assert!(db.validate_session(Some(&fresh)).unwrap().is_some());
    }

    #[test]
    fn login_cannot_mint_a_session_after_a_racing_reset_or_disable() {
        use std::sync::atomic::Ordering;
        let dir = TempDir::new("login-race");
        let db = AuthDb::open(&dir.path).unwrap();
        db.setup_admin("correct horse battery").unwrap();
        let dana = db.create_reviewer("dana", "reviewer password").unwrap();
        let session_count = || -> i64 {
            let conn = db.conn().unwrap();
            conn.query_row(
                "SELECT COUNT(*) FROM account_sessions WHERE account_id = ?1",
                params![dana.id],
                |r| r.get(0),
            )
            .unwrap()
        };

        // A reset commits between the password verify and session insert.
        let (arrivals, released) = super::test_hooks::arm_login(&db.path);
        let root = dir.path.clone();
        let handle = std::thread::spawn(move || {
            let db = AuthDb::open(&root).unwrap();
            db.login(Some("dana"), "reviewer password")
        });
        let arrived = (0..5000).any(|_| {
            if arrivals.load(Ordering::SeqCst) == 1 {
                true
            } else {
                std::thread::sleep(std::time::Duration::from_millis(1));
                false
            }
        });
        if !arrived {
            released.store(true, Ordering::SeqCst);
            super::test_hooks::disarm_login();
            let _ = handle.join();
            panic!("login caller never reached the pause");
        }
        db.reset_password("dana", "admin reset password").unwrap();
        released.store(true, Ordering::SeqCst);
        let result = handle.join().unwrap();
        super::test_hooks::disarm_login();
        assert_eq!(result, Err(AuthErr::InvalidCredentials));
        assert_eq!(session_count(), 0, "old-password login leaves no session");
        assert_eq!(
            db.login(Some("dana"), "reviewer password"),
            Err(AuthErr::InvalidCredentials)
        );
        let (new_session, _) = db.login(Some("dana"), "admin reset password").unwrap();
        assert!(db.validate_session(Some(&new_session)).unwrap().is_some());
        assert_eq!(session_count(), 1);

        // A disable commits in the same window.
        db.reset_password("dana", "reviewer password").unwrap();
        let (arrivals, released) = super::test_hooks::arm_login(&db.path);
        let root = dir.path.clone();
        let handle = std::thread::spawn(move || {
            let db = AuthDb::open(&root).unwrap();
            db.login(Some("dana"), "reviewer password")
        });
        let arrived = (0..5000).any(|_| {
            if arrivals.load(Ordering::SeqCst) == 1 {
                true
            } else {
                std::thread::sleep(std::time::Duration::from_millis(1));
                false
            }
        });
        if !arrived {
            released.store(true, Ordering::SeqCst);
            super::test_hooks::disarm_login();
            let _ = handle.join();
            panic!("login caller never reached the pause");
        }
        db.set_disabled("dana", true).unwrap();
        released.store(true, Ordering::SeqCst);
        let result = handle.join().unwrap();
        super::test_hooks::disarm_login();
        assert_eq!(result, Err(AuthErr::InvalidCredentials));
        assert_eq!(session_count(), 0, "disabled login leaves no session");
        db.set_disabled("dana", false).unwrap();
        let (session, _) = db.login(Some("dana"), "reviewer password").unwrap();
        assert!(db.validate_session(Some(&session)).unwrap().is_some());
    }

    #[test]
    fn reviewer_accounts_validate_names_and_see_no_findings_yet() {
        let dir = TempDir::new("reviewer-names");
        let db = AuthDb::open(&dir.path).unwrap();
        let (_, admin) = {
            db.setup_admin("correct horse battery").unwrap();
            db.login(None, "correct horse battery").unwrap()
        };
        for bad in [
            "",
            "Alice",
            "admin",
            "operator",
            "agent",
            "-a",
            &"a".repeat(33),
        ] {
            assert_eq!(
                db.create_reviewer(bad, "reviewer password"),
                Err(AuthErr::InvalidName),
                "name {bad:?}"
            );
        }
        assert_eq!(db.create_reviewer("dana", "short"), Err(AuthErr::TooShort));
        let dana = db.create_reviewer("dana", "reviewer password").unwrap();
        assert_eq!(
            db.create_reviewer("dana", "reviewer password"),
            Err(AuthErr::AlreadyExists)
        );
        assert!(db.may_see(&admin, "hackerone/acme/leak"));
        assert!(!db.may_see(&dana, "hackerone/acme/leak"));
        assert!(!db.may_see(&dana, "leak"));
    }
}

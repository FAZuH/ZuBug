use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use fs2::FileExt;

pub type Res<T> = Result<T, String>;

pub fn zb_err<T>(msg: impl Into<String>) -> Res<T> {
    Err(msg.into())
}

/// Checked mutable-object access for records: a redacted generic error
/// instead of a panic when a store file holds a non-object JSON value.
pub fn obj_mut(v: &mut Value) -> Res<&mut Map<String, Value>> {
    v.as_object_mut()
        .ok_or_else(|| "record must be a JSON object".to_string())
}

pub fn utc_now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn utc_today() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

pub fn parse_ts(value: &str) -> Res<chrono::DateTime<chrono::Utc>> {
    let text = value.trim();
    // date only -> midnight UTC
    if let Ok(d) = chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        return Ok(d.and_hms_opt(0, 0, 0).unwrap().and_utc());
    }
    let normalized = if let Some(stripped) = text.strip_suffix('Z') {
        format!("{}+00:00", stripped)
    } else {
        text.to_string()
    };
    match chrono::DateTime::parse_from_rfc3339(&normalized) {
        Ok(dt) => Ok(dt.with_timezone(&chrono::Utc)),
        Err(e) => zb_err(e.to_string()),
    }
}

pub fn parse_date_strict(value: &str) -> Res<chrono::NaiveDate> {
    if !regex::Regex::new(r"^\d{4}-\d{2}-\d{2}$")
        .unwrap()
        .is_match(value)
    {
        return zb_err(format!("invalid date: {}", value));
    }
    match chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        Ok(d) => Ok(d),
        Err(e) => zb_err(e.to_string()),
    }
}

pub fn is_valid_date(value: &str) -> bool {
    parse_date_strict(value).is_ok()
}

pub fn fmt_ts(dt: &chrono::DateTime<chrono::Utc>) -> String {
    dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex_lower(&h.finalize())
}

/// Hash a file in fixed-size chunks: O(file bytes) time, O(1) memory.
pub fn sha256_file_hex(path: &Path) -> std::io::Result<String> {
    sha256_reader_hex(&mut File::open(path)?).map(|(_, hash)| hash)
}

/// The length and hash of everything left in a reader, in fixed-size chunks.
pub fn sha256_reader_hex(reader: &mut impl Read) -> std::io::Result<(u64, String)> {
    let mut writer = Sha256Writer::new(std::io::sink());
    let len = std::io::copy(reader, &mut writer)?;
    Ok((len, writer.finish().1))
}

/// Hashes what is written through it.
pub struct Sha256Writer<W> {
    inner: W,
    hash: Sha256,
}

impl<W: Write> Sha256Writer<W> {
    pub fn new(inner: W) -> Self {
        Sha256Writer {
            inner,
            hash: Sha256::new(),
        }
    }

    pub fn get_ref(&self) -> &W {
        &self.inner
    }

    pub fn finish(self) -> (W, String) {
        (self.inner, hex_lower(&self.hash.finalize()))
    }
}

impl<W: Write> Write for Sha256Writer<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Percent-decoded bytes, and whether every `%` started a valid escape. An
/// invalid one is kept as it is.
pub fn percent_decode_bytes(input: &str, plus_as_space: bool) -> (Vec<u8>, bool) {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut valid = true;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let digit = |at: usize| bytes.get(at).and_then(|b| (*b as char).to_digit(16));
                match (digit(i + 1), digit(i + 2)) {
                    (Some(high), Some(low)) => {
                        out.push((high * 16 + low) as u8);
                        i += 3;
                    }
                    _ => {
                        valid = false;
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' if plus_as_space => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    (out, valid)
}

/// Percent-encode everything but unreserved characters and `/`.
pub fn percent_encode_path(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub fn policy_text_sha256(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    sha256_hex(normalized.as_bytes())
}

pub fn rand_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    if let Ok(mut f) = File::open("/dev/urandom") {
        let _ = f.read_exact(&mut buf);
    } else {
        static CTR: AtomicU64 = AtomicU64::new(0);
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0)
            ^ (std::process::id() as u64).wrapping_mul(0x9e3779b97f4a7c15)
            ^ CTR.fetch_add(1, Ordering::Relaxed);
        for (i, b) in buf.iter_mut().enumerate() {
            *b = ((n >> ((i % 8) * 8)) ^ (n.wrapping_mul(31 + i as u64) >> 16)) as u8;
        }
    }
    buf.iter().map(|b| format!("{:02x}", b)).collect()
}

pub fn os_error_text(e: &std::io::Error) -> String {
    let s = e.to_string();
    // strip trailing " (os error N)"
    if let Some(idx) = s.rfind(" (os error ") {
        if s.ends_with(')') {
            return s[..idx].to_string();
        }
    }
    s
}

pub fn ensure_parent(path: &Path) -> Res<()> {
    if let Some(p) = path.parent() {
        if !p.as_os_str().is_empty() {
            std::fs::create_dir_all(p).map_err(|e| os_error_text(&e))?;
        }
    }
    Ok(())
}

pub fn atomic_write(path: &Path, text: &str) -> Res<()> {
    atomic_write_bytes(path, text.as_bytes())
}

pub fn c_path(path: &Path) -> std::io::Result<std::ffi::CString> {
    std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "file name contained an unexpected NUL byte",
        )
    })
}

/// A new file under a temporary name, removed on drop unless it was renamed
/// into place. Every atomic write goes through one.
pub struct TempFile {
    /// The folder `name` is relative to; without one it is a plain path.
    dir: Option<File>,
    name: std::ffi::CString,
    pub file: File,
    kept: bool,
}

impl TempFile {
    pub fn create(dir: Option<File>, parent: &Path) -> std::io::Result<TempFile> {
        let name = c_path(&parent.join(format!(".zb-tmp-{}", rand_hex(8))))?;
        let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC;
        // SAFETY: `name` is NUL-terminated and the descriptor is checked
        // before `File` takes ownership of it.
        let fd = unsafe { libc::openat(at(&dir), name.as_ptr(), flags, 0o644 as libc::c_uint) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(TempFile {
            // SAFETY: a new descriptor that nothing else owns.
            file: unsafe { File::from_raw_fd(fd) },
            dir,
            name,
            kept: false,
        })
    }

    /// Flush to disk and rename over `dest`, relative to the same folder.
    pub fn persist(mut self, dest: &Path) -> std::io::Result<()> {
        self.file.sync_all()?;
        let dest = c_path(dest)?;
        let dir = at(&self.dir);
        // SAFETY: both names are NUL-terminated.
        if unsafe { libc::renameat(dir, self.name.as_ptr(), dir, dest.as_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        self.kept = true;
        Ok(())
    }
}

fn at(dir: &Option<File>) -> RawFd {
    dir.as_ref().map_or(libc::AT_FDCWD, |d| d.as_raw_fd())
}

impl Write for TempFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.file.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if !self.kept {
            // SAFETY: `name` is NUL-terminated.
            unsafe { libc::unlinkat(at(&self.dir), self.name.as_ptr(), 0) };
        }
    }
}

fn temp_beside(path: &Path) -> Res<TempFile> {
    ensure_parent(path)?;
    let parent = path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    TempFile::create(None, &parent).map_err(|e| os_error_text(&e))
}

pub fn atomic_write_bytes(path: &Path, data: &[u8]) -> Res<()> {
    let mut temp = temp_beside(path)?;
    temp.file.write_all(data).map_err(|e| os_error_text(&e))?;
    temp.persist(path).map_err(|e| os_error_text(&e))
}

pub fn atomic_copy(dest: &Path, data: &[u8], atime_ns: i64, mtime_ns: i64) -> Res<()> {
    let mut temp = temp_beside(dest)?;
    temp.file.write_all(data).map_err(|e| os_error_text(&e))?;
    let atime = SystemTime::UNIX_EPOCH + std::time::Duration::from_nanos(atime_ns.max(0) as u64);
    let mtime = SystemTime::UNIX_EPOCH + std::time::Duration::from_nanos(mtime_ns.max(0) as u64);
    let times = std::fs::FileTimes::new()
        .set_accessed(atime)
        .set_modified(mtime);
    let _ = temp.file.set_times(times);
    temp.persist(dest).map_err(|e| os_error_text(&e))
}

pub fn append_jsonl(path: &Path, record: &Value) -> Res<()> {
    ensure_parent(path)?;
    let line = format!("{}\n", compact_json(record));
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .append(true)
        .mode(0o644)
        .open(path)
        .map_err(|e| os_error_text(&e))?;
    f.lock_exclusive().map_err(|e| os_error_text(&e))?;
    let r = f.write_all(line.as_bytes()).map_err(|e| os_error_text(&e));
    let _ = f.unlock();
    r
}

/// Host name for claim and event attribution: $HOSTNAME, then
/// /proc/sys/kernel/hostname, then the kernel nodename file, else "unknown".
pub fn hostname() -> String {
    if let Ok(name) = std::env::var("HOSTNAME") {
        let trimmed = name.trim().to_string();
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    if let Ok(name) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
        let trimmed = name.trim().to_string();
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    if let Ok(name) = std::fs::read_to_string("/etc/hostname") {
        let trimmed = name.trim().to_string();
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    "unknown".to_string()
}

pub const FILE_LOCK_RETRIES: u32 = 50;
pub const FILE_LOCK_SLEEP_MS: u64 = 20;
pub const FILE_LOCK_STALE_SECS: u64 = 60;

/// Exclusive lock over a lockfile: O_EXCL create, bounded retry with sleep,
/// and a stale lock (older than stale_secs) broken only under a non-blocking
/// flock. The flock is what makes the break safe: a live holder keeps it, the
/// kernel drops it when its holder dies, and the breaker holds it across the
/// judgement and the remove, so no peer can replace the file in between.
/// Inode-and-mtime-checked release so a lock stolen as stale and replaced by
/// another writer survives our Drop.
pub struct FileLock {
    path: PathBuf,
    ino: u64,
    modified: Option<SystemTime>,
    /// The flocked lock file: dropped last, releasing the flock that marks
    /// this lock live.
    file: File,
}

impl FileLock {
    /// Extend a long-held lock: rewrite the mtime and adopt the new snapshot
    /// so Drop still removes this lock. A live holder keeps its flock, so a
    /// peer never breaks it; the mtime only bounds how soon a dead holder's
    /// lock is reclaimed (and keeps older zb builds, which have no flock,
    /// from judging it stale). Errors when the lock disappeared or was
    /// replaced: the caller must stop writing, it no longer owns the store.
    pub fn refresh(&mut self) -> Res<()> {
        match lock_snapshot(&self.path) {
            Some(snapshot) if snapshot.ino == self.ino => {}
            Some(_) => {
                return zb_err(format!(
                    "lock {} was replaced while it was held",
                    self.path.display()
                ))
            }
            None => {
                return zb_err(format!(
                    "lock {} disappeared while it was held",
                    self.path.display()
                ))
            }
        }
        // Touch the fd we hold, never the path: a replacement can never be
        // given our mtime.
        self.file
            .set_modified(SystemTime::now())
            .map_err(|e| os_error_text(&e))?;
        match lock_snapshot(&self.path) {
            Some(snapshot) if snapshot.ino == self.ino => {
                self.modified = snapshot.modified;
                Ok(())
            }
            _ => zb_err(format!(
                "lock {} was replaced while it was held",
                self.path.display()
            )),
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let own = lock_snapshot(&self.path)
            .map(|current| current.ino == self.ino && current.modified == self.modified)
            .unwrap_or(false);
        if own {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// The identity of one lock file: inode plus mtime. A replacement lock gets
/// a new inode (and almost always a new mtime), so comparing snapshots tells
/// "the same file I judged" from "someone else's fresh lock".
#[derive(Clone, Copy, PartialEq, Eq)]
struct LockSnapshot {
    ino: u64,
    modified: Option<SystemTime>,
}

fn lock_snapshot(path: &Path) -> Option<LockSnapshot> {
    let md = std::fs::metadata(path).ok()?;
    Some(LockSnapshot {
        ino: md.ino(),
        modified: md.modified().ok(),
    })
}

/// Snapshot of the lock when it is older than stale_secs.
fn stale_snapshot(path: &Path, stale_secs: u64) -> Option<LockSnapshot> {
    let snapshot = lock_snapshot(path)?;
    let age = snapshot.modified?.elapsed().ok()?;
    if age.as_secs() > stale_secs {
        Some(snapshot)
    } else {
        None
    }
}

fn fd_snapshot(file: &File) -> Option<LockSnapshot> {
    let md = file.metadata().ok()?;
    Some(LockSnapshot {
        ino: md.ino(),
        modified: md.modified().ok(),
    })
}

/// Whether `path` still names the file `file` has open. A creator stopped
/// (debugger, VM pause, SIGSTOP) between create and flock can have its lock
/// broken as stale and replaced; on resume it must notice that instead of
/// owning an unlinked inode while a peer owns the path.
fn path_names_file(path: &Path, file: &File) -> bool {
    match (fd_snapshot(file), lock_snapshot(path)) {
        (Some(held), Some(current)) => held.ino == current.ino,
        _ => false,
    }
}

/// Remove the lock at `path` if it is older than stale_secs and still the exact
/// file `file` names. The caller holds a flock on `file`, which keeps every
/// peer out of both the judgement and the remove: a breaker needs the same
/// flock to unlink, and a creator cannot create over a file that still exists.
fn remove_if_stale(path: &Path, file: &File, stale_secs: u64) -> bool {
    let Some(judged) = stale_snapshot(path, stale_secs) else {
        return false;
    };
    if fd_snapshot(file) != Some(judged) {
        return false;
    }
    std::fs::remove_file(path).is_ok()
}

/// Try to break the lock at `path` when no live holder has it. A live holder
/// keeps a flock on the file, so try_lock succeeds only for a dead one (or one
/// left by an older zb that never took it); the removal then happens under that
/// flock, so two breakers can no longer each delete the other's replacement.
fn break_stale_lock(path: &Path, stale_secs: u64) -> Res<bool> {
    // Read-only is enough: flock works on any fd, and the remove only needs
    // write access to the directory.
    let file = match OpenOptions::new().read(true).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return zb_err(os_error_text(&e)),
    };
    match file.try_lock_exclusive() {
        Ok(()) => {
            let removed = remove_if_stale(path, &file, stale_secs);
            let _ = file.unlock();
            Ok(removed)
        }
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(false),
        Err(e) => zb_err(os_error_text(&e)),
    }
}

pub fn acquire_file_lock(path: &Path, label: &str, stale_secs: u64) -> Res<FileLock> {
    acquire_file_lock_retrying(path, label, stale_secs, FILE_LOCK_RETRIES)
}

/// [`acquire_file_lock`] for a lock whose holder may take longer.
pub fn acquire_file_lock_retrying(
    path: &Path,
    label: &str,
    stale_secs: u64,
    retries: u32,
) -> Res<FileLock> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| os_error_text(&e))?;
        }
    }
    for _ in 0..retries {
        match OpenOptions::new().write(true).create_new(true).open(path) {
            Ok(mut f) => {
                // Hold the flock for the lock's whole life: a peer can only
                // judge it stale once this process is gone.
                if let Err(e) = f.lock_exclusive() {
                    // The file may have been broken as stale and replaced
                    // while we were stopped: only remove what is still ours.
                    if path_names_file(path, &f) {
                        let _ = std::fs::remove_file(path);
                    }
                    return zb_err(os_error_text(&e));
                }
                // The flock is held now, but the file we created before
                // taking it may have been broken as stale in the meantime.
                if !path_names_file(path, &f) {
                    continue;
                }
                let _ = writeln!(f, "{}", std::process::id());
                let md = f.metadata().ok();
                let ino = md.as_ref().map(|md| md.ino()).unwrap_or(0);
                return Ok(FileLock {
                    path: path.to_path_buf(),
                    ino,
                    modified: md.and_then(|md| md.modified().ok()),
                    file: f,
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if break_stale_lock(path, stale_secs)? {
                    continue;
                }
                std::thread::sleep(std::time::Duration::from_millis(FILE_LOCK_SLEEP_MS));
            }
            Err(e) => {
                return zb_err(format!(
                    "{} {}: {}",
                    label,
                    path.display(),
                    os_error_text(&e)
                ))
            }
        }
    }
    zb_err(format!(
        "{} {}: another writer holds it; retry later",
        label,
        path.display()
    ))
}

pub fn json_dumps(data: &Value) -> String {
    let mut s = serde_json::to_string_pretty(data).unwrap_or_else(|_| "null".to_string());
    s.push('\n');
    s
}

pub fn print_json(data: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(data).unwrap_or_else(|_| "null".to_string())
    );
}

/// Python json.dumps default separators: {", ": ": "} and ensure_ascii=False.
/// serde_json compact uses no spaces, so render manually to byte-match Python.
pub fn compact_json(v: &Value) -> String {
    let mut out = String::new();
    write_compact(v, &mut out);
    out
}

fn write_compact(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => out.push_str(&serde_json::to_string(s).unwrap()),
        Value::Array(a) => {
            out.push('[');
            for (i, item) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_compact(item, out);
            }
            out.push(']');
        }
        Value::Object(m) => {
            out.push('{');
            for (i, (k, val)) in m.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&serde_json::to_string(k).unwrap());
                out.push_str(": ");
                write_compact(val, out);
            }
            out.push('}');
        }
    }
}

/// Canonical JSON for identity comparisons: Python sort_keys=True, default separators.
pub fn canonical_json(v: &Value) -> String {
    let sorted = sort_value(v);
    compact_json(&sorted)
}

pub fn sort_value(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut entries: Vec<(&String, &Value)> = m.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            let mut map = Map::new();
            for (k, val) in entries {
                map.insert(k.clone(), sort_value(val));
            }
            Value::Object(map)
        }
        Value::Array(a) => Value::Array(a.iter().map(sort_value).collect()),
        other => other.clone(),
    }
}

pub fn read_json(path: &Path) -> Res<Value> {
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(v) => Ok(v),
            Err(e) => {
                if e.to_string().contains("recursion limit exceeded") {
                    zb_err(format!("{}: JSON too deeply nested", path.display()))
                } else {
                    zb_err(format!("{}: invalid JSON: {}", path.display(), e))
                }
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            zb_err(format!("not found: {}", path.display()))
        }
        Err(e) => zb_err(format!("{}: {}", path.display(), os_error_text(&e))),
    }
}

pub fn obj_get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

pub fn get_str(v: &Value, key: &str) -> Option<String> {
    match obj_get(v, key) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

pub fn get_str_or_empty(v: &Value, key: &str) -> String {
    get_str(v, key).unwrap_or_default()
}

pub fn make_obj(pairs: Vec<(&str, Value)>) -> Value {
    let mut m = Map::new();
    for (k, val) in pairs {
        m.insert(k.to_string(), val);
    }
    Value::Object(m)
}

pub fn value_is_truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(m)) => !m.is_empty(),
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Some(Value::Bool(true)) => true,
    }
}

/// Python str(value) for JSON values (used in payout_gate conversion).
pub fn python_str(v: &Value) -> String {
    match v {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => compact_json(v),
    }
}

/// Python repr-like quoted form for mask errors: repr(value).

fn escape_repr(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

pub fn mask_value_str(text: &str) -> String {
    let prefix: String = text.chars().take(4).collect();
    let shown = escape_repr(&prefix);
    format!("{}... ({} chars)", shown, text.chars().count())
}

pub fn mask_value(v: &Value) -> String {
    match v {
        Value::String(s) => mask_value_str(s),
        other => mask_value_str(&compact_json(other)),
    }
}

pub fn name_text_str(value: &str) -> String {
    if is_safe_name(value) {
        value.to_string()
    } else {
        mask_value_str(value)
    }
}

pub fn name_text(v: &Value) -> String {
    match v {
        Value::String(s) => name_text_str(s),
        other => mask_value(other),
    }
}

pub fn is_safe_name(s: &str) -> bool {
    if s.is_empty() || s.chars().count() > 100 {
        return false;
    }
    s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "._@/:$-".contains(c))
}

pub fn path_text_str(text: &str) -> String {
    let printable = text.chars().all(|c| !c.is_control());
    if text.chars().count() <= 300 && printable {
        text.to_string()
    } else {
        mask_value_str(text)
    }
}

pub fn url_text(url: &str) -> String {
    // scheme://[userinfo@]host/path  -> scheme://host/path ; else masked
    let Some(sep) = url.find("://") else {
        return mask_value_str(url);
    };
    let scheme = &url[..sep];
    if scheme != "http" && scheme != "https" {
        return mask_value_str(url);
    }
    let rest = &url[sep + 3..];
    if rest.is_empty() {
        return mask_value_str(url);
    }
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if hostport.is_empty() {
        return mask_value_str(url);
    }
    let host = match hostport.rfind('@') {
        Some(i) => &hostport[i + 1..],
        None => hostport,
    };
    path_text_str(&format!("{}://{}{}", scheme, host, path))
}

pub fn home_dir() -> PathBuf {
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    PathBuf::from("~")
}

pub fn expanduser(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if s == "~" {
        return home_dir();
    }
    if let Some(rest) = s.strip_prefix("~/") {
        return home_dir().join(rest);
    }
    path.to_path_buf()
}

pub fn expanduser_str(s: &str) -> PathBuf {
    expanduser(Path::new(s))
}

/// Lexical absolutize + normalization, or canonicalize when the path exists.
pub fn resolve_path(path: &Path) -> PathBuf {
    let expanded = expanduser(path);
    if expanded.exists() {
        if let Ok(c) = std::fs::canonicalize(&expanded) {
            return c;
        }
    }
    let abs = if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(expanded)
    };
    normalize_lexical(&abs)
}

pub fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

pub fn is_relative_to(path: &Path, base: &Path) -> bool {
    let p: Vec<_> = path.components().collect();
    let b: Vec<_> = base.components().collect();
    p.len() >= b.len() && p[..b.len()] == b[..]
}

pub fn paths_overlap(first: &Path, second: &Path) -> bool {
    let a = resolve_path(first);
    let b = resolve_path(second);
    a == b || is_relative_to(&a, &b) || is_relative_to(&b, &a)
}

pub fn walk_all(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    fn rec(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            out.push(p.clone());
            // follow dirs but not symlinks to dirs (Python rglob follows? it lists symlink dirs?)
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                rec(&p, out);
            }
        }
    }
    rec(root, &mut out);
    out.sort();
    out
}

fn segment_matches(pattern: &str, name: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    if let Some(suffix) = pattern.strip_prefix("*.") {
        return name.ends_with(&format!(".{}", suffix)) && name.len() > suffix.len() + 1;
    }
    pattern == name
}

/// Python Path.glob(pattern) with single-component patterns joined by '/'.
pub fn glob_rel(root: &Path, pattern: &str) -> Vec<PathBuf> {
    let segments: Vec<&str> = pattern.split('/').collect();
    let mut out = vec![];
    for path in walk_all(root) {
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let parts: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect();
        if parts.len() != segments.len() {
            continue;
        }
        if parts
            .iter()
            .zip(segments.iter())
            .all(|(p, s)| segment_matches(s, p))
        {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// Recursive glob equivalent: root.rglob(suffix) e.g. "*.json", "*" for all.
pub fn rglob_suffix(root: &Path, suffix: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = walk_all(root)
        .into_iter()
        .filter(|p| {
            if suffix == "*" {
                return true;
            }
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            segment_matches(suffix, &name)
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tear_tests {
    use super::*;
    use tear_pbt::prelude::*;

    fn number_value(lexeme: String) -> Value {
        serde_json::from_str(&lexeme).unwrap()
    }

    fn number_gen() -> Gen<Value> {
        gens::one_of([
            gens::constant_from([
                "0",
                "-0",
                "1",
                "1e-05",
                "1E+3",
                "0.1",
                "-0.5e2",
                "123456789012345678901234567890",
            ])
            .map(|s| number_value(s.to_string())),
            gens::i64_range(-100..=100).map(|n| number_value(n.to_string())),
            gens::u128_range(0..=u128::MAX).map(|n| number_value(n.to_string())),
            gens::tuple((gens::i64_range(-99..=99), gens::u8_range(0..=9)))
                .map(|(a, b)| number_value(format!("{}.{}", a, b))),
        ])
    }

    fn leaf_gen() -> Gen<Value> {
        gens::one_of([
            gens::constant(Value::Null),
            gens::bool().map(Value::Bool),
            gens::string().max_len(6).map(Value::String),
            gens::constant_from(["", "hello-unicode", "\"q\"", "a\\b", "x\ny"])
                .map(|s| Value::String(s.to_string())),
            number_gen(),
        ])
    }

    fn array_of(inner: Gen<Value>) -> Gen<Value> {
        gens::vec(inner, 0..=3).map(Value::Array)
    }

    fn object_of(inner: Gen<Value>) -> Gen<Value> {
        gens::btree_map(gens::alphanumeric().max_len(3), inner, 0..=3)
            .map(|m| Value::Object(m.into_iter().collect()))
    }

    fn level1() -> Gen<Value> {
        gens::one_of([leaf_gen(), array_of(leaf_gen()), object_of(leaf_gen())])
    }

    fn level2() -> Gen<Value> {
        gens::one_of([leaf_gen(), array_of(level1()), object_of(level1())])
    }

    fn json_gen() -> Gen<Value> {
        gens::one_of([leaf_gen(), array_of(level2()), object_of(level2())])
    }

    fn roundtrip_dir() -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/zb-tests/tear-pbt");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn lock_dir(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests")
            .join(format!("file-lock-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn file_lock_excludes_then_releases_on_drop() {
        let dir = lock_dir("exclude");
        let path = dir.join("x.lock");
        let first = acquire_file_lock(&path, "test lock", 60).unwrap();
        assert!(path.is_file(), "lock file exists while held");
        let second = acquire_file_lock(&path, "test lock", 60);
        assert!(second.is_err(), "a held lock must exclude another writer");
        assert!(
            second.err().unwrap().contains("another writer holds it"),
            "error names the contention"
        );
        drop(first);
        assert!(!path.exists(), "drop removes our lock file");
        let third = acquire_file_lock(&path, "test lock", 60).unwrap();
        drop(third);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_lock_refresh_keeps_a_long_held_lock_and_still_releases_it() {
        let dir = lock_dir("refresh");
        let path = dir.join("x.lock");
        let mut held = acquire_file_lock(&path, "test lock", 60).unwrap();
        // Backdate the mtime the way a long backup would: a peer would now
        // judge the lock stale and break it.
        let old = SystemTime::now() - std::time::Duration::from_secs(120);
        let f = OpenOptions::new().write(true).open(&path).unwrap();
        f.set_modified(old).unwrap();
        drop(f);
        held.refresh().unwrap();
        let peer = acquire_file_lock(&path, "test lock", 60);
        assert!(peer.is_err(), "a refreshed lock must still exclude");
        drop(held);
        assert!(
            !path.exists(),
            "drop must still remove the lock after a refresh"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_lock_refresh_refuses_a_replaced_lock() {
        let dir = lock_dir("refresh-replaced");
        let path = dir.join("x.lock");
        let mut held = acquire_file_lock(&path, "test lock", 60).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, "2\n").unwrap();
        let err = held.refresh().unwrap_err();
        assert!(err.contains("replaced"), "{}", err);
        drop(held);
        assert!(path.is_file(), "the replacement lock survives our drop");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_lock_release_is_inode_checked() {
        let dir = lock_dir("inode");
        let path = dir.join("x.lock");
        let first = acquire_file_lock(&path, "test lock", 60).unwrap();
        // Steal the lock the way a stale-age break does, then take it again.
        std::fs::remove_file(&path).unwrap();
        let second = acquire_file_lock(&path, "test lock", 60).unwrap();
        drop(first);
        assert!(
            path.is_file(),
            "dropping the old holder must not remove the new holder's lock"
        );
        drop(second);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_lock_breaks_a_stale_lock() {
        let dir = lock_dir("stale");
        let path = dir.join("x.lock");
        std::fs::write(&path, "1\n").unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(120);
        let f = OpenOptions::new().write(true).open(&path).unwrap();
        f.set_modified(old).unwrap();
        drop(f);
        let lock = acquire_file_lock(&path, "test lock", 60).unwrap();
        drop(lock);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_lock_does_not_break_a_replaced_lock() {
        let dir = lock_dir("replace");
        let path = dir.join("x.lock");
        std::fs::write(&path, "1\n").unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(120);
        let f = OpenOptions::new().write(true).open(&path).unwrap();
        f.set_modified(old).unwrap();
        drop(f);
        // The breaker holds its flock on the aged file...
        let held = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        held.try_lock_exclusive().unwrap();
        // ...while another writer replaces the path, aged just the same.
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, "2\n").unwrap();
        let f = OpenOptions::new().write(true).open(&path).unwrap();
        f.set_modified(old).unwrap();
        drop(f);
        assert!(
            !remove_if_stale(&path, &held, 60),
            "a replaced lock must not be removed"
        );
        assert!(path.is_file(), "the replacement lock survives");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A live holder must never be broken as stale, however old its mtime:
    /// the break path takes a flock first, and the holder keeps it until drop.
    #[test]
    fn file_lock_never_breaks_a_live_holder_even_when_aged() {
        let dir = lock_dir("live-aged");
        let path = dir.join("x.lock");
        let held = acquire_file_lock(&path, "test lock", 60).unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(120);
        let f = OpenOptions::new().write(true).open(&path).unwrap();
        f.set_modified(old).unwrap();
        drop(f);
        let peer = acquire_file_lock(&path, "test lock", 60);
        assert!(
            peer.as_ref()
                .err()
                .is_some_and(|e| e.contains("another writer holds it")),
            "a live holder must not be broken, even with an aged mtime: {:?}",
            peer.err()
        );
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Eight threads break one stale lock and then contend. The break holds a
    /// flock, so under the lock protocol the counter cannot observe two
    /// holders, however the threads interleave.
    #[test]
    fn file_lock_double_break_keeps_one_holder() {
        let dir = lock_dir("double-break");
        let path = dir.join("x.lock");
        std::fs::write(&path, "1\n").unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(120);
        let f = OpenOptions::new().write(true).open(&path).unwrap();
        f.set_modified(old).unwrap();
        drop(f);
        let path = std::sync::Arc::new(path);
        let inside = std::sync::Arc::new(AtomicU64::new(0));
        let max = std::sync::Arc::new(AtomicU64::new(0));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let path = path.clone();
                let inside = inside.clone();
                let max = max.clone();
                std::thread::spawn(move || {
                    for _ in 0..5 {
                        let lock = acquire_file_lock(&path, "test lock", 60).unwrap();
                        let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                        max.fetch_max(now, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        inside.fetch_sub(1, Ordering::SeqCst);
                        drop(lock);
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(
            max.load(Ordering::SeqCst),
            1,
            "breaking a stale lock must never admit two holders"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tear_pbt::test]
    fn json_round_trip() {
        property(json_gen(), |cx, v| {
            cx.collect(match &v {
                Value::Null => "null",
                Value::Bool(_) => "bool",
                Value::Number(_) => "number",
                Value::String(_) => "string",
                Value::Array(_) => "array",
                Value::Object(_) => "object",
            });
            let compact = compact_json(&v);
            let parsed: Value = serde_json::from_str(&compact).unwrap();
            prop_assert_eq!(parsed, v);
            prop_assert_eq!(compact_json(&parsed), compact);
            let pretty = json_dumps(&v);
            let path = roundtrip_dir().join("roundtrip.json");
            std::fs::write(&path, &pretty).unwrap();
            let back = read_json(&path).unwrap();
            prop_assert_eq!(back, v);
            prop_assert_eq!(json_dumps(&back), pretty);
            let canon = canonical_json(&v);
            let canon_parsed: Value = serde_json::from_str(&canon).unwrap();
            prop_assert_eq!(canonical_json(&canon_parsed), canon);
        })
        .check();
    }
}

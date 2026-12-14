use serde_json::Value;
use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::lane::*;
use crate::store::Store;
use crate::util::*;

// ---------------------------------------------------------------- watching

/// Test/debug escape hatch: force the polling fallback even when inotify is
/// available. Any non-empty value except "0" enables it.
pub const FORCE_POLL_ENV: &str = "ZB_WATCH_FORCE_POLL";

fn force_poll_value(value: Option<&str>) -> bool {
    match value {
        Some(value) => !value.is_empty() && value != "0",
        None => false,
    }
}

fn force_poll() -> bool {
    force_poll_value(std::env::var(FORCE_POLL_ENV).ok().as_deref())
}

#[cfg(target_os = "linux")]
mod inotify_sys {
    use std::os::raw::{c_char, c_int};

    pub const IN_MODIFY: u32 = 0x0000_0002;
    pub const IN_ATTRIB: u32 = 0x0000_0004;
    pub const IN_CLOSE_WRITE: u32 = 0x0000_0008;
    pub const IN_MOVED_FROM: u32 = 0x0000_0040;
    pub const IN_MOVED_TO: u32 = 0x0000_0080;
    pub const IN_CREATE: u32 = 0x0000_0100;
    pub const IN_DELETE: u32 = 0x0000_0200;
    pub const IN_DELETE_SELF: u32 = 0x0000_0400;
    pub const IN_MOVE_SELF: u32 = 0x0000_0800;

    extern "C" {
        pub fn inotify_init1(flags: c_int) -> c_int;
        pub fn inotify_add_watch(fd: c_int, pathname: *const c_char, mask: u32) -> c_int;
    }
}

#[cfg(target_os = "linux")]
fn inotify_start() -> Option<(i32, Receiver<()>)> {
    use inotify_sys::inotify_init1;
    use std::os::unix::io::FromRawFd;

    // O_CLOEXEC so the watch fd never leaks into child processes.
    const IN_CLOEXEC: i32 = 0x80000;
    let fd = unsafe { inotify_init1(IN_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    let (tx, rx) = channel();
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    if tx.send(()).is_err() {
                        break;
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
    Some((fd, rx))
}

#[cfg(not(target_os = "linux"))]
fn inotify_start() -> Option<(i32, Receiver<()>)> {
    None
}

#[cfg(target_os = "linux")]
fn inotify_add(fd: i32, path: &Path) -> bool {
    use inotify_sys::*;
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    const MASK: u32 = IN_MODIFY
        | IN_ATTRIB
        | IN_CLOSE_WRITE
        | IN_MOVED_FROM
        | IN_MOVED_TO
        | IN_CREATE
        | IN_DELETE
        | IN_DELETE_SELF
        | IN_MOVE_SELF;
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { inotify_add_watch(fd, c_path.as_ptr(), MASK) >= 0 }
}

#[cfg(not(target_os = "linux"))]
fn inotify_add(fd: i32, path: &Path) -> bool {
    let _ = (fd, path);
    false
}

/// Wakes on changes under the lanes tree: the lanes root (new hunt dirs, the
/// event log) plus every hunt directory (lane records and locks). When
/// inotify is unavailable (or forced off) it degrades to sleeping one poll
/// interval at a time; the caller rescans after every wait either way.
pub struct LanesWatcher {
    rx: Option<Receiver<()>>,
    fd: Option<i32>,
    poll: Duration,
    polling: bool,
}

impl LanesWatcher {
    pub fn new(store: &Store, poll_seconds: i64) -> LanesWatcher {
        let poll = Duration::from_secs(poll_seconds.max(1) as u64);
        let mut watcher = LanesWatcher {
            rx: None,
            fd: None,
            poll,
            polling: false,
        };
        if force_poll() {
            watcher.fallback("inotify forced off");
        } else if let Some((fd, rx)) = inotify_start() {
            watcher.fd = Some(fd);
            watcher.rx = Some(rx);
            watcher.ensure_paths(store);
        } else {
            watcher.fallback("inotify unavailable");
        }
        watcher
    }

    /// Give up on inotify for the rest of this watch. Dropping the receiver
    /// stops the reader thread at its next event; the fd lives there until
    /// then, so the watcher just stops using it.
    fn fallback(&mut self, reason: &str) {
        if self.polling {
            return;
        }
        self.polling = true;
        self.rx = None;
        self.fd = None;
        eprintln!(
            "zb watch: polling every {}s ({})",
            self.poll.as_secs(),
            reason
        );
    }

    fn ensure_paths(&mut self, store: &Store) {
        if self.polling {
            return;
        }
        let Some(fd) = self.fd else {
            return;
        };
        let lanes = lanes_root(store);
        let mut targets: Vec<PathBuf> = vec![];
        if lanes.is_dir() {
            targets.push(lanes.clone());
        } else if store.root.is_dir() {
            // Wait for lanes/ itself to appear.
            targets.push(store.root.clone());
        }
        // Lane records and the event log live one level down, and hunt dirs
        // come and go, so arm every one on every pass: a recreated directory
        // gets a fresh watch instead of a stale entry.
        if let Ok(entries) = std::fs::read_dir(&lanes) {
            for entry in entries.flatten() {
                if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    targets.push(entry.path());
                }
            }
        }
        if targets.is_empty() {
            self.fallback("nothing to watch yet");
            return;
        }
        for target in targets {
            if !inotify_add(fd, &target) {
                self.fallback("inotify watch failed");
                return;
            }
        }
    }

    /// Wait for a change, at most `timeout` (none: until one arrives), then
    /// re-arm watches for directories created meanwhile.
    pub fn wait(&mut self, store: &Store, timeout: Option<Duration>) {
        match self.rx.as_ref() {
            Some(rx) => match timeout {
                Some(limit) => match rx.recv_timeout(limit) {
                    Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => std::thread::sleep(limit.min(self.poll)),
                },
                None => {
                    if rx.recv().is_err() {
                        std::thread::sleep(self.poll);
                    }
                }
            },
            None => std::thread::sleep(timeout.unwrap_or(self.poll).min(self.poll)),
        }
        self.ensure_paths(store);
    }
}

// ---------------------------------------------------------------- events

/// Split bytes from a line-boundary offset into complete lines. Returns the
/// lines (without their newline), the offset where the next read resumes
/// (just past the last newline) and the incomplete tail kept for later.
pub fn split_event_lines(bytes: &[u8], offset: usize) -> Res<(Vec<Vec<u8>>, usize, Vec<u8>)> {
    if offset > bytes.len() {
        return zb_err(format!(
            "event offset {} is past the end of the log ({} bytes)",
            offset,
            bytes.len()
        ));
    }
    if offset > 0 && bytes[offset - 1] != b'\n' {
        return zb_err(format!("event offset {} is not at a line boundary", offset));
    }
    let mut lines: Vec<Vec<u8>> = vec![];
    let mut start = offset;
    for (index, byte) in bytes.iter().enumerate().skip(offset) {
        if *byte == b'\n' {
            lines.push(bytes[start..index].to_vec());
            start = index + 1;
        }
    }
    Ok((lines, start, bytes[start..].to_vec()))
}

/// Cursor for `watch events`: `offset` is always a line boundary, the
/// start of the first unread line. Reads restart there, so a partial line is
/// re-read and completed exactly once instead of being lost or printed
/// twice.
struct EventTail {
    offset: usize,
}

impl EventTail {
    /// Start at the end of the log; a partial last line stays at `offset` so
    /// it completes instead of being read as a line of its own.
    fn at_end(bytes: &[u8]) -> EventTail {
        match bytes.iter().rposition(|b| *b == b'\n') {
            Some(index) => EventTail { offset: index + 1 },
            None => EventTail { offset: 0 },
        }
    }

    /// Consume the complete lines in `bytes`, which must be the file content
    /// from `offset` onward, and move the cursor past them.
    fn advance(&mut self, bytes: &[u8]) -> Res<Vec<Vec<u8>>> {
        let (lines, next, _) = split_event_lines(bytes, 0)?;
        self.offset += next;
        Ok(lines)
    }

    fn read_new(&mut self, path: &Path) -> Res<Vec<Vec<u8>>> {
        let len = match std::fs::metadata(path) {
            Ok(meta) => meta.len() as usize,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => return zb_err(os_error_text(&e)),
        };
        if len < self.offset {
            eprintln!("zb watch events: event log shrank; resetting cursor to 0");
            self.offset = 0;
        }
        let mut file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return zb_err(os_error_text(&e)),
        };
        file.seek(SeekFrom::Start(self.offset as u64))
            .map_err(|e| os_error_text(&e))?;
        let mut bytes: Vec<u8> = vec![];
        file.read_to_end(&mut bytes)
            .map_err(|e| os_error_text(&e))?;
        self.advance(&bytes)
    }
}

fn read_log(path: &Path) -> Res<Vec<u8>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => zb_err(os_error_text(&e)),
    }
}

pub struct WatchEventsOpts {
    pub since: Option<i64>,
    pub count: Option<i64>,
    pub follow: bool,
    pub as_json: bool,
}

pub fn cmd_watch_events(store: &Store, opts: WatchEventsOpts) -> Res<i32> {
    let settings = load_lane_settings(store)?;
    let path = lane_events_path(store);
    let count = match opts.count {
        Some(n) if n >= 0 => Some(n as usize),
        Some(_) => return zb_err("watch events --count must not be negative"),
        None => None,
    };
    let bytes = read_log(&path)?;
    let mut tail = match opts.since {
        Some(offset) if offset < 0 => {
            return zb_err("watch events --since must be a non-negative byte offset")
        }
        Some(offset) => {
            let offset = offset as usize;
            if offset > bytes.len() {
                return zb_err(format!(
                    "watch events --since {} is past the end of the event log ({} bytes)",
                    offset,
                    bytes.len()
                ));
            }
            if offset > 0 && bytes[offset - 1] != b'\n' {
                return zb_err(format!(
                    "watch events --since {} is not at a line boundary",
                    offset
                ));
            }
            EventTail { offset }
        }
        None => EventTail::at_end(&bytes),
    };
    if count == Some(0) {
        if opts.as_json {
            print_json(&Value::Array(vec![]));
        }
        return Ok(0);
    }
    let mut printed = 0usize;
    let mut collected: Vec<Value> = vec![];
    let mut watcher: Option<LanesWatcher> = None;
    loop {
        // Arm before reading when following: an append between a read and the
        // watch setup would otherwise raise no event and be missed.
        if opts.follow && watcher.is_none() {
            watcher = Some(LanesWatcher::new(store, settings.watch_poll_seconds));
        }
        let lines = tail.read_new(&path)?;
        for line in lines {
            if line.iter().all(|b| b.is_ascii_whitespace()) {
                continue;
            }
            if opts.as_json && !opts.follow {
                match serde_json::from_slice::<Value>(&line) {
                    Ok(value) => collected.push(value),
                    Err(_) => {
                        eprintln!("zb watch events: skipping a line that is not JSON");
                        continue;
                    }
                }
            } else {
                println!("{}", String::from_utf8_lossy(&line));
            }
            printed += 1;
            if count.map(|n| printed >= n).unwrap_or(false) {
                if opts.as_json && !opts.follow {
                    print_json(&Value::Array(collected));
                }
                return Ok(0);
            }
        }
        if !opts.follow {
            if opts.as_json {
                print_json(&Value::Array(collected));
            }
            return Ok(0);
        }
        watcher
            .as_mut()
            .expect("follow armed the watcher")
            .wait(store, None);
    }
}

// ---------------------------------------------------------------- lane

pub struct WatchLaneOpts {
    pub kind: Option<String>,
    pub hunt: Option<String>,
    pub claim: bool,
    pub agent: Option<String>,
    pub ttl: Option<String>,
    pub timeout: Option<String>,
    pub as_json: bool,
}

/// Distinct exit status for a watch timeout: nothing was claimed.
pub const WATCH_TIMEOUT_EXIT: i32 = 8;

const WATCH_DEFAULT_TIMEOUT_SECONDS: i64 = 600;

struct LaneScanner {
    kind: Option<String>,
    hunt: Option<String>,
    warned: HashSet<String>,
}

impl LaneScanner {
    fn next(&mut self, store: &Store) -> Option<LaneId> {
        let (records, malformed) = lane_records(store);
        for bad in malformed {
            if self.warned.insert(bad.clone()) {
                eprintln!("zb watch lane: {}", bad);
            }
        }
        let now = chrono::Utc::now();
        for (_, record) in records {
            if !claim_eligible(&record, now) {
                continue;
            }
            let Some(lane) = get_str(&record, "lane") else {
                continue;
            };
            let Ok(id) = parse_lane_id(&lane) else {
                continue;
            };
            if self.kind.as_deref().map(|k| k != id.kind).unwrap_or(false) {
                continue;
            }
            if self.hunt.as_deref().map(|h| h != id.hunt).unwrap_or(false) {
                continue;
            }
            return Some(id);
        }
        None
    }
}

fn parse_timeout(text: &str) -> Res<i64> {
    parse_ttl(text).map_err(|e| e.replace("ttl", "timeout"))
}

/// A lane that vanished or is locked by another writer is a race, not an
/// error: the watcher keeps waiting.
fn is_watch_race(error: &str) -> bool {
    error.starts_with("lane not found") || error.contains("another writer holds it")
}

/// Wake on one claimable lane: print it, and with claim take it atomically.
/// Returns Some(exit code) when the watch is over, None when the claim was
/// lost to another watcher and watching continues.
fn wake_on(
    store: &Store,
    id: &LaneId,
    opts: &WatchLaneOpts,
    agent: &str,
    ttl: i64,
) -> Res<Option<i32>> {
    if opts.claim {
        match attempt_claim(store, id, agent, ttl, None, None) {
            Ok(ClaimAttempt::Claimed(_)) => {
                let (_, record) = load_lane_record(store, id)?;
                let program = hunt_program_ref(store, &id.hunt);
                print_lane_record(
                    id,
                    &record,
                    chrono::Utc::now(),
                    opts.as_json,
                    program.as_deref(),
                );
                return Ok(Some(0));
            }
            Ok(_) => return Ok(None),
            Err(e) if is_watch_race(&e) => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    // Re-check under the lane lock: a lane claimed between the scan and this
    // read is not printed as if it were still available.
    match load_claimable_lane(store, id) {
        Ok(Some(record)) => {
            let program = hunt_program_ref(store, &id.hunt);
            print_lane_record(
                id,
                &record,
                chrono::Utc::now(),
                opts.as_json,
                program.as_deref(),
            );
            Ok(Some(0))
        }
        Ok(None) => Ok(None),
        Err(e) if is_watch_race(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn cmd_watch_lane(store: &Store, opts: WatchLaneOpts) -> Res<i32> {
    let settings = load_lane_settings(store)?;
    let kind = match &opts.kind {
        Some(k) => Some(check_lane_kind(k)?),
        None => None,
    };
    let hunt = match &opts.hunt {
        Some(h) => Some(resolve_hunt_component(store, h, false)?),
        None => None,
    };
    if opts.claim && opts.agent.is_none() {
        return zb_err("watch lane --claim needs --agent ID");
    }
    if !opts.claim && (opts.agent.is_some() || opts.ttl.is_some()) {
        return zb_err("watch lane --agent and --ttl require --claim");
    }
    let agent = opts
        .agent
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if opts.claim && agent.is_empty() {
        return zb_err("watch lane --agent must not be empty");
    }
    let ttl = match &opts.ttl {
        Some(t) => parse_ttl(t)?,
        None => settings.default_ttl_seconds,
    };
    let timeout_seconds = match &opts.timeout {
        Some(t) => parse_timeout(t)?,
        None => WATCH_DEFAULT_TIMEOUT_SECONDS,
    };
    let deadline = Instant::now().checked_add(Duration::from_secs(timeout_seconds as u64));
    let mut scanner = LaneScanner {
        kind,
        hunt,
        warned: HashSet::new(),
    };
    let mut watcher: Option<LanesWatcher> = None;
    loop {
        if let Some(id) = scanner.next(store) {
            if let Some(code) = wake_on(store, &id, &opts, &agent, ttl)? {
                return Ok(code);
            }
        }
        if watcher.is_none() {
            // Scan-watch-scan: a lane created between the scan above and the
            // watch setup must not be missed, so scan once more after arming
            // before blocking.
            watcher = Some(LanesWatcher::new(store, settings.watch_poll_seconds));
            if let Some(id) = scanner.next(store) {
                if let Some(code) = wake_on(store, &id, &opts, &agent, ttl)? {
                    return Ok(code);
                }
            }
        }
        let remaining = match deadline {
            Some(at) => {
                let now = Instant::now();
                if now >= at {
                    eprintln!(
                        "zb watch lane: timeout after {}s; no claimable lane",
                        timeout_seconds
                    );
                    return Ok(WATCH_TIMEOUT_EXIT);
                }
                Some(at - now)
            }
            None => None,
        };
        if let Some(w) = watcher.as_mut() {
            w.wait(store, remaining);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_lines_split_only_on_newlines() {
        let bytes = b"one\ntwo\nthree";
        let (lines, next, pending) = split_event_lines(bytes, 0).unwrap();
        assert_eq!(lines, vec![b"one".to_vec(), b"two".to_vec()]);
        assert_eq!(next, 8);
        assert_eq!(pending, b"three".to_vec());
        let (lines, next, pending) = split_event_lines(bytes, 8).unwrap();
        assert!(lines.is_empty());
        assert_eq!(next, 8);
        assert_eq!(pending, b"three".to_vec());
        let (lines, next, pending) = split_event_lines(b"one\n", 4).unwrap();
        assert!(lines.is_empty());
        assert_eq!(next, 4);
        assert!(pending.is_empty());
    }

    #[test]
    fn event_cursor_rejects_non_boundaries() {
        let bytes = b"one\ntwo\n";
        assert!(split_event_lines(bytes, 1).is_err());
        assert!(split_event_lines(bytes, 9).is_err());
        assert!(split_event_lines(bytes, 4).is_ok());
        assert!(split_event_lines(bytes, 8).is_ok());
    }

    #[test]
    fn event_tail_starts_at_a_line_boundary() {
        assert_eq!(EventTail::at_end(b"a\nb").offset, 2);
        assert_eq!(EventTail::at_end(b"a\nb\n").offset, 4);
        assert_eq!(EventTail::at_end(b"").offset, 0);
        assert_eq!(EventTail::at_end(b"no newline").offset, 0);
    }

    #[test]
    fn force_poll_env_values() {
        assert!(!force_poll_value(None));
        assert!(!force_poll_value(Some("")));
        assert!(!force_poll_value(Some("0")));
        assert!(force_poll_value(Some("1")));
        assert!(force_poll_value(Some("yes")));
    }

    fn tail_dir(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests")
            .join(format!("watch-tail-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn event_tail_completes_partial_appends_once() {
        let dir = tail_dir("partial");
        let path = dir.join("events.jsonl");

        // The default cursor sits at the start of the partial line, so the
        // completed line is printed once, never its middle.
        std::fs::write(&path, "first\nsecond\npart").unwrap();
        let mut tail = EventTail::at_end(&std::fs::read(&path).unwrap());
        assert_eq!(tail.offset, 13);
        assert!(tail.read_new(&path).unwrap().is_empty());
        std::fs::write(&path, "first\nsecond\npartial\n").unwrap();
        assert_eq!(tail.read_new(&path).unwrap(), vec![b"partial".to_vec()]);

        // A line split across two appends is printed once, in full.
        std::fs::write(&path, "a").unwrap();
        let mut tail = EventTail::at_end(&std::fs::read(&path).unwrap());
        assert_eq!(tail.offset, 0);
        std::fs::write(&path, "abc").unwrap();
        assert!(tail.read_new(&path).unwrap().is_empty());
        std::fs::write(&path, "abcd\ne\n").unwrap();
        assert_eq!(
            tail.read_new(&path).unwrap(),
            vec![b"abcd".to_vec(), b"e".to_vec()]
        );

        // A long partial tail must not underflow the cursor.
        let long = "x".repeat(100);
        std::fs::write(&path, format!("a\n{}", long)).unwrap();
        let mut tail = EventTail::at_end(&std::fs::read(&path).unwrap());
        assert!(tail.read_new(&path).unwrap().is_empty());
        std::fs::write(&path, format!("a\n{}\n", long)).unwrap();
        assert_eq!(tail.read_new(&path).unwrap(), vec![long.into_bytes()]);

        // Truncation to a length past the cursor neither underflows nor wedges.
        std::fs::write(&path, "0123456789abcde").unwrap();
        let mut tail = EventTail::at_end(&std::fs::read(&path).unwrap());
        std::fs::write(&path, "0123456789").unwrap();
        assert!(tail.read_new(&path).unwrap().is_empty());
        std::fs::write(&path, "0123456789\nnext\n").unwrap();
        assert_eq!(
            tail.read_new(&path).unwrap(),
            vec![b"0123456789".to_vec(), b"next".to_vec()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tear_pbt::test]
    fn event_tail_never_loses_or_duplicates_on_partial_appends() {
        use tear_pbt::prelude::*;
        property(
            gens::tuple((gens::bytes(), gens::vec(gens::bytes(), 0..=6))),
            |_cx, (initial, chunks)| {
                let mut file = initial.clone();
                let mut tail = EventTail::at_end(&file);
                let start = tail.offset;
                let mut emitted: Vec<Vec<u8>> = vec![];
                for chunk in chunks {
                    file.extend_from_slice(&chunk);
                    let rest = file[tail.offset..].to_vec();
                    emitted.extend(tail.advance(&rest).unwrap());
                }
                let (expected, _, _) = split_event_lines(&file, start).unwrap();
                prop_assert_eq!(emitted, expected);
            },
        )
        .check();
    }

    fn boundary_offset(bytes: &[u8], pick: u64) -> usize {
        let mut bounds = vec![0usize];
        for (index, byte) in bytes.iter().enumerate() {
            if *byte == b'\n' {
                bounds.push(index + 1);
            }
        }
        bounds[(pick as usize) % bounds.len()]
    }

    fn cursor_input_gen() -> tear_pbt::prelude::Gen<(Vec<u8>, u64, Vec<u8>)> {
        use tear_pbt::prelude::*;
        // Bias the log toward many short lines so line-boundary bugs are hit,
        // while still allowing arbitrary bytes.
        let log = gens::one_of([
            gens::vec(gens::ascii_printable().max_len(12), 0..=6).map(|lines| {
                let mut out: Vec<u8> = vec![];
                for line in lines {
                    out.extend_from_slice(line.as_bytes());
                    out.push(b'\n');
                }
                out
            }),
            gens::bytes(),
        ]);
        let chunk = gens::one_of([
            gens::ascii_printable().map(|s| s.into_bytes()),
            gens::bytes(),
        ]);
        gens::tuple((log, gens::u64_range(0..=u64::MAX), chunk))
    }

    #[tear_pbt::test]
    fn event_cursor_never_loses_or_duplicates_lines() {
        use tear_pbt::prelude::*;
        property(cursor_input_gen(), |_cx, (bytes, pick, chunk)| {
            let offset = boundary_offset(&bytes, pick);
            let (lines, next, pending) = split_event_lines(&bytes, offset).unwrap();
            let consumed: usize = lines.iter().map(|line| line.len() + 1).sum();
            prop_assert_eq!(next, offset + consumed);
            prop_assert_eq!(&bytes[next..], pending.as_slice());
            let mut rebuilt: Vec<u8> = vec![];
            for line in &lines {
                prop_assert!(!line.contains(&b'\n'));
                rebuilt.extend_from_slice(line);
                rebuilt.push(b'\n');
            }
            prop_assert_eq!(rebuilt.as_slice(), &bytes[offset..next]);
            // Reading again without new bytes yields nothing new.
            let (again, next2, pending2) = split_event_lines(&bytes, next).unwrap();
            prop_assert!(again.is_empty());
            prop_assert_eq!(next2, next);
            prop_assert_eq!(pending2, pending.clone());
            // Appending bytes completes the pending line and adds lines,
            // never duplicating or dropping one.
            let mut grown = bytes.clone();
            grown.extend_from_slice(&chunk);
            let (all, all_next, all_pending) = split_event_lines(&grown, offset).unwrap();
            let mut expected = lines.clone();
            let mut tail = pending;
            tail.extend_from_slice(&chunk);
            let (tail_lines, tail_next, tail_pending) = split_event_lines(&tail, 0).unwrap();
            expected.extend(tail_lines);
            prop_assert_eq!(all, expected);
            prop_assert_eq!(all_next, next + tail_next);
            prop_assert_eq!(all_pending, tail_pending);
        })
        .check();
    }
}

use std::fmt;
use std::io::Read;
use std::io::Write;
use std::io::{self};
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::SystemTime;

use sha2::Digest;
use sha2::Sha256;

use crate::confined::read_within;
use crate::confined::require_inside;
use crate::confined::Dir;
use crate::confined::EntryStat;

#[cfg(test)]
thread_local! {
    static TEST_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Arms a one-shot step for the next package or zip-state call on this thread.
#[cfg(test)]
fn set_test_hook(hook: Box<dyn FnOnce()>) {
    TEST_HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
}

fn run_test_hook() {
    #[cfg(test)]
    TEST_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().take() {
            hook();
        }
    });
}
use crate::record_files::lock_record;
use crate::store::Store;
use crate::util::*;

// DOS date for 1980-01-01 00:00:00: ((1980-1980) << 9) | (1 << 5) | 1.
const DOS_DATE_1980: u16 = 0x21;

const ZIP_VERSION_NEEDED: u16 = 10;
const ZIP_VERSION_MADE_BY: u16 = 0x031e;
const ZIP_EXTERNAL_ATTRS: u32 = 0x81a4_0000;

const fn crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
}

const CRC32_TABLE: [u32; 256] = crc32_table();

pub fn crc32_update(crc: u32, data: &[u8]) -> u32 {
    let mut state = !crc;
    for &b in data {
        state = CRC32_TABLE[((state ^ b as u32) & 0xFF) as usize] ^ (state >> 8);
    }
    !state
}

pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0, data)
}

fn push_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn local_header(name: &str, crc: u32, size: u32) -> Res<Vec<u8>> {
    let name_bytes = name.as_bytes();
    let name_len = u16::try_from(name_bytes.len())
        .map_err(|_| format!("evidence zip: entry name too long: {name}"))?;
    let mut out = Vec::with_capacity(30 + name_bytes.len());
    out.extend_from_slice(b"PK\x03\x04");
    push_u16(&mut out, ZIP_VERSION_NEEDED);
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, DOS_DATE_1980);
    push_u32(&mut out, crc);
    push_u32(&mut out, size);
    push_u32(&mut out, size);
    push_u16(&mut out, name_len);
    push_u16(&mut out, 0);
    out.extend_from_slice(name_bytes);
    Ok(out)
}

fn central_header(name: &str, crc: u32, size: u32, offset: u32) -> Res<Vec<u8>> {
    let name_bytes = name.as_bytes();
    let name_len = u16::try_from(name_bytes.len())
        .map_err(|_| format!("evidence zip: entry name too long: {name}"))?;
    let mut out = Vec::with_capacity(46 + name_bytes.len());
    out.extend_from_slice(b"PK\x01\x02");
    push_u16(&mut out, ZIP_VERSION_MADE_BY);
    push_u16(&mut out, ZIP_VERSION_NEEDED);
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, DOS_DATE_1980);
    push_u32(&mut out, crc);
    push_u32(&mut out, size);
    push_u32(&mut out, size);
    push_u16(&mut out, name_len);
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u32(&mut out, ZIP_EXTERNAL_ATTRS);
    push_u32(&mut out, offset);
    out.extend_from_slice(name_bytes);
    Ok(out)
}

fn end_header(count: u16, central_size: u32, central_start: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(22);
    out.extend_from_slice(b"PK\x05\x06");
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, count);
    push_u16(&mut out, count);
    push_u32(&mut out, central_size);
    push_u32(&mut out, central_start);
    push_u16(&mut out, 0);
    out
}

#[cfg(test)]
fn write_stored_zip(entries: &[(String, Vec<u8>)]) -> Res<Vec<u8>> {
    if entries.len() > u16::MAX as usize {
        return zb_err("evidence zip: too many entries");
    }
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<(String, u32, u32, u32)> = Vec::new();
    for (name, data) in entries {
        let Ok(size) = u32::try_from(data.len()) else {
            return zb_err(format!("evidence zip: entry too large: {}", name));
        };
        let offset =
            u32::try_from(out.len()).map_err(|_| "evidence zip: archive too large".to_string())?;
        let crc = crc32(data);
        out.extend(local_header(name, crc, size)?);
        out.extend_from_slice(data);
        central.push((name.clone(), crc, size, offset));
    }
    let central_start =
        u32::try_from(out.len()).map_err(|_| "evidence zip: archive too large".to_string())?;
    for (name, crc, size, offset) in &central {
        out.extend(central_header(name, *crc, *size, *offset)?);
    }
    let central_size = u32::try_from(out.len() - central_start as usize)
        .map_err(|_| "evidence zip: archive too large".to_string())?;
    out.extend(end_header(
        entries.len() as u16,
        central_size,
        central_start,
    ));
    Ok(out)
}

struct ZipEntry {
    name: String,
    method: u16,
    crc: u32,
    compressed: u32,
    offset: u32,
}

fn zip_read_u16(data: &[u8], off: usize, zip_path: &Path) -> Res<u16> {
    data.get(off..off + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| format!("evidence zip corrupt: {} (truncated)", zip_path.display()))
}

fn zip_read_u32(data: &[u8], off: usize, zip_path: &Path) -> Res<u32> {
    data.get(off..off + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| format!("evidence zip corrupt: {} (truncated)", zip_path.display()))
}

fn parse_zip_central(data: &[u8], zip_path: &Path) -> Res<Vec<ZipEntry>> {
    let corrupt = |why: &str| format!("evidence zip corrupt: {} ({})", zip_path.display(), why);
    if data.len() < 22 {
        return zb_err(corrupt("too short for end of central directory"));
    }
    let scan_from = data.len().saturating_sub(22 + 65536);
    let mut eocd = None;
    for i in (scan_from..=data.len() - 22).rev() {
        if &data[i..i + 4] == b"PK\x05\x06" {
            eocd = Some(i);
            break;
        }
    }
    let Some(eocd) = eocd else {
        return zb_err(corrupt("no end of central directory"));
    };
    let count = zip_read_u16(data, eocd + 10, zip_path)? as usize;
    let mut off = zip_read_u32(data, eocd + 16, zip_path)? as usize;
    let mut entries = vec![];
    for _ in 0..count {
        if data.get(off..off + 4) != Some(b"PK\x01\x02".as_slice()) {
            return zb_err(corrupt("bad central directory signature"));
        }
        let method = zip_read_u16(data, off + 10, zip_path)?;
        let crc = zip_read_u32(data, off + 16, zip_path)?;
        let compressed = zip_read_u32(data, off + 20, zip_path)?;
        let name_len = zip_read_u16(data, off + 28, zip_path)? as usize;
        let extra_len = zip_read_u16(data, off + 30, zip_path)? as usize;
        let comment_len = zip_read_u16(data, off + 32, zip_path)? as usize;
        let offset = zip_read_u32(data, off + 42, zip_path)?;
        let name_bytes = data
            .get(off + 46..off + 46 + name_len)
            .ok_or_else(|| corrupt("truncated entry name"))?;
        entries.push(ZipEntry {
            name: String::from_utf8_lossy(name_bytes).into_owned(),
            method,
            crc,
            compressed,
            offset,
        });
        off += 46 + name_len + extra_len + comment_len;
    }
    Ok(entries)
}

fn zip_entry_data<'a>(data: &'a [u8], entry: &ZipEntry, zip_path: &Path) -> Res<&'a [u8]> {
    let corrupt = |why: &str| format!("evidence zip corrupt: {} ({})", zip_path.display(), why);
    if entry.method != 0 {
        return zb_err(format!(
            "evidence zip corrupt: {} (unsupported method {} for {})",
            zip_path.display(),
            entry.method,
            entry.name
        ));
    }
    let off = entry.offset as usize;
    if data.get(off..off + 4) != Some(b"PK\x03\x04".as_slice()) {
        return zb_err(corrupt("bad local header signature"));
    }
    let name_len = zip_read_u16(data, off + 26, zip_path)? as usize;
    let extra_len = zip_read_u16(data, off + 28, zip_path)? as usize;
    let start = off + 30 + name_len + extra_len;
    let end = start + entry.compressed as usize;
    data.get(start..end)
        .ok_or_else(|| corrupt("truncated entry data"))
}

struct EvidenceLayout {
    finding_dir: PathBuf,
    zip_path: PathBuf,
    sidecar_path: PathBuf,
}

fn slug_of(finding_dir: &Path) -> String {
    finding_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn layout_of(finding_dir: PathBuf) -> EvidenceLayout {
    let zip_path = finding_dir
        .join(SCRATCH_DIR)
        .join(format!("{}-evidence.zip", slug_of(&finding_dir)));
    let sidecar_path = PathBuf::from(format!("{}.sha256", zip_path.display()));
    EvidenceLayout {
        finding_dir,
        zip_path,
        sidecar_path,
    }
}

fn evidence_layout(store: &Store, reference: &str) -> Res<EvidenceLayout> {
    let finding_dir = store.resolve_finding(reference)?;
    if !finding_dir.is_dir() {
        return zb_err(format!(
            "finding directory not found: {}",
            finding_dir.display()
        ));
    }
    Ok(layout_of(finding_dir))
}

/// What one evidence package wrote.
#[derive(Debug)]
pub struct PackagedEvidence {
    /// The zip's path relative to the finding folder.
    pub path: String,
    /// Bytes of the zip.
    pub size: usize,
    pub sha256: String,
    /// The line written to the `.sha256` file beside the zip.
    pub sidecar: String,
}

/// Why a package did not write anything.
#[derive(Debug)]
pub enum PackageError {
    /// No `.scratch/evidence` folder.
    NoEvidence(String),
    /// A link leads the evidence folder out of the finding.
    Outside(String),
    /// The zip or its checksum is itself a link.
    Symlink(String),
    /// The evidence or the zip is over the limit.
    TooLarge { bytes: u64, limit: u64 },
    /// Another writer holds the record lock.
    Locked(String),
    /// Reading or writing failed.
    Failed(String),
}

impl fmt::Display for PackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoEvidence(why)
            | Self::Outside(why)
            | Self::Symlink(why)
            | Self::Locked(why)
            | Self::Failed(why) => write!(f, "{why}"),
            Self::TooLarge { bytes, limit } => write!(
                f,
                "evidence zip: {bytes} bytes is over the limit of {limit} bytes"
            ),
        }
    }
}

/// The evidence zip beside the evidence folder, as the page lists it.
#[derive(Debug)]
pub struct EvidenceZipStatus {
    /// Relative to the finding folder.
    pub path: String,
    /// Missing, a link, or not what packaging writes now.
    pub stale: bool,
}

/// A key made of stat data only, for the cached stale answer of one finding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvidenceZipFingerprint(Vec<u8>);

impl From<Vec<u8>> for EvidenceZipFingerprint {
    fn from(bytes: Vec<u8>) -> EvidenceZipFingerprint {
        EvidenceZipFingerprint(bytes)
    }
}

/// A finding's evidence stat stamp, taken before a full stale compare.
#[derive(Clone, Debug)]
pub struct EvidenceZipStamp {
    /// The zip's path relative to the finding folder.
    pub path: String,
    pub fingerprint: EvidenceZipFingerprint,
    /// False while any of these files changed within the last couple of
    /// seconds: a result must not be cached then.
    pub cacheable: bool,
}

const SCRATCH_DIR: &str = ".scratch";
const EVIDENCE_DIR: &str = "evidence";
const SUMS_NAME: &str = "SHA256SUMS.txt";
const READ_BUFFER: usize = 64 * 1024;

/// The zip and checksum names in `.scratch`, and the zip's relative path.
fn zip_names(finding_dir: &Path) -> (String, String, String) {
    let slug = slug_of(finding_dir);
    let zip = format!("{slug}-evidence.zip");
    let sidecar = format!("{zip}.sha256");
    let relative = format!(".scratch/{zip}");
    (zip, sidecar, relative)
}

/// The opened folders a package reads and writes through.
struct EvidenceDirs {
    scratch: Dir,
    evidence: Dir,
}

fn escape_error(finding_dir: &Path, path: &Path) -> PackageError {
    PackageError::Outside(format!(
        "evidence directory escapes {}: {}",
        finding_dir.display(),
        path.display()
    ))
}

fn relative_segments(base: &Path, path: &Path) -> Option<Vec<String>> {
    let rel = path.strip_prefix(base).ok()?;
    let mut out = Vec::new();
    for part in rel.components() {
        match part {
            Component::Normal(name) => out.push(name.to_str()?.to_string()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

/// Open the scratch and evidence folders through handles below the finding
/// folder. Links are never followed; only what `require_inside` accepts is
/// allowed to be named by the canonical path.
fn open_evidence(finding_dir: &Path) -> Result<EvidenceDirs, PackageError> {
    let scratch_path = finding_dir.join(SCRATCH_DIR);
    let evidence_path = scratch_path.join(EVIDENCE_DIR);
    if !evidence_path.is_dir() {
        return Err(PackageError::NoEvidence(format!(
            "no evidence directory: {}",
            evidence_path.display()
        )));
    }
    require_inside_finding(finding_dir).map_err(PackageError::Outside)?;
    let base =
        std::fs::canonicalize(finding_dir).map_err(|e| PackageError::Failed(os_error_text(&e)))?;
    let finding = Dir::open(&base).map_err(|e| PackageError::Failed(os_error_text(&e)))?;
    let open = |path: &Path| -> Result<Dir, PackageError> {
        let canon = std::fs::canonicalize(path).map_err(|_| escape_error(finding_dir, path))?;
        let segments =
            relative_segments(&base, &canon).ok_or_else(|| escape_error(finding_dir, path))?;
        let refs: Vec<&str> = segments.iter().map(String::as_str).collect();
        finding.open_dir_rel(&refs).map_err(|e| {
            PackageError::Outside(format!(
                "{}: {}",
                escape_error(finding_dir, path),
                os_error_text(&e)
            ))
        })
    };
    let scratch = open(&scratch_path)?;
    let evidence = open(&evidence_path)?;
    Ok(EvidenceDirs { scratch, evidence })
}

/// Links may lead neither the files read, nor the zip written beside them, out
/// of the finding.
fn require_inside_finding(finding_dir: &Path) -> Res<()> {
    let scratch = finding_dir.join(SCRATCH_DIR);
    require_inside(&scratch, finding_dir, "evidence directory")?;
    require_inside(
        &scratch.join(EVIDENCE_DIR),
        finding_dir,
        "evidence directory",
    )?;
    Ok(())
}

fn skip_entry(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound
        || error.kind() == io::ErrorKind::InvalidInput
        || matches!(
            error.raw_os_error(),
            Some(libc::ELOOP) | Some(libc::ENOTDIR) | Some(libc::ENOENT) | Some(libc::ENXIO)
        )
}

struct EvidenceFile {
    rel: String,
    stat: EntryStat,
}

/// Walk the opened evidence folder without following links, by relative path.
fn walk_evidence(dir: &Dir, prefix: &str, out: &mut Vec<EvidenceFile>) -> Result<(), PackageError> {
    let mut names = dir
        .names()
        .map_err(|e| PackageError::Failed(os_error_text(&e)))?;
    names.sort();
    for name in names {
        let name = name
            .into_string()
            .map_err(|_| PackageError::Failed("evidence filename is not UTF-8".to_string()))?;
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let child = dir.child(&name);
        match child {
            Ok(child) => walk_evidence(&child, &rel, out)?,
            Err(child_error) => match dir.file(&name) {
                Ok(file) => {
                    if rel.contains('\n') || rel.contains('\r') {
                        return Err(PackageError::Failed(format!(
                            "evidence filename contains newline or carriage return: {rel}"
                        )));
                    }
                    let meta = file
                        .metadata()
                        .map_err(|e| PackageError::Failed(os_error_text(&e)))?;
                    out.push(EvidenceFile {
                        rel,
                        stat: EntryStat::from_metadata(&meta),
                    });
                }
                Err(file_error) => {
                    if skip_entry(&child_error) && skip_entry(&file_error) {
                        continue;
                    }
                    return Err(PackageError::Failed(os_error_text(&file_error)));
                }
            },
        }
    }
    Ok(())
}

fn scan_evidence(evidence: &Dir) -> Result<Vec<EvidenceFile>, PackageError> {
    let mut files = Vec::new();
    walk_evidence(evidence, "", &mut files)?;
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(files)
}

fn digest_hex(hasher: Sha256) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for byte in hasher.finalize() {
        write!(&mut out, "{byte:02x}").unwrap();
    }
    out
}

struct FileEntry {
    rel: String,
    size: u64,
    crc: u32,
    sha256: String,
}

fn sums_for(entries: &[FileEntry]) -> String {
    let mut out = String::new();
    for entry in entries {
        out.push_str(&format!("{}  ./{}\n", entry.sha256, entry.rel));
    }
    out
}

fn hash_evidence(evidence: &Dir, files: &[EvidenceFile]) -> Result<Vec<FileEntry>, PackageError> {
    let mut entries = Vec::with_capacity(files.len());
    let mut buf = vec![0u8; READ_BUFFER];
    for file_entry in files {
        let rel = &file_entry.rel;
        let segments: Vec<&str> = rel.split('/').collect();
        let mut file = evidence
            .open_rel(&segments)
            .map_err(|e| PackageError::Failed(os_error_text(&e)))?;
        let mut crc = 0u32;
        let mut hasher = Sha256::new();
        let mut size = 0u64;
        loop {
            let n = file
                .read(&mut buf)
                .map_err(|e| PackageError::Failed(os_error_text(&e)))?;
            if n == 0 {
                break;
            }
            crc = crc32_update(crc, &buf[..n]);
            hasher.update(&buf[..n]);
            size += n as u64;
        }
        entries.push(FileEntry {
            rel: rel.clone(),
            size,
            crc,
            sha256: digest_hex(hasher),
        });
    }
    Ok(entries)
}

fn sums_len_for(rel_len: u64) -> u64 {
    69 + rel_len
}

fn planned_zip_bytes(files: &[(String, u64)], sums_len: u64) -> Result<u64, PackageError> {
    let count = files.len() + 1;
    if count > u16::MAX as usize {
        return Err(PackageError::Failed(
            "evidence zip: too many entries".to_string(),
        ));
    }
    let mut total: u64 = 22;
    let mut add = |name: &str, size: u64| -> Result<(), PackageError> {
        let name_len = u16::try_from(name.len()).map_err(|_| {
            PackageError::Failed(format!("evidence zip: entry name too long: {name}"))
        })?;
        if size > u32::MAX as u64 {
            return Err(PackageError::Failed(format!(
                "evidence zip: entry too large: {name}"
            )));
        }
        total = total
            .checked_add(30 + name_len as u64 + size)
            .and_then(|v| v.checked_add(46 + name_len as u64))
            .ok_or_else(|| PackageError::Failed("evidence zip: archive too large".to_string()))?;
        Ok(())
    };
    add(SUMS_NAME, sums_len)?;
    for (rel, size) in files {
        add(&format!("evidence/{rel}"), *size)?;
    }
    Ok(total)
}

fn check_zip_limit(bytes: u64, limit: Option<u64>) -> Result<(), PackageError> {
    match limit {
        Some(limit) if bytes > limit => Err(PackageError::TooLarge { bytes, limit }),
        _ => Ok(()),
    }
}

trait ZipSink {
    fn put(&mut self, data: &[u8]) -> Result<(), PackageError>;
}

struct FileSink<'a, W: Write> {
    out: &'a mut W,
    written: u64,
    limit: Option<u64>,
    hasher: Sha256,
}

impl<W: Write> FileSink<'_, W> {
    fn finish(self) -> (u64, String) {
        (self.written, digest_hex(self.hasher))
    }
}

impl<W: Write> ZipSink for FileSink<'_, W> {
    fn put(&mut self, data: &[u8]) -> Result<(), PackageError> {
        let next = self.written.saturating_add(data.len() as u64);
        if let Some(limit) = self.limit {
            if next > limit {
                return Err(PackageError::TooLarge { bytes: next, limit });
            }
        }
        self.out
            .write_all(data)
            .map_err(|e| PackageError::Failed(os_error_text(&e)))?;
        self.hasher.update(data);
        self.written = next;
        Ok(())
    }
}

struct DigestSink {
    hasher: Sha256,
    written: u64,
}

impl DigestSink {
    fn new() -> DigestSink {
        DigestSink {
            hasher: Sha256::new(),
            written: 0,
        }
    }

    fn finish(self) -> (u64, String) {
        (self.written, digest_hex(self.hasher))
    }
}

impl ZipSink for DigestSink {
    fn put(&mut self, data: &[u8]) -> Result<(), PackageError> {
        self.hasher.update(data);
        self.written += data.len() as u64;
        Ok(())
    }
}

fn write_zip_to_sink<S: ZipSink>(
    sink: &mut S,
    evidence: &Dir,
    entries: &[FileEntry],
) -> Result<(), PackageError> {
    let count = entries.len() + 1;
    if count > u16::MAX as usize {
        return Err(PackageError::Failed(
            "evidence zip: too many entries".to_string(),
        ));
    }
    let sums = sums_for(entries);
    let sums_crc = crc32(sums.as_bytes());
    let sums_size = u32::try_from(sums.len())
        .map_err(|_| PackageError::Failed(format!("evidence zip: entry too large: {SUMS_NAME}")))?;
    let mut offset: u64 = 0;
    let mut central: Vec<(String, u32, u32, u32)> = Vec::new();
    let mut write_data_entry =
        |sink: &mut S, name: &str, crc: u32, size: u32, data: &[u8]| -> Result<(), PackageError> {
            let start = u32::try_from(offset)
                .map_err(|_| PackageError::Failed("evidence zip: archive too large".to_string()))?;
            let header = local_header(name, crc, size).map_err(PackageError::Failed)?;
            let header_len = header.len() as u64;
            sink.put(&header)?;
            sink.put(data)?;
            offset = offset
                .checked_add(header_len)
                .and_then(|v| v.checked_add(data.len() as u64))
                .ok_or_else(|| {
                    PackageError::Failed("evidence zip: archive too large".to_string())
                })?;
            central.push((name.to_string(), crc, size, start));
            Ok(())
        };
    write_data_entry(sink, SUMS_NAME, sums_crc, sums_size, sums.as_bytes())?;
    let mut buf = vec![0u8; READ_BUFFER];
    for entry in entries {
        let name = format!("evidence/{}", entry.rel);
        let size = u32::try_from(entry.size)
            .map_err(|_| PackageError::Failed(format!("evidence zip: entry too large: {name}")))?;
        let start = u32::try_from(offset)
            .map_err(|_| PackageError::Failed("evidence zip: archive too large".to_string()))?;
        let header = local_header(&name, entry.crc, size).map_err(PackageError::Failed)?;
        let header_len = header.len() as u64;
        sink.put(&header)?;
        offset = offset
            .checked_add(header_len)
            .ok_or_else(|| PackageError::Failed("evidence zip: archive too large".to_string()))?;
        let segments: Vec<&str> = entry.rel.split('/').collect();
        let mut file = evidence
            .open_rel(&segments)
            .map_err(|e| PackageError::Failed(os_error_text(&e)))?;
        let mut crc = 0u32;
        let mut written = 0u64;
        loop {
            let n = file
                .read(&mut buf)
                .map_err(|e| PackageError::Failed(os_error_text(&e)))?;
            if n == 0 {
                break;
            }
            sink.put(&buf[..n])?;
            crc = crc32_update(crc, &buf[..n]);
            written += n as u64;
            offset = offset.checked_add(n as u64).ok_or_else(|| {
                PackageError::Failed("evidence zip: archive too large".to_string())
            })?;
        }
        if written != entry.size || crc != entry.crc {
            return Err(PackageError::Failed(format!(
                "evidence file changed while packaging: {}",
                entry.rel
            )));
        }
        central.push((name, entry.crc, size, start));
    }
    let central_start = u32::try_from(offset)
        .map_err(|_| PackageError::Failed("evidence zip: archive too large".to_string()))?;
    for (name, crc, size, start) in &central {
        let header = central_header(name, *crc, *size, *start).map_err(PackageError::Failed)?;
        offset = offset
            .checked_add(header.len() as u64)
            .ok_or_else(|| PackageError::Failed("evidence zip: archive too large".to_string()))?;
        sink.put(&header)?;
    }
    let central_size = u32::try_from(offset - central_start as u64)
        .map_err(|_| PackageError::Failed("evidence zip: archive too large".to_string()))?;
    let end = end_header(count as u16, central_size, central_start);
    sink.put(&end)?;
    Ok(())
}

/// Build and write the evidence zip and its checksum, under the record lock.
/// `refuse_links` refuses a zip or `.sha256` that is a link; `limit` caps the
/// zip in bytes. Nothing is committed.
pub fn package_evidence(
    store: &Store,
    finding_dir: &Path,
    refuse_links: bool,
    limit: Option<u64>,
) -> Result<PackagedEvidence, PackageError> {
    let layout = layout_of(finding_dir.to_path_buf());
    // A client may be uploading the evidence, or an older package.
    let _lock = lock_record(store, &layout.finding_dir).map_err(PackageError::Locked)?;
    let dirs = open_evidence(&layout.finding_dir)?;
    let (zip_name, sidecar_name, relative) = zip_names(finding_dir);
    if refuse_links {
        for (name, path) in [
            (&zip_name, &layout.zip_path),
            (&sidecar_name, &layout.sidecar_path),
        ] {
            let linked = dirs
                .scratch
                .is_symlink(name)
                .map_err(|e| PackageError::Failed(os_error_text(&e)))?;
            if linked {
                return Err(PackageError::Symlink(format!(
                    "a link is in the way of the evidence package: {}",
                    path.display()
                )));
            }
        }
    }
    run_test_hook();
    let files = scan_evidence(&dirs.evidence)?;
    let planned_sums = files.iter().fold(0u64, |total, file| {
        total.saturating_add(sums_len_for(file.rel.len() as u64))
    });
    let sizes: Vec<(String, u64)> = files
        .iter()
        .map(|file| (file.rel.clone(), file.stat.size))
        .collect();
    let planned = planned_zip_bytes(&sizes, planned_sums)?;
    check_zip_limit(planned, limit)?;
    let entries = hash_evidence(&dirs.evidence, &files)?;
    let sizes: Vec<(String, u64)> = entries
        .iter()
        .map(|entry| (entry.rel.clone(), entry.size))
        .collect();
    let sums_len = entries.iter().fold(0u64, |total, entry| {
        total.saturating_add(sums_len_for(entry.rel.len() as u64))
    });
    check_zip_limit(planned_zip_bytes(&sizes, sums_len)?, limit)?;
    let mut temp = dirs
        .scratch
        .temp()
        .map_err(|e| PackageError::Failed(os_error_text(&e)))?;
    let (size, sha256) = {
        let mut sink = FileSink {
            out: &mut temp,
            written: 0,
            limit,
            hasher: Sha256::new(),
        };
        write_zip_to_sink(&mut sink, &dirs.evidence, &entries)?;
        sink.finish()
    };
    temp.persist(Path::new(&zip_name))
        .map_err(|e| PackageError::Failed(os_error_text(&e)))?;
    let sidecar = format!("{}  {}\n", sha256, layout.zip_path.display());
    let mut side_temp = dirs
        .scratch
        .temp()
        .map_err(|e| PackageError::Failed(os_error_text(&e)))?;
    side_temp
        .write_all(sidecar.as_bytes())
        .map_err(|e| PackageError::Failed(os_error_text(&e)))?;
    side_temp
        .persist(Path::new(&sidecar_name))
        .map_err(|e| PackageError::Failed(os_error_text(&e)))?;
    Ok(PackagedEvidence {
        path: relative,
        size: size as usize,
        sha256,
        sidecar,
    })
}

pub fn cmd_evidence_package(store: &Store, reference: &str) -> Res<i32> {
    let layout = evidence_layout(store, reference)?;
    let packaged =
        package_evidence(store, &layout.finding_dir, false, None).map_err(|e| e.to_string())?;
    println!("{}bytes: {}", packaged.sidecar, packaged.size);
    Ok(0)
}

fn sidecar_hash(bytes: &[u8]) -> Option<String> {
    String::from_utf8_lossy(bytes)
        .split_whitespace()
        .next()
        .map(str::to_string)
}

fn zip_stale(
    dirs: &EvidenceDirs,
    zip_name: &str,
    sidecar_name: &str,
) -> Result<bool, PackageError> {
    let mut zip = match dirs.scratch.file(zip_name) {
        Ok(file) => file,
        Err(_) => return Ok(true),
    };
    let mut sidecar = match dirs.scratch.file(sidecar_name) {
        Ok(file) => file,
        Err(_) => return Ok(true),
    };
    let mut sidecar_bytes = Vec::new();
    (&mut sidecar)
        .take(4096)
        .read_to_end(&mut sidecar_bytes)
        .map_err(|e| PackageError::Failed(os_error_text(&e)))?;
    let Some(recorded) = sidecar_hash(&sidecar_bytes) else {
        return Ok(true);
    };
    let (zip_size, zip_hash) =
        sha256_reader_hex(&mut zip).map_err(|e| PackageError::Failed(os_error_text(&e)))?;
    if zip_hash != recorded {
        return Ok(true);
    }
    let files = scan_evidence(&dirs.evidence)?;
    let entries = hash_evidence(&dirs.evidence, &files)?;
    let mut sink = DigestSink::new();
    write_zip_to_sink(&mut sink, &dirs.evidence, &entries)?;
    let (expected_size, expected_hash) = sink.finish();
    Ok(expected_size != zip_size || expected_hash != zip_hash)
}

const CACHE_QUIET_SECS: u64 = 2;

fn append_name(out: &mut Vec<u8>, name: &str) {
    out.extend_from_slice(&(name.len() as u64).to_le_bytes());
    out.extend_from_slice(name.as_bytes());
}

fn append_stat(out: &mut Vec<u8>, stat: &EntryStat) {
    out.extend_from_slice(&stat.dev.to_le_bytes());
    out.extend_from_slice(&stat.ino.to_le_bytes());
    out.extend_from_slice(&stat.size.to_le_bytes());
    out.extend_from_slice(&stat.mtime.to_le_bytes());
    out.extend_from_slice(&stat.mtime_nsec.to_le_bytes());
    out.extend_from_slice(&stat.ctime.to_le_bytes());
    out.extend_from_slice(&stat.ctime_nsec.to_le_bytes());
    out.extend_from_slice(&stat.mode.to_le_bytes());
}

fn stat_is_recent(stat: &EntryStat, now: SystemTime) -> bool {
    [(stat.mtime, stat.mtime_nsec), (stat.ctime, stat.ctime_nsec)]
        .into_iter()
        .any(|(seconds, nanos)| {
            if seconds < 0 || nanos < 0 {
                return true;
            }
            let when = SystemTime::UNIX_EPOCH
                + Duration::new(seconds as u64, u32::try_from(nanos).unwrap_or(0));
            match now.duration_since(when) {
                Ok(age) => age < Duration::from_secs(CACHE_QUIET_SECS),
                Err(_) => true,
            }
        })
}

fn now() -> SystemTime {
    #[cfg(test)]
    {
        if let Some(now) = TEST_NOW.with(|slot| *slot.borrow()) {
            return now;
        }
    }
    SystemTime::now()
}

#[cfg(test)]
thread_local! {
    static TEST_NOW: std::cell::RefCell<Option<SystemTime>> =
        const { std::cell::RefCell::new(None) };
}

/// Fixes the clock for stamp tests on this thread; `None` restores the real one.
#[cfg(test)]
fn set_test_now(time: Option<SystemTime>) {
    TEST_NOW.with(|slot| *slot.borrow_mut() = time);
}

/// The stat stamp of a finding's evidence, zip and checksum, taken through the
/// no-follow folder handles and the same evidence walker as the full compare.
/// `None` without an evidence folder inside the finding.
pub fn evidence_zip_stamp(finding_dir: &Path) -> Option<EvidenceZipStamp> {
    let dirs = open_evidence(finding_dir).ok()?;
    let (zip_name, sidecar_name, relative) = zip_names(finding_dir);
    let taken = now();
    let mut bytes = Vec::new();
    let mut cacheable = true;
    append_name(&mut bytes, "evidence");
    match scan_evidence(&dirs.evidence) {
        Ok(files) => {
            bytes.extend_from_slice(&(files.len() as u64).to_le_bytes());
            for file in &files {
                append_name(&mut bytes, &file.rel);
                append_stat(&mut bytes, &file.stat);
                if stat_is_recent(&file.stat, taken) {
                    cacheable = false;
                }
            }
        }
        Err(_) => {
            bytes.extend_from_slice(b"error");
            cacheable = false;
        }
    }
    for (label, name) in [("zip", &zip_name), ("sidecar", &sidecar_name)] {
        append_name(&mut bytes, label);
        append_name(&mut bytes, name);
        match dirs.scratch.entry_stat(name) {
            Ok(Some(stat)) => {
                bytes.push(1);
                append_stat(&mut bytes, &stat);
                if stat_is_recent(&stat, taken) {
                    cacheable = false;
                }
            }
            Ok(None) => bytes.push(0),
            Err(_) => {
                bytes.push(2);
                cacheable = false;
            }
        }
    }
    Some(EvidenceZipStamp {
        path: relative,
        fingerprint: EvidenceZipFingerprint(bytes),
        cacheable,
    })
}

/// The evidence zip of a finding folder as the page lists it: `None` without
/// an evidence folder inside the finding. `stale` is true when the zip or its
/// checksum is missing, is a link, or differs from what packaging writes now.
pub fn evidence_zip_status(finding_dir: &Path) -> Option<EvidenceZipStatus> {
    let dirs = open_evidence(finding_dir).ok()?;
    let (zip_name, sidecar_name, relative) = zip_names(finding_dir);
    run_test_hook();
    let stale = zip_stale(&dirs, &zip_name, &sidecar_name).unwrap_or(true);
    Some(EvidenceZipStatus {
        path: relative,
        stale,
    })
}

pub fn cmd_evidence_check(store: &Store, reference: &str) -> Res<i32> {
    let layout = evidence_layout(store, reference)?;
    require_inside_finding(&layout.finding_dir)?;
    if !layout.zip_path.is_file() {
        return zb_err(format!(
            "evidence zip not found: {}",
            layout.zip_path.display()
        ));
    }
    if !layout.sidecar_path.is_file() {
        return zb_err(format!(
            "evidence sidecar not found: {}",
            layout.sidecar_path.display()
        ));
    }
    let read = |path: &Path| {
        let rel = path.strip_prefix(&layout.finding_dir).ok();
        let rel = rel.and_then(Path::to_str).unwrap_or_default();
        read_within(&layout.finding_dir, rel)
            .map_err(|e| format!("{}: {}", path.display(), os_error_text(&e)))
    };
    let sidecar_bytes = read(&layout.sidecar_path)?;
    let Some(recorded_hash) = sidecar_hash(&sidecar_bytes) else {
        return zb_err(format!(
            "evidence sidecar invalid: {}",
            layout.sidecar_path.display()
        ));
    };
    let zip_bytes = read(&layout.zip_path)?;
    let actual_hash = sha256_hex(&zip_bytes);
    if actual_hash != recorded_hash {
        return zb_err(format!(
            "evidence zip hash mismatch: {} (sidecar {})",
            layout.zip_path.display(),
            layout.sidecar_path.display()
        ));
    }
    let entries = parse_zip_central(&zip_bytes, &layout.zip_path)?;
    if let Some(legacy) = entries.iter().find(|e| e.method != 0) {
        return zb_err(format!(
            "evidence zip entry {} uses unsupported method {} (stored bundles only); repackage with the MCP tool package_evidence for {}",
            legacy.name, legacy.method, reference
        ));
    }
    let Some(sums_entry) = entries.iter().find(|e| e.name == SUMS_NAME) else {
        return zb_err(format!(
            "evidence zip SHA256SUMS.txt entry missing: {}",
            layout.zip_path.display()
        ));
    };
    let sums_data = zip_entry_data(&zip_bytes, sums_entry, &layout.zip_path)?;
    if crc32(sums_data) != sums_entry.crc {
        return zb_err(format!(
            "evidence zip SHA256SUMS.txt crc mismatch: {}",
            layout.zip_path.display()
        ));
    }
    let dirs = open_evidence(&layout.finding_dir).map_err(|e| e.to_string())?;
    let files = scan_evidence(&dirs.evidence).map_err(|e| e.to_string())?;
    let expected_entries = hash_evidence(&dirs.evidence, &files).map_err(|e| e.to_string())?;
    let expected_sums = sums_for(&expected_entries);
    if sums_data != expected_sums.as_bytes() {
        return zb_err(format!(
            "evidence SHA256SUMS.txt mismatch: {} does not match evidence directory",
            layout.zip_path.display()
        ));
    }
    let mut sink = DigestSink::new();
    write_zip_to_sink(&mut sink, &dirs.evidence, &expected_entries).map_err(|e| e.to_string())?;
    let (expected_size, expected_hash) = sink.finish();
    if expected_size != zip_bytes.len() as u64 || expected_hash != actual_hash {
        return zb_err(format!(
            "evidence zip stale: {} does not match evidence directory",
            layout.zip_path.display()
        ));
    }
    println!(
        "OK: {} sha256:{} bytes:{}",
        layout.zip_path.display(),
        actual_hash,
        zip_bytes.len()
    );
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_known_vectors() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b"hello"), 0x3610_A686);
    }

    #[test]
    fn stored_zip_structure() {
        let zip = write_stored_zip(&[("a.txt".to_string(), b"hello".to_vec())]).unwrap();
        assert_eq!(&zip[0..4], b"PK\x03\x04");
        assert_eq!(&zip[zip.len() - 22..zip.len() - 18], b"PK\x05\x06");
        let path = Path::new("fixture.zip");
        let entries = parse_zip_central(&zip, path).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "a.txt");
        assert_eq!(entries[0].crc, 0x3610_A686);
        assert_eq!(zip_entry_data(&zip, &entries[0], path).unwrap(), b"hello");
    }

    /// A finding with one evidence file and an outside folder holding another.
    fn package_fixture(name: &str) -> (Store, PathBuf, PathBuf) {
        use crate::store::Store;
        let raw = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/evidence")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&raw);
        let finding = raw.join("findings/hackerone/acme/leak");
        let outside = raw.join("outside");
        std::fs::create_dir_all(finding.join(".scratch/evidence")).unwrap();
        std::fs::create_dir_all(outside.join("evidence")).unwrap();
        std::fs::write(finding.join(".scratch/evidence/inside.txt"), "inside\n").unwrap();
        std::fs::write(
            outside.join("evidence/inside.txt"),
            "OUTSIDE SECRET CONTENT",
        )
        .unwrap();
        let root = std::fs::canonicalize(&raw).unwrap();
        let store = Store::new(root.clone());
        let finding = root.join("findings/hackerone/acme/leak");
        let outside = root.join("outside");
        (store, finding, outside)
    }

    #[test]
    fn a_package_survives_scratch_being_swapped_for_a_link() {
        use std::os::unix::fs::symlink;
        let (store, finding, outside) = package_fixture("race-package");
        let (f, o) = (finding.clone(), outside.clone());
        set_test_hook(Box::new(move || {
            std::fs::rename(f.join(".scratch"), f.join(".scratch.real")).unwrap();
            symlink(&o, f.join(".scratch")).unwrap();
        }));

        let packaged = package_evidence(&store, &finding, false, None).expect("package");

        assert!(
            !outside.join("leak-evidence.zip").exists(),
            "wrote the zip outside the finding"
        );
        assert!(
            !outside.join("leak-evidence.zip.sha256").exists(),
            "wrote the checksum outside the finding"
        );
        let zip = std::fs::read(finding.join(".scratch.real/leak-evidence.zip")).unwrap();
        assert!(!String::from_utf8_lossy(&zip).contains("OUTSIDE SECRET CONTENT"));
        assert!(String::from_utf8_lossy(&zip).contains("inside.txt"));
        assert_eq!(packaged.size, zip.len());
    }

    #[test]
    fn a_zip_state_survives_scratch_being_swapped_for_a_link() {
        use std::os::unix::fs::symlink;
        let (store, finding, outside) = package_fixture("race-status");
        package_evidence(&store, &finding, false, None).unwrap();
        let (f, o) = (finding.clone(), outside.clone());
        set_test_hook(Box::new(move || {
            std::fs::rename(f.join(".scratch"), f.join(".scratch.real")).unwrap();
            symlink(&o, f.join(".scratch")).unwrap();
        }));

        let status = evidence_zip_status(&finding).expect("evidence zip status");

        assert_eq!(status.path, ".scratch/leak-evidence.zip");
        assert!(
            !status.stale,
            "read the swapped link instead of the opened folder"
        );
    }

    #[test]
    fn a_cli_zip_over_the_web_cap_is_not_stale() {
        let (store, finding, _outside) = package_fixture("over-cap");
        package_evidence(&store, &finding, false, None).unwrap();
        // The web route refuses to rebuild over a cap; the CLI-built zip
        // beside the evidence is still current.
        let over_cap = package_evidence(&store, &finding, false, Some(1));
        assert!(matches!(over_cap, Err(PackageError::TooLarge { .. })));

        let status = evidence_zip_status(&finding).expect("evidence zip status");

        assert_eq!(status.path, ".scratch/leak-evidence.zip");
        assert!(
            !status.stale,
            "a valid zip must not be stale just because of the web cap"
        );
    }

    #[test]
    fn the_stamp_changes_for_evidence_zip_and_sidecar_changes() {
        use std::time::Duration;
        use std::time::SystemTime;
        let (store, finding, _outside) = package_fixture("stamp");
        package_evidence(&store, &finding, false, None).unwrap();
        set_test_now(Some(
            SystemTime::UNIX_EPOCH + Duration::from_secs(4_000_000_000),
        ));

        let base = evidence_zip_stamp(&finding).expect("stamp");
        assert!(base.cacheable);
        let same = evidence_zip_stamp(&finding).expect("stamp");
        assert_eq!(base.fingerprint, same.fingerprint);
        assert_eq!(base.path, ".scratch/leak-evidence.zip");

        let evidence = finding.join(".scratch/evidence/inside.txt");
        std::fs::write(&evidence, "INSIDE\n").unwrap();
        let changed = evidence_zip_stamp(&finding).expect("stamp");
        assert_ne!(base.fingerprint, changed.fingerprint, "same size edit");
        assert!(changed.cacheable);

        let more = finding.join(".scratch/evidence/more.txt");
        std::fs::write(&more, "more\n").unwrap();
        let added = evidence_zip_stamp(&finding).expect("stamp");
        assert_ne!(changed.fingerprint, added.fingerprint, "added file");
        std::fs::remove_file(&more).unwrap();
        let removed = evidence_zip_stamp(&finding).expect("stamp");
        assert_ne!(added.fingerprint, removed.fingerprint, "removed file");
        assert_eq!(
            changed.fingerprint, removed.fingerprint,
            "back to the prior state"
        );

        let zip = finding.join(".scratch/leak-evidence.zip");
        let sidecar = finding.join(".scratch/leak-evidence.zip.sha256");
        std::fs::write(&zip, "not a zip").unwrap();
        let replaced_zip = evidence_zip_stamp(&finding).expect("stamp");
        assert_ne!(
            removed.fingerprint, replaced_zip.fingerprint,
            "replaced zip"
        );
        std::fs::write(&sidecar, "bad  path\n").unwrap();
        let replaced_sidecar = evidence_zip_stamp(&finding).expect("stamp");
        assert_ne!(
            replaced_zip.fingerprint, replaced_sidecar.fingerprint,
            "replaced sidecar"
        );

        set_test_now(Some(SystemTime::UNIX_EPOCH + Duration::from_secs(100)));
        assert!(
            !evidence_zip_stamp(&finding).expect("stamp").cacheable,
            "recent files must not be cached"
        );
        set_test_now(None);
    }
}

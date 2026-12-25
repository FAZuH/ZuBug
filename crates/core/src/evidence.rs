use std::path::{Path, PathBuf};

use crate::confined::{read_within, require_inside};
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

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = CRC32_TABLE[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

fn push_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn write_stored_zip(entries: &[(String, Vec<u8>)]) -> Res<Vec<u8>> {
    if entries.len() > u16::MAX as usize {
        return zb_err("evidence zip: too many entries");
    }
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<(String, u32, u32, u32)> = Vec::new();
    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let Ok(name_len) = u16::try_from(name_bytes.len()) else {
            return zb_err(format!("evidence zip: entry name too long: {}", name));
        };
        let Ok(size) = u32::try_from(data.len()) else {
            return zb_err(format!("evidence zip: entry too large: {}", name));
        };
        let offset =
            u32::try_from(out.len()).map_err(|_| "evidence zip: archive too large".to_string())?;
        let crc = crc32(data);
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
        out.extend_from_slice(data);
        central.push((name.clone(), crc, size, offset));
    }
    let central_start =
        u32::try_from(out.len()).map_err(|_| "evidence zip: archive too large".to_string())?;
    for (name, crc, size, offset) in &central {
        out.extend_from_slice(b"PK\x01\x02");
        push_u16(&mut out, ZIP_VERSION_MADE_BY);
        push_u16(&mut out, ZIP_VERSION_NEEDED);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0);
        push_u16(&mut out, DOS_DATE_1980);
        push_u32(&mut out, *crc);
        push_u32(&mut out, *size);
        push_u32(&mut out, *size);
        push_u16(&mut out, name.len() as u16);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0);
        push_u32(&mut out, ZIP_EXTERNAL_ATTRS);
        push_u32(&mut out, *offset);
        out.extend_from_slice(name.as_bytes());
    }
    let central_size = u32::try_from(out.len() - central_start as usize)
        .map_err(|_| "evidence zip: archive too large".to_string())?;
    out.extend_from_slice(b"PK\x05\x06");
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, entries.len() as u16);
    push_u16(&mut out, entries.len() as u16);
    push_u32(&mut out, central_size);
    push_u32(&mut out, central_start);
    push_u16(&mut out, 0);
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

fn evidence_layout(store: &Store, reference: &str) -> Res<EvidenceLayout> {
    let finding_dir = store.resolve_finding(reference)?;
    if !finding_dir.is_dir() {
        return zb_err(format!(
            "finding directory not found: {}",
            finding_dir.display()
        ));
    }
    let slug = finding_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let zip_path = finding_dir
        .join(".scratch")
        .join(format!("{}-evidence.zip", slug));
    let sidecar_path = PathBuf::from(format!("{}.sha256", zip_path.display()));
    Ok(EvidenceLayout {
        finding_dir,
        zip_path,
        sidecar_path,
    })
}

fn require_evidence_dir(finding_dir: &Path) -> Res<PathBuf> {
    let scratch = finding_dir.join(".scratch");
    let evidence = scratch.join("evidence");
    if !evidence.is_dir() {
        return zb_err(format!("no evidence directory: {}", evidence.display()));
    }
    require_inside_finding(finding_dir)?;
    Ok(evidence)
}

/// Links may lead neither the files read, nor the zip written beside them, out
/// of the finding.
fn require_inside_finding(finding_dir: &Path) -> Res<()> {
    let scratch = finding_dir.join(".scratch");
    require_inside(&scratch, finding_dir, "evidence directory")?;
    require_inside(&scratch.join("evidence"), finding_dir, "evidence directory")?;
    Ok(())
}

fn collect_evidence_files(evidence: &Path) -> Res<Vec<(String, PathBuf)>> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Res<()> {
        let mut entries = vec![];
        for entry in std::fs::read_dir(dir).map_err(|e| os_error_text(&e))? {
            entries.push(entry.map_err(|e| os_error_text(&e))?);
        }
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let ft = entry.file_type().map_err(|e| os_error_text(&e))?;
            if ft.is_dir() {
                // DirEntry::file_type does not follow symlinks, matching find -type f.
                walk(&path, out)?;
            } else if ft.is_file() {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut paths = vec![];
    walk(evidence, &mut paths)?;
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for path in paths {
        let rel = path
            .strip_prefix(evidence)
            .map_err(|_| format!("evidence file outside evidence dir: {}", path.display()))?;
        let rel_string = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        if rel_string.contains('\n') || rel_string.contains('\r') {
            return zb_err(format!(
                "evidence filename contains newline or carriage return: {}",
                rel_string
            ));
        }
        files.push((rel_string, path));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

fn evidence_entries(finding_dir: &Path) -> Res<Vec<(String, Vec<u8>)>> {
    let evidence = require_evidence_dir(finding_dir)?;
    let files = collect_evidence_files(&evidence)?;
    let mut sums = String::new();
    let mut payloads: Vec<(String, Vec<u8>)> = Vec::new();
    for (rel, path) in files {
        let data = std::fs::read(&path).map_err(|e| os_error_text(&e))?;
        sums.push_str(&format!("{}  ./{}\n", sha256_hex(&data), rel));
        payloads.push((rel, data));
    }
    let mut entries = vec![("SHA256SUMS.txt".to_string(), sums.into_bytes())];
    for (rel, data) in payloads {
        entries.push((format!("evidence/{}", rel), data));
    }
    Ok(entries)
}

fn build_zip_bytes(finding_dir: &Path) -> Res<Vec<u8>> {
    write_stored_zip(&evidence_entries(finding_dir)?)
}

pub fn cmd_evidence_package(store: &Store, reference: &str) -> Res<i32> {
    let layout = evidence_layout(store, reference)?;
    // A client may be uploading the evidence, or an older package.
    let _lock = lock_record(store, &layout.finding_dir)?;
    let bytes = build_zip_bytes(&layout.finding_dir)?;
    atomic_write_bytes(&layout.zip_path, &bytes)?;
    let sidecar = format!("{}  {}\n", sha256_hex(&bytes), layout.zip_path.display());
    atomic_write_bytes(&layout.sidecar_path, sidecar.as_bytes())?;
    print!("{}bytes: {}\n", sidecar, bytes.len());
    Ok(0)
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
    let sidecar_text = String::from_utf8_lossy(&read(&layout.sidecar_path)?).into_owned();
    let Some(recorded_hash) = sidecar_text.split_whitespace().next() else {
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
            "evidence zip entry {} uses unsupported method {} (stored bundles only); repackage with: zb evidence package {}",
            legacy.name, legacy.method, reference
        ));
    }
    let Some(sums_entry) = entries.iter().find(|e| e.name == "SHA256SUMS.txt") else {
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
    let expected_entries = evidence_entries(&layout.finding_dir)?;
    let expected_sums = &expected_entries[0].1;
    if sums_data != expected_sums.as_slice() {
        return zb_err(format!(
            "evidence SHA256SUMS.txt mismatch: {} does not match evidence directory",
            layout.zip_path.display()
        ));
    }
    let rebuilt = write_stored_zip(&expected_entries)?;
    if rebuilt != zip_bytes {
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
}

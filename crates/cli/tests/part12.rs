mod common;
use common::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

fn evidence_store(t: &T) -> PathBuf {
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/x",
        "--title",
        "Evidence bug",
    ]);
    let finding_dir = t.root.join("findings/hackerone/org-alpha/x");
    let evidence = finding_dir.join(".scratch/evidence");
    fs::create_dir_all(evidence.join("sub")).unwrap();
    t.write_text(&evidence.join("a.txt"), "hello");
    t.write_text(&evidence.join("sub/b.txt"), "world!");
    finding_dir
}

fn zip_path(finding_dir: &Path) -> PathBuf {
    finding_dir.join(".scratch/x-evidence.zip")
}

fn package(t: &T) -> (i32, String, String) {
    t.run(&["evidence", "package", "hackerone/org-alpha/x"])
}

fn check(t: &T) -> (i32, String, String) {
    t.run(&["evidence", "check", "hackerone/org-alpha/x"])
}

fn u16le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}
fn u32le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

struct CentralEntry {
    name: String,
    method: u16,
    crc: u32,
    compressed: u32,
    offset: u32,
}

fn parse_zip(data: &[u8]) -> Vec<CentralEntry> {
    // Find EOCD by scanning from the end.
    let mut eocd = None;
    for i in (0..=data.len().saturating_sub(22)).rev() {
        if &data[i..i + 4] == b"PK\x05\x06" {
            eocd = Some(i);
            break;
        }
    }
    let eocd = eocd.expect("EOCD present");
    let count = u16le(data, eocd + 10) as usize;
    let mut off = u32le(data, eocd + 16) as usize;
    let mut entries = vec![];
    for _ in 0..count {
        assert_eq!(&data[off..off + 4], b"PK\x01\x02", "central sig");
        let method = u16le(data, off + 10);
        let crc = u32le(data, off + 16);
        let compressed = u32le(data, off + 20);
        let name_len = u16le(data, off + 28) as usize;
        let extra_len = u16le(data, off + 30) as usize;
        let comment_len = u16le(data, off + 32) as usize;
        let offset = u32le(data, off + 42);
        let name = String::from_utf8_lossy(&data[off + 46..off + 46 + name_len]).into_owned();
        entries.push(CentralEntry {
            name,
            method,
            crc,
            compressed,
            offset,
        });
        off += 46 + name_len + extra_len + comment_len;
    }
    entries
}

fn entry_data<'a>(data: &'a [u8], entry: &CentralEntry) -> &'a [u8] {
    assert_eq!(
        &data[entry.offset as usize..entry.offset as usize + 4],
        b"PK\x03\x04"
    );
    let name_len = u16le(data, entry.offset as usize + 26) as usize;
    let extra_len = u16le(data, entry.offset as usize + 28) as usize;
    let start = entry.offset as usize + 30 + name_len + extra_len;
    &data[start..start + entry.compressed as usize]
}

#[test]
fn test_evidence_package_deterministic_across_mtimes() {
    let t = T::new();
    let finding_dir = evidence_store(&t);
    let (code, out, err) = package(&t);
    assert_eq!(code, 0, "{}", err);
    let zip = zip_path(&finding_dir);
    assert!(out.contains("bytes: "), "{}", out);
    let first = fs::read(&zip).unwrap();
    let sidecar = fs::read_to_string(format!("{}.sha256", zip.display())).unwrap();
    assert!(
        sidecar.starts_with(&format!("{}  ", sha256_hex(&first))),
        "{}",
        sidecar
    );
    // Change only mtimes; bytes must not move.
    let evidence = finding_dir.join(".scratch/evidence");
    for p in [evidence.join("a.txt"), evidence.join("sub/b.txt")] {
        fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(3600))
            .unwrap();
    }
    let (code, _out, err) = package(&t);
    assert_eq!(code, 0, "{}", err);
    let second = fs::read(&zip).unwrap();
    assert_eq!(first, second, "zip bytes identical across runs/mtimes");
}

#[test]
fn test_evidence_zip_crc_and_structure() {
    let t = T::new();
    let finding_dir = evidence_store(&t);
    let (code, _out, err) = package(&t);
    assert_eq!(code, 0, "{}", err);
    let data = fs::read(zip_path(&finding_dir)).unwrap();
    let entries = parse_zip(&data);
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        ["SHA256SUMS.txt", "evidence/a.txt", "evidence/sub/b.txt"]
    );
    for e in &entries {
        assert_eq!(e.method, 0, "stored entry {}", e.name);
    }
    let a = entries.iter().find(|e| e.name == "evidence/a.txt").unwrap();
    assert_eq!(a.crc, 0x3610_a686, "crc32 of \"hello\"");
    assert_eq!(entry_data(&data, a), b"hello");
    let sums = entries.iter().find(|e| e.name == "SHA256SUMS.txt").unwrap();
    let sums_text = String::from_utf8(entry_data(&data, sums).to_vec()).unwrap();
    let expect_line = format!("{}  ./a.txt\n", sha256_hex(b"hello"));
    assert!(sums_text.contains(&expect_line), "{}", sums_text);
    assert!(sums_text.contains("./sub/b.txt"), "{}", sums_text);
}

#[test]
fn test_evidence_zip_readable_by_python_zipfile() {
    let t = T::new();
    let finding_dir = evidence_store(&t);
    let (code, _out, err) = package(&t);
    assert_eq!(code, 0, "{}", err);
    let zip = zip_path(&finding_dir);
    let script = format!(
        "import zipfile,sys; z=zipfile.ZipFile(sys.argv[1]); print(z.namelist()); print(z.read('evidence/a.txt').decode()); print(z.testzip())"
    );
    let out = Command::new("python3")
        .args(["-c", &script, &zip.display().to_string()])
        .output();
    let Ok(out) = out else {
        eprintln!("skipping python3 zipfile validation (python3 unavailable); structural tests cover format");
        return;
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("evidence/a.txt"), "{}", stdout);
    assert!(stdout.contains("hello"), "{}", stdout);
    assert!(
        stdout.trim_end().ends_with("None"),
        "testzip clean: {}",
        stdout
    );
}

#[test]
fn test_evidence_check_passes_after_package() {
    let t = T::new();
    evidence_store(&t);
    assert_eq!(package(&t).0, 0);
    let (code, out, err) = check(&t);
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains("OK"), "{}", out);
}

#[test]
fn test_evidence_check_fails_on_tampered_evidence() {
    let t = T::new();
    let finding_dir = evidence_store(&t);
    assert_eq!(package(&t).0, 0);
    t.write_text(&finding_dir.join(".scratch/evidence/a.txt"), "tampered");
    let (code, _out, err) = check(&t);
    assert_ne!(code, 0, "tampered evidence must fail check");
    assert!(
        err.contains("SHA256SUMS") || err.contains("stale"),
        "{}",
        err
    );
}

#[test]
fn test_evidence_check_fails_on_stale_sidecar() {
    let t = T::new();
    let finding_dir = evidence_store(&t);
    assert_eq!(package(&t).0, 0);
    let zip = zip_path(&finding_dir);
    let sidecar = PathBuf::from(format!("{}.sha256", zip.display()));
    t.write_text(
        &sidecar,
        &format!("{}  {}\n", "0".repeat(64), zip.display()),
    );
    let (code, _out, err) = check(&t);
    assert_ne!(code, 0, "stale sidecar must fail check");
    assert!(err.contains("hash mismatch"), "{}", err);
}

#[test]
fn test_evidence_check_fails_when_sums_entry_missing() {
    let t = T::new();
    let finding_dir = evidence_store(&t);
    assert_eq!(package(&t).0, 0);
    let zip = zip_path(&finding_dir);
    let mut data = fs::read(&zip).unwrap();
    let needle = b"SHA256SUMS.txt";
    let mut replaced = 0;
    for i in 0..data.len() - needle.len() {
        if &data[i..i + needle.len()] == needle {
            data[i] = b'X';
            replaced += 1;
        }
    }
    assert!(replaced >= 2, "local+central names renamed: {}", replaced);
    fs::write(&zip, &data).unwrap();
    let sidecar = PathBuf::from(format!("{}.sha256", zip.display()));
    t.write_text(
        &sidecar,
        &format!("{}  {}\n", sha256_hex(&data), zip.display()),
    );
    let (code, _out, err) = check(&t);
    assert_ne!(code, 0, "missing SHA256SUMS entry must fail check");
    assert!(err.contains("SHA256SUMS.txt"), "{}", err);
}

#[test]
fn test_evidence_package_empty_dir_semantic_parity() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/x",
        "--title",
        "Empty",
    ]);
    let finding_dir = t.root.join("findings/hackerone/org-alpha/x");
    fs::create_dir_all(finding_dir.join(".scratch/evidence")).unwrap();
    let (code, _out, err) = package(&t);
    assert_eq!(code, 0, "script succeeds on empty dir: {}", err);
    let data = fs::read(zip_path(&finding_dir)).unwrap();
    let entries = parse_zip(&data);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "SHA256SUMS.txt");
    assert_eq!(entry_data(&data, &entries[0]).len(), 0);
    assert_eq!(check(&t).0, 0);
}

#[test]
fn test_evidence_package_missing_dir_errors() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/x",
        "--title",
        "NoEvidence",
    ]);
    let (code, _out, err) = package(&t);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("no evidence directory"), "{}", err);
}

#[test]
fn test_evidence_package_rejects_newline_filename() {
    let t = T::new();
    let finding_dir = evidence_store(&t);
    let evidence = finding_dir.join(".scratch/evidence");
    t.write_text(&evidence.join("bad\nname.txt"), "x");
    let (code, _out, err) = package(&t);
    assert_eq!(code, 1, "newline filename must fail closed: {}", err);
    assert!(err.contains("newline"), "{}", err);
    fs::remove_file(evidence.join("bad\nname.txt")).unwrap();
    t.write_text(&evidence.join("bad\rname.txt"), "x");
    let (code, _out, err) = package(&t);
    assert_eq!(code, 1, "CR filename must fail closed: {}", err);
    assert!(err.contains("newline"), "{}", err);
}

#[test]
fn test_evidence_check_legacy_deflate_zip_guidance() {
    let t = T::new();
    let finding_dir = evidence_store(&t);
    assert_eq!(package(&t).0, 0);
    let zip = zip_path(&finding_dir);
    let mut data = fs::read(&zip).unwrap();
    // Flip every entry method (local + central) 0 -> 8, simulating a legacy
    // deflate bundle from the old shell script, then refresh the sidecar so
    // the hash check passes and the method rejection is what fires.
    let mut offs = vec![];
    let mut i = 0;
    while i + 4 <= data.len() {
        if &data[i..i + 4] == b"PK\x03\x04" {
            offs.push(i + 8);
        } else if &data[i..i + 4] == b"PK\x01\x02" {
            offs.push(i + 10);
        }
        i += 1;
    }
    assert!(!offs.is_empty());
    for off in offs {
        assert_eq!(data[off], 0, "stored method byte at {}", off);
        data[off] = 8;
    }
    fs::write(&zip, &data).unwrap();
    let sidecar = PathBuf::from(format!("{}.sha256", zip.display()));
    t.write_text(
        &sidecar,
        &format!("{}  {}\n", sha256_hex(&data), zip.display()),
    );
    let (code, _out, err) = check(&t);
    assert_eq!(code, 1, "legacy deflate bundle must fail: {}", err);
    assert!(
        err.contains("repackage with the MCP tool package_evidence for hackerone/org-alpha/x"),
        "{}",
        err
    );
}

#[test]
fn test_evidence_check_missing_zip_fails() {
    let t = T::new();
    evidence_store(&t);
    let (code, _out, err) = check(&t);
    assert_ne!(code, 0);
    assert!(err.contains("evidence zip"), "{}", err);
}

//! The CLI flags that take a stage record as text, and `--in-finding`.

mod common;
use common::*;
use serde_json::json;
use std::fs;

fn finding(t: &T) {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/leak",
        "--title",
        "Token leak",
        "--asset",
        "api.acme.com",
    ]);
}

#[test]
fn a_block_is_a_file_or_text_but_not_both() {
    let t = T::new();
    finding(&t);
    for (args, message) in [
        (
            &[
                "poc",
                "set",
                "leak",
                "--sections-file",
                "s",
                "--sections-json",
                "{}",
            ][..],
            "--sections-file and --sections-json are mutually exclusive",
        ),
        (
            &[
                "poc",
                "set",
                "leak",
                "--checklist-file",
                "c",
                "--checklist-json",
                "[]",
            ],
            "--checklist-file and --checklist-json are mutually exclusive",
        ),
        (
            &[
                "video",
                "set",
                "leak",
                "--from-file",
                "v",
                "--script-json",
                "{}",
            ],
            "--from-file and --script-json are mutually exclusive",
        ),
        (
            &["poc", "set", "leak", "--sections-json", "{"],
            "invalid JSON in sections from --sections-json",
        ),
        (
            &["video", "set", "leak", "--script-json", "[1]"],
            "video block JSON must be an object",
        ),
    ] {
        let (code, _, err) = t.run(args);
        assert_eq!(code, 1, "{args:?}: {err}");
        assert!(err.contains(message), "{args:?}: {err}");
    }
}

/// Without the flag a relative path is still read from the current folder.
#[test]
fn in_finding_changes_where_a_relative_path_is_read() {
    let t = T::new();
    finding(&t);
    let dir = t.root.join("findings/hackerone/acme/leak");
    fs::create_dir_all(dir.join(".scratch")).unwrap();
    fs::write(dir.join(".scratch/run.txt"), "inside").unwrap();
    fs::write(t.tmp.join("here.txt"), "current folder").unwrap();

    t.zb_ok(&["finding", "attach", "leak", "here.txt"]);
    let (code, _, err) = t.run(&["finding", "attach", "leak", ".scratch/run.txt"]);
    assert_eq!(code, 1);
    assert!(err.contains("source file not found"), "{err}");

    t.zb_ok(&[
        "finding",
        "attach",
        "--in-finding",
        "leak",
        ".scratch/run.txt",
    ]);
    assert_eq!(
        fs::read(dir.join("attachments/run.txt")).unwrap(),
        b"inside"
    );
    let (code, _, err) = t.run(&["finding", "attach", "--in-finding", "leak", "here.txt"]);
    assert_eq!(code, 1);
    assert!(
        err.contains("not a file inside the finding folder"),
        "{err}"
    );
}

#[test]
fn a_poc_record_given_as_text_needs_no_file() {
    let t = T::new();
    finding(&t);
    let sections: serde_json::Map<String, serde_json::Value> = zb_core::stages::POC_SECTIONS
        .iter()
        .map(|(name, _)| (name.to_string(), json!("text")))
        .collect();
    let checklist: Vec<serde_json::Value> = (1..=7)
        .map(|n| json!({"n": n, "status": "pass", "evidence": "seen"}))
        .collect();
    t.zb_ok(&[
        "poc",
        "set",
        "leak",
        "--tier",
        "A",
        "--verdict",
        "PASS",
        "--version-digest",
        "acme 1.0",
        "--sections-json",
        &serde_json::Value::Object(sections).to_string(),
        "--checklist-json",
        &serde_json::Value::Array(checklist).to_string(),
    ]);
    assert!(t
        .root
        .join("findings/hackerone/acme/leak/.scratch/stages/30_POC.md")
        .is_file());
}

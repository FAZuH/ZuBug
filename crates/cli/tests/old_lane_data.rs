//! Data left by the removed lanes: `zb doctor` accepts it until it is
//! archived, and `scripts/archive-lane-data.py` moves it out of the store.

mod common;
use std::path::PathBuf;
use std::process::Command;

use common::*;
use serde_json::json;

fn script(name: &str) -> Command {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts")
        .join(name);
    let mut command = Command::new("python3");
    command
        .arg("-B")
        .arg(path)
        .env("CARGO_TARGET_TMPDIR", env!("CARGO_TARGET_TMPDIR"));
    command
}

fn run(command: &mut Command) -> String {
    let out = command
        .output()
        .expect("run python3 (required for this test)");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// What an old zb left behind: an expired claim, a lane log whose lines lack
/// the `event` key other event files need, and a presence row with lanes.
fn old_store(t: &T) {
    t.init();
    let lane = json!({"lane": "2026-12-20-madeup-web/video", "state": "claimed",
        "claim": {"agent": "a", "lease_until": "2026-12-20T00:00:00Z"}});
    t.write_json(
        &t.root.join("lanes/2026-12-20-madeup-web/video.json"),
        &lane,
    );
    t.write_text(
        &t.root.join("lanes/events.jsonl"),
        "{\"ts\": \"2026-12-20T00:00:00Z\", \"action\": \"claim\"}\n",
    );
    // A store from before schema 11 still has the old presence table.
    t.db()
        .execute_batch("CREATE TABLE IF NOT EXISTS agent_presence (agent TEXT PRIMARY KEY, data TEXT NOT NULL)")
        .unwrap();
    t.db()
        .execute(
            "INSERT INTO agent_presence (agent, data) VALUES ('a', ?1)",
            [
                json!({"agent": "a", "lanes": ["x/video"], "last_seen": "2026-12-20T00:00:00Z"})
                    .to_string(),
            ],
        )
        .unwrap();
}

#[test]
fn doctor_accepts_a_store_whose_lane_data_is_not_archived() {
    let t = T::new();
    old_store(&t);

    let (code, out, err) = t.run(&["doctor"]);

    assert_eq!(code, 0, "{}{}", out, err);
    assert!(!out.contains("lane"), "{}", out);
}

#[test]
fn the_archive_tool_empties_a_real_store() {
    let t = T::new();
    old_store(&t);
    let out_dir = t.tmp.join("archives");
    std::fs::create_dir_all(&out_dir).unwrap();

    run(script("archive-lane-data.py")
        .arg("--root")
        .arg(&t.root)
        .arg("--out")
        .arg(&out_dir)
        .arg("--apply")
        .env("GIT_CEILING_DIRECTORIES", &t.tmp));

    assert!(!t.root.join("lanes").exists());
    let data: String = t
        .db()
        .query_row("SELECT data FROM agent_presence", [], |row| row.get(0))
        .unwrap();
    assert!(!data.contains("lanes"), "{}", data);
    assert_eq!(std::fs::read_dir(&out_dir).unwrap().count(), 1);
    t.zb_ok(&["doctor"]);
}

#[test]
fn archive_tool_tests_pass() {
    run(&mut script("archive-lane-data-test.py"));
}

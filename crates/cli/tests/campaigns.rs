mod common;
use common::*;

const CAMPAIGN_TABLES: &[&str] = &[
    "campaign_budget_settings",
    "campaigns",
    "campaign_machine_joins",
    "campaign_machines",
    "campaign_sessions",
    "campaign_reported_findings",
    "campaign_stops",
    "campaign_slots",
];

#[test]
fn init_migrates_a_v4_store_with_existing_data_to_the_campaign_schema() {
    let t = T::new();
    t.init();
    t.program("example-platform/example-program", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "example-platform/example-program/idor-export",
        "--title",
        "Example export finding",
    ]);

    // Put the store back to the shipped v4 schema while keeping its rows.
    let conn = t.db();
    let drop_statements: String = CAMPAIGN_TABLES
        .iter()
        .map(|table| format!("DROP TABLE IF EXISTS {table};"))
        .collect::<Vec<_>>()
        .join("\n");
    conn.execute_batch(&format!(
        "{drop_statements}\nUPDATE schema_version SET version = 4;"
    ))
    .unwrap();
    drop(conn);

    t.zb_ok(&["init"]);

    let conn = t.db();
    let version: i64 = conn
        .query_row("SELECT version FROM schema_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, zb_core::store::SCHEMA_VERSION);

    for table in CAMPAIGN_TABLES {
        let present: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(present, 1, "migration created {table}");
    }
    let programs: i64 = conn
        .query_row("SELECT COUNT(*) FROM programs", [], |row| row.get(0))
        .unwrap();
    let findings: i64 = conn
        .query_row("SELECT COUNT(*) FROM findings", [], |row| row.get(0))
        .unwrap();
    assert_eq!(programs, 1, "existing program data survives migration");
    assert_eq!(findings, 1, "existing finding data survives migration");

    // The migrated tables accept campaign rows.
    conn.execute(
        "INSERT INTO campaign_budget_settings (id, data) VALUES (1, '{}')",
        [],
    )
    .unwrap();
}

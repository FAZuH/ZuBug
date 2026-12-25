mod files;

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tear_host::{
    expect_eq, parallel_round, serve_tests, Choice, Failure, Host, HostCtx, Hosts, Sent, Test,
    TestInfo, World,
};

static TRIAL_COUNTER: AtomicU64 = AtomicU64::new(0);

const ENV_SCRUB_EXACT: &[&str] = &[
    "TMPDIR",
    "DISCORD_NOTIFY_SECRETS_FILE",
    "ZB_BUGCROWD_TOKEN_FILE",
    "ZB_BUGCROWD_API_TOKEN",
    "ZB_AGENT_ID",
    "ZB_BINARY_PATH",
    "ZB_SKIP_MCP_CONNECT",
    "ZB_SKIP_DISCORD_SECRETS",
    "ZB_SKIP_WIKI_INIT",
    "FAZUH_AGENT_HOME",
];

fn scrub_path_env(cmd: &mut Command) {
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        let name = name.as_ref();
        if name.starts_with("ZUBUG_")
            || name.starts_with("XDG_")
            || ENV_SCRUB_EXACT.iter().any(|v| *v == name)
        {
            cmd.env_remove(&key);
        }
    }
    for name in ENV_SCRUB_EXACT {
        cmd.env_remove(name);
    }
}

fn isolate_zb_env(cmd: &mut Command, home: &Path) {
    scrub_path_env(cmd);
    cmd.env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("OPENCODE_CONFIG_DIR", home.join(".config/opencode"))
        .env("ZUBUG_DATA", "")
        .env("ZUBUG_CACHE", "")
        .env("USER", "tester")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null");
}

fn zb_binary() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("ZB_BINARY_PATH") {
        if !path.is_empty() {
            let candidate = PathBuf::from(&path);
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    let exe = std::env::current_exe().ok()?;
    if let Some(parent) = exe.parent() {
        let sibling = parent.join("zb");
        if sibling.exists() {
            return Some(sibling);
        }
    }
    for ancestor in exe.ancestors() {
        for candidate in [ancestor.join("target/debug/zb"), ancestor.join("debug/zb")] {
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors() {
            let candidate = ancestor.join("target/debug/zb");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

fn model_base() -> PathBuf {
    if let Ok(path) = std::env::var("ZB_TEAR_MODEL_DIR") {
        // Overrides the fixture root; default is target/zb-tests/tear-model.
        if !path.is_empty() {
            return PathBuf::from(path);
        }
    }
    if let Ok(path) = std::env::var("CARGO_TARGET_DIR") {
        if !path.is_empty() {
            let base = PathBuf::from(&path);
            let base = if base.is_absolute() {
                base
            } else {
                std::env::current_dir().unwrap_or_default().join(base)
            };
            return base.join("zb-tests/tear-model");
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors() {
            if ancestor
                .file_name()
                .map(|name| name == "target")
                .unwrap_or(false)
            {
                return ancestor.join("zb-tests/tear-model");
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors() {
            let target = ancestor.join("target");
            if target.is_dir() {
                return target.join("zb-tests/tear-model");
            }
        }
    }
    PathBuf::from("target/zb-tests/tear-model")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ZbAction {
    PlatformAdd,
    ProgramAdd,
    ProgramSetName {
        name: String,
    },
    LedgerAdd {
        target: String,
    },
    ProgramAddBravo,
    ProgramReady,
    FindingCreate {
        program: String,
        asset: Option<String>,
    },
    FindingSetAsset {
        asset: String,
    },
    HuntCreate {
        program: String,
        asset: Option<String>,
    },
    GateBoundFinding,
    GateBoundHunt,
    GateBoundCrossProgram,
    GateUnbound,
    GcSetupFinding,
    GcTerminateFinding,
    GcPlan,
    GcDedup,
    GcSweepDryRun,
    GcSweepBuild,
    GcSweepNoCategory,
    GcRegistryRoundtrip,
    LaneOpen,
    LaneClaim {
        agent: String,
    },
    LaneHeartbeat {
        nonce: String,
    },
    LaneExpire,
    LaneRelease {
        nonce: String,
    },
    LaneOpenParts,
    LaneClaimPart {
        index: i64,
        agent: String,
    },
    LaneReleasePart {
        index: i64,
        nonce: String,
        outcome: String,
    },
    LaneClaimParent,
    LaneOpenMedia,
    LaneMaterialize,
    LaneTamperStore,
    LaneRestoreStore,
    LaneEditAndSubmit,
    LaneTamperLocalAndSubmit,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZbReply {
    pub target: Option<String>,
    pub search_found: Option<bool>,
    pub gate_exit: Option<i64>,
    pub gate_expected_asset: Option<String>,
    pub gate_recorded_asset: Option<String>,
    pub bound_asset_present: Option<bool>,
    pub events_unchanged: Option<bool>,
    pub bravo_events_unchanged: Option<bool>,
    pub gc_plan_unchanged: Option<bool>,
    pub gc_dup_groups: Option<i64>,
    pub gc_dedup_reclaimed: Option<i64>,
    pub gc_second_reclaimed: Option<i64>,
    pub gc_inode_equal: Option<bool>,
    pub gc_bytes_preserved: Option<bool>,
    pub gc_build_exists: Option<bool>,
    pub gc_sentinel_exists: Option<bool>,
    pub gc_evidence_exists: Option<bool>,
    pub gc_refused: Option<bool>,
    pub gc_registry_entries: Option<i64>,
    pub gc_registry_hash_equal: Option<bool>,
    pub gc_registry_pinned_not_eligible: Option<bool>,
    pub gc_registry_head_updated: Option<bool>,
    pub lane_exists: Option<bool>,
    pub lane_claim_ok: Option<bool>,
    pub lane_attempt: Option<i64>,
    pub lane_nonce: Option<String>,
    pub lane_holder: Option<String>,
    pub lane_state: Option<String>,
    pub lane_fenced: Option<bool>,
    pub lane_claimed_by: Option<bool>,
    pub lane_event_claims: Option<i64>,
    pub lane_event_expires: Option<i64>,
    pub lane_part_state: Option<String>,
    pub lane_parent_state: Option<String>,
    pub lane_parent_parts_done: Option<i64>,
    pub lane_parent_parts_total: Option<i64>,
    pub lane_refused: Option<bool>,
    pub lane_refusal_hash: Option<bool>,
    pub lane_work_content: Option<String>,
    pub lane_store_content: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZbSnap {
    pub doctor_errors: usize,
    pub program_name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ZbState {
    pub platform_added: bool,
    pub program_added: bool,
    pub ledger_count: u32,
    pub set_count: u32,
    pub last_name: Option<String>,
}

pub struct ZbApp {
    zb: PathBuf,
    root: PathBuf,
    trial: PathBuf,
    home: PathBuf,
    doctor_errors: usize,
    program_name: Option<String>,
}

impl ZbApp {
    fn run(&self, args: &[&str]) -> Result<std::process::Output, Failure> {
        let mut cmd = Command::new(&self.zb);
        cmd.arg("--root").arg(&self.root).args(args);
        isolate_zb_env(&mut cmd, &self.home);
        cmd.current_dir(&self.trial)
            .output()
            .map_err(|e| {
                Failure::assert(
                    "zb-run",
                    format!("failed to run {} {:?}: {e}", self.zb.display(), args),
                )
            })
    }

    fn run_ok(&self, name: &str, args: &[&str]) -> Result<String, Failure> {
        let out = self.run(args)?;
        if !out.status.success() {
            return Err(Failure::assert(
                name.to_owned(),
                format!(
                    "zb {:?} exited {}: {}",
                    args,
                    out.status,
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn refresh(&mut self) -> Result<(), Failure> {
        let text = self.run_ok("doctor", &["doctor", "--json"])?;
        let value: Value = serde_json::from_str(&text).map_err(|e| {
            Failure::assert("doctor-json", format!("doctor --json is not JSON: {e}"))
        })?;
        self.doctor_errors = value
            .get("errors")
            .and_then(|errors| errors.as_array())
            .map(|errors| errors.len())
            .unwrap_or(usize::MAX);
        let program_path = self.root.join("programs/hackerone/acme/program.json");
        self.program_name = read_record(&program_path).and_then(|value| {
            value
                .get("name")
                .and_then(|name| name.as_str())
                .map(str::to_owned)
        });
        Ok(())
    }
}

pub struct ZbHost;

impl Host for ZbHost {
    type App = ZbApp;
    type Action = ZbAction;
    type Reply = ZbReply;
    type Snap = ZbSnap;

    fn open(&self, ctx: &HostCtx) -> Result<ZbApp, Failure> {
        let zb = zb_binary().ok_or_else(|| {
            Failure::assert(
                "zb-binary",
                "zb binary not found (build zb first or set ZB_BINARY_PATH)",
            )
        })?;
        let n = TRIAL_COUNTER.fetch_add(1, Ordering::SeqCst);
        let trial = model_base().join(format!("{}-{}-{}", ctx.seed, std::process::id(), n));
        let home = trial.join("home");
        let root = trial.join("store");
        std::fs::create_dir_all(&home).map_err(|e| {
            Failure::assert("open", format!("cannot create {}: {e}", home.display()))
        })?;
        let mut app = ZbApp {
            zb,
            root,
            trial,
            home,
            doctor_errors: 0,
            program_name: None,
        };
        app.run_ok("zb-init", &["init"])?;
        app.refresh()?;
        Ok(app)
    }

    fn act(&self, app: &mut ZbApp, action: ZbAction, _ctx: &HostCtx) -> Result<ZbReply, Failure> {
        match &action {
            ZbAction::PlatformAdd => {
                app.run_ok(
                    "platform-add",
                    &["platform", "add", "hackerone", "--name", "HackerOne"],
                )?;
            }
            ZbAction::ProgramAdd => {
                app.run_ok(
                    "program-add",
                    &["program", "add", "hackerone/acme", "--name", "Acme"],
                )?;
            }
            ZbAction::ProgramSetName { name } => {
                let kv = format!("name={name}");
                app.run_ok(
                    "program-set",
                    &["program", "set", "acme", &kv, "gate.state=pass"],
                )?;
            }
            ZbAction::LedgerAdd { target } => {
                app.run_ok(
                    "ledger-add",
                    &[
                        "ledger",
                        "add",
                        "--target",
                        target,
                        "--verdict",
                        "provisional",
                    ],
                )?;
                let text = app.run_ok("ledger-search", &["ledger", "search", target, "--json"])?;
                let parsed: Value = serde_json::from_str(&text).map_err(|e| {
                    Failure::assert(
                        "ledger-search-json",
                        format!("ledger search --json is not JSON: {e}"),
                    )
                })?;
                let found = parsed
                    .as_array()
                    .map(|entries| {
                        entries.iter().any(|entry| {
                            entry.get("target").and_then(|t| t.as_str()) == Some(target.as_str())
                        })
                    })
                    .unwrap_or(false);
                app.refresh()?;
                return Ok(ZbReply {
                    target: Some(target.clone()),
                    search_found: Some(found),
                    ..Default::default()
                });
            }
            ZbAction::ProgramAddBravo
            | ZbAction::ProgramReady
            | ZbAction::FindingCreate { .. }
            | ZbAction::FindingSetAsset { .. }
            | ZbAction::HuntCreate { .. }
            | ZbAction::GateBoundFinding
            | ZbAction::GateBoundHunt
            | ZbAction::GateBoundCrossProgram
            | ZbAction::GateUnbound
            | ZbAction::GcSetupFinding
            | ZbAction::GcTerminateFinding
            | ZbAction::GcPlan
            | ZbAction::GcDedup
            | ZbAction::GcSweepDryRun
            | ZbAction::GcSweepBuild
            | ZbAction::GcSweepNoCategory
            | ZbAction::GcRegistryRoundtrip
            | ZbAction::LaneOpen
            | ZbAction::LaneClaim { .. }
            | ZbAction::LaneHeartbeat { .. }
            | ZbAction::LaneExpire
            | ZbAction::LaneRelease { .. }
            | ZbAction::LaneOpenParts
            | ZbAction::LaneClaimPart { .. }
            | ZbAction::LaneReleasePart { .. }
            | ZbAction::LaneClaimParent
            | ZbAction::LaneOpenMedia
            | ZbAction::LaneMaterialize
            | ZbAction::LaneTamperStore
            | ZbAction::LaneRestoreStore
            | ZbAction::LaneEditAndSubmit
            | ZbAction::LaneTamperLocalAndSubmit => {
                let reply = apply_action(&app.zb, &app.root, &app.home, &app.trial, &action)?;
                app.refresh()?;
                return Ok(reply);
            }
        }
        app.refresh()?;
        Ok(ZbReply::default())
    }

    fn observe(&self, app: &ZbApp, _ctx: &HostCtx) -> Option<ZbSnap> {
        Some(ZbSnap {
            doctor_errors: app.doctor_errors,
            program_name: app.program_name.clone(),
        })
    }

    fn close(&self, app: ZbApp, _ctx: &HostCtx) {
        let _ = std::fs::remove_dir_all(&app.trial);
    }
}

pub struct ZbTest;

impl Test for ZbTest {
    type State = ZbState;
    type Action = ZbAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "zb-program-ledger".to_owned(),
            description: Some(
                "Platform, program and ledger sequences against the real zb binary".to_owned(),
            ),
            max_steps: Some(10),
            bug: None,
            services: None,
            hosts: vec!["zb".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("zb", ZbHost)
    }

    fn state(&self) -> ZbState {
        ZbState::default()
    }

    fn choices(&self, w: &World<'_, ZbState>) -> Vec<Choice<ZbAction>> {
        if !w.state.platform_added {
            return vec![Choice::exact(ZbAction::PlatformAdd)];
        }
        if !w.state.program_added {
            return vec![Choice::exact(ZbAction::ProgramAdd)];
        }
        vec![
            Choice::exact(ZbAction::ProgramSetName {
                name: format!("Acme{}", w.state.set_count + 1),
            }),
            Choice::exact(ZbAction::LedgerAdd {
                target: format!("acme/api{}", w.state.ledger_count + 1),
            })
            .weight(2),
        ]
    }

    fn act(&self, w: &mut World<'_, ZbState>, action: ZbAction) -> Result<(), Failure> {
        match &action {
            ZbAction::PlatformAdd => w.state.platform_added = true,
            ZbAction::ProgramAdd => w.state.program_added = true,
            ZbAction::ProgramSetName { name } => {
                w.state.set_count += 1;
                w.state.last_name = Some(name.clone());
            }
            ZbAction::LedgerAdd { .. } => w.state.ledger_count += 1,
            _ => {}
        }
        w.send("zb", action);
        Ok(())
    }

    fn reply(&self, _w: &mut World<'_, ZbState>, sent: &Sent, reply: Value) -> Result<(), Failure> {
        let action: ZbAction = serde_json::from_value(sent.action.clone()).map_err(|e| {
            Failure::assert(
                "reply-decode",
                format!("sent action is not a ZbAction: {e}"),
            )
        })?;
        if let ZbAction::LedgerAdd { target } = action {
            let parsed: ZbReply = serde_json::from_value(reply).map_err(|e| {
                Failure::assert(
                    "ledger-search-finds-added",
                    format!("ledger reply is not a ZbReply: {e}"),
                )
            })?;
            expect_eq!("ledger-search-finds-added", parsed.search_found, Some(true));
            expect_eq!(
                "ledger-search-finds-added",
                parsed.target.as_deref(),
                Some(target.as_str())
            );
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, ZbState>) -> Result<(), Failure> {
        let app = w.app::<ZbApp>("zb");
        expect_eq!("doctor-clean", app.doctor_errors, 0);
        if let Some(expected) = &w.state.last_name {
            expect_eq!(
                "program-set-visible",
                app.program_name.clone(),
                Some(expected.clone())
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZbConcurrentSnap {
    pub doctor_errors: usize,
    pub ledger_count: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ZbConcurrentState {
    pub platform_added: bool,
    pub program_added: bool,
    pub ledger_count: u32,
}

pub struct ZbConcurrentApp {
    zb: PathBuf,
    root: PathBuf,
    trial: PathBuf,
    home: PathBuf,
    doctor_errors: usize,
    ledger_count: usize,
}

impl ZbConcurrentApp {
    fn run_ok(&self, name: &str, args: &[&str]) -> Result<String, Failure> {
        let mut cmd = Command::new(&self.zb);
        cmd.arg("--root").arg(&self.root).args(args);
        isolate_zb_env(&mut cmd, &self.home);
        let out = cmd
            .current_dir(&self.trial)
            .output()
            .map_err(|e| {
                Failure::assert(
                    "zb-run",
                    format!("failed to run {} {:?}: {e}", self.zb.display(), args),
                )
            })?;
        if !out.status.success() {
            return Err(Failure::assert(
                name.to_owned(),
                format!(
                    "zb {:?} exited {}: {}",
                    args,
                    out.status,
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn refresh(&mut self) -> Result<(), Failure> {
        let text = self.run_ok("doctor", &["doctor", "--json"])?;
        let value: Value = serde_json::from_str(&text).map_err(|e| {
            Failure::assert("doctor-json", format!("doctor --json is not JSON: {e}"))
        })?;
        self.doctor_errors = value
            .get("errors")
            .and_then(|errors| errors.as_array())
            .map(|errors| errors.len())
            .unwrap_or(usize::MAX);
        let conn = rusqlite::Connection::open(self.root.join("store.db"))
            .map_err(|e| Failure::assert("ledger-count", format!("open store.db: {e}")))?;
        self.ledger_count = conn
            .query_row("SELECT COUNT(*) FROM ledger", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|count| count as usize)
            .unwrap_or(0);
        Ok(())
    }

    fn apply(&self, action: &ZbAction) -> Result<ZbReply, Failure> {
        match action {
            ZbAction::PlatformAdd => {
                self.run_ok(
                    "platform-add",
                    &["platform", "add", "hackerone", "--name", "HackerOne"],
                )?;
                Ok(ZbReply::default())
            }
            ZbAction::ProgramAdd => {
                self.run_ok(
                    "program-add",
                    &["program", "add", "hackerone/acme", "--name", "Acme"],
                )?;
                Ok(ZbReply::default())
            }
            ZbAction::ProgramSetName { name } => {
                let kv = format!("name={name}");
                self.run_ok(
                    "program-set",
                    &["program", "set", "acme", &kv, "gate.state=pass"],
                )?;
                Ok(ZbReply::default())
            }
            ZbAction::LedgerAdd { target } => {
                self.run_ok(
                    "ledger-add",
                    &[
                        "ledger",
                        "add",
                        "--target",
                        target,
                        "--verdict",
                        "provisional",
                    ],
                )?;
                let text = self.run_ok("ledger-search", &["ledger", "search", target, "--json"])?;
                let parsed: Value = serde_json::from_str(&text).map_err(|e| {
                    Failure::assert(
                        "ledger-search-json",
                        format!("ledger search --json is not JSON: {e}"),
                    )
                })?;
                let found = parsed
                    .as_array()
                    .map(|entries| {
                        entries.iter().any(|entry| {
                            entry.get("target").and_then(|t| t.as_str()) == Some(target.as_str())
                        })
                    })
                    .unwrap_or(false);
                Ok(ZbReply {
                    target: Some(target.clone()),
                    search_found: Some(found),
                    ..Default::default()
                })
            }
            other => apply_action(&self.zb, &self.root, &self.home, &self.trial, other),
        }
    }
}

pub struct ZbConcurrentHost;

impl Host for ZbConcurrentHost {
    type App = ZbConcurrentApp;
    type Action = ZbAction;
    type Reply = ZbReply;
    type Snap = ZbConcurrentSnap;

    fn open(&self, ctx: &HostCtx) -> Result<ZbConcurrentApp, Failure> {
        let zb = zb_binary().ok_or_else(|| {
            Failure::assert(
                "zb-binary",
                "zb binary not found (build zb first or set ZB_BINARY_PATH)",
            )
        })?;
        let n = TRIAL_COUNTER.fetch_add(1, Ordering::SeqCst);
        let trial = model_base().join(format!("{}-{}-{}", ctx.seed, std::process::id(), n));
        let home = trial.join("home");
        let root = trial.join("store");
        std::fs::create_dir_all(&home).map_err(|e| {
            Failure::assert("open", format!("cannot create {}: {e}", home.display()))
        })?;
        let mut app = ZbConcurrentApp {
            zb,
            root,
            trial,
            home,
            doctor_errors: 0,
            ledger_count: 0,
        };
        app.run_ok("zb-init", &["init"])?;
        app.refresh()?;
        Ok(app)
    }

    fn act(
        &self,
        app: &mut ZbConcurrentApp,
        action: ZbAction,
        _ctx: &HostCtx,
    ) -> Result<ZbReply, Failure> {
        let reply = app.apply(&action)?;
        app.refresh()?;
        Ok(reply)
    }

    fn round(
        &self,
        app: &mut ZbConcurrentApp,
        actions: Vec<ZbAction>,
        _ctx: &HostCtx,
    ) -> Result<Vec<ZbReply>, Failure> {
        let replies = parallel_round(app, actions, |app, action| app.apply(&action))?;
        app.refresh()?;
        Ok(replies)
    }

    fn observe(&self, app: &ZbConcurrentApp, _ctx: &HostCtx) -> Option<ZbConcurrentSnap> {
        Some(ZbConcurrentSnap {
            doctor_errors: app.doctor_errors,
            ledger_count: app.ledger_count,
        })
    }

    fn close(&self, app: ZbConcurrentApp, _ctx: &HostCtx) {
        let _ = std::fs::remove_dir_all(&app.trial);
    }
}

/// Concurrent ledger appends: every issued `LedgerAdd` must land exactly once.
/// Plant proof: seek-to-end-then-write (no O_APPEND/flock) fails a campaign
/// (first trial at --runs 30; token replay reproduced 6/11 tries: native
/// unscheduled race, winner alternates), so this proves able-to-fail, not
/// per-replay determinism. Flock-skip alone passes: one `write_all` under
/// O_APPEND is atomic on Linux at these line sizes.
pub struct ZbConcurrentTest;

impl Test for ZbConcurrentTest {
    type State = ZbConcurrentState;
    type Action = ZbAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "zb-ledger-concurrent".to_owned(),
            description: Some("Concurrent ledger appends against the real zb binary".to_owned()),
            max_steps: Some(10),
            bug: None,
            services: None,
            hosts: vec!["zb".to_owned()],
            concurrency: Some(2),
            allow_pending: None,
            processes: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("zb", ZbConcurrentHost)
    }

    fn state(&self) -> ZbConcurrentState {
        ZbConcurrentState::default()
    }

    fn choices(&self, w: &World<'_, ZbConcurrentState>) -> Vec<Choice<ZbAction>> {
        if !w.state.platform_added {
            return vec![Choice::exact(ZbAction::PlatformAdd)];
        }
        if !w.state.program_added {
            return vec![Choice::exact(ZbAction::ProgramAdd)];
        }
        vec![Choice::exact(ZbAction::LedgerAdd {
            target: String::new(),
        })]
    }

    fn act(&self, w: &mut World<'_, ZbConcurrentState>, action: ZbAction) -> Result<(), Failure> {
        match &action {
            ZbAction::PlatformAdd => {
                if w.state.platform_added {
                    return Ok(());
                }
                w.state.platform_added = true;
                w.send("zb", action);
            }
            ZbAction::ProgramAdd => {
                if w.state.program_added {
                    return Ok(());
                }
                w.state.program_added = true;
                w.send("zb", action);
            }
            ZbAction::ProgramSetName { .. } => {
                w.send("zb", action);
            }
            ZbAction::LedgerAdd { .. } => {
                w.state.ledger_count += 1;
                let target = format!("acme/api{}", w.state.ledger_count);
                w.send("zb", ZbAction::LedgerAdd { target });
            }
            ZbAction::ProgramAddBravo
            | ZbAction::ProgramReady
            | ZbAction::FindingCreate { .. }
            | ZbAction::FindingSetAsset { .. }
            | ZbAction::HuntCreate { .. }
            | ZbAction::GateBoundFinding
            | ZbAction::GateBoundHunt
            | ZbAction::GateBoundCrossProgram
            | ZbAction::GateUnbound
            | ZbAction::GcSetupFinding
            | ZbAction::GcTerminateFinding
            | ZbAction::GcPlan
            | ZbAction::GcDedup
            | ZbAction::GcSweepDryRun
            | ZbAction::GcSweepBuild
            | ZbAction::GcSweepNoCategory
            | ZbAction::GcRegistryRoundtrip
            | ZbAction::LaneOpen
            | ZbAction::LaneClaim { .. }
            | ZbAction::LaneHeartbeat { .. }
            | ZbAction::LaneExpire
            | ZbAction::LaneRelease { .. }
            | ZbAction::LaneOpenParts
            | ZbAction::LaneClaimPart { .. }
            | ZbAction::LaneReleasePart { .. }
            | ZbAction::LaneClaimParent
            | ZbAction::LaneOpenMedia
            | ZbAction::LaneMaterialize
            | ZbAction::LaneTamperStore
            | ZbAction::LaneRestoreStore
            | ZbAction::LaneEditAndSubmit
            | ZbAction::LaneTamperLocalAndSubmit => {
                w.send("zb", action);
            }
        }
        Ok(())
    }

    fn reply(
        &self,
        _w: &mut World<'_, ZbConcurrentState>,
        sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let action: ZbAction = serde_json::from_value(sent.action.clone()).map_err(|e| {
            Failure::assert(
                "reply-decode",
                format!("sent action is not a ZbAction: {e}"),
            )
        })?;
        if let ZbAction::LedgerAdd { target } = action {
            let parsed: ZbReply = serde_json::from_value(reply).map_err(|e| {
                Failure::assert(
                    "ledger-search-finds-added",
                    format!("ledger reply is not a ZbReply: {e}"),
                )
            })?;
            expect_eq!("ledger-search-finds-added", parsed.search_found, Some(true));
            expect_eq!(
                "ledger-search-finds-added",
                parsed.target.as_deref(),
                Some(target.as_str())
            );
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, ZbConcurrentState>) -> Result<(), Failure> {
        let app = w.app::<ZbConcurrentApp>("zb");
        expect_eq!("doctor-clean", app.doctor_errors, 0);
        expect_eq!(
            "ledger-count-complete",
            app.ledger_count,
            w.state.ledger_count as usize
        );
        Ok(())
    }
}

const API_ACME: &str = "api.acme.com";
const WWW_ACME: &str = "www.acme.com";

fn run_zb(
    zb: &Path,
    root: &Path,
    home: &Path,
    trial: &Path,
    args: &[&str],
) -> Result<std::process::Output, Failure> {
    let mut cmd = Command::new(zb);
    cmd.arg("--root").arg(root).args(args);
    isolate_zb_env(&mut cmd, home);
    cmd.current_dir(trial)
        .output()
        .map_err(|e| Failure::assert("zb-run", format!("failed to run zb {args:?}: {e}")))
}

fn run_ok_zb(
    zb: &Path,
    root: &Path,
    home: &Path,
    trial: &Path,
    name: &str,
    args: &[&str],
) -> Result<String, Failure> {
    let out = run_zb(zb, root, home, trial, args)?;
    if !out.status.success() {
        return Err(Failure::assert(
            name.to_owned(),
            format!(
                "zb {args:?} exited {}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn stdout_of(program: &str, args: &[&str], input: &str) -> Result<String, Failure> {
    use std::io::Write;
    let mut child = Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| Failure::assert("fixture-tool", format!("run {program}: {e}")))?;
    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(input.as_bytes())
        .map_err(|e| Failure::assert("fixture-tool", format!("feed {program}: {e}")))?;
    let out = child
        .wait_with_output()
        .map_err(|e| Failure::assert("fixture-tool", format!("wait {program}: {e}")))?;
    if !out.status.success() {
        return Err(Failure::assert(
            "fixture-tool",
            format!("{program} exited {}", out.status),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Store root holding a path: the closest ancestor with a store.db.
fn store_root_for(path: &Path) -> Option<PathBuf> {
    let mut current = if path.is_dir() {
        Some(path)
    } else {
        path.parent()
    };
    while let Some(dir) = current {
        if dir.join("store.db").is_file() {
            return Some(dir.to_path_buf());
        }
        current = dir.parent();
    }
    None
}

/// Record rows addressed by their historical store paths. The outer None is
/// not a record path (lane records, artifacts: still files); Some(None) is a
/// record path with no row, so it never falls back to a stale JSON file.
fn store_record(path: &Path) -> Option<Option<Value>> {
    let root = store_root_for(path)?;
    let rel = path.strip_prefix(&root).ok()?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    let conn = rusqlite::Connection::open(root.join("store.db")).ok();
    let text: Option<String> = match parts.as_slice() {
        [a, b] if a == "platforms" => {
            let id = b.strip_suffix(".json")?;
            conn.and_then(|conn| {
                conn.query_row("SELECT data FROM platforms WHERE id = ?1", [id], |row| {
                    row.get(0)
                })
                .ok()
            })
        }
        [a, b] if a == "vendors" => {
            let id = b.strip_suffix(".json")?;
            conn.and_then(|conn| {
                conn.query_row("SELECT data FROM vendors WHERE id = ?1", [id], |row| {
                    row.get(0)
                })
                .ok()
            })
        }
        [a, p, h, f] if a == "programs" && f == "program.json" => conn.and_then(|conn| {
            conn.query_row(
                "SELECT data FROM programs WHERE platform = ?1 AND handle = ?2",
                rusqlite::params![p, h],
                |row| row.get(0),
            )
            .ok()
        }),
        [a, name, f] if a == "hunts" && f == "hunt.json" => conn.and_then(|conn| {
            conn.query_row("SELECT data FROM hunts WHERE name = ?1", [name], |row| {
                row.get(0)
            })
            .ok()
        }),
        [a, p, h, s] if a == "findings" => conn.and_then(|conn| {
            conn.query_row(
                "SELECT data FROM findings WHERE platform = ?1 AND handle = ?2 AND slug = ?3",
                rusqlite::params![p, h, s],
                |row| row.get(0),
            )
            .ok()
        }),
        _ => return None,
    };
    Some(text.and_then(|text| serde_json::from_str(&text).ok()))
}

fn read_record(path: &Path) -> Option<Value> {
    match store_record(path) {
        Some(value) => value,
        None => std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok()),
    }
}

fn record_asset(path: &Path) -> (bool, Option<String>) {
    let Some(value) = read_record(path) else {
        return (false, None);
    };
    match value.get("asset") {
        Some(Value::String(s)) if !s.trim().is_empty() => (true, Some(s.clone())),
        _ => (false, None),
    }
}

/// Program event rows, read from the store database.
fn program_events(root: &Path, program: &str) -> Vec<Value> {
    let Ok(conn) = rusqlite::Connection::open(root.join("store.db")) else {
        return vec![];
    };
    let Ok(mut stmt) = conn.prepare("SELECT data FROM events WHERE program = ?1 ORDER BY seq")
    else {
        return vec![];
    };
    let Ok(rows) = stmt.query_map([program], |row| row.get::<_, String>(0)) else {
        return vec![];
    };
    rows.flatten()
        .filter_map(|text| serde_json::from_str::<Value>(&text).ok())
        .collect()
}

fn gate_check_lines(root: &Path, program: &str) -> usize {
    program_events(root, program)
        .iter()
        .filter(|event| event.get("event").and_then(|e| e.as_str()) == Some("gate_check"))
        .count()
}

/// Hunt record names, ordered, from the store database.
fn hunt_names(root: &Path) -> Vec<String> {
    let Ok(conn) = rusqlite::Connection::open(root.join("store.db")) else {
        return vec![];
    };
    let Ok(mut stmt) = conn.prepare("SELECT name FROM hunts ORDER BY name") else {
        return vec![];
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
        return vec![];
    };
    rows.flatten().collect()
}

fn hunt_lane1_path(root: &Path) -> Option<PathBuf> {
    hunt_names(root)
        .into_iter()
        .find(|name| name.ends_with("-lane1"))
        .map(|name| root.join("hunts").join(name).join("hunt.json"))
}

fn apply_gate(
    zb: &Path,
    root: &Path,
    home: &Path,
    trial: &Path,
    gate_args: &[&str],
    record_path: Option<PathBuf>,
) -> Result<ZbReply, Failure> {
    let before = gate_check_lines(root, "hackerone/acme");
    let bravo_before = gate_check_lines(root, "hackerone/bravo");
    let (present, expected) = match &record_path {
        Some(path) => record_asset(path),
        None => (false, None),
    };
    let out = run_zb(zb, root, home, trial, gate_args)?;
    let recorded = read_record(&root.join("programs/hackerone/acme/program.json")).and_then(|v| {
        v.get("gate")
            .and_then(|g| g.get("asset"))
            .and_then(|a| a.as_str())
            .map(str::to_owned)
    });
    Ok(ZbReply {
        gate_exit: Some(out.status.code().unwrap_or(-1) as i64),
        gate_expected_asset: expected,
        gate_recorded_asset: recorded,
        bound_asset_present: record_path.as_ref().map(|_| present),
        events_unchanged: Some(gate_check_lines(root, "hackerone/acme") == before),
        bravo_events_unchanged: Some(gate_check_lines(root, "hackerone/bravo") == bravo_before),
        ..Default::default()
    })
}

fn gc_run(
    zb: &Path,
    root: &Path,
    home: &Path,
    trial: &Path,
    args: &[&str],
) -> Result<std::process::Output, Failure> {
    let cache = trial.join("cache");
    let _ = std::fs::create_dir_all(&cache);
    let mut cmd = Command::new(zb);
    cmd.arg("--root").arg(root).args(args);
    isolate_zb_env(&mut cmd, home);
    cmd.env("ZUBUG_CACHE", &cache)
        .current_dir(trial)
        .output()
        .map_err(|e| Failure::assert("zb-run", format!("failed to run zb {args:?}: {e}")))
}

fn gc_ok(
    zb: &Path,
    root: &Path,
    home: &Path,
    trial: &Path,
    name: &str,
    args: &[&str],
) -> Result<String, Failure> {
    let out = gc_run(zb, root, home, trial, args)?;
    if !out.status.success() {
        return Err(Failure::assert(
            name.to_owned(),
            format!(
                "zb {args:?} exited {}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

const GC_DUP_BYTES: &[u8] = b"tear-dup-bytes-1234567890";
const GC_REF: &str = "hackerone/acme/gcbug";

fn gc_finding_dir(root: &Path) -> PathBuf {
    root.join("findings/hackerone/acme/gcbug")
}

fn gc_plant(path: &Path, bytes: &[u8]) -> Result<(), Failure> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            Failure::assert("gc-plant", format!("create {}: {e}", parent.display()))
        })?;
    }
    std::fs::write(path, bytes)
        .map_err(|e| Failure::assert("gc-plant", format!("write {}: {e}", path.display())))
}

fn gc_snapshot(root: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            let Ok(md) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if md.file_type().is_symlink() {
                continue;
            }
            if md.is_dir() {
                walk(&path, root, out);
            } else if md.is_file() {
                let rel = path
                    .strip_prefix(root)
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| path.display().to_string());
                out.push((rel, std::fs::read(&path).unwrap_or_default()));
            }
        }
    }
    let mut out = vec![];
    if root.is_dir() {
        walk(root, root, &mut out);
    }
    out.sort();
    out
}

fn gc_inode_equal(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else {
        return false;
    };
    (ma.dev(), ma.ino()) == (mb.dev(), mb.ino())
}

fn gc_reply_fields(root: &Path) -> ZbReply {
    let dir = gc_finding_dir(root);
    ZbReply {
        gc_build_exists: Some(dir.join(".scratch/node_modules/pkg/index.js").is_file()),
        gc_sentinel_exists: Some(dir.join(".scratch/node_modules/REPORT.md").is_file()),
        gc_evidence_exists: Some(dir.join(".scratch/evidence/payload.txt").is_file()),
        ..Default::default()
    }
}

fn apply_gc(
    zb: &Path,
    root: &Path,
    home: &Path,
    trial: &Path,
    action: &ZbAction,
) -> Result<ZbReply, Failure> {
    match action {
        ZbAction::GcSetupFinding => {
            gc_ok(
                zb,
                root,
                home,
                trial,
                "finding-new",
                &["finding", "new", GC_REF, "--title", "Gc bug"],
            )?;
            let dir = gc_finding_dir(root);
            gc_plant(
                &dir.join(".scratch/node_modules/pkg/index.js"),
                b"build-output-bytes",
            )?;
            gc_plant(&dir.join(".scratch/node_modules/REPORT.md"), b"keep me\n")?;
            gc_plant(&dir.join("REPORT.md"), b"# report\n")?;
            gc_plant(&dir.join(".scratch/evidence/payload.txt"), b"evidence\n")?;
            gc_plant(&dir.join(".scratch/video/raw.mp4"), b"raw\n")?;
            gc_plant(&dir.join(".scratch/video/final.mp4"), b"final\n")?;
            gc_plant(&dir.join(".scratch/payload/dup-a.bin"), GC_DUP_BYTES)?;
            gc_plant(&dir.join(".scratch/captures/dup-b.bin"), GC_DUP_BYTES)?;
            Ok(gc_reply_fields(root))
        }
        ZbAction::GcTerminateFinding => {
            gc_ok(
                zb,
                root,
                home,
                trial,
                "finding-set-terminal",
                &["finding", "set", GC_REF, "state=submitted"],
            )?;
            Ok(gc_reply_fields(root))
        }
        ZbAction::GcPlan => {
            let before = gc_snapshot(root);
            let text = gc_ok(
                zb,
                root,
                home,
                trial,
                "gc-plan",
                &["gc", "plan", "--min-bytes", "1", "--json"],
            )?;
            let after = gc_snapshot(root);
            let plan: Value = serde_json::from_str(&text).map_err(|e| {
                Failure::assert("gc-plan-json", format!("gc plan --json is not JSON: {e}"))
            })?;
            let dup_groups = plan
                .get("duplicates")
                .and_then(|v| v.as_array())
                .map(|a| a.len() as i64);
            let mut reply = gc_reply_fields(root);
            reply.gc_plan_unchanged = Some(before == after);
            reply.gc_dup_groups = dup_groups;
            Ok(reply)
        }
        ZbAction::GcDedup => {
            let run_dedup = |label: &str| -> Result<i64, Failure> {
                let text = gc_ok(
                    zb,
                    root,
                    home,
                    trial,
                    label,
                    &["gc", "dedup", "--min-bytes", "1", "--json"],
                )?;
                let report: Value = serde_json::from_str(&text).map_err(|e| {
                    Failure::assert("gc-dedup-json", format!("gc dedup --json is not JSON: {e}"))
                })?;
                Ok(report
                    .get("reclaimed_bytes")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(-1))
            };
            let first = run_dedup("gc-dedup")?;
            let second = run_dedup("gc-dedup-again")?;
            let dir = gc_finding_dir(root);
            let a = dir.join(".scratch/payload/dup-a.bin");
            let b = dir.join(".scratch/captures/dup-b.bin");
            let preserved = std::fs::read(&a)
                .map(|v| v == GC_DUP_BYTES)
                .unwrap_or(false)
                && std::fs::read(&b)
                    .map(|v| v == GC_DUP_BYTES)
                    .unwrap_or(false);
            let mut reply = gc_reply_fields(root);
            reply.gc_dedup_reclaimed = Some(first);
            reply.gc_second_reclaimed = Some(second);
            reply.gc_inode_equal = Some(gc_inode_equal(&a, &b));
            reply.gc_bytes_preserved = Some(preserved);
            Ok(reply)
        }
        ZbAction::GcSweepDryRun => {
            gc_ok(
                zb,
                root,
                home,
                trial,
                "gc-sweep-dry",
                &[
                    "gc",
                    "sweep",
                    "--category",
                    "build",
                    "--dry-run",
                    "--retention-days",
                    "0",
                ],
            )?;
            Ok(gc_reply_fields(root))
        }
        ZbAction::GcSweepBuild => {
            gc_ok(
                zb,
                root,
                home,
                trial,
                "gc-sweep-build",
                &[
                    "gc",
                    "sweep",
                    "--category",
                    "build",
                    "--retention-days",
                    "0",
                ],
            )?;
            Ok(gc_reply_fields(root))
        }
        ZbAction::GcSweepNoCategory => {
            let out = gc_run(
                zb,
                root,
                home,
                trial,
                &["gc", "sweep", "--retention-days", "0"],
            )?;
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            let mut reply = gc_reply_fields(root);
            reply.gc_refused = Some(!out.status.success() && stderr.contains("build"));
            Ok(reply)
        }
        ZbAction::GcRegistryRoundtrip => {
            // Registry transitions against the real binary: register a
            // mirror plus pinned/open worktrees (URL spelling variants of
            // one synthetic file:// remote), re-register the pinned
            // worktree (head must update, pin must survive), then read
            // back via registry list and plan eligibility.
            let cache = trial.join("cache");
            if hunt_lane1_path(root).is_none() {
                gc_ok(
                    zb,
                    root,
                    home,
                    trial,
                    "hunt-add",
                    &["hunt", "add", "lane1", "--program", "acme"],
                )?;
                gc_ok(
                    zb,
                    root,
                    home,
                    trial,
                    "hunt-close",
                    &["hunt", "set", "lane1", "state=closed-positive"],
                )?;
            }
            gc_plant(
                &cache.join("clones/mirrors/m.git/HEAD"),
                b"ref: refs/heads/main\n",
            )?;
            gc_plant(
                &cache.join("clones/worktrees/lane1/wt-pinned/file.txt"),
                b"pinned\n",
            )?;
            gc_plant(
                &cache.join("clones/worktrees/lane1/wt-open/file.txt"),
                b"open\n",
            )?;
            let remote_a = "https://Example.COM/Owner/Repo.git/";
            let remote_b = "https://example.com/Owner/Repo/";
            let remote_c = "https://EXAMPLE.com/Owner/Repo";
            let reg = |name: &str, args: &[&str]| -> Result<Value, Failure> {
                let text = gc_ok(zb, root, home, trial, name, args)?;
                serde_json::from_str(&text).map_err(|e| {
                    Failure::assert(
                        "gc-register-json",
                        format!("gc register output is not JSON: {e}"),
                    )
                })
            };
            let mirror = reg(
                "gc-register-mirror",
                &[
                    "gc",
                    "register",
                    "--path",
                    "clones/mirrors/m.git",
                    "--kind",
                    "mirror",
                    "--remote",
                    remote_a,
                    "--head",
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "--json",
                ],
            )?;
            reg(
                "gc-register-pinned",
                &[
                    "gc",
                    "register",
                    "--path",
                    "clones/worktrees/lane1/wt-pinned",
                    "--kind",
                    "worktree",
                    "--remote",
                    remote_b,
                    "--owner-hunt",
                    "lane1",
                    "--head",
                    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "--pin",
                    "--pin-reason",
                    "tear pin",
                    "--json",
                ],
            )?;
            reg(
                "gc-register-open",
                &[
                    "gc",
                    "register",
                    "--path",
                    "clones/worktrees/lane1/wt-open",
                    "--kind",
                    "worktree",
                    "--remote",
                    remote_c,
                    "--owner-hunt",
                    "lane1",
                    "--head",
                    "cccccccccccccccccccccccccccccccccccccccc",
                    "--json",
                ],
            )?;
            let pinned = reg(
                "gc-reregister-pinned",
                &[
                    "gc",
                    "register",
                    "--path",
                    "clones/worktrees/lane1/wt-pinned",
                    "--kind",
                    "worktree",
                    "--remote",
                    remote_a,
                    "--head",
                    "dddddddddddddddddddddddddddddddddddddddd",
                    "--json",
                ],
            )?;
            let list_text = gc_ok(
                zb,
                root,
                home,
                trial,
                "gc-registry-list",
                &["gc", "registry", "list", "--json"],
            )?;
            let list: Value = serde_json::from_str(&list_text).map_err(|e| {
                Failure::assert(
                    "gc-registry-list-json",
                    format!("registry list is not JSON: {e}"),
                )
            })?;
            let entries = list
                .get("entries")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let by_path = |p: &str| {
                entries
                    .iter()
                    .find(|e| e.get("path").and_then(|v| v.as_str()) == Some(p))
                    .cloned()
            };
            let entry_hash = |p: &str| {
                by_path(p).and_then(|e| {
                    e.get("remote_hash")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned)
                })
            };
            // Three spellings (host case, trailing slash, .git) of one remote
            // must all land on the mirror's single hash.
            let hash_equal = mirror.get("remote_hash").and_then(|v| v.as_str()).is_some()
                && entry_hash("clones/mirrors/m.git")
                    == mirror
                        .get("remote_hash")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned)
                && entry_hash("clones/worktrees/lane1/wt-pinned")
                    == mirror
                        .get("remote_hash")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned)
                && entry_hash("clones/worktrees/lane1/wt-open")
                    == mirror
                        .get("remote_hash")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned);
            let head_updated = pinned.get("head").and_then(|v| v.as_str())
                == Some("dddddddddddddddddddddddddddddddddddddddd")
                && pinned.get("pinned").and_then(|v| v.as_bool()) == Some(true);
            let plan_text = gc_ok(
                zb,
                root,
                home,
                trial,
                "gc-plan-registry",
                &["gc", "plan", "--json", "--retention-days", "0"],
            )?;
            let plan: Value = serde_json::from_str(&plan_text).map_err(|e| {
                Failure::assert("gc-plan-registry-json", format!("gc plan is not JSON: {e}"))
            })?;
            let cands = plan
                .get("sweep_candidates")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let pinned_not_eligible = cands.iter().any(|c| {
                c.get("category").and_then(|v| v.as_str()) == Some("clone-worktree")
                    && c.get("record").and_then(|v| v.as_str())
                        == Some("clones/worktrees/lane1/wt-pinned")
                    && c.get("eligible").and_then(|v| v.as_bool()) == Some(false)
            }) && cands.iter().all(|c| {
                !c.get("path")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .contains("clones/mirrors/")
            });
            let mut reply = gc_reply_fields(root);
            reply.gc_registry_entries = Some(entries.len() as i64);
            reply.gc_registry_hash_equal = Some(hash_equal);
            reply.gc_registry_pinned_not_eligible = Some(pinned_not_eligible);
            reply.gc_registry_head_updated = Some(head_updated);
            Ok(reply)
        }
        _ => Ok(ZbReply::default()),
    }
}

fn apply_action(
    zb: &Path,
    root: &Path,
    home: &Path,
    trial: &Path,
    action: &ZbAction,
) -> Result<ZbReply, Failure> {
    match action {
        ZbAction::PlatformAdd => {
            run_ok_zb(
                zb,
                root,
                home,
                trial,
                "platform-add",
                &["platform", "add", "hackerone", "--name", "HackerOne"],
            )?;
        }
        ZbAction::ProgramAdd => {
            run_ok_zb(
                zb,
                root,
                home,
                trial,
                "program-add",
                &["program", "add", "hackerone/acme", "--name", "Acme"],
            )?;
        }
        ZbAction::ProgramAddBravo => {
            run_ok_zb(
                zb,
                root,
                home,
                trial,
                "program-add-bravo",
                &["program", "add", "hackerone/bravo", "--name", "Bravo"],
            )?;
        }
        ZbAction::ProgramSetName { name } => {
            let kv = format!("name={name}");
            run_ok_zb(
                zb,
                root,
                home,
                trial,
                "program-set",
                &["program", "set", "acme", &kv, "gate.state=pass"],
            )?;
        }
        ZbAction::LedgerAdd { target } => {
            run_ok_zb(
                zb,
                root,
                home,
                trial,
                "ledger-add",
                &[
                    "ledger",
                    "add",
                    "--target",
                    target,
                    "--verdict",
                    "provisional",
                ],
            )?;
            let text = run_ok_zb(
                zb,
                root,
                home,
                trial,
                "ledger-search",
                &["ledger", "search", target, "--json"],
            )?;
            let parsed: Value = serde_json::from_str(&text).map_err(|e| {
                Failure::assert(
                    "ledger-search-json",
                    format!("ledger search --json is not JSON: {e}"),
                )
            })?;
            let found = parsed
                .as_array()
                .map(|entries| {
                    entries.iter().any(|entry| {
                        entry.get("target").and_then(|t| t.as_str()) == Some(target.as_str())
                    })
                })
                .unwrap_or(false);
            return Ok(ZbReply {
                target: Some(target.clone()),
                search_found: Some(found),
                ..Default::default()
            });
        }
        ZbAction::ProgramReady => {
            let fetched_at = stdout_of("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"], "")?;
            let sha_out = stdout_of("sha256sum", &[], "# Policy")?;
            let sha = sha_out.split_whitespace().next().unwrap_or("").to_string();
            for handle in ["acme", "bravo"] {
                run_ok_zb(zb, root, home, trial, "program-ready", &[
                    "program", "set", handle, "state=open", "offers_bounties=true",
                    "scope=[{\"asset\":\"api.acme.com\",\"bounty\":true},{\"asset\":\"www.acme.com\",\"bounty\":false}]",
                ])?;
                let dir = root.join("programs/hackerone").join(handle);
                std::fs::create_dir_all(&dir).map_err(|e| {
                    Failure::assert("program-ready", format!("create {}: {e}", dir.display()))
                })?;
                std::fs::write(dir.join("policy.md"), "# Policy\n")
                    .map_err(|e| Failure::assert("program-ready", format!("write policy: {e}")))?;
                let meta = format!(
                    "policy={{\"fetched_at\":\"{}\",\"source\":\"tear\",\"sha256\":\"{}\"}}",
                    fetched_at.trim(),
                    sha
                );
                run_ok_zb(
                    zb,
                    root,
                    home,
                    trial,
                    "program-ready",
                    &["program", "set", handle, &meta],
                )?;
            }
        }
        ZbAction::FindingCreate { program, asset } => {
            let path = if program == "bravo" {
                "hackerone/bravo/y"
            } else {
                "hackerone/acme/x"
            };
            let mut args: Vec<&str> = vec!["finding", "new", path, "--title", "T"];
            if let Some(a) = asset {
                args.push("--asset");
                args.push(a);
            }
            run_ok_zb(zb, root, home, trial, "finding-create", &args)?;
        }
        ZbAction::FindingSetAsset { asset } => {
            let kv = format!("asset={asset}");
            run_ok_zb(
                zb,
                root,
                home,
                trial,
                "finding-set-asset",
                &["finding", "set", "hackerone/acme/x", &kv],
            )?;
        }
        ZbAction::HuntCreate { program, asset } => {
            let mut args: Vec<&str> = vec!["hunt", "add", "lane1", "--program", program];
            if let Some(a) = asset {
                args.push("--asset");
                args.push(a);
            }
            run_ok_zb(zb, root, home, trial, "hunt-create", &args)?;
        }
        ZbAction::GateBoundFinding => {
            let record = root.join("findings/hackerone/acme/x");
            return apply_gate(
                zb,
                root,
                home,
                trial,
                &[
                    "gate",
                    "check",
                    "acme",
                    "--asset-from",
                    "finding",
                    "hackerone/acme/x",
                    "--json",
                ],
                Some(record),
            );
        }
        ZbAction::GateBoundHunt => {
            return apply_gate(
                zb,
                root,
                home,
                trial,
                &[
                    "gate",
                    "check",
                    "acme",
                    "--asset-from",
                    "hunt",
                    "lane1",
                    "--json",
                ],
                hunt_lane1_path(root),
            );
        }
        ZbAction::GateBoundCrossProgram => {
            let record = root.join("findings/hackerone/bravo/y");
            return apply_gate(
                zb,
                root,
                home,
                trial,
                &[
                    "gate",
                    "check",
                    "acme",
                    "--asset-from",
                    "finding",
                    "hackerone/bravo/y",
                    "--json",
                ],
                Some(record),
            );
        }
        ZbAction::GateUnbound => {
            return apply_gate(
                zb,
                root,
                home,
                trial,
                &["gate", "check", "acme", "--json"],
                None,
            );
        }
        ZbAction::GcSetupFinding
        | ZbAction::GcTerminateFinding
        | ZbAction::GcPlan
        | ZbAction::GcDedup
        | ZbAction::GcSweepDryRun
        | ZbAction::GcSweepBuild
        | ZbAction::GcSweepNoCategory
        | ZbAction::GcRegistryRoundtrip => {
            return apply_gc(zb, root, home, trial, action);
        }
        ZbAction::LaneOpen
        | ZbAction::LaneClaim { .. }
        | ZbAction::LaneHeartbeat { .. }
        | ZbAction::LaneExpire
        | ZbAction::LaneRelease { .. }
        | ZbAction::LaneOpenParts
        | ZbAction::LaneClaimPart { .. }
        | ZbAction::LaneReleasePart { .. }
        | ZbAction::LaneClaimParent
        | ZbAction::LaneOpenMedia
        | ZbAction::LaneMaterialize
        | ZbAction::LaneTamperStore
        | ZbAction::LaneRestoreStore
        | ZbAction::LaneEditAndSubmit
        | ZbAction::LaneTamperLocalAndSubmit => {
            return apply_lane(zb, root, home, trial, action);
        }
    }
    Ok(ZbReply::default())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZbGateSnap {
    pub doctor_errors: usize,
    pub gate_events: usize,
    pub bravo_gate_events: usize,
    pub finding_exists: bool,
    pub finding_asset: Option<String>,
    pub hunt_exists: bool,
    pub hunt_asset: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ZbGateState {
    pub platform_added: bool,
    pub acme_added: bool,
    pub bravo_added: bool,
    pub ready: bool,
    pub finding_acme: Option<Option<String>>,
    pub finding_bravo_created: bool,
    pub hunt: Option<(String, Option<String>)>,
    pub gate_events: u32,
}

pub struct ZbGateApp {
    zb: PathBuf,
    root: PathBuf,
    trial: PathBuf,
    home: PathBuf,
    doctor_errors: usize,
    gate_events: usize,
    bravo_gate_events: usize,
    finding_exists: bool,
    finding_asset: Option<String>,
    hunt_exists: bool,
    hunt_asset: Option<String>,
}

impl ZbGateApp {
    fn refresh(&mut self) -> Result<(), Failure> {
        let text = run_ok_zb(
            &self.zb,
            &self.root,
            &self.home,
            &self.trial,
            "doctor",
            &["doctor", "--json"],
        )?;
        let value: Value = serde_json::from_str(&text).map_err(|e| {
            Failure::assert("doctor-json", format!("doctor --json is not JSON: {e}"))
        })?;
        self.doctor_errors = value
            .get("errors")
            .and_then(|e| e.as_array())
            .map(|e| e.len())
            .unwrap_or(usize::MAX);
        self.gate_events = gate_check_lines(&self.root, "hackerone/acme");
        self.bravo_gate_events = gate_check_lines(&self.root, "hackerone/bravo");
        let finding_path = self.root.join("findings/hackerone/acme/x");
        let finding = read_record(&finding_path);
        self.finding_exists = finding.is_some();
        self.finding_asset =
            finding.and_then(|v| v.get("asset").and_then(|a| a.as_str()).map(str::to_owned));
        match hunt_lane1_path(&self.root) {
            Some(path) => {
                let hunt = read_record(&path);
                self.hunt_exists = hunt.is_some();
                self.hunt_asset =
                    hunt.and_then(|v| v.get("asset").and_then(|a| a.as_str()).map(str::to_owned));
            }
            None => {
                self.hunt_exists = false;
                self.hunt_asset = None;
            }
        }
        Ok(())
    }
}

pub struct ZbGateHost;

impl Host for ZbGateHost {
    type App = ZbGateApp;
    type Action = ZbAction;
    type Reply = ZbReply;
    type Snap = ZbGateSnap;

    fn open(&self, ctx: &HostCtx) -> Result<ZbGateApp, Failure> {
        let zb = zb_binary().ok_or_else(|| {
            Failure::assert(
                "zb-binary",
                "zb binary not found (build zb first or set ZB_BINARY_PATH)",
            )
        })?;
        let n = TRIAL_COUNTER.fetch_add(1, Ordering::SeqCst);
        let trial = model_base().join(format!("{}-{}-{}", ctx.seed, std::process::id(), n));
        let home = trial.join("home");
        let root = trial.join("store");
        std::fs::create_dir_all(&home).map_err(|e| {
            Failure::assert("open", format!("cannot create {}: {e}", home.display()))
        })?;
        let mut app = ZbGateApp {
            zb,
            root,
            trial,
            home,
            doctor_errors: 0,
            gate_events: 0,
            bravo_gate_events: 0,
            finding_exists: false,
            finding_asset: None,
            hunt_exists: false,
            hunt_asset: None,
        };
        run_ok_zb(
            &app.zb,
            &app.root,
            &app.home,
            &app.trial,
            "zb-init",
            &["init"],
        )?;
        app.refresh()?;
        Ok(app)
    }

    fn act(
        &self,
        app: &mut ZbGateApp,
        action: ZbAction,
        _ctx: &HostCtx,
    ) -> Result<ZbReply, Failure> {
        let reply = apply_action(&app.zb, &app.root, &app.home, &app.trial, &action)?;
        app.refresh()?;
        Ok(reply)
    }

    fn observe(&self, app: &ZbGateApp, _ctx: &HostCtx) -> Option<ZbGateSnap> {
        Some(ZbGateSnap {
            doctor_errors: app.doctor_errors,
            gate_events: app.gate_events,
            bravo_gate_events: app.bravo_gate_events,
            finding_exists: app.finding_exists,
            finding_asset: app.finding_asset.clone(),
            hunt_exists: app.hunt_exists,
            hunt_asset: app.hunt_asset.clone(),
        })
    }

    fn close(&self, app: ZbGateApp, _ctx: &HostCtx) {
        let _ = std::fs::remove_dir_all(&app.trial);
    }
}

/// Bound gate checks: a failed bound gate (missing/null asset, cross-program)
/// writes no gate event; a verdict gate records the bound record's asset.
/// Plant proof in the lane report: fixed-asset resolution and
/// event-before-validation each fail this campaign and replay by token.
pub struct ZbGateTest;

impl Test for ZbGateTest {
    type State = ZbGateState;
    type Action = ZbAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "zb-gate-bound".to_owned(),
            description: Some(
                "Bound and unbound gate checks against the real zb binary".to_owned(),
            ),
            max_steps: Some(14),
            bug: None,
            services: None,
            hosts: vec!["zb".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("zb", ZbGateHost)
    }

    fn state(&self) -> ZbGateState {
        ZbGateState::default()
    }

    fn choices(&self, w: &World<'_, ZbGateState>) -> Vec<Choice<ZbAction>> {
        if !w.state.platform_added {
            return vec![Choice::exact(ZbAction::PlatformAdd)];
        }
        if !w.state.acme_added {
            return vec![Choice::exact(ZbAction::ProgramAdd)];
        }
        if !w.state.bravo_added {
            return vec![Choice::exact(ZbAction::ProgramAddBravo)];
        }
        if !w.state.ready {
            return vec![Choice::exact(ZbAction::ProgramReady)];
        }
        let mut choices = vec![Choice::exact(ZbAction::GateUnbound).weight(2)];
        match &w.state.finding_acme {
            None => {
                choices.push(Choice::exact(ZbAction::FindingCreate {
                    program: "acme".to_owned(),
                    asset: Some(API_ACME.to_owned()),
                }));
                choices.push(Choice::exact(ZbAction::FindingCreate {
                    program: "acme".to_owned(),
                    asset: None,
                }));
            }
            Some(_) => {
                choices.push(Choice::exact(ZbAction::FindingSetAsset {
                    asset: API_ACME.to_owned(),
                }));
                choices.push(Choice::exact(ZbAction::FindingSetAsset {
                    asset: WWW_ACME.to_owned(),
                }));
            }
        }
        if !w.state.finding_bravo_created {
            choices.push(Choice::exact(ZbAction::FindingCreate {
                program: "bravo".to_owned(),
                asset: Some(API_ACME.to_owned()),
            }));
        }
        if w.state.hunt.is_none() {
            choices.push(Choice::exact(ZbAction::HuntCreate {
                program: "acme".to_owned(),
                asset: Some(API_ACME.to_owned()),
            }));
            choices.push(Choice::exact(ZbAction::HuntCreate {
                program: "acme".to_owned(),
                asset: None,
            }));
            choices.push(Choice::exact(ZbAction::HuntCreate {
                program: "bravo".to_owned(),
                asset: Some(API_ACME.to_owned()),
            }));
        }
        if w.state.finding_acme.is_some() {
            choices.push(Choice::exact(ZbAction::GateBoundFinding).weight(2));
        }
        if w.state.hunt.is_some() {
            choices.push(Choice::exact(ZbAction::GateBoundHunt).weight(2));
        }
        if w.state.finding_bravo_created {
            choices.push(Choice::exact(ZbAction::GateBoundCrossProgram).weight(2));
        }
        choices
    }

    fn act(&self, w: &mut World<'_, ZbGateState>, action: ZbAction) -> Result<(), Failure> {
        match &action {
            ZbAction::PlatformAdd => w.state.platform_added = true,
            ZbAction::ProgramAdd => w.state.acme_added = true,
            ZbAction::ProgramAddBravo => w.state.bravo_added = true,
            ZbAction::ProgramReady => w.state.ready = true,
            ZbAction::FindingCreate { program, asset } => {
                if program == "bravo" {
                    w.state.finding_bravo_created = true;
                } else {
                    w.state.finding_acme = Some(asset.clone());
                }
            }
            ZbAction::FindingSetAsset { asset } => {
                w.state.finding_acme = Some(Some(asset.clone()));
            }
            ZbAction::HuntCreate { program, asset } => {
                w.state.hunt = Some((program.clone(), asset.clone()));
            }
            _ => {}
        }
        w.send("zb", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, ZbGateState>,
        sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let action: ZbAction = serde_json::from_value(sent.action.clone()).map_err(|e| {
            Failure::assert(
                "reply-decode",
                format!("sent action is not a ZbAction: {e}"),
            )
        })?;
        let parsed: ZbReply = serde_json::from_value(reply).map_err(|e| {
            Failure::assert(
                "gate-reply-decode",
                format!("gate reply is not a ZbReply: {e}"),
            )
        })?;
        let verdict = matches!(parsed.gate_exit, Some(0) | Some(2) | Some(3));
        match action {
            ZbAction::GateBoundHunt
                if w.state
                    .hunt
                    .as_ref()
                    .map(|(program, _)| program != "acme")
                    .unwrap_or(false) =>
            {
                expect_eq!("bound-failure-leaves-events", parsed.gate_exit, Some(1));
                expect_eq!(
                    "bound-failure-leaves-events",
                    parsed.events_unchanged,
                    Some(true)
                );
                expect_eq!(
                    "bound-failure-leaves-events",
                    parsed.bravo_events_unchanged,
                    Some(true)
                );
            }
            ZbAction::GateBoundFinding | ZbAction::GateBoundHunt => {
                if parsed.bound_asset_present == Some(false) {
                    expect_eq!("bound-failure-leaves-events", parsed.gate_exit, Some(1));
                    expect_eq!(
                        "bound-failure-leaves-events",
                        parsed.events_unchanged,
                        Some(true)
                    );
                } else {
                    expect_eq!(
                        "bound-gate-with-asset-verdicts",
                        matches!(parsed.gate_exit, Some(0) | Some(2)),
                        true
                    );
                    expect_eq!(
                        "bound-gate-records-record-asset",
                        parsed.gate_recorded_asset.clone(),
                        parsed.gate_expected_asset.clone()
                    );
                }
            }
            ZbAction::GateBoundCrossProgram => {
                expect_eq!("bound-failure-leaves-events", parsed.gate_exit, Some(1));
                expect_eq!(
                    "bound-failure-leaves-events",
                    parsed.events_unchanged,
                    Some(true)
                );
                expect_eq!(
                    "bound-failure-leaves-events",
                    parsed.bravo_events_unchanged,
                    Some(true)
                );
            }
            ZbAction::GateUnbound => {
                expect_eq!("unbound-gate-passes", parsed.gate_exit, Some(0));
                expect_eq!(
                    "unbound-gate-records-no-asset",
                    parsed.gate_recorded_asset.clone(),
                    None::<String>
                );
            }
            _ => {}
        }
        if verdict {
            w.state.gate_events += 1;
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, ZbGateState>) -> Result<(), Failure> {
        let app = w.app::<ZbGateApp>("zb");
        expect_eq!("doctor-clean", app.doctor_errors, 0);
        expect_eq!(
            "gate-events-count",
            app.gate_events,
            w.state.gate_events as usize
        );
        expect_eq!(
            "cross-program-no-bravo-gate-event",
            app.bravo_gate_events,
            0
        );
        expect_eq!(
            "bound-record-assets-visible",
            app.finding_exists,
            w.state.finding_acme.is_some()
        );
        expect_eq!(
            "bound-record-assets-visible",
            app.finding_asset.clone(),
            w.state.finding_acme.clone().flatten()
        );
        expect_eq!(
            "bound-record-assets-visible",
            app.hunt_exists,
            w.state.hunt.is_some()
        );
        expect_eq!(
            "bound-record-assets-visible",
            app.hunt_asset.clone(),
            w.state.hunt.clone().and_then(|(_, a)| a)
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZbGcSnap {
    pub doctor_errors: usize,
    pub build_exists: bool,
    pub sentinel_exists: bool,
    pub evidence_exists: bool,
    pub inode_equal: bool,
    pub registry_entries: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ZbGcState {
    pub platform_added: bool,
    pub program_added: bool,
    pub finding_created: bool,
    pub terminated: bool,
    pub dedup_done: bool,
    pub swept: bool,
    pub registry_done: bool,
}

pub struct ZbGcApp {
    zb: PathBuf,
    root: PathBuf,
    trial: PathBuf,
    home: PathBuf,
    doctor_errors: usize,
    build_exists: bool,
    sentinel_exists: bool,
    evidence_exists: bool,
    inode_equal: bool,
    registry_entries: usize,
}

impl ZbGcApp {
    fn refresh(&mut self) -> Result<(), Failure> {
        let text = run_ok_zb(
            &self.zb,
            &self.root,
            &self.home,
            &self.trial,
            "doctor",
            &["doctor", "--json"],
        )?;
        let value: Value = serde_json::from_str(&text).map_err(|e| {
            Failure::assert("doctor-json", format!("doctor --json is not JSON: {e}"))
        })?;
        self.doctor_errors = value
            .get("errors")
            .and_then(|e| e.as_array())
            .map(|e| e.len())
            .unwrap_or(usize::MAX);
        let dir = gc_finding_dir(&self.root);
        self.build_exists = dir.join(".scratch/node_modules/pkg/index.js").is_file();
        self.sentinel_exists = dir.join(".scratch/node_modules/REPORT.md").is_file();
        self.evidence_exists = dir.join(".scratch/evidence/payload.txt").is_file();
        self.inode_equal = gc_inode_equal(
            &dir.join(".scratch/payload/dup-a.bin"),
            &dir.join(".scratch/captures/dup-b.bin"),
        );
        self.registry_entries = std::fs::read_to_string(self.trial.join("cache/registry.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|v| v.get("entries").and_then(|e| e.as_array()).map(|a| a.len()))
            .unwrap_or(0);
        Ok(())
    }
}

pub struct ZbGcHost;

impl Host for ZbGcHost {
    type App = ZbGcApp;
    type Action = ZbAction;
    type Reply = ZbReply;
    type Snap = ZbGcSnap;

    fn open(&self, ctx: &HostCtx) -> Result<ZbGcApp, Failure> {
        let zb = zb_binary().ok_or_else(|| {
            Failure::assert(
                "zb-binary",
                "zb binary not found (build zb first or set ZB_BINARY_PATH)",
            )
        })?;
        let n = TRIAL_COUNTER.fetch_add(1, Ordering::SeqCst);
        let trial = model_base().join(format!("{}-{}-{}", ctx.seed, std::process::id(), n));
        let home = trial.join("home");
        let root = trial.join("store");
        std::fs::create_dir_all(&home).map_err(|e| {
            Failure::assert("open", format!("cannot create {}: {e}", home.display()))
        })?;
        let mut app = ZbGcApp {
            zb,
            root,
            trial,
            home,
            doctor_errors: 0,
            build_exists: false,
            sentinel_exists: false,
            evidence_exists: false,
            inode_equal: false,
            registry_entries: 0,
        };
        run_ok_zb(
            &app.zb,
            &app.root,
            &app.home,
            &app.trial,
            "zb-init",
            &["init"],
        )?;
        app.refresh()?;
        Ok(app)
    }

    fn act(&self, app: &mut ZbGcApp, action: ZbAction, _ctx: &HostCtx) -> Result<ZbReply, Failure> {
        let reply = apply_action(&app.zb, &app.root, &app.home, &app.trial, &action)?;
        app.refresh()?;
        Ok(reply)
    }

    fn observe(&self, app: &ZbGcApp, _ctx: &HostCtx) -> Option<ZbGcSnap> {
        Some(ZbGcSnap {
            doctor_errors: app.doctor_errors,
            build_exists: app.build_exists,
            sentinel_exists: app.sentinel_exists,
            evidence_exists: app.evidence_exists,
            inode_equal: app.inode_equal,
            registry_entries: app.registry_entries,
        })
    }

    fn close(&self, app: ZbGcApp, _ctx: &HostCtx) {
        let _ = std::fs::remove_dir_all(&app.trial);
    }
}

/// GC invariants against the real zb binary: plan writes nothing,
/// dedup preserves bytes on one inode and reclaims 0 on rerun, and
/// sweep of the build category deletes build output while keep-list
/// sentinels (a REPORT.md inside the swept dir, evidence payloads)
/// survive. Plant proof in the lane report: dropping REPORT.md from
/// the keep-list fails the sweep reply and check invariants.
pub struct ZbGcTest;

impl Test for ZbGcTest {
    type State = ZbGcState;
    type Action = ZbAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "zb-gc".to_owned(),
            description: Some(
                "zb gc plan no-write, dedup inode, and sweep keep-list against the real zb binary"
                    .to_owned(),
            ),
            max_steps: Some(14),
            bug: None,
            services: None,
            hosts: vec!["zb".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("zb", ZbGcHost)
    }

    fn state(&self) -> ZbGcState {
        ZbGcState::default()
    }

    fn choices(&self, w: &World<'_, ZbGcState>) -> Vec<Choice<ZbAction>> {
        if !w.state.platform_added {
            return vec![Choice::exact(ZbAction::PlatformAdd)];
        }
        if !w.state.program_added {
            return vec![Choice::exact(ZbAction::ProgramAdd)];
        }
        if !w.state.finding_created {
            return vec![Choice::exact(ZbAction::GcSetupFinding)];
        }
        let mut choices = vec![Choice::exact(ZbAction::GcPlan).weight(2)];
        if !w.state.registry_done {
            choices.push(Choice::exact(ZbAction::GcRegistryRoundtrip).weight(2));
        }
        if !w.state.terminated {
            choices.push(Choice::exact(ZbAction::GcTerminateFinding).weight(2));
        } else {
            if !w.state.dedup_done {
                choices.push(Choice::exact(ZbAction::GcDedup).weight(2));
            }
            if !w.state.swept {
                choices.push(Choice::exact(ZbAction::GcSweepDryRun));
                choices.push(Choice::exact(ZbAction::GcSweepBuild).weight(2));
                choices.push(Choice::exact(ZbAction::GcSweepNoCategory));
            }
        }
        choices
    }

    fn act(&self, w: &mut World<'_, ZbGcState>, action: ZbAction) -> Result<(), Failure> {
        match &action {
            ZbAction::PlatformAdd => w.state.platform_added = true,
            ZbAction::ProgramAdd => w.state.program_added = true,
            ZbAction::GcSetupFinding => w.state.finding_created = true,
            ZbAction::GcTerminateFinding => w.state.terminated = true,
            ZbAction::GcDedup => w.state.dedup_done = true,
            ZbAction::GcSweepBuild => w.state.swept = true,
            ZbAction::GcRegistryRoundtrip => w.state.registry_done = true,
            _ => {}
        }
        w.send("zb", action);
        Ok(())
    }

    fn reply(
        &self,
        _w: &mut World<'_, ZbGcState>,
        sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let action: ZbAction = serde_json::from_value(sent.action.clone()).map_err(|e| {
            Failure::assert(
                "reply-decode",
                format!("sent action is not a ZbAction: {e}"),
            )
        })?;
        let parsed: ZbReply = serde_json::from_value(reply).map_err(|e| {
            Failure::assert("gc-reply-decode", format!("gc reply is not a ZbReply: {e}"))
        })?;
        match action {
            ZbAction::GcPlan => {
                expect_eq!(
                    "gc-plan-writes-nothing",
                    parsed.gc_plan_unchanged,
                    Some(true)
                );
                expect_eq!(
                    "gc-plan-sees-duplicates",
                    matches!(parsed.gc_dup_groups, Some(n) if n >= 1),
                    true
                );
            }
            ZbAction::GcDedup => {
                expect_eq!(
                    "gc-dedup-reclaims-once",
                    matches!(parsed.gc_dedup_reclaimed, Some(n) if n > 0),
                    true
                );
                expect_eq!("gc-dedup-idempotent", parsed.gc_second_reclaimed, Some(0));
                expect_eq!("gc-dedup-one-inode", parsed.gc_inode_equal, Some(true));
                expect_eq!(
                    "gc-dedup-preserves-bytes",
                    parsed.gc_bytes_preserved,
                    Some(true)
                );
            }
            ZbAction::GcSweepDryRun => {
                expect_eq!(
                    "gc-sweep-dry-run-keeps-build",
                    parsed.gc_build_exists,
                    Some(true)
                );
                expect_eq!(
                    "gc-sweep-dry-run-keeps-sentinel",
                    parsed.gc_sentinel_exists,
                    Some(true)
                );
            }
            ZbAction::GcSweepBuild => {
                expect_eq!(
                    "gc-sweep-deletes-build",
                    parsed.gc_build_exists,
                    Some(false)
                );
                expect_eq!(
                    "gc-sweep-keeps-sentinel",
                    parsed.gc_sentinel_exists,
                    Some(true)
                );
                expect_eq!(
                    "gc-sweep-keeps-evidence",
                    parsed.gc_evidence_exists,
                    Some(true)
                );
            }
            ZbAction::GcRegistryRoundtrip => {
                expect_eq!(
                    "gc-registry-three-entries",
                    parsed.gc_registry_entries,
                    Some(3)
                );
                expect_eq!(
                    "gc-registry-url-variants-one-hash",
                    parsed.gc_registry_hash_equal,
                    Some(true)
                );
                expect_eq!(
                    "gc-registry-pinned-never-eligible",
                    parsed.gc_registry_pinned_not_eligible,
                    Some(true)
                );
                expect_eq!(
                    "gc-registry-upsert-head-pin-preserved",
                    parsed.gc_registry_head_updated,
                    Some(true)
                );
            }
            ZbAction::GcSweepNoCategory => {
                expect_eq!(
                    "gc-sweep-no-category-refused",
                    parsed.gc_refused,
                    Some(true)
                );
                expect_eq!(
                    "gc-sweep-refusal-keeps-build",
                    parsed.gc_build_exists,
                    Some(true)
                );
            }
            _ => {}
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, ZbGcState>) -> Result<(), Failure> {
        let app = w.app::<ZbGcApp>("zb");
        expect_eq!("doctor-clean", app.doctor_errors, 0);
        if w.state.finding_created {
            expect_eq!("gc-sentinel-survives", app.sentinel_exists, true);
            expect_eq!("gc-evidence-survives", app.evidence_exists, true);
            expect_eq!(
                "gc-build-presence-matches-model",
                app.build_exists,
                !w.state.swept
            );
        }
        if w.state.dedup_done {
            expect_eq!("gc-dedup-inode-in-check", app.inode_equal, true);
        }
        expect_eq!(
            "gc-registry-entries-match-model",
            app.registry_entries,
            if w.state.registry_done { 3 } else { 0 }
        );
        Ok(())
    }
}

// ---------------------------------------------------------------- lane claims

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum LaneExpect {
    #[default]
    None,
    ClaimOk,
    ClaimRefused,
    HeartbeatOk,
    HeartbeatFenced,
    ReleaseOk,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ZbLaneState {
    pub opened: bool,
    pub holder: Option<String>,
    pub expired: bool,
    pub attempt: u32,
    pub nonce: Option<String>,
    pub stale_nonce: Option<String>,
    pub claims: u32,
    pub expire_events: u32,
    pub fences: u32,
    pub expect: LaneExpect,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZbLaneSnap {
    pub doctor_errors: usize,
    pub lane_exists: bool,
    pub holder: Option<String>,
    pub attempt: Option<i64>,
    pub nonce: Option<String>,
    pub state: Option<String>,
    pub event_claims: i64,
    pub event_expires: i64,
}

pub struct ZbLaneApp {
    zb: PathBuf,
    root: PathBuf,
    trial: PathBuf,
    home: PathBuf,
    hunt: String,
    doctor_errors: usize,
    lane_exists: bool,
    holder: Option<String>,
    attempt: Option<i64>,
    nonce: Option<String>,
    state: Option<String>,
    event_claims: i64,
    event_expires: i64,
}

impl ZbLaneApp {
    fn record_path(&self) -> PathBuf {
        self.root.join("lanes").join(&self.hunt).join("video.json")
    }

    fn refresh(&mut self) -> Result<(), Failure> {
        let text = run_ok_zb(
            &self.zb,
            &self.root,
            &self.home,
            &self.trial,
            "doctor",
            &["doctor", "--json"],
        )?;
        let value: Value = serde_json::from_str(&text).map_err(|e| {
            Failure::assert("doctor-json", format!("doctor --json is not JSON: {e}"))
        })?;
        self.doctor_errors = value
            .get("errors")
            .and_then(|e| e.as_array())
            .map(|e| e.len())
            .unwrap_or(usize::MAX);
        let record = read_record(&self.record_path());
        self.lane_exists = self.record_path().is_file();
        let claim = record
            .as_ref()
            .and_then(|r| r.get("claim"))
            .filter(|c| !c.is_null());
        self.holder = claim
            .and_then(|c| c.get("agent"))
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        self.attempt = claim
            .and_then(|c| c.get("attempt"))
            .and_then(|v| v.as_i64());
        self.nonce = claim
            .and_then(|c| c.get("nonce"))
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        self.state = record
            .as_ref()
            .and_then(|r| r.get("state"))
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        self.event_claims = 0;
        self.event_expires = 0;
        let events =
            std::fs::read_to_string(self.root.join("lanes/events.jsonl")).unwrap_or_default();
        for line in events.lines() {
            let Ok(event) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            match event.get("action").and_then(|a| a.as_str()) {
                Some("claim") => self.event_claims += 1,
                Some("expire") => self.event_expires += 1,
                _ => {}
            }
        }
        Ok(())
    }
}

fn hunt_component(root: &Path) -> Result<String, Failure> {
    hunt_names(root)
        .into_iter()
        .next()
        .ok_or_else(|| Failure::assert("hunt-component", "hunt record missing"))
}

fn parts_records(root: &Path, hunt: &str) -> Vec<Value> {
    let dir = root.join("lanes").join(hunt);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return vec![];
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter(|name| name.contains("-p") && name.ends_with(".json"))
        .collect();
    names.sort();
    names
        .iter()
        .filter_map(|name| read_record(&dir.join(name)))
        .collect()
}

fn part_record(root: &Path, hunt: &str, index: i64) -> Option<Value> {
    read_record(
        &root
            .join("lanes")
            .join(hunt)
            .join(format!("video-p{}-2.json", index)),
    )
}

fn claim_nonce(record_path: &Path) -> Option<String> {
    read_record(record_path)
        .and_then(|record| record.get("claim").cloned())
        .filter(|claim| !claim.is_null())
        .and_then(|claim| {
            claim
                .get("nonce")
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        })
}

fn media_dir(root: &Path) -> PathBuf {
    root.join("findings/hackerone/acme/media")
}
fn apply_lane(
    zb: &Path,
    root: &Path,
    home: &Path,
    trial: &Path,
    action: &ZbAction,
) -> Result<ZbReply, Failure> {
    let hunt = hunt_component(root)?;
    let record_path = root.join("lanes").join(&hunt).join("video.json");
    let record = read_record(&record_path);
    let claim = record
        .as_ref()
        .and_then(|r| r.get("claim"))
        .filter(|c| !c.is_null());
    let mut reply = ZbReply {
        lane_exists: Some(record_path.is_file()),
        lane_holder: claim
            .and_then(|c| c.get("agent"))
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        lane_attempt: claim
            .and_then(|c| c.get("attempt"))
            .and_then(|v| v.as_i64()),
        lane_nonce: claim
            .and_then(|c| c.get("nonce"))
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        lane_state: record
            .as_ref()
            .and_then(|r| r.get("state"))
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        ..Default::default()
    };
    let lane_id = format!("{}/video", hunt);
    match action {
        ZbAction::LaneOpen => {
            run_ok_zb(
                zb,
                root,
                home,
                trial,
                "lane-open",
                &["lane", "open", "lane1", "--kind", "video"],
            )?;
        }
        ZbAction::LaneClaim { agent } => {
            let out = run_zb(
                zb,
                root,
                home,
                trial,
                &[
                    "lane", "claim", &lane_id, "--agent", agent, "--ttl", "1h", "--json",
                ],
            )?;
            let stdout = String::from_utf8_lossy(&out.stdout).to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            reply.lane_claim_ok = Some(out.status.success());
            reply.lane_claimed_by = Some(!out.status.success() && stderr.contains("claimed by"));
            if out.status.success() {
                let value: Value = serde_json::from_str(&stdout).map_err(|e| {
                    Failure::assert(
                        "lane-claim-json",
                        format!("lane claim --json is not JSON: {e}"),
                    )
                })?;
                reply.lane_attempt = value.get("attempt").and_then(|v| v.as_i64());
                reply.lane_nonce = value
                    .get("nonce")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                reply.lane_holder = value
                    .get("agent")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
            }
        }
        ZbAction::LaneHeartbeat { nonce } => {
            let out = run_zb(
                zb,
                root,
                home,
                trial,
                &["lane", "heartbeat", &lane_id, "--nonce", nonce],
            )?;
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            reply.lane_claim_ok = Some(out.status.success());
            reply.lane_fenced =
                Some(!out.status.success() && stderr.contains("claim lost (fenced)"));
        }
        ZbAction::LaneExpire => {
            if let Some(mut value) = record {
                let lease = stdout_of(
                    "date",
                    &["-u", "-d", "-5 seconds", "+%Y-%m-%dT%H:%M:%SZ"],
                    "",
                )?;
                if let Some(claim) = value.get_mut("claim").and_then(|c| c.as_object_mut()) {
                    claim.insert(
                        "lease_until".to_string(),
                        Value::String(lease.trim().to_string()),
                    );
                }
                if let Some(parent) = record_path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        Failure::assert("lane-expire", format!("create {}: {e}", parent.display()))
                    })?;
                }
                std::fs::write(
                    &record_path,
                    serde_json::to_vec_pretty(&value).unwrap_or_default(),
                )
                .map_err(|e| {
                    Failure::assert(
                        "lane-expire",
                        format!("write {}: {e}", record_path.display()),
                    )
                })?;
            }
        }
        ZbAction::LaneRelease { nonce } => {
            let out = run_zb(
                zb,
                root,
                home,
                trial,
                &["lane", "release", &lane_id, "--nonce", nonce],
            )?;
            reply.lane_claim_ok = Some(out.status.success());
        }
        ZbAction::LaneOpenParts => {
            run_ok_zb(
                zb,
                root,
                home,
                trial,
                "lane-open-parts",
                &["lane", "open", "lane1", "--kind", "video", "--parts", "2"],
            )?;
            let parent = read_record(&root.join("lanes").join(&hunt).join("video.json"));
            let parts = parts_records(root, &hunt);
            reply.lane_exists = Some(parent.is_some());
            reply.lane_parent_parts_total = Some(parts.len() as i64);
            reply.lane_parent_state = parent
                .as_ref()
                .and_then(|r| r.get("state"))
                .and_then(|v| v.as_str())
                .map(str::to_owned);
        }
        ZbAction::LaneClaimPart { index, agent } => {
            let lane = format!("{}/video#{}/2", hunt, index);
            let out = run_zb(
                zb,
                root,
                home,
                trial,
                &[
                    "lane", "claim", &lane, "--agent", agent, "--ttl", "1h", "--json",
                ],
            )?;
            let stdout = String::from_utf8_lossy(&out.stdout).to_string();
            reply.lane_claim_ok = Some(out.status.success());
            if out.status.success() {
                let value: Value = serde_json::from_str(&stdout).map_err(|e| {
                    Failure::assert(
                        "part-claim-json",
                        format!("part claim --json is not JSON: {e}"),
                    )
                })?;
                reply.lane_nonce = value
                    .get("nonce")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
            }
            reply.lane_part_state = part_record(root, &hunt, *index)
                .and_then(|r| r.get("state").and_then(|v| v.as_str()).map(str::to_owned));
        }
        ZbAction::LaneReleasePart {
            index,
            nonce,
            outcome,
        } => {
            let lane = format!("{}/video#{}/2", hunt, index);
            let out = run_zb(
                zb,
                root,
                home,
                trial,
                &[
                    "lane",
                    "release",
                    &lane,
                    "--nonce",
                    nonce,
                    "--outcome",
                    outcome,
                ],
            )?;
            reply.lane_claim_ok = Some(out.status.success());
            reply.lane_part_state = part_record(root, &hunt, *index)
                .and_then(|r| r.get("state").and_then(|v| v.as_str()).map(str::to_owned));
            reply.lane_parent_state =
                read_record(&root.join("lanes").join(&hunt).join("video.json"))
                    .and_then(|r| r.get("state").and_then(|v| v.as_str()).map(str::to_owned));
            reply.lane_parent_parts_done = Some(
                parts_records(root, &hunt)
                    .iter()
                    .filter(|r| r.get("state").and_then(|v| v.as_str()) == Some("done"))
                    .count() as i64,
            );
        }
        ZbAction::LaneClaimParent => {
            let lane = format!("{}/video", hunt);
            let out = run_zb(
                zb,
                root,
                home,
                trial,
                &["lane", "claim", &lane, "--agent", "c/video"],
            )?;
            reply.lane_claim_ok = Some(out.status.success());
        }
        ZbAction::LaneOpenMedia => {
            run_ok_zb(
                zb,
                root,
                home,
                trial,
                "finding-new",
                &[
                    "finding",
                    "new",
                    "hackerone/acme/media",
                    "--title",
                    "Media",
                    "--hunt",
                    "lane1",
                ],
            )?;
            let dir = media_dir(root);
            std::fs::create_dir_all(&dir).map_err(|e| {
                Failure::assert("media-open", format!("create {}: {e}", dir.display()))
            })?;
            std::fs::write(dir.join("FORM.md"), "form v1\n")
                .map_err(|e| Failure::assert("media-open", format!("write FORM.md: {e}")))?;
            run_ok_zb(
                zb,
                root,
                home,
                trial,
                "lane-open-media",
                &[
                    "lane",
                    "open",
                    "lane1",
                    "--kind",
                    "video",
                    "--input",
                    "findings/hackerone/acme/media/FORM.md",
                    "--output",
                    "findings/hackerone/acme/media/FORM.md",
                ],
            )?;
        }
        ZbAction::LaneMaterialize => {
            let nonce = claim_nonce(&record_path).unwrap_or_default();
            let work = trial.join("work");
            let out = run_zb(
                zb,
                root,
                home,
                trial,
                &[
                    "lane",
                    "materialize",
                    &lane_id,
                    "--nonce",
                    &nonce,
                    "--to",
                    work.to_str().unwrap_or_default(),
                ],
            )?;
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            reply.lane_claim_ok = Some(out.status.success());
            reply.lane_refused = Some(!out.status.success());
            reply.lane_refusal_hash =
                Some(!out.status.success() && stderr.contains("hash mismatch"));
            reply.lane_work_content =
                std::fs::read_to_string(work.join("findings/hackerone/acme/media/FORM.md")).ok();
        }
        ZbAction::LaneTamperStore => {
            std::fs::write(media_dir(root).join("FORM.md"), "tampered\n")
                .map_err(|e| Failure::assert("media-tamper", format!("write FORM.md: {e}")))?;
        }
        ZbAction::LaneRestoreStore => {
            std::fs::write(media_dir(root).join("FORM.md"), "form v1\n")
                .map_err(|e| Failure::assert("media-restore", format!("write FORM.md: {e}")))?;
        }
        ZbAction::LaneEditAndSubmit => {
            let nonce = claim_nonce(&record_path).unwrap_or_default();
            let work = trial.join("work");
            std::fs::write(
                work.join("findings/hackerone/acme/media/FORM.md"),
                "form v2\n",
            )
            .map_err(|e| Failure::assert("media-edit", format!("write FORM.md: {e}")))?;
            let out = run_zb(
                zb,
                root,
                home,
                trial,
                &[
                    "lane",
                    "submit",
                    &lane_id,
                    "--nonce",
                    &nonce,
                    "--from",
                    work.to_str().unwrap_or_default(),
                ],
            )?;
            reply.lane_claim_ok = Some(out.status.success());
            reply.lane_store_content =
                std::fs::read_to_string(media_dir(root).join("FORM.md")).ok();
        }
        ZbAction::LaneTamperLocalAndSubmit => {
            let nonce = claim_nonce(&record_path).unwrap_or_default();
            let work = trial.join("work");
            std::fs::write(
                work.join("findings/hackerone/acme/media/FORM.md"),
                "form v3\n",
            )
            .map_err(|e| Failure::assert("media-edit", format!("write FORM.md: {e}")))?;
            let out = run_zb(
                zb,
                root,
                home,
                trial,
                &[
                    "lane",
                    "submit",
                    &lane_id,
                    "--nonce",
                    &nonce,
                    "--from",
                    work.to_str().unwrap_or_default(),
                ],
            )?;
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            reply.lane_refused = Some(!out.status.success());
            reply.lane_refusal_hash =
                Some(!out.status.success() && stderr.contains("hash mismatch"));
            reply.lane_store_content =
                std::fs::read_to_string(media_dir(root).join("FORM.md")).ok();
        }
        _ => {}
    }
    Ok(reply)
}

pub struct ZbLaneHost;

impl Host for ZbLaneHost {
    type App = ZbLaneApp;
    type Action = ZbAction;
    type Reply = ZbReply;
    type Snap = ZbLaneSnap;

    fn open(&self, ctx: &HostCtx) -> Result<ZbLaneApp, Failure> {
        let zb = zb_binary().ok_or_else(|| {
            Failure::assert(
                "zb-binary",
                "zb binary not found (build zb first or set ZB_BINARY_PATH)",
            )
        })?;
        let n = TRIAL_COUNTER.fetch_add(1, Ordering::SeqCst);
        let trial = model_base().join(format!("{}-{}-{}", ctx.seed, std::process::id(), n));
        let home = trial.join("home");
        let root = trial.join("store");
        std::fs::create_dir_all(&home).map_err(|e| {
            Failure::assert("open", format!("cannot create {}: {e}", home.display()))
        })?;
        let mut app = ZbLaneApp {
            zb,
            root,
            trial,
            home,
            hunt: String::new(),
            doctor_errors: 0,
            lane_exists: false,
            holder: None,
            attempt: None,
            nonce: None,
            state: None,
            event_claims: 0,
            event_expires: 0,
        };
        run_ok_zb(
            &app.zb,
            &app.root,
            &app.home,
            &app.trial,
            "zb-init",
            &["init"],
        )?;
        run_ok_zb(
            &app.zb,
            &app.root,
            &app.home,
            &app.trial,
            "program-add",
            &["program", "add", "hackerone/acme", "--name", "Acme"],
        )?;
        run_ok_zb(
            &app.zb,
            &app.root,
            &app.home,
            &app.trial,
            "hunt-add",
            &["hunt", "add", "lane1", "--program", "acme"],
        )?;
        app.hunt = hunt_names(&app.root)
            .into_iter()
            .next()
            .ok_or_else(|| Failure::assert("open", "hunt record missing"))?;
        app.refresh()?;
        Ok(app)
    }

    fn act(
        &self,
        app: &mut ZbLaneApp,
        action: ZbAction,
        _ctx: &HostCtx,
    ) -> Result<ZbReply, Failure> {
        let reply = apply_lane(&app.zb, &app.root, &app.home, &app.trial, &action)?;
        app.refresh()?;
        Ok(reply)
    }

    fn observe(&self, app: &ZbLaneApp, _ctx: &HostCtx) -> Option<ZbLaneSnap> {
        Some(ZbLaneSnap {
            doctor_errors: app.doctor_errors,
            lane_exists: app.lane_exists,
            holder: app.holder.clone(),
            attempt: app.attempt,
            nonce: app.nonce.clone(),
            state: app.state.clone(),
            event_claims: app.event_claims,
            event_expires: app.event_expires,
        })
    }

    fn close(&self, app: ZbLaneApp, _ctx: &HostCtx) {
        let _ = std::fs::remove_dir_all(&app.trial);
    }
}

/// Lane claim invariants against the real zb binary: one holder at a time,
/// an attempt that increases on every takeover, a nonce that fences the old
/// holder after an expired lease is taken over, and an event log where every
/// claim and expire is written exactly once. Plant proof: returning success
/// from a contended claim, or accepting the old nonce after takeover, fails
/// the reply expectations.
pub struct ZbLaneTest;

impl Test for ZbLaneTest {
    type State = ZbLaneState;
    type Action = ZbAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "zb-lane-claims".to_owned(),
            description: Some(
                "Claim exclusivity, attempt monotonicity and nonce fencing on lanes".to_owned(),
            ),
            max_steps: Some(12),
            bug: None,
            services: None,
            hosts: vec!["zb".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("zb", ZbLaneHost)
    }

    fn state(&self) -> ZbLaneState {
        ZbLaneState::default()
    }

    fn choices(&self, w: &World<'_, ZbLaneState>) -> Vec<Choice<ZbAction>> {
        if !w.state.opened {
            return vec![Choice::exact(ZbAction::LaneOpen)];
        }
        let mut choices = vec![];
        match &w.state.holder {
            None => {
                choices.push(Choice::exact(ZbAction::LaneClaim {
                    agent: "a/video".to_owned(),
                }));
                choices.push(Choice::exact(ZbAction::LaneClaim {
                    agent: "b/video".to_owned(),
                }));
            }
            Some(_) if w.state.expired => {
                choices.push(Choice::exact(ZbAction::LaneClaim {
                    agent: "b/video".to_owned(),
                }));
                choices.push(Choice::exact(ZbAction::LaneRelease {
                    nonce: w.state.nonce.clone().unwrap_or_default(),
                }));
            }
            Some(_) => {
                choices.push(Choice::exact(ZbAction::LaneClaim {
                    agent: "b/video".to_owned(),
                }));
                choices.push(Choice::exact(ZbAction::LaneHeartbeat {
                    nonce: w.state.nonce.clone().unwrap_or_default(),
                }));
                choices.push(Choice::exact(ZbAction::LaneExpire));
                choices.push(Choice::exact(ZbAction::LaneRelease {
                    nonce: w.state.nonce.clone().unwrap_or_default(),
                }));
            }
        }
        if w.state.stale_nonce.is_some() {
            choices.push(Choice::exact(ZbAction::LaneHeartbeat {
                nonce: w.state.stale_nonce.clone().unwrap_or_default(),
            }));
        }
        choices
    }

    fn act(&self, w: &mut World<'_, ZbLaneState>, action: ZbAction) -> Result<(), Failure> {
        match &action {
            ZbAction::LaneOpen => w.state.opened = true,
            ZbAction::LaneClaim { agent } => {
                if w.state.holder.is_some() && !w.state.expired {
                    w.state.expect = LaneExpect::ClaimRefused;
                } else {
                    w.state.expect = LaneExpect::ClaimOk;
                    if w.state.holder.is_some() {
                        w.state.expire_events += 1;
                    }
                    w.state.holder = Some(agent.clone());
                    w.state.attempt += 1;
                    w.state.claims += 1;
                    w.state.stale_nonce = w.state.nonce.take();
                    w.state.expired = false;
                }
            }
            ZbAction::LaneHeartbeat { nonce } => {
                w.state.expect = if w.state.holder.is_some()
                    && w.state.nonce.as_deref() == Some(nonce.as_str())
                {
                    LaneExpect::HeartbeatOk
                } else {
                    LaneExpect::HeartbeatFenced
                };
            }
            ZbAction::LaneExpire => w.state.expired = true,
            ZbAction::LaneRelease { .. } => {
                w.state.expect = LaneExpect::ReleaseOk;
                w.state.stale_nonce = w.state.nonce.take();
                w.state.holder = None;
            }
            _ => {}
        }
        w.send("zb", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, ZbLaneState>,
        sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let _action: ZbAction = serde_json::from_value(sent.action.clone()).map_err(|e| {
            Failure::assert(
                "reply-decode",
                format!("sent action is not a ZbAction: {e}"),
            )
        })?;
        let parsed: ZbReply = serde_json::from_value(reply).map_err(|e| {
            Failure::assert(
                "lane-reply-decode",
                format!("lane reply is not a ZbReply: {e}"),
            )
        })?;
        match w.state.expect {
            LaneExpect::ClaimOk => {
                expect_eq!("claim-succeeds-when-free", parsed.lane_claim_ok, Some(true));
                expect_eq!(
                    "claim-attempt-increases",
                    parsed.lane_attempt,
                    Some(w.state.attempt as i64)
                );
                let nonce = parsed.lane_nonce.clone().ok_or_else(|| {
                    Failure::assert("claim-nonce", "a successful claim returns its nonce")
                })?;
                expect_eq!(
                    "claim-nonce-fresh",
                    w.state.stale_nonce.as_deref() != Some(nonce.as_str()),
                    true
                );
                w.state.nonce = Some(nonce);
            }
            LaneExpect::ClaimRefused => {
                expect_eq!("held-claim-refused", parsed.lane_claim_ok, Some(false));
                expect_eq!(
                    "held-claim-names-holder",
                    parsed.lane_claimed_by,
                    Some(true)
                );
            }
            LaneExpect::HeartbeatOk => {
                expect_eq!("current-nonce-heartbeats", parsed.lane_claim_ok, Some(true));
                expect_eq!("current-nonce-not-fenced", parsed.lane_fenced, Some(false));
            }
            LaneExpect::HeartbeatFenced => {
                expect_eq!("stale-nonce-refused", parsed.lane_claim_ok, Some(false));
                expect_eq!("stale-nonce-fenced", parsed.lane_fenced, Some(true));
                w.state.fences += 1;
            }
            LaneExpect::ReleaseOk => {
                expect_eq!("release-succeeds", parsed.lane_claim_ok, Some(true));
            }
            LaneExpect::None => {}
        }
        w.state.expect = LaneExpect::None;
        Ok(())
    }

    fn check(&self, w: &World<'_, ZbLaneState>) -> Result<(), Failure> {
        let app = w.app::<ZbLaneApp>("zb");
        expect_eq!("lane-doctor-clean", app.doctor_errors, 0);
        expect_eq!("lane-record-presence", app.lane_exists, w.state.opened);
        if !w.state.opened {
            return Ok(());
        }
        match &w.state.holder {
            Some(holder) => {
                expect_eq!("one-holder", app.holder.clone(), Some(holder.clone()));
                expect_eq!("holder-attempt", app.attempt, Some(w.state.attempt as i64));
                expect_eq!("holder-nonce", app.nonce.clone(), w.state.nonce.clone());
                expect_eq!(
                    "holder-working-state",
                    matches!(app.state.as_deref(), Some("claimed") | Some("working")),
                    true
                );
            }
            None => {
                expect_eq!("free-lane-no-claim", app.holder.clone(), None::<String>);
                expect_eq!("free-lane-open", app.state.as_deref(), Some("open"));
            }
        }
        expect_eq!(
            "claim-events-match",
            app.event_claims,
            w.state.claims as i64
        );
        expect_eq!(
            "expire-events-match",
            app.event_expires,
            w.state.expire_events as i64
        );
        Ok(())
    }
}

// ---------------------------------------------------------------- part rollup

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum PartsExpect {
    #[default]
    None,
    OpenOk,
    ClaimOk(i64),
    ParentRefused,
    ReleaseOk(i64),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ZbLanePartsState {
    pub opened: bool,
    pub claimed: [bool; 2],
    pub nonces: [Option<String>; 2],
    pub done: [bool; 2],
    pub expect: PartsExpect,
}

/// Part lanes claim independently and the parent is coordination only: it
/// never takes a claim, its progress follows the parts, and it rolls up to
/// done exactly when both parts are done. Plant proof: skipping the rollup
/// leaves the parent open after the last part, failing the reply and check.
pub struct ZbLanePartsTest;

impl Test for ZbLanePartsTest {
    type State = ZbLanePartsState;
    type Action = ZbAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "zb-lane-parts".to_owned(),
            description: Some("Independent part claims and parent rollup".to_owned()),
            max_steps: Some(8),
            bug: None,
            services: None,
            hosts: vec!["zb".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("zb", ZbLaneHost)
    }

    fn state(&self) -> ZbLanePartsState {
        ZbLanePartsState::default()
    }

    fn choices(&self, w: &World<'_, ZbLanePartsState>) -> Vec<Choice<ZbAction>> {
        if !w.state.opened {
            return vec![Choice::exact(ZbAction::LaneOpenParts)];
        }
        if !w.state.claimed[0] {
            return vec![Choice::exact(ZbAction::LaneClaimPart {
                index: 1,
                agent: "a/video".to_owned(),
            })];
        }
        if !w.state.claimed[1] {
            return vec![Choice::exact(ZbAction::LaneClaimPart {
                index: 2,
                agent: "b/video".to_owned(),
            })];
        }
        if !w.state.done[0] {
            return vec![
                Choice::exact(ZbAction::LaneClaimParent),
                Choice::exact(ZbAction::LaneReleasePart {
                    index: 1,
                    nonce: w.state.nonces[0].clone().unwrap_or_default(),
                    outcome: "done".to_owned(),
                }),
            ];
        }
        if !w.state.done[1] {
            return vec![Choice::exact(ZbAction::LaneReleasePart {
                index: 2,
                nonce: w.state.nonces[1].clone().unwrap_or_default(),
                outcome: "done".to_owned(),
            })];
        }
        vec![]
    }

    fn act(&self, w: &mut World<'_, ZbLanePartsState>, action: ZbAction) -> Result<(), Failure> {
        match &action {
            ZbAction::LaneOpenParts => {
                w.state.opened = true;
                w.state.expect = PartsExpect::OpenOk;
            }
            ZbAction::LaneClaimPart { index, .. } => {
                w.state.claimed[*index as usize - 1] = true;
                w.state.expect = PartsExpect::ClaimOk(*index);
            }
            ZbAction::LaneClaimParent => w.state.expect = PartsExpect::ParentRefused,
            ZbAction::LaneReleasePart { index, .. } => {
                w.state.done[*index as usize - 1] = true;
                w.state.expect = PartsExpect::ReleaseOk(*index);
            }
            _ => {}
        }
        w.send("zb", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, ZbLanePartsState>,
        _sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let parsed: ZbReply = serde_json::from_value(reply).map_err(|e| {
            Failure::assert("parts-reply-decode", format!("reply is not a ZbReply: {e}"))
        })?;
        match w.state.expect {
            PartsExpect::OpenOk => {
                expect_eq!("parent-created", parsed.lane_exists, Some(true));
                expect_eq!("two-parts", parsed.lane_parent_parts_total, Some(2));
            }
            PartsExpect::ClaimOk(index) => {
                expect_eq!("part-claim-succeeds", parsed.lane_claim_ok, Some(true));
                let nonce = parsed.lane_nonce.clone().ok_or_else(|| {
                    Failure::assert("part-nonce", "a successful part claim returns its nonce")
                })?;
                w.state.nonces[index as usize - 1] = Some(nonce);
            }
            PartsExpect::ParentRefused => {
                expect_eq!("parent-claim-refused", parsed.lane_claim_ok, Some(false));
            }
            PartsExpect::ReleaseOk(_) => {
                expect_eq!("part-release-succeeds", parsed.lane_claim_ok, Some(true));
                expect_eq!(
                    "released-part-done",
                    parsed.lane_part_state.as_deref(),
                    Some("done")
                );
                let done = w.state.done.iter().filter(|d| **d).count() as i64;
                expect_eq!(
                    "parent-parts-done-matches",
                    parsed.lane_parent_parts_done,
                    Some(done)
                );
                if done == 2 {
                    expect_eq!(
                        "parent-rolls-up",
                        parsed.lane_parent_state.as_deref(),
                        Some("done")
                    );
                } else {
                    expect_eq!(
                        "parent-waits",
                        parsed.lane_parent_state.as_deref(),
                        Some("open")
                    );
                }
            }
            PartsExpect::None => {}
        }
        w.state.expect = PartsExpect::None;
        Ok(())
    }

    fn check(&self, w: &World<'_, ZbLanePartsState>) -> Result<(), Failure> {
        let app = w.app::<ZbLaneApp>("zb");
        expect_eq!("doctor-clean", app.doctor_errors, 0);
        if !w.state.opened {
            return Ok(());
        }
        let parent_path = app.root.join("lanes").join(&app.hunt).join("video.json");
        let parent = read_record(&parent_path)
            .ok_or_else(|| Failure::assert("parent-record", "split parent missing"))?;
        let done = w.state.done.iter().filter(|d| **d).count();
        expect_eq!(
            "parent-state-follows-parts",
            parent.get("state").and_then(|v| v.as_str()),
            Some(if done == 2 { "done" } else { "open" })
        );
        expect_eq!(
            "parent-has-no-claim",
            parent.get("claim").map(|c| c.is_null()).unwrap_or(true),
            true
        );
        if done == 2 {
            expect_eq!(
                "parent-rollup-note",
                parent.pointer("/result/note").and_then(|v| v.as_str()),
                Some("all 2 parts done")
            );
        } else if done == 1 {
            expect_eq!(
                "parent-progress",
                parent.pointer("/progress/percent").and_then(|v| v.as_i64()),
                Some(50)
            );
        }
        for index in 1..=2 {
            let part = part_record(&app.root, &app.hunt, index);
            let state = part
                .as_ref()
                .and_then(|p| p.get("state"))
                .and_then(|v| v.as_str());
            let expected = if w.state.done[index as usize - 1] {
                "done"
            } else if w.state.claimed[index as usize - 1] {
                "claimed"
            } else {
                "open"
            };
            expect_eq!("part-state-matches-model", state, Some(expected));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- media transfer

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum MediaExpect {
    #[default]
    None,
    ClaimOk,
    MaterializeOk,
    MaterializeRefused,
    SubmitOk,
    SubmitRefused,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ZbLaneMediaState {
    pub opened: bool,
    pub nonce: Option<String>,
    pub materialized: bool,
    pub tampered: bool,
    pub materialize_refused: bool,
    pub restored: bool,
    pub submitted: bool,
    pub local_tampered: bool,
    pub submit_refused: bool,
    pub expect: MediaExpect,
}

/// Materialize copies the manifest out intact, a changed store file is refused
/// with nothing copied, submit writes the edited output back and records its
/// hash, and a second submit with different bytes is refused with the store
/// unchanged. Plant proof: dropping either hash verification flips the
/// refusal expectations.
pub struct ZbLaneMediaTest;

impl Test for ZbLaneMediaTest {
    type State = ZbLaneMediaState;
    type Action = ZbAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "zb-lane-media".to_owned(),
            description: Some("Materialize/submit roundtrip with hash refusals".to_owned()),
            max_steps: Some(8),
            bug: None,
            services: None,
            hosts: vec!["zb".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("zb", ZbLaneHost)
    }

    fn state(&self) -> ZbLaneMediaState {
        ZbLaneMediaState::default()
    }

    fn choices(&self, w: &World<'_, ZbLaneMediaState>) -> Vec<Choice<ZbAction>> {
        if !w.state.opened {
            return vec![Choice::exact(ZbAction::LaneOpenMedia)];
        }
        if w.state.nonce.is_none() {
            return vec![Choice::exact(ZbAction::LaneClaim {
                agent: "a/video".to_owned(),
            })];
        }
        if !w.state.materialized {
            return vec![Choice::exact(ZbAction::LaneMaterialize)];
        }
        if !w.state.tampered {
            return vec![Choice::exact(ZbAction::LaneTamperStore)];
        }
        if !w.state.materialize_refused {
            return vec![Choice::exact(ZbAction::LaneMaterialize)];
        }
        if !w.state.restored {
            return vec![Choice::exact(ZbAction::LaneRestoreStore)];
        }
        if !w.state.submitted {
            return vec![Choice::exact(ZbAction::LaneEditAndSubmit)];
        }
        if !w.state.local_tampered {
            return vec![Choice::exact(ZbAction::LaneTamperLocalAndSubmit)];
        }
        vec![]
    }

    fn act(&self, w: &mut World<'_, ZbLaneMediaState>, action: ZbAction) -> Result<(), Failure> {
        match &action {
            ZbAction::LaneOpenMedia => w.state.opened = true,
            ZbAction::LaneClaim { .. } => w.state.expect = MediaExpect::ClaimOk,
            ZbAction::LaneMaterialize => {
                w.state.expect = if w.state.materialized {
                    MediaExpect::MaterializeRefused
                } else {
                    MediaExpect::MaterializeOk
                }
            }
            ZbAction::LaneTamperStore => w.state.tampered = true,
            ZbAction::LaneRestoreStore => w.state.restored = true,
            ZbAction::LaneEditAndSubmit => w.state.expect = MediaExpect::SubmitOk,
            ZbAction::LaneTamperLocalAndSubmit => {
                w.state.local_tampered = true;
                w.state.expect = MediaExpect::SubmitRefused;
            }
            _ => {}
        }
        w.send("zb", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, ZbLaneMediaState>,
        _sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let parsed: ZbReply = serde_json::from_value(reply).map_err(|e| {
            Failure::assert("media-reply-decode", format!("reply is not a ZbReply: {e}"))
        })?;
        match w.state.expect {
            MediaExpect::ClaimOk => {
                expect_eq!("media-claim-ok", parsed.lane_claim_ok, Some(true));
                w.state.nonce = parsed.lane_nonce.clone();
            }
            MediaExpect::MaterializeOk => {
                expect_eq!("materialize-ok", parsed.lane_claim_ok, Some(true));
                expect_eq!(
                    "materialized-content",
                    parsed.lane_work_content.as_deref(),
                    Some("form v1\n")
                );
                w.state.materialized = true;
            }
            MediaExpect::MaterializeRefused => {
                expect_eq!("materialize-refused", parsed.lane_refused, Some(true));
                expect_eq!(
                    "materialize-names-hash",
                    parsed.lane_refusal_hash,
                    Some(true)
                );
                expect_eq!(
                    "materialize-keeps-old-copy",
                    parsed.lane_work_content.as_deref(),
                    Some("form v1\n")
                );
                w.state.materialize_refused = true;
            }
            MediaExpect::SubmitOk => {
                expect_eq!("submit-ok", parsed.lane_claim_ok, Some(true));
                expect_eq!(
                    "submit-writes-back",
                    parsed.lane_store_content.as_deref(),
                    Some("form v2\n")
                );
                w.state.submitted = true;
            }
            MediaExpect::SubmitRefused => {
                expect_eq!("submit-refused", parsed.lane_refused, Some(true));
                expect_eq!("submit-names-hash", parsed.lane_refusal_hash, Some(true));
                expect_eq!(
                    "submit-writes-nothing",
                    parsed.lane_store_content.as_deref(),
                    Some("form v2\n")
                );
                w.state.submit_refused = true;
            }
            MediaExpect::None => {}
        }
        w.state.expect = MediaExpect::None;
        Ok(())
    }

    fn check(&self, w: &World<'_, ZbLaneMediaState>) -> Result<(), Failure> {
        let app = w.app::<ZbLaneApp>("zb");
        expect_eq!("doctor-clean", app.doctor_errors, 0);
        if !w.state.opened {
            return Ok(());
        }
        let store =
            std::fs::read_to_string(media_dir(&app.root).join("FORM.md")).unwrap_or_default();
        let expected = if w.state.submitted {
            "form v2\n"
        } else if w.state.tampered && !w.state.restored {
            "tampered\n"
        } else {
            "form v1\n"
        };
        expect_eq!("store-content-matches-model", store, expected.to_string());
        if w.state.materialized {
            let work = std::fs::read_to_string(
                app.trial
                    .join("work")
                    .join("findings/hackerone/acme/media/FORM.md"),
            )
            .unwrap_or_default();
            let expected = if w.state.local_tampered {
                "form v3\n"
            } else if w.state.submitted {
                "form v2\n"
            } else {
                "form v1\n"
            };
            expect_eq!("work-content-matches-model", work, expected.to_string());
        }
        if w.state.submitted {
            let record = read_record(&app.root.join("lanes").join(&app.hunt).join("video.json"))
                .unwrap_or(Value::Null);
            expect_eq!(
                "recorded-output-hash",
                record
                    .pointer("/outputs/0/sha256")
                    .and_then(|v| v.as_str())
                    .is_some(),
                true
            );
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServeAuth {
    Good,
    Missing,
    Bad,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServeAction {
    Initialize { auth: ServeAuth },
    ToolsList { auth: ServeAuth },
    CallPath { auth: ServeAuth },
    Notification { auth: ServeAuth },
    Malformed { auth: ServeAuth },
    ConcurrentPair,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServeReply {
    pub status: Option<u16>,
    pub protocol: Option<String>,
    pub tool_count: Option<usize>,
    pub path_contains_store: Option<bool>,
    pub is_error: Option<bool>,
    pub jsonrpc_error: Option<i64>,
    pub empty_body: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ServeSnap {
    pub alive: bool,
    pub good: usize,
    pub unauthorized: usize,
    pub accepted: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ServeState {
    pub initialized: bool,
    pub tools_listed: bool,
    pub path_called: bool,
    pub good: u32,
    pub unauthorized: u32,
    pub accepted: u32,
}

struct HttpReply {
    status: u16,
    body: String,
    session: Option<String>,
}

fn serve_http(port: u16, auth: Option<&str>, session: Option<&str>, body: &str) -> Result<HttpReply, Failure> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .map_err(|e| Failure::assert("serve-http", format!("connect 127.0.0.1:{port}: {e}")))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(20)));
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(value) = auth {
        request.push_str(&format!("Authorization: {value}\r\n"));
    }
    if let Some(value) = session {
        request.push_str(&format!("Mcp-Session-Id: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream
        .write_all(request.as_bytes())
        .map_err(|e| Failure::assert("serve-http", format!("write: {e}")))?;
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader
        .read_line(&mut status_line)
        .map_err(|e| Failure::assert("serve-http", format!("read status: {e}")))?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| {
            Failure::assert(
                "serve-http",
                format!("malformed status line: {}", status_line.trim()),
            )
        })?;
    let mut content_length = 0usize;
    let mut session: Option<String> = None;
    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| Failure::assert("serve-http", format!("read header: {e}")))?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("content-length:") {
            content_length = rest.trim().parse().unwrap_or(0);
        }
        if let Some(rest) = lower.strip_prefix("mcp-session-id:") {
            session = Some(rest.trim().to_string());
        }
    }
    let mut body_bytes = vec![0u8; content_length];
    reader
        .read_exact(&mut body_bytes)
        .map_err(|e| Failure::assert("serve-http", format!("read body: {e}")))?;
    Ok(HttpReply {
        status,
        body: String::from_utf8_lossy(&body_bytes).into_owned(),
        session,
    })
}

fn serve_request(action: &ServeAction, token: &str) -> (Option<String>, String) {
    let auth = |auth: ServeAuth| match auth {
        ServeAuth::Good => Some(format!("Bearer {token}")),
        ServeAuth::Missing => None,
        ServeAuth::Bad => Some("Bearer wrong-token".to_owned()),
    };
    match action {
        ServeAction::Initialize { auth: a } => (
            auth(*a),
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {"zb_api": {"protocol": zb_core::PROTOCOL_VERSION, "api": zb_core::API_VERSION, "min_protocol": zb_core::MIN_SUPPORTED_PROTOCOL, "max_protocol": zb_core::MAX_SUPPORTED_PROTOCOL}}}}).to_string(),
        ),
        ServeAction::ToolsList { auth: a } => (
            auth(*a),
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#.to_string(),
        ),
        ServeAction::CallPath { auth: a } => (
            auth(*a),
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_path","arguments":{}}}"#.to_string(),
        ),
        ServeAction::Notification { auth: a } => (
            auth(*a),
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.to_string(),
        ),
        ServeAction::Malformed { auth: a } => (auth(*a), "{not json".to_string()),
        ServeAction::ConcurrentPair => (None, "{}".to_string()),
    }
}

fn classify_serve(action: &ServeAction, reply: &HttpReply, store: &Path) -> ServeReply {
    let mut out = ServeReply {
        status: Some(reply.status),
        empty_body: Some(reply.body.is_empty()),
        ..Default::default()
    };
    let parsed: Option<Value> = serde_json::from_str(&reply.body).ok();
    match action {
        ServeAction::Initialize {
            auth: ServeAuth::Good,
        } => {
            if let Some(value) = &parsed {
                out.protocol = value["result"]["protocolVersion"]
                    .as_str()
                    .map(str::to_owned);
            }
        }
        ServeAction::ToolsList {
            auth: ServeAuth::Good,
        } => {
            if let Some(value) = &parsed {
                out.tool_count = value["result"]["tools"].as_array().map(Vec::len);
            }
        }
        ServeAction::CallPath {
            auth: ServeAuth::Good,
        } => {
            if let Some(value) = &parsed {
                out.is_error = value["result"]["isError"].as_bool();
                out.path_contains_store = value["result"]["content"][0]["text"]
                    .as_str()
                    .map(|text| text.contains(&store.display().to_string()));
            }
        }
        ServeAction::Malformed {
            auth: ServeAuth::Good,
        } => {
            if let Some(value) = &parsed {
                out.jsonrpc_error = value["error"]["code"].as_i64();
            }
        }
        _ => {}
    }
    out
}

const RISK_FINDING: &str = "hackerone/acme/x";
const RISK_LEVELS: &[&str] = &["low", "medium", "high"];
/// One documented default code and one agent-named code: the model proves a
/// custom code is info while a default code never is.
const RISK_DEFAULT_CODE: &str = "duplicate-likely";
const RISK_CUSTOM_CODE: &str = "agent-named-factor";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ZbRiskAction {
    SetupFinding,
    SetLevel { level: String },
    SetReason { code: String, note: String },
    SetNote { note: String },
    InvalidLevel,
    EmptyReasonNote { code: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZbRiskSnap {
    pub doctor_errors: usize,
    pub level: Option<String>,
    pub reasons: Vec<(String, String)>,
    pub note: Option<String>,
    pub info_lines: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ZbRiskState {
    pub setup: bool,
    pub level: Option<String>,
    pub reasons: Vec<(String, String)>,
    pub note: Option<String>,
    pub actions: u32,
}

pub struct ZbRiskApp {
    zb: PathBuf,
    root: PathBuf,
    trial: PathBuf,
    home: PathBuf,
    snap: ZbRiskSnap,
}

impl ZbRiskApp {
    fn finding_path(&self) -> PathBuf {
        self.root.join("findings/hackerone/acme/x")
    }

    fn refresh(&mut self) -> Result<(), Failure> {
        let text = run_ok_zb(
            &self.zb,
            &self.root,
            &self.home,
            &self.trial,
            "doctor",
            &["doctor", "--json"],
        )?;
        let value: Value = serde_json::from_str(&text).map_err(|e| {
            Failure::assert("doctor-json", format!("doctor --json is not JSON: {e}"))
        })?;
        let doctor_errors = value
            .get("errors")
            .and_then(|errors| errors.as_array())
            .map(|errors| errors.len())
            .unwrap_or(usize::MAX);
        let info_lines: Vec<String> = value
            .get("info")
            .and_then(|info| info.as_array())
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| entry.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let risk = read_record(&self.finding_path())
            .and_then(|record| record.get("risk").cloned())
            .unwrap_or(Value::Null);
        let level = risk
            .get("level")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let mut reasons: Vec<(String, String)> = risk
            .get("reasons")
            .and_then(|v| v.as_object())
            .map(|map| {
                map.iter()
                    .map(|(code, note)| {
                        (code.clone(), note.as_str().unwrap_or_default().to_owned())
                    })
                    .collect()
            })
            .unwrap_or_default();
        reasons.sort();
        let note = risk.get("note").and_then(|v| v.as_str()).map(str::to_owned);
        self.snap = ZbRiskSnap {
            doctor_errors,
            level,
            reasons,
            note,
            info_lines,
        };
        Ok(())
    }
}

pub struct ZbRiskHost;

impl Host for ZbRiskHost {
    type App = ZbRiskApp;
    type Action = ZbRiskAction;
    type Reply = ();
    type Snap = ZbRiskSnap;

    fn open(&self, ctx: &HostCtx) -> Result<ZbRiskApp, Failure> {
        let zb = zb_binary().ok_or_else(|| {
            Failure::assert(
                "zb-binary",
                "zb binary not found (build zb first or set ZB_BINARY_PATH)",
            )
        })?;
        let n = TRIAL_COUNTER.fetch_add(1, Ordering::SeqCst);
        let trial = model_base().join(format!("{}-{}-{}", ctx.seed, std::process::id(), n));
        let home = trial.join("home");
        let root = trial.join("store");
        std::fs::create_dir_all(&home).map_err(|e| {
            Failure::assert("open", format!("cannot create {}: {e}", home.display()))
        })?;
        let mut app = ZbRiskApp {
            zb,
            root,
            trial,
            home,
            snap: ZbRiskSnap {
                doctor_errors: 0,
                level: None,
                reasons: vec![],
                note: None,
                info_lines: vec![],
            },
        };
        run_ok_zb(
            &app.zb,
            &app.root,
            &app.home,
            &app.trial,
            "zb-init",
            &["init"],
        )?;
        app.refresh()?;
        Ok(app)
    }

    fn act(
        &self,
        app: &mut ZbRiskApp,
        action: ZbRiskAction,
        _ctx: &HostCtx,
    ) -> Result<(), Failure> {
        let args_storage: Vec<String>;
        let args: Vec<&str> = match &action {
            ZbRiskAction::SetupFinding => {
                run_ok_zb(
                    &app.zb,
                    &app.root,
                    &app.home,
                    &app.trial,
                    "platform-add",
                    &["platform", "add", "hackerone", "--name", "HackerOne"],
                )?;
                run_ok_zb(
                    &app.zb,
                    &app.root,
                    &app.home,
                    &app.trial,
                    "program-add",
                    &["program", "add", "hackerone/acme", "--name", "Acme"],
                )?;
                run_ok_zb(
                    &app.zb,
                    &app.root,
                    &app.home,
                    &app.trial,
                    "finding-create",
                    &[
                        "finding",
                        "new",
                        RISK_FINDING,
                        "--title",
                        "Cache poisoning on the edge",
                    ],
                )?;
                app.refresh()?;
                return Ok(());
            }
            ZbRiskAction::SetLevel { level } => {
                args_storage = vec![format!("risk.level={}", level)];
                vec!["finding", "set", RISK_FINDING, &args_storage[0]]
            }
            ZbRiskAction::SetReason { code, note } => {
                args_storage = vec![format!("risk.reasons.{}={}", code, note)];
                vec!["finding", "set", RISK_FINDING, &args_storage[0]]
            }
            ZbRiskAction::SetNote { note } => {
                args_storage = vec![format!("risk.note={}", note)];
                vec!["finding", "set", RISK_FINDING, &args_storage[0]]
            }
            ZbRiskAction::InvalidLevel => {
                let out = run_zb(
                    &app.zb,
                    &app.root,
                    &app.home,
                    &app.trial,
                    &["finding", "set", RISK_FINDING, "risk.level=critical"],
                )?;
                if out.status.success() {
                    return Err(Failure::assert(
                        "invalid-level-rejected",
                        "risk.level=critical must be refused",
                    ));
                }
                if !String::from_utf8_lossy(&out.stderr).contains("risk.level") {
                    return Err(Failure::assert(
                        "invalid-level-named",
                        format!(
                            "refusal must name risk.level: {}",
                            String::from_utf8_lossy(&out.stderr).trim()
                        ),
                    ));
                }
                app.refresh()?;
                return Ok(());
            }
            ZbRiskAction::EmptyReasonNote { code } => {
                let arg = format!("risk.reasons.{}=", code);
                let out = run_zb(
                    &app.zb,
                    &app.root,
                    &app.home,
                    &app.trial,
                    &["finding", "set", RISK_FINDING, &arg],
                )?;
                if out.status.success() {
                    return Err(Failure::assert(
                        "empty-reason-note-rejected",
                        format!("{} must be refused", arg),
                    ));
                }
                if !String::from_utf8_lossy(&out.stderr).contains("non-empty string") {
                    return Err(Failure::assert(
                        "empty-reason-note-named",
                        format!(
                            "refusal must name the empty note: {}",
                            String::from_utf8_lossy(&out.stderr).trim()
                        ),
                    ));
                }
                app.refresh()?;
                return Ok(());
            }
        };
        run_ok_zb(&app.zb, &app.root, &app.home, &app.trial, "risk-set", &args)?;
        app.refresh()?;
        Ok(())
    }

    fn observe(&self, app: &ZbRiskApp, _ctx: &HostCtx) -> Option<ZbRiskSnap> {
        Some(app.snap.clone())
    }

    fn close(&self, app: ZbRiskApp, _ctx: &HostCtx) {
        let _ = std::fs::remove_dir_all(&app.trial);
    }
}

/// Risk round-trip and validation: every accepted set is visible in
/// the stored finding record and doctor; a rejected level or empty reason note leaves the
/// record untouched. Codes alternate between one documented default and one
/// agent-named code, so the info-only invariant is exercised both ways.
pub struct ZbRiskTest;

impl Test for ZbRiskTest {
    type State = ZbRiskState;
    type Action = ZbRiskAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "zb-risk".to_owned(),
            description: Some(
                "Finding risk round-trip and validation against the real zb binary".to_owned(),
            ),
            max_steps: Some(12),
            bug: None,
            services: None,
            hosts: vec!["zb".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("zb", ZbRiskHost)
    }

    fn state(&self) -> ZbRiskState {
        ZbRiskState::default()
    }

    fn choices(&self, w: &World<'_, ZbRiskState>) -> Vec<Choice<ZbRiskAction>> {
        if !w.state.setup {
            return vec![Choice::exact(ZbRiskAction::SetupFinding)];
        }
        let n = w.state.actions as usize;
        let code = if n % 2 == 0 {
            RISK_DEFAULT_CODE
        } else {
            RISK_CUSTOM_CODE
        };
        vec![
            Choice::exact(ZbRiskAction::SetLevel {
                level: RISK_LEVELS[n % RISK_LEVELS.len()].to_owned(),
            }),
            Choice::exact(ZbRiskAction::SetReason {
                code: code.to_owned(),
                note: format!("reason note {}", n),
            })
            .weight(2),
            Choice::exact(ZbRiskAction::SetNote {
                note: format!("overall note {}", n),
            }),
            Choice::exact(ZbRiskAction::InvalidLevel),
            Choice::exact(ZbRiskAction::EmptyReasonNote {
                code: RISK_CUSTOM_CODE.to_owned(),
            }),
        ]
    }

    fn act(&self, w: &mut World<'_, ZbRiskState>, action: ZbRiskAction) -> Result<(), Failure> {
        match &action {
            ZbRiskAction::SetupFinding => w.state.setup = true,
            ZbRiskAction::SetLevel { level } => {
                w.state.level = Some(level.clone());
                w.state.actions += 1;
            }
            ZbRiskAction::SetReason { code, note } => {
                match w.state.reasons.iter_mut().find(|(c, _)| c == code) {
                    Some(entry) => entry.1 = note.clone(),
                    None => {
                        w.state.reasons.push((code.clone(), note.clone()));
                        w.state.reasons.sort();
                    }
                }
                w.state.actions += 1;
            }
            ZbRiskAction::SetNote { note } => {
                w.state.note = Some(note.clone());
                w.state.actions += 1;
            }
            ZbRiskAction::InvalidLevel | ZbRiskAction::EmptyReasonNote { .. } => {
                w.state.actions += 1;
            }
        }
        w.send("zb", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ZbRiskState>) -> Result<(), Failure> {
        let app = w.app::<ZbRiskApp>("zb");
        expect_eq!("doctor-clean", app.snap.doctor_errors, 0);
        expect_eq!(
            "risk-level-round-trips",
            app.snap.level.clone(),
            w.state.level.clone()
        );
        expect_eq!(
            "risk-reasons-round-trip",
            app.snap.reasons.clone(),
            w.state.reasons.clone()
        );
        expect_eq!(
            "risk-note-round-trips",
            app.snap.note.clone(),
            w.state.note.clone()
        );
        let custom_used = w
            .state
            .reasons
            .iter()
            .any(|(code, _)| code == RISK_CUSTOM_CODE);
        expect_eq!(
            "doctor-lists-custom-code-as-info",
            app.snap
                .info_lines
                .iter()
                .any(|line| line.contains(RISK_CUSTOM_CODE)),
            custom_used
        );
        expect_eq!(
            "doctor-never-flags-default-code",
            app.snap
                .info_lines
                .iter()
                .any(|line| line.contains(RISK_DEFAULT_CODE)),
            false
        );
        Ok(())
    }
}
pub struct ZbServeApp {
    zb: PathBuf,
    root: PathBuf,
    trial: PathBuf,
    home: PathBuf,
    token: String,
    port: u16,
    server: std::sync::Mutex<Option<Child>>,
    session: std::sync::Mutex<Option<String>>,
    alive: bool,
    good: usize,
    unauthorized: usize,
    accepted: usize,
    tools_seen: usize,
    path_seen: bool,
}

impl ZbServeApp {
    fn server_alive(&self) -> bool {
        let Ok(mut guard) = self.server.lock() else {
            return false;
        };
        match guard.as_mut() {
            Some(child) => child.try_wait().ok().flatten().is_none(),
            None => false,
        }
    }

    fn request(&self, action: ServeAction) -> Result<ServeReply, Failure> {
        let (auth, body) = serve_request(&action, &self.token);
        let session = self.session.lock().ok().and_then(|g| g.clone());
        let reply = serve_http(self.port, auth.as_deref(), session.as_deref(), &body)?;
        if let Some(sid) = &reply.session {
            if let Ok(mut guard) = self.session.lock() {
                *guard = Some(sid.clone());
            }
        }
        Ok(classify_serve(&action, &reply, &self.root))
    }

    fn record(&mut self, reply: &ServeReply) {
        match reply.status {
            Some(401) => self.unauthorized += 1,
            Some(200) => self.good += 1,
            Some(202) => self.accepted += 1,
            _ => {}
        }
        if let Some(count) = reply.tool_count {
            self.tools_seen = count;
        }
        if reply.path_contains_store == Some(true) {
            self.path_seen = true;
        }
        self.alive = self.server_alive();
    }
}

pub struct ZbServeHost;

/// `zb serve` on loopback over `root`: the process, its port and its token,
/// which is also in `<trial>/server-token`.
fn start_serve(
    zb: &Path,
    root: &Path,
    home: &Path,
    trial: &Path,
) -> Result<(Child, u16, String), Failure> {
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    let token_path = trial.join("server-token");
    let token = format!("serve-model-token-{}", std::process::id());
    std::fs::write(&token_path, format!("{token}\n"))
        .map_err(|e| Failure::assert("open", format!("write {}: {e}", token_path.display())))?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&token_path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| Failure::assert("open", format!("chmod token: {e}")))?;
    }
    let log_path = trial.join("serve.log");
    let log = std::fs::File::create(&log_path)
        .map_err(|e| Failure::assert("open", format!("create {}: {e}", log_path.display())))?;
    let mut cmd = Command::new(zb);
    cmd.arg("--root")
        .arg(root)
        .args([
            "serve",
            "--bind",
            "127.0.0.1",
            "--port",
            "0",
            "--token-file",
        ])
        .arg(&token_path);
    isolate_zb_env(&mut cmd, home);
    let mut child = cmd
        .current_dir(trial)
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn()
        .map_err(|e| Failure::assert("open", format!("spawn zb serve: {e}")))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut port = None;
    while Instant::now() < deadline {
        if let Some(found) = std::fs::read_to_string(&log_path).ok().and_then(|text| {
            text.lines().find_map(|line| {
                line.split("listening on http://")
                    .nth(1)
                    .and_then(|rest| rest.trim().rsplit(':').next())
                    .and_then(|p| p.parse::<u16>().ok())
            })
        }) {
            port = Some(found);
            break;
        }
        if child.try_wait().ok().flatten().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let Some(port) = port else {
        let _ = child.kill();
        let _ = child.wait();
        let log_text = std::fs::read_to_string(&log_path).unwrap_or_default();
        return Err(Failure::assert(
            "serve-start",
            format!(
                "zb serve did not report a listening port: {}",
                log_text.trim()
            ),
        ));
    };
    Ok((child, port, token))
}

impl Host for ZbServeHost {
    type App = ZbServeApp;
    type Action = ServeAction;
    type Reply = ServeReply;
    type Snap = ServeSnap;

    fn open(&self, ctx: &HostCtx) -> Result<ZbServeApp, Failure> {
        let zb = zb_binary().ok_or_else(|| {
            Failure::assert(
                "zb-binary",
                "zb binary not found (build zb first or set ZB_BINARY_PATH)",
            )
        })?;
        let n = TRIAL_COUNTER.fetch_add(1, Ordering::SeqCst);
        let trial = model_base().join(format!("{}-{}-{}", ctx.seed, std::process::id(), n));
        let home = trial.join("home");
        let root = trial.join("store");
        std::fs::create_dir_all(&home).map_err(|e| {
            Failure::assert("open", format!("cannot create {}: {e}", home.display()))
        })?;
        run_ok_zb(&zb, &root, &home, &trial, "zb-init", &["init"])?;
        let (child, port, token) = start_serve(&zb, &root, &home, &trial)?;
        Ok(ZbServeApp {
            zb,
            root,
            trial,
            home,
            token,
            port,
            server: std::sync::Mutex::new(Some(child)),
            session: std::sync::Mutex::new(None),
            alive: true,
            good: 0,
            unauthorized: 0,
            accepted: 0,
            tools_seen: 0,
            path_seen: false,
        })
    }

    fn act(
        &self,
        app: &mut ZbServeApp,
        action: ServeAction,
        _ctx: &HostCtx,
    ) -> Result<ServeReply, Failure> {
        match action {
            ServeAction::ConcurrentPair => Err(Failure::assert(
                "round",
                "ConcurrentPair expands to two sends and arrives as a round",
            )),
            action => {
                let reply = app.request(action)?;
                app.record(&reply);
                Ok(reply)
            }
        }
    }

    fn round(
        &self,
        app: &mut ZbServeApp,
        actions: Vec<ServeAction>,
        _ctx: &HostCtx,
    ) -> Result<Vec<ServeReply>, Failure> {
        let replies = parallel_round(app, actions, |app, action| app.request(action))?;
        for reply in &replies {
            app.record(reply);
        }
        Ok(replies)
    }

    fn observe(&self, app: &ZbServeApp, _ctx: &HostCtx) -> Option<ServeSnap> {
        Some(ServeSnap {
            alive: app.alive,
            good: app.good,
            unauthorized: app.unauthorized,
            accepted: app.accepted,
        })
    }

    fn close(&self, app: ZbServeApp, _ctx: &HostCtx) {
        if let Ok(mut guard) = app.server.lock() {
            if let Some(mut child) = guard.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        let _ = &app.zb;
        let _ = &app.home;
        let _ = std::fs::remove_dir_all(&app.trial);
    }
}

pub struct ZbServeTest;

impl Test for ZbServeTest {
    type State = ServeState;
    type Action = ServeAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "zb-serve-http".to_owned(),
            description: Some(
                "MCP over HTTP against zb serve: bearer auth, JSON-RPC replies, a concurrent round"
                    .to_owned(),
            ),
            max_steps: Some(8),
            bug: None,
            services: None,
            hosts: vec!["zb".to_owned()],
            concurrency: Some(2),
            allow_pending: None,
            processes: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("zb", ZbServeHost)
    }

    fn state(&self) -> ServeState {
        ServeState::default()
    }

    fn choices(&self, w: &World<'_, ServeState>) -> Vec<Choice<ServeAction>> {
        if !w.state.initialized {
            return vec![
                Choice::exact(ServeAction::Initialize {
                    auth: ServeAuth::Good,
                })
                .weight(3),
                Choice::exact(ServeAction::Initialize {
                    auth: ServeAuth::Missing,
                }),
                Choice::exact(ServeAction::Initialize {
                    auth: ServeAuth::Bad,
                }),
            ];
        }
        vec![
            Choice::exact(ServeAction::ToolsList {
                auth: ServeAuth::Good,
            }),
            Choice::exact(ServeAction::CallPath {
                auth: ServeAuth::Good,
            })
            .weight(2),
            Choice::exact(ServeAction::CallPath {
                auth: ServeAuth::Missing,
            }),
            Choice::exact(ServeAction::CallPath {
                auth: ServeAuth::Bad,
            }),
            Choice::exact(ServeAction::Notification {
                auth: ServeAuth::Good,
            }),
            Choice::exact(ServeAction::Malformed {
                auth: ServeAuth::Good,
            }),
            Choice::exact(ServeAction::ConcurrentPair),
        ]
    }

    fn act(&self, w: &mut World<'_, ServeState>, action: ServeAction) -> Result<(), Failure> {
        match &action {
            ServeAction::Initialize { auth } => {
                if *auth == ServeAuth::Good {
                    if w.state.initialized {
                        return Ok(());
                    }
                    w.state.initialized = true;
                    w.state.good += 1;
                } else {
                    w.state.unauthorized += 1;
                }
                w.send("zb", action);
            }
            ServeAction::ToolsList { auth } => {
                if *auth == ServeAuth::Good {
                    w.state.tools_listed = true;
                    w.state.good += 1;
                } else {
                    w.state.unauthorized += 1;
                }
                w.send("zb", action);
            }
            ServeAction::CallPath { auth } => {
                if *auth == ServeAuth::Good {
                    w.state.path_called = true;
                    w.state.good += 1;
                } else {
                    w.state.unauthorized += 1;
                }
                w.send("zb", action);
            }
            ServeAction::Notification { auth } => {
                if *auth == ServeAuth::Good {
                    w.state.accepted += 1;
                } else {
                    w.state.unauthorized += 1;
                }
                w.send("zb", action);
            }
            ServeAction::Malformed { auth } => {
                if *auth == ServeAuth::Good {
                    w.state.good += 1;
                } else {
                    w.state.unauthorized += 1;
                }
                w.send("zb", action);
            }
            ServeAction::ConcurrentPair => {
                w.state.path_called = true;
                w.state.good += 1;
                w.state.unauthorized += 1;
                w.send(
                    "zb",
                    ServeAction::CallPath {
                        auth: ServeAuth::Good,
                    },
                );
                w.send(
                    "zb",
                    ServeAction::CallPath {
                        auth: ServeAuth::Missing,
                    },
                );
            }
        }
        Ok(())
    }

    fn reply(
        &self,
        _w: &mut World<'_, ServeState>,
        sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let action: ServeAction = serde_json::from_value(sent.action.clone()).map_err(|e| {
            Failure::assert(
                "reply-decode",
                format!("sent action is not a ServeAction: {e}"),
            )
        })?;
        let parsed: ServeReply = serde_json::from_value(reply).map_err(|e| {
            Failure::assert(
                "serve-reply-decode",
                format!("reply is not a ServeReply: {e}"),
            )
        })?;
        match action {
            ServeAction::Initialize { auth } => {
                if auth == ServeAuth::Good {
                    expect_eq!("initialize-200", parsed.status, Some(200));
                    expect_eq!(
                        "initialize-protocol",
                        parsed.protocol.as_deref(),
                        Some("2025-11-25")
                    );
                } else {
                    expect_eq!("initialize-unauthorized", parsed.status, Some(401));
                    expect_eq!(
                        "initialize-unauthorized-empty",
                        parsed.empty_body,
                        Some(true)
                    );
                }
            }
            ServeAction::ToolsList { auth } => {
                if auth == ServeAuth::Good {
                    expect_eq!("tools-200", parsed.status, Some(200));
                    expect_eq!("tools-count", parsed.tool_count, Some(25usize));
                } else {
                    expect_eq!("tools-unauthorized", parsed.status, Some(401));
                }
            }
            ServeAction::CallPath { auth } => {
                if auth == ServeAuth::Good {
                    expect_eq!("path-200", parsed.status, Some(200));
                    expect_eq!("path-not-error", parsed.is_error, Some(false));
                    expect_eq!(
                        "path-contains-store",
                        parsed.path_contains_store,
                        Some(true)
                    );
                } else {
                    expect_eq!("path-unauthorized", parsed.status, Some(401));
                    expect_eq!("path-unauthorized-empty", parsed.empty_body, Some(true));
                }
            }
            ServeAction::Notification { auth } => {
                if auth == ServeAuth::Good {
                    expect_eq!("notification-202", parsed.status, Some(202));
                    expect_eq!("notification-empty", parsed.empty_body, Some(true));
                } else {
                    expect_eq!("notification-unauthorized", parsed.status, Some(401));
                }
            }
            ServeAction::Malformed { auth } => {
                if auth == ServeAuth::Good {
                    expect_eq!("malformed-200", parsed.status, Some(200));
                    expect_eq!("malformed-parse-error", parsed.jsonrpc_error, Some(-32700));
                } else {
                    expect_eq!("malformed-unauthorized", parsed.status, Some(401));
                }
            }
            ServeAction::ConcurrentPair => {}
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, ServeState>) -> Result<(), Failure> {
        let app = w.app::<ZbServeApp>("zb");
        expect_eq!("server-alive", app.alive, true);
        expect_eq!("good-responses-match", app.good, w.state.good as usize);
        expect_eq!(
            "unauthorized-responses-match",
            app.unauthorized,
            w.state.unauthorized as usize
        );
        expect_eq!(
            "accepted-notifications-match",
            app.accepted,
            w.state.accepted as usize
        );
        if w.state.tools_listed {
            expect_eq!("tools-count-seen", app.tools_seen, 25);
        }
        if w.state.path_called {
            expect_eq!("path-seen", app.path_seen, true);
        }
        Ok(())
    }
}

fn main() {
    let tests: Vec<Box<dyn tear_host::ErasedTest>> = vec![
        Box::new(ZbTest),
        Box::new(ZbConcurrentTest),
        Box::new(ZbGateTest),
        Box::new(ZbGcTest),
        Box::new(ZbLaneTest),
        Box::new(ZbLanePartsTest),
        Box::new(ZbLaneMediaTest),
        Box::new(ZbRiskTest),
        Box::new(ZbServeTest),
        Box::new(files::ZbFileTest),
    ];
    if let Err(err) = serve_tests(tests) {
        eprintln!("zb tear host error: {err}");
        std::process::exit(1);
    }
}

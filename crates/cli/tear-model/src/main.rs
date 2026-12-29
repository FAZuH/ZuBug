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
    "ZB_MCP_INTERNAL",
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
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("ZB_MCP_INTERNAL", "1");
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
    SnapshotSaveGood {
        kind: String,
    },
    SnapshotMarkWall {
        kind: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZbReply {
    pub target: Option<String>,
    pub search_found: Option<bool>,
    pub gate_exit: Option<i64>,
    pub gate_reasons: Option<Vec<String>>,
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
            | ZbAction::SnapshotSaveGood { .. }
            | ZbAction::SnapshotMarkWall { .. } => {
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
            | ZbAction::SnapshotSaveGood { .. }
            | ZbAction::SnapshotMarkWall { .. } => {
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

/// Seed the required program and platform snapshots so the gate reaches its
/// scope and policy checks.
fn seed_required_snapshots(root: &Path, fetched_at: &str) -> Result<(), Failure> {
    let conn = rusqlite::Connection::open(root.join("store.db"))
        .map_err(|e| Failure::assert("seed-snapshots", format!("open store.db: {e}")))?;
    let insert = |subject_kind: &str, subject: &str, kind: &str| -> Result<(), Failure> {
        let text = format!("{} {} text", subject, kind);
        let html = format!("<p>{} {}</p>", subject, kind);
        let sha = zb_core::util::sha256_hex(format!("{}\0{}\0{}", subject_kind, subject, kind).as_bytes());
        conn.execute(
            "INSERT OR IGNORE INTO snapshots (subject_kind, subject, kind, name, version, source, fetched_at, sha256, text, html, text_bytes, html_bytes) VALUES (?1, ?2, ?3, 'page', 1, 'https://example.invalid/page', ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                subject_kind,
                subject,
                kind,
                fetched_at,
                sha,
                text,
                html,
                text.len() as i64,
                html.len() as i64
            ],
        )
        .map(|_| ())
        .map_err(|e| Failure::assert("seed-snapshots", format!("insert snapshot: {e}")))
    };
    for handle in ["acme", "bravo"] {
        let program = format!("hackerone/{}", handle);
        for kind in zb_core::snapshots::PROGRAM_REQUIRED_SNAPSHOTS {
            insert("program", &program, kind)?;
        }
    }
    for kind in zb_core::snapshots::PLATFORM_REQUIRED_SNAPSHOTS {
        insert("platform", "hackerone", kind)?;
    }
    Ok(())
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
/// not a record path (artifacts: still files); Some(None) is a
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
    let gate_reasons = serde_json::from_slice::<Value>(&out.stdout)
        .ok()
        .and_then(|value| {
            value.get("reasons").and_then(|reasons| {
                reasons.as_array().map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect()
                })
            })
        });
    Ok(ZbReply {
        gate_exit: Some(out.status.code().unwrap_or(-1) as i64),
        gate_reasons,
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
            seed_required_snapshots(root, fetched_at.trim())?;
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
        ZbAction::SnapshotSaveGood { kind } => {
            let text = format!("{kind} good text");
            let html = format!("<p>{kind} good text</p>");
            run_ok_zb(
                zb,
                root,
                home,
                trial,
                "snapshot-save",
                &[
                    "snapshot",
                    "save",
                    "--program",
                    "hackerone/acme",
                    "--kind",
                    kind,
                    "--name",
                    "page",
                    "--source",
                    "https://example.invalid/page",
                    "--text",
                    &text,
                    "--html",
                    &html,
                ],
            )?;
        }
        ZbAction::SnapshotMarkWall { kind } => {
            run_ok_zb(
                zb,
                root,
                home,
                trial,
                "snapshot-wall",
                &[
                    "snapshot",
                    "save",
                    "--program",
                    "hackerone/acme",
                    "--kind",
                    kind,
                    "--name",
                    "page",
                    "--source",
                    "https://example.invalid/page",
                    "--login-wall",
                ],
            )?;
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

fn snapshot_kind_state(root: &Path, kind: &str) -> (i64, bool) {
    let Ok(conn) = rusqlite::Connection::open(root.join("store.db")) else {
        return (0, false);
    };
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM snapshots WHERE subject_kind = 'program' AND subject = 'hackerone/acme' AND kind = ?1 AND name = 'page'",
            [kind],
            |row| row.get(0),
        )
        .unwrap_or(0);
    let wall: i64 = conn
        .query_row(
            "SELECT login_wall FROM snapshots WHERE subject_kind = 'program' AND subject = 'hackerone/acme' AND kind = ?1 AND name = 'page' ORDER BY version DESC LIMIT 1",
            [kind],
            |row| row.get(0),
        )
        .unwrap_or(0);
    (count, wall != 0)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZbWallSnap {
    pub doctor_errors: usize,
    pub gate_events: usize,
    pub scope_versions: i64,
    pub scope_latest_wall: bool,
    pub testing_versions: i64,
    pub testing_latest_wall: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ZbWallState {
    pub platform_added: bool,
    pub acme_added: bool,
    pub bravo_added: bool,
    pub ready: bool,
    pub scope_v2_saved: bool,
    pub scope_wall_marked: bool,
    pub testing_wall_marked: bool,
    pub testing_good_saved: bool,
    pub gate_events: u32,
    pub scope_versions: i64,
    pub scope_latest_wall: bool,
    pub testing_versions: i64,
    pub testing_latest_wall: bool,
}

pub struct ZbWallApp {
    zb: PathBuf,
    root: PathBuf,
    trial: PathBuf,
    home: PathBuf,
    doctor_errors: usize,
    gate_events: usize,
    scope_versions: i64,
    scope_latest_wall: bool,
    testing_versions: i64,
    testing_latest_wall: bool,
}

impl ZbWallApp {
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
        let (scope_versions, scope_latest_wall) = snapshot_kind_state(&self.root, "scope");
        self.scope_versions = scope_versions;
        self.scope_latest_wall = scope_latest_wall;
        let (testing_versions, testing_latest_wall) = snapshot_kind_state(&self.root, "testing");
        self.testing_versions = testing_versions;
        self.testing_latest_wall = testing_latest_wall;
        Ok(())
    }
}

pub struct ZbWallHost;

impl Host for ZbWallHost {
    type App = ZbWallApp;
    type Action = ZbAction;
    type Reply = ZbReply;
    type Snap = ZbWallSnap;

    fn open(&self, ctx: &HostCtx) -> Result<ZbWallApp, Failure> {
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
        let mut app = ZbWallApp {
            zb,
            root,
            trial,
            home,
            doctor_errors: 0,
            gate_events: 0,
            scope_versions: 0,
            scope_latest_wall: false,
            testing_versions: 0,
            testing_latest_wall: false,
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
        app: &mut ZbWallApp,
        action: ZbAction,
        _ctx: &HostCtx,
    ) -> Result<ZbReply, Failure> {
        let reply = apply_action(&app.zb, &app.root, &app.home, &app.trial, &action)?;
        app.refresh()?;
        Ok(reply)
    }

    fn observe(&self, app: &ZbWallApp, _ctx: &HostCtx) -> Option<ZbWallSnap> {
        Some(ZbWallSnap {
            doctor_errors: app.doctor_errors,
            gate_events: app.gate_events,
            scope_versions: app.scope_versions,
            scope_latest_wall: app.scope_latest_wall,
            testing_versions: app.testing_versions,
            testing_latest_wall: app.testing_latest_wall,
        })
    }

    fn close(&self, app: ZbWallApp, _ctx: &HostCtx) {
        let _ = std::fs::remove_dir_all(&app.trial);
    }
}

/// Login-wall marks: a marked latest version is ignored by the gate, an
/// earlier good version still counts, and a later good save restores the kind.
pub struct ZbWallTest;

impl Test for ZbWallTest {
    type State = ZbWallState;
    type Action = ZbAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "zb-snapshot-login-wall".to_owned(),
            description: Some(
                "Login-wall snapshot marks and gate exclusion against the real zb binary"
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
        Hosts::new().host("zb", ZbWallHost)
    }

    fn state(&self) -> ZbWallState {
        ZbWallState::default()
    }

    fn choices(&self, w: &World<'_, ZbWallState>) -> Vec<Choice<ZbAction>> {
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
        if !w.state.scope_v2_saved {
            choices.push(Choice::exact(ZbAction::SnapshotSaveGood {
                kind: "scope".to_owned(),
            }));
        } else if !w.state.scope_wall_marked {
            choices.push(Choice::exact(ZbAction::SnapshotMarkWall {
                kind: "scope".to_owned(),
            }));
        } else if !w.state.testing_wall_marked {
            choices.push(Choice::exact(ZbAction::SnapshotMarkWall {
                kind: "testing".to_owned(),
            }));
        } else if !w.state.testing_good_saved {
            choices.push(Choice::exact(ZbAction::SnapshotSaveGood {
                kind: "testing".to_owned(),
            }));
        }
        choices
    }

    fn act(&self, w: &mut World<'_, ZbWallState>, action: ZbAction) -> Result<(), Failure> {
        match &action {
            ZbAction::PlatformAdd => w.state.platform_added = true,
            ZbAction::ProgramAdd => w.state.acme_added = true,
            ZbAction::ProgramAddBravo => w.state.bravo_added = true,
            ZbAction::ProgramReady => {
                w.state.ready = true;
                w.state.scope_versions = 1;
                w.state.testing_versions = 1;
            }
            ZbAction::SnapshotSaveGood { kind } if kind == "scope" => {
                w.state.scope_v2_saved = true;
                w.state.scope_versions += 1;
                w.state.scope_latest_wall = false;
            }
            ZbAction::SnapshotSaveGood { kind } if kind == "testing" => {
                w.state.testing_good_saved = true;
                w.state.testing_versions += 1;
                w.state.testing_latest_wall = false;
            }
            ZbAction::SnapshotMarkWall { kind } if kind == "scope" => {
                w.state.scope_wall_marked = true;
                w.state.scope_latest_wall = true;
            }
            ZbAction::SnapshotMarkWall { kind } if kind == "testing" => {
                w.state.testing_wall_marked = true;
                w.state.testing_latest_wall = true;
            }
            _ => {}
        }
        w.send("zb", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, ZbWallState>,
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
                "wall-reply-decode",
                format!("wall reply is not a ZbReply: {e}"),
            )
        })?;
        if let ZbAction::GateUnbound = action {
            let blocked = w.state.testing_wall_marked && !w.state.testing_good_saved;
            if blocked {
                expect_eq!("wall-gate-blocks", parsed.gate_exit, Some(2));
                expect_eq!(
                    "wall-gate-reason",
                    parsed.gate_reasons.clone(),
                    Some(vec!["missing program snapshots: testing".to_string()])
                );
            } else {
                expect_eq!("wall-gate-passes", parsed.gate_exit, Some(0));
                expect_eq!(
                    "wall-gate-no-reasons",
                    parsed.gate_reasons.clone(),
                    Some(Vec::<String>::new())
                );
            }
            if matches!(parsed.gate_exit, Some(0) | Some(2)) {
                w.state.gate_events += 1;
            }
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, ZbWallState>) -> Result<(), Failure> {
        let app = w.app::<ZbWallApp>("zb");
        expect_eq!("doctor-clean", app.doctor_errors, 0);
        expect_eq!(
            "gate-events-count",
            app.gate_events,
            w.state.gate_events as usize
        );
        expect_eq!(
            "scope-versions",
            app.scope_versions,
            w.state.scope_versions
        );
        expect_eq!(
            "scope-latest-wall",
            app.scope_latest_wall,
            w.state.scope_latest_wall
        );
        expect_eq!(
            "testing-versions",
            app.testing_versions,
            w.state.testing_versions
        );
        expect_eq!(
            "testing-latest-wall",
            app.testing_latest_wall,
            w.state.testing_latest_wall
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

/// `zb serve` on loopback over `root`: the process, its port and its tokens,
/// which are also in `<trial>/server-token` and `<trial>/admin-token`.
fn start_serve(
    zb: &Path,
    root: &Path,
    home: &Path,
    trial: &Path,
) -> Result<(Child, u16, String), Failure> {
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    let token_path = trial.join("server-token");
    let admin_token_path = trial.join("admin-token");
    let token = format!("serve-model-token-{}", std::process::id());
    let admin_token = format!("admin-model-token-{}", std::process::id());
    for (path, value) in [(&token_path, &token), (&admin_token_path, &admin_token)] {
        std::fs::write(path, format!("{value}\n"))
            .map_err(|e| Failure::assert("open", format!("write {}: {e}", path.display())))?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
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
        .arg(&token_path)
        .arg("--admin-token-file")
        .arg(&admin_token_path);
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
                    expect_eq!("tools-count", parsed.tool_count, Some(21usize));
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
            expect_eq!("tools-count-seen", app.tools_seen, 21);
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
        Box::new(ZbWallTest),
        Box::new(ZbGcTest),
        Box::new(ZbRiskTest),
        Box::new(ZbServeTest),
        Box::new(files::ZbFileTest),
    ];
    if let Err(err) = serve_tests(tests) {
        eprintln!("zb tear host error: {err}");
        std::process::exit(1);
    }
}

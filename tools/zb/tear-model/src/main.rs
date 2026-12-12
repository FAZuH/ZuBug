use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tear_host::{
    expect_eq, parallel_round, serve_tests, Choice, Failure, Host, HostCtx, Hosts, Sent, Test,
    TestInfo, World,
};

static TRIAL_COUNTER: AtomicU64 = AtomicU64::new(0);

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
    ProgramSetName { name: String },
    LedgerAdd { target: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZbReply {
    pub target: Option<String>,
    pub search_found: Option<bool>,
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
        Command::new(&self.zb)
            .arg("--root")
            .arg(&self.root)
            .args(args)
            .env("HOME", &self.home)
            .env("ZUBUG_DATA", "")
            .env("USER", "tester")
            .current_dir(&self.trial)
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
        self.program_name = std::fs::read_to_string(&program_path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| {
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
                });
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
        let out = Command::new(&self.zb)
            .arg("--root")
            .arg(&self.root)
            .args(args)
            .env("HOME", &self.home)
            .env("ZUBUG_DATA", "")
            .env("USER", "tester")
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
        self.ledger_count = std::fs::read_to_string(self.root.join("ledger.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count();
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
                })
            }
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

fn main() {
    let tests: Vec<Box<dyn tear_host::ErasedTest>> =
        vec![Box::new(ZbTest), Box::new(ZbConcurrentTest)];
    if let Err(err) = serve_tests(tests) {
        eprintln!("zb tear host error: {err}");
        std::process::exit(1);
    }
}

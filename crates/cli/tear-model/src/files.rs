//! `zb file` on two machines against one `zb serve`. The model is the rule the
//! commands promise: a push never overwrites a server file its machine has not
//! seen, and a pull never overwrites a change that is not pushed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tear_host::{expect_eq, Choice, Failure, Host, HostCtx, Hosts, Sent, Test, TestInfo, World};

use crate::{isolate_zb_env, model_base, run_ok_zb, start_serve, zb_binary, TRIAL_COUNTER};

const FINDING: &str = "hackerone/acme/leak";
/// One file the finding starts with and one that does not exist yet.
const FILES: [&str; 2] = ["NOTES.md", ".scratch/extra.txt"];
const MACHINES: [usize; 2] = [0, 1];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileAction {
    Pull {
        machine: usize,
    },
    Push {
        machine: usize,
    },
    Edit {
        machine: usize,
        file: String,
        text: String,
    },
    /// Push over the server copy that a conflict set aside.
    Overwrite {
        machine: usize,
        file: String,
    },
    /// Copy that server copy over the local file.
    Take {
        machine: usize,
        file: String,
    },
    /// Both machines, each current with the server, change `NOTES.md` and push
    /// it at the same time.
    Race {
        texts: [String; 2],
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileReply {
    /// Files each machine was told are in conflict.
    pub conflicts: [BTreeSet<String>; 2],
}

/// What one machine's working copy holds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Copy {
    pub pulled: bool,
    pub files: BTreeMap<String, String>,
    /// Server content as of the last pull or push.
    pub base: BTreeMap<String, String>,
    /// Server content set aside by a conflict.
    pub seen: BTreeMap<String, String>,
}

impl Copy {
    fn settle(&mut self, file: &str, server: &str) {
        self.base.insert(file.to_string(), server.to_string());
        self.seen.remove(file);
    }

    fn dirty(&self, file: &str) -> bool {
        self.files.get(file) != self.base.get(file)
    }

    fn pull(&mut self, server: &BTreeMap<String, String>, conflicts: &mut BTreeSet<String>) {
        self.pulled = true;
        for (file, theirs) in server {
            let mine = self.files.get(file);
            let base = self.base.get(file);
            if mine == Some(theirs) {
                self.settle(file, theirs);
            } else if mine.is_none() || mine == base {
                self.files.insert(file.clone(), theirs.clone());
                self.settle(file, theirs);
            } else if base != Some(theirs) {
                self.seen.insert(file.clone(), theirs.clone());
                conflicts.insert(file.clone());
            }
        }
    }

    fn push_file(
        &mut self,
        file: &str,
        expected: Option<String>,
        server: &mut BTreeMap<String, String>,
        conflicts: &mut BTreeSet<String>,
    ) {
        let Some(mine) = self.files.get(file).cloned() else {
            return;
        };
        let theirs = server.get(file).cloned();
        if theirs == expected {
            server.insert(file.to_string(), mine.clone());
            self.settle(file, &mine);
        } else if theirs.as_ref() == Some(&mine) {
            self.settle(file, &mine);
        } else if let Some(theirs) = theirs {
            self.seen.insert(file.to_string(), theirs);
            conflicts.insert(file.to_string());
        }
    }

    fn push(&mut self, server: &mut BTreeMap<String, String>, conflicts: &mut BTreeSet<String>) {
        for file in FILES {
            if self.files.contains_key(file) && self.dirty(file) {
                let base = self.base.get(file).cloned();
                self.push_file(file, base, server, conflicts);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileState {
    pub server: BTreeMap<String, String>,
    pub machines: [Copy; 2],
    pub edits: u32,
    /// The conflicts the last command must report.
    pub expected: Option<[BTreeSet<String>; 2]>,
}

impl Default for FileState {
    fn default() -> Self {
        FileState {
            server: BTreeMap::from([("NOTES.md".to_string(), "start\n".to_string())]),
            machines: Default::default(),
            edits: 0,
            expected: None,
        }
    }
}

pub struct FileApp {
    zb: PathBuf,
    trial: PathBuf,
    home: PathBuf,
    server: Child,
}

impl FileApp {
    fn server_file(&self, file: &str) -> PathBuf {
        self.trial.join("store/findings").join(FINDING).join(file)
    }

    fn work(&self, machine: usize) -> PathBuf {
        self.trial.join(format!("cache{machine}/work"))
    }

    fn copy_file(&self, machine: usize, file: &str) -> PathBuf {
        self.work(machine).join("findings").join(FINDING).join(file)
    }

    fn set_aside(&self, machine: usize, file: &str) -> PathBuf {
        self.work(machine)
            .join(".conflicts/findings")
            .join(FINDING)
            .join(file)
    }

    /// One `zb file` command on a machine; returns the files it reports in
    /// conflict.
    fn file(&self, machine: usize, args: &[&str]) -> Result<BTreeSet<String>, Failure> {
        let mut cmd = Command::new(&self.zb);
        cmd.arg("file").args(args);
        isolate_zb_env(&mut cmd, &self.home);
        cmd.env("ZUBUG_CACHE", self.trial.join(format!("cache{machine}")));
        let out = cmd
            .current_dir(self.trial.join("workspace"))
            .output()
            .map_err(|e| Failure::assert("file-run", format!("zb file {args:?}: {e}")))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let conflicts: BTreeSet<String> = text
            .lines()
            .filter_map(|line| line.strip_prefix("conflict: "))
            .filter_map(|line| line.split_once(':'))
            .map(|(file, _)| file.to_string())
            .collect();
        let expected_code = i32::from(!conflicts.is_empty());
        if out.status.code() != Some(expected_code) {
            return Err(Failure::assert(
                "file-exit",
                format!(
                    "zb file {args:?} exited {}: {text}{}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr)
                ),
            ));
        }
        Ok(conflicts)
    }
}

fn put(path: &Path, text: &str) -> Result<(), Failure> {
    let parent = path.parent().unwrap_or(path);
    std::fs::create_dir_all(parent)
        .and_then(|()| std::fs::write(path, text))
        .map_err(|e| Failure::assert("file-write", format!("{}: {e}", path.display())))
}

pub struct FileHost;

impl Host for FileHost {
    type App = FileApp;
    type Action = FileAction;
    type Reply = FileReply;
    type Snap = Value;

    fn open(&self, ctx: &HostCtx) -> Result<FileApp, Failure> {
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
        let run = |name: &str, args: &[&str]| run_ok_zb(&zb, &root, &home, &trial, name, args);
        run("zb-init", &["init"])?;
        run("program", &["program", "add", "hackerone/acme"])?;
        run(
            "finding",
            &[
                "finding",
                "new",
                FINDING,
                "--title",
                "Leak",
                "--asset",
                "a.example",
            ],
        )?;
        put(
            &root.join("findings").join(FINDING).join("NOTES.md"),
            "start\n",
        )?;
        let (server, port, _) = start_serve(&zb, &root, &home, &trial)?;
        let url = format!("http://127.0.0.1:{port}");
        let token = trial.join("server-token").display().to_string();
        run(
            "login",
            &["auth", "login", "--url", &url, "--token-file", &token],
        )?;
        let workspace = trial.join("workspace");
        let marker =
            json!({"role": "workspace", "store": trial.join("client-store").display().to_string()});
        put(&workspace.join(".zubug"), &marker.to_string())?;
        let entry = json!({"type": "local", "command": ["zb", "mcp", "proxy", "--url", format!("{url}/mcp")]});
        let config = json!({"mcp": {"servers": {"zb-0123abcd": entry}}});
        put(
            &workspace.join(".opencode/opencode.json"),
            &config.to_string(),
        )?;
        Ok(FileApp {
            zb,
            trial,
            home,
            server,
        })
    }

    fn act(
        &self,
        app: &mut FileApp,
        action: FileAction,
        _ctx: &HostCtx,
    ) -> Result<FileReply, Failure> {
        let mut reply = FileReply::default();
        let of = ["--finding", FINDING];
        match &action {
            FileAction::Pull { machine } => {
                reply.conflicts[*machine] = app.file(*machine, &["pull", of[0], of[1]])?;
            }
            FileAction::Push { machine } => {
                reply.conflicts[*machine] = app.file(*machine, &["push", of[0], of[1]])?;
            }
            FileAction::Edit {
                machine,
                file,
                text,
            } => put(&app.copy_file(*machine, file), text)?,
            FileAction::Overwrite { machine, file } => {
                reply.conflicts[*machine] =
                    app.file(*machine, &["push", of[0], of[1], "--overwrite", file])?;
            }
            FileAction::Take { machine, file } => {
                let theirs = std::fs::read_to_string(app.set_aside(*machine, file))
                    .map_err(|e| Failure::assert("set-aside", format!("{file}: {e}")))?;
                put(&app.copy_file(*machine, file), &theirs)?;
            }
            FileAction::Race { texts } => {
                for machine in MACHINES {
                    put(&app.copy_file(machine, "NOTES.md"), &texts[machine])?;
                }
                let app: &FileApp = app;
                let [first, second] = std::thread::scope(|scope| {
                    MACHINES
                        .map(|machine| {
                            scope.spawn(move || {
                                app.file(machine, &["push", of[0], of[1], "NOTES.md"])
                            })
                        })
                        .map(|thread| thread.join().expect("push thread"))
                });
                reply.conflicts = [first?, second?];
            }
        }
        Ok(reply)
    }

    fn observe(&self, app: &FileApp, _ctx: &HostCtx) -> Option<Value> {
        let read = |path: PathBuf| std::fs::read_to_string(path).ok();
        Some(json!({
            "server": FILES.map(|file| read(app.server_file(file))),
            "machines": MACHINES.map(|m| FILES.map(|file| read(app.copy_file(m, file)))),
        }))
    }

    fn close(&self, mut app: FileApp, _ctx: &HostCtx) {
        let _ = app.server.kill();
        let _ = app.server.wait();
        let _ = std::fs::remove_dir_all(&app.trial);
    }
}

pub struct ZbFileTest;

impl Test for ZbFileTest {
    type State = FileState;
    type Action = FileAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "zb-file-sync".to_owned(),
            description: Some(
                "Pull, edit, push and conflicts on two machines against zb serve".to_owned(),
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
        Hosts::new().host("zb", FileHost)
    }

    fn state(&self) -> FileState {
        FileState::default()
    }

    fn choices(&self, w: &World<'_, FileState>) -> Vec<Choice<FileAction>> {
        let mut choices = vec![];
        let text = |n: u32| format!("edit {n}\n");
        for machine in MACHINES {
            let copy = &w.state.machines[machine];
            choices.push(Choice::exact(FileAction::Pull { machine }).weight(2));
            if !copy.pulled {
                continue;
            }
            choices.push(Choice::exact(FileAction::Push { machine }).weight(3));
            for file in FILES {
                choices.push(Choice::exact(FileAction::Edit {
                    machine,
                    file: file.to_string(),
                    text: text(w.state.edits),
                }));
            }
            for file in copy.seen.keys() {
                let file = file.clone();
                choices.push(Choice::exact(FileAction::Overwrite {
                    machine,
                    file: file.clone(),
                }));
                choices.push(Choice::exact(FileAction::Take { machine, file }));
            }
        }
        let notes = w.state.server.get("NOTES.md");
        if w.state
            .machines
            .iter()
            .all(|c| c.base.get("NOTES.md") == notes)
        {
            choices.push(
                Choice::exact(FileAction::Race {
                    texts: [text(w.state.edits), text(w.state.edits + 1)],
                })
                .weight(2),
            );
        }
        choices
    }

    fn act(&self, w: &mut World<'_, FileState>, action: FileAction) -> Result<(), Failure> {
        let mut conflicts: [BTreeSet<String>; 2] = Default::default();
        let FileState {
            server,
            machines,
            edits,
            expected,
        } = &mut w.state;
        *expected = None;
        match &action {
            FileAction::Pull { machine } => {
                machines[*machine].pull(server, &mut conflicts[*machine]);
                *expected = Some(conflicts);
            }
            FileAction::Push { machine } => {
                machines[*machine].push(server, &mut conflicts[*machine]);
                *expected = Some(conflicts);
            }
            FileAction::Edit {
                machine,
                file,
                text,
            } => {
                machines[*machine].files.insert(file.clone(), text.clone());
                *edits += 1;
            }
            FileAction::Overwrite { machine, file } => {
                let copy = &mut machines[*machine];
                let seen = copy.seen.get(file).cloned();
                copy.push_file(file, seen, server, &mut conflicts[*machine]);
                *expected = Some(conflicts);
            }
            FileAction::Take { machine, file } => {
                let copy = &mut machines[*machine];
                if let Some(theirs) = copy.seen.get(file).cloned() {
                    copy.files.insert(file.clone(), theirs);
                }
            }
            // Who wins is only known from the reply.
            FileAction::Race { texts } => {
                for machine in MACHINES {
                    machines[machine]
                        .files
                        .insert("NOTES.md".to_string(), texts[machine].clone());
                }
                *edits += 2;
            }
        }
        w.send("zb", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, FileState>,
        sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let decode = |e| Failure::assert("file-reply", format!("{e}"));
        let action: FileAction = serde_json::from_value(sent.action.clone()).map_err(decode)?;
        let reply: FileReply = serde_json::from_value(reply).map_err(decode)?;
        if let FileAction::Race { .. } = action {
            let FileState {
                server,
                machines,
                expected,
                ..
            } = &mut w.state;
            // Exactly one gets through; the other is shown what it wrote.
            let won: Vec<usize> = MACHINES
                .into_iter()
                .filter(|m| reply.conflicts[*m].is_empty())
                .collect();
            expect_eq!("race-one-winner", won.len(), 1);
            let current = server.get("NOTES.md").cloned();
            let mut conflicts: [BTreeSet<String>; 2] = Default::default();
            for machine in [won[0], 1 - won[0]] {
                machines[machine].push_file(
                    "NOTES.md",
                    current.clone(),
                    server,
                    &mut conflicts[machine],
                );
            }
            *expected = Some(conflicts);
        }
        if let Some(expected) = &w.state.expected {
            expect_eq!("conflicts-reported", &reply.conflicts, expected);
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, FileState>) -> Result<(), Failure> {
        let app = w.app::<FileApp>("zb");
        let read = |path: PathBuf| std::fs::read_to_string(path).ok();
        for file in FILES {
            expect_eq!(
                "server-holds-only-accepted-pushes",
                read(app.server_file(file)),
                w.state.server.get(file).cloned()
            );
            for machine in MACHINES {
                let copy = &w.state.machines[machine];
                expect_eq!(
                    "working-copy-keeps-its-changes",
                    read(app.copy_file(machine, file)),
                    copy.files.get(file).cloned()
                );
                expect_eq!(
                    "conflicts-set-aside",
                    read(app.set_aside(machine, file)),
                    copy.seen.get(file).cloned()
                );
            }
        }
        Ok(())
    }
}

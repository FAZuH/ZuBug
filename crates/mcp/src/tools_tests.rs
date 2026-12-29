use std::sync::Mutex;

use super::*;

/// Records every argv and answers with a fixed outcome.
struct Recorder {
    calls: Mutex<Vec<Vec<String>>>,
    inputs: Mutex<Vec<Option<Vec<u8>>>>,
    code: i32,
    stdout: &'static str,
    stderr: &'static str,
}

impl Recorder {
    fn new() -> Recorder {
        Recorder::answering(0, "", "")
    }

    fn answering(code: i32, stdout: &'static str, stderr: &'static str) -> Recorder {
        Recorder {
            calls: Mutex::new(vec![]),
            inputs: Mutex::new(vec![]),
            code,
            stdout,
            stderr,
        }
    }

    fn argv(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|argv| argv.join(" "))
            .collect()
    }

    fn inputs(&self) -> Vec<Option<Vec<u8>>> {
        self.inputs.lock().unwrap().clone()
    }
}

impl ToolExecutor for Recorder {
    fn run(&self, _name: &str, argv: &[String]) -> Result<ToolOutcome, String> {
        self.run_with_input(_name, argv, None)
    }

    fn run_with_input(
        &self,
        _name: &str,
        argv: &[String],
        input: Option<&[u8]>,
    ) -> Result<ToolOutcome, String> {
        self.calls.lock().unwrap().push(argv.to_vec());
        self.inputs.lock().unwrap().push(input.map(<[u8]>::to_vec));
        Ok(ToolOutcome {
            code: self.code,
            stdout: self.stdout.to_string(),
            stderr: self.stderr.to_string(),
        })
    }
}

fn all() -> Scope {
    let mut scope = Scope::new(Some("all"), false).unwrap();
    scope.video = true;
    scope.sets.push(Toolset::Fleet);
    scope
}

fn invoke(
    executor: &Recorder,
    scope: &Scope,
    name: &str,
    arguments: Value,
) -> Result<Value, (i64, String)> {
    let params = json!({"name": name, "arguments": arguments});
    handle_call(Some(&params), None, executor, scope, Transport::Stdio)
}

fn listed(scope: &Scope) -> Vec<String> {
    tools_json(scope)
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

/// One call per tool and per mode, with the argv it must produce.
fn samples() -> Vec<(&'static str, Value, Vec<&'static str>)> {
    vec![
        (
            "get_record",
            json!({"kind": "program", "ref": "a/b"}),
            vec!["program show a/b"],
        ),
        (
            "get_record",
            json!({"kind": "policy", "ref": "a/b"}),
            vec!["policy show a/b"],
        ),
        (
            "get_record",
            json!({"kind": "hunt", "ref": "h"}),
            vec!["hunt show h"],
        ),
        (
            "get_record",
            json!({"kind": "finding", "ref": "f"}),
            vec!["finding show f"],
        ),
        (
            "get_record",
            json!({"kind": "price", "ref": "f"}),
            vec!["finding price f --json"],
        ),
        (
            "get_record",
            json!({"kind": "price", "refs": ["f", "g"]}),
            vec!["finding price f g --json"],
        ),
        (
            "get_record",
            json!({"kind": "vendor", "ref": "v"}),
            vec!["vendor show v"],
        ),
        (
            "get_record",
            json!({"kind": "platform", "ref": "p"}),
            vec!["platform show p"],
        ),
        (
            "get_record",
            json!({"kind": "schema", "ref": "finding"}),
            vec!["schema finding"],
        ),
        ("get_record", json!({"kind": "schema"}), vec!["schema"]),
        (
            "list_records",
            json!({"kind": "program", "platform": "p", "state": "s"}),
            vec!["program list --platform p --state s --json"],
        ),
        (
            "list_records",
            json!({"kind": "hunt", "program": "a/b", "batch": "1"}),
            vec!["hunt list --program a/b --batch 1 --json"],
        ),
        (
            "list_records",
            json!({"kind": "platform"}),
            vec!["platform list --json"],
        ),
        (
            "list_records",
            json!({"kind": "vendor"}),
            vec!["vendor list --json"],
        ),
        (
            "list_records",
            json!({"kind": "gc"}),
            vec!["gc registry list --json"],
        ),
        (
            "list_records",
            json!({"kind": "snapshot_gaps"}),
            vec!["snapshot gaps --json"],
        ),
        (
            "list_findings",
            json!({"ready": true, "withPrice": true, "limit": 2}),
            vec!["finding list --ready --with-price --json"],
        ),
        (
            "search_records",
            json!({"query": "x"}),
            vec![
                "ledger search x --findings --json",
                "finding search x --in meta --max-hits 1000000 --json",
            ],
        ),
        (
            "search_records",
            json!({"query": "x", "scope": "ledger", "field": "sink"}),
            vec!["ledger search x --field sink --json"],
        ),
        (
            "search_records",
            json!({"query": "x", "scope": "findings"}),
            vec!["finding search x --in meta --max-hits 1000000 --json"],
        ),
        (
            "search_records",
            json!({"query": "x", "scope": "reports"}),
            vec!["finding search x --in reports --max-hits 1000000 --json"],
        ),
        (
            "read_artifact",
            json!({"ref": "f", "kind": "form"}),
            vec!["finding artifact list f --kind form --json"],
        ),
        (
            "read_artifact",
            json!({"ref": "f", "path": "NOTES.md", "offset": 3}),
            vec!["finding artifact show f NOTES.md"],
        ),
        (
            "check_finding",
            json!({"ref": "f"}),
            vec!["check finding f"],
        ),
        (
            "check_finding",
            json!({"ref": "f", "check": "evidence"}),
            vec!["evidence check f"],
        ),
        (
            "check_finding",
            json!({"ref": "f", "check": "video"}),
            vec!["finding video-check f"],
        ),
        (
            "check_finding",
            json!({"ref": "f", "check": "notify", "round": 2}),
            vec!["finding notify-check f --round 2"],
        ),
        (
            "get_path",
            json!({"finding": "f"}),
            vec!["path --finding f"],
        ),
        (
            "get_status",
            json!({"since": "7d"}),
            vec!["status --since 7d --json"],
        ),
        (
            "score_cvss",
            json!({"vector": "CVSS:3.1/AV:N"}),
            vec!["cvss score --vector CVSS:3.1/AV:N"],
        ),
        (
            "check_repo",
            json!({"repo": "o/r", "program": "a/b", "offline": true}),
            vec!["program repo-check o/r --program a/b --offline --json"],
        ),
        (
            "add_ledger_entry",
            json!({"target": "t", "verdict": "rejected"}),
            vec!["ledger add --target t --verdict rejected"],
        ),
        (
            "add_ledger_entry",
            json!({"target": "t", "verdict": "rejected", "extra": "{\"extra\":1}"}),
            vec!["ledger add --target t --verdict rejected --json {\"extra\":1}"],
        ),
        (
            "run_gate",
            json!({"program": "a/b", "maxAgeDays": 7}),
            vec!["gate check a/b --max-age-days 7 --json"],
        ),
        (
            "run_gate",
            json!({"program": "a/b", "assetFrom": "finding:a/b/x", "live": true}),
            vec!["gate check a/b --asset-from finding:a/b/x --live --json"],
        ),
        (
            "fetch_policy",
            json!({"program": "a/b"}),
            vec!["policy fetch a/b"],
        ),
        (
            "add_hunt",
            json!({"slug": "h", "program": "a/b"}),
            vec!["hunt add h --program a/b"],
        ),
        (
            "update_hunt",
            json!({"ref": "h", "set": ["state=closed"], "finding": "f"}),
            vec!["hunt set h state=closed", "hunt link h f"],
        ),
        (
            "create_finding",
            json!({"path": "a/b/c", "title": "t"}),
            vec!["finding new a/b/c --title t"],
        ),
        (
            "update_finding",
            json!({"ref": "f", "set": ["state=draft"], "attach": ["n=/p"]}),
            vec!["finding set f state=draft", "finding attach f n=/p"],
        ),
        (
            "update_finding",
            json!({"ref": "f", "attach": ["n=/p"], "ownFiles": false, "inFinding": true}),
            vec!["finding attach f n=/p --in-finding"],
        ),
        (
            "attach_file",
            json!({"ref": "f", "files": ["/p", "/q"]}),
            vec!["finding attach f /p /q --own-files"],
        ),
        (
            "attach_file",
            json!({"ref": "f", "files": ["/p"], "ownFiles": false, "inFinding": true}),
            vec!["finding attach f /p --in-finding"],
        ),
        (
            "commit_finding",
            json!({"ref": "f", "kind": "form"}),
            vec!["finding git-init f", "finding commit f --kind form"],
        ),
        (
            "set_report",
            json!({"ref": "f", "rootCause": "r"}),
            vec!["report set f --root-cause r"],
        ),
        (
            "set_compliance",
            json!({"ref": "f", "n": 1, "status": "PASS"}),
            vec!["compliance set f --n 1 --status PASS"],
        ),
        (
            "set_poc",
            json!({"ref": "f", "part": "record", "tier": "A"}),
            vec!["poc set f --tier A"],
        ),
        (
            "set_poc",
            json!({"ref": "f", "part": "record", "tier": "A", "inFinding": true}),
            vec!["poc set f --tier A --in-finding"],
        ),
        (
            "set_poc",
            json!({"ref": "f", "part": "record", "sections": "{}", "checklist": "[]"}),
            vec!["poc set f --sections-json {} --checklist-json []"],
        ),
        (
            "set_poc",
            json!({"ref": "f", "part": "section", "section": "steps", "text": "t"}),
            vec!["poc section f --section steps --text t"],
        ),
        (
            "set_poc",
            json!({"ref": "f", "part": "section", "section": "steps", "file": "s", "inFinding": true}),
            vec!["poc section f --section steps --file s --in-finding"],
        ),
        (
            "set_poc",
            json!({"ref": "f", "part": "checklist", "item": 2, "status": "pass", "itemEvidence": "e"}),
            vec!["poc checklist f --n 2 --status pass --evidence e"],
        ),
        (
            "set_poc",
            json!({"ref": "f", "part": "verdict", "verdict": "PASS"}),
            vec!["poc verdict f --verdict PASS"],
        ),
        (
            "set_receipt",
            json!({"ref": "f", "guidelineScore": "18/18"}),
            vec!["receipt set f --guideline-score 18/18"],
        ),
        (
            "set_video",
            json!({"ref": "f", "script": "{}"}),
            vec!["video set f --script-json {}"],
        ),
        (
            "set_video",
            json!({"ref": "f", "durationS": 30}),
            vec!["video set f --duration-s 30"],
        ),
        (
            "set_video",
            json!({"ref": "f", "fromFile": "v.json", "inFinding": true}),
            vec!["video set f --from-file v.json --in-finding"],
        ),
        (
            "render_stages",
            json!({"ref": "f"}),
            vec!["stages generate f"],
        ),
        (
            "package_evidence",
            json!({"ref": "f"}),
            vec!["evidence package f"],
        ),
        (
            "read_wiki",
            json!({}),
            vec![
                "wiki status --json",
                "wiki list --json",
                "wiki note list --json",
            ],
        ),
        ("read_wiki", json!({"page": "p"}), vec!["wiki show p"]),
        ("read_wiki", json!({"note": "n"}), vec!["wiki note show n"]),
        ("read_wiki", json!({"query": "q"}), vec!["wiki search q"]),
        (
            "add_wiki_note",
            json!({"slug": "s", "text": "t"}),
            vec!["wiki note add s --text t --json"],
        ),
        (
            "review_findings",
            json!({"query": "q"}),
            vec!["finding review --query q --json"],
        ),
        (
            "get_finding_stats",
            json!({"groupBy": "state"}),
            vec!["finding stats --group-by state --json"],
        ),
        (
            "record_notify",
            json!({"ref": "f", "sent": true}),
            vec!["finding notify-record f --sent"],
        ),
        (
            "plan_gc",
            json!({"retentionDays": 3}),
            vec!["gc plan --retention-days 3 --json"],
        ),
        (
            "register_gc",
            json!({"path": "/p", "kind": "mirror", "remote": "r"}),
            vec!["gc register --path /p --kind mirror --remote r --json"],
        ),
        (
            "add_platform",
            json!({"id": "p", "name": "P"}),
            vec!["platform add p --name P"],
        ),
        (
            "add_vendor",
            json!({"id": "v", "name": "V", "domain": ["a.example"]}),
            vec!["vendor add v --name V --domain a.example"],
        ),
        (
            "add_program",
            json!({"ref": "a/b"}),
            vec!["program add a/b"],
        ),
        (
            "update_vendor",
            json!({"ref": "v", "set": ["name=V"]}),
            vec!["vendor set v name=V"],
        ),
        (
            "update_program",
            json!({"ref": "a/b", "set": ["state=x"], "reason": "r"}),
            vec!["program set a/b state=x --reason r"],
        ),
        (
            "set_config",
            json!({"set": ["k=v"]}),
            vec!["config set k=v"],
        ),
        ("run_doctor", json!({}), vec!["doctor --json"]),
        ("get_config", json!({}), vec!["config show"]),
        ("get_workspace", json!({}), vec!["workspace show"]),
        (
            "get_workspace",
            json!({"view": "check", "repo": "r"}),
            vec!["workspace check --repo r"],
        ),
        ("get_auth_status", json!({}), vec!["auth status --json"]),
        (
            "pull_wiki",
            json!({}),
            vec!["wiki init --json", "wiki pull --json"],
        ),
        (
            "delete_wiki_note",
            json!({"slug": "s"}),
            vec!["wiki note remove s --json"],
        ),
        (
            "report_presence",
            json!({"agent": "a", "machine": "m"}),
            vec!["agent status --agent a --machine m --json"],
        ),
        (
            "poll_events",
            json!({"agent": "a", "ack": 3}),
            vec!["agent events --agent a --ack 3 --json"],
        ),
        (
            "list_machines",
            json!({"limit": 10, "offset": 2}),
            vec!["fleet list-machines --limit 10 --offset 2"],
        ),
        (
            "update_machine",
            json!({
                "name": "box",
                "model": "{\"providerID\":\"p\",\"id\":\"m\"}",
                "auto_accept": true,
                "excluded": false,
                "resume": true,
            }),
            vec!["fleet update-machine box --model {\"providerID\":\"p\",\"id\":\"m\"} --auto-accept true --excluded false --resume true"],
        ),
        ("get_budgets", json!({}), vec!["fleet get-budgets"]),
        (
            "set_budgets",
            json!({"budgets": "{\"time_seconds\":3600}"}),
            vec!["fleet set-budgets --budgets {\"time_seconds\":3600}"],
        ),
        (
            "list_campaigns",
            json!({"limit": 5}),
            vec!["fleet list-campaigns --limit 5"],
        ),
        (
            "get_campaign",
            json!({"id": "c-1"}),
            vec!["fleet get-campaign c-1"],
        ),
        (
            "create_campaign",
            json!({
                "instruction": "find bugs",
                "programs": ["a/b"],
                "targets": ["api.example"],
                "coordinator_machine": "box",
                "permission_timeout_minutes": 30,
            }),
            vec!["fleet create-campaign --programs a/b --instruction find bugs --targets api.example --coordinator-machine box --permission-timeout-minutes 30"],
        ),
        (
            "start_campaign",
            json!({"id": "c-1"}),
            vec!["fleet start-campaign c-1"],
        ),
        (
            "stop_campaign",
            json!({"id": "c-1", "mode": "soft"}),
            vec!["fleet stop-campaign c-1 --mode soft"],
        ),
        (
            "resume_campaign",
            json!({"id": "c-1"}),
            vec!["fleet resume-campaign c-1"],
        ),
        (
            "list_requests",
            json!({"status": "decided", "limit": 10, "offset": 1}),
            vec!["fleet list-requests --status decided --limit 10 --offset 1"],
        ),
        (
            "decide_request",
            json!({"id": "r-1", "decision": "answer", "message": "m", "answers": "[[\"a\"]]"}),
            vec!["fleet decide-request r-1 --decision answer --message m --answers [[\"a\"]]"],
        ),
    ]
}

/// Snapshot tools need every kind, for each subject kind.
fn snapshot_samples() -> Vec<(&'static str, Value, String)> {
    let mut out = vec![];
    for kind in SNAPSHOT_KINDS {
        let (key, subject) = if zb_core::snapshots::PROGRAM_SNAPSHOT_KINDS.contains(kind) {
            ("program", "a/b")
        } else {
            ("platform", "p")
        };
        let args = |extra: &[(&str, Value)]| {
            let mut map = Map::new();
            map.insert(key.to_string(), json!(subject));
            map.insert("kind".to_string(), json!(kind));
            map.insert("name".to_string(), json!("page"));
            for (k, v) in extra {
                map.insert(k.to_string(), v.clone());
            }
            Value::Object(map)
        };
        out.push((
            "save_snapshot",
            args(&[
                ("source", json!("https://example.invalid/page")),
                ("notStated", json!(true)),
            ]),
            format!(
                "snapshot save --{} {} --kind {} --name page --source https://example.invalid/page --not-stated",
                key, subject, kind
            ),
        ));
        out.push((
            "fetch_snapshot",
            args(&[("url", json!("https://example.invalid/page"))]),
            format!(
                "snapshot fetch --{} {} --kind {} --name page --url https://example.invalid/page",
                key, subject, kind
            ),
        ));
        out.push((
            "read_snapshot",
            args(&[]),
            format!(
                "snapshot show --{} {} --kind {} --name page",
                key, subject, kind
            ),
        ));
    }
    out.push((
        "save_snapshot",
        json!({
            "program": "a/b",
            "kind": "scope",
            "name": "page",
            "source": "https://example.invalid/page",
            "loginWall": true,
        }),
        "snapshot save --program a/b --kind scope --name page --source https://example.invalid/page --login-wall".to_string(),
    ));
    out.push((
        "fetch_snapshot",
        json!({
            "program": "a/b",
            "kind": "scope",
            "name": "page",
            "url": "https://example.invalid/page",
            "login": true,
        }),
        "snapshot fetch --program a/b --kind scope --name page --url https://example.invalid/page --login".to_string(),
    ));
    out.push((
        "read_snapshot",
        json!({"program": "a/b", "kind": "scope", "name": "page", "version": 2, "form": "html"}),
        "snapshot show --program a/b --kind scope --name page --version 2 --form html".to_string(),
    ));
    out.push((
        "read_snapshot",
        json!({"platform": "p", "kind": "disclosure", "name": "page", "form": "text"}),
        "snapshot show --platform p --kind disclosure --name page --form text".to_string(),
    ));
    out.push((
        "list_snapshots",
        json!({"program": "a/b"}),
        "snapshot list --program a/b --json".to_string(),
    ));
    out.push((
        "list_snapshots",
        json!({"platform": "p"}),
        "snapshot list --platform p --json".to_string(),
    ));
    out
}

#[test]
fn every_tool_and_mode_runs_the_expected_commands() {
    let samples = samples();
    let snapshots = snapshot_samples();
    let mut covered: Vec<&str> = samples
        .iter()
        .map(|(name, _, _)| *name)
        .chain(snapshots.iter().map(|(name, _, _)| *name))
        .collect();
    covered.dedup();
    covered.sort_unstable();
    covered.dedup();
    let mut advertised = listed(&all());
    advertised.sort();
    assert_eq!(
        covered, advertised,
        "every advertised tool needs a sample call"
    );

    for (name, arguments, expected) in samples {
        let executor = Recorder::new();
        invoke(&executor, &all(), name, arguments.clone())
            .unwrap_or_else(|e| panic!("{} {}: {:?}", name, arguments, e));
        assert_eq!(executor.argv(), expected, "{} {}", name, arguments);
    }
    for (name, arguments, expected) in snapshots {
        let executor = Recorder::new();
        invoke(&executor, &all(), name, arguments.clone())
            .unwrap_or_else(|e| panic!("{} {}: {:?}", name, arguments, e));
        assert_eq!(
            executor.argv().join(" "),
            expected,
            "{} {}",
            name,
            arguments
        );
    }
}

#[test]
fn every_mode_value_has_a_sample() {
    let samples = samples();
    let snapshots = snapshot_samples();
    for tool in TOOLS {
        for param in tool.params {
            // These enums pick a code path; the rest are passed through.
            if !matches!(
                param.name,
                "kind" | "check" | "scope" | "part" | "direction" | "view"
            ) {
                continue;
            }
            let Ty::Enum(values) = param.ty else { continue };
            if tool.name == "commit_finding" || tool.name == "read_artifact" {
                continue;
            }
            for value in values {
                let is_default = matches!(param.default, Some(Dflt::S(d)) if d == *value);
                let matches_sample = |name: &str, args: &Value| {
                    name == tool.name
                        && (args[param.name] == json!(value)
                            || (is_default && args.get(param.name).is_none()))
                };
                assert!(
                    samples
                        .iter()
                        .any(|(name, args, _)| matches_sample(name, args))
                        || snapshots
                            .iter()
                            .any(|(name, args, _)| matches_sample(name, args)),
                    "no sample for {} {}={}",
                    tool.name,
                    param.name,
                    value
                );
            }
        }
    }
}

#[test]
fn unknown_arguments_never_reach_the_backend() {
    for tool in TOOLS {
        for bogus in [json!(1), Value::Null] {
            let executor = Recorder::new();
            let (code, message) = invoke(
                &executor,
                &all(),
                tool.name,
                json!({"bogusArgument": bogus}),
            )
            .unwrap_err();
            assert_eq!(code, -32602, "{}", tool.name);
            assert!(
                message.contains("unknown argument `bogusArgument`"),
                "{}",
                message
            );
            assert!(
                executor.argv().is_empty(),
                "{} ran {:?}",
                tool.name,
                executor.argv()
            );
        }
    }
}

#[test]
fn arguments_of_another_mode_never_reach_the_backend() {
    let cases = [
        ("get_record", json!({"kind": "program"})),
        ("list_records", json!({"kind": "vendor", "state": "x"})),
        ("list_records", json!({"kind": "program", "batch": "1"})),
        (
            "search_records",
            json!({"query": "x", "scope": "findings", "field": "f"}),
        ),
        ("search_records", json!({"query": "x", "limit": 0})),
        (
            "read_artifact",
            json!({"ref": "f", "path": "NOTES.md", "kind": "form"}),
        ),
        (
            "check_finding",
            json!({"ref": "f", "check": "form", "round": 1}),
        ),
        ("update_hunt", json!({"ref": "h"})),
        ("update_finding", json!({"ref": "f"})),
        (
            "attach_file",
            json!({"ref": "f", "files": ["/p"], "set": ["state=draft"]}),
        ),
        ("attach_file", json!({"ref": "f", "files": ["--root"]})),
        (
            "set_poc",
            json!({"ref": "f", "part": "verdict", "text": "t"}),
        ),
        ("set_poc", json!({"ref": "f", "part": "verdict"})),
        (
            "set_poc",
            json!({"ref": "f", "part": "checklist", "item": 1}),
        ),
        ("set_video", json!({"ref": "f", "fromFile": "-"})),
        (
            "set_video",
            json!({"ref": "f", "fromFile": "v.json", "script": "{}"}),
        ),
        (
            "set_poc",
            json!({"ref": "f", "part": "record", "sections": "{}", "sectionsFile": "s.json"}),
        ),
        (
            "set_poc",
            json!({"ref": "f", "part": "record", "checklist": "[]", "checklistFile": "c.json"}),
        ),
        (
            "set_poc",
            json!({"ref": "f", "part": "verdict", "verdict": "PASS", "sections": "{}"}),
        ),
        ("read_wiki", json!({"page": "p", "query": "q"})),
        ("get_workspace", json!({"repo": "r"})),
        ("score_cvss", json!({"vector": 1})),
        ("run_gate", json!({"program": "--root=/x"})),
        (
            "add_ledger_entry",
            json!({"target": "t", "verdict": "maybe"}),
        ),
        (
            "get_record",
            json!({"kind": "price", "ref": "f", "refs": ["g"]}),
        ),
        ("get_record", json!({"kind": "price", "refs": []})),
        (
            "get_record",
            json!({"kind": "program", "ref": "p", "refs": ["g"]}),
        ),
        ("update_finding", json!({"ref": "f", "ownFiles": true})),
        (
            "set_poc",
            json!({"ref": "f", "part": "checklist", "item": 1, "status": "pass", "inFinding": true}),
        ),
        (
            "set_poc",
            json!({"ref": "f", "part": "verdict", "verdict": "PASS", "inFinding": true}),
        ),
        (
            "update_finding",
            json!({"ref": "f", "set": ["state=draft"], "attach": ["--root"]}),
        ),
    ];
    for (name, arguments) in cases {
        let executor = Recorder::new();
        let outcome = invoke(&executor, &all(), name, arguments.clone());
        assert_eq!(
            outcome.map_err(|e| e.0),
            Err(-32602),
            "{} {}",
            name,
            arguments
        );
        assert!(
            executor.argv().is_empty(),
            "{} ran {:?}",
            name,
            executor.argv()
        );
    }
}

#[test]
fn missing_required_arguments_are_a_tool_error() {
    let executor = Recorder::new();
    let out = invoke(&executor, &all(), "add_wiki_note", json!({"slug": null})).unwrap();
    assert_eq!(out["isError"], json!(true));
    assert_eq!(
        out["content"][0]["text"],
        json!("the following arguments are required: slug, text")
    );
    assert!(executor.argv().is_empty());
}

#[test]
fn fetch_snapshot_yeswehack_disclosure_omits_url() {
    let tools = tools_json(&all());
    let tool = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == json!("fetch_snapshot"))
        .unwrap();
    let required = tool["inputSchema"]["required"].as_array().unwrap();
    assert!(
        !required.iter().any(|v| v == "url"),
        "url must be optional: {}",
        tool["inputSchema"]
    );
    let executor = Recorder::new();
    let out = invoke(
        &executor,
        &all(),
        "fetch_snapshot",
        json!({
            "platform": "yeswehack",
            "kind": "disclosure",
            "name": "disclosure",
        }),
    )
    .unwrap();
    assert_eq!(out["isError"], json!(false), "{}", out);
    assert_eq!(
        executor.argv(),
        vec!["snapshot fetch --platform yeswehack --kind disclosure --name disclosure"]
    );
}

#[test]
fn the_default_set_is_small_and_toolsets_are_exact() {
    let default = listed(&Scope::default());
    assert_eq!(default.len(), 21, "{:?}", default);
    assert!(!default.contains(&"report_presence".to_string()));
    let presence = listed(&Scope::from_query("toolsets=presence").unwrap());
    assert_eq!(presence, ["report_presence", "poll_events"]);
    let two = listed(&Scope::from_query("toolsets=default%2Cwiki").unwrap());
    assert_eq!(two.len(), 23);
    let programs = listed(&Scope::from_query("toolsets=programs").unwrap());
    assert_eq!(
        programs,
        [
            "save_snapshot",
            "fetch_snapshot",
            "add_program",
            "update_program"
        ]
    );
    let admin = listed(&Scope::from_query("toolsets=admin").unwrap());
    for tool in ["add_program", "update_program"] {
        assert!(admin.contains(&tool.to_string()), "admin has {}", tool);
    }
    assert_eq!(listed(&all()).len(), 63);
    assert_eq!(
        listed(&Scope::from_query("toolsets=all").unwrap()).len(),
        51
    );
}

#[test]
fn read_only_lists_and_calls_only_reads() {
    let scope = Scope::from_query("toolsets=all&read_only=true").unwrap();
    let tools = tools_json(&scope);
    let tools = tools.as_array().unwrap();
    assert!(!tools.is_empty());
    for tool in tools {
        assert_eq!(
            tool["annotations"]["readOnlyHint"],
            json!(true),
            "{}",
            tool["name"]
        );
    }
    let executor = Recorder::new();
    let outcome = invoke(
        &executor,
        &scope,
        "add_hunt",
        json!({"slug": "h", "program": "a/b"}),
    );
    assert_eq!(outcome, Err((-32602, "Unknown tool: add_hunt".to_string())));
    assert!(executor.argv().is_empty());
}

#[test]
fn hidden_tools_cannot_be_called() {
    let executor = Recorder::new();
    let outcome = invoke(
        &executor,
        &Scope::default(),
        "set_report",
        json!({"ref": "f"}),
    );
    assert_eq!(
        outcome,
        Err((-32602, "Unknown tool: set_report".to_string()))
    );
    assert!(executor.argv().is_empty());
}

#[test]
fn bad_scope_requests_are_refused() {
    for query in [
        "toolsets=nope",
        "toolsets=",
        "readonly=true",
        "read_only=yes",
    ] {
        assert!(Scope::from_query(query).is_err(), "{}", query);
    }
}

#[test]
fn a_host_without_ffmpeg_does_not_offer_the_video_check() {
    let mut scope = all();
    scope.video = false;
    let tools = tools_json(&scope);
    let check = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == json!("check_finding"))
        .unwrap();
    assert_eq!(
        check["inputSchema"]["properties"]["check"]["enum"],
        json!(["form", "evidence", "notify"])
    );
    let executor = Recorder::new();
    let outcome = invoke(
        &executor,
        &scope,
        "check_finding",
        json!({"ref": "f", "check": "video"}),
    );
    assert_eq!(outcome.map_err(|e| e.0), Err(-32602));
    assert!(executor.argv().is_empty());
}

#[test]
fn every_tool_is_named_described_and_annotated() {
    let tools = tools_json(&all());
    let mut names: Vec<&str> = vec![];
    for tool in tools.as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        names.push(name);
        let verb = name.split('_').next().unwrap();
        assert!(
            [
                "add", "attach", "check", "commit", "create", "delete", "fetch", "get", "list",
                "package", "plan", "poll", "pull", "read", "record", "register", "render",
                "decide", "report", "resume", "review", "run", "save", "score", "search", "set",
                "start", "stop", "update",
            ]
            .contains(&verb),
            "{} is not verb_noun",
            name
        );
        let description = tool["description"].as_str().unwrap();
        assert!(
            description.len() < 250,
            "{}: {} chars",
            name,
            description.len()
        );
        for hint in ["readOnlyHint", "destructiveHint", "openWorldHint"] {
            assert!(
                tool["annotations"][hint].is_boolean(),
                "{} lacks {}",
                name,
                hint
            );
        }
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], json!("object"), "{}", name);
        assert_eq!(schema["additionalProperties"], json!(false), "{}", name);
        for key in ["anyOf", "oneOf", "allOf"] {
            assert!(schema.get(key).is_none(), "{} has {}", name, key);
        }
        if let Some(properties) = schema["properties"].as_object() {
            for (key, property) in properties {
                assert_ne!(
                    property["type"],
                    json!("object"),
                    "{}.{} is nested",
                    name,
                    key
                );
            }
        }
    }
    let count = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), count, "duplicate tool name");
}

/// Agent files allow tools with `zb*_<tool>`, because a registered server is
/// named `zb-<id>`. That pattern must not also match a longer tool name.
#[test]
fn no_tool_name_ends_another() {
    for short in TOOLS {
        let suffix = format!("_{}", short.name);
        for long in TOOLS {
            assert!(
                !long.name.ends_with(&suffix),
                "a rule for {} also allows {}",
                short.name,
                long.name
            );
        }
    }
}

/// OpenCode appends `codemode=false` to a non-loopback MCP URL.
#[test]
fn the_client_codemode_parameter_is_ignored() {
    assert_eq!(
        Scope::from_query("toolsets=wiki&codemode=false"),
        Scope::from_query("toolsets=wiki")
    );
}

#[test]
fn instructions_name_only_enabled_tools() {
    let scopes = [
        "",
        "toolsets=all",
        "toolsets=wiki",
        "toolsets=presence",
        "toolsets=all&read_only=true",
    ];
    for query in scopes {
        let scope = Scope::from_query(query).unwrap();
        let text = instructions(&scope);
        for tool in TOOLS {
            let mentioned = text
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .any(|word| word == tool.name);
            assert!(
                !mentioned || scope.has(tool.name),
                "{:?} mentions hidden tool {}",
                query,
                tool.name
            );
        }
    }
}

#[test]
fn operations_and_cli_only_leaves_cover_the_cli_exactly() {
    let literal = samples();
    let snapshots = snapshot_samples();
    let used: Vec<&str> = literal
        .iter()
        .map(|(name, arguments, _)| (*name, arguments))
        .chain(
            snapshots
                .iter()
                .map(|(name, arguments, _)| (*name, arguments)),
        )
        .flat_map(|(name, arguments)| {
            let tool = TOOLS.iter().find(|t| t.name == name).unwrap();
            let args = validate(tool, arguments.as_object().unwrap(), &all()).unwrap();
            let plan = (tool.route)(&args).unwrap();
            plan.calls.into_iter().map(|c| c.op)
        })
        .collect();
    for op in ops::OPS {
        assert!(used.contains(&op.name), "no tool runs {}", op.name);
    }

    // CLI-only leaves: operator upkeep (gc dedup/sweep, finding migrate),
    // one-time setup (init, workspace move, mcp connect, import), credentials
    // (auth login/logout/git-credential), long-running or host-bound work
    // (serve, mcp proxy, video record/frames/scan/fillcheck), a URL only git
    // uses (finding remote) and moving file bytes, which must not pass through
    // a model (file).
    let cli_only = [
        "gc dedup",
        "gc sweep",
        "finding migrate",
        "init",
        "workspace move",
        "mcp connect",
        "import policies",
        "import records",
        "auth login",
        "auth logout",
        "auth git-credential",
        "account reset-password",
        "serve",
        "mcp proxy",
        "video record",
        "video frames",
        "video scan",
        "video fillcheck",
        "finding remote",
        "file pull",
        "file push",
        "file status",
    ];
    let mut twinned: Vec<String> = ops::OPS.iter().map(|op| op.prefix.join(" ")).collect();
    twinned.extend(cli_only.iter().map(|s| s.to_string()));
    twinned.sort();
    let mut leaves: Vec<String> = crate::CLI_LEAVES.iter().map(|l| l.join(" ")).collect();
    leaves.sort();
    assert_eq!(twinned, leaves);
}

#[test]
fn verdict_exit_codes_are_results_and_real_failures_are_not() {
    let lint = Recorder::answering(1, "B1 unjustified: x\n", "");
    let out = invoke(&lint, &all(), "check_finding", json!({"ref": "f"})).unwrap();
    assert_eq!(out["isError"], json!(false), "{}", out);

    let missing = Recorder::answering(1, "", "finding not found\n");
    let out = invoke(&missing, &all(), "check_finding", json!({"ref": "f"})).unwrap();
    assert_eq!(out["isError"], json!(true), "{}", out);

    let ineligible = Recorder::answering(1, r#"{"verdict":"ineligible"}"#, "");
    let out = invoke(
        &ineligible,
        &all(),
        "check_repo",
        json!({"repo": "o/r", "program": "a/b"}),
    )
    .unwrap();
    assert_eq!(out["isError"], json!(false), "{}", out);
}

#[test]
fn warnings_stay_out_of_the_json_block() {
    let executor = Recorder::answering(0, r#"[{"id":"a","x":null}]"#, "skipped 1 record\n");
    let out = invoke(&executor, &all(), "list_findings", json!({})).unwrap();
    let body: Value = serde_json::from_str(out["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body, json!({"total": 1, "items": [{"id": "a"}]}));
    assert_eq!(
        out["content"][1]["text"],
        json!("[stderr]\nskipped 1 record\n")
    );
}

#[test]
fn presence_output_is_passed_through_untouched() {
    let executor = Recorder::answering(0, r#"{"events":[],"acked_at":null}"#, "");
    let out = invoke(&executor, &all(), "poll_events", json!({"agent": "a"})).unwrap();
    assert_eq!(
        out["content"][0]["text"],
        json!(r#"{"events":[],"acked_at":null}"#)
    );
}

#[test]
fn a_failure_after_a_write_says_the_write_stayed() {
    struct SecondFails(Mutex<u32>);
    impl ToolExecutor for SecondFails {
        fn run(&self, _name: &str, _argv: &[String]) -> Result<ToolOutcome, String> {
            let mut n = self.0.lock().unwrap();
            *n += 1;
            Ok(ToolOutcome {
                code: if *n == 1 { 0 } else { 1 },
                stdout: String::new(),
                stderr: if *n == 1 {
                    String::new()
                } else {
                    "no such finding".to_string()
                },
            })
        }
    }
    let params =
        json!({"name": "update_hunt", "arguments": {"ref": "h", "set": ["a=b"], "finding": "f"}});
    let out = handle_call(
        Some(&params),
        None,
        &SecondFails(Mutex::new(0)),
        &all(),
        Transport::Stdio,
    )
    .unwrap();
    assert_eq!(out["isError"], json!(true));
    assert_eq!(
        out["content"][0]["text"],
        json!("no such finding\n[earlier changes in this call were applied]")
    );
}

fn property(tool: &str, name: &str) -> Value {
    let tools = tools_json(&all());
    let tool = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == json!(tool))
        .unwrap();
    tool["inputSchema"]["properties"][name].clone()
}

#[test]
fn add_hunt_lists_the_hunt_states() {
    assert_eq!(
        property("add_hunt", "state")["enum"],
        json!([
            "open",
            "blocked",
            "closed-positive",
            "closed-negative",
            "closed-duplicate"
        ])
    );
}

/// Over HTTP the client cannot see the server's folders, so every file it
/// names is read from, and confined to, the finding folder.
#[test]
fn file_arguments_are_confined_only_over_http() {
    let with_files = [
        (
            "set_poc",
            json!({"ref": "f", "part": "record", "sectionsFile": "s", "evidence": ["e"]}),
        ),
        (
            "set_poc",
            json!({"ref": "f", "part": "section", "section": "steps", "file": "s"}),
        ),
        ("set_video", json!({"ref": "f", "fromFile": "v"})),
        ("update_finding", json!({"ref": "f", "attach": ["a"]})),
        ("attach_file", json!({"ref": "f", "files": ["a"]})),
    ];
    for (name, arguments) in with_files {
        for (transport, confined) in [(Transport::Http, true), (Transport::Stdio, false)] {
            let executor = Recorder::new();
            let params = json!({"name": name, "arguments": arguments});
            handle_call(Some(&params), None, &executor, &all(), transport).unwrap();
            let argv = executor.argv();
            assert_eq!(
                argv[0].ends_with(" --in-finding"),
                confined,
                "{name} {transport:?}: {argv:?}"
            );
        }
    }
    for (name, arguments) in [
        (
            "attach_file",
            json!({"ref": "f", "files": ["a"], "ownFiles": false}),
        ),
        (
            "update_finding",
            json!({"ref": "f", "attach": ["a"], "ownFiles": false}),
        ),
    ] {
        let executor = Recorder::new();
        let params = json!({"name": name, "arguments": arguments});
        handle_call(Some(&params), None, &executor, &all(), Transport::Http).unwrap();
        let argv = executor.argv();
        assert!(
            argv[0].contains(" --own-files") && argv[0].ends_with(" --in-finding"),
            "{name} over HTTP must stay confined: {argv:?}"
        );
        let executor = Recorder::new();
        let params = json!({"name": name, "arguments": arguments});
        handle_call(Some(&params), None, &executor, &all(), Transport::Stdio).unwrap();
        let argv = executor.argv();
        assert!(
            !argv[0].contains(" --own-files") && !argv[0].contains(" --in-finding"),
            "{name} over stdio keeps the caller's choice: {argv:?}"
        );
    }
    let executor = Recorder::new();
    let params = json!({"name": "set_receipt", "arguments": {"ref": "f"}});
    handle_call(Some(&params), None, &executor, &all(), Transport::Http).unwrap();
    assert_eq!(executor.argv(), ["receipt set f"]);
}

/// Snapshot bodies travel on stdin as the proxy-provided capture payload.
#[test]
fn snapshot_bodies_are_sent_on_stdin_and_not_capped_by_one_argument() {
    let executor = Recorder::new();
    let long = "x".repeat(MAX_INLINE_BYTES + 1);
    let raw = json!({
        "text": long,
        "html": "x".repeat(MAX_INLINE_BYTES + 1),
    })
    .to_string();
    let params = json!({
        "name": "save_snapshot",
        "arguments": {
            "program": "a/b",
            "kind": "rules",
            "name": "policy",
            "source": "https://example.invalid/policy",
            "payloadB64": zb_core::snapshots::base64_encode(raw.as_bytes()),
        }
    });
    let result = handle_call(Some(&params), None, &executor, &all(), Transport::Http).unwrap();
    assert_eq!(result["isError"], json!(false), "{}", result);
    let argv = executor.argv();
    assert_eq!(
        argv,
        ["snapshot save --program a/b --kind rules --name policy --source https://example.invalid/policy --payload-stdin"]
    );
    let inputs = executor.inputs();
    assert_eq!(inputs.len(), 1);
    assert_eq!(
        inputs[0].as_deref(),
        Some(raw.as_bytes()),
        "server forwards the decoded capture payload on stdin"
    );

    let executor = Recorder::new();
    let direct = json!({
        "name": "save_snapshot",
        "arguments": {
            "program": "a/b",
            "kind": "rules",
            "name": "policy",
            "source": "https://example.invalid/policy",
            "file": "/home/someone/page.json",
        }
    });
    let result = handle_call(Some(&direct), None, &executor, &all(), Transport::Http).unwrap();
    assert_eq!(result["isError"], json!(true));
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("zb mcp proxy"), "{}", text);
    assert!(executor.argv().is_empty());

    let executor = Recorder::new();
    let unchecked = invoke(
        &executor,
        &all(),
        "save_snapshot",
        json!({
            "program": "a/b",
            "kind": "rules",
            "name": "policy",
            "source": "https://example.invalid/policy",
            "notStated": true,
        }),
    )
    .unwrap();
    assert_eq!(unchecked["isError"], json!(false));
    assert_eq!(
        executor.argv(),
        ["snapshot save --program a/b --kind rules --name policy --source https://example.invalid/policy --not-stated"]
    );
    assert_eq!(executor.inputs(), [None]);
}

#[test]
fn snapshot_capture_file_is_confined_and_read_on_the_client() {
    let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/zb-tests/mcp-snapshot")
        .join(format!("{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let store = base.join("store");
    let workspace = base.join("ws");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::create_dir_all(workspace.join(".scratch")).unwrap();
    std::fs::write(
        store.join("config.json"),
        json!({"workspace": workspace.to_str().unwrap()}).to_string(),
    )
    .unwrap();
    let capture = workspace.join(".scratch/page.json");
    std::fs::write(
        &capture,
        json!({"text": "page body", "html": "<p>page body</p>"}).to_string(),
    )
    .unwrap();
    let outside = base.join("outside.json");
    std::fs::write(
        &outside,
        json!({"text": "secret", "html": "<p>secret</p>"}).to_string(),
    )
    .unwrap();
    let root = store.to_str().unwrap();

    let executor = Recorder::new();
    let params = json!({
        "name": "save_snapshot",
        "arguments": {
            "program": "a/b",
            "kind": "scope",
            "name": "page",
            "source": "https://example.invalid/page",
            "file": capture.to_str().unwrap(),
        }
    });
    let result = handle_call(
        Some(&params),
        Some(root),
        &executor,
        &all(),
        Transport::Stdio,
    )
    .unwrap();
    assert_eq!(result["isError"], json!(false), "{}", result);
    assert_eq!(executor.argv().len(), 1);
    assert!(
        executor.argv()[0].starts_with("snapshot save --program a/b --kind scope --name page --source https://example.invalid/page --payload-stdin --root "),
        "{:?}",
        executor.argv()
    );
    let inputs = executor.inputs();
    let payload: Value =
        serde_json::from_slice(inputs[0].as_ref().expect("stdin payload")).unwrap();
    assert_eq!(payload["text"], json!("page body"));
    assert_eq!(payload["html"], json!("<p>page body</p>"));

    let executor = Recorder::new();
    let escaped = json!({
        "name": "save_snapshot",
        "arguments": {
            "program": "a/b",
            "kind": "scope",
            "name": "page",
            "source": "https://example.invalid/page",
            "file": outside.to_str().unwrap(),
        }
    });
    let result = handle_call(
        Some(&escaped),
        Some(root),
        &executor,
        &all(),
        Transport::Stdio,
    )
    .unwrap();
    assert_eq!(result["isError"], json!(true));
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("outside the allowed"), "{}", text);
    assert!(executor.argv().is_empty());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_value_too_long_for_one_argument_is_refused_before_anything_runs() {
    let fits = "x".repeat(MAX_INLINE_BYTES);
    let long = "x".repeat(MAX_INLINE_BYTES + 1);
    let executor = Recorder::new();
    let section =
        |text: &str| json!({"ref": "f", "part": "section", "section": "steps", "text": text});
    let ok = invoke(&executor, &all(), "set_poc", section(&fits)).unwrap();
    assert_eq!(ok["isError"], false);
    for (name, arguments, advice) in [
        ("set_poc", section(&long), "pass its path in `file`"),
        (
            "set_poc",
            json!({"ref": "f", "part": "record", "sections": long}),
            "pass its path in `sectionsFile`",
        ),
        (
            "set_poc",
            json!({"ref": "f", "part": "record", "checklist": long}),
            "pass its path in `checklistFile`",
        ),
        (
            "set_video",
            json!({"ref": "f", "script": long}),
            "pass its path in `fromFile`",
        ),
        (
            "update_finding",
            json!({"ref": "f", "set": [long]}),
            "`set` holds a value of 131072 bytes",
        ),
    ] {
        let executor = Recorder::new();
        let result = invoke(&executor, &all(), name, arguments).unwrap();
        assert_eq!(result["isError"], true, "{name}");
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(advice), "{name}: {text}");
        assert!(executor.argv().is_empty());
    }
}

#[test]
fn set_poc_lists_the_section_names() {
    assert_eq!(
        property("set_poc", "section")["enum"],
        json!([
            "scope",
            "rules_sources_hashes",
            "steps",
            "observed_output",
            "negative_control",
            "fresh_rerun",
            "hashes",
            "residual_risk",
            "compliance_statement"
        ])
    );
}

#[test]
fn fetch_snapshot_description_names_all_login_wall_refusals() {
    let tools = tools_json(&all());
    let tool = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == json!("fetch_snapshot"))
        .unwrap();
    let description = tool["description"].as_str().unwrap();
    assert!(description.contains("login walls"), "{}", description);
    assert!(description.contains("password"), "{}", description);
    assert!(description.contains("username-first"), "{}", description);
    assert!(description.contains("redirect"), "{}", description);
}

#[test]
fn list_records_scopes_filters_to_their_kinds() {
    assert_eq!(
        property("list_records", "program")["description"],
        json!("kind=hunt only")
    );
    assert_eq!(
        property("list_records", "platform")["description"],
        json!("kind=program only")
    );
    assert_eq!(
        property("list_records", "state")["description"],
        json!("kind=program or kind=hunt only")
    );
    assert_eq!(
        property("list_records", "batch")["description"],
        json!("kind=hunt only")
    );
    let tools = tools_json(&all());
    let description = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == json!("list_records"))
        .unwrap()["description"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(description.contains("others=none"), "{}", description);

    let executor = Recorder::new();
    let (code, message) = invoke(
        &executor,
        &all(),
        "list_records",
        json!({"kind": "snapshot_gaps", "program": "a/b"}),
    )
    .unwrap_err();
    assert_eq!(code, -32602);
    assert!(
        message.contains("`program` does not apply to kind=snapshot_gaps"),
        "{}",
        message
    );
    assert!(executor.argv().is_empty());
}

#[test]
fn set_poc_describes_the_two_record_files() {
    assert_eq!(
        property("set_poc", "sectionsFile")["description"],
        json!("JSON object with one non-empty string for every name listed under section")
    );
    assert_eq!(
        property("set_poc", "checklistFile")["description"],
        json!("JSON array of 7 objects {n: 1-7 in order, status: pass|NA|fail, evidence: string, may be empty only for NA}")
    );
}

mod common;
use std::fs;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::process::ChildStdin;
use std::process::ChildStdout;
use std::process::Command;
use std::process::Stdio;

use common::*;
use serde_json::json;
use serde_json::Value;

const URL: &str = "http://127.0.0.1:8765/mcp?toolsets=default,stages,wiki,ops,programs";

fn proxy_command(url: &str) -> Value {
    json!(["/opt/zb/bin/zb", "mcp", "proxy", "--url", url])
}

fn local_command() -> Value {
    json!(["/opt/zb/bin/zb", "mcp"])
}

/// A workspace marked for the test store, with no MCP config yet.
fn workspace(t: &T, name: &str) -> PathBuf {
    let ws = t.tmp.join(name);
    fs::create_dir_all(&ws).unwrap();
    let marker = json!({"role": "workspace", "store": t.root.display().to_string()});
    fs::write(ws.join(".zubug"), marker.to_string()).unwrap();
    ws
}

fn write_project_file(ws: &Path, name: &str, text: &str) {
    fs::create_dir_all(ws.join(".opencode")).unwrap();
    fs::write(ws.join(".opencode").join(name), text).unwrap();
}

fn write_config(ws: &Path, text: &str) {
    write_project_file(ws, "opencode.json", text);
}

fn config_with(entry: Value) -> String {
    json!({"mcp": {"servers": {"zb-0123abcd": entry}}}).to_string()
}

fn server_config() -> String {
    config_with(json!({"type": "local", "command": proxy_command(URL)}))
}

fn register(ws: &Path, command: Value) {
    write_config(
        ws,
        &config_with(json!({"type": "local", "command": command})),
    );
}

/// A server entry in a file only a JSONC parser can read.
fn commented_server_config() -> String {
    format!("// written by hand\n{}", server_config())
}

const COMMENTED_WITHOUT_ZB: &str = "{\n  // theme only\n  \"theme\": \"dark\",\n}\n";

/// Make `ws` the workspace the store itself names, as `zb init DIR` does.
fn point_store_at(t: &T, ws: &Path) {
    let config = json!({"workspace": ws.display().to_string()});
    fs::write(t.root.join("config.json"), config.to_string()).unwrap();
}

/// `zb` without `--root`, finding the store the way a shell would, and
/// without the internal MCP marker so a direct call is refused.
fn zb_in(t: &T, args: &[&str], cwd: &Path) -> (i32, String, String) {
    t.run_cwd_direct(args, cwd, false)
}

fn server_workspace(t: &T) -> PathBuf {
    let ws = workspace(t, "ws");
    register(&ws, proxy_command(URL));
    ws
}

fn refusal(command: &str, advice: &str) -> String {
    format!(
        "zb: this workspace uses the server at http://127.0.0.1:8765/mcp; \"{command}\" would use the local store.\n{advice} --root DIR targets a local store on purpose.\n"
    )
}

fn internal_refusal(command: &str, advice: &str) -> String {
    format!("zb: \"{command}\" is an internal command; {advice}\n")
}

#[test]
fn a_write_in_a_server_workspace_is_refused_and_names_the_tool() {
    let t = T::new();
    t.init();
    let ws = server_workspace(&t);

    let (code, out, err) = zb_in(&t, &["program", "add", "hackerone/example"], &ws);

    assert_eq!(code, 1, "{out} {err}");
    assert_eq!(
        err,
        internal_refusal("program add", "Use the MCP tool add_program.")
    );
}

#[test]
fn a_record_command_is_refused_in_a_local_store() {
    let t = T::new();
    t.init();

    let (code, out, err) = t.run_opts_direct(
        &["platform", "add", "one", "--name", "One"],
        true,
        None,
        &[],
    );

    assert_eq!((code, out.as_str()), (1, ""));
    assert_eq!(
        err,
        internal_refusal(
            "platform add",
            "Use the MCP tool add_platform (admin toolset)."
        )
    );
}

#[test]
fn a_read_in_a_server_workspace_is_refused() {
    let t = T::new();
    t.init();
    let ws = server_workspace(&t);

    let (code, out, err) = zb_in(&t, &["finding", "list"], &ws);

    assert_eq!((code, out.as_str()), (1, ""));
    assert_eq!(
        err,
        internal_refusal("finding list", "Use the MCP tool list_findings.")
    );
}

#[test]
fn a_finding_remote_command_names_what_replaces_it() {
    let t = T::new();
    t.init();
    let ws = server_workspace(&t);

    let (code, _out, err) = zb_in(&t, &["finding", "remote"], &ws);

    assert_eq!(
        (code, err),
        (
            1,
            refusal("finding remote", "Use zb file pull and zb file push.")
        )
    );
}

#[test]
fn finding_git_commands_are_internal_and_name_commit_finding() {
    let t = T::new();
    t.init();

    for command in ["finding git-init", "finding commit"] {
        let args: Vec<&str> = command.split(' ').collect();
        let (code, _out, err) = t.run_opts_direct(&args, true, None, &[]);

        assert_eq!(code, 1);
        assert_eq!(
            err,
            internal_refusal(command, "Use the MCP tool commit_finding.")
        );
    }
}

#[test]
fn every_refused_command_leaves_the_store_untouched() {
    let t = T::new();
    t.init();
    t.zb_ok(&["platform", "add", "hackerone", "--name", "HackerOne"]);
    let ws = server_workspace(&t);
    let before = tree_snapshot(&t.root);

    let runs: Vec<(i32, String)> = REFUSED
        .iter()
        .map(|leaf| {
            let args: Vec<&str> = leaf.split(' ').collect();
            let (code, _out, err) = zb_in(&t, &args, &ws);
            (code, err)
        })
        .collect();

    let accepted: Vec<&str> = REFUSED
        .iter()
        .zip(&runs)
        .filter(|(leaf, (code, err))| {
            *code != 1
                || !(err.contains(&format!("\"{leaf}\" is an internal command"))
                    || err.contains(&format!("\"{leaf}\" would use the local store")))
        })
        .map(|(leaf, _)| *leaf)
        .collect();
    assert_eq!(accepted, Vec::<&str>::new());
    assert_eq!(tree_snapshot(&t.root), before);
}

#[test]
fn every_leaf_is_either_refused_or_runs() {
    let mut listed: Vec<&str> = REFUSED.iter().chain(RUNS).copied().collect();
    listed.sort_unstable();
    let mut leaves: Vec<String> = zb_cli::CLI_LEAVES.iter().map(|l| l.join(" ")).collect();
    leaves.sort();
    assert_eq!(listed, leaves);
}

/// A source string that tells a reader to run a refused command must name the
/// MCP tool instead. The two exact literals below are labels, not instructions:
/// the legacy view header kept for old hashes, and the price-resolution schema
/// title.
#[test]
fn source_strings_do_not_name_refused_commands() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let allowed = ["\"zb stages generate\"", "\"zb finding price resolution\""];
    let leaves: Vec<&str> = REFUSED
        .iter()
        .copied()
        .filter(|leaf| *leaf != "finding remote")
        .collect();
    let mut hits = Vec::new();
    let mut stack = vec![repo.join("crates")];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                let name = path.file_name().and_then(|n| n.to_str());
                if name == Some("tests") || name == Some("tear-model") {
                    continue;
                }
                stack.push(path);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                let text = fs::read_to_string(&path).unwrap();
                scan_refused_commands(&path, &text, &leaves, &allowed, true, &mut hits);
            }
        }
    }
    for dir in ["configs", "scripts"] {
        let mut stack = vec![repo.join(dir)];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    let name = path.file_name().and_then(|n| n.to_str());
                    if name == Some("node_modules") || name == Some("__pycache__") {
                        continue;
                    }
                    stack.push(path);
                } else if let Ok(text) = fs::read_to_string(&path) {
                    scan_refused_commands(&path, &text, &leaves, &allowed, false, &mut hits);
                }
            }
        }
    }
    assert!(
        hits.is_empty(),
        "source strings name refused commands:\n{}",
        hits.join("\n")
    );
}

fn scan_refused_commands(
    path: &Path,
    text: &str,
    leaves: &[&str],
    allowed: &[&str],
    skip_comments: bool,
    hits: &mut Vec<String>,
) {
    for (i, line) in text.lines().enumerate() {
        if skip_comments && line.trim_start().starts_with("//") {
            continue;
        }
        let mut rest = line.to_string();
        for literal in allowed {
            rest = rest.replace(literal, "");
        }
        for leaf in leaves {
            if rest.contains(&format!("zb {leaf}")) {
                hits.push(format!("{}:{}: zb {}", path.display(), i + 1, leaf));
            }
        }
    }
}

#[test]
fn commands_about_this_machine_still_run_in_a_server_workspace() {
    let t = T::new();
    t.init();
    let ws = server_workspace(&t);

    let refused: Vec<&str> = RUNS
        .iter()
        .copied()
        // Long-running or waiting on stdin; their help is enough to reach the check.
        .filter(|leaf| !matches!(*leaf, "serve" | "mcp proxy" | "auth git-credential"))
        .filter(|leaf| {
            let mut args: Vec<&str> = leaf.split(' ').collect();
            // Without arguments these stop at parsing or do nothing harmful.
            if matches!(*leaf, "init" | "mcp connect" | "auth logout") {
                args.push("--no-such-option");
            }
            let empty = t.tmp.join("empty-path").display().to_string();
            let (_code, _out, err) =
                t.run_opts_direct(&args, false, Some(&ws), &[("PATH", &empty)]);
            err.contains("would use the local store")
        })
        .collect();

    assert_eq!(refused, Vec::<&str>::new());
}

#[test]
fn an_ssh_entry_makes_a_server_workspace() {
    let t = T::new();
    t.init();
    let ws = workspace(&t, "ws");
    register(
        &ws,
        json!(["ssh", "hunt-host", "ZUBUG_DATA=/srv/zubug-store zb mcp"]),
    );

    let (code, _out, err) = zb_in(&t, &["finding", "remote"], &ws);

    assert_eq!(code, 1);
    assert!(
        err.starts_with("zb: this workspace uses the server at hunt-host; \"finding remote\""),
        "{err}"
    );
}

#[test]
fn the_workspace_is_found_from_a_folder_below_it() {
    let t = T::new();
    t.init();
    let ws = server_workspace(&t);
    let below = ws.join("notes/today");
    fs::create_dir_all(&below).unwrap();

    let (code, _out, err) = zb_in(&t, &["finding", "remote"], &below);

    assert_eq!(code, 1);
    assert!(err.contains("would use the local store"), "{err}");
}

#[test]
fn the_stores_own_workspace_counts_from_any_folder() {
    let t = T::new();
    t.init();
    let ws = server_workspace(&t);
    point_store_at(&t, &ws);
    let elsewhere = t.tmp.join("cache");
    fs::create_dir_all(&elsewhere).unwrap();
    let store = t.root.display().to_string();

    let (code, _out, err) = t.run_opts_direct(
        &["finding", "remote"],
        false,
        Some(&elsewhere),
        &[("ZUBUG_DATA", &store)],
    );

    assert_eq!(code, 1);
    assert!(err.contains("would use the local store"), "{err}");
}

#[test]
fn a_disabled_server_entry_is_ignored() {
    let t = T::new();
    t.init();
    let ws = workspace(&t, "ws");
    let config = json!({"mcp": {"servers": {"zb-0123abcd":
        {"type": "local", "command": proxy_command(URL), "disabled": true}}}});
    write_config(&ws, &config.to_string());

    let (code, _out, err) = zb_in(&t, &["doctor"], &ws);

    assert_eq!(code, 0, "{err}");
}

#[test]
fn another_mcp_servers_proxy_is_not_zbs() {
    let t = T::new();
    t.init();
    let ws = workspace(&t, "ws");
    let config = json!({"mcp": {"servers": {
        "zb-backup": {"type": "local", "command": proxy_command(URL)},
        "other": {"type": "local", "command": ["ssh", "host", "run"]},
    }}});
    write_config(&ws, &config.to_string());

    let (code, _out, err) = zb_in(&t, &["doctor"], &ws);

    assert_eq!(code, 0, "{err}");
}

#[test]
fn a_local_entry_or_no_entry_keeps_the_local_store() {
    let t = T::new();
    t.init();
    let local = workspace(&t, "local");
    register(&local, local_command());
    let bare = workspace(&t, "bare");

    let (first, _out, first_err) = zb_in(&t, &["doctor"], &local);
    let (second, _out, second_err) = zb_in(&t, &["doctor"], &bare);

    assert_eq!((first, second), (0, 0), "{first_err} {second_err}");
}

#[test]
fn root_does_not_bypass_the_record_refusal() {
    let t = T::new();
    t.init();
    let ws = server_workspace(&t);
    point_store_at(&t, &ws);

    let (code, _out, err) =
        t.run_cwd_direct(&["platform", "add", "one", "--name", "One"], &ws, true);

    assert_eq!(code, 1);
    assert_eq!(
        err,
        internal_refusal(
            "platform add",
            "Use the MCP tool add_platform (admin toolset)."
        )
    );
}

#[test]
fn root_targets_a_local_store_for_finding_remote() {
    let t = T::new();
    t.init();
    let ws = server_workspace(&t);
    point_store_at(&t, &ws);
    t.zb_ok(&["platform", "add", "hackerone", "--name", "HackerOne"]);
    t.zb_ok(&["program", "add", "hackerone/acme"]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    t.zb_ok(&["finding", "git-init", "hackerone/acme/x"]);
    t.zb_ok(&["config", "set", "server.port=8765"]);

    let (code, out, err) = t.run_cwd_direct(&["finding", "remote", "hackerone/acme/x"], &ws, true);

    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), "http://127.0.0.1:8765/git/hackerone/acme/x");
}

#[test]
fn an_empty_root_is_not_an_override() {
    let t = T::new();
    t.init();
    let ws = server_workspace(&t);

    let (code, _out, err) = zb_in(&t, &["--root=", "finding", "remote"], &ws);

    assert_eq!(code, 1);
    assert_eq!(
        err,
        refusal("finding remote", "Use zb file pull and zb file push.")
    );
}

fn assert_cannot_tell(run: (i32, String, String), file: &str) {
    let (code, out, err) = run;
    assert_eq!(code, 1, "{out} {err}");
    assert!(
        err.starts_with("zb: cannot tell whether this workspace uses a server: "),
        "{err}"
    );
    assert!(err.contains(file), "{err}");
    assert!(err.contains("--root DIR"), "{err}");
}

fn remote_in(t: &T, ws: &Path) -> (i32, String, String) {
    zb_in(t, &["finding", "remote"], ws)
}

#[test]
fn an_unreadable_workspace_config_is_not_taken_for_local() {
    let t = T::new();
    t.init();
    let ws = workspace(&t, "ws");
    write_config(&ws, &commented_server_config());

    assert_cannot_tell(remote_in(&t, &ws), "opencode.json");
}

#[test]
fn a_server_entry_in_jsonc_alone_is_found() {
    let t = T::new();
    t.init();
    let ws = workspace(&t, "ws");
    write_project_file(&ws, "opencode.jsonc", &server_config());

    let (code, _out, err) = zb_in(&t, &["finding", "remote"], &ws);

    assert_eq!(code, 1);
    assert_eq!(
        err,
        refusal("finding remote", "Use zb file pull and zb file push.")
    );
}

#[test]
fn a_server_entry_in_jsonc_beside_a_local_json_is_found() {
    let t = T::new();
    t.init();
    let ws = workspace(&t, "ws");
    register(&ws, local_command());
    write_project_file(&ws, "opencode.jsonc", &server_config());

    let (code, _out, err) = zb_in(&t, &["finding", "remote"], &ws);

    assert_eq!(code, 1);
    assert_eq!(
        err,
        refusal("finding remote", "Use zb file pull and zb file push.")
    );
}

#[test]
fn a_commented_jsonc_that_names_zb_is_not_taken_for_local() {
    let t = T::new();
    t.init();
    let ws = workspace(&t, "ws");
    write_project_file(&ws, "opencode.jsonc", &commented_server_config());

    assert_cannot_tell(remote_in(&t, &ws), "opencode.jsonc");
}

#[test]
fn a_commented_jsonc_that_names_zb_beside_a_local_json_is_not_taken_for_local() {
    let t = T::new();
    t.init();
    let ws = workspace(&t, "ws");
    register(&ws, local_command());
    write_project_file(&ws, "opencode.jsonc", &commented_server_config());

    assert_cannot_tell(remote_in(&t, &ws), "opencode.jsonc");
}

#[test]
fn a_jsonc_that_cannot_hold_a_zb_entry_is_ignored() {
    let t = T::new();
    t.init();
    let ws = workspace(&t, "ws");
    register(&ws, local_command());
    write_project_file(&ws, "opencode.jsonc", COMMENTED_WITHOUT_ZB);

    let (code, _out, err) = zb_in(&t, &["doctor"], &ws);

    assert_eq!(code, 0, "{err}");
}

#[test]
fn a_commented_json_that_cannot_hold_a_zb_entry_is_ignored() {
    let t = T::new();
    t.init();
    let ws = workspace(&t, "ws");
    write_config(&ws, COMMENTED_WITHOUT_ZB);

    let (code, _out, err) = zb_in(&t, &["doctor"], &ws);

    assert_eq!(code, 0, "{err}");
}

#[test]
fn an_unreadable_store_config_is_not_taken_for_no_server() {
    let t = T::new();
    t.init();
    fs::write(t.root.join("config.json"), "{\"workspace\": ").unwrap();
    let elsewhere = t.tmp.join("cache");
    fs::create_dir_all(&elsewhere).unwrap();
    let store = t.root.display().to_string();

    let run = t.run_opts_direct(
        &["finding", "remote"],
        false,
        Some(&elsewhere),
        &[("ZUBUG_DATA", &store)],
    );

    assert_cannot_tell(run, "config.json");
}

#[test]
fn a_server_entry_edited_by_hand_still_counts() {
    let t = T::new();
    t.init();
    let ws = workspace(&t, "ws");
    let local = |command: Value| json!({"type": "local", "command": command});
    let joined = format!("--url={URL}");
    let shell = format!("zb mcp proxy --url '{URL}'");
    let proxy = "http://127.0.0.1:8765/mcp";
    let ssh = "hunt-host";
    let entries = [
        (local(json!(["zb", "mcp", "proxy", joined])), proxy),
        (
            local(json!(["npx", "zb", "mcp", "proxy", "--url", URL])),
            proxy,
        ),
        (
            local(json!(["zb", "mcp", "proxy", "--x", "--url", URL])),
            proxy,
        ),
        (
            local(json!(["zb", "mcp", "--root", "/s", "proxy", "--url", URL])),
            proxy,
        ),
        (local(json!(["sh", "-c", shell])), proxy),
        (json!({"type": "remote", "url": URL}), proxy),
        (local(json!(["/usr/bin/ssh", "hunt-host", "zb mcp"])), ssh),
        (local(json!(["ssh", "hunt-host", "zb", "mcp"])), ssh),
        (
            local(json!(["ssh", "-p", "2222", "-T", "hunt-host", "zb mcp"])),
            ssh,
        ),
        (
            local(json!([
                "ssh",
                "-Ti",
                "key",
                "-p2222",
                "hunt-host",
                "zb mcp"
            ])),
            ssh,
        ),
        (local(json!(["ssh", "hunt-host"])), ssh),
        (local(json!(["sh", "-c", "exec ssh hunt-host zb mcp"])), ssh),
    ];

    let missed: Vec<String> = entries
        .iter()
        .filter_map(|(entry, server)| {
            write_config(&ws, &config_with(entry.clone()));
            let (_code, _out, err) = zb_in(&t, &["finding", "remote"], &ws);
            let expected = format!("zb: this workspace uses the server at {server}; ");
            (!err.starts_with(&expected)).then(|| format!("{entry}: {err}"))
        })
        .collect();

    assert_eq!(missed, Vec::<String>::new());
}

#[test]
fn help_is_still_shown_in_a_server_workspace() {
    let t = T::new();
    t.init();
    let ws = server_workspace(&t);

    let (code, out, err) = zb_in(&t, &["init", "--help"], &ws);

    assert_eq!(code, 0, "{err}");
    assert!(out.starts_with("usage: zb init"), "{out}");
}

#[test]
fn a_help_flag_used_as_a_value_does_not_skip_the_check() {
    let t = T::new();
    t.init();
    let ws = server_workspace(&t);

    let (code, _out, err) = zb_in(&t, &["wiki", "note", "add", "xss", "--text", "-h"], &ws);

    assert_eq!(code, 1);
    assert_eq!(
        err,
        internal_refusal("wiki note add", "Use the MCP tool add_wiki_note.")
    );
}

/// A running `zb mcp`, spoken to one JSON-RPC line at a time.
struct Stdio1 {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl Stdio1 {
    fn start(t: &T, args: &[&str], cwd: &Path, env: &[(&str, &str)]) -> Stdio1 {
        let mut cmd = Command::new(zb_bin());
        cmd.args(args);
        isolate_zb_env(&mut cmd, &t.home);
        cmd.env_remove("ZB_MCP_TOOLSETS")
            .env_remove("ZB_MCP_READ_ONLY");
        for (key, value) in env {
            cmd.env(key, value);
        }
        let mut child = cmd
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn zb");
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        let mut server = Stdio1 {
            child,
            stdin,
            stdout,
        };
        let init = server.request(
            "initialize",
            json!({"capabilities": {"zb_api": {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}}),
        );
        assert!(init["result"].is_object(), "initialize: {init}");
        server
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let line = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(self.stdin.as_mut().expect("stdin"), "{line}").expect("write request");
        let mut reply = String::new();
        self.stdout.read_line(&mut reply).expect("read reply");
        serde_json::from_str(&reply).unwrap_or_else(|e| panic!("bad reply to {line}: {e}"))
    }
}

impl Drop for Stdio1 {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.wait();
    }
}

#[test]
fn a_local_mcp_server_keeps_working_when_the_store_names_a_server_workspace() {
    let t = T::new();
    t.init();
    let remote = workspace(&t, "remote");
    register(&remote, proxy_command(URL));
    point_store_at(&t, &remote);
    let local = workspace(&t, "local");
    register(&local, local_command());
    let store = t.root.display().to_string();
    let mut mcp = Stdio1::start(
        &t,
        &["mcp", "--toolsets", "admin"],
        &local,
        &[("ZUBUG_DATA", &store)],
    );

    let reply = mcp.request(
        "tools/call",
        json!({"name": "add_platform", "arguments": {"id": "one", "name": "One"}}),
    );

    assert_eq!(reply["result"]["isError"], json!(false), "{reply}");
}

/// A `zb serve` on a loopback port the system picked.
struct Server {
    child: Child,
    port: u16,
}

impl Server {
    fn start(t: &T, cwd: &Path, token: &str) -> Server {
        let token_file = t.tmp.join("server-token");
        fs::write(&token_file, format!("{token}\n")).unwrap();
        fs::set_permissions(
            &token_file,
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )
        .unwrap();
        let admin_token_file = write_admin_token(&t.tmp, 0o600);
        let mut cmd = Command::new(zb_bin());
        cmd.args(["--root", &t.root.display().to_string(), "serve"]);
        cmd.args([
            "--port",
            "0",
            "--token-file",
            token_file.to_str().unwrap(),
            "--admin-token-file",
            admin_token_file.to_str().unwrap(),
        ]);
        isolate_zb_env(&mut cmd, &t.home);
        let mut child = cmd
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn zb serve");
        let mut reader = BufReader::new(child.stderr.take().expect("stderr"));
        let port = (&mut reader)
            .lines()
            .map(|line| line.expect("read stderr"))
            .find_map(|line| {
                let rest = line.split("http://127.0.0.1:").nth(1)?;
                rest.split(|c: char| !c.is_ascii_digit())
                    .next()?
                    .parse()
                    .ok()
            })
            .expect("zb serve prints its address");
        std::thread::spawn(move || std::io::copy(&mut reader, &mut std::io::sink()));
        Server { child, port }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn the_admin_url_keeps_admin_adds_programs_and_reaches_add_program_on_the_server() {
    let t = T::new();
    t.init();
    let ws = workspace(&t, "ws");
    point_store_at(&t, &ws);
    register(&ws, proxy_command(URL));
    let token = "server-refusal-test-token-0123456789";
    // The server's own tool processes start inside a server workspace.
    let server = Server::start(&t, &ws, token);
    let origin = format!("http://127.0.0.1:{}", server.port);
    let url = format!("{origin}/mcp?toolsets=default,stages,wiki,ops,admin");
    let token_file = t.tmp.join("server-token").display().to_string();
    let empty = t.tmp.join("empty-path").display().to_string();
    let credentials = t.home.join(".config/zubug").display().to_string();
    let env = [
        ("PATH", empty.as_str()),
        ("ZUBUG_CONFIG_DIR", credentials.as_str()),
    ];
    let (code, out, err) = t.run_opts(
        &[
            "auth",
            "login",
            "--url",
            &origin,
            "--token-file",
            &token_file,
        ],
        false,
        Some(&ws),
        &env,
    );
    assert_eq!(code, 0, "{out} {err}");

    let (code, out, err) = t.run_opts(
        &["mcp", "connect", "--http", &url, "--json"],
        false,
        Some(&ws),
        &env,
    );
    assert_eq!(code, 0, "{out} {err}");
    let report: Value = serde_json::from_str(&out).unwrap();
    let registered = format!("{url},programs");
    assert_eq!(report["url"], json!(registered));

    let mut proxy = Stdio1::start(&t, &["mcp", "proxy", "--url", &registered], &ws, &env);
    let listed = proxy.request("tools/list", json!({}));
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(names.contains(&"add_program"), "{names:?}");
    let added = proxy.request(
        "tools/call",
        json!({"name": "add_platform", "arguments": {"id": "one", "name": "One"}}),
    );
    assert_eq!(added["result"]["isError"], json!(false), "{added}");
}

/// Commands that read or write records, refused unless an MCP tool call runs
/// them, plus `finding remote`, refused in a server workspace.
const REFUSED: &[&str] = &[
    "agent events",
    "agent status",
    "check finding",
    "compliance set",
    "evidence check",
    "evidence package",
    "fleet create-campaign",
    "fleet decide-request",
    "fleet get-budgets",
    "fleet get-campaign",
    "fleet list-campaigns",
    "fleet list-machines",
    "fleet list-requests",
    "fleet resume-campaign",
    "fleet set-budgets",
    "fleet start-campaign",
    "fleet stop-campaign",
    "fleet update-machine",
    "finding artifact list",
    "finding artifact show",
    "finding attach",
    "finding commit",
    "finding git-init",
    "finding list",
    "finding new",
    "finding notify-check",
    "finding notify-record",
    "finding price",
    "finding remote",
    "finding review",
    "finding search",
    "finding set",
    "finding show",
    "finding stats",
    "finding video-check",
    "gate check",
    "hunt add",
    "hunt link",
    "hunt list",
    "hunt set",
    "hunt show",
    "ledger add",
    "ledger search",
    "path",
    "platform add",
    "platform list",
    "platform show",
    "poc checklist",
    "poc section",
    "poc set",
    "poc verdict",
    "policy fetch",
    "policy show",
    "program add",
    "program list",
    "program repo-check",
    "program set",
    "program show",
    "receipt set",
    "report set",
    "snapshot fetch",
    "snapshot gaps",
    "snapshot list",
    "snapshot save",
    "snapshot show",
    "stages generate",
    "status",
    "vendor add",
    "vendor list",
    "vendor set",
    "vendor show",
    "video set",
    "wiki note add",
    "wiki note list",
    "wiki note remove",
    "wiki note show",
];

/// Commands about this machine, or the moving of files: they still run.
const RUNS: &[&str] = &[
    "account reset-password",
    "auth git-credential",
    "auth login",
    "auth logout",
    "auth status",
    "config set",
    "config show",
    "cvss score",
    "doctor",
    "file pull",
    "file push",
    "file status",
    "finding migrate",
    "gc dedup",
    "gc plan",
    "gc register",
    "gc registry list",
    "gc sweep",
    "import policies",
    "import records",
    "init",
    "mcp connect",
    "mcp proxy",
    "schema",
    "serve",
    "video fillcheck",
    "video frames",
    "video record",
    "video scan",
    "wiki init",
    "wiki list",
    "wiki pull",
    "wiki search",
    "wiki show",
    "wiki status",
    "workspace check",
    "workspace move",
    "workspace show",
];

#[test]
fn help_hides_record_commands_and_refuses_their_help() {
    let t = T::new();
    t.init();

    let (code, out, err) = t.run_opts_direct(&["--help"], true, None, &[]);
    assert_eq!(code, 0, "{err}");
    for hidden in [
        "platform", "vendor", "program", "hunt", "report", "poc", "check", "agent",
    ] {
        assert!(!out.contains(hidden), "top help lists {hidden}: {out}");
    }
    for visible in [
        "init", "finding", "video", "import", "doctor", "schema", "wiki", "file",
    ] {
        assert!(out.contains(visible), "top help omits {visible}: {out}");
    }

    let (code, out, err) = t.run_opts_direct(&["finding", "--help"], true, None, &[]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("finding subcommands: remote"), "{out}");
    assert!(!out.contains("list"), "{out}");
    assert!(!out.contains("stage records"), "{out}");

    let (code, out, err) = t.run_opts_direct(&["wiki", "--help"], true, None, &[]);
    assert_eq!(code, 0, "{err}");
    assert!(!out.contains("note"), "{out}");

    let (code, out, err) = t.run_opts_direct(&["finding", "list", "--help"], true, None, &[]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert_eq!(
        err,
        internal_refusal("finding list", "Use the MCP tool list_findings.")
    );

    let (code, out, err) = t.run_opts_direct(&["platform", "--help"], true, None, &[]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert_eq!(
        err,
        internal_refusal(
            "platform",
            "Use the MCP tools add_platform (admin toolset), get_record, list_records."
        )
    );
}

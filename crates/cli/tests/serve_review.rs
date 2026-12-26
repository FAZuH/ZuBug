//! The web review page's routes of `zb serve`: the files of one finding, its
//! verdicts and check results, against the real binary on loopback.

mod common;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::path::PathBuf;

use common::*;
use serde_json::json;
use serde_json::Value;

const FILES: &str = "/api/files/finding/hackerone/acme/leak";
const REVIEW: &str = "/api/findings/hackerone/acme/leak/review";
const PASSWORD: &str = "correct horse battery staple";

struct Web {
    serve: Serve,
    cookie: String,
    t: T,
    finding: PathBuf,
}

fn set_up_store() -> (T, PathBuf) {
    let t = T::new();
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
    let finding = t.root.join("findings/hackerone/acme/leak");
    // `finding new` writes starter files; the tests begin without them.
    for name in ["FORM.md", "NOTES.md"] {
        let _ = fs::remove_file(finding.join(name));
    }
    (t, finding)
}

fn set_up_password(port: u16) -> HttpResponse {
    let body = json!({ "password": PASSWORD }).to_string();
    http_request(
        port,
        "POST",
        "/api/auth/setup",
        &[("Content-Type", "application/json")],
        Some(body.as_bytes()),
    )
}

fn cookie_of(response: &HttpResponse) -> String {
    let header = response.header("set-cookie").expect("set-cookie");
    header.split(';').next().unwrap().to_string()
}

impl Web {
    fn start() -> Web {
        let (t, finding) = set_up_store();
        Web::serving(t, finding, &[])
    }

    fn serving(t: T, finding: PathBuf, env: &[(&str, &str)]) -> Web {
        let serve = Serve::start_env(&t, env);
        let cookie = cookie_of(&set_up_password(serve.port));
        Web {
            serve,
            cookie,
            t,
            finding,
        }
    }

    fn get(&self, target: &str) -> HttpResponse {
        self.get_with(target, &[])
    }

    fn get_with(&self, target: &str, headers: &[(&str, &str)]) -> HttpResponse {
        let mut all = vec![("Cookie", self.cookie.as_str())];
        all.extend_from_slice(headers);
        http_request(self.serve.port, "GET", target, &all, None)
    }

    fn file(&self, path: &str) -> HttpResponse {
        self.get(&format!("{FILES}?path={path}"))
    }

    fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        write(&self.finding, path, content);
    }

    fn link(&self, path: &str, target: &str) {
        let at = self.finding.join(path);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        symlink(target, at).unwrap();
    }
}

fn write(dir: &Path, path: &str, content: impl AsRef<[u8]>) {
    let at = dir.join(path);
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    fs::write(at, content).unwrap();
}

fn entry(path: &str, size: u64, kind: &str, write: bool) -> Value {
    json!({"path": path, "size": size, "kind": kind, "write": write, "target": null, "outside": false})
}

fn link_entry(path: &str, size: u64, kind: &str, target: &str) -> Value {
    json!({"path": path, "size": size, "kind": kind, "write": false, "target": target, "outside": false})
}

fn outside(path: &str) -> Value {
    json!({"path": path, "size": 0, "kind": "other", "write": false, "target": null, "outside": true})
}

#[test]
fn the_review_routes_need_a_web_session() {
    let web = Web::start();
    web.write("FORM.md", "x");
    let bearer = format!("Bearer {SERVE_TOKEN}");
    write_token(&web.t.root, 0o600);
    for target in [
        FILES.to_string(),
        format!("{FILES}?path=FORM.md"),
        REVIEW.into(),
    ] {
        for headers in [
            vec![],
            vec![("Authorization", bearer.as_str())],
            vec![("Cookie", "zb_session=nope")],
        ] {
            let response = http_request(web.serve.port, "GET", &target, &headers, None);
            assert_eq!(response.status, 401, "{target} {headers:?}");
            assert_eq!(response.json(), json!({"error": "unauthorized"}));
        }
    }
}

#[test]
fn listing_names_what_the_page_may_show_and_what_it_may_edit() {
    let web = Web::start();
    web.write("FORM.md", "# Form\n");
    web.write("run.sh", "id\n");
    web.write("attached.py", "1\n");
    web.write("out.log", "log\n");
    web.write("evidence.sha256", "abc\n");
    web.write("shot.png", [0x89, b'P', b'N', b'G', 0]);
    web.write("blob.bin", [1, 0, 2]);
    web.write("big.txt", vec![b'a'; 1024 * 1024 + 1]);
    web.write(".env", "SECRET=1\n");
    web.write(".scratch/.env", "SECRET=1\n");
    web.write(".scratch/evidence/out.txt", "seen\n");
    web.write(".scratch/video/final.mp4", "video");
    web.write("repo/.git/config", "[core]\n");
    web.write("repo/a.py", "1\n");
    web.write(".scratch/clone/.git/HEAD", "x\n");
    web.write(".scratch/clone/b.py", "1\n");
    web.write("node_modules/x/index.js", "1\n");
    web.link("POC.mp4", ".scratch/video/final.mp4");
    web.link("attachments/out.txt", "../.scratch/evidence/out.txt");
    web.link("attachments/script", "../attached.py");
    web.link("attachments/token", "../../../../../server-token");
    web.link("attachments/gone", "../.scratch/nothing");
    web.link("attachments/env", "../.env");
    web.link("attachments/repo", "../repo/a.py");
    web.link(".scratch/away", "../..");
    web.write("attachments/plain.txt", "not a link\n");
    write_token(&web.t.root, 0o600);

    let response = web.get(FILES);
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(
        response.json(),
        json!({"files": [
            entry(".scratch/evidence/out.txt", 5, "text", false),
            entry(".scratch/video/final.mp4", 5, "video", false),
            entry("FORM.md", 7, "text", true),
            entry("attached.py", 2, "text", true),
            outside("attachments/env"),
            outside("attachments/gone"),
            link_entry("attachments/out.txt", 5, "text", ".scratch/evidence/out.txt"),
            outside("attachments/repo"),
            link_entry("attachments/script", 2, "text", "attached.py"),
            outside("attachments/token"),
            entry("big.txt", 1024 * 1024 + 1, "other", false),
            entry("blob.bin", 3, "other", false),
            entry("evidence.sha256", 4, "text", false),
            entry("out.log", 4, "text", false),
            entry("run.sh", 3, "text", true),
            entry("shot.png", 5, "image", false),
        ], "evidence_zip": {"path": ".scratch/leak-evidence.zip", "stale": true}})
    );
}

#[test]
fn a_finding_without_documents_lists_nothing() {
    let web = Web::start();
    let _ = fs::remove_dir_all(&web.finding);
    let response = web.get(FILES);
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.json(), json!({"files": [], "evidence_zip": null}));
    assert_eq!(web.file("FORM.md").status, 404);
    for missing in [
        "/api/files/finding/hackerone/acme/nothing",
        "/api/files/finding/hackerone/acme",
        "/api/files/finding/hackerone/acme/..",
        "/api/files/hunt/h",
        "/api/findings/hackerone/acme/nothing/review",
    ] {
        let status = web.get(missing).status;
        assert!(matches!(status, 400 | 404), "{missing}: {status}");
    }
}

#[test]
fn file_bytes_are_served_so_that_nothing_in_them_runs() {
    let web = Web::start();
    let page = "<script>alert(1)</script>";
    web.write("page.html", page);
    web.write(".scratch/pic.svg", "<svg onload='alert(1)'/>");
    web.write(".scratch/shot.png", [0x89, b'P', 0]);
    web.write(".scratch/final.mp4", "video");
    web.write(".scratch/e vidence.zip", [b'P', b'K', 0]);
    web.link("attachments/shot", "../.scratch/shot.png");

    let text = web.file("page.html");
    assert_eq!(text.status, 200, "{}", text.text());
    assert_eq!(text.body, page.as_bytes());
    assert_eq!(
        text.header("etag"),
        Some(format!("\"{}\"", sha256_hex(page.as_bytes())).as_str())
    );
    assert_eq!(text.header("accept-ranges"), Some("bytes"));
    for (path, content_type) in [
        ("page.html", "text/plain; charset=utf-8"),
        (".scratch/pic.svg", "text/plain; charset=utf-8"),
        (".scratch/shot.png", "image/png"),
        ("attachments/shot", "image/png"),
        (".scratch/final.mp4", "video/mp4"),
        (".scratch/e%20vidence.zip", "application/octet-stream"),
    ] {
        let response = web.file(path);
        assert_eq!(response.status, 200, "{path}");
        assert_eq!(
            response.header("content-type"),
            Some(content_type),
            "{path}"
        );
        assert_eq!(response.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(response.header("content-security-policy"), Some("sandbox"));
    }
    assert_eq!(web.file("page.html").header("content-disposition"), None);
    assert_eq!(
        web.file(".scratch/e%20vidence.zip")
            .header("content-disposition"),
        Some("attachment; filename*=UTF-8''e%20vidence.zip")
    );
}

#[test]
fn a_range_of_a_file_is_answered_with_206() {
    let web = Web::start();
    web.write(".scratch/v.mp4", "0123456789");
    let target = format!("{FILES}?path=.scratch/v.mp4");
    for (range, body, content_range) in [
        ("bytes=0-0", "0", "bytes 0-0/10"),
        ("bytes=2-4", "234", "bytes 2-4/10"),
        ("bytes=7-", "789", "bytes 7-9/10"),
        ("bytes=-3", "789", "bytes 7-9/10"),
        ("bytes=8-100", "89", "bytes 8-9/10"),
    ] {
        let response = web.get_with(&target, &[("Range", range)]);
        assert_eq!(response.status, 206, "{range}");
        assert_eq!(response.text(), body, "{range}");
        assert_eq!(response.header("content-range"), Some(content_range));
        assert_eq!(response.header("content-type"), Some("video/mp4"));
        assert_eq!(response.header("content-security-policy"), Some("sandbox"));
    }
    let past = web.get_with(&target, &[("Range", "bytes=10-")]);
    assert_eq!(past.status, 416);
    assert_eq!(past.header("content-range"), Some("bytes */10"));
    // What is not one byte range, or is for another version, gets the whole file.
    for headers in [
        vec![("Range", "bytes=0-1,4-5")],
        vec![("Range", "lines=1-2")],
        vec![("Range", "bytes=5-2")],
        vec![("Range", "bytes=0-1"), ("If-Range", "\"old\"")],
    ] {
        let response = web.get_with(&target, &headers);
        assert_eq!(response.status, 200, "{headers:?}");
        assert_eq!(response.text(), "0123456789", "{headers:?}");
    }
}

#[test]
fn no_path_leads_to_what_the_listing_hides() {
    let web = Web::start();
    write_token(&web.t.root, 0o600);
    web.write(".env", "SECRET=1\n");
    web.write("repo/.git/config", "[core]\n");
    web.write("repo/a.py", "1\n");
    web.write("node_modules/x.js", "1\n");
    web.write(".scratch/video/final.mp4", "video");
    web.link("POC.mp4", ".scratch/video/final.mp4");
    web.link("attachments/token", "../../../../../server-token");
    web.link("attachments/env", "../.env");
    web.link("away", "../../../..");
    for path in [
        "..%2F..%2F..%2F..%2Fserver-token",
        "%2Fetc%2Fpasswd",
        ".scratch/../../../../../server-token",
        "away/server-token",
        "attachments/token",
        "attachments/env",
        ".env",
        ".git/config",
        "repo/a.py",
        "repo/.git/config",
        "node_modules/x.js",
        "POC.mp4",
    ] {
        let response = web.file(path);
        assert!(
            matches!(response.status, 400 | 403 | 404),
            "{path}: {}",
            response.status
        );
        let body = response.text();
        assert!(
            !body.contains(SERVE_TOKEN) && !body.contains("SECRET"),
            "{path}: {body}"
        );
    }
    let delete = http_request(
        web.serve.port,
        "DELETE",
        &format!("{FILES}?path=FORM.md"),
        &[("Cookie", &web.cookie)],
        None,
    );
    assert_eq!(delete.status, 405);
    assert!(!web.finding.join("FORM.md").exists());
}

#[test]
fn review_reports_the_latest_verdicts_and_the_check_results() {
    let web = Web::start();
    web.write("FORM.md", "no front matter\n");
    web.write(".scratch/video/review/01/REVIEW.md", "Verdict: REWORK\n");
    web.write(".scratch/video/review/02/REVIEW.md", "Verdict: PASS\n");
    web.write(
        ".scratch/critic/01/CRITIQUE.md",
        "VERDICT: REWORK drafter\n",
    );

    let response = web.get(REVIEW);
    assert_eq!(response.status, 200, "{}", response.text());
    let body = response.json();
    let verdicts = body["verdicts"].as_array().unwrap();
    let shown: Vec<(&str, &str)> = verdicts
        .iter()
        .map(|v| (v["name"].as_str().unwrap(), v["result"].as_str().unwrap()))
        .collect();
    assert_eq!(shown, [("Video review", "PASS"), ("Critic", "REWORK")]);
    for verdict in verdicts {
        let at = verdict["at"].as_str().unwrap();
        let shape: String = at
            .chars()
            .map(|c| if c.is_ascii_digit() { '0' } else { c })
            .collect();
        assert_eq!(shape, "0000-00-00T00:00:00Z", "{at}");
    }
    let checks = body["checks"].as_array().unwrap();
    assert!(
        checks.contains(
            &json!({"code": "B5", "level": "unjustified", "message": "missing YAML front matter"})
        ),
        "{}",
        response.text()
    );

    web.write(
        "NOTES.md",
        "## Lint justifications\n- B5: draft, not written yet\n",
    );
    let justified = web.get(REVIEW).json();
    assert!(
        justified["checks"].as_array().unwrap().contains(
            &json!({"code": "B5", "level": "justified", "message": "missing YAML front matter"})
        ),
        "{justified}"
    );
}

#[test]
fn a_verdict_file_that_says_something_else_is_unknown() {
    let web = Web::start();
    web.write("FORM.md", "x\n");
    web.write(".scratch/critic/01/CRITIQUE.md", "VERDICT: <script>\n");
    web.write("elsewhere.md", "Verdict: PASS\n");
    web.link(
        ".scratch/video/review/01/REVIEW.md",
        "../../../../elsewhere.md",
    );
    let body = web.get(REVIEW).json();
    let shown: Vec<(&str, &str)> = body["verdicts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| (v["name"].as_str().unwrap(), v["result"].as_str().unwrap()))
        .collect();
    assert_eq!(shown, [("Critic", "UNKNOWN")]);
}

#[test]
fn a_check_that_cannot_run_is_an_error_entry_without_server_paths() {
    let web = Web::start();
    let not_run = |message: &str| json!({"verdicts": [], "checks": [{"code": "CHECK", "level": "error", "message": message}]});
    let response = web.get(REVIEW);
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.json(), not_run("FORM.md not found"));

    write_token(&web.t.root, 0o600);
    web.link("FORM.md", "../../../../server-token");
    assert_eq!(
        web.get(REVIEW).json(),
        not_run("FORM.md or NOTES.md is a link; not checked")
    );
}

#[test]
fn a_newer_round_that_cannot_be_read_hides_the_older_verdict() {
    let web = Web::start();
    web.write("FORM.md", "x\n");
    web.write(".scratch/video/review/01/REVIEW.md", "Verdict: PASS\n");
    web.link(".scratch/video/review/02", "01");
    web.write(".scratch/critic/01/CRITIQUE.md", "VERDICT: READY\n");
    web.write(".scratch/critic/00/CRITIQUE.md", "VERDICT: READY\n");
    assert_eq!(web.get(REVIEW).json()["verdicts"], json!([]));
}

/// The database and its WAL files.
fn database_files(web: &Web) -> Vec<PathBuf> {
    ["store.db", "store.db-wal", "store.db-shm"]
        .iter()
        .map(|name| web.t.root.join(name))
        .filter(|path| path.exists())
        .collect()
}

#[test]
fn a_snapshot_server_reviews_without_the_live_database() {
    let (t, finding) = set_up_store();
    write(&finding, "FORM.md", "no front matter\n");
    write(
        &finding,
        ".scratch/critic/01/CRITIQUE.md",
        "VERDICT: READY\n",
    );
    let web = Web::serving(t, finding, &[("ZUBUG_FORCE_SNAPSHOT", "1")]);
    for path in database_files(&web) {
        fs::rename(&path, web.t.tmp.join(path.file_name().unwrap())).unwrap();
    }

    let listing = web.get(FILES);
    assert_eq!(listing.status, 200, "{}", listing.text());
    assert!(listing.text().contains("FORM.md"), "{}", listing.text());
    assert_eq!(web.file("FORM.md").text(), "no front matter\n");
    let review = web.get(REVIEW);
    assert_eq!(review.status, 200, "{}", review.text());
    let body = review.json();
    assert_eq!(body["verdicts"][0]["result"], "READY");
    let codes: Vec<&str> = body["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    assert!(
        !codes.is_empty() && !codes.contains(&"CHECK"),
        "{}",
        review.text()
    );
    assert_eq!(
        web.get("/api/findings/hackerone/acme/gone/review").status,
        404
    );
}

#[test]
fn a_database_that_cannot_be_read_is_an_error_not_a_missing_finding() {
    let web = Web::start();
    web.write("FORM.md", "x\n");
    for path in database_files(&web) {
        fs::remove_file(path).unwrap();
    }
    fs::write(web.t.root.join("store.db"), "not a database").unwrap();
    for target in [FILES, REVIEW] {
        let response = web.get(target);
        assert_eq!(response.status, 500, "{target}: {}", response.text());
        assert_eq!(response.json(), json!({"error": "database error"}));
    }
}

#[test]
fn app_pages_carry_a_content_security_policy() {
    let web = Web::start();
    // Also without an embedded frontend build, where these answer 404.
    for path in ["/", "/findings/hackerone/acme/leak/review"] {
        let response = http_request(web.serve.port, "GET", path, &[], None);
        assert_eq!(
            response.header("content-security-policy"),
            Some(
                "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'self'"
            ),
            "{path}"
        );
    }
}

#[test]
fn the_session_cookie_is_secure_only_when_set_so() {
    for (setting, secure) in [(None, false), (Some("0"), false), (Some("1"), true)] {
        let (t, _) = set_up_store();
        let env: Vec<(&str, &str)> = setting
            .map(|value| ("ZUBUG_WEB_SECURE_COOKIE", value))
            .into_iter()
            .collect();
        let serve = Serve::start_env(&t, &env);
        let setup = set_up_password(serve.port);
        let set = setup.header("set-cookie").unwrap().to_string();
        let out = http_request(
            serve.port,
            "POST",
            "/api/auth/logout",
            &[("Cookie", &cookie_of(&setup))],
            Some(b"{}"),
        );
        let cleared = out.header("set-cookie").unwrap();
        for header in [set.as_str(), cleared] {
            assert_eq!(
                header.ends_with("; Secure"),
                secure,
                "{setting:?}: {header}"
            );
        }
    }
}

#[test]
fn a_finding_folder_linked_out_of_the_store_is_not_served() {
    let web = Web::start();
    let elsewhere = web.t.tmp.join("outside-finding");
    write(&elsewhere, "FORM.md", "outside-marker");
    fs::rename(&web.finding, web.t.tmp.join("moved-finding")).unwrap();
    symlink(&elsewhere, &web.finding).unwrap();

    for target in [
        FILES.to_string(),
        format!("{FILES}?path=FORM.md"),
        REVIEW.into(),
    ] {
        let response = web.get(&target);
        assert_eq!(response.status, 500, "{target} {}", response.text());
        assert_eq!(
            response.json(),
            json!({"error": "cannot read the finding folder"}),
            "{target}"
        );
    }
}

fn review_with_poc_evidence(web: &Web, content: &[u8]) -> Value {
    let dir = web.finding.clone();
    let mut record = web.t.read_record(&dir);
    let mut sections = serde_json::Map::new();
    for name in [
        "scope",
        "rules_sources_hashes",
        "steps",
        "observed_output",
        "negative_control",
        "fresh_rerun",
        "hashes",
        "residual_risk",
        "compliance_statement",
    ] {
        sections.insert(name.to_string(), json!("section text"));
    }
    let checklist: Vec<Value> = (1..=7)
        .map(|n| json!({"n": n, "status": "pass", "evidence": "evidence text"}))
        .collect();
    record["poc"] = json!({
        "tier": "A",
        "verdict": "PASS",
        "asset": "api.acme.com",
        "version_digest": "acme-api 1.2.3",
        "checklist": checklist,
        "sections": Value::Object(sections),
        "evidence": [{"path": ".scratch/evidence/run.txt", "sha256": sha256_hex(content)}],
        "deviations": [],
    });
    web.t.write_record(&dir, &record);
    record
}

#[test]
fn the_review_warns_when_a_poc_evidence_file_changed_or_is_missing() {
    let web = Web::start();
    web.write(".scratch/evidence/run.txt", "original\n");
    review_with_poc_evidence(&web, b"original\n");
    assert_eq!(
        web.get(REVIEW).json()["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["code"] == "EVIDENCE")
            .count(),
        0
    );

    web.write(".scratch/evidence/run.txt", "changed\n");
    let changed = web.get(REVIEW).json();

    assert_eq!(
        changed["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["code"] == "EVIDENCE")
            .cloned()
            .collect::<Vec<_>>(),
        [json!({
            "code": "EVIDENCE",
            "level": "warning",
            "message": "evidence changed since the PoC receipt: .scratch/evidence/run.txt",
        })]
    );
    fs::remove_file(web.finding.join(".scratch/evidence/run.txt")).unwrap();
    let missing = web.get(REVIEW).json();

    assert_eq!(
        missing["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["code"] == "EVIDENCE")
            .cloned()
            .collect::<Vec<_>>(),
        [json!({
            "code": "EVIDENCE",
            "level": "warning",
            "message": "evidence missing since the PoC receipt: .scratch/evidence/run.txt",
        })]
    );
}

use std::path::Path;
use std::path::PathBuf;

use serde_json::Map;
use serde_json::Value;

use crate::confined::open_inside;
use crate::confined::read_text_within;
use crate::confined::read_within;
use crate::confined::require_inside;
use crate::files::FINAL_VIDEO;
use crate::files::VIDEO_LINK;
use crate::git::git_line;
use crate::record_files::require_own_git_dir;
use crate::store::append_event;
use crate::store::validate_record;
use crate::store::Store;
use crate::util::*;

/// Form-scan seam: the two form helpers live in the cli check module
/// (they share its front-matter/scanner machinery), so stages records
/// scan outcomes through fn pointers the cli binary registers at
/// startup instead of a direct module edge. Unregistered (library
/// tests) yields empty defaults.
static FORM_SCAN: std::sync::OnceLock<fn(&str) -> String> = std::sync::OnceLock::new();
static FORM_COMMANDS: std::sync::OnceLock<fn(&str) -> Vec<String>> = std::sync::OnceLock::new();

pub fn set_form_hooks(scan: fn(&str) -> String, commands: fn(&str) -> Vec<String>) {
    let _ = FORM_SCAN.set(scan);
    let _ = FORM_COMMANDS.set(commands);
}

fn form_scan_outcome(text: &str) -> String {
    debug_assert!(
        FORM_SCAN.get().is_some(),
        "zb-core stages scan without registered form hooks"
    );
    FORM_SCAN.get().map(|f| f(text)).unwrap_or_default()
}

fn form_step_commands(text: &str) -> Vec<String> {
    debug_assert!(
        FORM_COMMANDS.get().is_some(),
        "zb-core stages scan without registered form hooks"
    );
    FORM_COMMANDS.get().map(|f| f(text)).unwrap_or_default()
}

// Stage order is spaced (10/30/60) so a future stage slots in between
// without renumbering generated views on old findings.
pub struct StageView {
    pub order: u32,
    pub owner: &'static str,
    pub block: &'static str,
    pub file: &'static str,
}

pub const STAGE_VIEWS_DIR: &str = ".scratch/stages";
pub const VIDEO_COMMANDS_FILE: &str = "video-commands.txt";

pub const STAGE_VIEWS: &[StageView] = &[
    StageView {
        order: 10,
        owner: "hunter",
        block: "compliance",
        file: "10_HUNTER_COMPLIANCE.md",
    },
    StageView {
        order: 10,
        owner: "hunter",
        block: "report",
        file: "10_HUNTER_REPORT.md",
    },
    StageView {
        order: 30,
        owner: "poc",
        block: "poc",
        file: "30_POC.md",
    },
    StageView {
        order: 30,
        owner: "poc",
        block: "poc",
        file: "30_POC_RECEIPT.md",
    },
    StageView {
        order: 40,
        owner: "poc-video",
        block: "video",
        file: "40_VIDEO_SCRIPT.md",
    },
    StageView {
        order: 40,
        owner: "poc-video",
        block: "video",
        file: "video-commands.txt",
    },
    StageView {
        order: 40,
        owner: "poc-video",
        block: "video",
        file: "40_VIDEO_RECEIPT.md",
    },
    StageView {
        order: 60,
        owner: "drafter",
        block: "draft_receipt",
        file: "60_DRAFTER_RECEIPT.md",
    },
];

pub const COMPLIANCE_V1: &[&str] = &[
    "Program public, open, paid",
    "Tested asset and vulnerability class pass @zubug-scope",
    "Out-of-scope assets untouched",
    "Testing only on authorized targets; no customer data or instances",
    "No scanners, automated tools, DoS, or load on production",
    "Banned test classes avoided (social engineering, physical, etc.)",
    "Vendor AI-generated / low-effort clause",
    "One vulnerability per report",
    "Impact to the target's security posture stated",
    "Affected version and artifact identified",
    "Clear reproduction and negative controls",
    "PoC attachment: allowed, sanitized, or intentionally absent",
    "Severity / taxonomy consistent with the evidence",
    "Required fields and length limits",
    "Submission quota and draft state",
    "Confidentiality / no public disclosure",
    "Report filed through the platform; communication through its channels",
    "Credentials / tenant rules (if the brief provides them)",
    "No PII, secrets, customer data, or private lab paths",
    "Report text matches the evidence package",
    "Test environment disclosed; synthetic inputs named",
    "Live rules re-checked on submission day",
    "Hold respected; explicit approval names this report and action",
    "AI accountability: the report owner remains responsible for AI-assisted content, which a human reviewed and validated",
    "Hacker in the loop: no fully autonomous testing or filing; a human investigated, validated, and confirmed before submission",
    "Evidence stays on the report, never on a third-party hosting service",
    "No out-of-band contact with maintainers, vendors, or program teams",
];

pub fn compliance_rules(version: i64) -> Option<&'static [&'static str]> {
    match version {
        1 => Some(COMPLIANCE_V1),
        _ => None,
    }
}

// Stored compliance status tokens are PASS, PASS_NOTE, FLAG and NA.
// PASS_NOTE is the stored form of the checklist's "PASS (note)" status.
pub const COMPLIANCE_STATUSES: &[&str] = &["PASS", "PASS_NOTE", "FLAG", "NA"];
pub const POC_TIERS: &[&str] = &["A", "B", "needs_validation"];
pub const POC_VERDICTS: &[&str] = &["PASS", "BLOCKED", "NEEDS_APPROVAL", "NEGATIVE"];
pub const POC_CHECKLIST_STATUSES: &[&str] = &["pass", "NA", "fail"];
pub const POC_SECTIONS: &[(&str, &str)] = &[
    ("scope", "1. Scope"),
    ("rules_sources_hashes", "2. Rules sources and hashes"),
    ("steps", "4. Steps"),
    ("observed_output", "5. Observed output"),
    ("negative_control", "6. Negative control"),
    ("fresh_rerun", "7. Fresh-environment rerun"),
    ("hashes", "8. Hashes"),
    ("residual_risk", "9. Residual risk"),
    ("compliance_statement", "10. Compliance statement"),
];
pub const FINGERPRINT_FIELDS: &[&str] = &[
    "target",
    "component",
    "entry_point",
    "sink",
    "root_cause",
    "cwe",
    "impact",
    "prerequisites",
];

pub fn block_of<'a>(record: &'a Value, name: &str) -> Option<&'a Value> {
    record.get(name).filter(|v| v.is_object())
}

fn bstr(block: Option<&Value>, key: &str) -> String {
    block
        .and_then(|b| b.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}

fn finding_ref(record: &Value) -> String {
    let program = get_str_or_empty(record, "program");
    let id = get_str_or_empty(record, "id");
    match (program.is_empty(), id.is_empty()) {
        (false, false) => format!("{}/{}", program, id),
        (false, true) => program,
        _ => id,
    }
}

fn header_with(record: &Value, title: &str, legacy: bool) -> String {
    let command = if legacy {
        "zb stages generate"
    } else {
        "the MCP tool render_stages"
    };
    format!(
        "<!-- generated by zb: do not edit; regenerate with: {command} {} -->\n# {}\n\n",
        finding_ref(record),
        title
    )
}

fn meta_lines(record: &Value) -> String {
    let mut out = String::new();
    for (label, key) in [
        ("Finding", "id"),
        ("Program", "program"),
        ("Hunt", "hunt"),
        ("Asset", "asset"),
        ("State", "state"),
        ("Title", "title"),
    ] {
        out.push_str(&format!("- {}: {}\n", label, get_str_or_empty(record, key)));
    }
    out.push('\n');
    out
}

fn cell(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('\n', " ")
        .replace('\r', " ")
}

pub fn render_compliance(record: &Value) -> String {
    render_compliance_with_header(record, false)
}

fn render_compliance_with_header(record: &Value, legacy_header: bool) -> String {
    let block = block_of(record, "compliance");
    let version = block
        .and_then(|b| b.get("version"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let rules = compliance_rules(version).unwrap_or(&[]);
    let mut out = header_with(record, "Hunter compliance checklist", legacy_header);
    out.push_str(&meta_lines(record));
    out.push_str(&format!("- Compliance version: {}\n", version));
    out.push_str(&format!("- Verdict: {}\n\n", bstr(block, "verdict")));
    out.push_str("| # | Rule / requirement | Status | Evidence / note | Checked at |\n|---|---|---|---|---|\n");
    let empty: Vec<Value> = Vec::new();
    let rows = block
        .and_then(|b| b.get("rows"))
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    for (i, row) in rows.iter().enumerate() {
        let rule = rules.get(i).copied().unwrap_or("(rule text unavailable)");
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            i + 1,
            cell(rule),
            cell(row.get("status").and_then(|v| v.as_str()).unwrap_or("")),
            cell(row.get("evidence").and_then(|v| v.as_str()).unwrap_or("")),
            cell(row.get("checked_at").and_then(|v| v.as_str()).unwrap_or("")),
        ));
    }
    out
}

pub fn saved_compliance_view(record: &Value) -> String {
    saved_view(record, "compliance", render_compliance(record), || {
        vec![render_compliance_with_header(record, true)]
    })
}

fn record_value_text(record: &Value, key: &str) -> String {
    match record.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(v) if !v.is_null() => compact_json(v),
        _ => String::new(),
    }
}

fn form_section_text(text: &str, wanted_norm: &str) -> String {
    let mut in_fence = false;
    let mut capturing = false;
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            if capturing {
                out.push(line.to_string());
            }
            in_fence = !in_fence;
            continue;
        }
        if !in_fence && line.starts_with("## ") {
            capturing = line[3..].trim().to_lowercase() == wanted_norm;
            continue;
        }
        if capturing {
            out.push(line.to_string());
        }
    }
    out.join("\n").trim().to_string()
}

fn form_expected_actual_markers(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("# expected:") || t.starts_with("# actual:") {
            out.push(t.to_string());
        }
    }
    out
}

/// The folder the report view lists its evidence files from.
#[derive(Clone, Copy)]
enum EvidenceFolder {
    Scratch,
    /// `<finding>/evidence`, which zb listed up to 0.6.
    Finding,
}

impl EvidenceFolder {
    fn path(self, dir: &Path) -> PathBuf {
        match self {
            Self::Scratch => dir.join(".scratch").join("evidence"),
            Self::Finding => dir.join("evidence"),
        }
    }

    // The two layouts word every case differently, so a view saved now cannot
    // pass for a 0.6 view of `<finding>/evidence`.
    fn heading(self) -> &'static str {
        match self {
            Self::Scratch => "Files in .scratch/evidence:\n\n",
            Self::Finding => "",
        }
    }

    fn missing(self) -> &'static str {
        match self {
            Self::Scratch => "No .scratch/evidence directory.\n",
            Self::Finding => "No evidence directory.\n",
        }
    }

    fn empty(self) -> &'static str {
        match self {
            Self::Scratch => "No files in .scratch/evidence.\n",
            Self::Finding => "No evidence files.\n",
        }
    }
}

fn evidence_package_lines(dir: &Path, folder: EvidenceFolder) -> String {
    let ev = folder.path(dir);
    let inside = |path: &Path| require_inside(path, dir, "evidence").is_ok();
    if !inside(&ev) {
        return folder.missing().to_string();
    }
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    match std::fs::read_dir(&ev) {
        Ok(rd) => {
            for entry in rd.flatten() {
                let path = entry.path();
                let is_file = std::fs::metadata(&path)
                    .map(|m| m.is_file())
                    .unwrap_or(false);
                if is_file && inside(&path) {
                    entries.push((entry.file_name().to_string_lossy().to_string(), path));
                }
            }
        }
        Err(_) => return folder.missing().to_string(),
    }
    entries.sort();
    if entries.is_empty() {
        return folder.empty().to_string();
    }
    let mut out = folder.heading().to_string();
    for (name, path) in &entries {
        match sha256_file_hex(path) {
            Ok(hash) => out.push_str(&format!("- {} {}\n", name, hash)),
            Err(_) => out.push_str(&format!("- {} (unreadable)\n", name)),
        }
    }
    out
}

pub fn render_report(dir: &Path, record: &Value) -> String {
    render_report_layout(dir, record, EvidenceFolder::Scratch, false)
}

fn render_report_layout(
    dir: &Path,
    record: &Value,
    folder: EvidenceFolder,
    legacy_header: bool,
) -> String {
    let block = block_of(record, "report");
    let fingerprint = block.and_then(|b| b.get("fingerprint"));
    let form_text = read_text_within(dir, "FORM.md").unwrap_or_default();
    let mut out = header_with(record, "Hunter report record", legacy_header);
    out.push_str("## Title\n\n");
    out.push_str(&get_str_or_empty(record, "title"));
    out.push_str("\n\n## Program and asset\n\n");
    out.push_str(&format!(
        "- Program: {}\n",
        get_str_or_empty(record, "program")
    ));
    out.push_str(&format!("- Hunt: {}\n", get_str_or_empty(record, "hunt")));
    out.push_str(&format!("- Asset: {}\n", get_str_or_empty(record, "asset")));
    out.push_str("\n## Affected version\n\n");
    out.push_str(&bstr(block, "affected_version"));
    out.push_str("\n\n## Root cause\n\n");
    out.push_str(&bstr(fingerprint, "root_cause"));
    out.push_str("\n\n## Fingerprint\n\n");
    for field in FINGERPRINT_FIELDS {
        out.push_str(&format!(
            "- {}: {}\n",
            field.to_uppercase(),
            bstr(fingerprint, field)
        ));
    }
    out.push_str("\n## Reproduction\n\n");
    let steps = form_section_text(&form_text, "steps to reproduce");
    if steps.is_empty() {
        out.push_str("Not recorded yet.");
    } else {
        out.push_str(&steps);
    }
    out.push_str("\n\n## Actual vs expected\n\n");
    let markers = form_expected_actual_markers(&form_text);
    if markers.is_empty() {
        out.push_str("Not recorded yet.");
    } else {
        out.push_str(&markers.join("\n"));
    }
    out.push_str("\n\n## Negative controls\n\n");
    out.push_str(&bstr(block, "negative_controls"));
    out.push_str("\n\n## Impact and limitations\n\n");
    out.push_str(&bstr(fingerprint, "impact"));
    let limitations = bstr(block, "limitations");
    if !limitations.trim().is_empty() {
        out.push_str("\n\nLimitations: ");
        out.push_str(&limitations);
    }
    out.push_str("\n\n## Classification\n\n");
    out.push_str(&bstr(block, "classification"));
    out.push_str(&format!(
        "\n- CWE (record): {}\n",
        get_str_or_empty(record, "cwe")
    ));
    out.push_str(&format!(
        "- Severity type (record): {}\n",
        get_str_or_empty(record, "severity_type")
    ));
    out.push_str(&format!(
        "- CVSS vector (record): {}\n",
        get_str_or_empty(record, "cvss_vector")
    ));
    if let Some(severity) = record.get("severity").filter(|value| value.is_object()) {
        out.push_str(&format!(
            "- Severity (record): {}\n",
            compact_json(severity)
        ));
    }
    if let Some(raw) = record
        .get("severity_raw")
        .and_then(|value| value.as_str())
        .filter(|text| !text.is_empty())
    {
        out.push_str(&format!("- Severity raw (record): {}\n", raw));
    }
    out.push_str("\n## Duplicate search\n\n");
    out.push_str(&bstr(block, "duplicate_search"));
    out.push_str("\n\n## Remediation\n\n");
    out.push_str(&bstr(block, "remediation"));
    out.push_str("\n\n## Evidence package\n\n");
    out.push_str(&evidence_package_lines(dir, folder));
    out.push_str("\n## Submission status\n\n");
    out.push_str(&format!("- State: {}\n", get_str_or_empty(record, "state")));
    out.push_str(&format!(
        "- Submitted: {}\n",
        record_value_text(record, "submitted")
    ));
    out.push_str(&format!(
        "- Report ID: {}\n",
        record_value_text(record, "report_id")
    ));
    out.push_str(&format!(
        "- Duplicate of: {}\n",
        record_value_text(record, "duplicate_of")
    ));
    out.push_str(&format!(
        "- Closed: {}\n",
        record_value_text(record, "closed")
    ));
    out
}

/// The rendering a stored `view_sha256` is checked against: the one an earlier
/// zb wrote when the hash is of that text, else the current one. A changed
/// record matches neither.
fn saved_view(
    record: &Value,
    block_name: &str,
    current: String,
    earlier: impl FnOnce() -> Vec<String>,
) -> String {
    let Some(stored) = block_of(record, block_name)
        .and_then(|b| b.get("view_sha256"))
        .and_then(|v| v.as_str())
    else {
        return current;
    };
    if stored == sha256_hex(current.as_bytes()) {
        return current;
    }
    for candidate in earlier() {
        if stored == sha256_hex(candidate.as_bytes()) {
            return candidate;
        }
    }
    current
}

pub fn saved_report_view(dir: &Path, record: &Value) -> String {
    saved_view(record, "report", render_report(dir, record), || {
        vec![
            render_report_layout(dir, record, EvidenceFolder::Scratch, true),
            render_report_layout(dir, record, EvidenceFolder::Finding, true),
        ]
    })
}

pub fn report_doctor_problem(dir: &Path, record: &Value) -> Option<String> {
    let block = block_of(record, "report")?;
    for rel in [".scratch", ".scratch/stages"] {
        let p = dir.join(rel);
        if std::fs::symlink_metadata(&p)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Some(format!(
                "finding: report generated view directory {} is a symlink",
                p.display()
            ));
        }
    }
    let regenerated = saved_report_view(dir, record);
    if let Some(hash) = block.get("view_sha256").and_then(|v| v.as_str()) {
        let expected = sha256_hex(regenerated.as_bytes());
        if hash != expected {
            return Some(format!(
                "finding: report.view_sha256 {} does not match the regenerated view (expected {}); use the MCP tool render_stages for {}",
                hash,
                expected,
                finding_ref(record)
            ));
        }
    }
    if let Ok(bytes) = read_within(dir, ".scratch/stages/10_HUNTER_REPORT.md") {
        if bytes != regenerated.as_bytes() {
            return Some(format!(
                "finding: report generated view .scratch/stages/10_HUNTER_REPORT.md differs from the regenerated view; use the MCP tool render_stages for {}",
                finding_ref(record)
            ));
        }
    }
    None
}

fn poc_section_text(block: Option<&Value>, key: &str) -> String {
    block
        .and_then(|b| b.get("sections"))
        .and_then(|s| s.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}

fn poc_checklist_table(checklist: &[Value]) -> String {
    let mut out = String::from("| # | Status | Evidence |\n|---|---|---|\n");
    for (i, item) in checklist.iter().enumerate() {
        out.push_str(&format!(
            "| {} | {} | {} |\n",
            i + 1,
            cell(item.get("status").and_then(|v| v.as_str()).unwrap_or("")),
            cell(item.get("evidence").and_then(|v| v.as_str()).unwrap_or("")),
        ));
    }
    out.push('\n');
    out
}

fn poc_ten_sections(block: Option<&Value>, checklist_in_steps: bool) -> String {
    let mut out = String::new();
    let checklist: Vec<Value> = block
        .and_then(|b| b.get("checklist"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let evidence: Vec<Value> = block
        .and_then(|b| b.get("evidence"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for (key, heading) in POC_SECTIONS {
        if *key == "steps" && !checklist_in_steps {
            out.push_str("## 3. Rules checklist\n\n");
            out.push_str(&poc_checklist_table(&checklist));
        }
        out.push_str(&format!("## {}\n\n", heading));
        if *key == "steps" && checklist_in_steps {
            out.push_str("### 3. Rules checklist\n\n");
            out.push_str(&poc_checklist_table(&checklist));
        }
        out.push_str(&poc_section_text(block, key));
        out.push_str("\n\n");
        if *key == "hashes" && !evidence.is_empty() {
            out.push_str("Evidence files:\n\n");
            for item in &evidence {
                out.push_str(&format!(
                    "- {} {}\n",
                    item.get("path").and_then(|v| v.as_str()).unwrap_or(""),
                    item.get("sha256").and_then(|v| v.as_str()).unwrap_or(""),
                ));
            }
            out.push('\n');
        }
    }
    out
}

fn poc_deviations_section(block: Option<&Value>) -> String {
    let deviations: Vec<Value> = block
        .and_then(|b| b.get("deviations"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if deviations.is_empty() {
        return String::new();
    }
    let mut out = String::from("## Deviations / flags\n\n");
    for item in &deviations {
        if let Some(s) = item.as_str() {
            out.push_str(&format!("- {}\n", s));
        }
    }
    out
}

pub fn render_poc(record: &Value) -> String {
    render_poc_layout(record, false, false)
}

pub fn saved_poc_view(record: &Value) -> String {
    // Up to 0.6 the checklist was inside the steps section.
    saved_view(record, "poc", render_poc(record), || {
        vec![
            render_poc_layout(record, false, true),
            render_poc_layout(record, true, true),
        ]
    })
}

/// The receipt has no hash of its own: it has the layout of the saved PoC view.
pub fn saved_poc_receipt(record: &Value) -> String {
    let (checklist_in_steps, legacy_header) = saved_poc_layout(record);
    render_poc_receipt_layout(record, checklist_in_steps, legacy_header)
}

fn saved_poc_layout(record: &Value) -> (bool, bool) {
    let Some(stored) = block_of(record, "poc")
        .and_then(|b| b.get("view_sha256"))
        .and_then(|v| v.as_str())
    else {
        return (false, false);
    };
    if stored == sha256_hex(render_poc(record).as_bytes()) {
        return (false, false);
    }
    if stored == sha256_hex(render_poc_layout(record, false, true).as_bytes()) {
        return (false, true);
    }
    if stored == sha256_hex(render_poc_layout(record, true, true).as_bytes()) {
        return (true, true);
    }
    (false, false)
}

fn render_poc_layout(record: &Value, checklist_in_steps: bool, legacy_header: bool) -> String {
    let block = block_of(record, "poc");
    let mut out = header_with(record, "PoC record", legacy_header);
    out.push_str(&meta_lines(record));
    out.push_str(&format!("- Tier: {}\n", bstr(block, "tier")));
    out.push_str(&format!("- Verdict: {}\n", bstr(block, "verdict")));
    out.push_str(&format!(
        "- Version / digest: {}\n\n",
        bstr(block, "version_digest")
    ));
    out.push_str(&poc_ten_sections(block, checklist_in_steps));
    out.push_str(&poc_deviations_section(block));
    out
}

pub fn render_poc_receipt(record: &Value) -> String {
    render_poc_receipt_layout(record, false, false)
}

fn render_poc_receipt_layout(
    record: &Value,
    checklist_in_steps: bool,
    legacy_header: bool,
) -> String {
    let block = block_of(record, "poc");
    let mut out = header_with(
        record,
        &format!("PoC receipt: {}", get_str_or_empty(record, "id")),
        legacy_header,
    );
    out.push_str(&format!(
        "- Program / engagement: {}\n",
        get_str_or_empty(record, "program")
    ));
    out.push_str(&format!("- Verdict: {}\n", bstr(block, "verdict")));
    out.push_str(&format!("- Tier: {}\n", bstr(block, "tier")));
    out.push_str(&format!("- Asset: {}\n", bstr(block, "asset")));
    out.push_str(&format!(
        "- Version / digest: {}\n",
        bstr(block, "version_digest")
    ));
    out.push_str("- Evidence paths + sha256:\n");
    let empty: Vec<Value> = Vec::new();
    let evidence = block
        .and_then(|b| b.get("evidence"))
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    if evidence.is_empty() {
        out.push_str("  - none\n");
    }
    for item in evidence {
        out.push_str(&format!(
            "  - {} {}\n",
            item.get("path").and_then(|v| v.as_str()).unwrap_or(""),
            item.get("sha256").and_then(|v| v.as_str()).unwrap_or(""),
        ));
    }
    out.push_str("- Deviations / flags:\n");
    let deviations = block
        .and_then(|b| b.get("deviations"))
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    if deviations.is_empty() {
        out.push_str("  - none\n");
    }
    for item in deviations {
        if let Some(s) = item.as_str() {
            out.push_str(&format!("  - {}\n", s));
        }
    }
    out.push_str("- **Submit was not clicked; the user performs the final submit.**\n\n");
    out.push_str(&poc_ten_sections(block, checklist_in_steps));
    out.push_str(&poc_deviations_section(block));
    out
}

fn form_title_and_body(text: &str) -> (String, usize) {
    let lines: Vec<&str> = text.lines().collect();
    let mut title = String::new();
    let mut body_start = 0usize;
    if lines.first().map(|l| l.trim()) == Some("---") {
        for (i, line) in lines.iter().enumerate().skip(1) {
            if line.trim() == "---" {
                body_start = i + 1;
                break;
            }
            let t = line.trim_start();
            if let Some(rest) = t.strip_prefix("title:") {
                title = rest.trim().to_string();
            }
        }
    }
    let body: String = lines[body_start..].join("\n");
    (title, body.chars().count())
}

fn receipt_snapshot_fields(
    dir: &Path,
    record: &Value,
    form_text: &str,
) -> Res<Vec<(&'static str, Value)>> {
    let (form_title, body_chars) = form_title_and_body(form_text);
    let title = if form_title.is_empty() {
        get_str_or_empty(record, "title")
    } else {
        form_title
    };
    let mut attachments: Vec<Value> = Vec::new();
    let att_dir = dir.join("attachments");
    if att_dir.exists() {
        require_inside(&att_dir, dir, "attachments folder")?;
    }
    // An entry is a link made by `finding attach`, which may name any file.
    if let Ok(rd) = std::fs::read_dir(&att_dir) {
        let mut entries: Vec<(String, PathBuf)> = Vec::new();
        for entry in rd.flatten() {
            let path = entry.path();
            if std::fs::metadata(&path)
                .map(|m| m.is_file())
                .unwrap_or(false)
            {
                entries.push((entry.file_name().to_string_lossy().to_string(), path));
            }
        }
        entries.sort();
        for (name, path) in &entries {
            let bytes = std::fs::read(path).map_err(|e| {
                format!(
                    "cannot read attachment {}: {}",
                    path_text_str(&path.display().to_string()),
                    os_error_text(&e)
                )
            })?;
            attachments.push(make_obj(vec![
                ("name", Value::String(name.clone())),
                ("sha256", Value::String(sha256_hex(&bytes))),
            ]));
        }
    }
    let count = attachments.len() as i64;
    Ok(vec![
        (
            "form_title_chars",
            Value::from(title.chars().count() as i64),
        ),
        ("form_body_chars", Value::from(body_chars as i64)),
        ("attachment_count", Value::from(count)),
        ("attachments", Value::Array(attachments)),
        (
            "gate_state",
            Value::String(get_str_or_empty(record, "state")),
        ),
        ("scan_outcome", Value::String(form_scan_outcome(form_text))),
    ])
}

pub fn render_draft_receipt(record: &Value) -> String {
    render_draft_receipt_with_header(record, false)
}

fn render_draft_receipt_with_header(record: &Value, legacy_header: bool) -> String {
    let block = block_of(record, "draft_receipt");
    let mut out = header_with(
        record,
        &format!("Draft packet receipt: {}", get_str_or_empty(record, "id")),
        legacy_header,
    );
    let pin = block.and_then(|b| b.get("pin"));
    let pin_kind = pin
        .and_then(|p| p.get("kind"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let pin_value = pin
        .and_then(|p| p.get("value"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let num = |key: &str| -> i64 {
        block
            .and_then(|b| b.get(key))
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
    };
    out.push_str(&format!(
        "- Program / engagement: {}\n",
        get_str_or_empty(record, "program")
    ));
    out.push_str(&format!(
        "- Gate state (finding state at receipt): {}\n",
        bstr(block, "gate_state")
    ));
    out.push_str(&format!(
        "- Form pin (snapshot at receipt): {} {}\n",
        pin_kind, pin_value
    ));
    out.push_str(&format!(
        "- Title (characters): {}\n",
        num("form_title_chars")
    ));
    out.push_str(&format!(
        "- Body below the front matter (characters): {}\n",
        num("form_body_chars")
    ));
    out.push_str(&format!(
        "- Attachments (count): {}\n",
        num("attachment_count")
    ));
    out.push_str("- Attachments:\n");
    let empty: Vec<Value> = Vec::new();
    let attachments = block
        .and_then(|b| b.get("attachments"))
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    if attachments.is_empty() {
        out.push_str("  - none\n");
    }
    for item in attachments {
        out.push_str(&format!(
            "  - {} {}\n",
            item.get("name").and_then(|v| v.as_str()).unwrap_or(""),
            item.get("sha256").and_then(|v| v.as_str()).unwrap_or(""),
        ));
    }
    out.push_str(&format!(
        "- Forbidden-string scan outcome: {}\n",
        bstr(block, "scan_outcome")
    ));
    out.push_str(&format!(
        "- DRAFT_GUIDELINES checklist: {}\n",
        bstr(block, "guideline_score")
    ));
    for (label, key) in [("Deviations / flags", "deviations"), ("Flags", "flags")] {
        out.push_str(&format!("- {}:\n", label));
        let items = block
            .and_then(|b| b.get(key))
            .and_then(|v| v.as_array())
            .unwrap_or(&empty);
        if items.is_empty() {
            out.push_str("  - none\n");
        }
        for item in items {
            if let Some(s) = item.as_str() {
                out.push_str(&format!("  - {}\n", s));
            }
        }
    }
    out.push_str("- **Submit was not clicked; the user performs the final submit.**\n");
    out
}

pub fn saved_draft_receipt_view(record: &Value) -> String {
    saved_view(
        record,
        "draft_receipt",
        render_draft_receipt(record),
        || vec![render_draft_receipt_with_header(record, true)],
    )
}

pub struct VideoEvent {
    pub verb: String,
    pub pane: String,
    pub command: String,
}

impl VideoEvent {
    /// A command the recorder types into a pane, unlike a pause.
    pub fn is_typed(&self) -> bool {
        self.verb != "pause"
    }
}

pub fn parse_video_event(text: &str) -> Option<VideoEvent> {
    let trimmed = text.trim();
    let mut parts = trimmed.splitn(3, |c: char| c.is_whitespace());
    let verb = parts.next()?.to_string();
    match verb.as_str() {
        "run" | "run-fail" | "send" => {
            let pane = parts.next()?.to_string();
            let command = parts.next()?.trim().to_string();
            if pane.is_empty() || command.is_empty() {
                return None;
            }
            Some(VideoEvent {
                verb,
                pane,
                command,
            })
        }
        "pause" => {
            let seconds = parts.next()?.trim().to_string();
            if seconds.is_empty() || parts.next().is_some() {
                return None;
            }
            let pause_ok = {
                let parts: Vec<&str> = seconds.split('.').collect();
                (parts.len() == 1 || parts.len() == 2)
                    && parts
                        .iter()
                        .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
            };
            if pause_ok {
                Some(VideoEvent {
                    verb,
                    pane: String::new(),
                    command: seconds,
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

fn video_block_str_list(block: Option<&Value>, key: &str) -> Vec<String> {
    block
        .and_then(|b| b.get(key))
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

pub fn render_video_script(record: &Value) -> String {
    render_video_script_with_header(record, false)
}

fn render_video_script_with_header(record: &Value, legacy_header: bool) -> String {
    let block = block_of(record, "video");
    let mut out = header_with(record, "Video script", legacy_header);
    out.push_str(&meta_lines(record));
    let pin = block.and_then(|b| b.get("form_pin"));
    out.push_str(&format!(
        "- FORM pin: {} {}\n",
        pin.and_then(|p| p.get("kind"))
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        pin.and_then(|p| p.get("value"))
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    ));
    out.push_str("- Plan file: .scratch/video/video-commands.txt\n\n");
    out.push_str("## Panes\n\n");
    out.push_str("| Pane | Role | Account | Position | Shows |\n|---|---|---|---|---|\n");
    let empty: Vec<Value> = Vec::new();
    let panes = block
        .and_then(|b| b.get("panes"))
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    for pane in panes {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            cell(pane.get("name").and_then(|v| v.as_str()).unwrap_or("")),
            cell(pane.get("role").and_then(|v| v.as_str()).unwrap_or("")),
            cell(pane.get("account").and_then(|v| v.as_str()).unwrap_or("")),
            cell(pane.get("position").and_then(|v| v.as_str()).unwrap_or("")),
            cell(pane.get("shows").and_then(|v| v.as_str()).unwrap_or("")),
        ));
    }
    out.push_str("\n## Cases\n\n");
    let cases = block
        .and_then(|b| b.get("cases"))
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    for case in cases {
        out.push_str(&format!(
            "### {}\n\n- Capability shown: {}\n- Readback: {}\n- On-screen events:\n",
            case.get("name").and_then(|v| v.as_str()).unwrap_or(""),
            case.get("capability")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            case.get("readback").and_then(|v| v.as_str()).unwrap_or(""),
        ));
        let events = case
            .get("on_camera_events")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        for event in &events {
            if let Some(s) = event.as_str() {
                out.push_str(&format!("  - `{}`\n", s));
            }
        }
        out.push('\n');
    }
    out.push_str("## Off-camera setup\n\n");
    let setup = block
        .and_then(|b| b.get("off_camera_setup"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if setup.is_empty() {
        out.push_str("- none\n");
    }
    for entry in &setup {
        out.push_str(&format!(
            "- {}: {}\n",
            entry.get("pane").and_then(|v| v.as_str()).unwrap_or(""),
            entry.get("command").and_then(|v| v.as_str()).unwrap_or(""),
        ));
    }
    out.push_str("\n## On-camera role boundary\n\n");
    out.push_str(&bstr(block, "boundary_step"));
    out.push_str("\n\n## Props\n\n");
    let props = video_block_str_list(block, "props");
    if props.is_empty() {
        out.push_str("- none\n");
    }
    for prop in &props {
        out.push_str(&format!("- {}\n", prop));
    }
    out.push_str("\n## Disclosures\n\n");
    let disclosures = video_block_str_list(block, "disclosures");
    if disclosures.is_empty() {
        out.push_str("- none\n");
    }
    for item in &disclosures {
        out.push_str(&format!("- {}\n", item));
    }
    out.push_str("\n## Scripted exceptions\n\n");
    let exceptions = block
        .and_then(|b| b.get("scripted_exceptions"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if exceptions.is_empty() {
        out.push_str("- none\n");
    }
    for entry in &exceptions {
        out.push_str(&format!(
            "- `{}` — {}\n",
            entry.get("command").and_then(|v| v.as_str()).unwrap_or(""),
            entry.get("reason").and_then(|v| v.as_str()).unwrap_or(""),
        ));
    }
    out.push_str("\n## Acceptance\n\n");
    out.push_str("- Every case's readback visible for 3 s or more.\n");
    out.push_str("- Checklist (`references/checklist.md`) passes.\n");
    out
}

pub fn render_video_commands(record: &Value) -> String {
    render_video_commands_with_header(record, false)
}

fn render_video_commands_with_header(record: &Value, legacy_header: bool) -> String {
    let block = block_of(record, "video");
    let command = if legacy_header {
        "zb stages generate"
    } else {
        "the MCP tool render_stages"
    };
    let mut out = format!(
        "# generated by zb: do not edit; regenerate with: {command} {}\nsize 1920x1080\n",
        finding_ref(record)
    );
    let empty: Vec<Value> = Vec::new();
    let panes = block
        .and_then(|b| b.get("panes"))
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    for pane in panes {
        let command = pane
            .get("command")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        out.push_str(&format!(
            "pane {} {}",
            pane.get("name").and_then(|v| v.as_str()).unwrap_or(""),
            pane.get("position").and_then(|v| v.as_str()).unwrap_or(""),
        ));
        if !command.is_empty() {
            out.push_str(&format!(" {}", command));
        }
        out.push('\n');
    }
    let setup = block
        .and_then(|b| b.get("off_camera_setup"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for entry in &setup {
        out.push_str(&format!(
            "setup {} {}\n",
            entry.get("pane").and_then(|v| v.as_str()).unwrap_or(""),
            entry.get("command").and_then(|v| v.as_str()).unwrap_or(""),
        ));
    }
    let cases = block
        .and_then(|b| b.get("cases"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for case in &cases {
        let events = case
            .get("on_camera_events")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        for event in &events {
            if let Some(s) = event.as_str() {
                out.push_str(s.trim());
                out.push('\n');
            }
        }
    }
    out
}

pub fn render_video_receipt(record: &Value) -> String {
    render_video_receipt_with_header(record, false)
}

fn render_video_receipt_with_header(record: &Value, legacy_header: bool) -> String {
    let block = block_of(record, "video");
    let mut out = header_with(
        record,
        &format!("Video receipt: {}", get_str_or_empty(record, "id")),
        legacy_header,
    );
    let pin = block.and_then(|b| b.get("form_pin"));
    out.push_str(&format!(
        "- Program / engagement: {}\n",
        get_str_or_empty(record, "program")
    ));
    out.push_str(&format!(
        "- FORM pin: {} {}\n",
        pin.and_then(|p| p.get("kind"))
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        pin.and_then(|p| p.get("value"))
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    ));
    let num_or_not_recorded = |key: &str| -> String {
        block
            .and_then(|b| b.get(key))
            .and_then(|v| v.as_i64())
            .map(|n| n.to_string())
            .unwrap_or_else(|| "not recorded".to_string())
    };
    out.push_str(&format!(
        "- Duration (seconds): {}\n",
        num_or_not_recorded("duration_s")
    ));
    out.push_str(&format!(
        "- Frame count: {}\n",
        num_or_not_recorded("frame_count")
    ));
    let empty: Vec<Value> = Vec::new();
    let panes = block
        .and_then(|b| b.get("panes"))
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    let pane_names: Vec<&str> = panes
        .iter()
        .filter_map(|p| p.get("name").and_then(|v| v.as_str()))
        .collect();
    out.push_str(&format!("- Panes: {}\n", pane_names.join(", ")));
    let cases = block
        .and_then(|b| b.get("cases"))
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    let case_names: Vec<&str> = cases
        .iter()
        .filter_map(|p| p.get("name").and_then(|v| v.as_str()))
        .collect();
    out.push_str(&format!("- Cases: {}\n", case_names.join(", ")));
    out.push_str("- Scripted exceptions:\n");
    let exceptions = block
        .and_then(|b| b.get("scripted_exceptions"))
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    if exceptions.is_empty() {
        out.push_str("  - none\n");
    }
    for entry in exceptions {
        out.push_str(&format!(
            "  - `{}` — {}\n",
            entry.get("command").and_then(|v| v.as_str()).unwrap_or(""),
            entry.get("reason").and_then(|v| v.as_str()).unwrap_or(""),
        ));
    }
    out.push_str("- Disclosures:\n");
    let disclosures = video_block_str_list(block, "disclosures");
    if disclosures.is_empty() {
        out.push_str("  - none\n");
    }
    for item in &disclosures {
        out.push_str(&format!("  - {}\n", item));
    }
    out.push_str("- **Submit was not clicked; the user performs the final submit.**\n");
    out
}

pub fn video_views(record: &Value) -> (String, String, String) {
    video_views_with_header(record, false)
}

fn video_views_with_header(record: &Value, legacy_header: bool) -> (String, String, String) {
    (
        render_video_script_with_header(record, legacy_header),
        render_video_commands_with_header(record, legacy_header),
        render_video_receipt_with_header(record, legacy_header),
    )
}

fn combine_video_views(views: &(String, String, String)) -> String {
    format!("{}\0{}\0{}", views.0, views.1, views.2)
}

pub fn video_views_combined(record: &Value) -> String {
    combine_video_views(&video_views(record))
}

pub fn video_views_combined_legacy(record: &Value) -> String {
    combine_video_views(&video_views_with_header(record, true))
}

pub fn saved_video_views(record: &Value) -> (String, String, String) {
    let Some(stored) = block_of(record, "video")
        .and_then(|b| b.get("view_sha256"))
        .and_then(|v| v.as_str())
    else {
        return video_views(record);
    };
    let current = video_views(record);
    if stored == sha256_hex(combine_video_views(&current).as_bytes()) {
        return current;
    }
    let legacy = video_views_with_header(record, true);
    if stored == sha256_hex(combine_video_views(&legacy).as_bytes()) {
        return legacy;
    }
    current
}

pub fn video_view_hash(record: &Value) -> String {
    sha256_hex(video_views_combined(record).as_bytes())
}

pub fn video_view_hash_legacy(record: &Value) -> String {
    sha256_hex(video_views_combined_legacy(record).as_bytes())
}

fn is_assignment_token(tok: &str) -> bool {
    let Some((name, _)) = tok.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_script_invocation(command: &str) -> bool {
    let mut toks: Vec<&str> = command.split_whitespace().collect();
    let strip_assignments = |toks: &mut Vec<&str>| {
        while toks
            .first()
            .map(|t| is_assignment_token(t))
            .unwrap_or(false)
        {
            toks.remove(0);
        }
    };
    strip_assignments(&mut toks);
    if toks.first() == Some(&"env") {
        toks.remove(0);
        loop {
            match toks.first() {
                Some(t) if is_assignment_token(t) => {
                    toks.remove(0);
                }
                Some(t) if *t == "-u" || *t == "--unset" => {
                    toks.remove(0);
                    if !toks.is_empty() {
                        toks.remove(0);
                    }
                }
                Some(t) if t.starts_with('-') => {
                    toks.remove(0);
                }
                _ => break,
            }
        }
        strip_assignments(&mut toks);
    }
    if toks.first() == Some(&"sudo") {
        toks.remove(0);
        while toks.first().map(|t| t.starts_with('-')).unwrap_or(false) {
            let flag = toks.remove(0);
            if flag == "-u" || flag == "--user" {
                if !toks.is_empty() {
                    toks.remove(0);
                }
            }
        }
        strip_assignments(&mut toks);
    }
    strip_assignments(&mut toks);
    if toks.is_empty() {
        return false;
    }
    fn clean(t: &str) -> &str {
        t.trim_matches(|c| c == '"' || c == '\'')
    }
    let first_raw = clean(toks[0]);
    let first = first_raw.rsplit('/').next().unwrap_or(first_raw);
    let interpreters = [
        "bash", "sh", "python3", "python", "node", "ruby", "perl", "php",
    ];
    if interpreters.contains(&first) {
        let mut i = 1;
        while i < toks.len() {
            let tok = clean(toks[i]);
            if tok.starts_with('-') {
                i += 1;
                continue;
            }
            return true;
        }
        return false;
    }
    if first_raw.starts_with("./") || first_raw.starts_with("../") {
        return true;
    }
    [".sh", ".py", ".rb", ".pl", ".php", ".js", ".mjs"]
        .iter()
        .any(|ext| first_raw.ends_with(ext))
}

fn video_cmd_display(cmd: &str) -> String {
    let total = cmd.chars().count();
    if total <= 160 {
        cmd.to_string()
    } else {
        let prefix: String = cmd.chars().take(160).collect();
        format!("{}... ({} chars)", prefix, total)
    }
}

pub fn validate_video_form_commands(dir: &Path, record: &Value) -> Res<()> {
    let Some(block) = block_of(record, "video") else {
        return Ok(());
    };
    let form_path = dir.join("FORM.md");
    let text = read_text_within(dir, "FORM.md").map_err(|e| {
        format!(
            "FORM.md not found for video command validation: {}: {}",
            form_path.display(),
            os_error_text(&e)
        )
    })?;
    let form_commands = form_step_commands(&text);
    let exceptions: Vec<String> = block
        .get("scripted_exceptions")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    x.get("command")
                        .and_then(|c| c.as_str())
                        .map(|s| s.trim().to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    let empty: Vec<Value> = Vec::new();
    let cases = block
        .get("cases")
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    for case in cases {
        let events = case
            .get("on_camera_events")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        for event in &events {
            let Some(event_s) = event.as_str() else {
                continue;
            };
            let Some(parsed) = parse_video_event(event_s) else {
                continue;
            };
            if !parsed.is_typed() {
                continue;
            }
            let cmd = parsed.command.trim();
            if is_script_invocation(cmd) && !exceptions.iter().any(|e| e == cmd) {
                return zb_err(format!(
                    "video run command {} is a script invocation without a scripted_exceptions entry; add an exception (command + reason) or run the script's steps on camera",
                    video_cmd_display(cmd)
                ));
            }
            if form_commands.iter().any(|c| c == cmd) || exceptions.iter().any(|e| e == cmd) {
                continue;
            }
            return zb_err(format!(
                "video run command {} is not in FORM.md steps and has no scripted_exceptions entry",
                video_cmd_display(cmd)
            ));
        }
    }
    Ok(())
}
pub fn form_pin(dir: &Path) -> Res<Value> {
    let form = dir.join("FORM.md");
    let bytes = read_within(dir, "FORM.md").map_err(|e| {
        format!(
            "FORM.md not found for pin: {}: {}",
            form.display(),
            os_error_text(&e)
        )
    })?;
    // A pin names a commit only of the finding's own repository.
    let committed = require_own_git_dir(dir).is_ok()
        && git_line(dir, &["status", "--porcelain", "--", "FORM.md"])
            .is_ok_and(|status| status.is_empty());
    if committed {
        if let Ok(short) = git_line(dir, &["log", "-1", "--format=%h", "--", "FORM.md"]) {
            if !short.is_empty() {
                return Ok(make_obj(vec![
                    ("kind", Value::String("commit".to_string())),
                    ("value", Value::String(short)),
                ]));
            }
        }
    }
    Ok(make_obj(vec![
        ("kind", Value::String("sha256".to_string())),
        ("value", Value::String(sha256_hex(&bytes))),
    ]))
}

/// Compare a stored FORM pin with FORM.md by content: a sha256 pin taken before
/// a commit still matches the committed file. Returns the current pin when the
/// content differs or the stored commit cannot be read.
pub fn stale_form_pin(dir: &Path, stored: &Value) -> Res<Option<Value>> {
    let value = stored.get("value").and_then(|v| v.as_str()).unwrap_or("");
    let form = read_within(dir, "FORM.md");
    let matches = match stored.get("kind").and_then(|v| v.as_str()) {
        Some("sha256") => form.is_ok_and(|bytes| sha256_hex(&bytes) == value),
        // git would follow a link out of the finding.
        Some("commit") if form.is_ok() && require_own_git_dir(dir).is_ok() => {
            let pinned = git_line(
                dir,
                &[
                    "rev-parse",
                    "--verify",
                    "-q",
                    &format!("{}:./FORM.md", value),
                ],
            );
            let current = git_line(dir, &["hash-object", "--", "FORM.md"]);
            matches!((pinned, current), (Ok(a), Ok(b)) if a == b)
        }
        _ => false,
    };
    if matches {
        return Ok(None);
    }
    form_pin(dir).map(Some)
}

pub fn pin_text(pin: &Value) -> String {
    format!(
        "{} {}",
        pin.get("kind").and_then(|v| v.as_str()).unwrap_or("?"),
        pin.get("value").and_then(|v| v.as_str()).unwrap_or("?")
    )
}

pub fn ensure_video_dir_safe(dir: &Path) -> Res<()> {
    let path = dir.join(".scratch/video");
    match std::fs::symlink_metadata(&path) {
        Ok(md) if md.file_type().is_symlink() => zb_err(format!(
            "refusing to write generated video views: {} is a symlink; replace it with a real directory",
            path.display()
        )),
        Ok(md) if !md.is_dir() => zb_err(format!(
            "refusing to write generated video views: {} is not a directory",
            path.display()
        )),
        _ => Ok(()),
    }
}

pub fn ensure_stage_dirs_safe(dir: &Path) -> Res<()> {
    for rel in [".scratch", ".scratch/stages"] {
        let path = dir.join(rel);
        match std::fs::symlink_metadata(&path) {
            Ok(md) if md.file_type().is_symlink() => {
                return zb_err(format!(
                    "refusing to write generated stage views: {} is a symlink; replace it with a real directory",
                    path.display()
                ))
            }
            Ok(md) if !md.is_dir() => {
                return zb_err(format!(
                    "refusing to write generated stage views: {} is not a directory",
                    path.display()
                ))
            }
            _ => {}
        }
    }
    Ok(())
}

/// Where one stage view lives, relative to the finding folder.
pub fn stage_rel_path(file: &str) -> String {
    if file == VIDEO_COMMANDS_FILE {
        format!(".scratch/video/{file}")
    } else {
        format!("{STAGE_VIEWS_DIR}/{file}")
    }
}

fn stage_path(dir: &Path, file: &str) -> PathBuf {
    dir.join(stage_rel_path(file))
}

fn set_block_hash(record: &mut Value, block_name: &str, content: &str) -> Res<()> {
    let hash = sha256_hex(content.as_bytes());
    let obj = obj_mut(record)?;
    if let Some(Value::Object(block)) = obj.get_mut(block_name) {
        block.insert("view_sha256".to_string(), Value::String(hash));
    }
    Ok(())
}

pub fn refresh_stage_views_except(
    dir: &Path,
    record: &mut Value,
    skip_blocks: &[&str],
) -> Res<Vec<(PathBuf, String)>> {
    ensure_stage_dirs_safe(dir)?;
    if block_of(record, "video").is_some() {
        ensure_video_dir_safe(dir)?;
    }
    let mut views: Vec<(PathBuf, String)> = Vec::new();
    for view in STAGE_VIEWS {
        if skip_blocks.contains(&view.block) || block_of(record, view.block).is_none() {
            continue;
        }
        let path = dir.join(stage_rel_path(view.file));
        match (view.block, view.file) {
            ("compliance", _) => {
                let content = render_compliance(record);
                set_block_hash(record, "compliance", &content)?;
                views.push((path, content));
            }
            ("report", _) => {
                let content = render_report(dir, record);
                set_block_hash(record, "report", &content)?;
                views.push((path, content));
            }
            ("poc", "30_POC.md") => {
                let content = render_poc(record);
                set_block_hash(record, "poc", &content)?;
                views.push((path, content));
            }
            ("poc", _) => {
                views.push((path, render_poc_receipt(record)));
            }
            ("video", "40_VIDEO_SCRIPT.md")
            | ("video", "video-commands.txt")
            | ("video", "40_VIDEO_RECEIPT.md") => {
                let (script, commands, receipt) = video_views(record);
                let combined = video_views_combined(record);
                set_block_hash(record, "video", &combined)?;
                let content = match view.file {
                    "40_VIDEO_SCRIPT.md" => script,
                    "video-commands.txt" => commands,
                    _ => receipt,
                };
                views.push((path, content));
            }
            ("draft_receipt", _) => {
                let content = render_draft_receipt(record);
                set_block_hash(record, "draft_receipt", &content)?;
                views.push((path, content));
            }
            _ => {}
        }
    }
    Ok(views)
}

pub fn write_stage_views(views: &[(PathBuf, String)]) -> Res<()> {
    for (path, _content) in views {
        if let (Some(stages_dir), Some(scratch_dir)) =
            (path.parent(), path.parent().and_then(|p| p.parent()))
        {
            for parent in [scratch_dir, stages_dir] {
                if std::fs::symlink_metadata(parent)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false)
                {
                    return zb_err(format!(
                        "refusing to write generated stage views: {} is a symlink; replace it with a real directory",
                        parent.display()
                    ));
                }
            }
        }
    }
    for (path, content) in views {
        atomic_write(path, content)?;
    }
    Ok(())
}

pub fn save_finding_stages(store: &Store, path: &Path, record: &mut Value) -> Res<()> {
    let dir = path;
    let views = refresh_stage_views_except(dir, record, &[])?;
    validate_record("finding", record)?;
    store.write_record(path, record)?;
    write_stage_views(&views)
}

fn log_stage(store: &Store, record: &Value, block: &str) {
    let _ = append_event(
        store,
        get_str(record, "program").as_deref(),
        "stage_set",
        Some(make_obj(vec![("block", Value::String(block.to_string()))])),
        Some(&get_str_or_empty(record, "id")),
    );
}

fn load_for_stage(store: &Store, reference: &str) -> Res<(PathBuf, PathBuf, Value)> {
    let (path, record) = store.load_finding(reference)?;
    let dir = path.clone();
    Ok((path, dir, record))
}

fn ensure_block<'a>(record: &'a mut Value, name: &str) -> Res<&'a mut Map<String, Value>> {
    let obj = obj_mut(record)?;
    let entry = obj
        .entry(name.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    Ok(entry.as_object_mut().expect("object ensured"))
}

fn normalize_compliance_status(raw: &str) -> Res<String> {
    let up = raw.trim().to_uppercase();
    match up.as_str() {
        "PASS" => Ok("PASS".to_string()),
        "PASS_NOTE" | "PASS WITH NOTE" | "PASS (NOTE)" | "PASS_WITH_NOTE" => {
            Ok("PASS_NOTE".to_string())
        }
        "FLAG" => Ok("FLAG".to_string()),
        "NA" | "N/A" => Ok("NA".to_string()),
        _ => zb_err(format!(
            "bad compliance status: {} (allowed: PASS, PASS_NOTE, FLAG, NA)",
            mask_value_str(raw)
        )),
    }
}

fn valid_stage_date(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && (is_valid_date(t) || parse_ts(t).is_ok())
}

pub fn compliance_scaffold(version: i64, verdict: &str) -> Res<Value> {
    let rules = compliance_rules(version)
        .ok_or_else(|| format!("unknown compliance version: {} (allowed: 1)", version))?;
    let today = utc_today();
    let rows: Vec<Value> = rules
        .iter()
        .enumerate()
        .map(|(i, _)| json_obj_row(i + 1, "NA", "", &today))
        .collect();
    Ok(make_obj(vec![
        ("version", Value::from(version)),
        ("rows", Value::Array(rows)),
        ("verdict", Value::String(verdict.to_string())),
    ]))
}

fn json_obj_row(n: usize, status: &str, evidence: &str, checked_at: &str) -> Value {
    make_obj(vec![
        ("n", Value::from(n as i64)),
        ("status", Value::String(status.to_string())),
        ("evidence", Value::String(evidence.to_string())),
        ("checked_at", Value::String(checked_at.to_string())),
    ])
}

#[derive(Default)]
pub struct ComplianceSetParams {
    pub reference: String,
    pub version: Option<i64>,
    pub n: Option<i64>,
    pub status: Option<String>,
    pub evidence: Option<String>,
    pub checked_at: Option<String>,
    pub verdict: Option<String>,
}

pub fn cmd_compliance_set(store: &Store, params: ComplianceSetParams) -> Res<i32> {
    if params.n.is_none() && params.verdict.is_none() {
        return zb_err("compliance set needs --n/--status/--evidence or --verdict");
    }
    if params.n.is_some() && params.status.is_none() {
        return zb_err("--status is required with --n");
    }
    let (path, dir, mut record) = load_for_stage(store, &params.reference)?;
    if block_of(&record, "compliance").is_none() {
        let version = params.version.unwrap_or(1);
        let scaffold = compliance_scaffold(version, params.verdict.as_deref().unwrap_or(""))?;
        obj_mut(&mut record)?.insert("compliance".to_string(), scaffold);
    } else if let Some(v) = params.version {
        let current = record["compliance"]["version"].as_i64().unwrap_or(0);
        if v != current {
            return zb_err(format!(
                "compliance version is already {}; refusing to change it implicitly",
                current
            ));
        }
    }
    if let Some(n) = params.n {
        let status = normalize_compliance_status(params.status.as_deref().unwrap_or(""))?;
        let evidence = params.evidence.clone().unwrap_or_default();
        let checked = params.checked_at.clone().unwrap_or_else(utc_today);
        if !valid_stage_date(&checked) {
            return zb_err(format!(
                "bad --checked-at date: {} (expected YYYY-MM-DD)",
                mask_value_str(&checked)
            ));
        }
        let total = record["compliance"]["rows"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0);
        if n < 1 || n as usize > total {
            return zb_err(format!("--n must be between 1 and {}", total));
        }
        let rows = record["compliance"]["rows"]
            .as_array_mut()
            .ok_or_else(|| "finding: compliance.rows on disk must be a list".to_string())?;
        rows[(n - 1) as usize] = json_obj_row(n as usize, &status, &evidence, &checked);
    }
    if let Some(verdict) = &params.verdict {
        if let Some(Value::Object(block)) = obj_mut(&mut record)
            .ok()
            .and_then(|o| o.get_mut("compliance").map(|v| v))
        {
            block.insert("verdict".to_string(), Value::String(verdict.clone()));
        }
    }
    save_finding_stages(store, &path, &mut record)?;
    log_stage(store, &record, "compliance");
    println!("{}", stage_path(&dir, "10_HUNTER_COMPLIANCE.md").display());
    Ok(0)
}

#[derive(Default)]
pub struct ReportSetParams {
    pub reference: String,
    pub target: Option<String>,
    pub component: Option<String>,
    pub entry_point: Option<String>,
    pub sink: Option<String>,
    pub root_cause: Option<String>,
    pub cwe: Option<String>,
    pub impact: Option<String>,
    pub prerequisites: Option<String>,
    pub affected_version: Option<String>,
    pub classification: Option<String>,
    pub duplicate_search: Option<String>,
    pub remediation: Option<String>,
    pub negative_controls: Option<String>,
    pub limitations: Option<String>,
}

pub fn cmd_report_set(store: &Store, params: ReportSetParams) -> Res<i32> {
    let (path, dir, mut record) = load_for_stage(store, &params.reference)?;
    let fields: Vec<(&str, &Option<String>)> = vec![
        ("target", &params.target),
        ("component", &params.component),
        ("entry_point", &params.entry_point),
        ("sink", &params.sink),
        ("root_cause", &params.root_cause),
        ("cwe", &params.cwe),
        ("impact", &params.impact),
        ("prerequisites", &params.prerequisites),
    ];
    if block_of(&record, "report").is_none() {
        let mut missing: Vec<&str> = Vec::new();
        for (name, value) in &fields {
            match value {
                Some(v) if !v.trim().is_empty() => {}
                _ => missing.push(name),
            }
        }
        if !missing.is_empty() {
            return zb_err(format!(
                "report fingerprint is incomplete; missing: {} (all 8 fingerprint fields are required on first report set)",
                missing.join(", ")
            ));
        }
        let mut fingerprint = Map::new();
        for (name, value) in &fields {
            fingerprint.insert(
                name.to_string(),
                Value::String((*value).as_ref().unwrap().clone()),
            );
        }
        let block = make_obj(vec![
            ("fingerprint", Value::Object(fingerprint)),
            ("affected_version", opt_string(&params.affected_version)),
            ("classification", opt_string(&params.classification)),
            ("duplicate_search", opt_string(&params.duplicate_search)),
            ("remediation", opt_string(&params.remediation)),
            ("negative_controls", opt_string(&params.negative_controls)),
            ("limitations", opt_string(&params.limitations)),
        ]);
        obj_mut(&mut record)?.insert("report".to_string(), block);
    } else {
        let block = ensure_block(&mut record, "report")?;
        let fp_entry = block
            .entry("fingerprint".to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !fp_entry.is_object() {
            *fp_entry = Value::Object(Map::new());
        }
        let fp = fp_entry.as_object_mut().expect("fingerprint object");
        for (name, value) in &fields {
            if let Some(v) = value {
                fp.insert(name.to_string(), Value::String(v.clone()));
            }
        }
        for (key, value) in [
            ("affected_version", &params.affected_version),
            ("classification", &params.classification),
            ("duplicate_search", &params.duplicate_search),
            ("remediation", &params.remediation),
            ("negative_controls", &params.negative_controls),
            ("limitations", &params.limitations),
        ] {
            if let Some(v) = value {
                block.insert(key.to_string(), Value::String(v.clone()));
            }
        }
    }
    save_finding_stages(store, &path, &mut record)?;
    log_stage(store, &record, "report");
    println!("{}", stage_path(&dir, "10_HUNTER_REPORT.md").display());
    Ok(0)
}

fn opt_string(v: &Option<String>) -> Value {
    match v {
        Some(s) => Value::String(s.clone()),
        None => Value::String(String::new()),
    }
}

/// The bytes of a file a command names. With `in_finding` (set for a server
/// client) it is read from the finding folder and must stay inside it.
fn read_named_file(dir: &Path, given: &str, in_finding: bool, label: &str) -> Res<Vec<u8>> {
    let failed = |e: std::io::Error| {
        format!(
            "cannot read {} file {}: {}",
            label,
            path_text_str(given),
            os_error_text(&e)
        )
    };
    if !in_finding {
        return std::fs::read(given).map_err(failed);
    }
    let (_, mut file) =
        open_inside(dir, given).map_err(|e| format!("cannot read {} file {}", label, e))?;
    let mut data = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut data).map_err(failed)?;
    Ok(data)
}

fn read_named_text(dir: &Path, given: &str, in_finding: bool, label: &str) -> Res<String> {
    String::from_utf8(read_named_file(dir, given, in_finding, label)?).map_err(|_| {
        format!(
            "cannot read {} file {}: stream did not contain valid UTF-8",
            label,
            path_text_str(given)
        )
    })
}

/// A JSON block named as a file or given as text, but not both.
fn json_block(
    label: &str,
    flags: [&str; 2],
    file: Option<&String>,
    text: Option<&String>,
    read: impl FnOnce(&str) -> Res<String>,
) -> Res<Option<Value>> {
    let (text, source) = match (file, text) {
        (Some(_), Some(_)) => {
            return zb_err(format!(
                "{} and {} are mutually exclusive",
                flags[0], flags[1]
            ))
        }
        (Some(path), None) => (read(path)?, format!("file {}", path_text_str(path))),
        (None, Some(text)) => (text.clone(), format!("from {}", flags[1])),
        (None, None) => return Ok(None),
    };
    serde_json::from_str::<Value>(&text)
        .map(Some)
        .map_err(|e| format!("invalid JSON in {} {}: {}", label, source, e))
}

#[derive(Default)]
pub struct PocSetParams {
    pub reference: String,
    pub tier: Option<String>,
    pub verdict: Option<String>,
    pub version_digest: Option<String>,
    pub sections_file: Option<String>,
    pub checklist_file: Option<String>,
    pub sections_json: Option<String>,
    pub checklist_json: Option<String>,
    pub evidence: Vec<String>,
    pub deviations: Vec<String>,
    pub in_finding: bool,
}

pub fn cmd_poc_set(store: &Store, params: PocSetParams) -> Res<i32> {
    let (path, dir, mut record) = load_for_stage(store, &params.reference)?;
    let sections = json_block(
        "sections",
        ["--sections-file", "--sections-json"],
        params.sections_file.as_ref(),
        params.sections_json.as_ref(),
        |p| read_named_text(&dir, p, params.in_finding, "sections"),
    )?;
    let checklist = json_block(
        "checklist",
        ["--checklist-file", "--checklist-json"],
        params.checklist_file.as_ref(),
        params.checklist_json.as_ref(),
        |p| read_named_text(&dir, p, params.in_finding, "checklist"),
    )?;
    let mut evidence_value: Option<Value> = None;
    if !params.evidence.is_empty() {
        let mut items: Vec<Value> = Vec::new();
        for given in &params.evidence {
            let candidate = {
                let p = Path::new(given);
                if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    dir.join(p)
                }
            };
            let bytes = if params.in_finding {
                read_named_file(&dir, given, true, "poc evidence")?
            } else {
                std::fs::read(&candidate).map_err(|e| {
                    format!(
                        "poc evidence file not found: {}: {}",
                        path_text_str(given),
                        os_error_text(&e)
                    )
                })?
            };
            items.push(make_obj(vec![
                ("path", Value::String(given.clone())),
                ("sha256", Value::String(sha256_hex(&bytes))),
            ]));
        }
        evidence_value = Some(Value::Array(items));
    }
    if block_of(&record, "poc").is_none() {
        let mut missing: Vec<&str> = Vec::new();
        if params.tier.is_none() {
            missing.push("--tier");
        }
        if params.verdict.is_none() {
            missing.push("--verdict");
        }
        if params.version_digest.is_none() {
            missing.push("--version-digest");
        }
        if sections.is_none() {
            missing.push("--sections-file");
        }
        if checklist.is_none() {
            missing.push("--checklist-file");
        }
        if !missing.is_empty() {
            return zb_err(format!(
                "poc block does not exist yet; first poc set needs: {}",
                missing.join(", ")
            ));
        }
        let asset = get_str(&record, "asset")
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                "finding has no asset; poc.asset must equal finding.asset".to_string()
            })?;
        let block = make_obj(vec![
            ("tier", Value::String(params.tier.clone().unwrap())),
            ("verdict", Value::String(params.verdict.clone().unwrap())),
            ("asset", Value::String(asset)),
            (
                "version_digest",
                Value::String(params.version_digest.clone().unwrap()),
            ),
            ("checklist", checklist.unwrap()),
            ("sections", sections.unwrap()),
            (
                "evidence",
                evidence_value.unwrap_or_else(|| Value::Array(vec![])),
            ),
            (
                "deviations",
                Value::Array(
                    params
                        .deviations
                        .iter()
                        .cloned()
                        .map(Value::String)
                        .collect(),
                ),
            ),
        ]);
        obj_mut(&mut record)?.insert("poc".to_string(), block);
    } else {
        let block = ensure_block(&mut record, "poc")?;
        if let Some(v) = &params.tier {
            block.insert("tier".to_string(), Value::String(v.clone()));
        }
        if let Some(v) = &params.verdict {
            block.insert("verdict".to_string(), Value::String(v.clone()));
        }
        if let Some(v) = &params.version_digest {
            block.insert("version_digest".to_string(), Value::String(v.clone()));
        }
        if let Some(v) = checklist {
            block.insert("checklist".to_string(), v);
        }
        if let Some(v) = sections {
            block.insert("sections".to_string(), v);
        }
        if let Some(v) = evidence_value {
            block.insert("evidence".to_string(), v);
        }
        if !params.deviations.is_empty() {
            block.insert(
                "deviations".to_string(),
                Value::Array(
                    params
                        .deviations
                        .iter()
                        .cloned()
                        .map(Value::String)
                        .collect(),
                ),
            );
        }
    }
    save_finding_stages(store, &path, &mut record)?;
    log_stage(store, &record, "poc");
    println!("{}", stage_path(&dir, "30_POC.md").display());
    Ok(0)
}

fn require_poc_block(record: &Value) -> Res<String> {
    if block_of(record, "poc").is_none() {
        return zb_err("poc block does not exist yet; use the MCP tool set_poc first");
    }
    Ok(String::new())
}

#[derive(Default)]
pub struct PocSectionParams {
    pub reference: String,
    pub section: String,
    pub text: Option<String>,
    pub file: Option<String>,
    pub in_finding: bool,
}

pub fn cmd_poc_section(store: &Store, params: PocSectionParams) -> Res<i32> {
    if params.text.is_some() && params.file.is_some() {
        return zb_err("--text and --file are mutually exclusive");
    }
    if !POC_SECTIONS.iter().any(|(name, _)| *name == params.section) {
        let names: Vec<&str> = POC_SECTIONS.iter().map(|(n, _)| *n).collect();
        return zb_err(format!(
            "bad poc section: {} (allowed: {})",
            mask_value_str(&params.section),
            names.join(", ")
        ));
    }
    if params.text.is_some() == params.file.is_some() {
        return zb_err("poc section needs exactly one of --text or --file");
    }
    let (path, dir, mut record) = load_for_stage(store, &params.reference)?;
    let text = match (&params.text, &params.file) {
        (Some(t), _) => t.clone(),
        (None, file) => read_named_text(
            &dir,
            file.as_deref().unwrap_or_default(),
            params.in_finding,
            "poc section",
        )?,
    };
    require_poc_block(&record)?;
    {
        let block = ensure_block(&mut record, "poc")?;
        let sections = block
            .entry("sections".to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !sections.is_object() {
            *sections = Value::Object(Map::new());
        }
        sections
            .as_object_mut()
            .expect("sections object")
            .insert(params.section.clone(), Value::String(text));
    }
    save_finding_stages(store, &path, &mut record)?;
    log_stage(store, &record, "poc");
    println!("{}", stage_path(&dir, "30_POC.md").display());
    Ok(0)
}

#[derive(Default)]
pub struct PocChecklistParams {
    pub reference: String,
    pub n: i64,
    pub status: String,
    pub evidence: Option<String>,
}

pub fn cmd_poc_checklist(store: &Store, params: PocChecklistParams) -> Res<i32> {
    if !POC_CHECKLIST_STATUSES.contains(&params.status.as_str()) {
        return zb_err(format!(
            "bad poc checklist status: {} (allowed: pass, NA, fail)",
            mask_value_str(&params.status)
        ));
    }
    if params.n < 1 || params.n > 7 {
        return zb_err("--n must be between 1 and 7");
    }
    let (path, dir, mut record) = load_for_stage(store, &params.reference)?;
    require_poc_block(&record)?;
    {
        let block = ensure_block(&mut record, "poc")?;
        let checklist = block
            .get_mut("checklist")
            .and_then(|v| v.as_array_mut())
            .ok_or_else(|| "finding: poc.checklist must be a list".to_string())?;
        if (params.n - 1) as usize >= checklist.len() {
            return zb_err(format!(
                "poc checklist on disk has {} items; --n {} is out of range (the stored checklist is incomplete)",
                checklist.len(),
                params.n
            ));
        }
        let item = &mut checklist[(params.n - 1) as usize];
        if !item.is_object() {
            *item = Value::Object(Map::new());
        }
        let item_obj = item
            .as_object_mut()
            .ok_or_else(|| "finding: poc checklist item on disk must be an object".to_string())?;
        item_obj.insert("status".to_string(), Value::String(params.status.clone()));
        if let Some(ev) = &params.evidence {
            item_obj.insert("evidence".to_string(), Value::String(ev.clone()));
        }
    }
    save_finding_stages(store, &path, &mut record)?;
    log_stage(store, &record, "poc");
    println!("{}", stage_path(&dir, "30_POC.md").display());
    Ok(0)
}

#[derive(Default)]
pub struct PocVerdictParams {
    pub reference: String,
    pub verdict: String,
    pub tier: Option<String>,
    pub version_digest: Option<String>,
}

pub fn cmd_poc_verdict(store: &Store, params: PocVerdictParams) -> Res<i32> {
    let (path, dir, mut record) = load_for_stage(store, &params.reference)?;
    require_poc_block(&record)?;
    {
        let block = ensure_block(&mut record, "poc")?;
        block.insert("verdict".to_string(), Value::String(params.verdict.clone()));
        if let Some(t) = &params.tier {
            block.insert("tier".to_string(), Value::String(t.clone()));
        }
        if let Some(v) = &params.version_digest {
            block.insert("version_digest".to_string(), Value::String(v.clone()));
        }
    }
    save_finding_stages(store, &path, &mut record)?;
    log_stage(store, &record, "poc");
    println!("{}", stage_path(&dir, "30_POC.md").display());
    Ok(0)
}

#[derive(Default)]
pub struct ReceiptSetParams {
    pub reference: String,
    pub guideline_score: Option<String>,
    pub deviations: Vec<String>,
    pub flags: Vec<String>,
}

pub fn cmd_receipt_set(store: &Store, params: ReceiptSetParams) -> Res<i32> {
    let (path, dir, mut record) = load_for_stage(store, &params.reference)?;
    let pin = form_pin(&dir)?;
    let form_text = read_text_within(&dir, "FORM.md").map_err(|e| {
        format!(
            "FORM.md not found for receipt snapshot: {}: {}",
            dir.join("FORM.md").display(),
            os_error_text(&e)
        )
    })?;
    let snapshot = receipt_snapshot_fields(&dir, &record, &form_text)?;
    if block_of(&record, "draft_receipt").is_none() {
        let score = params
            .guideline_score
            .clone()
            .ok_or_else(|| "--guideline-score is required for the first receipt set".to_string())?;
        let mut pairs: Vec<(&str, Value)> = vec![
            ("pin", pin),
            ("guideline_score", Value::String(score)),
            (
                "deviations",
                Value::Array(
                    params
                        .deviations
                        .iter()
                        .cloned()
                        .map(Value::String)
                        .collect(),
                ),
            ),
            (
                "flags",
                Value::Array(params.flags.iter().cloned().map(Value::String).collect()),
            ),
        ];
        pairs.extend(snapshot);
        let block = make_obj(pairs);
        obj_mut(&mut record)?.insert("draft_receipt".to_string(), block);
    } else {
        let block = ensure_block(&mut record, "draft_receipt")?;
        block.insert("pin".to_string(), pin);
        if let Some(score) = &params.guideline_score {
            block.insert("guideline_score".to_string(), Value::String(score.clone()));
        }
        if !params.deviations.is_empty() {
            block.insert(
                "deviations".to_string(),
                Value::Array(
                    params
                        .deviations
                        .iter()
                        .cloned()
                        .map(Value::String)
                        .collect(),
                ),
            );
        }
        if !params.flags.is_empty() {
            block.insert(
                "flags".to_string(),
                Value::Array(params.flags.iter().cloned().map(Value::String).collect()),
            );
        }
        for (key, value) in snapshot {
            block.insert(key.to_string(), value);
        }
    }
    save_finding_stages(store, &path, &mut record)?;
    log_stage(store, &record, "draft_receipt");
    println!("{}", stage_path(&dir, "60_DRAFTER_RECEIPT.md").display());
    Ok(0)
}
#[derive(Default)]
pub struct VideoSetParams {
    pub reference: String,
    pub from_file: Option<String>,
    pub script_json: Option<String>,
    pub duration_s: Option<i64>,
    pub frame_count: Option<i64>,
    pub in_finding: bool,
}

pub fn cmd_video_set(store: &Store, params: VideoSetParams) -> Res<i32> {
    if params.from_file.is_none()
        && params.script_json.is_none()
        && params.duration_s.is_none()
        && params.frame_count.is_none()
    {
        return zb_err("video set needs --from-file, --script-json or --duration-s/--frame-count");
    }
    if let Some(n) = params.duration_s {
        if n < 0 {
            return zb_err("--duration-s must be >= 0");
        }
    }
    if let Some(n) = params.frame_count {
        if n < 0 {
            return zb_err("--frame-count must be >= 0");
        }
    }
    let (path, dir, mut record) = load_for_stage(store, &params.reference)?;
    let mut supplied_hash: Option<String> = None;
    let script = json_block(
        "video block",
        ["--from-file", "--script-json"],
        params.from_file.as_ref(),
        params.script_json.as_ref(),
        |file| {
            if file != "-" {
                return read_named_text(&dir, file, params.in_finding, "video block");
            }
            let mut buf = String::new();
            use std::io::Read;
            std::io::stdin().read_to_string(&mut buf).map_err(|e| {
                format!("cannot read video block from stdin: {}", os_error_text(&e))
            })?;
            Ok(buf)
        },
    )?;
    if let Some(parsed) = script {
        if !parsed.is_object() {
            return zb_err("video block JSON must be an object");
        }
        match parsed.get("view_sha256") {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) => supplied_hash = Some(s.clone()),
            Some(other) => {
                return zb_err(format!(
                    "finding: video.view_sha256 must be a string (got {})",
                    mask_value(other)
                ))
            }
        }
        if let Some(pin) = parsed.get("form_pin") {
            let pin_ok = pin
                .as_object()
                .map(|o| {
                    o.get("kind").map(|v| v.is_string()).unwrap_or(false)
                        && o.get("value").map(|v| v.is_string()).unwrap_or(false)
                })
                .unwrap_or(false);
            if !pin_ok {
                return zb_err(
                    "finding: video.form_pin must be an object with string kind and value (supplied form_pin is rejected, not silently overwritten)"
                        .to_string(),
                );
            }
        }
        obj_mut(&mut record)?.insert("video".to_string(), parsed);
    }
    if params.duration_s.is_some() || params.frame_count.is_some() {
        if block_of(&record, "video").is_none() {
            return zb_err(
                "video block does not exist yet; use the MCP tool set_video with fromFile first",
            );
        }
        let block = ensure_block(&mut record, "video")?;
        if let Some(n) = params.duration_s {
            block.insert("duration_s".to_string(), Value::from(n));
        }
        if let Some(n) = params.frame_count {
            block.insert("frame_count".to_string(), Value::from(n));
        }
    }
    if block_of(&record, "video").is_some() {
        let pin = form_pin(&dir)?;
        ensure_block(&mut record, "video")?.insert("form_pin".to_string(), pin);
    }
    if let Some(given) = &supplied_hash {
        let expected = video_view_hash(&record);
        if *given != expected && *given != video_view_hash_legacy(&record) {
            return zb_err(format!(
                "finding: video.view_sha256 is a derived read-only field (expected: sha256 of the generated views, {})",
                expected
            ));
        }
    }
    validate_video_form_commands(&dir, &record)?;
    save_finding_stages(store, &path, &mut record)?;
    log_stage(store, &record, "video");
    println!("{}", stage_path(&dir, "40_VIDEO_SCRIPT.md").display());
    Ok(0)
}

pub const VIDEO_MAX_BYTES: u64 = 10_000_000;

#[derive(Debug, Clone)]
pub struct VideoMeta {
    pub width: u64,
    pub height: u64,
    pub fps: f64,
    pub codec: String,
    pub pix_fmt: String,
    pub audio_streams: usize,
    pub duration_s: f64,
    pub frame_count: u64,
    pub size_bytes: u64,
}

pub fn video_meta_problems(
    meta: &VideoMeta,
    expected_duration_s: Option<i64>,
    expected_frame_count: Option<i64>,
) -> Vec<String> {
    let mut problems: Vec<String> = Vec::new();
    if meta.width != 1920 || meta.height != 1080 {
        problems.push(format!(
            "video size is {}x{}, expected 1920x1080",
            meta.width, meta.height
        ));
    }
    if (meta.fps - 15.0).abs() > 0.01 {
        problems.push(format!(
            "video frame rate is {} fps, expected 15 fps",
            meta.fps
        ));
    }
    if meta.codec != "h264" {
        problems.push(format!("video codec is {}, expected h264", meta.codec));
    }
    if meta.pix_fmt != "yuv420p" {
        problems.push(format!(
            "video pix_fmt is {}, expected yuv420p",
            meta.pix_fmt
        ));
    }
    if meta.audio_streams != 0 {
        problems.push(format!(
            "video has {} audio streams, expected none",
            meta.audio_streams
        ));
    }
    if meta.duration_s < 20.0 || meta.duration_s > 60.0 {
        problems.push(format!(
            "video duration {:.2}s is outside the 20-60s range",
            meta.duration_s
        ));
    }
    if meta.size_bytes >= VIDEO_MAX_BYTES {
        problems.push(format!(
            "video size {} bytes exceeds the {} byte bound",
            meta.size_bytes, VIDEO_MAX_BYTES
        ));
    }
    // Tolerances: ffprobe format duration is container duration, which
    // reads slightly over the CFR stream length (a 300-frame 15 fps clip
    // reports 20.04 s), so frame count allows 1 frame and the receipt
    // duration compare below allows 1 s; both still catch real tampering.
    let expected_frames = (meta.duration_s * 15.0).round() as i64;
    if (meta.frame_count as i64 - expected_frames).abs() > 1 {
        problems.push(format!(
            "video frame count {} does not equal duration x 15 ({} within tolerance 1)",
            meta.frame_count, expected_frames
        ));
    }
    if let Some(expected) = expected_duration_s {
        if (meta.duration_s - expected as f64).abs() > 1.0 {
            problems.push(format!(
                "video duration {:.2}s does not match receipt duration_s {} (tolerance 1s)",
                meta.duration_s, expected
            ));
        }
    }
    if let Some(expected) = expected_frame_count {
        if meta.frame_count as i64 != expected {
            problems.push(format!(
                "video frame count {} does not match receipt frame_count {}",
                meta.frame_count, expected
            ));
        }
    }
    problems
}

fn parse_rate(text: &str) -> f64 {
    let Some((num, den)) = text.split_once('/') else {
        return text.trim().parse::<f64>().unwrap_or(0.0);
    };
    let n: f64 = num.trim().parse().unwrap_or(0.0);
    let d: f64 = den.trim().parse().unwrap_or(0.0);
    if d == 0.0 {
        0.0
    } else {
        n / d
    }
}

fn tool_missing(tool: &str) -> String {
    format!(
        "tool-missing: {} is not installed (needed for check_finding video)",
        tool
    )
}

pub fn cmd_finding_video_check(store: &Store, reference: String) -> Res<i32> {
    let (_path, record) = store.load_finding(&reference)?;
    let dir = _path.clone();
    let final_path = dir.join(FINAL_VIDEO);
    if final_path.exists() {
        require_inside(&final_path, &dir, "final video")?;
    }
    match std::fs::read_link(dir.join(VIDEO_LINK)) {
        Ok(target) if target == Path::new(FINAL_VIDEO) => {
            if !final_path.is_file() {
                return zb_err(format!(
                    "video-check failed for {}: POC.mp4 symlink target .scratch/video/final.mp4 does not exist",
                    reference
                ));
            }
        }
        Ok(target) => {
            return zb_err(format!(
                "video-check failed for {}: POC.mp4 symlink target is '{}', expected '.scratch/video/final.mp4'",
                reference,
                target.display()
            ))
        }
        Err(e) => {
            return zb_err(format!(
                "video-check failed for {}: POC.mp4 symlink target cannot be read: {}",
                reference,
                os_error_text(&e)
            ))
        }
    }
    let probe_out = match std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_format",
            "-show_streams",
            "-count_frames",
            "-of",
            "json",
        ])
        .arg(&final_path)
        .output()
    {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return zb_err(tool_missing("ffprobe"))
        }
        Err(e) => {
            return zb_err(format!(
                "video-check failed for {}: cannot run ffprobe on {}: {}",
                reference,
                final_path.display(),
                os_error_text(&e)
            ))
        }
    };
    if !probe_out.status.success() {
        let detail = String::from_utf8_lossy(&probe_out.stderr)
            .trim()
            .to_string();
        return zb_err(format!(
            "video-check failed for {}: ffprobe failed on {}: {}",
            reference,
            final_path.display(),
            detail.lines().next().unwrap_or("unknown error")
        ));
    }
    let probe_text = String::from_utf8_lossy(&probe_out.stdout).to_string();
    let probe: Value = serde_json::from_str(&probe_text).map_err(|e| {
        format!(
            "video-check failed for {}: cannot parse ffprobe JSON: {}",
            reference, e
        )
    })?;
    let streams = probe
        .get("streams")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let audio_streams = streams
        .iter()
        .filter(|s| s.get("codec_type").and_then(|v| v.as_str()) == Some("audio"))
        .count();
    let video_stream = streams
        .iter()
        .find(|s| s.get("codec_type").and_then(|v| v.as_str()) == Some("video"));
    let mut problems: Vec<String> = Vec::new();
    let Some(vs) = video_stream else {
        return zb_err(format!(
            "video-check failed for {}: ffprobe reported no video stream in {}",
            reference,
            final_path.display()
        ));
    };
    let get_u64 = |key: &str| -> u64 {
        vs.get(key)
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
            })
            .unwrap_or(0)
    };
    let fps_text = vs
        .get("avg_frame_rate")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let mut fps = parse_rate(fps_text);
    if fps == 0.0 {
        if let Some(r) = vs.get("r_frame_rate").and_then(|v| v.as_str()) {
            fps = parse_rate(r);
        }
    }
    let format_obj = probe.get("format").cloned().unwrap_or(Value::Null);
    let duration_s: f64 = format_obj
        .get("duration")
        .and_then(|v| {
            v.as_str()
                .and_then(|s| s.parse::<f64>().ok())
                .or_else(|| v.as_f64())
        })
        .unwrap_or(0.0);
    let size_bytes: u64 = format_obj
        .get("size")
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
        })
        .unwrap_or(0);
    let frame_count = get_u64("nb_read_frames");
    if frame_count == 0 {
        problems.push(
            "ffprobe reported no counted frames (nb_read_frames is missing or zero)".to_string(),
        );
    }
    let meta = VideoMeta {
        width: get_u64("width"),
        height: get_u64("height"),
        fps,
        codec: vs
            .get("codec_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        pix_fmt: vs
            .get("pix_fmt")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        audio_streams,
        duration_s,
        frame_count,
        size_bytes,
    };
    let block = block_of(&record, "video");
    let expected_duration = block
        .and_then(|b| b.get("duration_s"))
        .and_then(|v| v.as_i64());
    let expected_frames = block
        .and_then(|b| b.get("frame_count"))
        .and_then(|v| v.as_i64());
    problems.extend(video_meta_problems(
        &meta,
        expected_duration,
        expected_frames,
    ));
    match read_text_within(&dir, ".scratch/video/capture.log") {
        Ok(text) => {
            let last_trim_line = text.lines().rev().find(|line| {
                let toks: Vec<&str> = line.split_whitespace().collect();
                toks.windows(2).any(|w| w[0] == "trim" && w[1] == "0")
            });
            match last_trim_line {
                Some(line) => {
                    let toks: Vec<&str> = line.split_whitespace().collect();
                    let pos = toks.windows(2).position(|w| w[0] == "trim" && w[1] == "0").unwrap_or(usize::MAX);
                    let tok = toks.get(pos + 2).copied().unwrap_or("");
                    match tok.parse::<f64>() {
                        Ok(dur) if dur.is_finite() && dur >= 0.0 => {
                            let rounded = dur.round();
                            if (meta.duration_s - rounded).abs() > 1.0 {
                                problems.push(format!("capture.log trim duration {}s (rounded {}) does not match measured duration {:.2}s", dur, rounded, meta.duration_s));
                            }
                            if let Some(expected) = expected_duration {
                                if (expected as f64 - rounded).abs() > 1.0 {
                                    problems.push(format!("capture.log trim duration {}s (rounded {}) does not match receipt duration_s {}", dur, rounded, expected));
                                }
                            }
                        }
                        _ => problems.push(format!("capture.log last trim duration '{}' is not a finite non-negative number", tok)),
                    }
                }
                None => problems.push("capture.log has no 'trim 0 <dur> take N' line (the last trim line is required)".to_string()),
            }
        }
        Err(_) => problems.push("capture.log is missing next to final.mp4 (expected .scratch/video/capture.log with a 'trim 0 <dur> take N' line)".to_string()),
    }
    let decode_out = match std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&final_path)
        .args(["-f", "null", "-"])
        .output()
    {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return zb_err(tool_missing("ffmpeg"))
        }
        Err(e) => {
            return zb_err(format!(
                "video-check failed for {}: cannot run ffmpeg decode: {}",
                reference,
                os_error_text(&e)
            ))
        }
    };
    let decode_stderr = String::from_utf8_lossy(&decode_out.stderr)
        .trim()
        .to_string();
    if !decode_out.status.success() || !decode_stderr.is_empty() {
        problems.push(format!(
            "ffmpeg full decode failed (exit {}): {}",
            decode_out.status.code().unwrap_or(-1),
            decode_stderr
                .lines()
                .next()
                .unwrap_or("stderr was not empty")
        ));
    }
    if problems.is_empty() {
        println!(
            "video-check ok for {}: {:.2}s, {} frames, {} bytes",
            reference, meta.duration_s, meta.frame_count, meta.size_bytes
        );
        Ok(0)
    } else {
        zb_err(format!(
            "video-check failed for {}:\n- {}",
            reference,
            problems.join("\n- ")
        ))
    }
}
pub fn cmd_stages_generate(store: &Store, reference: String) -> Res<i32> {
    let (path, dir, mut record) = load_for_stage(store, &reference)?;
    validate_video_form_commands(&dir, &record)?;
    let views = refresh_stage_views_except(&dir, &mut record, &[])?;
    validate_record("finding", &record)?;
    store.write_record(&path, &record)?;
    for (view_path, content) in &views {
        atomic_write(view_path, content)?;
        let label = view_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let stage = STAGE_VIEWS.iter().find(|v| v.file == label);
        match stage {
            Some(v) => println!(
                "{} {} {}: {}",
                v.order,
                v.owner,
                v.file,
                view_path.display()
            ),
            None => println!("{}", view_path.display()),
        }
    }
    Ok(0)
}
#[cfg(test)]
mod video_meta_tests {
    use super::*;

    fn base_meta() -> VideoMeta {
        VideoMeta {
            width: 1920,
            height: 1080,
            fps: 15.0,
            codec: "h264".to_string(),
            pix_fmt: "yuv420p".to_string(),
            audio_streams: 0,
            duration_s: 20.0,
            frame_count: 300,
            size_bytes: 5_000_000,
        }
    }

    #[test]
    fn video_meta_valid_clip_passes() {
        let meta = base_meta();
        assert!(video_meta_problems(&meta, Some(20), Some(300)).is_empty());
        assert!(video_meta_problems(&meta, None, None).is_empty());
    }

    #[test]
    fn video_meta_each_violation_flagged() {
        let cases: Vec<(&str, Box<dyn Fn(&mut VideoMeta)>, &str)> = vec![
            (
                "wrong size",
                Box::new(|m: &mut VideoMeta| m.width = 1280),
                "1920x1080",
            ),
            (
                "wrong fps",
                Box::new(|m: &mut VideoMeta| m.fps = 30.0),
                "15 fps",
            ),
            (
                "wrong codec",
                Box::new(|m: &mut VideoMeta| m.codec = "vp9".to_string()),
                "codec",
            ),
            (
                "wrong pix_fmt",
                Box::new(|m: &mut VideoMeta| m.pix_fmt = "yuv444p".to_string()),
                "pix_fmt",
            ),
            (
                "audio stream",
                Box::new(|m: &mut VideoMeta| m.audio_streams = 1),
                "audio",
            ),
            (
                "too short",
                Box::new(|m: &mut VideoMeta| {
                    m.duration_s = 10.0;
                    m.frame_count = 150;
                }),
                "duration",
            ),
            (
                "too long",
                Box::new(|m: &mut VideoMeta| {
                    m.duration_s = 61.0;
                    m.frame_count = 915;
                }),
                "duration",
            ),
            (
                "too large",
                Box::new(|m: &mut VideoMeta| m.size_bytes = VIDEO_MAX_BYTES),
                "size",
            ),
            (
                "frame mismatch",
                Box::new(|m: &mut VideoMeta| m.frame_count = 200),
                "frame count",
            ),
        ];
        for (name, mutate, needle) in cases {
            let mut meta = base_meta();
            mutate(&mut meta);
            let problems = video_meta_problems(&meta, None, None);
            assert!(
                problems.iter().any(|p| p.contains(needle)),
                "case {} must flag '{}': {:?}",
                name,
                needle,
                problems
            );
        }
        let meta = base_meta();
        let problems = video_meta_problems(&meta, Some(25), None);
        assert!(
            problems.iter().any(|p| p.contains("duration_s")),
            "expected duration compare: {:?}",
            problems
        );
        let problems = video_meta_problems(&meta, None, Some(301));
        assert!(
            problems.iter().any(|p| p.contains("frame_count")),
            "expected frames compare: {:?}",
            problems
        );
    }
}
#[cfg(test)]
mod video_meta_tolerance_tests {
    use super::*;

    fn meta_at(duration_s: f64, frame_count: u64) -> VideoMeta {
        VideoMeta {
            width: 1920,
            height: 1080,
            fps: 15.0,
            codec: "h264".to_string(),
            pix_fmt: "yuv420p".to_string(),
            audio_streams: 0,
            duration_s,
            frame_count,
            size_bytes: 5_000_000,
        }
    }

    #[test]
    fn video_meta_tolerance_boundaries() {
        let meta = meta_at(20.04, 300);
        assert!(
            video_meta_problems(&meta, Some(20), Some(300)).is_empty(),
            "20.04s measured vs receipt 20 must pass within tolerance: {:?}",
            video_meta_problems(&meta, Some(20), Some(300))
        );
        let meta = meta_at(21.5, 323);
        let problems = video_meta_problems(&meta, Some(20), None);
        assert!(
            problems.iter().any(|p| p.contains("duration_s")),
            "21.5s measured vs receipt 20 must fail: {:?}",
            problems
        );
        let meta = meta_at(20.0, 301);
        assert!(video_meta_problems(&meta, None, None).is_empty());
        let meta = meta_at(20.0, 302);
        assert!(!video_meta_problems(&meta, None, None).is_empty());
    }
}

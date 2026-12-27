use crate::util::*;
use regex::Regex;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use unicode_width::UnicodeWidthChar;

const DEFAULT_CMD: &str = "bash --noprofile --rcfile {rc} -i";
/// Tesseract page segmentation mode: a single block of text, so dense terminal
/// frames are read line by line instead of split into columns.
const OCR_PSM: &str = "6";
const BG: &str = "#0b0e14";
const FG: &str = "#c0caf5";
/// xterm's internal border (`-b`) in pixels, on each side of a pane.
const PANE_BORDER: u64 = 4;
/// Columns the wrap check reserves for a prompt part the plan does not name.
const UNKNOWN_PROMPT_COLS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    Setup,
    Run,
    RunFail,
    Send,
    Pause,
}

impl StepKind {
    fn word(self) -> &'static str {
        match self {
            StepKind::Setup => "setup",
            StepKind::Run => "run",
            StepKind::RunFail => "run-fail",
            StepKind::Send => "send",
            StepKind::Pause => "pause",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Step {
    pub kind: StepKind,
    pub pane: String,
    pub text: String,
    /// The plan line the step starts on.
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct Pane {
    pub name: String,
    pub geometry: String,
    pub command: String,
    pub color: Option<String>,
    pub prompt: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub width: u64,
    pub height: u64,
    pub font_px: u64,
    pub font_face: String,
    pub shared: Option<String>,
    pub panes: Vec<Pane>,
    pub steps: Vec<Step>,
    pub coverage: u64,
}

impl Default for Plan {
    fn default() -> Self {
        Plan {
            width: 1920,
            height: 1080,
            font_px: 14,
            font_face: "monospace".to_string(),
            shared: None,
            panes: Vec::new(),
            steps: Vec::new(),
            coverage: 0,
        }
    }
}

impl Plan {
    pub fn pane(&self, name: &str) -> Option<&Pane> {
        self.panes.iter().find(|p| p.name == name)
    }

    fn pane_mut(&mut self, name: &str) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|p| p.name == name)
    }
}

fn split_word(text: &str) -> (&str, &str) {
    match text.find(char::is_whitespace) {
        Some(i) => (&text[..i], text[i..].trim_start()),
        None => (text, ""),
    }
}

fn is_number(text: &str) -> bool {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 {
        return false;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    i == b.len()
}

fn valid_pane_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn safe_path(text: &str) -> bool {
    text.starts_with('/')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._/+-".contains(c))
}

fn parse_geometry(g: &str) -> Option<(u64, u64, u64, u64)> {
    let (w_text, rest) = g.split_once('x')?;
    let (h_text, rest) = rest.split_once('+')?;
    let (x_text, y_text) = rest.split_once('+')?;
    if w_text.is_empty()
        || h_text.is_empty()
        || x_text.is_empty()
        || y_text.is_empty()
        || !w_text.bytes().all(|b| b.is_ascii_digit())
        || !h_text.bytes().all(|b| b.is_ascii_digit())
        || !x_text.bytes().all(|b| b.is_ascii_digit())
        || !y_text.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some((
        w_text.parse().ok()?,
        h_text.parse().ok()?,
        x_text.parse().ok()?,
        y_text.parse().ok()?,
    ))
}

fn rects_overlap(a: (u64, u64, u64, u64), b: (u64, u64, u64, u64)) -> bool {
    a.2 < b.2 + b.0 && b.2 < a.2 + a.0 && a.3 < b.3 + b.1 && b.3 < a.3 + a.1
}

fn default_color(name: &str) -> &'static str {
    match name {
        "attacker" => "#f7768e",
        "victim" => "#9ece6a",
        "operator" => "#7aa2f7",
        _ => "#e0af68",
    }
}

pub fn pane_prompt(pane: &Pane) -> String {
    match &pane.prompt {
        Some(p) if !p.is_empty() => p.clone(),
        _ => format!("{}@lab:\\W$ ", pane.name),
    }
}

pub fn pane_color(pane: &Pane) -> String {
    match &pane.color {
        Some(c) if !c.is_empty() => c.clone(),
        _ => default_color(&pane.name).to_string(),
    }
}

fn directive(plan: &mut Plan, text: &str, n: usize) -> Res<()> {
    let (word, rest) = split_word(text);
    match word {
        "size" => {
            let (w, h) = rest
                .split_once('x')
                .filter(|(w, h)| {
                    !w.is_empty()
                        && !h.is_empty()
                        && w.bytes().all(|b| b.is_ascii_digit())
                        && h.bytes().all(|b| b.is_ascii_digit())
                })
                .ok_or_else(|| format!("line {}: size WxH", n))?;
            plan.width = w.parse().map_err(|_| format!("line {}: size WxH", n))?;
            plan.height = h.parse().map_err(|_| format!("line {}: size WxH", n))?;
        }
        "font" => {
            let (px, face) = split_word(rest);
            if px.is_empty() || !px.bytes().all(|b| b.is_ascii_digit()) || face.is_empty() {
                return Err(format!("line {}: font <px> <face>", n));
            }
            plan.font_px = px
                .parse()
                .map_err(|_| format!("line {}: font <px> <face>", n))?;
            plan.font_face = face.to_string();
        }
        "shared" => {
            if !safe_path(rest) {
                return Err(format!("line {}: shared needs an absolute path", n));
            }
            plan.shared = Some(rest.to_string());
        }
        "pane" => {
            let (name, after) = split_word(rest);
            if !valid_pane_name(name) {
                return Err(format!(
                    "line {}: pane name must be lowercase letters, digits, dashes",
                    n
                ));
            }
            if plan.pane(name).is_some() {
                return Err(format!("line {}: pane {} declared twice", n, name));
            }
            let (geometry, command) = split_word(after);
            if geometry.is_empty() {
                return Err(format!("line {}: pane {} needs a geometry", n, name));
            }
            plan.panes.push(Pane {
                name: name.to_string(),
                geometry: geometry.to_string(),
                command: if command.is_empty() {
                    DEFAULT_CMD.to_string()
                } else {
                    command.to_string()
                },
                color: None,
                prompt: None,
            });
        }
        "color" => {
            let (name, value) = split_word(rest);
            if plan.pane(name).is_none() {
                return Err(format!("line {}: unknown pane {}", n, name));
            }
            let re = Regex::new(r"^#[0-9A-Fa-f]{6}$").expect("static regex");
            if !re.is_match(value) {
                return Err(format!("line {}: color #RRGGBB", n));
            }
            if let Some(pane) = plan.pane_mut(name) {
                pane.color = Some(value.to_string());
            }
        }
        "prompt" => {
            let (name, value) = split_word(rest);
            if plan.pane(name).is_none() {
                return Err(format!("line {}: unknown pane {}", n, name));
            }
            if let Some(pane) = plan.pane_mut(name) {
                pane.prompt = Some(value.to_string());
            }
        }
        "setup" | "run" | "run-fail" | "send" => {
            let (name, command) = split_word(rest);
            if plan.pane(name).is_none() {
                return Err(format!(
                    "line {}: unknown pane {} (declare panes first)",
                    n, name
                ));
            }
            if command.is_empty() {
                return Err(format!("line {}: {} needs a command", n, word));
            }
            let kind = match word {
                "setup" => StepKind::Setup,
                "run" => StepKind::Run,
                "run-fail" => StepKind::RunFail,
                _ => StepKind::Send,
            };
            plan.steps.push(Step {
                kind,
                pane: name.to_string(),
                text: command.to_string(),
                line: n,
            });
        }
        "pause" => {
            if !is_number(rest) {
                return Err(format!("line {}: pause <seconds>", n));
            }
            plan.steps.push(Step {
                kind: StepKind::Pause,
                pane: "-".to_string(),
                text: rest.to_string(),
                line: n,
            });
        }
        _ => return Err(format!("line {}: unknown directive: {}", n, word)),
    }
    Ok(())
}

pub fn parse_plan(text: &str) -> Res<Plan> {
    let mut plan = Plan::default();
    let mut buf = String::new();
    let mut start = 0usize;
    let mut lines: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    for (idx, line) in lines.iter().enumerate() {
        let n = idx + 1;
        if buf.is_empty() {
            let trimmed = line.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            buf = (*line).to_string();
            start = n;
        } else {
            buf.push('\n');
            buf.push_str(line);
        }
        if buf.ends_with('\\') {
            continue;
        }
        directive(&mut plan, &buf, start)?;
        buf.clear();
    }
    if !buf.is_empty() {
        return Err("plan ends inside a continuation line".to_string());
    }
    if plan.panes.is_empty() {
        return Err("plan has no pane".to_string());
    }
    Ok(plan)
}

pub fn resolve_geometry(plan: &mut Plan) -> Res<()> {
    let w = plan.width;
    let h = plan.height;
    let half = w / 2;
    let mut area: u64 = 0;
    for pane in &mut plan.panes {
        let resolved = match pane.geometry.as_str() {
            "left" => format!("{}x{}+0+0", half, h),
            "right" => format!("{}x{}+{}+0", w - half, h, half),
            "full" => format!("{}x{}+0+0", w, h),
            other => other.to_string(),
        };
        let (pw, ph, px, py) = parse_geometry(&resolved)
            .ok_or_else(|| format!("pane {}: bad geometry {}", pane.name, pane.geometry))?;
        if px + pw > w || py + ph > h {
            return Err(format!(
                "pane {}: {} leaves the {}x{} frame",
                pane.name, resolved, w, h
            ));
        }
        pane.geometry = resolved;
        area += pw * ph;
    }
    let geometries: Vec<(String, (u64, u64, u64, u64))> = plan
        .panes
        .iter()
        .map(|p| {
            (
                p.name.clone(),
                parse_geometry(&p.geometry).expect("resolved geometry parses"),
            )
        })
        .collect();
    for i in 0..geometries.len() {
        for j in i + 1..geometries.len() {
            if rects_overlap(geometries[i].1, geometries[j].1) {
                return Err(format!(
                    "panes {} and {} overlap",
                    geometries[i].0, geometries[j].0
                ));
            }
        }
    }
    plan.coverage = area;
    Ok(())
}

/// Cell width in pixels for an Xft point size. It is the widest measured under
/// Xvfb (Noto Sans Mono, 0.92 px per point). DejaVu, Liberation and JetBrains
/// Mono are about 0.84, so the check errs towards reporting a wrap.
fn cell_width(font: u64) -> u64 {
    font.saturating_mul(23).div_ceil(25).max(1)
}

/// The column after `text` is printed from column `start`.
fn advance(start: usize, text: &str) -> usize {
    text.chars().fold(start, |col, c| match c {
        '\t' => (col / 8 + 1) * 8,
        _ => col + c.width().unwrap_or(0),
    })
}

/// The directory a command changes to: `None` when it has no `cd`,
/// `Some(None)` when the target cannot be told from the text.
fn cd_target(command: &str) -> Option<Option<String>> {
    command
        .split([';', '&', '|', '\n'])
        .filter_map(|part| {
            let mut words = part.split_whitespace();
            if words.next() != Some("cd") {
                return None;
            }
            let dir = words.next().unwrap_or("~").trim_matches(['"', '\'']);
            let unknown = dir.starts_with('-') || dir.contains(['$', '`']) || dir.contains("..");
            Some((!unknown).then(|| dir.to_string()))
        })
        .last()
}

/// Columns the prompt takes, and whether any of it had to be assumed.
fn prompt_width(prompt: &str, cwd: Option<&str>) -> (usize, bool) {
    let mut cols = 0;
    let mut assumed = false;
    let mut chars = prompt.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            cols = advance(cols, c.encode_utf8(&mut [0; 4]));
            continue;
        }
        let part = match chars.next() {
            Some('$') | Some('\\') => {
                cols += 1;
                continue;
            }
            Some('[') => {
                // Non-printing until `\]`.
                let mut escaped = false;
                for c in chars.by_ref() {
                    if escaped && c == ']' {
                        break;
                    }
                    escaped = c == '\\';
                }
                continue;
            }
            Some('W') => cwd.map(|dir| match dir.trim_end_matches('/') {
                "" => "/",
                path => path.rsplit('/').next().unwrap_or(path),
            }),
            Some('w') => cwd.filter(|dir| dir.starts_with(['/', '~'])),
            _ => None,
        };
        match part {
            Some(text) => cols = advance(cols, text),
            None => {
                cols += UNKNOWN_PROMPT_COLS;
                assumed = true;
            }
        }
    }
    (cols, assumed)
}

/// Every typed on-camera line that is wider than its pane.
fn wrapped_lines(plan: &Plan) -> Vec<String> {
    let cell = cell_width(plan.font_px);
    let mut cwd: HashMap<&str, Option<String>> = HashMap::new();
    let mut found = vec![];
    // The recorder runs every setup step before the first on-camera step.
    let setup = plan.steps.iter().filter(|s| s.kind == StepKind::Setup);
    let on_camera = plan.steps.iter().filter(|s| s.kind != StepKind::Setup);
    for step in setup.chain(on_camera) {
        if step.kind == StepKind::Pause {
            continue;
        }
        let Some(pane) = plan.pane(&step.pane) else {
            continue;
        };
        if step.kind != StepKind::Setup {
            let pane_px = parse_geometry(&pane.geometry).map(|g| g.0).unwrap_or(0);
            let columns = (pane_px.saturating_sub(2 * PANE_BORDER) / cell) as usize;
            let dir = cwd.get(step.pane.as_str()).and_then(|d| d.as_deref());
            let (prompt, assumed) = prompt_width(&pane_prompt(pane), dir);
            for (index, line) in step.text.split('\n').enumerate() {
                // Continuation lines follow PS2, `> `.
                let start = if index == 0 { prompt } else { 2 };
                let width = advance(start, line);
                if width <= columns {
                    continue;
                }
                let mut text = format!(
                    "line {}: pane {}: {} columns, the pane holds {}",
                    step.line + index,
                    step.pane,
                    width,
                    columns
                );
                if index == 0 && assumed {
                    text.push_str(&format!(
                        " ({} columns reserved for an unknown prompt part; `setup {} cd <dir>` names the directory)",
                        UNKNOWN_PROMPT_COLS, step.pane
                    ));
                }
                found.push(text);
            }
        }
        if let Some(dir) = cd_target(&step.text) {
            cwd.insert(&step.pane, dir);
        }
    }
    found
}

pub fn print_check(plan: &Plan, out_dir: &Path, out: &mut dyn Write) -> Res<()> {
    let io = |e: std::io::Error| e.to_string();
    writeln!(
        out,
        "frame {}x{}, font {}px {}",
        plan.width, plan.height, plan.font_px, plan.font_face
    )
    .map_err(io)?;
    for pane in &plan.panes {
        writeln!(
            out,
            "pane {} {} prompt '{}' color {}",
            pane.name,
            pane.geometry,
            pane_prompt(pane),
            pane_color(pane)
        )
        .map_err(io)?;
        writeln!(out, "  shell: {}", pane.command).map_err(io)?;
    }
    writeln!(
        out,
        "coverage: {} of {} px",
        plan.coverage,
        plan.width * plan.height
    )
    .map_err(io)?;
    if plan.coverage != plan.width * plan.height {
        return Err(format!(
            "panes cover {} of {} px; they must tile the frame exactly",
            plan.coverage,
            plan.width * plan.height
        ));
    }
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for step in &plan.steps {
        *counts.entry(step.kind.word()).or_insert(0) += 1;
    }
    let get = |k: &str| counts.get(k).copied().unwrap_or(0);
    let expected_failures = match get("run-fail") {
        0 => String::new(),
        n => format!(", {} run-fail", n),
    };
    writeln!(
        out,
        "steps: {} setup, {} run, {} send, {} pause{}",
        get("setup"),
        get("run"),
        get("send"),
        get("pause"),
        expected_failures
    )
    .map_err(io)?;
    if get("run") + get("run-fail") + get("send") == 0 {
        return Err("plan has no on-camera step".to_string());
    }
    let wrapped = wrapped_lines(plan);
    if !wrapped.is_empty() {
        return Err(format!(
            "typed lines wrap; split them with ' \\' continuations:\n  {}",
            wrapped.join("\n  ")
        ));
    }
    if plan.shared.is_none() {
        for pane in &plan.panes {
            if pane.command == DEFAULT_CMD {
                continue;
            }
            writeln!(
                out,
                "warning: pane {} uses its own shell command; without 'shared' its account must write {}/state",
                pane.name,
                out_dir.display()
            )
            .map_err(io)?;
        }
    }
    Ok(())
}

pub struct ScanParams {
    pub video: String,
    pub out_dir: String,
    pub patterns: Option<String>,
    pub every: Option<String>,
    pub scale: Option<String>,
}

pub fn cmd_video_scan(p: ScanParams) -> Res<i32> {
    match scan_inner(&p) {
        Ok(code) => Ok(code),
        Err(e) => {
            eprintln!("zb video scan: {}", e);
            Ok(3)
        }
    }
}

fn tool_path(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        let executable = candidate
            .metadata()
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false);
        if executable {
            return Some(candidate);
        }
    }
    None
}

fn command_hostname() -> String {
    if let Ok(out) = Command::new("hostname").output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !text.is_empty() {
                return text;
            }
        }
    }
    fs::read_to_string("/etc/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn command_user() -> String {
    match std::env::var("USER") {
        Ok(u) if !u.is_empty() => u,
        _ => {
            let out = Command::new("id").arg("-un").output();
            match out {
                Ok(o) if o.status.success() => {
                    String::from_utf8_lossy(&o.stdout).trim().to_string()
                }
                _ => String::new(),
            }
        }
    }
}

fn scan_patterns(extra: Option<&str>) -> Res<Vec<Regex>> {
    let text = match extra {
        Some(path) => Some(fs::read_to_string(path).map_err(|e| os_error_text(&e))?),
        None => None,
    };
    scan_pattern_list(text.as_deref())
}

fn scan_pattern_list(extra: Option<&str>) -> Res<Vec<Regex>> {
    let mut raw: Vec<String> = vec![
        "/home/[A-Za-z0-9._-]+".to_string(),
        "/root/".to_string(),
        "ses_[A-Za-z0-9]{6,}".to_string(),
        r"(^|[^0-9])100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\.[0-9]+\.[0-9]+".to_string(),
        r"(^|[^0-9])192\.168\.[0-9]+\.[0-9]+".to_string(),
    ];
    let host = command_hostname();
    if host.len() >= 3 {
        raw.push(regex::escape(&host));
    }
    let user = command_user();
    if user.len() >= 3 {
        raw.push(regex::escape(&user));
    }
    if let Some(text) = extra {
        for line in text.split('\n') {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            raw.push(line.to_string());
        }
    }
    raw.iter()
        .map(|p| {
            Regex::new(&format!("(?i){}", p))
                .map_err(|e| format!("invalid regex in the patterns: {}", e))
        })
        .collect()
}

fn scan_lines(text: &str, patterns: &[Regex]) -> Vec<String> {
    let mut found = vec![];
    for (idx, line) in text.split('\n').enumerate() {
        if patterns.iter().any(|re| re.is_match(line)) {
            found.push(format!("{}:{}", idx + 1, line));
        }
    }
    found
}

fn check(source: &str, text: &str, patterns: &[Regex], hits: &mut Vec<String>) {
    for line in scan_lines(text, patterns) {
        let text = format!("{}: {}", source, line);
        println!("{}", text);
        hits.push(text);
    }
}

fn write_hits(out: &Path, hits: &[String]) -> Res<()> {
    let mut body = String::new();
    for hit in hits {
        body.push_str(hit);
        body.push('\n');
    }
    fs::write(out.join("hits.txt"), body).map_err(|e| os_error_text(&e))
}

fn ffprobe_metadata(video: &Path) -> Res<String> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format_tags:stream_tags",
            "-of",
            "default=nw=1",
        ])
        .arg(video)
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "ffprobe not found".to_string()
            } else {
                os_error_text(&e)
            }
        })?;
    if !out.status.success() {
        return Err(format!("ffprobe failed on {}", video.display()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn clear_ocr(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("png") | Some("txt")
            ) {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

fn scan_scale(text: Option<&str>) -> Res<f64> {
    let Some(text) = text else { return Ok(2.0) };
    let scale: f64 = text
        .parse()
        .map_err(|_| "--scale takes a number".to_string())?;
    if !(scale.is_finite() && scale > 0.0) {
        return Err("--scale takes a positive number".to_string());
    }
    Ok(scale)
}

fn scan_filter(every: &str, scale: f64) -> String {
    if scale == 1.0 {
        format!("fps=1/{}", every)
    } else {
        format!("fps=1/{},scale=iw*{}:ih*{}", every, scale, scale)
    }
}

/// What the OCR output in one out-dir was made from: resuming is only safe
/// while the video, the extraction parameters and the OCR mode are unchanged.
fn scan_fingerprint(video: &Path, every: &str, scale: f64) -> String {
    let (len, mtime) = match fs::metadata(video) {
        Ok(md) => (
            md.len(),
            md.modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0),
        ),
        Err(_) => (0, 0),
    };
    format!(
        "v2|{}|{}|{}|{}|{}|psm={}",
        video.display(),
        len,
        mtime,
        every,
        scale,
        OCR_PSM
    )
}

fn tesseract_command(png: &Path, out_base: &Path) -> Command {
    let mut cmd = Command::new("tesseract");
    cmd.arg(png)
        .arg(out_base)
        .args(["--psm", OCR_PSM])
        .env("OMP_THREAD_LIMIT", "1")
        .env("OMP_NUM_THREADS", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

fn scan_inner(p: &ScanParams) -> Res<i32> {
    let video = PathBuf::from(&p.video);
    if !video.is_file() {
        return Err(format!("video not found: {}", p.video));
    }
    if let Some(patterns) = &p.patterns {
        if !Path::new(patterns).is_file() {
            return Err(format!("patterns file not found: {}", patterns));
        }
    }
    let every_text = p.every.clone().unwrap_or_else(|| "2".to_string());
    if !is_number(&every_text) {
        return Err("--every takes seconds".to_string());
    }
    let every: f64 = every_text
        .parse()
        .map_err(|_| "--every takes seconds".to_string())?;
    if !(every.is_finite() && every > 0.0) {
        return Err("--every takes seconds".to_string());
    }
    let scale = scan_scale(p.scale.as_deref())?;
    let out = PathBuf::from(&p.out_dir);
    let ocr = out.join("ocr");
    fs::create_dir_all(&ocr).map_err(|e| os_error_text(&e))?;
    // One scan per out-dir: a second concurrent scan must not clear or race the first.
    let _lock = acquire_file_lock(&out.join(".scan.lock"), "video scan", FILE_LOCK_STALE_SECS)?;
    let fingerprint = scan_fingerprint(&video, &every_text, scale);
    let fingerprint_path = ocr.join(".params");
    let resume = fs::read_to_string(&fingerprint_path)
        .map(|saved| saved == fingerprint)
        .unwrap_or(false);
    if !resume {
        clear_ocr(&ocr);
    }
    fs::write(&fingerprint_path, &fingerprint).map_err(|e| os_error_text(&e))?;
    fs::write(out.join("hits.txt"), "").map_err(|e| os_error_text(&e))?;
    let patterns = scan_patterns(p.patterns.as_deref())?;
    let mut hits: Vec<String> = vec![];
    let name = video
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string();
    check("file name", &name, &patterns, &mut hits);
    let metadata = ffprobe_metadata(&video)?;
    check("metadata", &metadata, &patterns, &mut hits);
    let mut skipped = false;
    if tool_path("tesseract").is_some() {
        let pattern = ocr.join("%04d.png");
        let out_status = Command::new("ffmpeg")
            .args(["-nostdin", "-loglevel", "error", "-y", "-i"])
            .arg(&video)
            .args(["-vf", &scan_filter(&every_text, scale)])
            .arg(&pattern)
            .status()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    "ffmpeg not found".to_string()
                } else {
                    os_error_text(&e)
                }
            })?;
        if !out_status.success() {
            return Err("ffmpeg could not extract OCR frames".to_string());
        }
        let mut pngs: Vec<PathBuf> = fs::read_dir(&ocr)
            .map_err(|e| os_error_text(&e))?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("png"))
            .collect();
        pngs.sort();
        let mut scanned = 0usize;
        let mut resumed = 0usize;
        for png in &pngs {
            let n = png
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            let number: u64 = n
                .parse()
                .map_err(|_| format!("unexpected OCR frame name: {}", n))?;
            let txt = ocr.join(format!("{}.txt", n));
            if txt.is_file() {
                resumed += 1;
            } else {
                // Tesseract writes only on success: a frame is complete when its
                // .txt exists, so an interrupted scan resumes where it stopped.
                let tmp = ocr.join(format!(".tmp-{}", n));
                let tmp_txt = tmp.with_extension("txt");
                let mut last = String::new();
                let mut done = false;
                for attempt in 1..=3 {
                    let status = tesseract_command(png, &tmp).status();
                    match status {
                        Ok(s) if s.success() => {
                            done = true;
                            break;
                        }
                        Ok(s) => last = format!("exit {}", s),
                        Err(e) => last = os_error_text(&e),
                    }
                    let _ = fs::remove_file(&tmp_txt);
                    if attempt < 3 {
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
                if !done {
                    return Err(format!(
                        "tesseract failed on {} after 3 attempts ({})",
                        png.display(),
                        last
                    ));
                }
                fs::rename(&tmp_txt, &txt).map_err(|e| os_error_text(&e))?;
                scanned += 1;
            }
            let t = (number as f64 - 1.0) * every;
            let text = fs::read_to_string(&txt).unwrap_or_default();
            check(
                &format!("frame ~{:.1}s (ocr/{}.txt)", t, n),
                &text,
                &patterns,
                &mut hits,
            );
        }
        println!(
            "OCR: {} frames ({} scanned, {} resumed)",
            pngs.len(),
            scanned,
            resumed
        );
    } else {
        skipped = true;
        println!("OCR: skipped (tesseract not found)");
    }
    write_hits(&out, &hits)?;
    if !hits.is_empty() {
        println!("FAIL: {} hits (hits.txt)", hits.len());
        return Ok(1);
    }
    if skipped {
        println!("INCOMPLETE: no hit in file name or metadata; frame text not scanned");
        return Ok(2);
    }
    println!("PASS: no forbidden string");
    Ok(0)
}

pub struct FillcheckParams {
    pub input: String,
    pub out_dir: String,
    pub samples: Option<String>,
    pub color: Option<String>,
    pub tolerance: Option<String>,
}

pub fn cmd_video_fillcheck(p: FillcheckParams) -> Res<i32> {
    match fillcheck_inner(&p) {
        Ok(code) => Ok(code),
        Err(e) => {
            eprintln!("zb video fillcheck: {}", e);
            Ok(2)
        }
    }
}

fn parse_hex_color(text: &str) -> Option<[u8; 3]> {
    if text.len() != 6 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |i: usize| u8::from_str_radix(&text[i..i + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

fn probe_dimensions(input: &Path) -> Res<(usize, usize)> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
        ])
        .arg(input)
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "ffprobe not found".to_string()
            } else {
                os_error_text(&e)
            }
        })?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let first = text.lines().next().unwrap_or_default();
    let mut parts = first.split(',');
    let w = parts.next().unwrap_or_default().trim();
    let h = parts.next().unwrap_or_default().trim();
    if !out.status.success()
        || w.is_empty()
        || h.is_empty()
        || !w.bytes().all(|b| b.is_ascii_digit())
        || !h.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(format!("cannot read the frame size of {}", input.display()));
    }
    Ok((w.parse().unwrap_or(0), h.parse().unwrap_or(0)))
}

fn probe_duration_text(input: &Path) -> Option<String> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=nw=1:nk=1",
        ])
        .arg(input)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    Some(text)
}

fn extract_frame(input: &Path, from_start: bool, t: f64, png: &Path) -> Res<()> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-loglevel", "error", "-y"]);
    if !from_start {
        cmd.args(["-ss", &format!("{:.2}", t)]);
    }
    cmd.arg("-i").arg(input);
    cmd.args(["-frames:v", "1"]).arg(png);
    let status = cmd.status().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "ffmpeg not found".to_string()
        } else {
            os_error_text(&e)
        }
    })?;
    if !status.success() {
        return Err(format!(
            "ffmpeg could not extract a frame from {}",
            input.display()
        ));
    }
    Ok(())
}

fn decode_rgb24(png: &Path, w: usize, h: usize) -> Res<Vec<u8>> {
    let out = Command::new("ffmpeg")
        .args(["-nostdin", "-loglevel", "error", "-i"])
        .arg(png)
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "ffmpeg not found".to_string()
            } else {
                os_error_text(&e)
            }
        })?;
    if !out.status.success() {
        return Err(format!("ffmpeg could not decode {}", png.display()));
    }
    if out.stdout.len() != w * h * 3 {
        return Err(format!("got {} bytes for {}x{}", out.stdout.len(), w, h));
    }
    Ok(out.stdout)
}

pub fn analyze_frame(data: &[u8], w: usize, h: usize, color: [u8; 3], tol: u8) -> Res<String> {
    if data.len() != w * h * 3 {
        return Err(format!("got {} bytes for {}x{}", data.len(), w, h));
    }
    let tol = tol as i16;
    let mut cols = vec![0usize; w];
    let mut rows = vec![0usize; h];
    for (y, row) in data.chunks_exact(w * 3).enumerate() {
        for (x, pixel) in row.chunks_exact(3).enumerate() {
            if (pixel[0] as i16 - color[0] as i16).abs() <= tol
                && (pixel[1] as i16 - color[1] as i16).abs() <= tol
                && (pixel[2] as i16 - color[2] as i16).abs() <= tol
            {
                cols[x] += 1;
                rows[y] += 1;
            }
        }
    }
    let mut bad: Vec<String> = vec![];
    let bad_cols: Vec<usize> = (0..w).filter(|&x| cols[x] > h / 2).collect();
    let bad_rows: Vec<usize> = (0..h).filter(|&y| rows[y] > w / 2).collect();
    if !bad_cols.is_empty() {
        bad.push(format!(
            "columns {}-{} ({})",
            bad_cols[0],
            bad_cols[bad_cols.len() - 1],
            bad_cols.len()
        ));
    }
    if !bad_rows.is_empty() {
        bad.push(format!(
            "rows {}-{} ({})",
            bad_rows[0],
            bad_rows[bad_rows.len() - 1],
            bad_rows.len()
        ));
    }
    let span = |size: &[usize], start: usize, end: usize| -> usize {
        (start.min(size.len())..end.min(size.len()))
            .map(|i| size[i])
            .sum()
    };
    if span(&cols, 0, 4) > h * 2 {
        bad.push("left edge".to_string());
    }
    if span(&cols, w.saturating_sub(4), w) > h * 2 {
        bad.push("right edge".to_string());
    }
    if span(&rows, 0, 4) > w * 2 {
        bad.push("top edge".to_string());
    }
    if span(&rows, h.saturating_sub(4), h) > w * 2 {
        bad.push("bottom edge".to_string());
    }
    Ok(if bad.is_empty() {
        "ok".to_string()
    } else {
        format!("fail: uncovered {}", bad.join(", "))
    })
}

fn fillcheck_inner(p: &FillcheckParams) -> Res<i32> {
    let samples_text = p.samples.clone().unwrap_or_else(|| "5".to_string());
    let tolerance_text = p.tolerance.clone().unwrap_or_else(|| "6".to_string());
    let color_text = p.color.clone().unwrap_or_else(|| "000000".to_string());
    let color_text = color_text
        .strip_prefix('#')
        .unwrap_or(&color_text)
        .to_string();
    let valid_samples = !samples_text.is_empty()
        && samples_text.bytes().all(|b| b.is_ascii_digit())
        && !samples_text.starts_with('0');
    if !valid_samples
        || tolerance_text.is_empty()
        || !tolerance_text.bytes().all(|b| b.is_ascii_digit())
        || parse_hex_color(&color_text).is_none()
    {
        return Err("bad option value".to_string());
    }
    let mut samples: usize = samples_text.parse().unwrap_or(1);
    let tol: u8 = tolerance_text.parse::<u32>().unwrap_or(6).min(255) as u8;
    let color = parse_hex_color(&color_text).expect("validated");
    let input = PathBuf::from(&p.input);
    if !input.is_file() {
        return Err(format!("input not found: {}", p.input));
    }
    let out = PathBuf::from(&p.out_dir);
    fs::create_dir_all(&out).map_err(|e| os_error_text(&e))?;
    let (w, h) = probe_dimensions(&input)?;
    let dur_text = probe_duration_text(&input);
    let dur = dur_text
        .as_deref()
        .and_then(|t| t.parse::<f64>().ok())
        .unwrap_or(0.0);
    if dur_text.is_none() {
        samples = 1;
    }
    let mut log = fs::File::create(out.join("fillcheck.txt")).map_err(|e| os_error_text(&e))?;
    let mut status = 0;
    for i in 0..samples {
        let t = dur * (i as f64 + 0.5) / samples as f64;
        let png = out.join(format!("fill_{}.png", i));
        extract_frame(&input, dur == 0.0, t, &png)?;
        let data = decode_rgb24(&png, w, h)?;
        let result = analyze_frame(&data, w, h, color, tol)?;
        let line = format!("t={:.2}s {}", t, result);
        println!("{}", line);
        writeln!(log, "{}", line).map_err(|e| os_error_text(&e))?;
        if result != "ok" {
            status = 1;
        }
    }
    if status == 0 {
        println!("PASS: panes cover the frame");
    } else {
        println!("FAIL: uncovered area (fillcheck.txt)");
    }
    Ok(status)
}

pub struct FramesParams {
    pub video: String,
    pub out_dir: String,
    pub sheet: Option<String>,
    pub timestamps: Vec<String>,
}

pub fn cmd_video_frames(p: FramesParams) -> Res<i32> {
    match frames_inner(&p) {
        Ok(code) => Ok(code),
        Err(e) => {
            eprintln!("zb video frames: {}", e);
            Ok(1)
        }
    }
}

fn ffprobe_duration_required(video: &Path) -> Res<(f64, String)> {
    let text = probe_duration_text(video)
        .ok_or_else(|| format!("cannot read the duration of {}", video.display()))?;
    let value: f64 = text
        .parse()
        .map_err(|_| format!("cannot read the duration of {}", video.display()))?;
    Ok((value, text))
}

fn grab(video: &Path, t: &str, png: &Path) -> Res<()> {
    let status = Command::new("ffmpeg")
        .args(["-nostdin", "-loglevel", "error", "-y", "-ss", t, "-i"])
        .arg(video)
        .args(["-frames:v", "1"])
        .arg(png)
        .status()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "ffmpeg not found".to_string()
            } else {
                os_error_text(&e)
            }
        })?;
    if !status.success() {
        return Err(format!("could not extract frame at {}s", t));
    }
    Ok(())
}

fn frames_inner(p: &FramesParams) -> Res<i32> {
    let video = PathBuf::from(&p.video);
    if !video.is_file() {
        return Err(format!("video not found: {}", p.video));
    }
    let sheet_text = p.sheet.clone().unwrap_or_else(|| "6".to_string());
    if sheet_text.is_empty() || !sheet_text.bytes().all(|b| b.is_ascii_digit()) {
        return Err("--sheet takes a whole number".to_string());
    }
    let sheet: usize = sheet_text
        .parse()
        .map_err(|_| "--sheet takes a whole number".to_string())?;
    let out = PathBuf::from(&p.out_dir);
    fs::create_dir_all(&out).map_err(|e| os_error_text(&e))?;
    let (dur, dur_text) = ffprobe_duration_required(&video)?;
    for t in &p.timestamps {
        if !is_number(t) {
            return Err(format!("not a timestamp: {}", t));
        }
        let value: f64 = t.parse().map_err(|_| format!("not a timestamp: {}", t))?;
        if value >= dur {
            return Err(format!("timestamp {} is past the end ({} s)", t, dur_text));
        }
        let png = out.join(format!("f_{}.png", t));
        grab(&video, t, &png)?;
        println!("{}", png.display());
    }
    if sheet > 0 {
        let cols = if sheet < 3 { sheet } else { 3 };
        let rows = sheet.div_ceil(cols);
        let mut sheet_text = String::new();
        for i in 0..sheet {
            let t = dur * (i as f64 + 0.5) / sheet as f64;
            let t_text = format!("{:.2}", t);
            grab(&video, &t_text, &out.join(format!(".sheet_{}.png", i)))?;
            sheet_text.push_str(&format!("{} {}\n", i, t_text));
        }
        fs::write(out.join("sheet.txt"), sheet_text).map_err(|e| os_error_text(&e))?;
        let status = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-y",
                "-start_number",
                "0",
                "-i",
            ])
            .arg(out.join(".sheet_%d.png"))
            .args([
                "-vf",
                &format!("scale=640:-2,tile={}x{}", cols, rows),
                "-frames:v",
                "1",
            ])
            .arg(out.join("sheet.png"))
            .status()
            .map_err(|e| os_error_text(&e))?;
        if !status.success() {
            return Err("contact sheet generation failed".to_string());
        }
        for i in 0..sheet {
            let _ = fs::remove_file(out.join(format!(".sheet_{}.png", i)));
        }
        println!(
            "{} ({} frames, {}x{}; times in sheet.txt)",
            out.join("sheet.png").display(),
            sheet,
            cols,
            rows
        );
    }
    Ok(0)
}

pub struct RecordParams {
    pub plan: String,
    pub out_dir: Option<String>,
    pub check: bool,
    pub dry_run: bool,
    pub display: Option<String>,
    pub pre: Option<String>,
    pub post: Option<String>,
    pub timeout: Option<String>,
    pub max: Option<String>,
    pub tail: Option<String>,
    pub keep: bool,
}

fn now_epoch() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

fn sleep_s(seconds: f64) {
    if seconds > 0.0 {
        std::thread::sleep(Duration::from_secs_f64(seconds));
    }
}

fn parse_num(value: Option<&String>, default: f64, _name: &str) -> Res<f64> {
    match value {
        None => Ok(default),
        Some(v) if is_number(v) => v.parse().map_err(|_| format!("not a number: {}", v)),
        Some(v) => Err(format!("not a number: {}", v)),
    }
}

fn shell_quote(text: &str) -> String {
    if !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._/+-".contains(c))
    {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn writable(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(text) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { libc::access(text.as_ptr(), libc::W_OK) == 0 }
}

fn warn_host_load() {
    let load_text = fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|t| t.split_whitespace().next().map(|s| s.to_string()))
        .unwrap_or_else(|| "0".to_string());
    let load: f64 = load_text.parse().unwrap_or(0.0);
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    if load > cpus as f64 {
        eprintln!(
            "warning: host load {} > {} CPUs; take wall time tracks load, record when load settles",
            load_text, cpus
        );
    }
}

struct Recorder {
    plan: Plan,
    out: PathBuf,
    state: PathBuf,
    run_id: String,
    disp: String,
    keep: bool,
    pre: f64,
    post: f64,
    timeout: u64,
    max_text: String,
    tail: f64,
    log: Option<fs::File>,
    xvfb: Option<Child>,
    panes: Vec<Child>,
    wins: HashMap<String, String>,
    ff: Option<Child>,
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if let Some(mut ff) = self.ff.take() {
            unsafe {
                libc::kill(ff.id() as i32, libc::SIGINT);
            }
            let _ = ff.wait();
        }
        if self.keep {
            return;
        }
        for child in &mut self.panes {
            unsafe {
                libc::kill(child.id() as i32, libc::SIGTERM);
            }
            let _ = child.wait();
        }
        if let Some(mut xvfb) = self.xvfb.take() {
            unsafe {
                libc::kill(xvfb.id() as i32, libc::SIGTERM);
            }
            let _ = xvfb.wait();
        }
    }
}

/// The X server fixes its lock files and sockets under /tmp; they are not
/// configurable.
const X11_ROOT: &str = "/tmp";

fn x11_socket_path(root: &Path, display: u32) -> PathBuf {
    root.join(format!(".X11-unix/X{}", display))
}

fn x11_lock_path(root: &Path, display: u32) -> PathBuf {
    root.join(format!(".X{}-lock", display))
}

/// The PID of the process serving a display. The lock file cannot say: every
/// Xvfb writes it through one temporary name, so starts that race can leave a
/// loser's PID in it.
#[cfg(target_os = "linux")]
fn server_pid(root: &Path, display: u32) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let socket = x11_socket_path(root, display);
    let stream = std::os::unix::net::UnixStream::connect(socket).ok()?;
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let status = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            std::ptr::addr_of_mut!(cred).cast(),
            &mut len,
        )
    };
    (status == 0).then_some(cred.pid as u32)
}

#[cfg(not(target_os = "linux"))]
fn server_pid(root: &Path, display: u32) -> Option<u32> {
    let lock = fs::read_to_string(x11_lock_path(root, display)).ok()?;
    lock.trim().parse().ok()
}

/// Starts Xvfb on the first number from :99 with no lock file and no socket.
/// The start counts only once this child serves the display; if it exits or
/// another process serves it, the next number is tried. `-displayfd` is not
/// used: it skips the lock file and starts at :0.
fn start_xvfb(
    xvfb: impl Fn() -> Command,
    root: &Path,
    screen: &str,
    log: &fs::File,
) -> Res<(Child, u32)> {
    for n in 99..=199u32 {
        let sock = x11_socket_path(root, n);
        let lock = x11_lock_path(root, n);
        if fs::symlink_metadata(&sock).is_ok() || fs::symlink_metadata(&lock).is_ok() {
            continue;
        }
        let mut child = xvfb()
            .arg(format!(":{}", n))
            .args(["-screen", "0", screen, "-nolisten", "tcp"])
            .stdout(log.try_clone().map_err(|e| os_error_text(&e))?)
            .stderr(log.try_clone().map_err(|e| os_error_text(&e))?)
            .spawn()
            .map_err(|e| os_error_text(&e))?;
        let mut server = None;
        let mut exited = false;
        for _ in 0..250 {
            server = server_pid(root, n);
            exited = child.try_wait().map_err(|e| os_error_text(&e))?.is_some();
            if server.is_some() || exited {
                break;
            }
            sleep_s(0.02);
        }
        if server == Some(child.id()) {
            return Ok((child, n));
        }
        // SIGKILL, so a loser cannot remove the winner's lock or socket.
        let _ = child.kill();
        let _ = child.wait();
        if server.is_none() && !exited {
            return Err("Xvfb did not start".to_string());
        }
    }
    Err("Xvfb did not start on any free display in :99-:199".to_string())
}

impl Recorder {
    fn size_text(&self) -> String {
        format!("{}x{}", self.plan.width, self.plan.height)
    }

    fn log(&mut self, text: &str) {
        if let Some(file) = &mut self.log {
            let _ = writeln!(file, "{:.9} {}", now_epoch(), text);
        }
    }

    fn start_display(&mut self) -> Res<()> {
        let log = fs::File::create(self.out.join("xvfb.log")).map_err(|e| os_error_text(&e))?;
        let (child, n) = start_xvfb(
            || Command::new("Xvfb"),
            Path::new(X11_ROOT),
            &format!("{}x24", self.size_text()),
            &log,
        )
        .map_err(|e| format!("{}; see {}/xvfb.log", e, self.out.display()))?;
        self.xvfb = Some(child);
        self.disp = format!(":{}", n);
        Ok(())
    }

    fn write_rc(&self, name: &str, rc: &Path) -> Res<()> {
        use std::os::unix::fs::PermissionsExt;
        let pane = self
            .plan
            .pane(name)
            .ok_or_else(|| format!("unknown pane {}", name))?;
        let prompt = pane_prompt(pane);
        let color = pane_color(pane);
        let hex = color.trim_start_matches('#');
        let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0);
        let (r, g, b) = (channel(0), channel(2), channel(4));
        let escaped = prompt.replace('\'', "'\\''");
        let sentinel = self
            .state
            .join(format!(".zb-{}-{}.prompt", self.run_id, name));
        let body = format!(
            "PS1='\\[\\e[1;38;2;{};{};{}m\\]{}\\[\\e[0m\\]'\nPS2='> '\nHISTFILE=/dev/null\nPROMPT_COMMAND='echo \"$? $(date +%s.%N)\" > \"$ZB_SENTINEL\"'\nZB_SENTINEL={}\n",
            r,
            g,
            b,
            escaped,
            shell_quote(&sentinel.to_string_lossy())
        );
        fs::write(rc, body).map_err(|e| os_error_text(&e))?;
        fs::set_permissions(rc, fs::Permissions::from_mode(0o644))
            .map_err(|e| os_error_text(&e))?;
        Ok(())
    }

    fn sentinel(&self, name: &str) -> String {
        let path = self
            .state
            .join(format!(".zb-{}-{}.prompt", self.run_id, name));
        fs::read_to_string(path)
            .map(|text| text.trim_end_matches('\n').to_string())
            .unwrap_or_default()
    }

    fn find_window(&self, name: &str) -> Res<String> {
        let class = format!("^zbpane-{}$", name);
        for _ in 0..100 {
            let out = Command::new("xdotool")
                .args(["search", "--onlyvisible", "--class", &class])
                .env("DISPLAY", &self.disp)
                .output()
                .map_err(|e| os_error_text(&e))?;
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(first) = text.lines().next() {
                if !first.trim().is_empty() {
                    return Ok(first.trim().to_string());
                }
            }
            sleep_s(0.1);
        }
        Err(format!("pane {}: xterm window did not appear", name))
    }

    fn geometry_of(&self, win: &str) -> Res<String> {
        let out = Command::new("xdotool")
            .args(["getwindowgeometry", "--shell", win])
            .env("DISPLAY", &self.disp)
            .output()
            .map_err(|e| os_error_text(&e))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let (mut x, mut y, mut w, mut h) =
            (String::new(), String::new(), String::new(), String::new());
        for line in text.lines() {
            if let Some((key, value)) = line.split_once('=') {
                match key {
                    "X" => x = value.trim().to_string(),
                    "Y" => y = value.trim().to_string(),
                    "WIDTH" => w = value.trim().to_string(),
                    "HEIGHT" => h = value.trim().to_string(),
                    _ => {}
                }
            }
        }
        Ok(format!("{}x{}+{}+{}", w, h, x, y))
    }

    fn xdotool_status(&self, args: &[&str]) -> Res<()> {
        let status = Command::new("xdotool")
            .args(args)
            .env("DISPLAY", &self.disp)
            .status()
            .map_err(|e| os_error_text(&e))?;
        if !status.success() {
            return Err(format!("xdotool {} failed", args.first().unwrap_or(&"")));
        }
        Ok(())
    }

    fn open_pane(&mut self, name: &str) -> Res<()> {
        let rc = self.state.join(format!(".zb-{}-{}.rc", self.run_id, name));
        self.write_rc(name, &rc)?;
        let command = {
            let pane = self
                .plan
                .pane(name)
                .ok_or_else(|| format!("unknown pane {}", name))?;
            pane.command
                .replace("{rc}", &shell_quote(&rc.to_string_lossy()))
        };
        let class = format!("zbpane-{}", name);
        let font_px = self.plan.font_px.to_string();
        let font_face = self.plan.font_face.clone();
        let child = Command::new("xterm")
            .args([
                "-class",
                &class,
                "-T",
                name,
                "+sb",
                "-bw",
                "0",
                "-b",
                &PANE_BORDER.to_string(),
                "-fa",
                &font_face,
                "-fs",
                &font_px,
                "-bg",
                BG,
                "-fg",
                FG,
                "-geometry",
                "80x24+0+0",
                "-e",
                "sh",
                "-c",
                &command,
            ])
            .env("DISPLAY", &self.disp)
            .spawn()
            .map_err(|e| os_error_text(&e))?;
        self.panes.push(child);
        let win = self.find_window(name)?;
        let expected = self
            .plan
            .pane(name)
            .map(|p| p.geometry.clone())
            .unwrap_or_default();
        let (pw, ph, px, py) = parse_geometry(&expected)
            .ok_or_else(|| format!("pane {}: bad geometry {}", name, expected))?;
        let mut got = String::new();
        for _ in 0..3 {
            self.xdotool_status(&["windowsize", &win, &pw.to_string(), &ph.to_string()])?;
            self.xdotool_status(&["windowmove", &win, &px.to_string(), &py.to_string()])?;
            sleep_s(0.3);
            got = self.geometry_of(&win)?;
            if got == expected {
                break;
            }
        }
        if got != expected {
            return Err(format!(
                "pane {}: geometry {}, wanted {}",
                name, got, expected
            ));
        }
        self.wins.insert(name.to_string(), win);
        for _ in 0..self.timeout * 10 {
            if !self.sentinel(name).is_empty() {
                return Ok(());
            }
            sleep_s(0.1);
        }
        Err(format!(
            "pane {}: shell did not start (prompt sentinel missing)",
            name
        ))
    }

    fn type_text(&mut self, name: &str, text: &str) -> Res<()> {
        let win = self
            .wins
            .get(name)
            .cloned()
            .ok_or_else(|| format!("pane {} is not open", name))?;
        self.xdotool_status(&["windowfocus", "--sync", &win])?;
        self.xdotool_status(&["type", "--clearmodifiers", "--delay", "1", "--", text])
    }

    /// Waits for the next prompt and returns what its sentinel says.
    fn wait_prompt(&self, name: &str, before: &str) -> Res<String> {
        for _ in 0..self.timeout * 10 {
            let now = self.sentinel(name);
            if !now.is_empty() && now != before {
                return Ok(now);
            }
            sleep_s(0.1);
        }
        Err(format!("pane {}: no prompt within {}s", name, self.timeout))
    }

    fn step(&mut self, kind: StepKind, name: &str, text: &str) -> Res<()> {
        let text = text.strip_suffix('\n').unwrap_or(text);
        if kind == StepKind::Pause {
            self.log(&format!("pause {}", text));
            if let Ok(seconds) = text.parse::<f64>() {
                sleep_s(seconds);
            }
            return Ok(());
        }
        let before = self.sentinel(name);
        self.type_text(name, text)?;
        if kind != StepKind::Setup {
            sleep_s(self.pre);
        }
        self.log(&format!("{} {} enter", kind.word(), name));
        self.xdotool_status(&["key", "--clearmodifiers", "Return"])?;
        if kind == StepKind::Send {
            sleep_s(self.post);
        } else {
            let prompt = self.wait_prompt(name, &before)?;
            self.log(&format!("{} {} prompt", kind.word(), name));
            if kind != StepKind::Setup {
                self.check_status(kind, name, text, &prompt)?;
                sleep_s(self.post);
            }
        }
        Ok(())
    }

    /// Stops the take when a command did not end the way the plan says. The
    /// status is the sentinel's first word, written by the pane's shell.
    fn check_status(&mut self, kind: StepKind, name: &str, text: &str, prompt: &str) -> Res<()> {
        let status: u8 = prompt
            .split_whitespace()
            .next()
            .and_then(|word| word.parse().ok())
            .ok_or_else(|| format!("pane {}: no exit status in the prompt sentinel", name))?;
        self.log(&format!("{} {} exit {}", kind.word(), name, status));
        match (kind, status) {
            (StepKind::Run, 1..) => Err(format!(
                "pane {}: `{}` exited {}; take stopped. If the failure is expected, use run-fail",
                name, text, status
            )),
            (StepKind::RunFail, 0) => Err(format!(
                "pane {}: `{}` was expected to fail but exited 0; take stopped",
                name, text
            )),
            _ => Ok(()),
        }
    }

    fn still(&self, name: &str) -> Res<()> {
        let status = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "x11grab",
                "-video_size",
                &self.size_text(),
                "-i",
                &self.disp,
                "-frames:v",
                "1",
            ])
            .arg(self.out.join(name))
            .status()
            .map_err(|e| os_error_text(&e))?;
        if !status.success() {
            return Err(format!("still capture failed: {}", name));
        }
        Ok(())
    }

    fn start_capture(&mut self) -> Res<()> {
        let child = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "x11grab",
                "-draw_mouse",
                "0",
                "-video_size",
                &self.size_text(),
                "-framerate",
                "15",
                "-i",
                &self.disp,
                "-t",
                &self.max_text,
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "18",
                "-threads",
                "2",
                "-pix_fmt",
                "yuv420p",
                "-r",
                "15",
                "-fps_mode",
                "cfr",
                "-movflags",
                "+faststart",
            ])
            .arg(self.out.join("raw.mp4"))
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| os_error_text(&e))?;
        self.ff = Some(child);
        Ok(())
    }
}

pub fn cmd_video_record(p: RecordParams) -> Res<i32> {
    let plan_path = PathBuf::from(&p.plan);
    if !plan_path.is_file() {
        return Err(format!("plan not found: {}", p.plan));
    }
    let pre = parse_num(p.pre.as_ref(), 1.2, "--pre")?;
    let post = parse_num(p.post.as_ref(), 1.5, "--post")?;
    let tail = parse_num(p.tail.as_ref(), 2.0, "--tail")?;
    let max_text = p.max.clone().unwrap_or_else(|| "120".to_string());
    if !is_number(&max_text) {
        return Err(format!("not a number: {}", max_text));
    }
    let timeout: u64 = match &p.timeout {
        None => 60,
        Some(v) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) => v
            .parse()
            .map_err(|_| "--timeout takes whole seconds".to_string())?,
        Some(_) => return Err("--timeout takes whole seconds".to_string()),
    };
    if let Some(display) = &p.display {
        let ok = display
            .strip_prefix(':')
            .map(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()));
        if ok != Some(true) {
            return Err("--display takes :N".to_string());
        }
    }
    let out = match &p.out_dir {
        Some(dir) => PathBuf::from(dir),
        None => plan_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf(),
    };
    let text = fs::read_to_string(&plan_path).map_err(|e| os_error_text(&e))?;
    let mut plan = parse_plan(&text)?;
    resolve_geometry(&mut plan)?;
    if p.check {
        print_check(&plan, &out, &mut std::io::stdout())?;
        warn_host_load();
        println!("plan ok");
        return Ok(0);
    }
    print_check(&plan, &out, &mut std::io::sink())?;
    if !out.is_dir() {
        return Err(format!("output directory not found: {}", out.display()));
    }
    let out = fs::canonicalize(&out).map_err(|e| os_error_text(&e))?;
    let mut missing: Vec<&str> = vec![];
    for tool in ["Xvfb", "xterm", "xdotool", "xsetroot", "ffmpeg", "ffprobe"] {
        if tool_path(tool).is_none() {
            missing.push(tool);
        }
    }
    if !missing.is_empty() {
        return Err(format!("missing tools: {}", missing.join(" ")));
    }
    let run_id = format!("{}-{}", now_epoch() as u64, std::process::id());
    let state = match &plan.shared {
        Some(dir) => {
            let path = PathBuf::from(dir);
            if !path.is_dir() || !writable(&path) {
                return Err(format!("shared directory missing or not writable: {}", dir));
            }
            path
        }
        None => {
            let path = out.join("state");
            fs::create_dir_all(&path).map_err(|e| os_error_text(&e))?;
            path
        }
    };
    let log = if p.dry_run {
        None
    } else {
        Some(fs::File::create(out.join("capture.log")).map_err(|e| os_error_text(&e))?)
    };
    let mut rec = Recorder {
        plan,
        out: out.clone(),
        state,
        run_id,
        disp: String::new(),
        keep: p.keep,
        pre,
        post,
        timeout,
        max_text,
        tail,
        log,
        xvfb: None,
        panes: vec![],
        wins: HashMap::new(),
        ff: None,
    };
    if let Some(display) = &p.display {
        rec.disp = display.clone();
    } else {
        rec.start_display()?;
    }
    let xsetroot = Command::new("xsetroot")
        .args(["-solid", "#000000"])
        .env("DISPLAY", &rec.disp)
        .status()
        .map_err(|e| os_error_text(&e))?;
    if !xsetroot.success() {
        return Err("xsetroot failed".to_string());
    }
    let names: Vec<String> = rec.plan.panes.iter().map(|p| p.name.clone()).collect();
    for name in &names {
        rec.open_pane(name)?;
    }
    rec.xdotool_status(&[
        "mousemove",
        &(rec.plan.width.saturating_sub(1)).to_string(),
        &(rec.plan.height.saturating_sub(1)).to_string(),
    ])?;
    for step in rec.plan.steps.clone() {
        if step.kind == StepKind::Setup {
            rec.step(StepKind::Setup, &step.pane, &step.text)?;
        }
    }
    for name in &names {
        rec.step(StepKind::Setup, name, "clear")?;
    }
    let mut start = 0.0f64;
    if p.dry_run {
        rec.still("still-start.png")?;
    } else {
        rec.start_capture()?;
        rec.log(&format!("capture start display {}", rec.disp));
        start = now_epoch();
        sleep_s(1.0);
    }
    for step in rec.plan.steps.clone() {
        if step.kind == StepKind::Setup {
            continue;
        }
        let mut ff_exited = false;
        if let Some(ff) = rec.ff.as_mut() {
            ff_exited = ff.try_wait().map_err(|e| os_error_text(&e))?.is_some();
        }
        if ff_exited {
            rec.ff = None;
            return Err("capture ended before the steps; raise --max".to_string());
        }
        rec.step(step.kind, &step.pane, &step.text)?;
    }
    sleep_s(rec.tail);
    if p.dry_run {
        rec.still("still-end.png")?;
        println!(
            "dry run done: {}/still-start.png {}/still-end.png",
            rec.out.display(),
            rec.out.display()
        );
        return Ok(0);
    }
    let end = now_epoch();
    rec.log("capture end");
    let dur_text = format!("{:.2}", end - start);
    if let Some(mut ff) = rec.ff.take() {
        unsafe {
            libc::kill(ff.id() as i32, libc::SIGINT);
        }
        let _ = ff.wait();
    }
    let raw = rec.out.join("raw.mp4");
    let final_path = rec.out.join("final.mp4");
    let encoded = Command::new("ffmpeg")
        .args(["-nostdin", "-loglevel", "error", "-y", "-i"])
        .arg(&raw)
        .args([
            "-t",
            &dur_text,
            "-map_metadata",
            "-1",
            "-an",
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-crf",
            "23",
            "-pix_fmt",
            "yuv420p",
            "-r",
            "15",
            "-fps_mode",
            "cfr",
            "-movflags",
            "+faststart",
        ])
        .arg(&final_path)
        .status()
        .map_err(|e| os_error_text(&e))?;
    if !encoded.success() {
        return Err(format!(
            "encode failed: keeping raw capture at {}",
            raw.display()
        ));
    }
    let non_empty = fs::metadata(&final_path)
        .map(|m| m.len() > 0)
        .unwrap_or(false);
    if !non_empty {
        return Err(format!(
            "final verify failed: {} is empty; keeping raw capture at {}",
            final_path.display(),
            raw.display()
        ));
    }
    let probed = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(&final_path)
        .output();
    let dur_ok = match probed {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout).trim().to_string();
            is_number(&text) && text.parse::<f64>().map(|d| d > 0.0).unwrap_or(false)
        }
        _ => false,
    };
    if !dur_ok {
        return Err(format!(
            "final verify failed: ffprobe could not read {}; keeping raw capture at {}",
            final_path.display(),
            raw.display()
        ));
    }
    fs::remove_file(&raw).map_err(|_| format!("removing raw capture failed: {}", raw.display()))?;
    if raw.exists() {
        return Err(format!("removing raw capture failed: {}", raw.display()));
    }
    let logdir = if rec
        .out
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.starts_with("round-"))
        .unwrap_or(false)
    {
        rec.out.parent().unwrap_or(Path::new(".")).to_path_buf()
    } else {
        rec.out.clone()
    };
    let takes = logdir.join("takes.log");
    let count = fs::read_to_string(&takes)
        .map(|text| text.matches('\n').count())
        .unwrap_or(0);
    let take = count + 1;
    let take_line = format!(
        "{} take {} duration {}s raw.mp4 removed\n",
        chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ"),
        take,
        dur_text
    );
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&takes)
        .map_err(|e| os_error_text(&e))?;
    file.write_all(take_line.as_bytes())
        .map_err(|e| os_error_text(&e))?;
    rec.log(&format!(
        "trim 0 {} take {} raw.mp4 removed",
        dur_text, take
    ));
    println!(
        "take {}: {} ({}s); raw.mp4 removed; log {}",
        take,
        final_path.display(),
        dur_text,
        rec.out.join("capture.log").display()
    );
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(text: &str) -> Plan {
        let mut plan = parse_plan(text).expect("plan parses");
        resolve_geometry(&mut plan).expect("geometry resolves");
        plan
    }

    fn check_error(text: &str) -> String {
        print_check(&plan(text), Path::new("/out"), &mut std::io::sink()).expect_err("must fail")
    }

    fn check_passes(text: &str) {
        print_check(&plan(text), Path::new("/out"), &mut std::io::sink()).expect("check passes");
    }

    // 960px pane at 14pt: (960 - 8) / 13 = 73 columns. The prompt `$ ` takes 2.
    const HALF: &str = "pane a left\npane b right\nprompt a $ \n";

    #[test]
    fn check_reports_a_typed_line_wider_than_its_pane() {
        check_passes(&format!("{}run a {}\n", HALF, "x".repeat(71)));
        let err = check_error(&format!("{}run a {}\n", HALF, "x".repeat(72)));
        assert_eq!(
            err,
            "typed lines wrap; split them with ' \\' continuations:\n  line 4: pane a: 74 columns, the pane holds 73"
        );
    }

    #[test]
    fn check_width_follows_font_size_and_pane_width() {
        let text = format!("run a {}\n", "x".repeat(72));
        check_passes(&format!("font 12 monospace\n{}{}", HALF, text));
        check_passes(&format!("pane a full\nprompt a $ \n{}", text));
        check_passes(&format!("size 2400x1080\n{}{}", HALF, text));
    }

    #[test]
    fn check_counts_display_columns_not_bytes_or_chars() {
        // Two columns for each CJK character, one for each accented letter.
        check_passes(&format!("{}run a {}\n", HALF, "é".repeat(71)));
        check_passes(&format!("{}run a x{}\n", HALF, "漢".repeat(35)));
        assert!(check_error(&format!("{}run a {}\n", HALF, "漢".repeat(36))).contains("74 columns"));
        assert!(
            check_error(&format!("{}run a {}\tx\n", HALF, "x".repeat(70))).contains("81 columns")
        );
    }

    #[test]
    fn check_measures_each_continuation_line_after_the_secondary_prompt() {
        let first = "x".repeat(69);
        check_passes(&format!("{}run a {} \\\n{}\n", HALF, first, "y".repeat(71)));
        assert!(
            check_error(&format!("{}run a {} \\\n{}\n", HALF, first, "y".repeat(72)))
                .contains("line 5: pane a: 74 columns")
        );
    }

    #[test]
    fn check_covers_send_and_run_fail_but_not_setup() {
        let long = "x".repeat(72);
        check_passes(&format!("{}setup a {}\nrun a ls\n", HALF, long));
        assert!(check_error(&format!("{}send a {}\n", HALF, long)).contains("74 columns"));
        assert!(check_error(&format!("{}run-fail a {}\n", HALF, long)).contains("74 columns"));
    }

    #[test]
    fn check_counts_the_directory_in_the_default_prompt() {
        // `a@lab:lab$ ` is 11 columns; an unknown directory reserves 16.
        let pane = "pane a left\npane b right\n";
        let line = "x".repeat(62);
        check_passes(&format!("{}setup a cd /srv/lab\nrun a {}\n", pane, line));
        assert!(check_error(&format!("{}run a {}\n", pane, line)).contains("86 columns"));
        assert!(check_error(&format!(
            "{}setup a cd /srv/lab\nrun a cd /srv/longer-name\nrun a {}\n",
            pane, line
        ))
        .contains("line 5: pane a: 81 columns"));
    }

    #[test]
    fn plan_accepts_run_fail_as_an_on_camera_step() {
        let p = plan("pane a full\nrun-fail a cat /root/flag\n");
        assert_eq!(p.steps[0].kind, StepKind::RunFail);
        check_passes("pane a full\nrun-fail a false\n");
    }

    #[test]
    fn plan_defaults_and_directives() {
        let p = plan("pane attacker left\nrun attacker echo hi\n");
        assert_eq!(p.width, 1920);
        assert_eq!(p.height, 1080);
        assert_eq!(p.font_px, 14);
        assert_eq!(p.font_face, "monospace");
        assert_eq!(p.panes.len(), 1);
        assert_eq!(p.panes[0].geometry, "960x1080+0+0");
        assert_eq!(p.panes[0].command, DEFAULT_CMD);
        assert_eq!(p.steps.len(), 1);
        assert_eq!(p.steps[0].kind, StepKind::Run);
        assert_eq!(p.steps[0].pane, "attacker");
        assert_eq!(p.steps[0].text, "echo hi");
        assert_eq!(p.coverage, 960 * 1080);
    }

    #[test]
    fn plan_size_font_shared_color_prompt() {
        let p = plan(
            "size 800x600\nfont 12 DejaVu Sans Mono\nshared /srv/lab\npane attacker full\ncolor attacker #112233\nprompt attacker lab$ \n",
        );
        assert_eq!(p.width, 800);
        assert_eq!(p.height, 600);
        assert_eq!(p.font_px, 12);
        assert_eq!(p.font_face, "DejaVu Sans Mono");
        assert_eq!(p.shared.as_deref(), Some("/srv/lab"));
        assert_eq!(p.panes[0].geometry, "800x600+0+0");
        assert_eq!(p.panes[0].color.as_deref(), Some("#112233"));
        assert_eq!(p.panes[0].prompt.as_deref(), Some("lab$ "));
    }

    #[test]
    fn xvfb_start_skips_taken_numbers_and_leaves_a_lost_race_to_the_winner() {
        // A stand-in for /tmp, relative to keep the socket paths short. :99 has
        // a socket and :100 a lock file. On :101 another process serves while
        // the lock names the fake, which stays alive. On :102 the fake serves
        // while the lock names another process.
        let root = Path::new("../../target/zb-tests").join(format!("xvfb-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join(".X11-unix")).unwrap();
        fs::write(root.join(".X11-unix/X99"), "desktop").unwrap();
        fs::write(root.join(".X100-lock"), "1\n").unwrap();
        let script = root.join("xvfb.py");
        fs::write(
            &script,
            r#"import os, socket, sys, time
root = os.path.dirname(sys.argv[0])
n = sys.argv[1][1:]
with open(f"{root}/calls", "a") as calls:
    calls.write(f":{n}\n")
with open(f"{root}/.X{n}-lock", "w") as lock:
    lock.write(f"{os.getpid() if n == '101' else 1}\n")
if n == "101" and os.fork() != 0:
    time.sleep(30)
server = socket.socket(socket.AF_UNIX)
server.bind(f"{root}/.X11-unix/X{n}")
server.listen()
time.sleep(2)
"#,
        )
        .unwrap();
        let log = fs::File::create(root.join("xvfb.log")).unwrap();
        let fake = || {
            let mut command = Command::new("python3");
            command.arg("-I").arg(&script);
            command
        };

        let (mut child, n) = start_xvfb(fake, &root, "64x64x24", &log).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();

        assert_eq!(n, 102);
        assert_eq!(
            fs::read_to_string(root.join("calls")).unwrap(),
            ":101\n:102\n"
        );
        assert_eq!(
            fs::read_to_string(root.join(".X11-unix/X99")).unwrap(),
            "desktop"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn plan_continuation_keeps_newline() {
        let p = plan("pane attacker full\nrun attacker echo one \\\n two\n");
        assert_eq!(p.steps[0].text, "echo one \\\n two");
    }

    #[test]
    fn plan_skips_comments_and_blank_lines() {
        let p = plan("# header\n\n   \n  # indented comment\npane attacker full\n");
        assert_eq!(p.panes.len(), 1);
        assert_eq!(p.steps.len(), 0);
    }

    #[test]
    fn plan_default_command_only_when_omitted() {
        let p = plan("pane attacker full sudo -n -u attacker bash --rcfile {rc} -i\n");
        assert_eq!(
            p.panes[0].command,
            "sudo -n -u attacker bash --rcfile {rc} -i"
        );
    }

    #[test]
    fn plan_rejects_bad_input() {
        let err = |text: &str| parse_plan(text).expect_err("must fail");
        assert!(err("").contains("plan has no pane"));
        assert!(err("pane attacker full\nbogus x\n").contains("unknown directive: bogus"));
        assert!(err("pane attacker full\npane attacker left\n").contains("declared twice"));
        assert!(err("pane Attacker full\n").contains("pane name"));
        assert!(err("pane attacker\n").contains("needs a geometry"));
        assert!(err("run attacker echo hi\npane attacker full\n").contains("declare panes first"));
        assert!(err("pane attacker full\npause soon\n").contains("pause <seconds>"));
        assert!(err("pane attacker full\nrun attacker\n").contains("needs a command"));
        assert!(err("pane attacker full\ncolor victim #ffffff\n").contains("unknown pane"));
        assert!(err("pane attacker full\ncolor attacker red\n").contains("color #RRGGBB"));
        assert!(err("pane attacker full\nrun attacker echo \\\n").contains("continuation"));
        assert!(err("shared relative/path\npane attacker full\n").contains("absolute path"));
    }

    #[test]
    fn geometry_left_right_full_and_explicit() {
        let p = plan("pane a left\npane b right\n");
        assert_eq!(p.panes[0].geometry, "960x1080+0+0");
        assert_eq!(p.panes[1].geometry, "960x1080+960+0");
        assert_eq!(p.coverage, 1920 * 1080);
        let p = plan("size 100x50\npane a full\n");
        assert_eq!(p.panes[0].geometry, "100x50+0+0");
        let p = plan("size 100x50\npane a 40x20+10+10\n");
        assert_eq!(p.panes[0].geometry, "40x20+10+10");
    }

    #[test]
    fn geometry_rejects_overlap_and_escape() {
        let mut p = parse_plan("pane a left\npane b left\n").expect("parses");
        assert!(resolve_geometry(&mut p)
            .expect_err("overlap")
            .contains("panes a and b overlap"));
        let mut p = parse_plan("size 100x50\npane a 60x50+50+0\n").expect("parses");
        assert!(resolve_geometry(&mut p)
            .expect_err("escape")
            .contains("leaves the 100x50 frame"));
        let mut p = parse_plan("pane a nope\n").expect("parses");
        assert!(resolve_geometry(&mut p)
            .expect_err("bad")
            .contains("bad geometry nope"));
    }

    #[test]
    fn check_output_matches_the_shell_format() {
        let p = plan("pane attacker left\npane victim right\nrun attacker echo hi\npause 1\n");
        let mut out: Vec<u8> = vec![];
        print_check(&p, Path::new("/tmp/x"), &mut out).expect("check passes");
        let text = String::from_utf8(out).expect("utf8");
        assert_eq!(
            text,
            "frame 1920x1080, font 14px monospace\npane attacker 960x1080+0+0 prompt 'attacker@lab:\\W$ ' color #f7768e\n  shell: bash --noprofile --rcfile {rc} -i\npane victim 960x1080+960+0 prompt 'victim@lab:\\W$ ' color #9ece6a\n  shell: bash --noprofile --rcfile {rc} -i\ncoverage: 2073600 of 2073600 px\nsteps: 0 setup, 1 run, 0 send, 1 pause\n"
        );
    }

    #[test]
    fn check_rejects_gap_no_camera_step_and_warns_shared() {
        let p = plan("pane attacker 100x100+0+0\nrun attacker echo hi\n");
        let mut out: Vec<u8> = vec![];
        assert!(print_check(&p, Path::new("/tmp/x"), &mut out)
            .expect_err("gap")
            .contains("must tile the frame exactly"));
        let p = plan("pane attacker full\n");
        let mut out: Vec<u8> = vec![];
        assert!(print_check(&p, Path::new("/tmp/x"), &mut out)
            .expect_err("no camera")
            .contains("no on-camera step"));
        let p = plan("pane attacker full bash -i\nrun attacker echo hi\n");
        let mut out: Vec<u8> = vec![];
        print_check(&p, Path::new("/out"), &mut out).expect("warns");
        let text = String::from_utf8(out).expect("utf8");
        assert!(text.contains(
            "warning: pane attacker uses its own shell command; without 'shared' its account must write /out/state"
        ));
    }

    #[test]
    fn numbers_follow_the_shell_regex() {
        for ok in ["0", "1", "1.5", "60", "007"] {
            assert!(is_number(ok), "{}", ok);
        }
        for bad in ["", ".5", "1.", "-1", "1e3", "1.2.3", "a"] {
            assert!(!is_number(bad), "{}", bad);
        }
    }

    #[test]
    fn shell_quote_leaves_safe_paths_plain() {
        assert_eq!(shell_quote("/a/b-c_d.rc"), "/a/b-c_d.rc");
        assert_eq!(shell_quote("/a b/c.rc"), "'/a b/c.rc'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
    }

    #[test]
    fn scan_matches_per_line_case_insensitively() {
        let patterns = vec![
            Regex::new("(?i)/home/[a-z]+").unwrap(),
            Regex::new("(?i)secret").unwrap(),
        ];
        let hits = scan_lines("ok\n/home/Alice here\nSECRET and secret\n", &patterns);
        assert_eq!(
            hits,
            vec![
                "2:/home/Alice here".to_string(),
                "3:SECRET and secret".to_string()
            ]
        );
    }

    #[test]
    fn scan_patterns_include_builtins_and_extra_text() {
        let patterns =
            scan_pattern_list(Some("LANE-NAME\n# comment\n\nextra\n")).expect("patterns build");
        let expected = 5
            + usize::from(command_hostname().len() >= 3)
            + usize::from(command_user().len() >= 3)
            + 2;
        assert_eq!(
            patterns.len(),
            expected,
            "built-ins plus two extra patterns"
        );
        for sample in [
            "/home/fazuh/x",
            "ses_abcdef12",
            "100.64.1.2",
            "192.168.1.2",
            "LANE-NAME",
            "extra",
        ] {
            assert_eq!(scan_lines(sample, &patterns).len(), 1, "{}", sample);
        }
        assert!(scan_lines("# comment", &patterns).is_empty());
        assert!(
            scan_pattern_list(Some("(")).is_err(),
            "an invalid regex must fail"
        );
    }

    #[test]
    fn analyze_frame_reports_uncovered_parts() {
        let (w, h) = (8usize, 6usize);
        let white = vec![255u8; w * h * 3];
        assert_eq!(analyze_frame(&white, w, h, [0, 0, 0], 6).expect("ok"), "ok");
        let mut one_black_col = white.clone();
        for y in 0..h {
            let p = (y * w + 2) * 3;
            one_black_col[p] = 0;
            one_black_col[p + 1] = 0;
            one_black_col[p + 2] = 0;
        }
        assert_eq!(
            analyze_frame(&one_black_col, w, h, [0, 0, 0], 6).expect("ok"),
            "fail: uncovered columns 2-2 (1)"
        );
        let mut black_left = white.clone();
        for y in 0..h {
            for x in 0..4usize {
                let p = (y * w + x) * 3;
                black_left[p] = 0;
                black_left[p + 1] = 0;
                black_left[p + 2] = 0;
            }
        }
        assert_eq!(
            analyze_frame(&black_left, w, h, [0, 0, 0], 6).expect("ok"),
            "fail: uncovered columns 0-3 (4), left edge"
        );
        let all_black = vec![0u8; w * h * 3];
        let text = analyze_frame(&all_black, w, h, [0, 0, 0], 6).expect("ok");
        assert!(text.starts_with("fail: uncovered columns 0-7 (8), rows 0-5 (6)"));
        assert!(text.contains("left edge"));
        assert!(text.contains("bottom edge"));
        assert!(analyze_frame(&[0u8; 5], w, h, [0, 0, 0], 6)
            .expect_err("length")
            .contains("got 5 bytes for 8x6"));
    }

    #[test]
    fn hex_color_parsing() {
        assert_eq!(parse_hex_color("000000"), Some([0, 0, 0]));
        assert_eq!(parse_hex_color("fF8001"), Some([255, 128, 1]));
        assert_eq!(parse_hex_color("fff"), None);
        assert_eq!(parse_hex_color("gggggg"), None);
    }

    #[test]
    fn geometry_parsing() {
        assert_eq!(parse_geometry("10x20+3+4"), Some((10, 20, 3, 4)));
        assert_eq!(parse_geometry("10x20+3"), None);
        assert_eq!(parse_geometry("ax20+3+4"), None);
        assert_eq!(parse_geometry("10x20-3+4"), None);
    }
}

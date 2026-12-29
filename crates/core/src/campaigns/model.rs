use std::collections::BTreeMap;

use serde_json::json;
use serde_json::Map;
use serde_json::Value;

use crate::severity::LEVELS;
use crate::util::parse_ts;

pub const BUDGET_TIME: &str = "time_seconds";
pub const BUDGET_TOKENS: &str = "tokens";
pub const BUDGET_FINDINGS: &str = "findings";
pub const BUDGET_SUBAGENTS: &str = "subagents";

pub const FLEET_BUDGETS: &[&str] = &[BUDGET_TIME, BUDGET_TOKENS, BUDGET_FINDINGS];
pub const MACHINE_BUDGETS: &[&str] = &[
    BUDGET_TIME,
    BUDGET_TOKENS,
    BUDGET_FINDINGS,
    BUDGET_SUBAGENTS,
];
pub const STOP_BUDGETS: &[&str] = &[BUDGET_TIME, BUDGET_TOKENS, BUDGET_FINDINGS];

pub const DEFAULT_WARN_GRACE_PERCENT: i64 = 120;
pub const DEFAULT_WARN_GRACE_SECONDS: i64 = 300;
pub const DEFAULT_COUNTS_FROM: &str = "poc_verified";
pub const DEFAULT_PERMISSION_TIMEOUT_MINUTES: i64 = 30;
pub const PLUGIN_API: i64 = 1;
pub const SLOT_TTL_SECONDS: i64 = 90;
pub const MACHINE_OFFLINE_SECONDS: i64 = 120;
pub const COORDINATOR_UNHEALTHY_SECONDS: i64 = 600;

pub const STOP_MODES: &[&str] = &["warn", "soft", "force"];
pub const MODEL_ERROR_REASONS: &[&str] = &["model", "quota"];
pub const WARNING_KINDS: &[&str] = &["woken_without_work", "gave_up"];
pub const FINDING_PROGRESSION: &[&str] = &[
    "provisional",
    "poc",
    "poc_verified",
    "verified",
    "draft",
    "reportable",
    "submitted",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CampaignError {
    Invalid(String),
    Conflict(String),
    NotFound(String),
    UnsupportedApi(String),
    Internal(String),
}

pub type CampaignResult<T> = Result<T, CampaignError>;

impl std::fmt::Display for CampaignError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CampaignError::Invalid(message)
            | CampaignError::Conflict(message)
            | CampaignError::NotFound(message)
            | CampaignError::UnsupportedApi(message)
            | CampaignError::Internal(message) => write!(f, "{message}"),
        }
    }
}

pub fn invalid(msg: impl Into<String>) -> CampaignError {
    CampaignError::Invalid(msg.into())
}

pub fn conflict(msg: impl Into<String>) -> CampaignError {
    CampaignError::Conflict(msg.into())
}

pub fn not_found(msg: impl Into<String>) -> CampaignError {
    CampaignError::NotFound(msg.into())
}

pub fn internal(msg: impl Into<String>) -> CampaignError {
    CampaignError::Internal(msg.into())
}

pub(super) fn db_err(context: &str, e: rusqlite::Error) -> CampaignError {
    internal(format!("{context}: {e}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mode {
    Warn,
    Soft,
    Force,
}

impl Mode {
    pub fn parse(text: &str) -> Option<Mode> {
        match text {
            "warn" => Some(Mode::Warn),
            "soft" => Some(Mode::Soft),
            "force" => Some(Mode::Force),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Warn => "warn",
            Mode::Soft => "soft",
            Mode::Force => "force",
        }
    }

    pub fn default_for(budget: &str) -> Option<Mode> {
        match budget {
            BUDGET_FINDINGS => Some(Mode::Soft),
            BUDGET_TIME | BUDGET_TOKENS => Some(Mode::Warn),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StopScope {
    Fleet,
    Machine,
}

impl StopScope {
    pub fn as_str(self) -> &'static str {
        match self {
            StopScope::Fleet => "fleet",
            StopScope::Machine => "machine",
        }
    }

    pub fn parse(text: &str) -> Option<StopScope> {
        match text {
            "fleet" => Some(StopScope::Fleet),
            "machine" => Some(StopScope::Machine),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StopCause {
    Admin,
    Budget,
}

impl StopCause {
    pub fn as_str(self) -> &'static str {
        match self {
            StopCause::Admin => "admin",
            StopCause::Budget => "budget",
        }
    }

    pub fn parse(text: &str) -> Option<StopCause> {
        match text {
            "admin" => Some(StopCause::Admin),
            "budget" => Some(StopCause::Budget),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef {
    pub provider_id: String,
    pub id: String,
    pub variant: Option<String>,
}

impl ModelRef {
    pub fn parse(value: &Value) -> CampaignResult<Self> {
        let Some(obj) = value.as_object() else {
            return Err(invalid("model must be an object"));
        };
        for key in obj.keys() {
            if !matches!(key.as_str(), "providerID" | "id" | "variant") {
                return Err(invalid(format!("unknown field in model: {key}")));
            }
        }
        let provider_id = model_text(obj, "providerID")?;
        let id = model_text(obj, "id")?;
        let variant = match obj.get("variant") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => {
                let text = text.trim();
                super::requests::check_len("model variant", text, super::requests::ID_LIMIT)?;
                if text.is_empty() {
                    None
                } else {
                    Some(text.to_string())
                }
            }
            Some(_) => return Err(invalid("model variant must be a string")),
        };
        Ok(ModelRef {
            provider_id,
            id,
            variant,
        })
    }

    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("providerID".to_string(), json!(self.provider_id));
        map.insert("id".to_string(), json!(self.id));
        if let Some(variant) = &self.variant {
            map.insert("variant".to_string(), json!(variant));
        }
        Value::Object(map)
    }
}

fn model_text(obj: &Map<String, Value>, key: &str) -> CampaignResult<String> {
    let text = obj
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("model {key} is required")))?;
    let text = text.trim();
    super::requests::check_len(&format!("model {key}"), text, super::requests::ID_LIMIT)?;
    if text.is_empty() {
        return Err(invalid(format!("model {key} must not be empty")));
    }
    Ok(text.to_string())
}

#[derive(Debug, Clone, PartialEq)]
pub struct BudgetSpec {
    pub limit: i64,
    pub mode: Option<Mode>,
    pub min_severity: Option<String>,
    pub min_price_usd: Option<f64>,
    pub counts_from: Option<String>,
}

impl BudgetSpec {
    fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("limit".to_string(), json!(self.limit));
        if let Some(mode) = self.mode {
            map.insert("mode".to_string(), json!(mode.as_str()));
        }
        if let Some(min_severity) = &self.min_severity {
            map.insert("min_severity".to_string(), json!(min_severity));
        }
        if let Some(min_price) = self.min_price_usd {
            map.insert(
                "min_price_usd".to_string(),
                if min_price.fract() == 0.0 {
                    json!(min_price as i64)
                } else {
                    json!(min_price)
                },
            );
        }
        if let Some(counts_from) = &self.counts_from {
            map.insert("counts_from".to_string(), json!(counts_from));
        }
        Value::Object(map)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BudgetSettings {
    pub fleet: BTreeMap<String, BudgetSpec>,
    pub machines: BTreeMap<String, BTreeMap<String, BudgetSpec>>,
    pub warn_grace_percent: i64,
    pub warn_grace_seconds: i64,
}

impl Default for BudgetSettings {
    fn default() -> Self {
        BudgetSettings {
            fleet: BTreeMap::new(),
            machines: BTreeMap::new(),
            warn_grace_percent: DEFAULT_WARN_GRACE_PERCENT,
            warn_grace_seconds: DEFAULT_WARN_GRACE_SECONDS,
        }
    }
}

fn severity_filter_valid(level: &str) -> bool {
    let lower = level.trim().to_ascii_lowercase();
    lower == "info" || LEVELS.iter().any(|l| *l == lower)
}

fn canonical_severity_filter(level: &str) -> String {
    let lower = level.trim().to_ascii_lowercase();
    if lower == "info" {
        "informational".to_string()
    } else {
        lower
    }
}

fn parse_budget_spec(budget: &str, value: &Value) -> CampaignResult<BudgetSpec> {
    let Some(obj) = value.as_object() else {
        return Err(invalid(format!("budget {budget} must be an object")));
    };
    for key in obj.keys() {
        let allowed = matches!(
            key.as_str(),
            "limit" | "mode" | "min_severity" | "min_price_usd" | "counts_from"
        );
        if !allowed {
            return Err(invalid(format!("unknown field in budget {budget}: {key}")));
        }
    }
    let limit = obj
        .get("limit")
        .and_then(Value::as_i64)
        .filter(|n| *n > 0)
        .ok_or_else(|| invalid(format!("budget {budget}: limit must be a positive integer")))?;

    let mode = match obj.get("mode") {
        None | Some(Value::Null) if budget == BUDGET_SUBAGENTS => None,
        None | Some(Value::Null) => Mode::default_for(budget),
        Some(Value::String(text)) if budget == BUDGET_SUBAGENTS => {
            return Err(invalid("budget subagents has no mode"));
        }
        Some(Value::String(text)) => Some(
            Mode::parse(text)
                .ok_or_else(|| invalid(format!("budget {budget}: invalid mode: {text}")))?,
        ),
        Some(_) if budget == BUDGET_SUBAGENTS => {
            return Err(invalid("budget subagents has no mode"));
        }
        Some(_) => return Err(invalid(format!("budget {budget}: mode must be a string"))),
    };

    let min_severity = match obj.get("min_severity") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if severity_filter_valid(text) => {
            Some(canonical_severity_filter(text))
        }
        Some(_) => return Err(invalid(format!("budget {budget}: invalid min_severity"))),
    };
    let min_price_usd = match obj.get("min_price_usd") {
        None | Some(Value::Null) => None,
        Some(Value::Number(number)) => {
            let amount = number
                .as_f64()
                .filter(|n| n.is_finite() && *n >= 0.0)
                .ok_or_else(|| invalid(format!("budget {budget}: invalid min_price_usd")))?;
            Some(amount)
        }
        Some(_) => {
            return Err(invalid(format!(
                "budget {budget}: min_price_usd must be a number"
            )))
        }
    };
    let counts_from = match obj.get("counts_from") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if crate::store::FINDING_STATES.contains(&text.as_str()) => {
            Some(text.clone())
        }
        Some(_) => return Err(invalid(format!("budget {budget}: invalid counts_from"))),
    };

    if budget != BUDGET_FINDINGS
        && (obj.contains_key("min_severity")
            || obj.contains_key("min_price_usd")
            || obj.contains_key("counts_from"))
    {
        return Err(invalid(format!(
            "budget {budget}: findings filters are only valid on findings"
        )));
    }
    if min_severity.is_some() && min_price_usd.is_some() {
        return Err(invalid(
            "budget findings: choose min_severity or min_price_usd, not both",
        ));
    }

    Ok(BudgetSpec {
        limit,
        mode,
        min_severity,
        min_price_usd,
        counts_from,
    })
}

fn parse_budget_map(
    value: &Value,
    label: &str,
    allowed: &[&str],
) -> CampaignResult<BTreeMap<String, BudgetSpec>> {
    let Some(obj) = value.as_object() else {
        return Err(invalid(format!("{label} must be an object")));
    };
    let mut out = BTreeMap::new();
    for (budget, spec_value) in obj {
        if !allowed.contains(&budget.as_str()) {
            return Err(invalid(format!("{label}: unknown budget: {budget}")));
        }
        out.insert(budget.clone(), parse_budget_spec(budget, spec_value)?);
    }
    Ok(out)
}

impl BudgetSettings {
    pub fn from_json(value: &Value) -> CampaignResult<Self> {
        let Some(obj) = value.as_object() else {
            return Err(invalid("budgets must be a JSON object"));
        };
        for key in obj.keys() {
            if !matches!(key.as_str(), "fleet" | "machines" | "warn_grace") {
                return Err(invalid(format!("unknown budget setting: {key}")));
            }
        }
        let fleet = match obj.get("fleet") {
            None | Some(Value::Null) => BTreeMap::new(),
            Some(value) => {
                if value
                    .as_object()
                    .is_some_and(|map| map.contains_key(BUDGET_SUBAGENTS))
                {
                    return Err(invalid(
                        "fleet subagents budget is not supported; set it per machine",
                    ));
                }
                parse_budget_map(value, "fleet", FLEET_BUDGETS)?
            }
        };
        let mut machines = BTreeMap::new();
        match obj.get("machines") {
            None | Some(Value::Null) => {}
            Some(Value::Object(entries)) => {
                for (machine, budgets) in entries {
                    if machine.trim().is_empty() {
                        return Err(invalid("machine budget name must not be empty"));
                    }
                    machines.insert(
                        machine.clone(),
                        parse_budget_map(budgets, &format!("machines.{machine}"), MACHINE_BUDGETS)?,
                    );
                }
            }
            Some(_) => return Err(invalid("machines must be an object")),
        }
        let mut warn_grace_percent = DEFAULT_WARN_GRACE_PERCENT;
        let mut warn_grace_seconds = DEFAULT_WARN_GRACE_SECONDS;
        if let Some(grace) = obj.get("warn_grace") {
            let Some(grace_obj) = grace.as_object() else {
                return Err(invalid("warn_grace must be an object"));
            };
            for key in grace_obj.keys() {
                if !matches!(key.as_str(), "percent" | "seconds") {
                    return Err(invalid(format!("unknown warn_grace field: {key}")));
                }
            }
            if let Some(percent) = grace_obj.get("percent") {
                let value = percent
                    .as_i64()
                    .filter(|n| *n >= 100)
                    .ok_or_else(|| invalid("warn_grace.percent must be an integer >= 100"))?;
                warn_grace_percent = value;
            }
            if let Some(seconds) = grace_obj.get("seconds") {
                let value = seconds
                    .as_i64()
                    .filter(|n| *n >= 0)
                    .ok_or_else(|| invalid("warn_grace.seconds must be a non-negative integer"))?;
                warn_grace_seconds = value;
            }
        }
        Ok(BudgetSettings {
            fleet,
            machines,
            warn_grace_percent,
            warn_grace_seconds,
        })
    }

    pub fn to_json(&self) -> Value {
        let mut fleet = Map::new();
        for budget in FLEET_BUDGETS {
            if let Some(spec) = self.fleet.get(*budget) {
                fleet.insert(budget.to_string(), spec.to_json());
            }
        }
        let mut machines = Map::new();
        for (machine, budgets) in &self.machines {
            let mut map = Map::new();
            for budget in MACHINE_BUDGETS {
                if let Some(spec) = budgets.get(*budget) {
                    map.insert(budget.to_string(), spec.to_json());
                }
            }
            machines.insert(machine.clone(), Value::Object(map));
        }
        json!({
            "fleet": Value::Object(fleet),
            "machines": Value::Object(machines),
            "warn_grace": {
                "percent": self.warn_grace_percent,
                "seconds": self.warn_grace_seconds,
            },
        })
    }

    pub fn spec(&self, scope: StopScope, machine: &str, budget: &str) -> Option<&BudgetSpec> {
        match scope {
            StopScope::Fleet => self.fleet.get(budget),
            StopScope::Machine => self.machines.get(machine).and_then(|m| m.get(budget)),
        }
    }

    pub fn findings_spec(&self, scope: StopScope, machine: &str) -> Option<&BudgetSpec> {
        self.spec(scope, machine, BUDGET_FINDINGS)
    }

    pub fn subagent_cap(&self, machine: &str) -> Option<i64> {
        self.machines
            .get(machine)
            .and_then(|budgets| budgets.get(BUDGET_SUBAGENTS))
            .map(|spec| spec.limit)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionTokens {
    pub input: i64,
    pub output: i64,
    pub reasoning: i64,
    pub cache_read: i64,
    pub cache_write: i64,
}

const TOKEN_INPUT: &str = "input";
const TOKEN_OUTPUT: &str = "output";
const TOKEN_REASONING: &str = "reasoning";
const TOKEN_CACHE_READ: &str = "cache_read";
const TOKEN_CACHE_WRITE: &str = "cache_write";

impl SessionTokens {
    pub fn parse(value: &Value) -> CampaignResult<Self> {
        let Some(obj) = value.as_object() else {
            return Err(invalid("session tokens must be an object"));
        };
        let read = |key: &str| -> CampaignResult<i64> {
            match obj.get(key) {
                None | Some(Value::Null) => Ok(0),
                Some(Value::Number(number)) => {
                    number.as_i64().filter(|n| *n >= 0).ok_or_else(|| {
                        invalid(format!(
                            "session token {key} must be a non-negative integer"
                        ))
                    })
                }
                Some(_) => Err(invalid(format!("session token {key} must be a number"))),
            }
        };
        Ok(SessionTokens {
            input: read(TOKEN_INPUT)?,
            output: read(TOKEN_OUTPUT)?,
            reasoning: read(TOKEN_REASONING)?,
            cache_read: read(TOKEN_CACHE_READ)?,
            cache_write: read(TOKEN_CACHE_WRITE)?,
        })
    }

    pub fn to_json(&self) -> Value {
        json!({
            TOKEN_INPUT: self.input,
            TOKEN_OUTPUT: self.output,
            TOKEN_REASONING: self.reasoning,
            TOKEN_CACHE_READ: self.cache_read,
            TOKEN_CACHE_WRITE: self.cache_write,
        })
    }

    pub fn merge_max(&mut self, incoming: &SessionTokens) {
        self.input = self.input.max(incoming.input);
        self.output = self.output.max(incoming.output);
        self.reasoning = self.reasoning.max(incoming.reasoning);
        self.cache_read = self.cache_read.max(incoming.cache_read);
        self.cache_write = self.cache_write.max(incoming.cache_write);
    }

    pub fn counted_total(&self) -> i64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.reasoning)
            .saturating_add(self.cache_write)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampaignStop {
    pub campaign: String,
    pub scope: StopScope,
    pub machine: String,
    pub budget: String,
    pub cause: StopCause,
    pub mode: Mode,
    pub since: String,
}

impl CampaignStop {
    pub fn key(&self) -> BudgetKey {
        BudgetKey {
            scope: self.scope,
            machine: self.machine.clone(),
            budget: self.budget.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct BudgetKey {
    pub scope: StopScope,
    pub machine: String,
    pub budget: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    pub time_seconds: i64,
    pub tokens: i64,
    pub findings: i64,
    pub subagents: i64,
}

impl Usage {
    pub fn get(&self, budget: &str) -> i64 {
        match budget {
            BUDGET_TIME => self.time_seconds,
            BUDGET_TOKENS => self.tokens,
            BUDGET_FINDINGS => self.findings,
            BUDGET_SUBAGENTS => self.subagents,
            _ => 0,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            BUDGET_TIME: self.time_seconds,
            BUDGET_TOKENS: self.tokens,
            BUDGET_FINDINGS: self.findings,
            BUDGET_SUBAGENTS: self.subagents,
        })
    }
}

pub fn parse_timestamp(text: &str) -> CampaignResult<chrono::DateTime<chrono::Utc>> {
    parse_ts(text).map_err(|e| invalid(format!("invalid timestamp {text}: {e}")))
}

pub fn state_reaches(counts_from: &str, state_to: &str) -> bool {
    if state_to == counts_from {
        return true;
    }
    let from_rank = FINDING_PROGRESSION.iter().position(|s| *s == counts_from);
    let to_rank = FINDING_PROGRESSION.iter().position(|s| *s == state_to);
    match (from_rank, to_rank) {
        (Some(from), Some(to)) => to >= from,
        _ => false,
    }
}

pub fn severity_level_rank(level: &str) -> i32 {
    let normalized = level.trim().to_ascii_lowercase();
    let level = match normalized.as_str() {
        "info" => "informational",
        other => other,
    };
    match level {
        "critical" => 6,
        "high" => 5,
        "medium" => 4,
        "low" => 3,
        "informational" => 2,
        "none" => 1,
        _ => 0,
    }
}

pub fn version_compatible(reported: &str) -> bool {
    fn major_minor(text: &str) -> Option<(u64, u64)> {
        let trimmed = text.trim().trim_start_matches('v');
        let mut parts = trimmed.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next()?.parse::<u64>().ok()?;
        Some((major, minor))
    }
    match (major_minor(reported), major_minor(crate::API_VERSION)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

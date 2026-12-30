//! Rule YAML loader (M3 W2.1).
//!
//! A rule file is the user-facing surface of the automation engine.
//! Shape, in YAML:
//!
//! ```yaml
//! id: kitchen-fan-hot
//! description: Turn kitchen fan on when kitchen temp > 25 °C.
//! triggers:
//!   - device.zigbee2mqtt.kitchen-temp.temperature.state
//! when: "payload.value > 25"
//! actions:
//!   - !publish
//!     subject: cmd.zigbee2mqtt.kitchen-fan.switch
//!     iot_type: iot.device.v1.Command
//!     payload: { action: "on" }
//! idempotency: "{{trigger}}:{{payload.at}}"
//! ```
//!
//! At load time the YAML parses + the `when` expression compiles to
//! a pre-bound `Expr`. Evaluation is a per-message function of
//! `(compiled_when, payload)` — the parser never runs on the hot path.
//!
//! This module covers the parse-and-validate surface only; see
//! [`crate::engine`] for the loop that fires the actions.

use std::collections::BTreeMap;

use serde::Deserialize;
use thiserror::Error;

use crate::expr::{self, Expr};
use crate::template::PayloadTemplate;
use crate::time::{ClockTime, Day, Offset, Span, SunEvent};

/// Errors from loading / compiling a rule file.
#[derive(Debug, Error)]
pub enum RuleError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("yaml: {0}")]
    Yaml(#[from] serde_yaml::Error),
    #[error("rule `{rule}` expression failed to parse: {source}")]
    Expr {
        rule: String,
        #[source]
        source: expr::ExprError,
    },
    #[error("rule `{rule}`: {msg}")]
    Validation { rule: String, msg: String },
}

/// Raw (YAML-shaped) rule; doesn't yet contain the compiled `when`
/// expression. Crosses the deserialisation boundary; converted into
/// a [`Rule`] via `compile`.
///
/// Unknown fields are rejected: a misspelt `fire` would otherwise fire on
/// every message.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawRule {
    pub id: String,
    /// Short name for people.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// `false` keeps the file but never runs the rule.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// What wakes this rule. Each of them runs the `when` expression.
    pub triggers: Vec<Trigger>,
    /// Name → `device.…` subject. `when` sees the last payload of each under
    /// its name, and is false until all of them have reported. They don't
    /// wake the rule; `triggers` do.
    #[serde(default)]
    pub inputs: BTreeMap<String, String>,
    /// The expression. Must evaluate to a boolean. Always true if left out.
    #[serde(default = "always")]
    pub when: String,
    #[serde(default)]
    pub fire: Fire,
    #[serde(default)]
    pub mode: Mode,
    pub actions: Vec<RawAction>,
    /// Idempotency template. Rendered per firing; duplicate keys
    /// inside the engine's rolling cache short-circuit.
    /// Unrendered form (e.g. `"{{trigger}}:{{payload.at}}"`) is fine
    /// to store verbatim — W2.2 fills this in.
    #[serde(default)]
    pub idempotency: String,
}

const fn yes() -> bool {
    true
}

fn always() -> String {
    "true".into()
}

/// What to do when a rule is woken while an earlier run of it is waiting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Drop the earlier run and start over.
    #[default]
    Restart,
    /// Let the earlier run finish and ignore the new one.
    Single,
    /// Run one after the other.
    Queued,
}

/// Something that wakes a rule.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "RawTrigger")]
pub enum Trigger {
    /// Every message on this exact subject.
    Subject(String),
    /// An input's value changes. With conditions: it starts to meet them.
    State(StateTrigger),
    /// Every message from an input, such as a button, optionally only with
    /// this value.
    Event {
        input: String,
        value: Option<serde_json::Value>,
    },
    At {
        time: ClockTime,
        days: Vec<Day>,
    },
    Sun {
        event: SunEvent,
        offset: Offset,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct StateTrigger {
    pub input: String,
    pub to: Option<serde_json::Value>,
    pub above: Option<f64>,
    pub below: Option<f64>,
    /// How long the value must have met the conditions.
    pub hold: Option<Span>,
}

impl StateTrigger {
    /// Does it name a value to look for, or is it any change?
    #[must_use]
    pub const fn has_condition(&self) -> bool {
        self.to.is_some() || self.above.is_some() || self.below.is_some()
    }

    #[must_use]
    pub fn matches(&self, value: &serde_json::Value) -> bool {
        let number = value.as_f64();
        self.to.as_ref().is_none_or(|to| same_value(to, value))
            && self.above.is_none_or(|min| number.is_some_and(|n| n > min))
            && self.below.is_none_or(|max| number.is_some_and(|n| n < max))
    }
}

/// Equality that doesn't tell `1` from `1.0`: the bus only has floats.
#[must_use]
pub fn same_value(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        #[allow(clippy::float_cmp)] // the same number written twice
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawTrigger {
    Subject(String),
    Spec(serde_yaml::Mapping),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawState {
    state: String,
    to: Option<serde_json::Value>,
    above: Option<f64>,
    below: Option<f64>,
    r#for: Option<Span>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEvent {
    event: String,
    value: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAt {
    at: ClockTime,
    #[serde(default)]
    days: Vec<Day>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSun {
    sun: SunEvent,
    #[serde(default)]
    offset: Offset,
}

impl TryFrom<RawTrigger> for Trigger {
    type Error = String;

    fn try_from(raw: RawTrigger) -> Result<Self, String> {
        fn read<T: serde::de::DeserializeOwned>(spec: serde_yaml::Mapping) -> Result<T, String> {
            serde_yaml::from_value(spec.into()).map_err(|e| format!("trigger: {e}"))
        }
        let spec = match raw {
            RawTrigger::Subject(subject) => return Ok(Self::Subject(subject)),
            RawTrigger::Spec(spec) => spec,
        };
        if spec.contains_key("state") {
            let raw: RawState = read(spec)?;
            let trigger = StateTrigger {
                input: raw.state,
                to: raw.to,
                above: raw.above,
                below: raw.below,
                hold: raw.r#for,
            };
            if trigger.hold.is_some() && !trigger.has_condition() {
                return Err("trigger: `for` needs `to`, `above` or `below`".into());
            }
            Ok(Self::State(trigger))
        } else if spec.contains_key("event") {
            let RawEvent { event, value } = read(spec)?;
            Ok(Self::Event {
                input: event,
                value,
            })
        } else if spec.contains_key("at") {
            let RawAt { at, days } = read(spec)?;
            Ok(Self::At { time: at, days })
        } else if spec.contains_key("sun") {
            let RawSun { sun, offset } = read(spec)?;
            Ok(Self::Sun { event: sun, offset })
        } else {
            Err("a trigger is a subject, or has one of `state`, `event`, `at` or `sun`".into())
        }
    }
}

impl Trigger {
    /// The input it watches, if any.
    #[must_use]
    pub fn input(&self) -> Option<&str> {
        match self {
            Self::State(StateTrigger { input, .. }) | Self::Event { input, .. } => Some(input),
            Self::Subject(_) | Self::At { .. } | Self::Sun { .. } => None,
        }
    }
}

impl std::fmt::Display for Trigger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Subject(subject) => f.write_str(subject),
            Self::State(t) => {
                write!(f, "{}", t.input)?;
                match &t.to {
                    Some(to) => write!(f, " is {to}")?,
                    None if !t.has_condition() => f.write_str(" changes")?,
                    None => {}
                }
                if let Some(min) = t.above {
                    write!(f, " above {min}")?;
                }
                if let Some(max) = t.below {
                    write!(f, " below {max}")?;
                }
                if let Some(Span(hold)) = t.hold {
                    write!(f, " for {} s", hold.num_seconds())?;
                }
                Ok(())
            }
            Self::Event { input, value: None } => write!(f, "event {input}"),
            Self::Event {
                input,
                value: Some(v),
            } => write!(f, "event {input} {v}"),
            Self::At { time, days } => {
                write!(f, "at {}", time.0.format("%H:%M"))?;
                for day in days {
                    write!(f, " {}", day.as_str())?;
                }
                Ok(())
            }
            Self::Sun { event, offset } => {
                f.write_str(match event {
                    SunEvent::Sunrise => "sunrise",
                    SunEvent::Sunset => "sunset",
                })?;
                match offset.0.num_seconds() {
                    0 => Ok(()),
                    s => write!(f, " {s:+} s"),
                }
            }
        }
    }
}

/// How often a rule fires while its condition is true.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fire {
    /// On every trigger.
    #[default]
    EveryMessage,
    /// When the condition becomes true, and not again until it has been false.
    BecomesTrue,
}

/// Names that already mean something in `when`, so no input can take them.
/// `house` is reserved for later. CEL's own keywords don't parse as a name.
const RESERVED_NAMES: [&str; 7] = ["payload", "now", "sun", "house", "true", "false", "null"];

/// Can `when` refer to an input by this name?
fn is_valid_input_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !RESERVED_NAMES.contains(&name)
        && expr::parse(name).is_ok()
}

/// Action the rule emits when `when` passes.
///
/// Unknown fields are rejected: a misspelt `payload` would otherwise
/// publish an empty command.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum RawAction {
    /// Publish on the bus.
    #[serde(rename = "publish")]
    Publish {
        subject: String,
        #[serde(default = "default_iot_type")]
        iot_type: String,
        /// JSON payload. Gets serialised via the bus codec at emit
        /// time; `{}` is a valid empty-payload default.
        #[serde(default = "default_payload")]
        payload: serde_json::Value,
        /// JSON with `{{payload.<path>}}` / `{{trigger}}` placeholders
        /// inside its strings. Takes the place of `payload` when set.
        #[serde(default)]
        payload_template: Option<PayloadTemplate>,
    },
    /// Structured log line — useful for dry-runs + test rules.
    #[serde(rename = "log")]
    Log { level: String, message: String },
    /// Set a light in one message, so it doesn't flicker on the way.
    #[serde(rename = "light")]
    Light(Light),
    /// Pause. The rest of the run survives a restart.
    #[serde(rename = "wait")]
    Wait(Span),
    /// Stop here unless this holds now.
    #[serde(rename = "require")]
    Require(Check),
}

/// A condition inside a run, compiled when the rule loads.
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "String")]
pub struct Check {
    pub source: String,
    pub expr: Expr,
}

impl TryFrom<String> for Check {
    type Error = String;

    fn try_from(source: String) -> Result<Self, String> {
        let expr = expr::parse(&source).map_err(|e| format!("require: {e}"))?;
        Ok(Self { source, expr })
    }
}

/// Plugins that understand the combined `light` command. For any other the
/// message would go nowhere.
const LIGHT_PLUGINS: [&str; 1] = ["zigbee2mqtt"];

#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "RawLight")]
pub struct Light {
    /// `cmd.<plugin>.<device>.light`
    pub subject: String,
    /// The command as the plugin reads it.
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLight {
    /// `<plugin>/<device>`
    target: String,
    on: Option<bool>,
    /// Percent.
    brightness: Option<f64>,
    color: Option<Color>,
    transition: Option<Span>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct Color {
    hue: f64,
    saturation: f64,
}

impl TryFrom<RawLight> for Light {
    type Error = String;

    fn try_from(raw: RawLight) -> Result<Self, String> {
        let (plugin, device) = raw
            .target
            .split_once('/')
            .filter(|(p, d)| {
                LIGHT_PLUGINS.contains(p)
                    && !d.is_empty()
                    && d.chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_".contains(c))
            })
            .ok_or_else(|| {
                format!(
                    "light: target `{}` must be zigbee2mqtt/<name>, with the name in lowercase",
                    raw.target
                )
            })?;
        if raw.on.is_none() && raw.brightness.is_none() && raw.color.is_none() {
            return Err("light: set at least one of `on`, `brightness` and `color`".into());
        }
        if raw.on == Some(false) && (raw.brightness.is_some() || raw.color.is_some()) {
            return Err("light: a light that is off has no brightness or color".into());
        }
        let mut value = serde_json::Map::new();
        value.insert("on".into(), raw.on.unwrap_or(true).into());
        if let Some(percent) = raw.brightness {
            if !(1.0..=100.0).contains(&percent) {
                return Err(format!("light: brightness is 1-100 percent, got {percent}"));
            }
            value.insert("brightness".into(), percent.into());
        }
        if let Some(Color { hue, saturation }) = raw.color {
            if !(0.0..=360.0).contains(&hue) || !(0.0..=100.0).contains(&saturation) {
                return Err("light: color is hue 0-360 and saturation 0-100".into());
            }
            value.insert(
                "color".into(),
                serde_json::json!({"hue": hue, "saturation": saturation}),
            );
        }
        if let Some(Span(transition)) = raw.transition {
            value.insert("transition".into(), transition.num_seconds().into());
        }
        Ok(Self {
            subject: format!("cmd.{plugin}.{device}.light"),
            payload: serde_json::json!({"action": "apply", "value": value}),
        })
    }
}

fn default_iot_type() -> String {
    "application/json".into()
}

fn default_payload() -> serde_json::Value {
    serde_json::Value::Object(serde_json::Map::new())
}

/// Fully-compiled, engine-ready rule. Holds the pre-parsed `when`
/// expression so the hot path doesn't re-parse on every trigger.
#[derive(Debug, Clone)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub triggers: Vec<Trigger>,
    pub inputs: BTreeMap<String, String>,
    pub when: Expr,
    pub fire: Fire,
    pub mode: Mode,
    pub actions: Vec<RawAction>,
    pub idempotency: String,
    /// Changes whenever the source text does.
    pub hash: String,
}

impl Rule {
    /// Parse + compile a single rule from YAML source.
    ///
    /// # Errors
    /// `Yaml` for malformed YAML; `Expr` if the `when` expression
    /// doesn't parse; `Validation` for structurally-bad rules
    /// (empty triggers list etc.).
    pub fn from_yaml(src: &str) -> Result<Self, RuleError> {
        use sha2::{Digest as _, Sha256};
        let raw: RawRule = serde_yaml::from_str(src)?;
        let mut rule = Self::compile(raw)?;
        rule.hash = hex::encode(Sha256::digest(src));
        Ok(rule)
    }

    /// Parse a file containing a single rule.
    ///
    /// # Errors
    /// Propagates `Io` on read failure + everything
    /// [`Self::from_yaml`] returns.
    pub fn from_file(path: &std::path::Path) -> Result<Self, RuleError> {
        let src = std::fs::read_to_string(path)?;
        Self::from_yaml(&src)
    }

    /// Compile a pre-deserialised `RawRule`.
    ///
    /// # Errors
    /// Same as [`Self::from_yaml`] minus the YAML step.
    pub fn compile(raw: RawRule) -> Result<Self, RuleError> {
        if raw.id.is_empty() {
            return Err(RuleError::Validation {
                rule: raw.id,
                msg: "id must not be empty".into(),
            });
        }
        if raw.triggers.is_empty() {
            return Err(RuleError::Validation {
                rule: raw.id,
                msg: "rule must declare at least one trigger".into(),
            });
        }
        if let Some(name) = raw.inputs.keys().find(|n| !is_valid_input_name(n)) {
            return Err(RuleError::Validation {
                msg: format!(
                    "input name `{name}` must be a-z, 0-9 and `_`, and not a reserved word"
                ),
                rule: raw.id,
            });
        }
        // Anything else would leave the rule waiting for a value forever.
        if let Some((name, subject)) = raw
            .inputs
            .iter()
            .find(|(_, s)| !s.starts_with("device.") || s.contains(['*', '>']))
        {
            return Err(RuleError::Validation {
                rule: raw.id,
                msg: format!(
                    "input `{name}` must be one `device.…` subject without wildcards, got `{subject}`"
                ),
            });
        }
        if let Some(name) = raw
            .triggers
            .iter()
            .filter_map(Trigger::input)
            .find(|name| !raw.inputs.contains_key(*name))
        {
            return Err(RuleError::Validation {
                msg: format!("trigger uses `{name}`, which is not one of the rule's inputs"),
                rule: raw.id,
            });
        }
        if raw.actions.is_empty() {
            return Err(RuleError::Validation {
                rule: raw.id,
                msg: "rule must declare at least one action".into(),
            });
        }
        let when = expr::parse(&raw.when).map_err(|e| RuleError::Expr {
            rule: raw.id.clone(),
            source: e,
        })?;

        Ok(Self {
            id: raw.id,
            name: raw.name,
            description: raw.description,
            enabled: raw.enabled,
            triggers: raw.triggers,
            inputs: raw.inputs,
            when,
            fire: raw.fire,
            mode: raw.mode,
            actions: raw.actions,
            idempotency: raw.idempotency,
            hash: String::new(),
        })
    }

    /// Can a message on `subject` wake this rule?
    #[must_use]
    pub fn triggers_on(&self, subject: &str) -> bool {
        self.triggers.iter().any(|t| match t {
            Trigger::Subject(s) => s == subject,
            _ => t
                .input()
                .is_some_and(|name| self.inputs.get(name).is_some_and(|s| s == subject)),
        })
    }
}

/// The rules directory, reread when a file in it changes.
#[derive(Debug)]
pub struct RuleDir {
    dir: std::path::PathBuf,
    files: BTreeMap<std::path::PathBuf, RuleFile>,
}

#[derive(Debug)]
struct RuleFile {
    /// Modification time and size when last read.
    stamp: (Option<std::time::SystemTime>, u64),
    /// The last version that compiled.
    rule: Option<Rule>,
}

impl RuleDir {
    #[must_use]
    pub fn new(dir: impl Into<std::path::PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            files: BTreeMap::new(),
        }
    }

    /// Look for new, changed and removed files. Returns all rules if there
    /// were any.
    ///
    /// A changed file that doesn't compile is logged, and its previous
    /// version stays in use. A missing directory means no rules.
    ///
    /// # Errors
    /// The directory exists but can't be read.
    pub fn poll(&mut self) -> std::io::Result<Option<Vec<Rule>>> {
        let mut changed = false;
        let mut seen = Vec::new();
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => Some(entries),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        for entry in entries.into_iter().flatten() {
            let path = entry?.path();
            if path.extension().and_then(|s| s.to_str()) != Some("yaml") {
                continue;
            }
            // Gone since the listing: the next poll sees it as removed.
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            seen.push(path.clone());
            let stamp = (meta.modified().ok(), meta.len());
            if self.files.get(&path).is_some_and(|f| f.stamp == stamp) {
                continue;
            }
            changed = true;
            let previous = self.files.remove(&path).and_then(|f| f.rule);
            let rule = match Rule::from_file(&path) {
                Ok(rule) => Some(rule),
                Err(e) => {
                    tracing::error!(
                        path = %path.display(),
                        error = %e,
                        keeping_previous = previous.is_some(),
                        "invalid rule"
                    );
                    previous
                }
            };
            self.files.insert(path, RuleFile { stamp, rule });
        }
        let before = self.files.len();
        self.files.retain(|path, _| seen.contains(path));
        changed |= self.files.len() != before;
        Ok(changed.then(|| self.rules()))
    }

    /// The rules in use, sorted by id. Of two with the same id, the first
    /// file wins.
    fn rules(&self) -> Vec<Rule> {
        let mut rules: BTreeMap<String, Rule> = BTreeMap::new();
        for (path, file) in &self.files {
            let Some(rule) = &file.rule else { continue };
            if rules.contains_key(&rule.id) {
                tracing::error!(path = %path.display(), rule = %rule.id, "rule id already in use");
                continue;
            }
            rules.insert(rule.id.clone(), rule.clone());
        }
        rules.into_values().collect()
    }
}

/// Load every `*.yaml` rule in `dir`, sorted by id.
///
/// A rule that doesn't compile is logged and skipped, so one bad file
/// can't stop the others. A missing directory means no rules.
///
/// # Errors
/// The directory exists but can't be read.
pub fn load_dir(dir: &std::path::Path) -> std::io::Result<Vec<Rule>> {
    if !dir.exists() {
        tracing::warn!(dir = %dir.display(), "rules directory does not exist — no rules loaded");
    }
    Ok(RuleDir::new(dir).poll()?.unwrap_or_default())
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    const KITCHEN_FAN: &str = r#"
id: kitchen-fan-hot
description: Turn kitchen fan on when kitchen temp > 25 C.
triggers:
  - device.zigbee2mqtt.kitchen-temp.temperature.state
when: "payload.value > 25"
actions:
  - !publish
    subject: cmd.zigbee2mqtt.kitchen-fan.switch
    iot_type: iot.device.v1.Command
"#;

    #[test]
    fn parses_full_rule() {
        let rule = Rule::from_yaml(KITCHEN_FAN).expect("parse");
        assert_eq!(rule.id, "kitchen-fan-hot");
        assert_eq!(rule.triggers.len(), 1);
        assert_eq!(rule.actions.len(), 1);
        match &rule.actions[0] {
            RawAction::Publish {
                subject, iot_type, ..
            } => {
                assert_eq!(subject, "cmd.zigbee2mqtt.kitchen-fan.switch");
                assert_eq!(iot_type, "iot.device.v1.Command");
            }
            other => panic!("expected Publish action, got {other:?}"),
        }
    }

    #[test]
    fn compiled_when_evaluates_correctly() {
        let rule = Rule::from_yaml(KITCHEN_FAN).expect("parse");
        let hot = serde_json::json!({"value": 28.0});
        let cold = serde_json::json!({"value": 18.0});
        assert!(expr::eval_bool(&rule.when, &expr::Vars::from_payload(hot)).unwrap());
        assert!(!expr::eval_bool(&rule.when, &expr::Vars::from_payload(cold)).unwrap());
    }

    #[test]
    fn triggers_on_exact_subject() {
        let rule = Rule::from_yaml(KITCHEN_FAN).expect("parse");
        assert!(rule.triggers_on("device.zigbee2mqtt.kitchen-temp.temperature.state"));
        assert!(!rule.triggers_on("device.zigbee2mqtt.livingroom-temp.temperature.state"));
    }

    #[test]
    fn shipped_examples_all_load_with_a_payload() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/rules");
        let files = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().path().extension() == Some("yaml".as_ref()))
            .count();
        let rules = load_dir(&dir).unwrap();
        assert_eq!(rules.len(), files, "every example compiles");
        for rule in &rules {
            for action in &rule.actions {
                if let RawAction::Publish {
                    payload,
                    payload_template,
                    ..
                } = action
                {
                    assert!(
                        payload_template.is_some() || *payload != default_payload(),
                        "{} publishes an empty command",
                        rule.id
                    );
                }
            }
        }
    }

    #[test]
    fn load_dir_skips_invalid_rules_and_tolerates_missing_dir() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("good.yaml"), KITCHEN_FAN).unwrap();
        std::fs::write(dir.path().join("bad.yaml"), "id: x").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "not a rule").unwrap();
        assert_eq!(load_dir(dir.path()).unwrap().len(), 1);
        assert!(load_dir(&dir.path().join("nope")).unwrap().is_empty());
    }

    #[test]
    fn rejects_unknown_action_field_and_malformed_template() {
        let typo = format!("{KITCHEN_FAN}    body: {{}}\n");
        assert!(matches!(Rule::from_yaml(&typo), Err(RuleError::Yaml(_))));
        let bad = format!("{KITCHEN_FAN}    payload_template: '{{\"action\": on}}'\n");
        assert!(matches!(Rule::from_yaml(&bad), Err(RuleError::Yaml(_))));
    }

    #[test]
    fn rejects_empty_triggers() {
        let src = r#"
id: x
triggers: []
when: "true"
actions:
  - !log
    level: info
    message: hi
"#;
        let err = Rule::from_yaml(src).expect_err("should fail");
        assert!(matches!(err, RuleError::Validation { .. }));
    }

    #[test]
    fn rejects_inputs_that_would_never_report() {
        for subject in [
            "command.intent.lights.on",
            "device.weather.*.humidity.state",
        ] {
            let src = format!(
                "id: x\ntriggers: [t]\ninputs: {{a: '{subject}'}}\nwhen: 'true'\n\
                 actions: [!log {{level: info, message: hi}}]\n"
            );
            let err = Rule::from_yaml(&src).expect_err("should fail");
            assert!(err.to_string().contains("input `a`"), "{err}");
        }
    }

    #[test]
    fn rejects_input_names_when_cannot_use() {
        for name in ["payload", "now", "a-b", "in", "true", "2x"] {
            let src = format!(
                "id: x\ntriggers: [t]\ninputs: {{'{name}': device.a.b.c.state}}\nwhen: 'true'\n\
                 actions: [!log {{level: info, message: hi}}]\n"
            );
            let err = Rule::from_yaml(&src).expect_err(name);
            assert!(err.to_string().contains("input name"), "{err}");
        }
    }

    #[test]
    fn rejects_unknown_rule_field() {
        let typo = format!("{KITCHEN_FAN}fires: becomes_true\n");
        assert!(matches!(Rule::from_yaml(&typo), Err(RuleError::Yaml(_))));
    }

    #[test]
    fn rejects_bad_expression() {
        let src = r#"
id: x
triggers:
  - t
when: "payload.value @ 10"
actions:
  - !log
    level: info
    message: hi
"#;
        let err = Rule::from_yaml(src).expect_err("should fail");
        assert!(matches!(err, RuleError::Expr { .. }));
    }

    fn with(triggers: &str, actions: &str) -> Result<Rule, RuleError> {
        Rule::from_yaml(&format!(
            "id: x\ninputs: {{lamp: device.z.lamp.switch.state}}\n\
             triggers: [{triggers}]\nactions: [{actions}]\n"
        ))
    }

    const LOG: &str = "!log {level: info, message: hi}";

    #[test]
    fn reads_every_kind_of_trigger() {
        let rule = with(
            "device.a.b.c.state, {state: lamp}, {state: lamp, to: true, for: 2h}, \
             {state: lamp, above: 25, below: 30.5}, {event: lamp, value: single}, \
             {at: '22:30', days: [mon, tue]}, {sun: sunset, offset: -20m}",
            LOG,
        )
        .unwrap();
        let shown: Vec<_> = rule.triggers.iter().map(ToString::to_string).collect();
        assert_eq!(
            shown,
            [
                "device.a.b.c.state",
                "lamp changes",
                "lamp is true for 7200 s",
                "lamp above 25 below 30.5",
                "event lamp \"single\"",
                "at 22:30 mon tue",
                "sunset -1200 s",
            ]
        );
        assert!(rule.triggers_on("device.z.lamp.switch.state"));
    }

    #[test]
    fn explains_what_is_wrong_with_a_trigger() {
        for (trigger, message) in [
            ("{state: lmap, to: true}", "`lmap`"),
            ("{state: lamp, for: 5m}", "`for` needs"),
            ("{state: lamp, to: true, for: '5'}", "`5` is not a duration"),
            ("{state: lamp, too: true}", "too"),
            ("{at: '25:00'}", "`25:00` is not a time"),
            ("{at: '10:00', days: [monday]}", "monday"),
            ("{scene: film}", "a trigger is"),
        ] {
            let err = with(trigger, LOG).expect_err(trigger).to_string();
            assert!(err.contains(message), "{trigger}: {err}");
        }
    }

    #[test]
    fn a_light_is_one_command() {
        let rule = with(
            "{state: lamp}",
            "!light {target: zigbee2mqtt/stue-lampe, brightness: 40, transition: 2s}, \
             !wait 1m, !require 'lamp.value', !light {target: zigbee2mqtt/stue-lampe, on: false}",
        )
        .unwrap();
        let RawAction::Light(light) = &rule.actions[0] else {
            panic!("{:?}", rule.actions[0]);
        };
        assert_eq!(light.subject, "cmd.zigbee2mqtt.stue-lampe.light");
        assert_eq!(
            light.payload,
            serde_json::json!({"action": "apply",
                "value": {"on": true, "brightness": 40.0, "transition": 2}})
        );
    }

    #[test]
    fn refuses_lights_nothing_would_obey() {
        for light in [
            "{target: stue-lampe, on: true}",
            "{target: matter/lampe, on: true}",
            "{target: zigbee2mqtt/Stue, on: true}",
            "{target: zigbee2mqtt/a.b, on: true}",
            "{target: zigbee2mqtt/a}",
            "{target: zigbee2mqtt/a, brightness: 0}",
            "{target: zigbee2mqtt/a, on: false, brightness: 10}",
            "{target: zigbee2mqtt/a, color: {hue: 400, saturation: 1}}",
        ] {
            assert!(
                with("{state: lamp}", &format!("!light {light}")).is_err(),
                "{light}"
            );
        }
    }

    #[test]
    fn rule_dir_notices_changes_and_survives_a_broken_edit() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("fan.yaml");
        let mut rules = RuleDir::new(dir.path());
        assert!(rules.poll().unwrap().is_none(), "nothing there");

        std::fs::write(&file, KITCHEN_FAN).unwrap();
        let first = rules.poll().unwrap().unwrap();
        assert_eq!(first.len(), 1);
        assert!(rules.poll().unwrap().is_none(), "nothing changed");

        std::fs::write(&file, "id: [broken").unwrap();
        let kept = rules.poll().unwrap().unwrap();
        assert_eq!(kept[0].hash, first[0].hash);

        std::fs::write(&file, format!("{KITCHEN_FAN}enabled: false\n")).unwrap();
        let edited = rules.poll().unwrap().unwrap();
        assert!(!edited[0].enabled);
        assert_ne!(edited[0].hash, first[0].hash);

        std::fs::write(dir.path().join("fan2.yaml"), KITCHEN_FAN).unwrap();
        assert_eq!(rules.poll().unwrap().unwrap().len(), 1, "same id twice");

        std::fs::remove_file(&file).unwrap();
        std::fs::remove_file(dir.path().join("fan2.yaml")).unwrap();
        assert!(rules.poll().unwrap().unwrap().is_empty());
    }
}

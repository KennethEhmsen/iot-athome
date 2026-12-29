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

use serde::Deserialize;
use thiserror::Error;

use crate::expr::{self, Expr};
use crate::template::PayloadTemplate;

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
#[derive(Debug, Clone, Deserialize)]
pub struct RawRule {
    pub id: String,
    #[serde(default)]
    pub description: String,
    /// NATS subject patterns that wake this rule. Each inbound message
    /// matching any pattern runs the `when` expression.
    pub triggers: Vec<String>,
    /// The expression. Must evaluate to a boolean.
    pub when: String,
    pub actions: Vec<RawAction>,
    /// Idempotency template. Rendered per firing; duplicate keys
    /// inside the engine's rolling cache short-circuit.
    /// Unrendered form (e.g. `"{{trigger}}:{{payload.at}}"`) is fine
    /// to store verbatim — W2.2 fills this in.
    #[serde(default)]
    pub idempotency: String,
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
    pub description: String,
    pub triggers: Vec<String>,
    pub when: Expr,
    pub actions: Vec<RawAction>,
    pub idempotency: String,
}

impl Rule {
    /// Parse + compile a single rule from YAML source.
    ///
    /// # Errors
    /// `Yaml` for malformed YAML; `Expr` if the `when` expression
    /// doesn't parse; `Validation` for structurally-bad rules
    /// (empty triggers list etc.).
    pub fn from_yaml(src: &str) -> Result<Self, RuleError> {
        let raw: RawRule = serde_yaml::from_str(src)?;
        Self::compile(raw)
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
            description: raw.description,
            triggers: raw.triggers,
            when,
            actions: raw.actions,
            idempotency: raw.idempotency,
        })
    }

    /// Does this rule's trigger set match `subject`?
    ///
    /// M3 W2.1 keeps trigger matching to exact equality. Wildcard
    /// support (`device.zigbee2mqtt.*.temperature.state`) lands with
    /// the engine loop in W2.2 where there's a full router anyway.
    #[must_use]
    pub fn triggers_on(&self, subject: &str) -> bool {
        self.triggers.iter().any(|t| t == subject)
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
        return Ok(Vec::new());
    }
    let mut rules = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().and_then(|s| s.to_str()) != Some("yaml") {
            continue;
        }
        match Rule::from_file(&path) {
            Ok(rule) => rules.push(rule),
            Err(e) => {
                tracing::error!(path = %path.display(), error = %e, "skipping invalid rule");
            }
        }
    }
    rules.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(rules)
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
            RawAction::Log { .. } => panic!("expected Publish action, got Log"),
        }
    }

    #[test]
    fn compiled_when_evaluates_correctly() {
        let rule = Rule::from_yaml(KITCHEN_FAN).expect("parse");
        let hot = serde_json::json!({"value": 28.0});
        let cold = serde_json::json!({"value": 18.0});
        assert!(expr::eval_bool(&rule.when, &hot).unwrap());
        assert!(!expr::eval_bool(&rule.when, &cold).unwrap());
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
}

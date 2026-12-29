//! `{{trigger}}` / `{{payload.<path>}}` placeholders in rule actions.
//!
//! Substituted text is never scanned again, and payload templates are
//! parsed as JSON *before* substitution. Trigger payloads carry outside
//! input (spoken text, device reports), so they can fill in a value but
//! not change the shape of the message.

use serde::Deserialize;
use serde_json::Value;

/// JSON whose strings may hold placeholders. Parsed when the rule loads,
/// so malformed JSON is a load error rather than a failed action.
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "String")]
pub struct PayloadTemplate(Value);

impl TryFrom<String> for PayloadTemplate {
    type Error = String;

    fn try_from(src: String) -> Result<Self, Self::Error> {
        serde_json::from_str(&src).map(Self).map_err(|e| {
            format!("payload_template is not valid JSON (placeholders go inside quotes): {e}")
        })
    }
}

impl PayloadTemplate {
    /// Fill in the placeholders. A string that is exactly one placeholder
    /// takes the referenced value with its JSON type (`null` if missing);
    /// placeholders within longer strings are inserted as text.
    #[must_use]
    pub fn render(&self, trigger: &str, payload: &Value) -> Value {
        render_value(&self.0, trigger, payload)
    }
}

fn render_value(tpl: &Value, trigger: &str, payload: &Value) -> Value {
    match tpl {
        Value::String(s) => s
            .strip_prefix("{{")
            .and_then(|r| r.strip_suffix("}}"))
            .and_then(|name| resolve(name, trigger, payload))
            .unwrap_or_else(|| Value::String(interpolate(s, trigger, payload))),
        Value::Array(items) => items
            .iter()
            .map(|v| render_value(v, trigger, payload))
            .collect(),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), render_value(v, trigger, payload)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Replace placeholders in plain text. Unknown ones are left as written.
#[must_use]
pub fn interpolate(tpl: &str, trigger: &str, payload: &Value) -> String {
    let mut out = String::with_capacity(tpl.len());
    let mut rest = tpl;
    while let Some(start) = rest.find("{{") {
        let Some(len) = rest[start + 2..].find("}}") else {
            break;
        };
        let end = start + 2 + len;
        out.push_str(&rest[..start]);
        match resolve(&rest[start + 2..end], trigger, payload) {
            Some(Value::String(s)) => out.push_str(&s),
            Some(v) => out.push_str(&v.to_string()),
            None => out.push_str(&rest[start..end + 2]),
        }
        rest = &rest[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Value of one placeholder; `None` if it isn't a placeholder we know.
fn resolve(name: &str, trigger: &str, payload: &Value) -> Option<Value> {
    let name = name.trim();
    if name == "trigger" {
        return Some(Value::String(trigger.to_owned()));
    }
    let path = name.strip_prefix("payload.")?;
    Some(
        path.split('.')
            .try_fold(payload, |cur, seg| cur.get(seg))
            .cloned()
            .unwrap_or(Value::Null),
    )
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    fn render(tpl: &str, payload: &Value) -> Value {
        PayloadTemplate::try_from(tpl.to_owned())
            .unwrap()
            .render("t.x", payload)
    }

    #[test]
    fn text_gets_trigger_and_payload_values() {
        let p = json!({"value": 21.5, "sensor": {"name": "stue"}});
        assert_eq!(
            interpolate(
                "{{trigger}}: {{payload.value}} {{payload.sensor.name}} {{payload.no}} {{x}}",
                "t.x",
                &p
            ),
            "t.x: 21.5 stue null {{x}}"
        );
        assert_eq!(
            interpolate("open {{payload.value", "t", &p),
            "open {{payload.value"
        );
    }

    #[test]
    fn lone_placeholder_keeps_its_json_type() {
        let p = json!({"value": 42, "on": true});
        assert_eq!(
            render(
                r#"{"a":"{{payload.value}}","b":["{{payload.on}}"],"c":"v={{payload.value}}"}"#,
                &p
            ),
            json!({"a": 42, "b": [true], "c": "v=42"})
        );
    }

    #[test]
    fn payload_text_cannot_alter_the_message_or_loop() {
        let raw = r#"","action":"off {{payload.raw}}"#;
        let p = json!({ "raw": raw });
        assert_eq!(
            render(r#"{"action":"on","said":"{{payload.raw}}"}"#, &p),
            json!({"action": "on", "said": raw})
        );
        assert_eq!(interpolate("{{payload.raw}}", "t", &p), raw);
    }
}

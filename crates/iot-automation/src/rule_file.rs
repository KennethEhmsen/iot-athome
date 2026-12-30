//! A rule as text: the YAML file people edit, and the JSON the panel's form
//! edits.
//!
//! In JSON, an action's YAML tag is a key: `!wait 2m` is `{"wait": "2m"}`.
//! JSON has no comments, so the panel only offers its form for a file without
//! any.

use serde_json::{json, Map, Value};
use serde_yaml::value::{Tag, TaggedValue};
use serde_yaml::Value as Yaml;

/// The order people write fields in, for all levels of a rule. Any other
/// field comes after these.
const FIELD_ORDER: [&str; 34] = [
    "id",
    "name",
    "description",
    "enabled",
    "inputs",
    "triggers",
    "when",
    "fire",
    "mode",
    "actions",
    "idempotency",
    "state",
    "event",
    "at",
    "sun",
    "scene",
    "house",
    "to",
    "above",
    "below",
    "value",
    "for",
    "days",
    "offset",
    "target",
    "on",
    "brightness",
    "color",
    "transition",
    "subject",
    "iot_type",
    "payload",
    "level",
    "message",
];

/// Changes whenever the text does.
#[must_use]
pub fn version(yaml: &str) -> String {
    use sha2::{Digest as _, Sha256};
    hex::encode(Sha256::digest(yaml))
}

/// The rule in `yaml` as JSON. `None` if the text isn't a YAML mapping.
#[must_use]
pub fn to_json(yaml: &str) -> Option<Value> {
    let yaml: Yaml = serde_yaml::from_str(yaml).ok()?;
    let json = untag(yaml)?;
    json.is_object().then_some(json)
}

fn untag(yaml: Yaml) -> Option<Value> {
    Some(match yaml {
        Yaml::Tagged(tagged) => {
            let tag = tagged.tag.to_string();
            json!({ tag.trim_start_matches('!'): untag(tagged.value)? })
        }
        Yaml::Sequence(items) => items.into_iter().map(untag).collect::<Option<_>>()?,
        Yaml::Mapping(fields) => fields
            .into_iter()
            .map(|(k, v)| Some((k.as_str()?.to_owned(), untag(v)?)))
            .collect::<Option<Map<_, _>>>()?
            .into(),
        plain => serde_json::to_value(plain).ok()?,
    })
}

/// The YAML file for a rule from [`to_json`].
///
/// # Errors
/// An action isn't an object with one key.
pub fn from_json(rule: &Value) -> Result<String, String> {
    let mut fields = rule.as_object().ok_or("a rule is an object")?.clone();
    let actions = fields.remove("actions").unwrap_or_default();
    let Yaml::Mapping(mut yaml) = ordered(&fields.into()) else {
        return Err("a rule is an object".into());
    };
    let actions = actions
        .as_array()
        .ok_or("`actions` is a list")?
        .iter()
        .map(|action| {
            let (tag, value) = action
                .as_object()
                .filter(|a| a.len() == 1)
                .and_then(|a| a.iter().next())
                .filter(|(tag, _)| !tag.is_empty())
                .ok_or("an action has one kind")?;
            Ok(Yaml::Tagged(Box::new(TaggedValue {
                tag: Tag::new(tag.clone()),
                value: ordered(value),
            })))
        })
        .collect::<Result<_, &str>>()?;
    yaml.insert("actions".into(), Yaml::Sequence(actions));
    serde_yaml::to_string(&yaml).map_err(|e| e.to_string())
}

fn ordered(json: &Value) -> Yaml {
    match json {
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.iter().collect();
            let rank = |name: &str| FIELD_ORDER.iter().position(|f| *f == name);
            fields.sort_by_key(|(name, _)| rank(name).unwrap_or(FIELD_ORDER.len()));
            Yaml::Mapping(
                fields
                    .into_iter()
                    .map(|(k, v)| (k.as_str().into(), ordered(v)))
                    .collect(),
            )
        }
        Value::Array(items) => Yaml::Sequence(items.iter().map(ordered).collect()),
        plain => serde_yaml::to_value(plain).unwrap_or_default(),
    }
}

/// Turn the rule in `yaml` on or off, and leave everything else in the text as
/// it is, comments too. `None` if that can't be done safely.
#[must_use]
pub fn set_enabled(yaml: &str, enabled: bool) -> Option<String> {
    let mut lines: Vec<String> = yaml.split('\n').map(ToOwned::to_owned).collect();
    if let Some(line) = lines.iter_mut().find(|l| l.starts_with("enabled:")) {
        let comment = line.find(" #").map_or("", |at| &line[at..]);
        *line = format!("enabled: {enabled}{comment}");
    } else {
        let id = lines.iter().position(|l| l.starts_with("id:"))?;
        lines.insert(id + 1, format!("enabled: {enabled}"));
    }
    let changed = lines.join("\n");
    // Check the result rather than trust the above with every way to write
    // YAML.
    let mut want = to_json(yaml)?;
    want["enabled"] = enabled.into();
    (to_json(&changed)? == want).then_some(changed)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::rule::Rule;

    #[test]
    fn shipped_examples_survive_the_form() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/rules");
        for file in std::fs::read_dir(dir).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_none_or(|e| e != "yaml") {
                continue;
            }
            let yaml = std::fs::read_to_string(&path).unwrap();
            let json = to_json(&yaml).unwrap();
            let again = from_json(&json).unwrap();
            assert_eq!(to_json(&again).unwrap(), json, "{}", path.display());
            Rule::from_yaml(&again).unwrap();
        }
    }

    #[test]
    fn a_form_becomes_a_file_people_can_read() {
        let form = json!({
            "actions": [{ "light": { "brightness": 20, "target": "zigbee2mqtt/a" } }, { "wait": "1m" }],
            "triggers": [{ "for": "5m", "to": false, "state": "motion" }],
            "inputs": { "motion": "device.zigbee2mqtt.s.occupancy.state" },
            "id": "a",
        });
        assert_eq!(
            from_json(&form).unwrap(),
            "id: a\n\
             inputs:\n  motion: device.zigbee2mqtt.s.occupancy.state\n\
             triggers:\n- state: motion\n  to: false\n  for: 5m\n\
             actions:\n- !light\n  target: zigbee2mqtt/a\n  brightness: 20\n- !wait 1m\n"
        );
        assert!(from_json(&json!({ "id": "a", "actions": [{}] })).is_err());
        assert!(from_json(&json!({ "id": "a" })).is_err());
    }

    #[test]
    fn turning_a_rule_off_keeps_the_rest_of_the_file() {
        let yaml = "# Mine\nid: a # x\ntriggers: [b]\nactions: [!wait 1m] # y\n";
        let off = set_enabled(yaml, false).unwrap();
        assert_eq!(
            off,
            "# Mine\nid: a # x\nenabled: false\ntriggers: [b]\nactions: [!wait 1m] # y\n"
        );
        assert_eq!(
            set_enabled("id: a\nenabled: false # for now\n", true).unwrap(),
            "id: a\nenabled: true # for now\n"
        );
        // Nowhere to put a line, and a line that isn't a field.
        assert_eq!(set_enabled("{ id: a }", false), None);
        assert_eq!(
            set_enabled("id: a\nx: |\n  b\n\"enabled\": true", false),
            None
        );
    }
}

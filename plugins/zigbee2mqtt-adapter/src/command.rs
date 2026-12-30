//! Bus command → zigbee2mqtt `set` message.
//!
//! Pure functions, no host bindings. Commands arrive on
//! `cmd.zigbee2mqtt.<device>.<entity>` (ADR-0004) and leave as JSON on
//! `zigbee2mqtt/<friendly_name>/set`.

use iot_proto_core::iot::device::v1::Command;
use prost::Message as _;
use prost_types::value::Kind;
use serde_json::{json, Map, Value};

use crate::translator::BRIGHTNESS_MAX;

/// Split `cmd.zigbee2mqtt.<device>.<entity>` into `(device, entity)`.
///
/// NATS allows `/`, `+` and `#` inside a token, but in an MQTT topic they
/// would address something other than one device, so those are refused.
#[must_use]
pub fn parse_subject(subject: &str) -> Option<(&str, &str)> {
    let (device, entity) = subject.strip_prefix("cmd.zigbee2mqtt.")?.split_once('.')?;
    let valid = !device.is_empty()
        && !device.contains(['/', '+', '#'])
        && !entity.is_empty()
        && !entity.contains('.');
    valid.then_some((device, entity))
}

/// Read `(action, value)` out of a command payload. The value is null for
/// actions that take none.
///
/// Rules publish JSON (`{"action":"set_value","value":60}`); typed clients
/// publish an `iot.device.v1.Command`. No Protobuf `Command` starts with `{`,
/// so the first byte tells them apart.
pub fn parse_payload(payload: &[u8]) -> Result<(String, Value), String> {
    if payload.first() == Some(&b'{') {
        let mut json: Value =
            serde_json::from_slice(payload).map_err(|e| format!("invalid JSON: {e}"))?;
        let action = json
            .get("action")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| "missing `action`".to_owned())?;
        return Ok((action, json["value"].take()));
    }
    Command::decode(payload)
        .map(|c| (c.action, c.value.map_or(Value::Null, prost_to_json)))
        .map_err(|e| format!("neither JSON nor iot.device.v1.Command: {e}"))
}

/// Lists become null: no command takes one.
fn prost_to_json(value: prost_types::Value) -> Value {
    match value.kind {
        Some(Kind::BoolValue(b)) => b.into(),
        Some(Kind::NumberValue(n)) => n.into(),
        Some(Kind::StringValue(s)) => s.into(),
        Some(Kind::StructValue(s)) => s
            .fields
            .into_iter()
            .map(|(k, v)| (k, prost_to_json(v)))
            .collect(),
        Some(Kind::NullValue(_) | Kind::ListValue(_)) | None => Value::Null,
    }
}

/// The zigbee2mqtt `set` body for `action` on `entity`.
///
/// `brightness` takes percent (1-100) and `color` takes
/// `{"hue": 0-360, "saturation": 0-100}`, the same shapes the adapter
/// reports. Brightness 0 is refused: zigbee2mqtt would turn the light off,
/// which is `switch`'s job.
///
/// `apply` on `light` sets several of these at once: `{"on": bool,
/// "brightness": …, "color": …, "transition": seconds}`, all optional.
pub fn set_body(entity: &str, action: &str, value: &Value) -> Result<Value, String> {
    match (entity, action) {
        ("switch", "on" | "turn_on") => Ok(json!({"state": "ON"})),
        ("switch", "off" | "turn_off") => Ok(json!({"state": "OFF"})),
        ("switch", "toggle") => Ok(json!({"state": "TOGGLE"})),
        ("brightness", "set_value") => {
            let percent = number(value, 1.0, 100.0)
                .ok_or_else(|| format!("brightness must be 1-100, got {value}"))?;
            let level = (percent * BRIGHTNESS_MAX / 100.0).round() as u8;
            Ok(json!({"brightness": level}))
        }
        ("color", "set_value") => {
            let hue = number(&value["hue"], 0.0, 360.0);
            let saturation = number(&value["saturation"], 0.0, 100.0);
            let (Some(hue), Some(saturation)) = (hue, saturation) else {
                return Err(format!(
                    "color needs hue 0-360 and saturation 0-100, got {value}"
                ));
            };
            Ok(json!({"color": {"hue": hue, "saturation": saturation}}))
        }
        ("light", "apply") => light_body(value),
        _ => Err(format!("`{action}` on `{entity}` is not supported")),
    }
}

fn light_body(value: &Value) -> Result<Value, String> {
    let fields = value
        .as_object()
        .ok_or_else(|| format!("light needs an object, got {value}"))?;
    let mut body = Map::new();
    for (name, value) in fields {
        let part = match name.as_str() {
            "on" => {
                let on = value
                    .as_bool()
                    .ok_or_else(|| format!("on must be true or false, got {value}"))?;
                json!({"state": if on { "ON" } else { "OFF" }})
            }
            "brightness" | "color" => set_body(name, "set_value", value)?,
            "transition" => {
                let seconds = number(value, 0.0, 3600.0)
                    .ok_or_else(|| format!("transition must be 0-3600 seconds, got {value}"))?;
                json!({"transition": seconds})
            }
            _ => return Err(format!("light has no `{name}`")),
        };
        if let Value::Object(part) = part {
            body.extend(part);
        }
    }
    if !["state", "brightness", "color"]
        .iter()
        .any(|k| body.contains_key(*k))
    {
        return Err("light needs `on`, `brightness` or `color`".into());
    }
    Ok(body.into())
}

fn number(value: &Value, min: f64, max: f64) -> Option<f64> {
    value.as_f64().filter(|n| (min..=max).contains(n))
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn subject_yields_device_and_entity() {
        assert_eq!(
            parse_subject("cmd.zigbee2mqtt.kitchen-bulb.switch"),
            Some(("kitchen-bulb", "switch"))
        );
    }

    #[test]
    fn subject_refuses_wrong_shapes_and_mqtt_metacharacters() {
        for s in [
            "cmd.zigbee2mqtt.bulb",
            "cmd.zigbee2mqtt.bulb.switch.cmd",
            "cmd.zigbee2mqtt..switch",
            "cmd.zigbee2mqtt.bridge/request/restart.switch",
            "cmd.zigbee2mqtt.+.switch",
            "cmd.zigbee2mqtt.#.switch",
            "cmd.other.bulb.switch",
        ] {
            assert_eq!(parse_subject(s), None, "{s}");
        }
    }

    #[test]
    fn action_and_value_from_json_and_protobuf() {
        assert_eq!(
            parse_payload(br#"{"action":"on"}"#).unwrap(),
            ("on".to_owned(), Value::Null)
        );
        assert_eq!(
            parse_payload(br#"{"action":"set_value","value":60}"#).unwrap(),
            ("set_value".to_owned(), json!(60))
        );
        let cmd = Command {
            action: "set_value".into(),
            value: Some(prost_types::Value {
                kind: Some(Kind::StructValue(prost_types::Struct {
                    fields: [("hue".to_owned(), 120.0.into())].into(),
                })),
            }),
            ..Command::default()
        };
        assert_eq!(
            parse_payload(&cmd.encode_to_vec()).unwrap(),
            ("set_value".to_owned(), json!({"hue": 120.0}))
        );
        assert!(parse_payload(b"{}").is_err());
        assert!(parse_payload(b"{nope").is_err());
        assert!(parse_payload(&[0xff, 0xff]).is_err());
    }

    #[test]
    fn set_body_covers_what_zigbee2mqtt_understands() {
        let ok = |entity, action, value| set_body(entity, action, &value).unwrap();
        assert_eq!(ok("switch", "on", Value::Null), json!({"state": "ON"}));
        assert_eq!(
            ok("switch", "turn_off", Value::Null),
            json!({"state": "OFF"})
        );
        assert_eq!(
            ok("switch", "toggle", Value::Null),
            json!({"state": "TOGGLE"})
        );
        assert_eq!(
            ok("brightness", "set_value", json!(100)),
            json!({"brightness": 254})
        );
        assert_eq!(
            ok("brightness", "set_value", json!(1.0)),
            json!({"brightness": 3})
        );
        assert_eq!(
            ok(
                "color",
                "set_value",
                json!({"hue": 120.0, "saturation": 80.0})
            ),
            json!({"color": {"hue": 120.0, "saturation": 80.0}})
        );
    }

    #[test]
    fn a_light_is_set_in_one_message() {
        let body = |value| set_body("light", "apply", &value);
        assert_eq!(
            body(json!({"on": true, "brightness": 50, "transition": 2,
                        "color": {"hue": 30, "saturation": 60}})),
            Ok(json!({"state": "ON", "brightness": 127, "transition": 2.0,
                       "color": {"hue": 30.0, "saturation": 60.0}}))
        );
        assert_eq!(body(json!({"on": false})), Ok(json!({"state": "OFF"})));
        for bad in [
            json!(null),
            json!({}),
            json!({"transition": 2}),
            json!({"on": "yes"}),
            json!({"on": true, "brightness": 0}),
            json!({"on": true, "effect": "blink"}),
        ] {
            assert!(body(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn set_body_refuses_everything_else() {
        for (entity, action, value) in [
            ("switch", "", Value::Null),
            ("temperature", "on", Value::Null),
            ("brightness", "on", Value::Null),
            ("brightness", "set_value", Value::Null),
            ("brightness", "set_value", json!(0)),
            ("brightness", "set_value", json!(101)),
            ("brightness", "set_value", json!("60")),
            ("color", "set_value", json!("#ff0000")),
            ("color", "set_value", json!({"hue": 10})),
            ("color", "set_value", json!({"hue": 361, "saturation": 5})),
        ] {
            assert!(
                set_body(entity, action, &value).is_err(),
                "{entity} {action} {value}"
            );
        }
    }
}

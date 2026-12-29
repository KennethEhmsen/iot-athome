//! Bus command → zigbee2mqtt `set` message.
//!
//! Pure functions, no host bindings. Commands arrive on
//! `cmd.zigbee2mqtt.<device>.<entity>` (ADR-0004) and leave as JSON on
//! `zigbee2mqtt/<friendly_name>/set`.

use iot_proto_core::iot::device::v1::Command;
use prost::Message as _;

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

/// Read the action out of a command payload.
///
/// Rules publish JSON (`{"action":"on"}`); typed clients publish an
/// `iot.device.v1.Command`. No Protobuf `Command` starts with `{`, so the
/// first byte tells them apart.
pub fn parse_action(payload: &[u8]) -> Result<String, String> {
    if payload.first() == Some(&b'{') {
        let json: serde_json::Value =
            serde_json::from_slice(payload).map_err(|e| format!("invalid JSON: {e}"))?;
        return json
            .get("action")
            .and_then(serde_json::Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| "missing `action`".to_owned());
    }
    Command::decode(payload)
        .map(|c| c.action)
        .map_err(|e| format!("neither JSON nor iot.device.v1.Command: {e}"))
}

/// The zigbee2mqtt `set` body for `action` on `entity`, or `None` if the
/// combination isn't supported.
#[must_use]
pub fn set_body(entity: &str, action: &str) -> Option<&'static str> {
    match (entity, action) {
        ("switch", "on" | "turn_on") => Some(r#"{"state":"ON"}"#),
        ("switch", "off" | "turn_off") => Some(r#"{"state":"OFF"}"#),
        ("switch", "toggle") => Some(r#"{"state":"TOGGLE"}"#),
        _ => None,
    }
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
    fn action_from_json_and_protobuf() {
        assert_eq!(parse_action(br#"{"action":"on"}"#).unwrap(), "on");
        let cmd = Command {
            action: "turn_off".into(),
            ..Command::default()
        };
        assert_eq!(parse_action(&cmd.encode_to_vec()).unwrap(), "turn_off");
        assert!(parse_action(b"{}").is_err());
        assert!(parse_action(b"{nope").is_err());
        assert!(parse_action(&[0xff, 0xff]).is_err());
    }

    #[test]
    fn set_body_covers_switch_only() {
        assert_eq!(set_body("switch", "on"), Some(r#"{"state":"ON"}"#));
        assert_eq!(set_body("switch", "turn_off"), Some(r#"{"state":"OFF"}"#));
        assert_eq!(set_body("switch", "toggle"), Some(r#"{"state":"TOGGLE"}"#));
        assert_eq!(set_body("switch", ""), None);
        assert_eq!(set_body("temperature", "on"), None);
    }
}

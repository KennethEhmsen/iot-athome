//! zigbee2mqtt payload → canonical-device translation.
//!
//! Pure data + pure functions — no protobuf, no tokio, no
//! iot-proto. Unit-testable without any host bindings. The two
//! helpers the plugin uses:
//!
//!   * [`friendly_name_from_topic`] — parse `zigbee2mqtt/<fn>[/sub]`
//!     and recover `<fn>`. The friendly name doubles as the device's
//!     external_id; the iot-registry bus-watcher (M3 W1.2) registers
//!     the `(zigbee2mqtt, <fn>)` pair on first publish, retiring the
//!     M2-era explicit `registry::upsert-device` host call (gone in
//!     ABI 1.3.0 / M5a W1).
//!   * [`known_entity_keys`] — filter a JSON object's keys down to the
//!     ones we publish an `EntityState` for (ignoring noisy internals
//!     like `last_seen`, `update.state`, etc.).
//!   * [`entity_catalog`] — per-key metadata describing units / kind
//!     for entities. The registry sees this through the EntityState
//!     payloads, not via the host call path.

/// One recognized zigbee2mqtt payload key and the canonical entity
/// metadata we attach to it.
///
/// Fields are `pub` so future callers (e.g. the panel-facing device
/// catalog command) can read them; the current plugin body only uses
/// `entity_spec()`'s Some/None to filter keys and doesn't read the
/// struct's contents — hence the `#[allow(dead_code)]`.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub struct EntitySpec {
    pub type_: &'static str,
    pub unit: &'static str,
    pub device_class: &'static str,
    pub capability: &'static str,
}

/// Extract an entity declaration for one known zigbee2mqtt key.
/// `None` = unknown key (logged at trace in the caller, not an error).
#[must_use]
pub fn entity_spec(key: &str) -> Option<EntitySpec> {
    Some(match key {
        "temperature" => EntitySpec {
            type_: "sensor.temperature",
            unit: "C",
            device_class: "temperature",
            capability: "temperature",
        },
        "humidity" => EntitySpec {
            type_: "sensor.humidity",
            unit: "%",
            device_class: "humidity",
            capability: "humidity",
        },
        "pressure" => EntitySpec {
            type_: "sensor.pressure",
            unit: "hPa",
            device_class: "pressure",
            capability: "pressure",
        },
        "illuminance" => EntitySpec {
            type_: "sensor.illuminance",
            unit: "lx",
            device_class: "illuminance",
            capability: "illuminance",
        },
        "battery" => EntitySpec {
            type_: "sensor.battery",
            unit: "%",
            device_class: "battery",
            capability: "battery",
        },
        "linkquality" => EntitySpec {
            type_: "sensor.link_quality",
            unit: "",
            device_class: "signal_strength",
            capability: "link_quality",
        },
        "occupancy" | "motion" | "presence" => EntitySpec {
            type_: "binary_sensor.motion",
            unit: "",
            device_class: "motion",
            capability: "motion",
        },
        "contact" => EntitySpec {
            type_: "binary_sensor.contact",
            unit: "",
            device_class: "door",
            capability: "contact",
        },
        "state" => EntitySpec {
            type_: "switch",
            unit: "",
            device_class: "switch",
            capability: "on_off",
        },
        "brightness" => EntitySpec {
            type_: "light.brightness",
            unit: "%",
            device_class: "brightness",
            capability: "brightness",
        },
        "color" => EntitySpec {
            type_: "light.color",
            unit: "",
            device_class: "color",
            capability: "color",
        },
        "action" => EntitySpec {
            type_: "event.button",
            unit: "",
            device_class: "button",
            capability: "button",
        },
        _ => return None,
    })
}

/// zigbee2mqtt's brightness runs from 0 to this.
pub const BRIGHTNESS_MAX: f64 = 254.0;

/// Canonical `(entity, value)` for a recognised key. Everything passes
/// through unchanged except:
///
///   * the on/off `state`, which becomes a boolean `switch` — the entity
///     commands address. Other `state` values (covers and locks) aren't
///     switches and yield `None`.
///   * `brightness`, which becomes whole percent.
///   * `color`, which becomes `{hue, saturation}` whatever the bulb uses.
///
/// A bulb that hasn't told its brightness or colour yet reports null, which
/// also yields `None`.
#[must_use]
pub fn canonical_entity<'a>(
    key: &'a str,
    value: &serde_json::Value,
) -> Option<(&'a str, serde_json::Value)> {
    match key {
        "state" => match value.as_str() {
            Some("ON") => Some(("switch", true.into())),
            Some("OFF") => Some(("switch", false.into())),
            _ => None,
        },
        "brightness" => {
            let level = value.as_f64()?;
            let percent = (level * 100.0 / BRIGHTNESS_MAX).round();
            // The lowest level isn't off, so don't call it 0 %.
            Some((key, if level > 0.0 { percent.max(1.0) } else { 0.0 }.into()))
        }
        "color" => {
            let part = |name: &str| value.get(name).and_then(serde_json::Value::as_f64);
            let (hue, saturation) = match (part("hue"), part("saturation")) {
                (Some(h), Some(s)) => (h, s),
                _ => xy_to_hue_saturation(part("x")?, part("y")?)?,
            };
            Some((
                key,
                serde_json::json!({
                    "hue": hue.round() % 360.0,
                    "saturation": saturation.round(),
                }),
            ))
        }
        _ => Some((key, value.clone())),
    }
}

/// CIE xy to `(hue 0-360, saturation 0-100)`.
///
/// Most bulbs report only xy, also after a command given as hue and
/// saturation. This inverts zigbee2mqtt's own conversion (`ColorHSV.toXY` in
/// zigbee-herdsman-converters, wide-gamut RGB without gamma), so a colour
/// comes back as it was sent.
fn xy_to_hue_saturation(x: f64, y: f64) -> Option<(f64, f64)> {
    if y <= 0.0 {
        return None;
    }
    let (cx, cz) = (x / y, (1.0 - x - y) / y);
    let r = (cx * 1.656_492 - 0.354_851 - cz * 0.255_038).max(0.0);
    let g = (-cx * 0.707_196 + 1.655_397 + cz * 0.036_152).max(0.0);
    let b = (cx * 0.051_713 - 0.121_364 + cz * 1.011_53).max(0.0);

    let max = r.max(g).max(b);
    let delta = max - r.min(g).min(b);
    if max <= 0.0 {
        return None;
    }
    let sextant = if delta <= 0.0 {
        0.0
    } else if max == r {
        ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    Some((sextant * 60.0, delta / max * 100.0))
}

/// Filter an iterator of JSON keys down to those in our catalog. Used
/// by the state publisher to decide which values are worth emitting
/// (the rest are noisy zigbee2mqtt internals like `last_seen` /
/// `update`).
pub fn known_entity_keys<'a, I: IntoIterator<Item = &'a str>>(keys: I) -> Vec<String> {
    keys.into_iter()
        .filter(|k| entity_spec(k).is_some())
        .map(ToOwned::to_owned)
        .collect()
}

/// Extract the `friendly_name` segment from a topic like
/// `zigbee2mqtt/kitchen-temp` or `zigbee2mqtt/kitchen-temp/availability`.
#[must_use]
pub fn friendly_name_from_topic(topic: &str) -> Option<&str> {
    let rest = topic.strip_prefix("zigbee2mqtt/")?;
    // For `zigbee2mqtt/<fn>/availability` the friendly name is the first seg.
    Some(rest.split('/').next().unwrap_or(rest))
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn entity_spec_covers_common_keys() {
        assert_eq!(
            entity_spec("temperature").expect("temp").type_,
            "sensor.temperature"
        );
        assert_eq!(
            entity_spec("motion").expect("motion").device_class,
            "motion"
        );
        assert_eq!(
            entity_spec("occupancy").expect("occupancy").device_class,
            "motion"
        );
        assert_eq!(entity_spec("illuminance").expect("illuminance").unit, "lx");
        assert!(entity_spec("last_seen").is_none());
    }

    #[test]
    fn known_entity_keys_filters_noise() {
        let keys = [
            "temperature",
            "humidity",
            "last_seen",
            "update_available",
            "battery",
        ];
        let known: Vec<_> = known_entity_keys(keys.iter().copied());
        // Order preserved from the input iterator.
        assert_eq!(known, vec!["temperature", "humidity", "battery"]);
    }

    #[test]
    fn on_off_state_becomes_boolean_switch() {
        use serde_json::json;
        assert_eq!(
            canonical_entity("state", &json!("ON")),
            Some(("switch", json!(true)))
        );
        assert_eq!(
            canonical_entity("state", &json!("OFF")),
            Some(("switch", json!(false)))
        );
        assert_eq!(canonical_entity("state", &json!("OPEN")), None);
        assert_eq!(
            canonical_entity("humidity", &json!(40)),
            Some(("humidity", json!(40)))
        );
    }

    #[test]
    fn brightness_becomes_percent() {
        use serde_json::json;
        for (level, percent) in [(254, 100.0), (127, 50.0), (3, 1.0), (1, 1.0), (0, 0.0)] {
            assert_eq!(
                canonical_entity("brightness", &json!(level)),
                Some(("brightness", json!(percent))),
                "{level}"
            );
        }
        assert_eq!(canonical_entity("brightness", &json!(null)), None);
    }

    #[test]
    fn color_becomes_hue_and_saturation() {
        use serde_json::json;
        let color = |v| canonical_entity("color", &v).map(|(_, v)| v);
        assert_eq!(
            color(json!({"hue": 359.8, "saturation": 80, "x": 0.1, "y": 0.1})),
            Some(json!({"hue": 0.0, "saturation": 80.0}))
        );
        // What zigbee2mqtt reports for these (its `ColorHSV.toXY`).
        for (x, y, hue, saturation) in [
            (0.7006, 0.2993, 0.0, 100.0),
            (0.1724, 0.7468, 120.0, 100.0),
            (0.1355, 0.0399, 240.0, 100.0),
            (0.4078, 0.3754, 30.0, 60.0),
            (0.2734, 0.3138, 200.0, 40.0),
            (0.3653, 0.2106, 300.0, 75.0),
            (0.3227, 0.329, 0.0, 0.0),
        ] {
            let got = color(json!({"x": x, "y": y})).unwrap();
            let near = |name: &str, want: f64| {
                let diff = (got[name].as_f64().unwrap() - want).abs();
                diff <= 1.0 || diff >= 359.0
            };
            assert!(near("saturation", saturation), "{x},{y}: {got}");
            assert!(saturation == 0.0 || near("hue", hue), "{x},{y}: {got}");
        }
        assert_eq!(color(json!({"x": 0.3, "y": 0})), None);
        assert_eq!(color(json!({"x": null, "y": null})), None);
        assert_eq!(color(json!(null)), None);
    }

    #[test]
    fn friendly_name_parsing() {
        assert_eq!(
            friendly_name_from_topic("zigbee2mqtt/kitchen-temp"),
            Some("kitchen-temp")
        );
        assert_eq!(
            friendly_name_from_topic("zigbee2mqtt/kitchen-temp/availability"),
            Some("kitchen-temp")
        );
        assert_eq!(friendly_name_from_topic("homeassistant/foo"), None);
    }
}

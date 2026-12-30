//! Door contacts, leak sensors and smoke alarms that send a fixed EV1527 code.
//!
//! Such a sensor sends a bare 24-bit number per event, with nothing in it that
//! says what the sensor is: the number one brand sends for "open" is "closed"
//! for another. So the settings say which code means what, and any other code
//! is only logged, which is also how you find a new sensor's codes. Neighbours'
//! sensors stay out of the registry that way.
//!
//! No host calls and no clock here, so all of it can be unit-tested.

use std::collections::BTreeMap;

use serde_json::Value;

/// `model` that our rtl_433 decoder (see README.md) puts on its messages.
pub const MODEL: &str = "EV1527";

/// How long an entity stays `true` after a sensor that never says "over".
pub const HOLD_SECONDS: u64 = 300;

/// A battery that hasn't been reported low for this long, while the sensor
/// does send, has been replaced.
const LOW_BATTERY_SECONDS: u64 = 24 * 3600;

/// What a code means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    Open,
    Closed,
    Wet,
    Dry,
    Smoke,
    Tamper,
    LowBattery,
}

impl Event {
    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "open" => Self::Open,
            "closed" => Self::Closed,
            "wet" => Self::Wet,
            "dry" => Self::Dry,
            "smoke" => Self::Smoke,
            "tamper" => Self::Tamper,
            "low" => Self::LowBattery,
            _ => return None,
        })
    }
}

/// One value to publish on `device.sdr433.<device>.<entity>.state`.
#[derive(Debug, Clone, PartialEq)]
pub struct Update {
    pub device: String,
    pub entity: &'static str,
    pub value: Value,
}

/// The configured sensors and what they last said.
#[derive(Debug, Default)]
pub struct Sensors {
    codes: BTreeMap<u32, (String, Event)>,
    /// `(device, entity)` that turn `false` by themselves → when. `None`
    /// until the sensor is heard or the first tick, `u64::MAX` when it is off.
    momentary: BTreeMap<(String, &'static str), Option<u64>>,
    low_battery: BTreeMap<String, u64>,
}

impl Sensors {
    /// Read the `sensors` setting:
    /// `front-door open=abcde7 closed=abcdec; cellar wet=12345a`.
    ///
    /// Sensors that can't be read are left out and returned as messages, so a
    /// typo in one doesn't silence a smoke alarm in another.
    pub fn parse(setting: &str) -> (Self, Vec<String>) {
        let mut sensors = Self::default();
        let mut problems = Vec::new();
        for entry in setting.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            if let Err(e) = sensors.add(entry) {
                problems.push(format!("`{entry}`: {e}"));
            }
        }
        (sensors, problems)
    }

    fn add(&mut self, entry: &str) -> Result<(), String> {
        let mut words = entry.split_whitespace();
        let name = words.next().unwrap_or_default();
        if name.is_empty() || crate::translator::sanitize(name) != name {
            return Err("the name may only have a-z, 0-9, - and _".to_owned());
        }
        if self.codes.values().any(|(device, _)| device == name) {
            return Err("the name is used twice".to_owned());
        }
        let mut codes = BTreeMap::new();
        for word in words {
            let (event, code) = word
                .split_once('=')
                .and_then(|(e, c)| Some((Event::parse(e)?, parse_code(c)?)))
                .ok_or_else(|| format!("can't read `{word}`"))?;
            if self.codes.contains_key(&code) || codes.insert(code, event).is_some() {
                return Err(format!("code {code:06x} is used twice"));
            }
        }
        if codes.is_empty() {
            return Err("no codes".to_owned());
        }
        for (code, event) in codes {
            self.codes.insert(code, (name.to_owned(), event));
        }
        for event in self.events_of(name) {
            if let (entity, _, true) = self.meaning(name, event) {
                self.momentary.insert((name.to_owned(), entity), None);
            }
        }
        Ok(())
    }

    fn events_of(&self, device: &str) -> Vec<Event> {
        let of_device = self.codes.values().filter(|(d, _)| d == device);
        of_device.map(|(_, event)| *event).collect()
    }

    /// `(entity, value, whether it ends by itself)`.
    fn meaning(&self, device: &str, event: Event) -> (&'static str, Value, bool) {
        let events = self.events_of(device);
        match event {
            // As zigbee2mqtt has it: true means closed.
            Event::Closed => ("contact", true.into(), false),
            Event::Open if events.contains(&Event::Closed) => ("contact", false.into(), false),
            // Nobody will tell us when the door closes, so don't claim to
            // know whether it is open.
            Event::Open => ("opened", true.into(), true),
            Event::Dry => ("water_leak", false.into(), false),
            Event::Wet => ("water_leak", true.into(), !events.contains(&Event::Dry)),
            Event::Smoke => ("smoke", true.into(), true),
            Event::Tamper => ("tamper", true.into(), true),
            Event::LowBattery => ("battery_ok", 0.into(), false),
        }
    }

    /// A code was heard. `None` if no sensor has it.
    pub fn heard(&mut self, code: u32, now: u64) -> Option<Vec<Update>> {
        let (device, event) = self.codes.get(&code)?.clone();
        let (entity, value, momentary) = self.meaning(&device, event);
        if momentary {
            self.momentary
                .insert((device.clone(), entity), Some(now + HOLD_SECONDS));
        }
        let mut updates = Vec::new();
        if event == Event::LowBattery {
            self.low_battery.insert(device.clone(), now);
        } else if self.events_of(&device).contains(&Event::LowBattery) {
            let low = self.low_battery.get(&device);
            if low.is_none_or(|at| now >= at + LOW_BATTERY_SECONDS) {
                updates.push(Update {
                    device: device.clone(),
                    entity: "battery_ok",
                    value: 1.into(),
                });
            }
        }
        updates.push(Update {
            device,
            entity,
            value,
        });
        Some(updates)
    }

    /// Timer tick: what is over by now. The first tick also returns everything
    /// not heard since the plugin started, because an alarm from before a
    /// restart would otherwise stay on.
    pub fn tick(&mut self, now: u64) -> Vec<Update> {
        let mut updates = Vec::new();
        for ((device, entity), until) in &mut self.momentary {
            if until.is_none_or(|t| t <= now) {
                *until = Some(u64::MAX);
                updates.push(Update {
                    device: device.clone(),
                    entity,
                    value: false.into(),
                });
            }
        }
        updates
    }
}

/// Six hex digits, with or without `0x`. All zeros is noise.
fn parse_code(text: &str) -> Option<u32> {
    let digits = text.strip_prefix("0x").unwrap_or(text);
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok().filter(|c| *c != 0)
}

/// The code in one of our decoder's messages; `None` for any other message.
pub fn code_in(envelope: &Value) -> Option<u32> {
    if envelope.get("model")?.as_str()? != MODEL {
        return None;
    }
    u32::try_from(envelope.get("code")?.as_u64()?).ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sensors(setting: &str) -> Sensors {
        let (sensors, problems) = Sensors::parse(setting);
        assert_eq!(problems, Vec::<String>::new());
        sensors
    }

    fn update(device: &str, entity: &'static str, value: impl Into<Value>) -> Update {
        Update {
            device: device.to_owned(),
            entity,
            value: value.into(),
        }
    }

    #[test]
    fn code_from_a_real_rtl_433_message() {
        // Output of rtl_433 with the README's decoder for a generated signal.
        let envelope = json!({"time": "2026-12-30 23:30:00", "model": "EV1527", "count": 15,
            "num_rows": 15, "len": 25, "data": "abcde70", "code": 11_259_367});
        assert_eq!(code_in(&envelope), Some(0xabcde7));
        assert_eq!(code_in(&json!({"model": "Acurite-Tower", "code": 5})), None);
    }

    #[test]
    fn door_that_reports_both_ways() {
        let mut s = sensors("front-door open=abcde7 closed=0xABCDEC");
        assert_eq!(s.tick(0), []);
        assert_eq!(
            s.heard(0xabcde7, 10).unwrap(),
            [update("front-door", "contact", false)]
        );
        // An open door stays open, however long it takes.
        assert_eq!(s.tick(100_000), []);
        assert_eq!(
            s.heard(0xabcdec, 100_000).unwrap(),
            [update("front-door", "contact", true)]
        );
    }

    #[test]
    fn door_that_only_reports_opening() {
        let mut s = sensors("shed open=abcde7");
        assert_eq!(s.tick(0), [update("shed", "opened", false)]);
        assert_eq!(
            s.heard(0xabcde7, 10).unwrap(),
            [update("shed", "opened", true)]
        );
        assert_eq!(s.tick(10 + HOLD_SECONDS - 1), []);
        assert_eq!(s.tick(10 + HOLD_SECONDS), [update("shed", "opened", false)]);
        assert_eq!(s.tick(100_000), []);
    }

    #[test]
    fn alarm_lasts_until_the_sensor_has_been_quiet() {
        let mut s = sensors("cellar wet=12345a; hall smoke=54321f");
        assert_eq!(
            s.tick(0),
            [
                update("cellar", "water_leak", false),
                update("hall", "smoke", false)
            ]
        );
        s.heard(0x54321f, 100).unwrap();
        assert_eq!(
            s.heard(0x54321f, 300).unwrap(),
            [update("hall", "smoke", true)]
        );
        assert_eq!(s.tick(100 + HOLD_SECONDS), []);
        assert_eq!(s.tick(300 + HOLD_SECONDS), [update("hall", "smoke", false)]);
    }

    #[test]
    fn an_alarm_heard_before_the_first_tick_is_kept() {
        let mut s = sensors("hall smoke=54321f");
        s.heard(0x54321f, 0).unwrap();
        assert_eq!(s.tick(1), []);
    }

    #[test]
    fn leak_sensor_that_reports_dry_stays_wet_until_then() {
        let mut s = sensors("cellar wet=12345a dry=12345b");
        s.heard(0x12345a, 0).unwrap();
        assert_eq!(s.tick(100_000), []);
        assert_eq!(
            s.heard(0x12345b, 1).unwrap(),
            [update("cellar", "water_leak", false)]
        );
    }

    #[test]
    fn low_battery_lasts_until_a_day_without_it() {
        let mut s = sensors("door open=abcde7 closed=abcdec low=abcded");
        let low = update("door", "battery_ok", 0);
        assert_eq!(s.heard(0xabcded, 0).unwrap(), [low]);
        let open = update("door", "contact", false);
        assert_eq!(s.heard(0xabcde7, 60).unwrap(), [open.clone()]);
        assert_eq!(
            s.heard(0xabcde7, LOW_BATTERY_SECONDS).unwrap(),
            [update("door", "battery_ok", 1), open]
        );
    }

    #[test]
    fn unknown_code_is_nobodys() {
        assert_eq!(sensors("door open=abcde7").heard(0x111111, 0), None);
        assert_eq!(Sensors::default().heard(0x111111, 0), None);
    }

    #[test]
    fn one_bad_sensor_does_not_silence_the_others() {
        let (mut s, problems) = Sensors::parse(
            "Door open=abcde7; a open=xyz; b; c opened=abcde7; d open=abcde7 closed=abcde7;
             hall smoke=54321f; hall wet=12345a; e wet=54321f",
        );
        assert_eq!(problems.len(), 7, "{problems:?}");
        assert!(s.heard(0x54321f, 0).is_some());
        for code in [0xabcde7, 0x12345a] {
            assert!(s.heard(code, 0).is_none());
        }
    }
}

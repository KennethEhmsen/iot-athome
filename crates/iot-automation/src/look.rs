//! How a lamp looks: what it reports, and what we want it to.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The entities that make up a look.
pub const ENTITIES: [&str; 3] = ["switch", "brightness", "color"];

/// Lamps round, so a report this close to the target counts as it.
const BRIGHTNESS_TOLERANCE: f64 = 3.0;
const HUE_TOLERANCE: f64 = 10.0;
const SATURATION_TOLERANCE: f64 = 5.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
pub struct Look {
    pub on: Option<bool>,
    pub brightness: Option<f64>,
    /// Hue and saturation.
    pub color: Option<(f64, f64)>,
}

impl Look {
    /// Take in a state report. Returns whether `entity` is part of a look.
    pub fn learn(&mut self, entity: &str, value: &Value) -> bool {
        match entity {
            "switch" => self.on = value.as_bool().or(self.on),
            "brightness" => self.brightness = value.as_f64().or(self.brightness),
            "color" => {
                let part = |name: &str| value.get(name).and_then(Value::as_f64);
                self.color = part("hue").zip(part("saturation")).or(self.color);
            }
            _ => return false,
        }
        true
    }

    #[must_use]
    pub fn switch_fits(&self, want: &Self) -> bool {
        want.on.is_none() || self.on.is_none() || self.on == want.on
    }

    /// Is this what `want` asks for? Unknown parts fit.
    #[must_use]
    pub fn fits(&self, want: &Self) -> bool {
        // A lamp that is off may still report the brightness it will have.
        let off = self.on == Some(false);
        let brightness = match (self.brightness, want.brightness) {
            (Some(a), Some(b)) => (a - b).abs() <= BRIGHTNESS_TOLERANCE,
            _ => true,
        };
        let color = match (self.color, want.color) {
            (Some((h1, s1)), Some((h2, s2))) => {
                let turn = (h1 - h2).rem_euclid(360.0);
                (s1 - s2).abs() <= SATURATION_TOLERANCE
                    // The less colour, the less the hue means.
                    && (turn.min(360.0 - turn) <= HUE_TOLERANCE || s2 <= SATURATION_TOLERANCE)
            }
            _ => true,
        };
        self.switch_fits(want) && (off || (brightness && color))
    }
}

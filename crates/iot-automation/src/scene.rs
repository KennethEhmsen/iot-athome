//! Scenes: lamps and how each of them should look, set together.
//!
//! ```yaml
//! id: film
//! name: Film
//! icon: television
//! room: stue
//! transition: 2s
//! lights:
//!   zigbee2mqtt/stue-loft: { on: false }
//!   zigbee2mqtt/stue-lampe: { brightness: 15, color: { hue: 30, saturation: 70 } }
//! ```
//!
//! A scene has no triggers. A person, a voice command or a rule starts it, and
//! [`crate::core::Core`] carries it out.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::dir::{valid_id, Item};
use crate::look::Look;
use crate::rule::{Color, Light, RawLight};
use crate::time::Span;

/// What the house is doing. Rules can ask for it and wake on it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HouseMode {
    #[default]
    Home,
    Away,
    Night,
}

impl HouseMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Away => "away",
            Self::Night => "night",
        }
    }
}

impl std::str::FromStr for HouseMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        [Self::Home, Self::Away, Self::Night]
            .into_iter()
            .find(|m| m.as_str() == s)
            .ok_or_else(|| format!("`{s}` is not home, away or night"))
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    /// Only a new scene in the panel may leave it out.
    #[serde(default)]
    pub id: String,
    pub name: String,
    /// An icon in the panel's icon set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// Where the panel shows it. Without one, it is for the whole house.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<Span>,
    /// Also set the house mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub house: Option<HouseMode>,
    /// By `<plugin>/<device>`.
    #[serde(default)]
    pub lights: BTreeMap<String, Setting>,
}

/// How one lamp should look. On, unless it says `on: false`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    /// Percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
}

impl Setting {
    /// The setting that gives a lamp the look it has now. `None` if it hasn't
    /// said whether it's on.
    #[must_use]
    pub fn from_look(look: &Look) -> Option<Self> {
        let on = look.on?;
        Some(if on {
            Self {
                on: Some(true),
                // A lamp may report 0 % when it is barely on.
                brightness: look.brightness.map(|b| b.clamp(1.0, 100.0)),
                color: look
                    .color
                    .map(|(hue, saturation)| Color { hue, saturation }),
            }
        } else {
            Self {
                on: Some(false),
                ..Self::default()
            }
        })
    }

    #[must_use]
    pub fn look(&self) -> Look {
        Look {
            on: Some(self.on.unwrap_or(true)),
            brightness: self.brightness,
            color: self.color.map(|c| (c.hue, c.saturation)),
        }
    }

    /// The command that gives `light` this look.
    ///
    /// # Errors
    /// Says what is wrong with the light or the setting.
    pub fn command(&self, light: &str, transition: Option<Span>) -> Result<Light, String> {
        let raw = RawLight {
            target: light.to_owned(),
            on: Some(self.on.unwrap_or(true)),
            brightness: self.brightness,
            color: self.color,
            transition,
        };
        Light::try_from(raw).map_err(|e| format!("{light}: {e}"))
    }
}

impl Scene {
    /// # Errors
    /// Says what is wrong, for the person who wrote it.
    pub fn check(&self) -> Result<(), String> {
        if !valid_id(&self.id) {
            return Err(format!(
                "`{}` is not a scene id: use a-z, 0-9 and -",
                self.id
            ));
        }
        if self.name.trim().is_empty() || self.name.chars().count() > 40 {
            return Err("a scene name has 1-40 characters".into());
        }
        if self.lights.is_empty() && self.house.is_none() {
            return Err("choose at least one light".into());
        }
        for (light, setting) in &self.lights {
            setting.command(light, self.transition)?;
        }
        Ok(())
    }

    /// Is this the scene someone called `spoken`?
    #[must_use]
    pub fn is_called(&self, spoken: &str) -> bool {
        let spoken = iot_core::slug(spoken, "");
        !spoken.is_empty() && (self.id == spoken || iot_core::slug(&self.name, "") == spoken)
    }
}

impl Item for Scene {
    type Error = String;

    fn read(path: &std::path::Path) -> Result<Self, String> {
        let yaml = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let scene: Self = serde_yaml::from_str(&yaml).map_err(|e| e.to_string())?;
        scene.check()?;
        Ok(scene)
    }

    fn id(&self) -> &str {
        &self.id
    }
}

/// How a scene is doing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    /// The lamps look like it now.
    pub active: bool,
    /// Lamps that didn't answer when it was last started.
    pub silent: Vec<String>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_scene_says_why() {
        for (rest, message) in [
            ("lights: {}", "at least one light"),
            ("lights: { matter/l: { on: true } }", "matter/l"),
            (
                "lights: { zigbee2mqtt/l: { on: false, brightness: 5 } }",
                "off has no brightness",
            ),
            (
                "lights: { zigbee2mqtt/l: { brightness: 101 } }",
                "1-100 percent",
            ),
        ] {
            let yaml = format!("id: a\nname: A\n{rest}");
            let scene: Scene = serde_yaml::from_str(&yaml).unwrap();
            let got = scene.check().unwrap_err();
            assert!(got.contains(message), "{got}");
        }
    }

    #[test]
    fn shipped_examples_load() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/scenes");
        for file in ["film.yaml", "good-night.yaml"] {
            Scene::read(&std::path::Path::new(dir).join(file)).unwrap();
        }
    }

    #[test]
    fn a_spoken_name_finds_its_scene() {
        let yaml = "id: film-2\nname: Film på sofaen\nhouse: home\nlights: {}";
        let scene: Scene = serde_yaml::from_str(yaml).unwrap();
        scene.check().unwrap();
        assert!(scene.is_called("film på sofaen") && scene.is_called("Film 2"));
        assert!(!scene.is_called("film") && !scene.is_called("?"));
    }
}

//! Room light: on when someone comes into a dark room, off when it is empty,
//! hands off when a person has touched a lamp.
//!
//! ```text
//!            someone, dark            empty for off_after
//!   Empty ──────────────────► Auto ─────────────────────► Dimming
//!     ▲                        ▲ ▲          someone          │ │
//!     │                        │ └───────────────────────────┘ │
//!     └────────────────────────┼───────────────────────────────┘
//!     ▲                        │ a lamp changed, and not by us (any state)
//!     │ empty long enough      ▼
//!     └───────────────────── Manual
//! ```
//!
//! [`Room`] is the state machine for one room. It sends nothing itself: every
//! call returns the commands to send, and the caller passes in the time.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::dir::Item;
use crate::rule::light_target;
use crate::time::{ClockTime, Span};

/// How long a lamp gets to report what it was asked for, on top of the
/// transition. Then it is asked once more.
const CONFIRM_WITHIN: TimeDelta = TimeDelta::seconds(3);

/// Lamps round, so a report this close to the target counts as it.
const BRIGHTNESS_TOLERANCE: f64 = 3.0;
const HUE_TOLERANCE: f64 = 10.0;
const SATURATION_TOLERANCE: f64 = 5.0;

/// A sensor that has been silent this long no longer keeps the light on.
const SENSOR_TIMEOUT: TimeDelta = TimeDelta::hours(4);

/// Below this the sun gives a room no useful light, in degrees.
const DARK_SUN: f64 = 3.0;

/// Fades look right and are over before anyone waits for them.
const FADE_ON: i64 = 1;
const FADE_OFF: i64 = 3;

/// The settings, as written in `<room>.yaml`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The room's id in the registry.
    pub room: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Motion and presence sensors: the subjects of their states.
    pub occupied_by: Vec<String>,
    /// `<plugin>/<device>`
    pub lights: Vec<String>,
    /// `false` turns the light on in daylight, too.
    #[serde(default = "yes")]
    pub only_when_dark: bool,
    /// The subject of a light sensor's state. Without one, the sun decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lux: Option<String>,
    /// Lux.
    #[serde(default = "dark_below")]
    pub dark_below: f64,
    #[serde(default = "off_after")]
    pub off_after: Span,
    /// A dimmed warning before the light goes off. `null`: none.
    #[serde(default = "dim_before_off")]
    pub dim_before_off: Option<Span>,
    /// How long an empty room keeps light that a person turned on.
    #[serde(default = "manual_hold")]
    pub manual_hold: Span,
    /// Brightness by time of day. Each lasts until the next one.
    #[serde(default = "levels")]
    pub levels: Vec<Level>,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Level {
    pub from: ClockTime,
    /// Percent.
    pub brightness: f64,
}

const fn yes() -> bool {
    true
}
const fn dark_below() -> f64 {
    40.0
}
const fn off_after() -> Span {
    Span(TimeDelta::minutes(5))
}
#[allow(clippy::unnecessary_wraps)] // the field's type
const fn dim_before_off() -> Option<Span> {
    Some(Span(TimeDelta::seconds(30)))
}
const fn manual_hold() -> Span {
    Span(TimeDelta::minutes(60))
}
fn levels() -> Vec<Level> {
    vec![Level {
        from: ClockTime(NaiveTime::MIN),
        brightness: 80.0,
    }]
}

impl Item for Config {
    type Error = String;

    fn read(path: &std::path::Path) -> Result<Self, String> {
        let yaml = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let config: Self = serde_yaml::from_str(&yaml).map_err(|e| e.to_string())?;
        config.check()?;
        Ok(config)
    }

    fn id(&self) -> &str {
        &self.room
    }
}

/// Room ids name files and bus subjects.
#[must_use]
pub fn valid_room_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

impl Config {
    /// # Errors
    /// Says what is wrong, for the person who wrote it.
    pub fn check(&self) -> Result<(), String> {
        if !valid_room_id(&self.room) {
            return Err(format!(
                "`{}` is not a room id: use a-z, 0-9 and -",
                self.room
            ));
        }
        if self.occupied_by.is_empty() {
            return Err("choose at least one motion or presence sensor".into());
        }
        if self.lights.is_empty() {
            return Err("choose at least one light".into());
        }
        for subject in self.occupied_by.iter().chain(&self.lux) {
            let parts: Vec<_> = subject.split('.').collect();
            let state = parts.len() == 5 && parts[0] == "device" && parts[4] == "state";
            if !state || parts.iter().any(|p| p.is_empty() || p.contains(['*', '>'])) {
                return Err(format!(
                    "`{subject}` is not device.<plugin>.<device>.<entity>.state"
                ));
            }
        }
        for light in &self.lights {
            light_target(light)?;
        }
        if self.levels.is_empty() {
            return Err("set at least one brightness level".into());
        }
        if let Some(bad) = self
            .levels
            .iter()
            .find(|l| !(1.0..=100.0).contains(&l.brightness))
        {
            return Err(format!(
                "brightness is 1-100 percent, got {}",
                bad.brightness
            ));
        }
        Ok(())
    }

    /// The light and entity that `subject` reports on, if it's in this room.
    pub fn light_entity<'a>(&'a self, subject: &'a str) -> Option<(&'a str, &'a str)> {
        let rest = subject.strip_prefix("device.")?.strip_suffix(".state")?;
        let (device, entity) = rest.rsplit_once('.')?;
        let light = self
            .lights
            .iter()
            .find(|l| l.split_once('/') == device.split_once('.'))?;
        Some((light, entity))
    }

    /// Does the state on `subject` matter to this room?
    #[must_use]
    pub fn watches(&self, subject: &str) -> bool {
        self.occupied_by.iter().any(|s| s == subject)
            || self.lux.as_deref() == Some(subject)
            || self.light_entity(subject).is_some()
    }

    /// The brightness for a time of day.
    fn level(&self, now: NaiveTime) -> f64 {
        // Before the day's first level, yesterday's last one still counts.
        let latest = |levels: &mut dyn Iterator<Item = &Level>| {
            levels.max_by_key(|l| l.from).map(|l| l.brightness)
        };
        latest(&mut self.levels.iter().filter(|l| l.from.0 <= now))
            .or_else(|| latest(&mut self.levels.iter()))
            .unwrap_or(100.0)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// The light is off, and comes on by itself.
    #[default]
    Empty,
    /// We turned it on.
    Auto,
    /// The room is empty and the light is about to go off.
    Dimming,
    /// A person, a rule or a scene decided. Hands off until the room is empty.
    Manual,
}

/// What survives a restart.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct State {
    pub phase: Phase,
    /// When `phase` began.
    pub since: DateTime<Utc>,
    /// `None` while someone is in the room.
    pub empty_since: Option<DateTime<Utc>>,
    /// The brightness we turned the light on at.
    level: f64,
    lights: BTreeMap<String, Lamp>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
struct Lamp {
    /// What it last reported.
    seen: Look,
    /// What it should report if nobody touches it. `None` until it has
    /// reported.
    want: Option<Look>,
    /// Waiting for it to do what we asked, until then.
    pending: Option<Pending>,
    /// It didn't do what we last asked.
    #[serde(default)]
    silent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
struct Pending {
    until: DateTime<Utc>,
    transition: i64,
    confirmed: bool,
    retried: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
struct Look {
    on: Option<bool>,
    brightness: Option<f64>,
    /// Hue and saturation.
    color: Option<(f64, f64)>,
}

impl Look {
    fn switch_fits(&self, want: &Self) -> bool {
        want.on.is_none() || self.on.is_none() || self.on == want.on
    }

    /// Is this what `want` asks for? Unknown parts fit.
    fn fits(&self, want: &Self) -> bool {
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

/// A `light` command to send.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    /// `<plugin>/<device>`
    pub light: String,
    pub on: bool,
    pub brightness: Option<f64>,
    /// Seconds.
    pub transition: i64,
}

impl Command {
    /// The bus subject and JSON payload.
    #[must_use]
    pub fn message(&self) -> (String, Value) {
        let mut value = json!({ "on": self.on, "transition": self.transition });
        if let Some(percent) = self.brightness {
            value["brightness"] = percent.into();
        }
        (
            format!("cmd.{}.light", self.light.replace('/', ".")),
            json!({ "action": "apply", "value": value }),
        )
    }
}

/// What a room needs to know about the world.
#[derive(Debug, Clone, Copy)]
pub struct Surroundings {
    pub now: DateTime<Utc>,
    /// On the wall clock.
    pub time: NaiveTime,
    pub occupied: bool,
    pub lux: Option<f64>,
    /// Degrees; `None` without a location.
    pub sun: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub phase: Phase,
    pub since: DateTime<Utc>,
    pub occupied: bool,
    /// `null` if nothing can tell.
    pub dark: Option<bool>,
    pub light_on: bool,
    /// When the light goes off if nothing happens.
    pub off_at: Option<DateTime<Utc>>,
    /// Lamps that didn't do what they were last asked.
    pub silent: Vec<String>,
}

/// A step the room took, for the trace.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    pub commands: Vec<Command>,
    /// Why the phase changed.
    pub reason: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub struct Room {
    pub config: Config,
    pub state: State,
}

impl Room {
    /// Start or continue with `state`, as saved before.
    #[must_use]
    pub fn new(config: Config, state: Option<State>, now: DateTime<Utc>) -> Self {
        let mut state = state.unwrap_or_else(|| State {
            since: now,
            // Until a sensor says otherwise.
            empty_since: Some(now),
            ..State::default()
        });
        state.lights.retain(|l, _| config.lights.contains(l));
        for light in &config.lights {
            state.lights.entry(light.clone()).or_default();
        }
        Self { config, state }
    }

    /// Is the room dark enough for light? `None` if nothing can tell.
    fn dark(&self, at: &Surroundings) -> Option<bool> {
        if !self.config.only_when_dark {
            return Some(true);
        }
        at.lux
            .map(|lux| lux < self.config.dark_below)
            .or_else(|| at.sun.map(|degrees| degrees < DARK_SUN))
    }

    fn silent(&self) -> Vec<String> {
        self.state
            .lights
            .iter()
            .filter(|(_, l)| l.silent)
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// When the light goes off if nothing happens.
    fn off_at(&self) -> Option<DateTime<Utc>> {
        let empty = self.state.empty_since?;
        match self.state.phase {
            Phase::Empty => None,
            Phase::Auto => Some(empty + self.config.off_after.0 + self.dim_time()),
            Phase::Dimming => Some(self.state.since + self.dim_time()),
            Phase::Manual => self
                .any_on()
                .then(|| empty.max(self.state.since) + self.config.manual_hold.0),
        }
    }

    /// What the panel shows.
    #[must_use]
    pub fn status(&self, at: &Surroundings) -> Status {
        Status {
            phase: self.state.phase,
            since: self.state.since,
            occupied: at.occupied,
            dark: self.dark(at),
            light_on: self.any_on(),
            off_at: self.off_at(),
            silent: self.silent(),
        }
    }

    fn any_on(&self) -> bool {
        self.state.lights.values().any(|l| l.seen.on == Some(true))
    }

    fn dim_time(&self) -> TimeDelta {
        let dimmable = self
            .state
            .lights
            .values()
            .any(|l| l.seen.brightness.is_some());
        self.config
            .dim_before_off
            .filter(|_| dimmable)
            .map_or_else(TimeDelta::zero, |d| d.0)
    }

    /// A lamp of this room reported `entity`. Unless we asked for it, a
    /// person did it.
    pub fn on_report(
        &mut self,
        light: &str,
        entity: &str,
        value: &Value,
        now: DateTime<Utc>,
    ) -> Outcome {
        let Some(lamp) = self.state.lights.get_mut(light) else {
            return Outcome::default();
        };
        match entity {
            "switch" => lamp.seen.on = value.as_bool().or(lamp.seen.on),
            "brightness" => lamp.seen.brightness = value.as_f64().or(lamp.seen.brightness),
            "color" => {
                let part = |name: &str| value.get(name).and_then(Value::as_f64);
                lamp.seen.color = part("hue").zip(part("saturation")).or(lamp.seen.color);
            }
            _ => return Outcome::default(),
        }
        let first = lamp.want.and_then(|w| w.on).is_none();
        let want = lamp.want.get_or_insert(lamp.seen);
        // Parts nobody asked for are whatever they were first.
        want.on = want.on.or(lamp.seen.on);
        want.brightness = want.brightness.or(lamp.seen.brightness);
        want.color = want.color.or(lamp.seen.color);

        let touched = if let Some(pending) = &mut lamp.pending {
            // It may pass through other values on the way. Turning it the
            // other way after it obeyed is no part of that.
            let undone = pending.confirmed && !lamp.seen.switch_fits(want);
            pending.confirmed |= lamp.seen.fits(want);
            if pending.confirmed && !undone {
                lamp.silent = false;
            }
            undone
        } else if first {
            // The first time we hear of it. On, someone turned it on.
            lamp.seen.on == Some(true) && self.state.phase == Phase::Empty
        } else {
            !lamp.seen.fits(want)
        };
        if !touched {
            return Outcome::default();
        }
        lamp.want = Some(lamp.seen);
        lamp.pending = None;
        lamp.silent = false;
        for lamp in self.state.lights.values_mut() {
            lamp.pending = None;
            lamp.want = Some(lamp.seen);
        }
        self.enter(Phase::Manual, now);
        Outcome {
            commands: Vec::new(),
            reason: Some("a light was changed by someone else"),
        }
    }

    fn enter(&mut self, phase: Phase, now: DateTime<Utc>) {
        self.state.phase = phase;
        self.state.since = now;
    }

    /// Look at the room again. Call when a sensor has reported, and every
    /// second.
    pub fn step(&mut self, at: &Surroundings) -> Outcome {
        let now = at.now;
        if at.occupied {
            self.state.empty_since = None;
        } else {
            self.state.empty_since.get_or_insert(now);
        }
        let empty_for = self.state.empty_since.map(|since| now - since);
        let empty = |span: TimeDelta| empty_for.is_some_and(|d| d >= span);

        let (commands, reason) = match self.state.phase {
            Phase::Empty if at.occupied && self.dark(at) == Some(true) => {
                self.state.level = self.config.level(at.time);
                self.enter(Phase::Auto, now);
                let level = self.state.level;
                (
                    self.set_all(true, level, FADE_ON, now),
                    Some("someone is in the room and it is dark"),
                )
            }
            Phase::Auto if empty(self.config.off_after.0) => {
                if self.dim_time() > TimeDelta::zero() {
                    self.enter(Phase::Dimming, now);
                    let dimmed = (self.state.level / 3.0).round().max(1.0);
                    (
                        self.set_all(true, dimmed, FADE_OFF, now),
                        Some("the room is empty; about to turn off"),
                    )
                } else {
                    self.turn_off(now)
                }
            }
            Phase::Dimming if at.occupied => {
                self.enter(Phase::Auto, now);
                let level = self.state.level;
                (
                    self.set_all(true, level, FADE_ON, now),
                    Some("someone came back"),
                )
            }
            Phase::Dimming if now - self.state.since >= self.dim_time() => self.turn_off(now),
            Phase::Manual if self.any_on() => {
                if self.off_at().is_some_and(|due| due <= now) {
                    self.turn_off(now)
                } else {
                    (Vec::new(), None)
                }
            }
            Phase::Manual if empty(self.config.off_after.0) => {
                self.enter(Phase::Empty, now);
                (Vec::new(), Some("the room is empty; automatic again"))
            }
            _ => (Vec::new(), None),
        };
        let mut commands = commands;
        commands.extend(self.follow_up(now));
        Outcome { commands, reason }
    }

    fn turn_off(&mut self, now: DateTime<Utc>) -> (Vec<Command>, Option<&'static str>) {
        self.enter(Phase::Empty, now);
        (
            self.set_all(false, 0.0, FADE_OFF, now),
            Some("the room is empty"),
        )
    }

    fn set_all(
        &mut self,
        on: bool,
        brightness: f64,
        transition: i64,
        now: DateTime<Utc>,
    ) -> Vec<Command> {
        let mut commands = Vec::new();
        for (name, lamp) in &mut self.state.lights {
            // Something that has never reported a brightness can't dim.
            let dimmable = lamp.seen.brightness.is_some();
            let want = Look {
                on: Some(on),
                brightness: if on && dimmable {
                    Some(brightness)
                } else {
                    None
                },
                color: lamp.seen.color,
            };
            lamp.want = Some(want);
            lamp.pending = Some(Pending {
                until: now + CONFIRM_WITHIN + TimeDelta::seconds(transition),
                transition,
                confirmed: false,
                retried: false,
            });
            commands.push(command(name, &want, transition));
        }
        commands
    }

    /// Ask lamps that didn't answer once more, then leave them.
    fn follow_up(&mut self, now: DateTime<Utc>) -> Vec<Command> {
        let mut commands = Vec::new();
        for (name, lamp) in &mut self.state.lights {
            let (Some(want), Some(pending)) = (lamp.want, &mut lamp.pending) else {
                continue;
            };
            if now < pending.until {
                continue;
            }
            if lamp.seen.fits(&want) && lamp.seen.on == want.on {
                // What it settled on is what we compare with from now on.
                lamp.want = Some(lamp.seen);
                lamp.pending = None;
                lamp.silent = false;
            } else if pending.confirmed || pending.retried {
                // It obeyed and drifted, or it never obeyed. Either way, only
                // a new change is news.
                lamp.silent = !pending.confirmed;
                lamp.want = Some(lamp.seen);
                lamp.pending = None;
            } else {
                pending.retried = true;
                pending.until = now + CONFIRM_WITHIN + TimeDelta::seconds(pending.transition);
                commands.push(command(name, &want, pending.transition));
            }
        }
        commands
    }
}

fn command(light: &str, want: &Look, transition: i64) -> Command {
    Command {
        light: light.to_owned(),
        on: want.on == Some(true),
        brightness: want.brightness,
        transition,
    }
}

/// Does a sensor's last report say that someone is there?
#[must_use]
pub fn occupied(value: &Value, at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    value.as_bool() == Some(true) && now - at < SENSOR_TIMEOUT
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::float_cmp)]
mod tests {
    use super::*;

    const LAMP: &str = "zigbee2mqtt/lamp";

    /// A room with one lamp that does what it is told.
    struct Sim {
        room: Room,
        at: Surroundings,
        /// Commands since last asked, as `on 80` or `off`.
        sent: Vec<String>,
        obedient: bool,
    }

    impl Sim {
        fn new(extra: &str) -> Self {
            let config: Config = serde_yaml::from_str(&format!(
                "room: stue\noccupied_by: [device.z.pir.occupancy.state]\nlights: [{LAMP}]\n{extra}"
            ))
            .unwrap();
            config.check().unwrap();
            let now = "2026-12-30T17:00:00Z".parse().unwrap();
            let mut sim = Self {
                room: Room::new(config, None, now),
                at: Surroundings {
                    now,
                    time: NaiveTime::from_hms_opt(18, 0, 0).unwrap(),
                    occupied: false,
                    lux: Some(5.0),
                    sun: None,
                },
                sent: Vec::new(),
                obedient: true,
            };
            sim.report("brightness", 50.0);
            sim.report("switch", false);
            sim.pass(600);
            assert_eq!(sim.phase(), Phase::Empty);
            sim
        }

        fn phase(&self) -> Phase {
            self.room.state.phase
        }

        fn report(&mut self, entity: &str, value: impl Into<Value>) {
            let outcome = self
                .room
                .on_report(LAMP, entity, &value.into(), self.at.now);
            assert!(outcome.commands.is_empty(), "never fights a person");
        }

        fn step(&mut self) {
            for c in self.room.step(&self.at).commands {
                self.sent.push(if c.on {
                    format!("on {}", c.brightness.unwrap_or(-1.0))
                } else {
                    "off".into()
                });
                if self.obedient {
                    if let Some(b) = c.brightness {
                        self.report("brightness", b);
                    }
                    self.report("switch", c.on);
                }
            }
        }

        fn pass(&mut self, seconds: i64) {
            for _ in 0..seconds {
                self.at.now += TimeDelta::seconds(1);
                self.step();
            }
        }

        fn motion(&mut self, occupied: bool) {
            self.at.occupied = occupied;
            self.step();
        }

        fn sent(&mut self) -> Vec<String> {
            std::mem::take(&mut self.sent)
        }

        /// Save and load, as a restart does.
        fn restart(&mut self) {
            let saved = serde_json::to_string(&self.room.state).unwrap();
            let state = serde_json::from_str(&saved).unwrap();
            self.room = Room::new(self.room.config.clone(), Some(state), self.at.now);
        }
    }

    #[test]
    fn on_when_someone_comes_and_off_when_the_room_is_empty() {
        let mut sim = Sim::new("");
        sim.motion(true);
        assert_eq!(sim.sent(), ["on 80"]);
        sim.pass(3600);
        assert!(sim.sent().is_empty(), "as long as someone is there");
        sim.motion(false);
        sim.pass(299);
        assert!(sim.sent().is_empty());
        sim.pass(1);
        assert_eq!(sim.sent(), ["on 27"], "the warning");
        assert_eq!(sim.phase(), Phase::Dimming);
        sim.pass(30);
        assert_eq!(sim.sent(), ["off"]);
        assert_eq!(sim.phase(), Phase::Empty);
    }

    #[test]
    fn moving_during_the_warning_brings_the_light_back() {
        let mut sim = Sim::new("");
        sim.motion(true);
        sim.motion(false);
        sim.pass(310);
        sim.sent();
        sim.motion(true);
        assert_eq!(sim.sent(), ["on 80"]);
        assert_eq!(sim.phase(), Phase::Auto);
    }

    #[test]
    fn stays_off_in_daylight_until_it_gets_dark() {
        let mut sim = Sim::new("");
        sim.at.lux = Some(200.0);
        sim.motion(true);
        sim.pass(60);
        assert!(sim.sent().is_empty());
        sim.at.lux = Some(39.0);
        sim.step();
        assert_eq!(sim.sent(), ["on 80"]);
        // The lamp lights the room up. That's no reason to turn it off.
        sim.at.lux = Some(300.0);
        sim.pass(3600);
        assert!(sim.sent().is_empty());
    }

    #[test]
    fn the_sun_decides_without_a_light_sensor() {
        let mut sim = Sim::new("");
        sim.at.lux = None;
        sim.motion(true);
        assert!(sim.sent().is_empty(), "nothing can tell, so leave it");
        sim.at.sun = Some(20.0);
        sim.step();
        assert!(sim.sent().is_empty());
        sim.at.sun = Some(2.0);
        sim.step();
        assert_eq!(sim.sent(), ["on 80"]);
    }

    #[test]
    fn turned_off_by_hand_it_stays_off_until_the_room_has_been_empty() {
        let mut sim = Sim::new("");
        sim.motion(true);
        sim.pass(60);
        sim.report("switch", false);
        assert_eq!(sim.phase(), Phase::Manual);
        sim.sent();
        sim.motion(false);
        sim.pass(200);
        sim.motion(true);
        sim.pass(3600);
        assert!(sim.sent().is_empty());
        sim.motion(false);
        sim.pass(300);
        sim.motion(true);
        assert_eq!(sim.sent(), ["on 80"]);
    }

    #[test]
    fn turned_off_by_hand_right_after_it_came_on() {
        let mut sim = Sim::new("");
        sim.motion(true);
        sim.pass(1);
        sim.report("switch", false);
        sim.sent();
        sim.pass(60);
        assert!(sim.sent().is_empty());
        assert_eq!(sim.phase(), Phase::Manual);
    }

    #[test]
    fn light_a_person_set_is_kept_for_an_hour() {
        for touch in ["on", "dim", "color"] {
            let mut sim = Sim::new("");
            if touch == "on" {
                sim.report("switch", true);
            } else {
                sim.report("color", json!({"hue": 30, "saturation": 60}));
                sim.motion(true);
                sim.pass(60);
                if touch == "dim" {
                    sim.report("brightness", 20);
                } else {
                    sim.report("color", json!({"hue": 200, "saturation": 60}));
                }
            }
            assert_eq!(sim.phase(), Phase::Manual, "{touch}");
            sim.motion(true);
            sim.sent();
            sim.motion(false);
            sim.pass(3599);
            assert!(sim.sent().is_empty(), "{touch}");
            sim.pass(1);
            assert_eq!(sim.sent(), ["off"], "{touch}");
            assert_eq!(sim.phase(), Phase::Empty);
        }
    }

    #[test]
    fn values_on_the_way_are_not_a_person() {
        let mut sim = Sim::new("");
        sim.obedient = false;
        sim.motion(true);
        for brightness in [50.0, 60.0, 79.0] {
            sim.report("brightness", brightness);
        }
        sim.report("switch", true);
        sim.report("brightness", 60.0);
        sim.report("brightness", 81.0);
        sim.pass(10);
        // It says so again and again.
        sim.report("brightness", 81.0);
        sim.report("switch", true);
        assert_eq!(sim.phase(), Phase::Auto);
        assert_eq!(sim.sent(), ["on 80"]);
    }

    #[test]
    fn a_lamp_that_does_not_answer_is_asked_twice() {
        let mut sim = Sim::new("");
        sim.obedient = false;
        sim.motion(true);
        sim.pass(3);
        assert_eq!(sim.sent(), ["on 80"]);
        sim.pass(60);
        assert_eq!(sim.sent(), ["on 80"]);
        assert_eq!(sim.room.silent(), [LAMP]);
        // It repeats its old state, which is nobody's doing.
        sim.report("switch", false);
        assert_eq!(sim.phase(), Phase::Auto);
    }

    #[test]
    fn every_state_survives_a_restart() {
        let mut sim = Sim::new("");
        sim.motion(true);
        sim.restart();
        sim.pass(10);
        assert_eq!(sim.sent(), ["on 80"]);
        sim.motion(false);
        sim.pass(200);
        sim.restart();
        sim.pass(100);
        assert_eq!(sim.sent(), ["on 27"]);
        sim.restart();
        sim.pass(30);
        assert_eq!(sim.sent(), ["off"]);
        sim.pass(10);
        sim.report("switch", true);
        sim.restart();
        assert_eq!(sim.phase(), Phase::Manual);
        sim.pass(3600);
        assert_eq!(sim.sent(), ["off"]);
    }

    #[test]
    fn touched_while_the_engine_was_down() {
        let mut sim = Sim::new("");
        sim.motion(true);
        sim.pass(10);
        sim.restart();
        sim.report("switch", false); // the replayed state
        assert_eq!(sim.phase(), Phase::Manual);
    }

    #[test]
    fn brightness_follows_the_clock() {
        let sim =
            Sim::new("levels: [{from: '06:30', brightness: 80}, {from: '22:30', brightness: 15}]");
        let at = |h, m| {
            sim.room
                .config
                .level(NaiveTime::from_hms_opt(h, m, 0).unwrap())
        };
        assert_eq!(
            [at(6, 29), at(6, 30), at(22, 29), at(22, 30)],
            [15.0, 80.0, 80.0, 15.0]
        );
    }

    #[test]
    fn a_plug_is_only_switched() {
        let mut sim = Sim::new("");
        sim.room.state.lights.insert(LAMP.into(), Lamp::default());
        sim.report("switch", false);
        sim.motion(true);
        assert_eq!(sim.sent(), ["on -1"]);
        sim.motion(false);
        sim.pass(300);
        assert_eq!(sim.sent(), ["off"], "no warning it can't show");
    }

    #[test]
    fn a_stuck_sensor_does_not_keep_the_light_on() {
        let at: DateTime<Utc> = "2026-12-30T17:00:00Z".parse().unwrap();
        let yes = Value::from(true);
        assert!(occupied(&yes, at, at + TimeDelta::minutes(239)));
        assert!(!occupied(&yes, at, at + TimeDelta::minutes(240)));
        assert!(!occupied(&Value::from(false), at, at));
    }

    #[test]
    fn config_problems_are_explained() {
        let check = |yaml: &str| -> String {
            serde_yaml::from_str::<Config>(yaml)
                .map_err(|e| e.to_string())
                .and_then(|c| c.check())
                .unwrap_err()
        };
        let ok = "room: a\noccupied_by: [device.z.p.occupancy.state]\nlights: [zigbee2mqtt/l]\n";
        for (yaml, message) in [
            (ok.replace("room: a", "room: ../a"), "room id"),
            (
                ok.replace("device.z.p.occupancy.state", ""),
                "at least one motion",
            ),
            (ok.replace("device.z.p", "cmd.z.p"), "is not device."),
            (ok.replace("zigbee2mqtt/l", "matter/l"), "matter/l"),
            (format!("{ok}levels: []"), "level"),
            (
                format!("{ok}levels: [{{from: '10:00', brightness: 0}}]"),
                "1-100",
            ),
            (format!("{ok}of_after: 5m"), "of_after"),
        ] {
            let got = check(&yaml);
            assert!(got.contains(message), "{got}");
        }
    }

    #[test]
    fn a_config_comes_back_as_it_was_written() {
        let config = Sim::new("dim_before_off: null\nmanual_hold: 1h30m")
            .room
            .config;
        let yaml = serde_yaml::to_string(&config).unwrap();
        assert_eq!(serde_yaml::from_str::<Config>(&yaml).unwrap(), config);
    }
}

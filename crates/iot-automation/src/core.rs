//! Decides which rules run and carries out their runs.
//!
//! No bus and no clock: the caller passes in messages and the time, and an
//! [`Actuator`] sends what rules publish. Everything happens in one task, one
//! event at a time, so a rule never sees half a change.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use iot_audit::AuditLog;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tracing::{debug, error, info, warn};

use crate::expr::{eval_bool_with_timeout, Expr, Vars};
use crate::look::{self, Look};
use crate::room_light::{self, Outcome, Room, Status, Surroundings, CONFIRM_WITHIN};
use crate::rule::{same_value, Fire, Mode, RawAction, Rule, StateTrigger, Trigger};
use crate::scene::{self, HouseMode, Scene, Setting};
use crate::store::{Holds, Run, Store, Trace};
use crate::template::interpolate;
use crate::time::{next_clock_time, next_sun_event, sun_elevation, Location, Span};

/// A clock time or sunset missed by more than this is skipped. A light meant
/// for 22:30 shouldn't come on when the machine starts next morning.
const MISSED_GRACE: TimeDelta = TimeDelta::minutes(5);

/// Two identical messages within this time wake an `every_message` rule once.
const IDEMPOTENCY_TTL: TimeDelta = TimeDelta::seconds(5);

/// A rule that runs more often than this per minute is probably waking
/// itself. It then rests for [`PAUSE`].
const MAX_RUNS_PER_MINUTE: usize = 60;
const PAUSE: TimeDelta = TimeDelta::minutes(10);

/// Runs that may wait behind another in `mode: queued`.
const MAX_QUEUED: usize = 10;

/// How often the time is saved when nothing happens.
const SAVE_CLOCK_EVERY: TimeDelta = TimeDelta::seconds(30);

/// What the voice service sends for "activate the … scene".
const SCENE_INTENT: &str = "command.intent.scenes.activate";

/// Where failed actions are reported, and paused rules.
const DLQ_SUBJECT: &str = "sys.automation.dlq";
const ALERT_SUBJECT: &str = "alert.warning.automation";

/// Sends what rules publish.
#[async_trait]
pub trait Actuator: Send + Sync {
    async fn publish(&self, subject: &str, iot_type: &str, payload: Vec<u8>) -> Result<()>;
}

/// `(rule id, trigger index)`
type TriggerKey = (String, usize);

/// Last message on a device subject.
#[derive(Debug, Clone)]
struct Seen {
    payload: Value,
    at: DateTime<Utc>,
}

/// Something that happened in the engine itself, and that rules can wake on.
#[derive(Debug, Clone, PartialEq)]
enum News {
    Scene(String),
    House(HouseMode),
}

/// How things were before the last scene.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
struct Undo {
    scene: String,
    lights: BTreeMap<String, Setting>,
    /// If the scene changed it.
    house: Option<HouseMode>,
}

/// A lamp that a scene has set and that hasn't obeyed yet.
#[derive(Debug, Clone)]
struct Unconfirmed {
    setting: Setting,
    transition: Option<Span>,
    until: DateTime<Utc>,
    retried: bool,
}

/// How a stretch of actions ended.
enum Stretch {
    Done,
    /// At a `!wait`.
    Until(DateTime<Utc>),
    /// A `!require` didn't hold.
    Stopped(String),
    Failed(anyhow::Error),
}

pub struct Core<A, Z> {
    out: A,
    tz: Z,
    location: Option<Location>,
    store: Store,
    audit: Option<Arc<AuditLog>>,
    rules: Vec<Arc<Rule>>,
    rooms: Vec<Room>,
    scenes: Vec<Scene>,
    house: HouseMode,
    undo: Option<Undo>,
    unconfirmed: BTreeMap<String, Unconfirmed>,
    /// Lamps that didn't obey the last scene.
    silent: Vec<String>,
    /// The scene that was started last.
    last_scene: String,
    /// Not told to the rules yet.
    news: VecDeque<News>,
    seen: HashMap<String, Seen>,
    /// `becomes_true` rules that have fired and not been false since.
    fired: HashSet<String>,
    holds: Holds,
    runs: Vec<Run>,
    schedule: HashMap<TriggerKey, DateTime<Utc>>,
    /// Look for missed clock times from here.
    last_tick: Option<DateTime<Utc>>,
    recent_messages: HashMap<String, DateTime<Utc>>,
    recent_runs: HashMap<String, VecDeque<DateTime<Utc>>>,
    paused_until: HashMap<String, DateTime<Utc>>,
    /// Each rule's latest trace, if it was a "did not run".
    last_skip: HashMap<String, (i64, String)>,
}

impl<A, Z> std::fmt::Debug for Core<A, Z> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Core")
            .field("rules", &self.rules.len())
            .field("runs", &self.runs)
            .field("holds", &self.holds)
            .finish_non_exhaustive()
    }
}

impl<A, Z> Core<A, Z>
where
    A: Actuator,
    Z: TimeZone<Offset: Send + Sync> + Send + Sync,
{
    /// Pick up where the engine that last used `store` left off. Follow with
    /// [`Self::restore`] for each known device value, then
    /// [`Self::set_rules`].
    ///
    /// # Errors
    /// The store can't be read.
    pub async fn new(
        out: A,
        tz: Z,
        location: Option<Location>,
        store: Store,
        audit: Option<Arc<AuditLog>>,
    ) -> Result<Self> {
        let mut runs = store.runs().await?;
        // The run a queue waited for may have ended just before the stop.
        for at in 0..runs.len() {
            let same_rule = |r: &&Run| r.rule_id == runs[at].rule_id;
            if runs.iter().filter(same_rule).all(|r| r.due_at.is_none()) {
                runs[at].due_at = Some(DateTime::UNIX_EPOCH);
            }
        }
        Ok(Self {
            fired: store.fired().await?,
            holds: store.holds().await?,
            runs,
            last_tick: store.last_tick().await?,
            house: store.recall("house").await?.unwrap_or_default(),
            undo: store.recall("undo").await?.flatten(),
            out,
            tz,
            location,
            store,
            audit,
            rules: Vec::new(),
            rooms: Vec::new(),
            scenes: Vec::new(),
            unconfirmed: BTreeMap::new(),
            silent: Vec::new(),
            last_scene: String::new(),
            news: VecDeque::new(),
            seen: HashMap::new(),
            schedule: HashMap::new(),
            recent_messages: HashMap::new(),
            recent_runs: HashMap::new(),
            paused_until: HashMap::new(),
            last_skip: HashMap::new(),
        })
    }

    /// Learn a device's last value without waking any rule.
    pub fn restore(&mut self, subject: &str, payload: Value, now: DateTime<Utc>) {
        self.seen
            .insert(subject.to_owned(), Seen { payload, at: now });
    }

    /// Use these rules from now on. Timers and runs of unchanged rules
    /// continue.
    ///
    /// # Errors
    /// The store can't be read or written.
    pub async fn set_rules(&mut self, rules: Vec<Rule>, now: DateTime<Utc>) -> Result<()> {
        let known = self.store.rule_hashes().await?;
        let rules: Vec<_> = rules
            .into_iter()
            .filter(|r| r.enabled)
            .map(Arc::new)
            .collect();
        let gone = known
            .keys()
            .filter(|id| !rules.iter().any(|r| r.id == **id))
            .map(|id| (id.clone(), None));
        let changed = rules
            .iter()
            .filter(|r| known.get(&r.id) != Some(&r.hash))
            .map(|r| (r.id.clone(), Some(r.hash.clone())));
        for (id, hash) in gone.chain(changed) {
            self.store.reset_rule(&id, hash.as_deref()).await?;
            self.fired.remove(&id);
            self.holds.retain(|(rule, _), _| *rule != id);
            self.runs.retain(|r| r.rule_id != id);
            self.schedule.retain(|(rule, _), _| *rule != id);
            self.recent_runs.remove(&id);
            self.paused_until.remove(&id);
            self.last_skip.remove(&id);
        }
        self.rules = rules;

        // On the first call, look back a little for clock times that passed
        // while the engine was down. Rules that are new weren't meant yet.
        let since = self.last_tick.map_or(now, |t| t.min(now));
        for rule in self.rules.clone() {
            let from = if known.get(&rule.id) == Some(&rule.hash) {
                since
            } else {
                now
            };
            for (ix, trigger) in rule.triggers.iter().enumerate() {
                let key = (rule.id.clone(), ix);
                if let Trigger::State(state) = trigger {
                    self.start_or_end_hold(&rule, key, state, now).await;
                } else if !self.schedule.contains_key(&key) {
                    if let Some(due) = self.next_due(trigger, from) {
                        self.schedule.insert(key, due);
                    }
                }
                if matches!(trigger, Trigger::Sun { .. }) && self.location.is_none() {
                    warn!(rule = %rule.id, "`sun` trigger never fires: no location is set");
                }
            }
        }
        info!(rules = self.rules.len(), "rules in use");
        Ok(())
    }

    /// Light these rooms from now on. Rooms that stay keep their state, also
    /// if their settings changed.
    ///
    /// # Errors
    /// The store can't be read or written.
    pub async fn set_rooms(
        &mut self,
        configs: Vec<room_light::Config>,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let mut old = std::mem::take(&mut self.rooms);
        for config in configs.into_iter().filter(|c| c.enabled) {
            let at = old.iter().position(|r| r.config.room == config.room);
            let state = match at {
                Some(at) => Some(old.swap_remove(at).state),
                None => self.store.room_state(&config.room).await?,
            };
            let mut room = Room::new(config, state, now);
            // Before the room looks at its sensors: was a lamp touched while
            // we were down?
            let known: Vec<_> = self
                .seen
                .iter()
                .filter_map(|(subject, seen)| {
                    let (light, entity) = room.config.light_entity(subject)?;
                    Some((light.to_owned(), entity.to_owned(), value_of(&seen.payload)))
                })
                .collect();
            for (light, entity, value) in known {
                room.on_report(&light, &entity, value, now);
            }
            self.rooms.push(room);
        }
        for room in old {
            self.store.delete_room_state(&room.config.room).await?;
        }
        info!(rooms = self.rooms.len(), "room lights in use");
        self.step_rooms(None, now).await;
        Ok(())
    }

    /// How each room light is doing, by room.
    pub fn room_status(&self, now: DateTime<Utc>) -> HashMap<String, Status> {
        self.rooms
            .iter()
            .map(|r| {
                let at = self.surroundings(&r.config, now);
                (r.config.room.clone(), r.status(&at))
            })
            .collect()
    }

    fn surroundings(&self, config: &room_light::Config, now: DateTime<Utc>) -> Surroundings {
        let occupied = config.occupied_by.iter().any(|s| {
            self.seen.get(s).is_some_and(|seen| {
                room_light::occupied(value_of(&seen.payload), measured(seen), now)
            })
        });
        let lux = config.lux.as_ref().and_then(|s| self.seen.get(s));
        Surroundings {
            now,
            time: self.local(now).time(),
            occupied,
            lux: lux.and_then(|seen| value_of(&seen.payload).as_f64()),
            sun: self.location.map(|at| sun_elevation(at, now)),
        }
    }

    /// Let the rooms that `subject` matters to (all, if `None`) react.
    async fn step_rooms(&mut self, subject: Option<&str>, now: DateTime<Utc>) {
        for ix in 0..self.rooms.len() {
            if subject.is_some_and(|s| !self.rooms[ix].config.watches(s)) {
                continue;
            }
            let at = self.surroundings(&self.rooms[ix].config, now);
            let room = &mut self.rooms[ix];
            let before = room.state.clone();
            let mut outcomes = Vec::new();
            if let Some(subject) = subject {
                if let (Some((light, entity)), Some(seen)) = (
                    room.config.clone().light_entity(subject),
                    self.seen.get(subject),
                ) {
                    outcomes.push(room.on_report(light, entity, value_of(&seen.payload), now));
                }
            }
            outcomes.push(room.step(&at));
            let id = room.config.room.clone();
            // Save first: after a crash in between, the lamp is asked again.
            if room.state != before {
                let state = json!(room.state);
                log_error(self.store.set_room_state(&id, &state).await);
            }
            for outcome in outcomes {
                self.carry_out(&id, outcome, &at).await;
            }
        }
    }

    async fn carry_out(&self, room: &str, outcome: Outcome, at: &Surroundings) {
        let mut sent = Vec::new();
        let mut failed = None;
        for command in &outcome.commands {
            let (subject, payload) = command.message();
            let result = self
                .send(&subject, "iot.device.v1.Command", payload, &mut sent)
                .await;
            if let Err(e) = result {
                warn!(room, error = %format!("{e:#}"), "could not set a light");
                failed = Some(format!("{e:#}"));
            }
        }
        if !sent.is_empty() {
            let entry = json!({ "room": room, "reason": outcome.reason, "sent": sent });
            self.audit_entry("automation.room_light", entry).await;
        }
        if outcome.reason.is_none() && failed.is_none() {
            return;
        }
        let trace = Trace {
            first_at: at.now,
            last_at: at.now,
            times: 1,
            trigger: outcome
                .reason
                .unwrap_or("a light did not answer")
                .to_owned(),
            outcome: if failed.is_some() { "failed" } else { "ran" }.to_owned(),
            reason: failed.unwrap_or_default(),
            detail: json!({
                "occupied": at.occupied, "lux": at.lux, "sun_elevation": at.sun, "sent": sent,
            }),
        };
        log_error(self.store.add_trace(&format!("room:{room}"), &trace).await);
    }

    // ---------------------------------------------------------- scenes

    pub fn set_scenes(&mut self, scenes: Vec<Scene>) {
        info!(scenes = scenes.len(), "scenes in use");
        self.scenes = scenes;
    }

    /// How each scene is doing, by id.
    pub fn scene_status(&self) -> HashMap<String, scene::Status> {
        self.scenes
            .iter()
            .map(|s| {
                let status = scene::Status {
                    active: self.is_active(s),
                    silent: if s.id == self.last_scene {
                        self.silent.clone()
                    } else {
                        Vec::new()
                    },
                };
                (s.id.clone(), status)
            })
            .collect()
    }

    /// The scene that [`Self::undo`] would undo.
    pub fn undoable(&self) -> Option<&str> {
        self.undo.as_ref().map(|u| u.scene.as_str())
    }

    pub const fn house(&self) -> HouseMode {
        self.house
    }

    /// What a lamp last reported.
    fn look(&self, light: &str) -> Look {
        let mut look = Look::default();
        for entity in look::ENTITIES {
            let subject = format!("device.{}.{entity}.state", light.replace('/', "."));
            if let Some(seen) = self.seen.get(&subject) {
                look.learn(entity, value_of(&seen.payload));
            }
        }
        look
    }

    fn obeys(&self, light: &str, setting: &Setting) -> bool {
        let (look, want) = (self.look(light), setting.look());
        look.on == want.on && look.fits(&want)
    }

    fn is_active(&self, scene: &Scene) -> bool {
        !scene.lights.is_empty()
            && scene.lights.iter().all(|(l, s)| self.obeys(l, s))
            && scene.house.is_none_or(|mode| mode == self.house)
    }

    /// The settings that give these lamps the look they have now.
    ///
    /// # Errors
    /// One of them hasn't reported.
    pub fn settings_now(&self, lights: &[String]) -> Result<BTreeMap<String, Setting>, String> {
        lights
            .iter()
            .map(|light| {
                Setting::from_look(&self.look(light))
                    .map(|setting| (light.clone(), setting))
                    .ok_or_else(|| format!("{light} has not reported whether it is on"))
            })
            .collect()
    }

    /// Set the lamps of the scene `id`. `by` says who asked, for the trace.
    ///
    /// # Errors
    /// There is no such scene, or the bus is down.
    pub async fn start_scene(&mut self, id: &str, by: &str, now: DateTime<Utc>) -> Result<()> {
        self.begin_scene(id, by, now).await?;
        self.spread_news(now).await;
        Ok(())
    }

    /// [`Self::start_scene`], but the rules hear of it later. A rule that is
    /// running can't start another one in the middle.
    async fn begin_scene(&mut self, id: &str, by: &str, now: DateTime<Utc>) -> Result<()> {
        let scene = self
            .scenes
            .iter()
            .find(|s| s.id == id)
            .cloned()
            .ok_or_else(|| anyhow!("there is no scene `{id}`"))?;
        // Starting a scene twice must not make it its own past.
        if !self.is_active(&scene) {
            let undo = Undo {
                scene: scene.id.clone(),
                lights: scene
                    .lights
                    .keys()
                    .filter_map(|l| Some((l.clone(), Setting::from_look(&self.look(l))?)))
                    .collect(),
                house: scene.house.map(|_| self.house),
            };
            self.set_undo(Some(undo)).await;
        }
        self.last_scene.clone_from(&scene.id);
        if let Some(mode) = scene.house {
            self.change_house(mode, by, now).await;
        }
        let result = self
            .set_lights(&scene.id, by, &scene.lights, scene.transition, now)
            .await;
        self.news.push_back(News::Scene(scene.id));
        result
    }

    /// Give the lamps the look they had before the last scene.
    ///
    /// # Errors
    /// There is nothing to undo, or the bus is down.
    pub async fn undo(&mut self, by: &str, now: DateTime<Utc>) -> Result<()> {
        let undo = self
            .undo
            .clone()
            .ok_or_else(|| anyhow!("there is no scene to undo"))?;
        let by = format!("undo by {by}");
        self.set_lights(&undo.scene, &by, &undo.lights, None, now)
            .await?;
        self.set_undo(None).await;
        if let Some(mode) = undo.house {
            self.change_house(mode, &by, now).await;
        }
        self.spread_news(now).await;
        Ok(())
    }

    async fn set_undo(&mut self, undo: Option<Undo>) {
        log_error(self.store.remember("undo", &json!(undo)).await);
        self.undo = undo;
    }

    /// Change the house mode. `by` says who asked, for the audit log.
    pub async fn set_house(&mut self, mode: HouseMode, by: &str, now: DateTime<Utc>) {
        self.change_house(mode, by, now).await;
        self.spread_news(now).await;
    }

    async fn change_house(&mut self, mode: HouseMode, by: &str, now: DateTime<Utc>) {
        if mode == self.house {
            return;
        }
        info!(mode = mode.as_str(), by, "house mode");
        self.house = mode;
        log_error(self.store.remember("house", &json!(mode)).await);
        self.audit_entry("automation.house", json!({ "mode": mode, "by": by }))
            .await;
        self.trace_as("house", by, Ok(json!({ "mode": mode })), now)
            .await;
        self.news.push_back(News::House(mode));
    }

    async fn set_lights(
        &mut self,
        scene: &str,
        by: &str,
        lights: &BTreeMap<String, Setting>,
        transition: Option<Span>,
        now: DateTime<Utc>,
    ) -> Result<()> {
        for ix in 0..self.rooms.len() {
            let room = &mut self.rooms[ix];
            if room.config.lights.iter().any(|l| lights.contains_key(l)) {
                room.hands_off(now);
                let (id, state) = (room.config.room.clone(), json!(room.state));
                log_error(self.store.set_room_state(&id, &state).await);
            }
        }
        self.unconfirmed.clear();
        self.silent.clear();
        let mut sent = Vec::new();
        let mut result = Ok(());
        // One lamp that fails must not keep the others from changing.
        for (light, setting) in lights {
            match self.set_light(light, setting, transition, &mut sent).await {
                Ok(()) if self.obeys(light, setting) => {}
                Ok(()) => {
                    let until =
                        now + CONFIRM_WITHIN + transition.map_or(TimeDelta::zero(), |t| t.0);
                    self.unconfirmed.insert(
                        light.clone(),
                        Unconfirmed {
                            setting: *setting,
                            transition,
                            until,
                            retried: false,
                        },
                    );
                }
                Err(e) => result = Err(e),
            }
        }
        let entry = json!({ "scene": scene, "by": by, "sent": sent });
        self.audit_entry("automation.scene", entry).await;
        let detail = result
            .as_ref()
            .map(|()| json!({ "sent": sent }))
            .map_err(|e| format!("{e:#}"));
        self.trace_as(&format!("scene:{scene}"), by, detail, now)
            .await;
        result
    }

    async fn set_light(
        &self,
        light: &str,
        setting: &Setting,
        transition: Option<Span>,
        sent: &mut Vec<Value>,
    ) -> Result<()> {
        let command = setting.command(light, transition).map_err(|e| anyhow!(e))?;
        self.send(
            &command.subject,
            "iot.device.v1.Command",
            command.payload,
            sent,
        )
        .await
    }

    /// A lamp reported. If it did what the scene asked, stop waiting for it:
    /// what it does from now on is somebody else's doing.
    fn confirm_lights(&mut self, subject: &str) {
        let concerns = |light: &str| {
            subject
                .strip_prefix("device.")
                .and_then(|s| s.strip_prefix(light.replace('/', ".").as_str()))
                .is_some_and(|rest| rest.starts_with('.'))
        };
        self.silent.retain(|l| !concerns(l));
        let done: Vec<_> = self
            .unconfirmed
            .iter()
            .filter(|(l, u)| concerns(l) && self.obeys(l, &u.setting))
            .map(|(l, _)| l.clone())
            .collect();
        for light in done {
            self.unconfirmed.remove(&light);
        }
    }

    /// Ask lamps that didn't obey a scene once more, then give up on them.
    async fn retry_lights(&mut self, now: DateTime<Utc>) {
        let due: Vec<_> = self
            .unconfirmed
            .iter()
            .filter(|(_, u)| u.until <= now)
            .map(|(l, u)| (l.clone(), u.clone()))
            .collect();
        for (light, mut late) in due {
            if late.retried {
                warn!(light, "a lamp does not answer");
                self.unconfirmed.remove(&light);
                self.silent.push(light);
                continue;
            }
            let result = self
                .set_light(&light, &late.setting, late.transition, &mut Vec::new())
                .await;
            if let Err(e) = result {
                warn!(light, error = %format!("{e:#}"), "could not set a light");
            }
            late.retried = true;
            late.until = now + CONFIRM_WITHIN + late.transition.map_or(TimeDelta::zero(), |t| t.0);
            self.unconfirmed.insert(light, late);
        }
    }

    /// Wake the rules that wait for what just happened here. What they do may
    /// be news, too; a circle ends when a rule runs too often.
    async fn spread_news(&mut self, now: DateTime<Utc>) {
        while let Some(news) = self.news.pop_front() {
            let (trigger, payload) = match news {
                News::Scene(id) => (Trigger::Scene(id.clone()), json!({ "scene": id })),
                News::House(mode) => (Trigger::House(mode), json!({ "house": mode })),
            };
            for rule in self.rules.clone() {
                if rule.triggers.contains(&trigger) {
                    self.wake(&rule, &trigger.to_string(), &payload, false, now)
                        .await;
                }
            }
        }
    }

    pub(crate) async fn audit_entry(&self, kind: &str, entry: Value) {
        if let Some(audit) = &self.audit {
            if let Err(e) = audit.append(kind, entry).await {
                warn!(kind, error = %e, "audit append failed");
            }
        }
    }

    /// Trace something that isn't a rule.
    async fn trace_as(
        &self,
        id: &str,
        trigger: &str,
        result: Result<Value, String>,
        now: DateTime<Utc>,
    ) {
        let (outcome, reason, detail) = match result {
            Ok(detail) => ("ran", String::new(), detail),
            Err(reason) => ("failed", reason, json!({})),
        };
        let trace = Trace {
            first_at: now,
            last_at: now,
            times: 1,
            trigger: trigger.to_owned(),
            outcome: outcome.to_owned(),
            reason,
            detail,
        };
        log_error(self.store.add_trace(id, &trace).await);
    }

    /// After a rules change or restart: does the value still meet a `for:`
    /// trigger's conditions?
    async fn start_or_end_hold(
        &mut self,
        rule: &Rule,
        key: TriggerKey,
        state: &StateTrigger,
        now: DateTime<Utc>,
    ) {
        let holds = rule
            .inputs
            .get(&state.input)
            .and_then(|s| self.seen.get(s))
            .is_some_and(|seen| state.matches(value_of(&seen.payload)));
        self.update_hold(key, state, holds, now).await;
    }

    async fn update_hold(
        &mut self,
        key: TriggerKey,
        state: &StateTrigger,
        holds: bool,
        now: DateTime<Utc>,
    ) {
        let Some(span) = state.hold else { return };
        if !holds {
            if self.holds.remove(&key).is_some() {
                log_error(self.store.clear_hold(&key).await);
            }
        } else if !self.holds.contains_key(&key) {
            let due = Some(now + span.0);
            log_error(self.store.set_hold(&key, due).await);
            self.holds.insert(key, due);
        }
    }

    fn next_due(&self, trigger: &Trigger, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match trigger {
            Trigger::At { time, days } => next_clock_time(&self.tz, time.0, days, after),
            Trigger::Sun { event, offset } => {
                next_sun_event(self.location?, *event, after - offset.0).map(|t| t + offset.0)
            }
            Trigger::Subject(_)
            | Trigger::State(_)
            | Trigger::Event { .. }
            | Trigger::Scene(_)
            | Trigger::House(_) => None,
        }
    }

    // ---------------------------------------------------------- events

    /// A message arrived.
    pub async fn on_message(&mut self, subject: &str, payload: Value, now: DateTime<Utc>) {
        let previous = if subject.starts_with("device.") {
            let seen = Seen {
                payload: payload.clone(),
                at: now,
            };
            self.seen.insert(subject.to_owned(), seen)
        } else {
            None
        };
        self.confirm_lights(subject);
        self.step_rooms(Some(subject), now).await;
        if subject == SCENE_INTENT {
            let spoken = payload["args"]["target"].as_str().unwrap_or_default();
            self.start_spoken_scene(spoken, now).await;
        }
        let value = value_of(&payload);
        for rule in self.rules.clone() {
            if !rule.triggers_on(subject) {
                continue;
            }
            let mut woken = None;
            for (ix, trigger) in rule.triggers.iter().enumerate() {
                let watches = trigger
                    .input()
                    .and_then(|name| rule.inputs.get(name))
                    .is_some_and(|s| s == subject);
                let wakes = match trigger {
                    Trigger::Subject(s) => s == subject,
                    Trigger::Event { value: want, .. } => {
                        watches && want.as_ref().is_none_or(|want| same_value(want, value))
                    }
                    Trigger::State(state) if watches && state.hold.is_some() => {
                        let key = (rule.id.clone(), ix);
                        self.update_hold(key, state, state.matches(value), now)
                            .await;
                        false
                    }
                    // The first value ever isn't a change.
                    Trigger::State(state) if watches => previous.as_ref().is_some_and(|p| {
                        let before = value_of(&p.payload);
                        if state.has_condition() {
                            state.matches(value) && !state.matches(before)
                        } else {
                            !same_value(before, value)
                        }
                    }),
                    Trigger::State(_)
                    | Trigger::At { .. }
                    | Trigger::Sun { .. }
                    | Trigger::Scene(_)
                    | Trigger::House(_) => false,
                };
                if wakes && woken.is_none() {
                    woken = Some(trigger);
                }
            }
            if let Some(trigger) = woken {
                let dedup = matches!(trigger, Trigger::Subject(_));
                self.wake(&rule, subject, &payload, dedup, now).await;
            }
        }
        self.spread_news(now).await;
    }

    async fn start_spoken_scene(&mut self, spoken: &str, now: DateTime<Utc>) {
        let Some(scene) = self.scenes.iter().find(|s| s.is_called(spoken)) else {
            warn!(spoken, "no scene has that name");
            return;
        };
        let id = scene.id.clone();
        if let Err(e) = self.begin_scene(&id, "voice", now).await {
            warn!(scene = id, error = %format!("{e:#}"), "could not start the scene");
        }
    }

    /// Time has passed. Call about once a second.
    pub async fn tick(&mut self, now: DateTime<Utc>) {
        self.step_rooms(None, now).await;
        self.retry_lights(now).await;
        let due: Vec<_> = self
            .holds
            .iter()
            .filter(|(_, due)| due.is_some_and(|due| due <= now))
            .map(|(key, _)| key.clone())
            .collect();
        for key in due {
            // Keep the row, so the same stretch doesn't start another.
            log_error(self.store.set_hold(&key, None).await);
            self.holds.insert(key.clone(), None);
            let Some((rule, trigger)) = self.trigger(&key) else {
                continue;
            };
            let seen = trigger
                .input()
                .and_then(|name| rule.inputs.get(name))
                .and_then(|s| self.seen.get(s));
            let payload = seen.map_or(Value::Null, |s| s.payload.clone());
            self.wake(&rule, &trigger.to_string(), &payload, false, now)
                .await;
        }

        let due: Vec<_> = self
            .schedule
            .iter()
            .filter(|(_, due)| **due <= now)
            .map(|(key, due)| (key.clone(), *due))
            .collect();
        let any_due = !due.is_empty();
        for (key, due) in due {
            self.schedule.remove(&key);
            let Some((rule, trigger)) = self.trigger(&key) else {
                continue;
            };
            if let Some(next) = self.next_due(&trigger, now) {
                self.schedule.insert(key, next);
            }
            let name = trigger.to_string();
            if now - due <= MISSED_GRACE {
                let payload = json!({ "at": due.to_rfc3339() });
                self.wake(&rule, &name, &payload, false, now).await;
            } else {
                let reason = format!("missed at {}", self.local(due).format("%Y-%m-%d %H:%M"));
                self.skipped(&rule, &name, reason, json!({}), now).await;
            }
        }

        let due: Vec<_> = self
            .runs
            .iter()
            .filter(|r| r.due_at.is_some_and(|due| due <= now))
            .map(|r| r.id)
            .collect();
        for id in due {
            // An earlier one may have cancelled it.
            let Some(at) = self.runs.iter().position(|r| r.id == id) else {
                continue;
            };
            let run = self.runs.remove(at);
            if let Some(rule) = self.rule(&run.rule_id) {
                self.advance(&rule, run, now).await;
            }
        }
        self.spread_news(now).await;

        if any_due
            || self
                .last_tick
                .is_none_or(|t| now - t >= SAVE_CLOCK_EVERY || t > now)
        {
            self.last_tick = Some(now);
            log_error(self.store.set_last_tick(now).await);
        }
    }

    fn rule(&self, id: &str) -> Option<Arc<Rule>> {
        self.rules.iter().find(|r| r.id == id).cloned()
    }

    fn trigger(&self, (id, ix): &TriggerKey) -> Option<(Arc<Rule>, Trigger)> {
        let rule = self.rule(id)?;
        let trigger = rule.triggers.get(*ix)?.clone();
        Some((rule, trigger))
    }

    // ------------------------------------------------------------ runs

    /// A trigger went off. Run the rule if its condition holds.
    async fn wake(
        &mut self,
        rule: &Rule,
        trigger: &str,
        payload: &Value,
        dedup: bool,
        now: DateTime<Utc>,
    ) {
        if self.paused_until.get(&rule.id).is_some_and(|t| *t > now) {
            return;
        }
        self.paused_until.remove(&rule.id);

        let vars = self.vars(rule, payload, now);
        let detail = detail(&vars);
        if let Err(reason) = self.check(&rule.when, vars, "the condition is false").await {
            // A value that is missing says nothing about the condition.
            if reason.is_false && self.fired.remove(&rule.id) {
                log_error(self.store.set_fired(&rule.id, false).await);
            }
            self.skipped(rule, trigger, reason.text, detail, now).await;
            return;
        }
        if rule.fire == Fire::BecomesTrue {
            if self.fired.contains(&rule.id) {
                let reason = "the condition was already true".to_owned();
                self.skipped(rule, trigger, reason, detail, now).await;
                return;
            }
        } else if dedup && !self.first_in_a_while(&rule.id, trigger, payload, now) {
            debug!(rule = %rule.id, trigger, "duplicate message");
            return;
        }

        let waiting = self.runs.iter().filter(|r| r.rule_id == rule.id).count();
        let mut run = Run {
            id: 0,
            rule_id: rule.id.clone(),
            step: 0,
            due_at: None,
            trigger: trigger.to_owned(),
            payload: payload.clone(),
        };
        if waiting > 0 {
            match rule.mode {
                Mode::Single => {
                    let reason = "an earlier run is not finished".to_owned();
                    self.skipped(rule, trigger, reason, detail, now).await;
                    return;
                }
                Mode::Queued if waiting > MAX_QUEUED => {
                    let reason = format!("{MAX_QUEUED} runs are already queued");
                    self.skipped(rule, trigger, reason, detail, now).await;
                    return;
                }
                Mode::Queued => {
                    self.park(run).await;
                    return;
                }
                Mode::Restart => self.cancel_runs(rule, now).await,
            }
        }
        if self.runs_too_often(rule, now).await {
            return;
        }
        run.due_at = Some(now);
        self.advance(rule, run, now).await;
    }

    /// Carry out `run` until it ends or waits.
    async fn advance(&mut self, rule: &Rule, mut run: Run, now: DateTime<Utc>) {
        let mut next = Some(run.clone());
        while let Some(current) = next.take() {
            run = current;
            let mut sent = Vec::new();
            let vars = self.vars(rule, &run.payload, now);
            let mut detail = detail(&vars);
            let end = self.stretch(rule, &mut run, now, &mut sent).await;
            detail["sent"] = sent.into();

            let failed = matches!(end, Stretch::Failed(_));
            if !failed || detail["sent"] != json!([]) {
                self.record(rule, &run.trigger, &detail["sent"]).await;
            }
            if let Stretch::Failed(e) = &end {
                let reason = format!("{e:#}");
                warn!(rule = %rule.id, error = %reason, "action failed");
                self.dead_letter(rule, &run.trigger, &reason, now).await;
            } else if rule.fire == Fire::BecomesTrue && self.fired.insert(rule.id.clone()) {
                log_error(self.store.set_fired(&rule.id, true).await);
            }
            let (outcome, reason) = match end {
                Stretch::Done => ("ran", String::new()),
                Stretch::Until(due) => {
                    run.due_at = Some(due);
                    self.park(run.clone()).await;
                    let until = self.local(due).format("%H:%M:%S");
                    ("waiting", format!("continues at {until}"))
                }
                Stretch::Stopped(why) => ("stopped", why),
                Stretch::Failed(e) => ("failed", format!("{e:#}")),
            };
            self.trace(rule, &run.trigger, outcome, reason, detail, now)
                .await;
            if outcome == "waiting" {
                return;
            }
            if run.id != 0 {
                log_error(self.store.delete_run(run.id).await);
            }
            // The next in line, if this one held up a queue.
            if let Some(at) = self
                .runs
                .iter()
                .position(|r| r.rule_id == rule.id && r.due_at.is_none())
            {
                next = Some(self.runs.remove(at));
            }
        }
    }

    /// Do actions from `run.step` on.
    async fn stretch(
        &mut self,
        rule: &Rule,
        run: &mut Run,
        now: DateTime<Utc>,
        sent: &mut Vec<Value>,
    ) -> Stretch {
        while let Some(action) = rule.actions.get(run.step) {
            run.step += 1;
            let result = match action {
                RawAction::Wait(span) => return Stretch::Until(now + span.0),
                RawAction::Require(check) => {
                    let vars = self.vars(rule, &run.payload, now);
                    let no = format!("`{}` is false", check.source);
                    match self.check(&check.expr, vars, &no).await {
                        Ok(()) => continue,
                        Err(reason) => return Stretch::Stopped(reason.text),
                    }
                }
                RawAction::Log { level, message } => {
                    log_message(
                        rule,
                        level,
                        &interpolate(message, &run.trigger, &run.payload),
                    );
                    continue;
                }
                RawAction::Scene(id) => {
                    sent.push(json!({ "scene": id }));
                    self.begin_scene(id, &format!("rule {}", rule.id), now)
                        .await
                }
                RawAction::House(mode) => {
                    sent.push(json!({ "house": mode }));
                    self.change_house(*mode, &format!("rule {}", rule.id), now)
                        .await;
                    continue;
                }
                RawAction::Light(light) => {
                    self.send(
                        &light.subject,
                        "iot.device.v1.Command",
                        light.payload.clone(),
                        sent,
                    )
                    .await
                }
                RawAction::Publish {
                    subject,
                    iot_type,
                    payload,
                    payload_template,
                } => {
                    let payload = payload_template
                        .as_ref()
                        .map_or_else(|| payload.clone(), |t| t.render(&run.trigger, &run.payload));
                    self.send(subject, iot_type, payload, sent).await
                }
            };
            if let Err(e) = result {
                return Stretch::Failed(e);
            }
        }
        Stretch::Done
    }

    async fn send(
        &self,
        subject: &str,
        iot_type: &str,
        payload: Value,
        sent: &mut Vec<Value>,
    ) -> Result<()> {
        self.out
            .publish(subject, iot_type, payload.to_string().into_bytes())
            .await?;
        info!(subject, %payload, "action: publish");
        sent.push(json!({ "subject": subject, "payload": payload }));
        Ok(())
    }

    /// Keep a run for later.
    async fn park(&mut self, mut run: Run) {
        match self.store.save_run(&run).await {
            Ok(id) => run.id = id,
            Err(e) => {
                error!(error = %e, "could not save a waiting run; it won't survive a restart");
                if run.id == 0 {
                    // Any id no stored run has.
                    run.id = self.runs.iter().map(|r| r.id).min().unwrap_or(0).min(0) - 1;
                }
            }
        }
        self.runs.push(run);
    }

    async fn cancel_runs(&mut self, rule: &Rule, now: DateTime<Utc>) {
        while let Some(at) = self.runs.iter().position(|r| r.rule_id == rule.id) {
            let run = self.runs.remove(at);
            log_error(self.store.delete_run(run.id).await);
            let reason = "the rule was triggered again".to_owned();
            self.trace(rule, &run.trigger, "cancelled", reason, json!({}), now)
                .await;
        }
    }

    // ------------------------------------------- for whoever edits rules

    /// What `rule` would do if it were woken now. Sends nothing.
    pub async fn try_rule(&self, rule: &Rule, now: DateTime<Utc>) -> Value {
        // As if its first trigger with a message had just sent the last one
        // again.
        let payload = rule
            .triggers
            .iter()
            .filter_map(|t| match t {
                Trigger::Subject(subject) => Some(subject),
                _ => rule.inputs.get(t.input()?),
            })
            .find_map(|subject| self.seen.get(subject))
            .map_or(Value::Null, |seen| seen.payload.clone());
        let trigger = rule.triggers.first().map(ToString::to_string);
        let trigger = trigger.unwrap_or_default();
        let vars = self.vars(rule, &payload, now);
        let detail = detail(&vars);
        let verdict = self
            .check(&rule.when, vars, "the condition is false")
            .await
            .map_err(|reason| reason.text);

        let mut steps = Vec::new();
        for action in &rule.actions {
            steps.push(match action {
                RawAction::Light(light) => json!({
                    "do": "light",
                    "target": commanded(&light.subject),
                    "value": light.payload["value"],
                }),
                RawAction::Scene(id) => json!({ "do": "scene", "scene": id }),
                RawAction::House(mode) => json!({ "do": "house", "mode": mode }),
                RawAction::Wait(span) => json!({ "do": "wait", "span": span }),
                RawAction::Require(check) => {
                    let vars = self.vars(rule, &payload, now);
                    let holds = self.check(&check.expr, vars, "it is false").await;
                    json!({
                        "do": "require",
                        "condition": check.source,
                        "stops_now": holds.err().map(|reason| reason.text),
                    })
                }
                RawAction::Log { message, .. } => json!({
                    "do": "log",
                    "message": interpolate(message, &trigger, &payload),
                }),
                RawAction::Publish {
                    subject,
                    payload: fixed,
                    payload_template,
                    ..
                } => json!({
                    "do": "publish",
                    "subject": subject,
                    "payload": payload_template
                        .as_ref()
                        .map_or_else(|| fixed.clone(), |t| t.render(&trigger, &payload)),
                }),
            });
        }
        json!({
            "would_run": verdict.is_ok(),
            "reason": verdict.err(),
            "detail": detail,
            "steps": steps,
        })
    }

    /// Things that probably keep `rule` from working.
    pub fn problems(&self, rule: &Rule) -> Vec<String> {
        let mut problems = Vec::new();
        let silent = |device: &str| {
            let prefix = format!("device.{}.", device.replace('/', "."));
            !self.seen.keys().any(|subject| subject.starts_with(&prefix))
        };
        let watched = rule.inputs.values().filter_map(|s| {
            let mut parts = s.split('.').skip(1);
            Some(format!("{}/{}", parts.next()?, parts.next()?))
        });
        let devices: BTreeSet<_> = watched.chain(commanded_by(rule)).collect();
        for device in devices {
            if silent(&device) {
                problems.push(format!(
                    "{device} has not reported anything. Does it still have that name?"
                ));
            }
        }
        let mut scenes: BTreeSet<&str> = BTreeSet::new();
        for trigger in &rule.triggers {
            match trigger {
                Trigger::Scene(id) => {
                    scenes.insert(id);
                }
                Trigger::Sun { .. } if self.location.is_none() => problems
                    .push("The engine does not know where the house is, so not the sun".into()),
                _ => {}
            }
        }
        scenes.extend(rule.actions.iter().filter_map(|a| match a {
            RawAction::Scene(id) => Some(id.as_str()),
            _ => None,
        }));
        for id in scenes {
            if !self.scenes.iter().any(|s| s.id == id) {
                problems.push(format!("There is no scene `{id}`"));
            }
        }
        problems
    }

    /// Who else controls the lamps that `rule` does.
    pub fn overlaps(&self, rule: &Rule) -> Vec<String> {
        let mine = commanded_by(rule);
        let mut overlaps = Vec::new();
        for lamp in &mine {
            for other in &self.rules {
                if other.id != rule.id && commanded_by(other).contains(lamp) {
                    let name = if other.name.is_empty() {
                        &other.id
                    } else {
                        &other.name
                    };
                    overlaps.push(format!("The rule \u{201c}{name}\u{201d} also sets {lamp}"));
                }
            }
            for room in &self.rooms {
                if room.config.enabled && room.config.lights.contains(lamp) {
                    overlaps.push(format!(
                        "Automatic light in {} also sets {lamp}",
                        room.config.room
                    ));
                }
            }
        }
        overlaps
    }

    /// The rule's traces, newest first.
    ///
    /// # Errors
    /// The store can't be read.
    pub async fn traces_of(&self, rule_id: &str, limit: i64) -> Result<Vec<Trace>> {
        Ok(self.store.traces(rule_id, limit).await?)
    }

    /// Each rule's last run.
    ///
    /// # Errors
    /// The store can't be read.
    pub async fn last_runs(&self) -> Result<HashMap<String, Trace>> {
        Ok(self.store.last_runs().await?)
    }

    // ------------------------------------------------------ conditions

    fn local(&self, t: DateTime<Utc>) -> DateTime<chrono::FixedOffset> {
        t.with_timezone(&self.tz).fixed_offset()
    }

    fn vars(&self, rule: &Rule, payload: &Value, now: DateTime<Utc>) -> Vars {
        let inputs = rule
            .inputs
            .iter()
            .map(|(name, subject)| (name.clone(), input(self.seen.get(subject), now)))
            .collect();
        Vars {
            payload: payload.clone(),
            inputs,
            now: self.local(now),
            sun_elevation: self.location.map(|at| sun_elevation(at, now)),
            house: self.house,
        }
    }

    /// `Err` says why the condition doesn't hold.
    async fn check(&self, expr: &Expr, vars: Vars, no: &str) -> Result<(), Reason> {
        let missing = vars
            .inputs
            .iter()
            .find(|(_, v)| v["known"] == false)
            .map(|(name, _)| name.clone());
        match (eval_bool_with_timeout(expr, vars).await, missing) {
            (Ok(true), _) => Ok(()),
            (Ok(false), _) => Err(Reason {
                text: no.to_owned(),
                is_false: true,
            }),
            (Err(_), Some(name)) => Err(Reason {
                text: format!("`{name}` has not reported yet"),
                is_false: false,
            }),
            (Err(e), None) => {
                warn!(error = %e, "condition failed");
                Err(Reason {
                    text: format!("the condition failed: {e}"),
                    is_false: false,
                })
            }
        }
    }

    fn first_in_a_while(
        &mut self,
        rule_id: &str,
        trigger: &str,
        payload: &Value,
        now: DateTime<Utc>,
    ) -> bool {
        self.recent_messages
            .retain(|_, t| now - *t < IDEMPOTENCY_TTL);
        let key = format!("{rule_id}|{trigger}|{payload}");
        self.recent_messages.insert(key, now).is_none()
    }

    /// Count this run, and pause the rule if there are too many.
    async fn runs_too_often(&mut self, rule: &Rule, now: DateTime<Utc>) -> bool {
        let recent = self.recent_runs.entry(rule.id.clone()).or_default();
        while recent
            .front()
            .is_some_and(|t| now - *t >= TimeDelta::minutes(1))
        {
            recent.pop_front();
        }
        recent.push_back(now);
        if recent.len() <= MAX_RUNS_PER_MINUTE {
            return false;
        }
        recent.clear();
        self.paused_until.insert(rule.id.clone(), now + PAUSE);
        let reason = format!(
            "ran more than {MAX_RUNS_PER_MINUTE} times in a minute; paused for {} minutes",
            PAUSE.num_minutes()
        );
        error!(rule = %rule.id, "{reason}");
        self.skipped(rule, "", reason.clone(), json!({}), now).await;
        let alert = json!({ "rule_id": rule.id, "message": format!("Rule {} {reason}", rule.id) });
        let sent = self
            .out
            .publish(
                ALERT_SUBJECT,
                "application/json",
                alert.to_string().into_bytes(),
            )
            .await;
        if let Err(e) = sent {
            warn!(error = %format!("{e:#}"), "could not send the alert");
        }
        true
    }

    // --------------------------------------------------------- records

    async fn skipped(
        &mut self,
        rule: &Rule,
        trigger: &str,
        reason: String,
        detail: Value,
        now: DateTime<Utc>,
    ) {
        debug!(rule = %rule.id, trigger, reason, "did not run");
        if let Some((id, last)) = self.last_skip.get(&rule.id) {
            if *last == reason {
                log_error(self.store.repeat_trace(*id, now, &detail).await);
                return;
            }
        }
        if let Some(id) = self
            .trace(rule, trigger, "skipped", reason.clone(), detail, now)
            .await
        {
            self.last_skip.insert(rule.id.clone(), (id, reason));
        }
    }

    async fn trace(
        &mut self,
        rule: &Rule,
        trigger: &str,
        outcome: &str,
        reason: String,
        detail: Value,
        now: DateTime<Utc>,
    ) -> Option<i64> {
        self.last_skip.remove(&rule.id);
        let trace = Trace {
            first_at: now,
            last_at: now,
            times: 1,
            trigger: trigger.to_owned(),
            outcome: outcome.to_owned(),
            reason,
            detail,
        };
        log_error(self.store.add_trace(&rule.id, &trace).await)
    }

    async fn record(&self, rule: &Rule, trigger: &str, sent: &Value) {
        let entry = json!({ "rule_id": rule.id, "trigger": trigger, "sent": sent });
        self.audit_entry("automation.rule_fired", entry).await;
    }

    async fn dead_letter(&self, rule: &Rule, trigger: &str, reason: &str, now: DateTime<Utc>) {
        let record = json!({
            "rule_id": rule.id,
            "trigger_subject": trigger,
            "reason": reason,
            "at_unix_ms": now.timestamp_millis(),
        });
        // Best effort: if the bus is down this fails too, and the reason is
        // already in the log and the trace.
        let _ = self
            .out
            .publish(
                DLQ_SUBJECT,
                "application/json",
                record.to_string().into_bytes(),
            )
            .await;
    }
}

/// `cmd.<plugin>.<device>.…` → `<plugin>/<device>`
fn commanded(subject: &str) -> Option<String> {
    let mut parts = subject.strip_prefix("cmd.")?.split('.');
    let (plugin, device) = (parts.next()?, parts.next()?);
    // Not `cmd.system.cancel`.
    parts.next()?;
    Some(format!("{plugin}/{device}"))
}

/// The devices that a rule sends commands to.
fn commanded_by(rule: &Rule) -> BTreeSet<String> {
    rule.actions
        .iter()
        .filter_map(|action| match action {
            RawAction::Light(light) => commanded(&light.subject),
            RawAction::Publish { subject, .. } => commanded(subject),
            _ => None,
        })
        .collect()
}

/// Why a condition didn't hold.
struct Reason {
    text: String,
    /// It was evaluated and came out false, rather than failing.
    is_false: bool,
}

/// The value in a decoded `EntityState`; for other messages all of it.
fn value_of(payload: &Value) -> &Value {
    payload.get("value").unwrap_or(payload)
}

/// An input as `when` sees it: the message's fields plus `known` and `age_s`.
fn input(seen: Option<&Seen>, now: DateTime<Utc>) -> Value {
    let Some(seen) = seen else {
        return json!({ "known": false });
    };
    let mut fields = match &seen.payload {
        Value::Object(fields) => fields.clone(),
        other => Map::from_iter([("value".to_owned(), other.clone())]),
    };
    let measured = measured(seen);
    fields.insert("known".into(), true.into());
    fields.insert("age_s".into(), (now - measured).num_seconds().max(0).into());
    Value::Object(fields)
}

/// When a value was measured, or else when it arrived.
fn measured(seen: &Seen) -> DateTime<Utc> {
    seen.payload
        .get("at")
        .and_then(Value::as_str)
        .and_then(|at| at.split('.').next()?.parse().ok())
        .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
        .unwrap_or(seen.at)
}

/// What a trace says about a condition's surroundings.
fn detail(vars: &Vars) -> Value {
    let inputs: Map<_, _> = vars
        .inputs
        .iter()
        .map(|(name, v)| (name.clone(), v.get("value").cloned().unwrap_or_default()))
        .collect();
    json!({
        "value": value_of(&vars.payload),
        "inputs": inputs,
        "time": vars.now.format("%H:%M").to_string(),
        "house": vars.house,
        "sun_elevation": vars.sun_elevation.map(|e| (e * 10.0).round() / 10.0),
    })
}

fn log_message(rule: &Rule, level: &str, message: &str) {
    match level {
        "trace" => tracing::trace!(rule = %rule.id, "{message}"),
        "debug" => debug!(rule = %rule.id, "{message}"),
        "warn" => warn!(rule = %rule.id, "{message}"),
        "error" => error!(rule = %rule.id, "{message}"),
        _ => info!(rule = %rule.id, "{message}"),
    }
}

/// The engine keeps going on what it has in memory if the disk fails.
fn log_error<T>(result: crate::store::Result<T>) -> Option<T> {
    result
        .inspect_err(|e| error!(error = %e, "could not write to the automation database"))
        .ok()
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::time::copenhagen::Copenhagen;
    use std::path::Path;
    use std::sync::Mutex;

    const MOTION: &str = "device.zigbee2mqtt.hall.occupancy.state";
    const CLOUDS: &str = "device.weather.home.cloud_cover.state";
    const DAYLIGHT: &str = "device.weather.home.daylight.state";

    /// Records what is published, or refuses it.
    #[derive(Clone, Default)]
    struct Spy {
        sent: Arc<Mutex<Vec<(String, Value)>>>,
        down: Arc<Mutex<bool>>,
    }

    #[async_trait]
    impl Actuator for Spy {
        async fn publish(&self, subject: &str, _: &str, payload: Vec<u8>) -> Result<()> {
            if *self.down.lock().unwrap() {
                anyhow::bail!("bus is down");
            }
            let payload = serde_json::from_slice(&payload).unwrap();
            self.sent.lock().unwrap().push((subject.into(), payload));
            Ok(())
        }
    }

    /// A house whose clock only moves when told to.
    struct House {
        core: Core<Spy, Copenhagen>,
        spy: Spy,
        now: DateTime<Utc>,
        rules: Vec<Rule>,
        db: tempfile::TempDir,
    }

    impl House {
        async fn new(rules: &[&str]) -> Self {
            Self::with(
                rules.iter().map(|r| Rule::from_yaml(r).unwrap()).collect(),
                "2026-06-15T12:00:00+02:00",
            )
            .await
        }

        async fn with(rules: Vec<Rule>, now: &str) -> Self {
            let db = tempfile::tempdir().unwrap();
            let (spy, now) = (Spy::default(), now.parse().unwrap());
            let core = Self::start(&spy, db.path(), &rules, &[], now).await;
            Self {
                core,
                spy,
                now,
                rules,
                db,
            }
        }

        async fn start(
            spy: &Spy,
            db: &Path,
            rules: &[Rule],
            known: &[(String, Value)],
            now: DateTime<Utc>,
        ) -> Core<Spy, Copenhagen> {
            let store = Store::open(&db.join("a.db")).await.unwrap();
            let copenhagen = Location {
                latitude: 55.68,
                longitude: 12.57,
            };
            let tz = Copenhagen;
            let mut core = Core::new(spy.clone(), tz, Some(copenhagen), store, None)
                .await
                .unwrap();
            for (subject, payload) in known {
                core.restore(subject, payload.clone(), now);
            }
            core.set_rules(rules.to_vec(), now).await.unwrap();
            core
        }

        /// Stop, and start again after `minutes`.
        async fn restart_after(&mut self, minutes: i64) {
            self.now += TimeDelta::minutes(minutes);
            let known: Vec<_> = self
                .core
                .seen
                .iter()
                .map(|(s, seen)| (s.clone(), seen.payload.clone()))
                .collect();
            self.core = Self::start(&self.spy, self.db.path(), &self.rules, &known, self.now).await;
        }

        async fn report(&mut self, subject: &str, value: impl Into<Value>) {
            let payload = json!({ "value": value.into() });
            self.core.on_message(subject, payload, self.now).await;
        }

        /// Let time pass, second by second.
        async fn pass(&mut self, seconds: i64) {
            for _ in 0..seconds {
                self.now += TimeDelta::seconds(1);
                self.core.tick(self.now).await;
            }
        }

        /// The last token of each subject published on since last asked.
        fn sent(&self) -> Vec<String> {
            self.spy
                .sent
                .lock()
                .unwrap()
                .drain(..)
                .map(|(s, _)| s.rsplit('.').next().unwrap().to_owned())
                .collect()
        }

        async fn traces(&self) -> Vec<(String, String, i64)> {
            let id = &self.rules[0].id;
            let traces = self.core.store.traces(id, 50).await.unwrap();
            traces
                .into_iter()
                .map(|t| (t.outcome, t.reason, t.times))
                .collect()
        }
    }

    fn rule(rest: &str) -> String {
        format!("id: r\ninputs: {{ motion: {MOTION} }}\n{rest}\n")
    }

    const ON: &str = "!publish { subject: cmd.x.on, iot_type: t }";
    const OFF: &str = "!publish { subject: cmd.x.off, iot_type: t }";

    fn off_when_empty() -> String {
        rule(&format!(
            "triggers: [{{ state: motion, to: false, for: 5m }}]\nactions: [{OFF}]"
        ))
    }

    // ------------------------------------------------------ durations

    #[tokio::test]
    async fn turns_off_five_minutes_after_the_last_motion() {
        let mut house = House::new(&[&off_when_empty()]).await;
        house.report(MOTION, true).await;
        house.report(MOTION, false).await;
        house.pass(240).await;
        house.report(MOTION, true).await;
        house.report(MOTION, false).await;
        house.pass(200).await;
        // Sensors repeat themselves. That doesn't restart the wait.
        house.report(MOTION, false).await;
        house.pass(99).await;
        assert!(house.sent().is_empty());
        house.pass(1).await;
        assert_eq!(house.sent(), ["off"]);
        house.report(MOTION, false).await;
        house.pass(600).await;
        assert!(house.sent().is_empty(), "once per stretch");
    }

    #[tokio::test]
    async fn a_duration_survives_a_restart() {
        let mut house = House::new(&[&off_when_empty()]).await;
        house.report(MOTION, false).await;
        house.pass(60).await;
        house.restart_after(2).await;
        house.pass(119).await;
        assert!(house.sent().is_empty());
        house.pass(1).await;
        assert_eq!(house.sent(), ["off"]);

        house.restart_after(60).await;
        house.pass(600).await;
        assert!(house.sent().is_empty(), "already fired before the restart");

        house.report(MOTION, true).await;
        house.report(MOTION, false).await;
        house.restart_after(60).await;
        house.pass(1).await;
        assert_eq!(house.sent(), ["off"], "ran out while it was down");
    }

    #[tokio::test]
    async fn an_edited_rule_starts_over_and_others_do_not() {
        let other = off_when_empty().replace("id: r", "id: other");
        let mut house = House::new(&[&off_when_empty(), &other]).await;
        house.report(MOTION, false).await;
        house.pass(240).await;
        house.rules[0] = Rule::from_yaml(&off_when_empty().replace("5m", "2m")).unwrap();
        let rules = house.rules.clone();
        house.core.set_rules(rules, house.now).await.unwrap();
        house.pass(60).await;
        assert_eq!(house.sent(), ["off"], "the untouched rule");
        house.pass(60).await;
        assert_eq!(house.sent(), ["off"], "the edited rule");
        house.core.set_rules(Vec::new(), house.now).await.unwrap();
        house.report(MOTION, true).await;
        house.report(MOTION, false).await;
        house.pass(600).await;
        assert!(house.sent().is_empty(), "deleted rules are gone");
    }

    // ------------------------------------------------------- triggers

    #[tokio::test]
    async fn a_state_trigger_needs_a_change() {
        let mut house = House::new(&[&rule(&format!(
            "triggers: [{{ state: motion, to: true }}]\nactions: [{ON}]"
        ))])
        .await;
        house.report(MOTION, true).await;
        assert!(house.sent().is_empty(), "the first value is not a change");
        house.report(MOTION, true).await;
        assert!(house.sent().is_empty());
        house.report(MOTION, false).await;
        house.report(MOTION, true).await;
        assert_eq!(house.sent(), ["on"]);
        house.restart_after(1).await;
        assert!(house.sent().is_empty(), "replayed values wake nothing");
    }

    #[tokio::test]
    async fn a_limit_fires_when_crossed() {
        let mut house = House::new(&[&rule(&format!(
            "triggers: [{{ state: motion, above: 25 }}]\nactions: [{ON}]"
        ))])
        .await;
        for value in [24.0, 25.0, 25.1, 27.0, 20.0, 26.0] {
            house.report(MOTION, value).await;
        }
        assert_eq!(house.sent(), ["on", "on"]);
    }

    #[tokio::test]
    async fn two_presses_of_a_button_are_two_events() {
        let mut house = House::new(&[&rule(&format!(
            "triggers: [{{ event: motion, value: single }}]\nactions: [{ON}]"
        ))])
        .await;
        for press in ["single", "single", "double"] {
            house.report(MOTION, press).await;
        }
        assert_eq!(house.sent(), ["on", "on"]);
    }

    #[tokio::test]
    async fn clock_times_fire_once_and_are_not_made_up_for_much_later() {
        let mut house = House::new(&[&rule(&format!(
            "triggers: [{{ at: '12:10' }}]\nactions: [{ON}]"
        ))])
        .await;
        house.pass(599).await;
        assert!(house.sent().is_empty());
        house.pass(1).await;
        assert_eq!(house.sent(), ["on"]);
        house.restart_after(0).await;
        house.pass(120).await;
        assert!(house.sent().is_empty(), "again after a restart");

        house.restart_after(24 * 60 - 1).await;
        house.pass(1).await;
        assert_eq!(house.sent(), ["on"], "missed by a minute");

        house.restart_after(25 * 60).await;
        house.pass(1).await;
        assert!(house.sent().is_empty(), "missed by an hour");
        assert_eq!(house.traces().await[0].1, "missed at 2026-06-17 12:10");
    }

    #[tokio::test]
    async fn sunset_with_an_offset() {
        // Sunset in Copenhagen that day is at about 21:55.
        let rules = vec![Rule::from_yaml(&rule(&format!(
            "triggers: [{{ sun: sunset, offset: -30m }}]\nwhen: sun.elevation > 0.0\nactions: [{ON}]"
        )))
        .unwrap()];
        let mut house = House::with(rules, "2026-06-15T21:15:00+02:00").await;
        house.pass(5 * 60).await;
        assert!(house.sent().is_empty());
        house.pass(10 * 60).await;
        assert_eq!(house.sent(), ["on"]);
    }

    // ----------------------------------------------------------- runs

    fn pulse(mode: &str) -> String {
        rule(&format!(
            "triggers: [{{ event: motion }}]\nmode: {mode}\nactions: [{ON}, !wait 1m, {OFF}]"
        ))
    }

    #[tokio::test]
    async fn a_wait_survives_a_restart() {
        let mut house = House::new(&[&pulse("restart")]).await;
        house.report(MOTION, true).await;
        assert_eq!(house.sent(), ["on"]);
        house.pass(30).await;
        house.restart_after(0).await;
        house.pass(29).await;
        assert!(house.sent().is_empty());
        house.pass(1).await;
        assert_eq!(house.sent(), ["off"]);
        house.restart_after(5).await;
        house.pass(5).await;
        assert!(house.sent().is_empty(), "finished runs are forgotten");
        let outcomes: Vec<_> = house.traces().await.into_iter().map(|t| t.0).collect();
        assert_eq!(outcomes, ["ran", "waiting"]);
    }

    #[tokio::test]
    async fn modes_decide_about_overlapping_runs() {
        for (mode, at_once, later) in [
            ("restart", &["on", "on"][..], &["off"][..]),
            ("single", &["on"], &["off"]),
            ("queued", &["on"], &["off", "on", "off"]),
        ] {
            let mut house = House::new(&[&pulse(mode)]).await;
            house.report(MOTION, 1).await;
            house.report(MOTION, 2).await;
            assert_eq!(house.sent(), at_once, "{mode}");
            house.restart_after(0).await;
            house.pass(200).await;
            assert_eq!(house.sent(), later, "{mode}");
        }
    }

    #[tokio::test]
    async fn require_stops_a_run() {
        let mut house = House::new(&[&rule(&format!(
            "triggers: [{{ event: motion }}]\n\
             actions: [!wait 10s, !require 'motion.value == false', {OFF}]"
        ))])
        .await;
        house.report(MOTION, true).await;
        house.pass(10).await;
        assert!(house.sent().is_empty());
        let traces = house.traces().await;
        assert_eq!(traces[0].0, "stopped");
        assert_eq!(traces[0].1, "`motion.value == false` is false");
    }

    #[tokio::test]
    async fn a_failed_action_is_traced_and_may_be_tried_again() {
        let mut house = House::new(&[&rule(&format!(
            "triggers: [{{ event: motion }}]\nfire: becomes_true\nactions: [{ON}]"
        ))])
        .await;
        *house.spy.down.lock().unwrap() = true;
        house.report(MOTION, true).await;
        assert_eq!(house.traces().await[0].0, "failed");
        *house.spy.down.lock().unwrap() = false;
        house.report(MOTION, true).await;
        house.report(MOTION, true).await;
        assert_eq!(house.sent(), ["on"]);
    }

    #[tokio::test]
    async fn a_rule_that_wakes_itself_is_paused() {
        let mut house = House::new(&[&rule(&format!(
            "triggers: [{{ event: motion }}]\nactions: [{ON}]"
        ))])
        .await;
        for i in 0..100 {
            house.report(MOTION, i).await;
        }
        let sent = house.sent();
        assert_eq!(sent.len(), 61);
        assert_eq!(sent[60], "automation", "the alert");
        house.pass(601).await;
        house.report(MOTION, 1).await;
        assert_eq!(house.sent(), ["on"]);
    }

    #[tokio::test]
    async fn repeated_reasons_share_a_trace() {
        let mut house = House::new(&[&rule(&format!(
            "triggers: [{{ event: motion }}]\nwhen: motion.value > 5\nactions: [{ON}]"
        ))])
        .await;
        for value in [1, 2, 3, 9, 4] {
            house.report(MOTION, value).await;
        }
        let no = "the condition is false".to_owned();
        assert_eq!(
            house.traces().await,
            [
                ("skipped".into(), no.clone(), 1),
                ("ran".into(), String::new(), 1),
                ("skipped".into(), no, 3),
            ]
        );
    }

    #[tokio::test]
    async fn every_message_ignores_an_immediate_repeat() {
        let mut house =
            House::new(&[&rule(&format!("triggers: [{MOTION}]\nactions: [{ON}]"))]).await;
        house.report(MOTION, true).await;
        house.report(MOTION, true).await;
        assert_eq!(house.sent(), ["on"]);
        house.pass(5).await;
        house.report(MOTION, true).await;
        assert_eq!(house.sent(), ["on"]);
    }

    #[tokio::test]
    async fn conditions_see_when_a_value_was_measured() {
        let mut house = House::new(&[&rule(&format!(
            "triggers: [{MOTION}]\nwhen: motion.known && motion.age_s == 90\nactions: [{ON}]"
        ))])
        .await;
        let at = format!("{}.000000000", house.now.timestamp() - 90);
        let payload = json!({ "value": true, "at": at });
        house.core.on_message(MOTION, payload, house.now).await;
        assert_eq!(house.sent(), ["on"]);
    }

    // ----------------------------------------------------- room light

    #[tokio::test]
    async fn a_room_is_lit_and_a_rule_can_take_over() {
        const SWITCH: &str = "device.zigbee2mqtt.lamp.switch.state";
        let rule = rule(
            "triggers: [{ event: motion, value: film }]\n\
             actions: [!light { target: zigbee2mqtt/lamp, on: false }]",
        );
        let mut house = House::new(&[&rule]).await;
        let config: room_light::Config = serde_yaml::from_str(&format!(
            "room: hall\noccupied_by: [{MOTION}]\nlights: [zigbee2mqtt/lamp]\n\
             only_when_dark: false\ndim_before_off: null"
        ))
        .unwrap();
        house.report(SWITCH, false).await;
        house
            .core
            .set_rooms(vec![config.clone()], house.now)
            .await
            .unwrap();
        house.report(MOTION, true).await;
        assert_eq!(house.sent(), ["light"]);
        house.report(SWITCH, true).await;
        house.report(MOTION, false).await;
        house.pass(200).await;

        // The wait goes on after a restart.
        house.restart_after(0).await;
        house.core.set_rooms(vec![config], house.now).await.unwrap();
        house.pass(99).await;
        assert!(house.sent().is_empty());
        house.pass(1).await;
        assert_eq!(house.sent(), ["light"]);
        house.report(SWITCH, false).await;
        house.report(MOTION, true).await;
        house.report(SWITCH, true).await;
        house.pass(10).await;
        house.sent();

        house.report(MOTION, "film").await;
        assert_eq!(house.sent(), ["light"], "the rule");
        house.report(SWITCH, false).await;
        house.report(MOTION, true).await;
        house.pass(60).await;
        assert!(house.sent().is_empty(), "the room leaves it off");
        let status = &house.core.room_status(house.now)["hall"];
        assert_eq!(status.phase, room_light::Phase::Manual);
        let traces = house.core.store.traces("room:hall", 50).await.unwrap();
        assert_eq!(traces.len(), 4);
    }

    // --------------------------------------------- scenes and the house

    const LAMP_SWITCH: &str = "device.zigbee2mqtt.lamp.switch.state";
    const LAMP_LEVEL: &str = "device.zigbee2mqtt.lamp.brightness.state";

    impl House {
        /// `film`: the lamp at 15 %. `night`: the lamp off, and night mode.
        async fn with_scenes(rules: &[&str]) -> Self {
            let mut house = Self::new(rules).await;
            house.core.set_scenes(scenes());
            house.report(LAMP_SWITCH, true).await;
            house.report(LAMP_LEVEL, 80).await;
            house
        }

        async fn start_scene(&mut self, id: &str) {
            self.core.start_scene(id, "test", self.now).await.unwrap();
        }

        /// The values of the light commands since last asked.
        fn looks(&self) -> Vec<Value> {
            self.spy
                .sent
                .lock()
                .unwrap()
                .drain(..)
                .map(|(_, p)| p["value"].clone())
                .collect()
        }
    }

    fn scenes() -> Vec<Scene> {
        [
            "id: film\nname: Film\nlights: { zigbee2mqtt/lamp: { brightness: 15 } }",
            "id: night\nname: Good night\nhouse: night\nlights: { zigbee2mqtt/lamp: { on: false } }",
        ]
        .map(|yaml| serde_yaml::from_str(yaml).unwrap())
        .to_vec()
    }

    #[tokio::test]
    async fn a_scene_is_active_until_a_lamp_changes_and_can_be_undone() {
        let mut house = House::with_scenes(&[]).await;
        house.start_scene("film").await;
        assert_eq!(house.looks(), [json!({ "on": true, "brightness": 15.0 })]);
        assert!(!house.core.scene_status()["film"].active);
        house.report(LAMP_LEVEL, 15.3).await;
        assert!(house.core.scene_status()["film"].active);
        // Pressed again. That doesn't make the scene its own past.
        house.start_scene("film").await;
        house.looks();
        house.pass(20).await;
        assert!(house.looks().is_empty(), "the lamp has answered");

        house.restart_after(1).await;
        house.core.set_scenes(scenes());
        assert_eq!(house.core.undoable(), Some("film"));
        house.core.undo("test", house.now).await.unwrap();
        assert_eq!(house.looks(), [json!({ "on": true, "brightness": 80.0 })]);
        assert!(house.core.undo("test", house.now).await.is_err());
        house.report(LAMP_LEVEL, 80).await;
        assert!(!house.core.scene_status()["film"].active);
    }

    #[tokio::test]
    async fn a_lamp_that_does_not_answer_is_asked_once_more_and_then_named() {
        let mut house = House::with_scenes(&[]).await;
        house.start_scene("film").await;
        house.pass(30).await;
        assert_eq!(house.looks().len(), 2);
        assert_eq!(
            house.core.scene_status()["film"].silent,
            ["zigbee2mqtt/lamp"]
        );
        house.report(LAMP_LEVEL, 50).await;
        assert!(house.core.scene_status()["film"].silent.is_empty());
    }

    #[tokio::test]
    async fn a_change_right_after_the_scene_is_not_overruled() {
        let mut house = House::with_scenes(&[]).await;
        house.start_scene("film").await;
        house.report(LAMP_LEVEL, 15).await;
        house.report(LAMP_LEVEL, 60).await;
        house.looks();
        house.pass(30).await;
        assert!(house.looks().is_empty());
    }

    #[tokio::test]
    async fn a_scene_is_saved_from_how_the_lamps_are() {
        let mut house = House::with_scenes(&[]).await;
        let color = json!({ "hue": 30, "saturation": 70 });
        house
            .report("device.zigbee2mqtt.lamp.color.state", color)
            .await;
        let lamp = "zigbee2mqtt/lamp".to_owned();
        let now = house.core.settings_now(std::slice::from_ref(&lamp));
        assert_eq!(
            json!(now.unwrap()),
            json!({ "zigbee2mqtt/lamp":
                { "on": true, "brightness": 80.0, "color": { "hue": 30.0, "saturation": 70.0 } } })
        );
        house.report(LAMP_SWITCH, false).await;
        let now = house.core.settings_now(&[lamp]);
        assert_eq!(
            json!(now.unwrap()),
            json!({ "zigbee2mqtt/lamp": { "on": false } })
        );
        let unknown = house.core.settings_now(&["zigbee2mqtt/new".into()]);
        assert!(unknown.unwrap_err().contains("has not reported"));
    }

    #[tokio::test]
    async fn voice_starts_a_scene_and_rules_hear_of_it() {
        let on_night = "id: a\ntriggers: [{ house: night }]\nactions: [!scene film]";
        let on_film = format!(
            "id: b\ntriggers: [{{ scene: film }}]\nwhen: house.mode == 'night'\nactions: [{ON}, !house home]"
        );
        let mut house = House::with_scenes(&[on_night, &on_film]).await;
        let say = |target: &str| json!({ "args": { "target": target } });
        let now = house.now;
        house.core.on_message(SCENE_INTENT, say("party"), now).await;
        assert!(house.sent().is_empty());
        house
            .core
            .on_message(SCENE_INTENT, say("good night"), now)
            .await;
        assert_eq!(house.sent(), ["light", "light", "on"]);
        assert_eq!(house.core.house(), HouseMode::Home);

        house.core.set_house(HouseMode::Away, "test", now).await;
        house.restart_after(1).await;
        assert_eq!(house.core.house(), HouseMode::Away);
    }

    #[tokio::test]
    async fn trying_a_rule_tells_what_it_would_do_and_does_nothing() {
        let mut house = House::with_scenes(&[]).await;
        let rule = Rule::from_yaml(
            "id: a\ninputs: { lamp: device.zigbee2mqtt.lamp.switch.state }\n\
             triggers: [{ state: lamp, to: true, for: 2h }]\n\
             when: lamp.value && house.mode == 'night'\n\
             actions:\n  - !light { target: zigbee2mqtt/lamp, on: false }\n  - !wait 1m\n  \
             - !require lamp.value == false\n  - !scene film",
        )
        .unwrap();
        let no = house.core.try_rule(&rule, house.now).await;
        assert_eq!(no["reason"], "the condition is false");
        let now = house.now;
        house.core.set_house(HouseMode::Night, "test", now).await;
        let yes = house.core.try_rule(&rule, now).await;
        assert_eq!(yes["would_run"], true);
        assert_eq!(yes["detail"]["inputs"]["lamp"], true);
        assert_eq!(
            yes["steps"],
            json!([
                { "do": "light", "target": "zigbee2mqtt/lamp", "value": { "on": false } },
                { "do": "wait", "span": "1m" },
                { "do": "require", "condition": "lamp.value == false", "stops_now": "it is false" },
                { "do": "scene", "scene": "film" },
            ])
        );
        assert!(house.sent().is_empty());
        assert!(house.core.traces_of("a", 9).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_rule_that_cannot_work_or_has_company_says_so() {
        let mut house = House::with_scenes(&[]).await;
        house
            .report("device.zigbee2mqtt.bulb.switch.state", true)
            .await;
        let other = Rule::from_yaml(
            "id: b\ninputs: { x: device.zigbee2mqtt.gone.switch.state }\n\
             triggers: [{ scene: party }, { state: x }]\n\
             actions: [!light { target: zigbee2mqtt/lamp, on: true }]",
        )
        .unwrap();
        let problems = house.core.problems(&other);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].contains("zigbee2mqtt/gone") && problems[1].contains("party"));

        assert!(house.core.overlaps(&other).is_empty());
        let config: room_light::Config = serde_yaml::from_str(&format!(
            "room: hall\noccupied_by: [{MOTION}]\nlights: [zigbee2mqtt/lamp]"
        ))
        .unwrap();
        let now = house.now;
        house.core.set_rooms(vec![config], now).await.unwrap();
        house
            .core
            .set_rules(vec![other.clone()], now)
            .await
            .unwrap();
        assert_eq!(house.core.overlaps(&other).len(), 1, "not with itself");
        let twin = Rule {
            id: "c".into(),
            ..other
        };
        assert_eq!(house.core.overlaps(&twin).len(), 2);
    }

    #[tokio::test]
    async fn scenes_that_start_each_other_stop() {
        let mut house = House::with_scenes(&[
            "id: a\ntriggers: [{ scene: film }]\nactions: [!scene night]",
            "id: b\ntriggers: [{ scene: night }]\nactions: [!scene film]",
        ])
        .await;
        house.start_scene("film").await;
        assert!(house.sent().len() < 200);
        assert_eq!(house.traces().await[0].0, "skipped");
    }

    #[tokio::test]
    async fn a_scene_takes_the_room_over_even_while_it_is_turning_on() {
        let mut house = House::with_scenes(&[]).await;
        house.report(LAMP_SWITCH, false).await;
        let config: room_light::Config = serde_yaml::from_str(&format!(
            "room: hall\noccupied_by: [{MOTION}]\nlights: [zigbee2mqtt/lamp]\nonly_when_dark: false"
        ))
        .unwrap();
        house.core.set_rooms(vec![config], house.now).await.unwrap();
        house.report(MOTION, true).await;
        assert_eq!(house.looks()[0]["brightness"], 80.0);
        // Before the lamp has answered the room.
        house.start_scene("film").await;
        house.report(LAMP_SWITCH, true).await;
        house.report(LAMP_LEVEL, 15).await;
        house.looks();
        house.pass(600).await;
        assert!(house.looks().is_empty(), "the room leaves the scene alone");
        assert!(house.core.scene_status()["film"].active);
    }

    // ------------------------------------------- the weather examples

    async fn weather(example: &str, time: &str) -> House {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/rules");
        let rule = Rule::from_file(&dir.join(example)).unwrap();
        House::with(vec![rule], &format!("2026-06-15T{time}:00+02:00")).await
    }

    /// Report the cloud cover. Did the rule fire?
    async fn clouds(house: &mut House, percent: f64) -> bool {
        house.report(CLOUDS, percent).await;
        !house.sent().is_empty()
    }

    #[tokio::test]
    async fn overcast_lamp_turns_on_once_per_overcast_spell() {
        let mut house = weather("overcast-lamp-on.yaml", "12:00").await;
        assert!(!clouds(&mut house, 100.0).await);
        assert_eq!(house.traces().await[0].1, "`daylight` has not reported yet");
        house.report(DAYLIGHT, true).await;
        assert!(clouds(&mut house, 100.0).await);
        assert!(!clouds(&mut house, 97.0).await, "still overcast");
        house.restart_after(1).await;
        assert!(!clouds(&mut house, 98.0).await, "still, after a restart");
        assert!(!clouds(&mut house, 40.0).await);
        assert!(clouds(&mut house, 95.0).await, "overcast again");
    }

    #[tokio::test]
    async fn overcast_lamp_does_not_turn_on_in_the_dark_or_early() {
        let mut noon = weather("overcast-lamp-on.yaml", "12:00").await;
        noon.report(DAYLIGHT, false).await;
        assert!(!clouds(&mut noon, 100.0).await);

        let mut early = weather("overcast-lamp-on.yaml", "05:00").await;
        early.report(DAYLIGHT, true).await;
        assert!(!clouds(&mut early, 100.0).await);
    }

    #[tokio::test]
    async fn overcast_lamp_turns_off_when_it_clears_or_at_bedtime() {
        let mut evening = weather("overcast-lamp-off.yaml", "18:00").await;
        evening.report(DAYLIGHT, false).await;
        assert!(
            !clouds(&mut evening, 10.0).await,
            "a clear sky after sunset is no reason to turn it off"
        );
        evening.report(DAYLIGHT, true).await;
        assert!(!clouds(&mut evening, 80.0).await);
        assert!(clouds(&mut evening, 10.0).await);

        let mut bedtime = weather("overcast-lamp-off.yaml", "23:00").await;
        bedtime.report(DAYLIGHT, false).await;
        assert!(clouds(&mut bedtime, 100.0).await);
        assert!(!clouds(&mut bedtime, 100.0).await);
    }
}

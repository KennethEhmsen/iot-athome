//! Connects [`Core`], which decides what rules do, to the bus, the clock and
//! the rules directory.
//!
//! At startup the engine first learns every device's last known value from
//! the `DEVICE_STATE` stream, without waking any rule. Then it takes messages
//! from `device.>` and `command.intent.>`, and looks once a second for timers
//! that ran out and rule files that changed.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use chrono::{DateTime, Local, Utc};
use futures::StreamExt as _;
use iot_audit::AuditLog;
use iot_bus::Bus;
use iot_proto_core::iot::automation::v1::{House, RoomLight, Scene as SceneProto};
use iot_proto_core::iot::device::v1::EntityState;
use prost::Message as _;
use serde_json::json;
use tokio::sync::mpsc;
use tonic::Status;
use tracing::{debug, info, warn};

use crate::api::{HouseTask, SaveScene, Task};
use crate::core::{Actuator, Core};
use crate::dir::Dir;
use crate::room_light;
use crate::rule::{Rule, RuleDir};
use crate::rule_edit;
use crate::scene::{self, Scene};
use crate::store::Store;
use crate::time::Location;

/// Attempts at reading the last known values. The registry creates the
/// stream and may still be starting.
const RESTORE_ATTEMPTS: u32 = 5;

/// What the panel can change. Each is `None` if this engine doesn't do that.
#[derive(Debug, Default)]
struct Dirs {
    rules: Option<RuleDir>,
    rooms: Option<Dir<room_light::Config>>,
    scenes: Option<Dir<Scene>>,
}

/// A configured engine; [`Engine::run`] starts it.
#[derive(Debug)]
pub struct Engine {
    /// Used if there is no rules directory.
    fixed: Vec<Rule>,
    dirs: Dirs,
    tasks: Option<mpsc::Receiver<Task>>,
    bus: Bus,
    audit: Option<Arc<AuditLog>>,
    store: Option<Store>,
    location: Option<Location>,
    clock: fn() -> DateTime<Utc>,
}

#[async_trait]
impl Actuator for Bus {
    /// Fails while disconnected. The NATS client would queue the message, and
    /// a light that switches minutes later is worse than an error.
    async fn publish(&self, subject: &str, iot_type: &str, payload: Vec<u8>) -> Result<()> {
        if self.raw().connection_state() != async_nats::connection::State::Connected {
            anyhow::bail!("not connected to the message bus");
        }
        self.publish_proto(subject, iot_type, payload, None)
            .await
            .with_context(|| format!("publish {subject}"))
    }
}

impl Engine {
    /// An engine with fixed rules that remembers nothing across a restart.
    #[must_use]
    pub fn new(rules: Vec<Rule>, bus: Bus) -> Self {
        Self {
            fixed: rules,
            dirs: Dirs::default(),
            tasks: None,
            bus,
            audit: None,
            store: None,
            location: None,
            clock: Utc::now,
        }
    }

    /// Take rules from `dir`, and follow changes to it.
    #[must_use]
    pub fn from_dir(dir: RuleDir, bus: Bus) -> Self {
        let mut engine = Self::new(Vec::new(), bus);
        engine.dirs.rules = Some(dir);
        engine
    }

    #[must_use]
    pub fn with_audit(mut self, audit: Arc<AuditLog>) -> Self {
        self.audit = Some(audit);
        self
    }

    /// Light rooms as the files in `dir` say, and follow changes to it.
    #[must_use]
    pub fn with_rooms(mut self, dir: Dir<room_light::Config>) -> Self {
        self.dirs.rooms = Some(dir);
        self
    }

    /// Offer the scenes in `dir`, and follow changes to it.
    #[must_use]
    pub fn with_scenes(mut self, dir: Dir<Scene>) -> Self {
        self.dirs.scenes = Some(dir);
        self
    }

    /// Do what comes in through [`crate::api::Api`].
    #[must_use]
    pub fn with_api(mut self, tasks: mpsc::Receiver<Task>) -> Self {
        self.tasks = Some(tasks);
        self
    }

    /// Keep timers, waiting runs and traces in `store`.
    #[must_use]
    pub fn with_store(mut self, store: Store) -> Self {
        self.store = Some(store);
        self
    }

    /// Where the house is, for `sun` in rules.
    #[must_use]
    pub fn with_location(mut self, location: Option<Location>) -> Self {
        self.location = location;
        self
    }

    /// Take the time from `clock` instead of the system.
    #[must_use]
    pub fn with_clock(mut self, clock: fn() -> DateTime<Utc>) -> Self {
        self.clock = clock;
        self
    }

    /// Run until the bus subscription ends.
    ///
    /// # Errors
    /// The bus, the store or the rules directory can't be used at startup.
    /// Later errors are logged, and the engine keeps running.
    pub async fn run(self) -> Result<()> {
        let Self {
            fixed,
            mut dirs,
            mut tasks,
            bus,
            audit,
            store,
            location,
            clock,
        } = self;
        let store = match store {
            Some(store) => store,
            None => Store::in_memory().await.context("open in-memory store")?,
        };
        let mut core = Core::new(bus.clone(), Local, location, store, audit)
            .await
            .context("read the automation database")?;

        // Subscribe before reading the last known values, so that nothing in
        // between is lost.
        let subscribe = |subject: &'static str| {
            let client = bus.raw().clone();
            async move {
                client
                    .subscribe(subject)
                    .await
                    .with_context(|| format!("subscribe {subject}"))
            }
        };
        let mut messages = futures::stream::select(
            subscribe("device.>").await?,
            subscribe("command.intent.>").await?,
        );
        for (subject, payload) in last_known(&bus).await {
            core.restore(&subject, decode_payload(&payload), clock());
        }
        let rules = match &mut dirs.rules {
            None => fixed,
            Some(dir) => dir.poll().context("read rules")?.unwrap_or_default(),
        };
        core.set_rules(rules, clock())
            .await
            .context("start rules")?;
        if let Some(dir) = &mut dirs.scenes {
            reload_scenes(dir, &mut core)?;
        }
        if let Some(dir) = &mut dirs.rooms {
            let configs = dir.poll().context("read room lights")?.unwrap_or_default();
            core.set_rooms(configs, clock())
                .await
                .context("start room lights")?;
        }
        info!("automation engine started");

        let mut second = tokio::time::interval(Duration::from_secs(1));
        second.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                message = messages.next() => {
                    let Some(msg) = message else { break };
                    // Commands and the audit entry carry the trace id of the
                    // message behind them.
                    let ctx = iot_bus::extract_trace_context(&msg).map_or_else(
                        iot_observability::traceparent::TraceContext::new_root,
                        |p| p.child_of(),
                    );
                    let payload = decode_payload(&msg.payload);
                    iot_observability::traceparent::with_context(
                        ctx,
                        core.on_message(&msg.subject, payload, clock()),
                    )
                    .await;
                }
                Some(task) = next_task(&mut tasks) => {
                    do_task(task, &mut dirs, &mut core, clock()).await;
                }
                _ = second.tick() => {
                    if let Some(dir) = &mut dirs.scenes {
                        if let Err(e) = reload_scenes(dir, &mut core) {
                            warn!(error = %format!("{e:#}"), "could not change scenes");
                        }
                    }
                    if let Some(dir) = &mut dirs.rooms {
                        if let Err(e) = reload_rooms(dir, &mut core, clock()).await {
                            warn!(error = %format!("{e:#}"), "could not change room lights");
                        }
                    }
                    if let Some(dir) = &mut dirs.rules {
                        if let Err(e) = reload_rules(dir, &mut core, clock()).await {
                            warn!(error = %format!("{e:#}"), "could not change rules");
                        }
                    }
                    core.tick(clock()).await;
                }
            }
        }
        info!("engine subscription ended");
        Ok(())
    }
}

async fn next_task(tasks: &mut Option<mpsc::Receiver<Task>>) -> Option<Task> {
    match tasks {
        Some(tasks) => tasks.recv().await,
        None => None,
    }
}

async fn reload_rooms(
    dir: &mut Dir<room_light::Config>,
    core: &mut Core<Bus, Local>,
    now: DateTime<Utc>,
) -> Result<()> {
    if let Some(configs) = dir.poll().context("read the room lights directory")? {
        core.set_rooms(configs, now).await?;
    }
    Ok(())
}

pub(crate) async fn reload_rules(
    dir: &mut RuleDir,
    core: &mut Core<Bus, Local>,
    now: DateTime<Utc>,
) -> Result<()> {
    if let Some(rules) = dir.poll().context("read the rules directory")? {
        core.set_rules(rules, now).await?;
    }
    Ok(())
}

fn reload_scenes(dir: &mut Dir<Scene>, core: &mut Core<Bus, Local>) -> Result<()> {
    if let Some(scenes) = dir.poll().context("read the scenes directory")? {
        core.set_scenes(scenes);
    }
    Ok(())
}

async fn do_task(task: Task, dirs: &mut Dirs, core: &mut Core<Bus, Local>, now: DateTime<Utc>) {
    // Whoever asked may have hung up; then nobody needs the answer. Dropping
    // the reply says that nobody is home.
    match task {
        Task::ListRoomLights(reply) => {
            let Some(dir) = &dirs.rooms else { return };
            let mut status = core.room_status(now);
            let lights = dir
                .items()
                .iter()
                .map(|c| to_proto(c, status.remove(&c.room)))
                .collect();
            let _ = reply.send(Ok(lights));
        }
        Task::PutRoomLight(config, reply) => {
            let Some(dir) = &mut dirs.rooms else { return };
            let result = async {
                dir.write(&config.room, &serde_yaml::to_string(&config)?)
                    .context("write the room light")?;
                reload_rooms(dir, core, now).await?;
                core.audit_entry("automation.room_light_set", json!(config))
                    .await;
                let status = core.room_status(now).remove(&config.room);
                Ok(to_proto(&config, status))
            };
            let _ = reply.send(result.await.map_err(failed));
        }
        Task::DeleteRoomLight(room, reply) => {
            let Some(dir) = &mut dirs.rooms else { return };
            let result = async {
                let deleted = dir.remove(&room).context("remove the room light")?;
                reload_rooms(dir, core, now).await?;
                if deleted {
                    core.audit_entry("automation.room_light_deleted", json!({ "room": room }))
                        .await;
                }
                Ok(deleted)
            };
            let _ = reply.send(result.await.map_err(failed));
        }
        Task::House(task, reply) => {
            let Some(dir) = &dirs.scenes else { return };
            let _ = reply.send(do_house_task(task, dir, core, now).await);
        }
        Task::SaveScene(save, reply) => {
            let Some(dir) = &mut dirs.scenes else { return };
            let _ = reply.send(save_scene(*save, dir, core).await);
        }
        Task::Rules(task) => {
            let Some(dir) = &mut dirs.rules else { return };
            rule_edit::do_task(task, dir, core, now).await;
        }
        Task::DeleteScene(id, by, reply) => {
            let Some(dir) = &mut dirs.scenes else { return };
            let result = async {
                let deleted = dir.remove(&id).context("remove the scene")?;
                reload_scenes(dir, core)?;
                if deleted {
                    let entry = json!({ "scene": id, "by": by });
                    core.audit_entry("automation.scene_deleted", entry).await;
                }
                Ok(deleted)
            };
            let _ = reply.send(result.await.map_err(failed));
        }
    }
}

/// For `map_err`.
#[allow(clippy::needless_pass_by_value)]
pub(crate) fn failed(e: anyhow::Error) -> Status {
    let e = format!("{e:#}");
    warn!(error = e, "could not do what the panel asked");
    Status::internal(e)
}

async fn do_house_task(
    task: HouseTask,
    dir: &Dir<Scene>,
    core: &mut Core<Bus, Local>,
    now: DateTime<Utc>,
) -> Result<House, Status> {
    match task {
        HouseTask::Look => {}
        HouseTask::SetMode { mode, by } => core.set_house(mode, &by, now).await,
        HouseTask::Start { scene, by } => {
            if !dir.items().iter().any(|s| s.id == scene) {
                return Err(Status::not_found(format!("there is no scene `{scene}`")));
            }
            core.start_scene(&scene, &by, now).await.map_err(failed)?;
        }
        HouseTask::Undo { by } => {
            if core.undoable().is_none() {
                return Err(Status::failed_precondition("there is no scene to undo"));
            }
            core.undo(&by, now).await.map_err(failed)?;
        }
    }
    let status = core.scene_status();
    Ok(House {
        mode: core.house().as_str().into(),
        scenes: dir
            .items()
            .iter()
            .map(|s| scene_to_proto(s, status.get(&s.id)))
            .collect(),
        undo: core.undoable().unwrap_or_default().into(),
    })
}

async fn save_scene(
    save: SaveScene,
    dir: &mut Dir<Scene>,
    core: &mut Core<Bus, Local>,
) -> Result<SceneProto, Status> {
    let SaveScene {
        mut scene,
        capture,
        by,
    } = save;
    if !capture.is_empty() {
        scene.lights = core
            .settings_now(&capture)
            .map_err(Status::failed_precondition)?;
    }
    let taken = |id: &str| dir.items().iter().any(|s| s.id == id);
    if scene.id.is_empty() {
        let base = iot_core::slug(&scene.name, "scene");
        scene.id = (1..100)
            .map(|n| match n {
                1 => base.clone(),
                n => format!("{base}-{n}"),
            })
            .find(|id| !taken(id))
            .ok_or_else(|| Status::invalid_argument("too many scenes with that name"))?;
    } else if !taken(&scene.id) {
        return Err(Status::not_found(format!(
            "there is no scene `{}`",
            scene.id
        )));
    }
    scene.check().map_err(Status::invalid_argument)?;
    let result = async {
        dir.write(&scene.id, &serde_yaml::to_string(&scene)?)
            .context("write the scene")?;
        reload_scenes(dir, core)?;
        let entry = json!({ "scene": scene, "by": by });
        core.audit_entry("automation.scene_saved", entry).await;
        Ok(())
    };
    result.await.map_err(failed)?;
    Ok(scene_to_proto(&scene, core.scene_status().get(&scene.id)))
}

fn scene_to_proto(scene: &Scene, status: Option<&scene::Status>) -> SceneProto {
    SceneProto {
        id: scene.id.clone(),
        config_json: json!(scene).to_string(),
        status_json: json!(status.cloned().unwrap_or_default()).to_string(),
    }
}

fn to_proto(config: &room_light::Config, status: Option<room_light::Status>) -> RoomLight {
    RoomLight {
        room: config.room.clone(),
        config_json: json!(config).to_string(),
        status_json: status.map_or_else(String::new, |s| json!(s).to_string()),
    }
}

/// Last message on every device subject.
async fn last_known(bus: &Bus) -> Vec<(String, Vec<u8>)> {
    let mut attempt = 1;
    loop {
        match bus.last_state_wildcard("device.>").await {
            Ok(states) => {
                info!(values = states.len(), "learned the last known values");
                return states;
            }
            Err(e) if attempt >= RESTORE_ATTEMPTS => {
                warn!(error = %e, "last known values unavailable; rules wait for new ones");
                return Vec::new();
            }
            Err(e) => debug!(error = %e, attempt, "last known values not available yet"),
        }
        attempt += 1;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Decode bus payload bytes into a form the expression evaluator can
/// traverse.
///
/// Order tried:
///   1. JSON — the shape `iotctl rule test` produces + what most
///      greenfield rule authors write.
///   2. Prost-decoded `iot.device.v1.EntityState` — the shape
///      z2m-and-friends actually publish on `device.*.*.*.state`.
///      The inner `google.protobuf.Value` unwraps to its JSON
///      equivalent, surfaced under `payload.value`, with the other
///      EntityState fields (`device_id`, `entity_id`, `at`,
///      `schema_version`) alongside.
///
/// If neither parser accepts the bytes, the payload surfaces as
/// Null. Rules that care about shape are expected to know what
/// subjects they target.
pub(crate) fn decode_payload(bytes: &[u8]) -> serde_json::Value {
    if bytes.is_empty() {
        return serde_json::Value::Null;
    }

    // Try JSON first — cheap shape check on the leading byte avoids
    // attempting a full parse on obvious protobuf bytes.
    let looks_jsonish = matches!(
        bytes.first(),
        Some(b'{' | b'[' | b'"' | b't' | b'f' | b'n' | b'0'..=b'9')
    );
    if looks_jsonish {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) {
            return v;
        }
    }

    // Fallback: try `iot.device.v1.EntityState`. Wire format is
    // whatever prost produces; if the bytes aren't EntityState we
    // surface Null and move on.
    if let Ok(entity) = EntityState::decode(bytes) {
        return entity_state_to_json(&entity);
    }

    debug!("payload decoded as neither JSON nor EntityState; surfacing as null");
    serde_json::Value::Null
}

/// Flatten an `EntityState` into a rule-friendly JSON object.
/// `entity.value` (itself a `google.protobuf.Value` union) unwraps to
/// the natural JSON kind so rule authors can write
/// `payload.value > 25` instead of `payload.value.numberValue > 25`.
fn entity_state_to_json(
    entity: &iot_proto_core::iot::device::v1::EntityState,
) -> serde_json::Value {
    let mut obj = serde_json::Map::new();
    if let Some(id) = &entity.device_id {
        obj.insert(
            "device_id".into(),
            serde_json::Value::String(id.value.clone()),
        );
    }
    if let Some(id) = &entity.entity_id {
        obj.insert(
            "entity_id".into(),
            serde_json::Value::String(id.value.clone()),
        );
    }
    if let Some(v) = &entity.value {
        obj.insert("value".into(), prost_value_to_json(v));
    }
    if let Some(ts) = &entity.at {
        // Rule authors rarely string-compare timestamps; stringify
        // as `<seconds>.<nanos>` so the field is present and stable.
        obj.insert(
            "at".into(),
            serde_json::Value::String(format!("{}.{:09}", ts.seconds, ts.nanos)),
        );
    }
    obj.insert(
        "schema_version".into(),
        serde_json::Value::Number(entity.schema_version.into()),
    );
    serde_json::Value::Object(obj)
}

/// `google.protobuf.Value` → `serde_json::Value`. Inverse of the
/// encoding the z2m adapter does for its bus publishes, so the
/// round-trip is lossless.
fn prost_value_to_json(v: &prost_types::Value) -> serde_json::Value {
    use prost_types::value::Kind;
    let Some(kind) = &v.kind else {
        return serde_json::Value::Null;
    };
    match kind {
        Kind::NullValue(_) => serde_json::Value::Null,
        Kind::BoolValue(b) => serde_json::Value::Bool(*b),
        Kind::NumberValue(n) => serde_json::Number::from_f64(*n)
            .map_or(serde_json::Value::Null, serde_json::Value::Number),
        Kind::StringValue(s) => serde_json::Value::String(s.clone()),
        Kind::ListValue(lst) => {
            serde_json::Value::Array(lst.values.iter().map(prost_value_to_json).collect())
        }
        Kind::StructValue(st) => serde_json::Value::Object(
            st.fields
                .iter()
                .map(|(k, v)| (k.clone(), prost_value_to_json(v)))
                .collect(),
        ),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn decode_json_payload() {
        let json = br#"{"value":25}"#;
        let v = decode_payload(json);
        assert_eq!(v["value"], 25);
    }

    #[test]
    fn decode_empty_is_null() {
        assert_eq!(decode_payload(b""), serde_json::Value::Null);
    }

    #[test]
    fn decode_non_json_bytes_is_null() {
        // Random bytes that don't look like the start of a JSON value
        // surface as Null rather than crashing the engine.
        let bytes = &[0xffu8, 0x00, 0x42];
        assert_eq!(decode_payload(bytes), serde_json::Value::Null);
    }

    // What rules do with messages is tested in `core`, and the path over a
    // live bus in `iot-plugin-host/tests/rule_to_bulb.rs`.

    // --------------------------------------------------- proto decode

    #[test]
    fn decode_entity_state_exposes_value_and_ids() {
        use iot_proto_core::iot::common::v1::Ulid;
        let msg = EntityState {
            device_id: Some(Ulid {
                value: "01HXXDEVICE".into(),
            }),
            entity_id: Some(Ulid {
                value: "01HXXENTITY".into(),
            }),
            value: Some(prost_types::Value {
                kind: Some(prost_types::value::Kind::NumberValue(21.5)),
            }),
            at: Some(prost_types::Timestamp {
                seconds: 1_700_000_000,
                nanos: 123_000_000,
            }),
            schema_version: 1,
        };
        let bytes = msg.encode_to_vec();
        let decoded = decode_payload(&bytes);
        assert_eq!(decoded["device_id"], "01HXXDEVICE");
        assert_eq!(decoded["entity_id"], "01HXXENTITY");
        assert_eq!(decoded["value"], 21.5);
        assert_eq!(decoded["schema_version"], 1);
        // `at` is present as a string with nanos zero-padded.
        assert!(decoded["at"].is_string());
    }

    #[test]
    fn decode_entity_state_with_struct_value() {
        // A payload whose value itself is a struct — maps to a nested
        // JSON object under payload.value.
        let inner = prost_types::Struct {
            fields: [
                (
                    "r".to_string(),
                    prost_types::Value {
                        kind: Some(prost_types::value::Kind::NumberValue(255.0)),
                    },
                ),
                (
                    "online".to_string(),
                    prost_types::Value {
                        kind: Some(prost_types::value::Kind::BoolValue(true)),
                    },
                ),
            ]
            .into_iter()
            .collect(),
        };
        let msg = EntityState {
            device_id: None,
            entity_id: None,
            value: Some(prost_types::Value {
                kind: Some(prost_types::value::Kind::StructValue(inner)),
            }),
            at: None,
            schema_version: 1,
        };
        let bytes = msg.encode_to_vec();
        let decoded = decode_payload(&bytes);
        // `google.protobuf.Value`'s NumberValue always unwraps to f64,
        // so struct fields that look integer-y stay float on the
        // JSON side.
        assert_eq!(decoded["value"]["r"].as_f64(), Some(255.0));
        assert_eq!(decoded["value"]["online"], true);
    }

    // ---------------------------------------------- M5b W5: intent triggers
    //
    // The engine subscribes to `command.intent.>` alongside
    // `device.>` (see Engine::run); rules can target intent
    // subjects identically. These tests pin the data-shape contract
    // between iot-voice's published JSON and what the rule engine
    // sees, so a future Intent-struct field rename surfaces here as
    // a test failure rather than as a silent rule-skip in
    // production.

    use crate::expr;
    use crate::rule::Rule;

    /// Sample intent payload as iot-voice-daemon's NatsIntentSink
    /// would publish it.
    fn sample_lights_on_intent_bytes() -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "domain": "lights",
            "verb": "on",
            "args": { "target": "kitchen" },
            "raw": "turn on the kitchen light",
            "confidence": 0.95
        }))
        .expect("serialise sample intent")
    }

    fn sample_cancel_intent_bytes() -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "domain": "system",
            "verb": "cancel",
            "args": null,
            "raw": "stop",
            "confidence": 1.0
        }))
        .expect("serialise sample cancel intent")
    }

    #[test]
    fn intent_payload_decodes_with_args_target() {
        let v = decode_payload(&sample_lights_on_intent_bytes());
        assert_eq!(v["domain"], "lights");
        assert_eq!(v["verb"], "on");
        assert_eq!(v["args"]["target"], "kitchen");
        assert_eq!(v["raw"], "turn on the kitchen light");
    }

    #[tokio::test]
    async fn intent_rule_when_clause_matches_target() {
        // The "lights-on-by-intent" sample rule's `when` clause:
        //     payload.args.target == "kitchen"
        let when = expr::parse(r#"payload.args.target == "kitchen""#).expect("parse");
        let payload = decode_payload(&sample_lights_on_intent_bytes());
        let fired = expr::eval_bool_with_timeout(&when, expr::Vars::from_payload(payload))
            .await
            .expect("eval");
        assert!(fired, "when should match for target=kitchen");
    }

    #[tokio::test]
    async fn intent_rule_when_clause_rejects_other_target() {
        let when = expr::parse(r#"payload.args.target == "kitchen""#).expect("parse");
        let bedroom_intent = serde_json::to_vec(&serde_json::json!({
            "domain": "lights",
            "verb": "on",
            "args": { "target": "bedroom" },
            "raw": "turn on the bedroom light",
            "confidence": 0.95
        }))
        .unwrap();
        let payload = decode_payload(&bedroom_intent);
        let fired = expr::eval_bool_with_timeout(&when, expr::Vars::from_payload(payload))
            .await
            .expect("eval");
        assert!(!fired, "when should not match for target=bedroom");
    }

    #[test]
    fn intent_rule_yaml_loads_and_triggers_on_intent_subject() {
        // Mirrors examples/rules/lights-on-by-intent.yaml. Inline
        // here so the test doesn't depend on the example file's
        // path — Rule::from_yaml accepts a string slice.
        let yaml = r#"
id: kitchen-light-on-intent
description: test fixture
triggers:
  - command.intent.lights.on
when: 'payload.args.target == "kitchen"'
actions:
  - !publish
    subject: cmd.zigbee2mqtt.kitchen-bulb.switch
    iot_type: iot.device.v1.Command
    payload_template: '{"action":"on"}'
"#;
        let rule = Rule::from_yaml(yaml).expect("compile");
        assert!(rule.triggers_on("command.intent.lights.on"));
        assert!(!rule.triggers_on("command.intent.lights.off"));
        assert!(!rule.triggers_on("device.zigbee2mqtt.kitchen-bulb.switch.state"));
    }

    #[tokio::test]
    async fn cancel_intent_rule_fires_unconditionally() {
        // examples/rules/cancel-on-intent.yaml uses `when: "true"`
        // because every system-cancel intent should broadcast,
        // regardless of args.
        let when = expr::parse("true").expect("parse");
        let payload = decode_payload(&sample_cancel_intent_bytes());
        assert!(
            expr::eval_bool_with_timeout(&when, expr::Vars::from_payload(payload))
                .await
                .expect("eval")
        );
    }
}

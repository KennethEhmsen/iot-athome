//! From an intent to a lit bulb, with only the Zigbee hardware faked.
//!
//! ```text
//! command.intent.lights.on ─NATS─► rule engine (examples/rules)
//!   ─ cmd.zigbee2mqtt.kitchen-bulb.switch ─NATS─► plugin host
//!   ─► zigbee2mqtt-adapter.wasm ─ zigbee2mqtt/<name>/set ─MQTT─► fake bulb
//!   ─ zigbee2mqtt/<name> ─MQTT─► adapter
//!   ─ device.zigbee2mqtt.kitchen-bulb.switch.state ─NATS─► test
//! ```
//!
//! The weather test enters at `device.weather.home.…` instead.
//!
//! NATS (mTLS, as `iot_bus` requires) and Mosquitto run in containers.
//! Skipped when no container runtime is available.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{container_runtime, install_plugin, repo_root, start_nats, write_certs};
use futures::StreamExt as _;
use iot_automation::api::Api;
use iot_automation::dir::Dir;
use iot_automation::engine::Engine;
use iot_automation::rule::{self, RuleDir};
use iot_automation::store::Store;
use iot_bus::Bus;
use iot_plugin_host::mqtt::{MqttBroker, MqttBrokerConfig, MqttRouter};
use iot_plugin_host::{build_engine, supervisor, HostBindings};
use iot_proto::iot::automation::v1::automation_service_server::AutomationService as _;
use iot_proto::iot::automation::v1::{
    DeleteRuleRequest, GetHouseRequest, ListRoomLightsRequest, ListRuleTracesRequest,
    ListRulesRequest, PutRoomLightRequest, RuleSource, SaveRuleRequest, SaveSceneRequest,
    SetRuleEnabledRequest, StartSceneRequest, UndoSceneRequest,
};
use iot_proto::iot::device::v1::EntityState;
use prost::Message as _;
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use testcontainers::{
    core::{ContainerPort, WaitFor},
    runners::AsyncRunner,
    ContainerAsync, GenericImage, ImageExt,
};

const WAIT: Duration = Duration::from_secs(20);

/// Mixed case on purpose: bus subjects are lowercase, zigbee2mqtt's topics
/// are not.
const BULB: &str = "Kitchen-Bulb";

async fn start_mosquitto() -> (ContainerAsync<GenericImage>, u16) {
    let mosquitto = GenericImage::new("eclipse-mosquitto", "2.0.18")
        .with_exposed_port(ContainerPort::Tcp(1883))
        // Not "mosquitto version": it logs that before it opens the port.
        .with_wait_for(WaitFor::message_on_stderr(" running"))
        .with_cmd(["mosquitto", "-c", "/m.conf"])
        .with_copy_to(
            "/m.conf",
            b"listener 1883 0.0.0.0\nallow_anonymous true\n".to_vec(),
        )
        .start()
        .await
        .expect("start mosquitto");
    let port = mosquitto.get_host_port_ipv4(1883).await.unwrap();
    (mosquitto, port)
}

/// zigbee2mqtt with one bulb: starts OFF, merges in whatever `set` asks for
/// and reports the result.
fn spawn_fake_bulb(port: u16) {
    let mut opts = MqttOptions::new("fake-bulb", "localhost", port);
    opts.set_keep_alive(Duration::from_secs(5));
    let (client, mut events) = AsyncClient::new(opts, 16);
    let (asked, mut sets) = tokio::sync::mpsc::unbounded_channel();
    // On its own: `poll` connects, and a `select!` with the report timer could
    // drop it halfway. The broker may then see the old connection last and
    // close the new one, as both are `fake-bulb`.
    tokio::spawn(async move {
        loop {
            if let Event::Incoming(Packet::Publish(p)) =
                events.poll().await.expect("fake bulb mqtt")
            {
                let set: serde_json::Map<_, _> =
                    serde_json::from_slice(&p.payload).expect("set body is JSON");
                if asked.send(set).is_err() {
                    return;
                }
            }
        }
    });
    tokio::spawn(async move {
        let topic = format!("zigbee2mqtt/{BULB}");
        let mut state = serde_json::json!({"state": "OFF", "brightness": 254});
        client
            .subscribe(format!("{topic}/set"), QoS::AtLeastOnce)
            .await
            .unwrap();
        let mut report = tokio::time::interval(Duration::from_millis(300));
        loop {
            tokio::select! {
                set = sets.recv() => {
                    let Some(set) = set else { return };
                    state.as_object_mut().unwrap().extend(set);
                }
                _ = report.tick() => {
                    let report = state.to_string();
                    if client.publish(&topic, QoS::AtLeastOnce, false, report).await.is_err() {
                        return;
                    }
                }
            }
        }
    });
}

/// Wait until the bulb's bus state is `on`.
async fn wait_for_switch(states: &mut async_nats::Subscriber, on: bool) {
    wait_for(states, on.into()).await;
}

/// Wait until an entity's bus state is `want`.
async fn wait_for(states: &mut async_nats::Subscriber, want: prost_types::Value) {
    tokio::time::timeout(WAIT, async {
        loop {
            let msg = states.next().await.expect("subscription open");
            let state = EntityState::decode(msg.payload.as_ref()).expect("EntityState");
            if state.value.as_ref() == Some(&want) {
                return;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("bulb never reported {want:?}"));
}

/// Send a typed command, as the gateway does.
async fn send(bus: &Bus, entity: &str, action: &str, value: Option<prost_types::Value>) {
    let command = iot_proto::iot::device::v1::Command {
        action: action.into(),
        value,
        ..Default::default()
    };
    bus.publish_proto(
        &format!("cmd.zigbee2mqtt.kitchen-bulb.{entity}"),
        "iot.device.v1.Command",
        command.encode_to_vec(),
        None,
    )
    .await
    .unwrap();
}

/// Everything between the bus and the bulb. Dropping it stops the containers.
struct House {
    bus: Bus,
    /// The bulb's switch state on the bus.
    states: async_nats::Subscriber,
    plugin_dir: tempfile::TempDir,
    _certs: tempfile::TempDir,
    _nats: ContainerAsync<GenericImage>,
    _mosquitto: ContainerAsync<GenericImage>,
}

/// Start the broker, plugin host, example rules and fake bulb, and wait until
/// the bulb has reported that it's off. For the rules it's always noon.
async fn start_house() -> House {
    let plugin_dir = tempfile::tempdir().unwrap();
    install_plugin("zigbee2mqtt-adapter", plugin_dir.path());
    let certs = tempfile::tempdir().unwrap();
    write_certs(certs.path());
    let ((nats, bus_cfg), (mosquitto, mqtt_port)) =
        tokio::join!(start_nats(certs.path()), start_mosquitto());

    let bus = Bus::connect(bus_cfg).await.expect("connect bus");
    let mut states = bus
        .raw()
        .subscribe("device.zigbee2mqtt.kitchen-bulb.switch.state")
        .await
        .unwrap();

    let mqtt = MqttBroker::connect(
        MqttBrokerConfig {
            host: "localhost".into(),
            port: mqtt_port,
            client_id: "iot-plugin-host-test".into(),
            tls: None,
        },
        MqttRouter::new(),
    )
    .await
    .unwrap();
    tokio::spawn(supervisor::supervise(
        build_engine().unwrap(),
        plugin_dir.path().to_path_buf(),
        HostBindings {
            bus: Some(bus.clone()),
            mqtt: Some(mqtt),
            ..HostBindings::default()
        },
    ));

    let rules = rule::load_dir(&repo_root().join("examples/rules")).unwrap();
    let noon = || {
        let noon = chrono::NaiveTime::from_hms_opt(12, 0, 0).unwrap();
        chrono::Local::now()
            .with_time(noon)
            .unwrap()
            .with_timezone(&chrono::Utc)
    };
    tokio::spawn(Engine::new(rules, bus.clone()).with_clock(noon).run());

    // The bulb is off, and the adapter is up and has seen its real name.
    spawn_fake_bulb(mqtt_port);
    wait_for_switch(&mut states, false).await;
    House {
        bus,
        states,
        plugin_dir,
        _certs: certs,
        _nats: nats,
        _mosquitto: mosquitto,
    }
}

/// Publish a weather value the way the weather plugin does.
async fn report_weather(bus: &Bus, entity: &str, value: prost_types::Value) {
    let state = EntityState {
        value: Some(value),
        ..Default::default()
    };
    bus.publish_proto(
        &format!("device.weather.home.{entity}.state"),
        "iot.device.v1.EntityState",
        state.encode_to_vec(),
        None,
    )
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn overcast_weather_turns_the_bulb_on_and_a_clear_sky_off() {
    if !container_runtime() {
        return;
    }
    let mut house = start_house().await;
    let (bus, states) = (&house.bus, &mut house.states);

    report_weather(bus, "daylight", true.into()).await;
    report_weather(bus, "cloud_cover", 100.0.into()).await;
    wait_for_switch(states, true).await;

    // Turned off by hand, it stays off at the next overcast report.
    send(bus, "switch", "off", None).await;
    wait_for_switch(states, false).await;
    let mut commands = bus.raw().subscribe("cmd.>").await.unwrap();
    report_weather(bus, "cloud_cover", 98.0.into()).await;
    let quiet = tokio::time::timeout(Duration::from_secs(2), commands.next()).await;
    assert!(quiet.is_err(), "the rule fired again: {quiet:?}");

    // Clear sky turns it off, the next overcast spell on again.
    send(bus, "switch", "on", None).await;
    wait_for_switch(states, true).await;
    report_weather(bus, "cloud_cover", 20.0.into()).await;
    wait_for_switch(states, false).await;
    report_weather(bus, "cloud_cover", 95.0.into()).await;
    wait_for_switch(states, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn intent_turns_the_bulb_on_through_the_example_rule() {
    if !container_runtime() {
        return;
    }
    let mut house = start_house().await;
    let (bus, states) = (house.bus.clone(), &mut house.states);

    // What `iot-voice send "turn on the kitchen light"` publishes.
    let intent = serde_json::json!({
        "domain": "lights", "verb": "on", "args": {"target": "kitchen"},
        "raw": "turn on the kitchen light", "confidence": 0.95,
    });
    bus.raw()
        .publish("command.intent.lights.on", intent.to_string().into())
        .await
        .unwrap();
    wait_for_switch(states, true).await;

    // A bad command is refused without taking the adapter down …
    for bad in ["{}", "not json"] {
        bus.publish_proto(
            "cmd.zigbee2mqtt.kitchen-bulb.switch",
            "iot.device.v1.Command",
            bad.into(),
            None,
        )
        .await
        .unwrap();
    }
    // … so a direct typed command, as a panel would send, still works.
    send(&bus, "switch", "turn_off", None).await;
    wait_for_switch(states, false).await;

    // Brightness and colour, as the gateway sends them, come back in the
    // units they were sent in.
    let color = prost_types::Value {
        kind: Some(prost_types::value::Kind::StructValue(prost_types::Struct {
            fields: [
                ("hue".to_owned(), 120.0.into()),
                ("saturation".to_owned(), 80.0.into()),
            ]
            .into(),
        })),
    };
    for (entity, value) in [("brightness", 40.0.into()), ("color", color)] {
        let mut reports = bus
            .raw()
            .subscribe(format!("device.zigbee2mqtt.kitchen-bulb.{entity}.state"))
            .await
            .unwrap();
        send(&bus, entity, "set_value", Some(value.clone())).await;
        wait_for(&mut reports, value).await;
    }
    assert!(!supervisor::is_dead_lettered(house.plugin_dir.path()));
}

/// The engine with a rule directory and a database, as the service runs it.
async fn start_engine(bus: &Bus, dir: &std::path::Path) -> tokio::task::JoinHandle<()> {
    let store = Store::open(&dir.join("automation.db")).await.unwrap();
    let engine = Engine::from_dir(RuleDir::new(dir), bus.clone()).with_store(store);
    tokio::spawn(async move { engine.run().await.unwrap() })
}

/// Publish a motion sensor's value the way the adapter does.
async fn report_motion(bus: &Bus, motion: bool) {
    let state = EntityState {
        value: Some(motion.into()),
        ..Default::default()
    };
    bus.publish_proto(
        "device.zigbee2mqtt.hall-motion.occupancy.state",
        "iot.device.v1.EntityState",
        state.encode_to_vec(),
        None,
    )
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn motion_lights_the_bulb_and_a_restart_does_not_leave_it_on() {
    if !container_runtime() {
        return;
    }
    let mut house = start_house().await;
    let (bus, states) = (&house.bus, &mut house.states);
    // The registry's job in a real house.
    bus.ensure_device_state_stream().await.unwrap();
    report_motion(bus, false).await;

    let dir = tempfile::tempdir().unwrap();
    let engine = start_engine(bus, dir.path()).await;
    // Added while the engine runs.
    for (file, hold) in [("hall-light-on.yaml", ""), ("hall-light-off.yaml", "6s")] {
        let example = std::fs::read_to_string(repo_root().join("examples/rules").join(file))
            .unwrap()
            .replace("hall-bulb", "kitchen-bulb")
            .replace("5m", hold);
        std::fs::write(dir.path().join(file), example).unwrap();
    }
    tokio::time::sleep(Duration::from_secs(3)).await;

    let mut brightness = bus
        .raw()
        .subscribe("device.zigbee2mqtt.kitchen-bulb.brightness.state")
        .await
        .unwrap();
    report_motion(bus, true).await;
    wait_for_switch(states, true).await;
    wait_for(&mut brightness, 60.0.into()).await;

    // The engine stops during the wait and the time runs out meanwhile.
    report_motion(bus, false).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    engine.abort();
    tokio::time::sleep(Duration::from_secs(5)).await;
    let engine = start_engine(bus, dir.path()).await;
    // Well before the six seconds a forgetful engine would start over with.
    tokio::time::timeout(Duration::from_secs(4), wait_for_switch(states, false))
        .await
        .expect("the light went off at once after the restart");
    engine.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_lights_itself_and_leaves_a_lamp_that_was_turned_off_alone() {
    if !container_runtime() {
        return;
    }
    let mut house = start_house().await;
    let (bus, states) = (&house.bus, &mut house.states);
    report_motion(bus, false).await;

    let dir = tempfile::tempdir().unwrap();
    let (api, tasks) = Api::new();
    let engine = Engine::new(Vec::new(), bus.clone())
        .with_rooms(Dir::new(dir.path()))
        .with_api(tasks);
    tokio::spawn(engine.run());
    // As the panel sets it up.
    let config = serde_json::json!({
        "room": "kitchen",
        "occupied_by": ["device.zigbee2mqtt.hall-motion.occupancy.state"],
        "lights": ["zigbee2mqtt/kitchen-bulb"],
        "only_when_dark": false,
        "off_after": "3s",
        "dim_before_off": null,
        "levels": [{"from": "00:00", "brightness": 30}],
    });
    api.put_room_light(tonic::Request::new(PutRoomLightRequest {
        config_json: config.to_string(),
    }))
    .await
    .unwrap();
    assert!(dir.path().join("kitchen.yaml").exists());

    let mut brightness = bus
        .raw()
        .subscribe("device.zigbee2mqtt.kitchen-bulb.brightness.state")
        .await
        .unwrap();
    report_motion(bus, true).await;
    wait_for_switch(states, true).await;
    wait_for(&mut brightness, 30.0.into()).await;
    report_motion(bus, false).await;
    wait_for_switch(states, false).await;

    // Turned off by hand, with someone in the room.
    report_motion(bus, true).await;
    wait_for_switch(states, true).await;
    send(bus, "switch", "off", None).await;
    wait_for_switch(states, false).await;
    let mut commands = bus.raw().subscribe("cmd.>").await.unwrap();
    report_motion(bus, true).await;
    let quiet = tokio::time::timeout(Duration::from_secs(5), commands.next()).await;
    assert!(quiet.is_err(), "the light came back on: {quiet:?}");
    let list = api
        .list_room_lights(tonic::Request::new(ListRoomLightsRequest {}))
        .await
        .unwrap()
        .into_inner();
    let doing: serde_json::Value = serde_json::from_str(&list.room_lights[0].status_json).unwrap();
    assert_eq!(doing["phase"], "manual");
    assert_eq!(doing["occupied"], true);

    // Once everyone has left, the next person gets light again.
    report_motion(bus, false).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    report_motion(bus, true).await;
    wait_for_switch(states, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scene_starts_from_the_panel_by_voice_and_from_a_rule() {
    if !container_runtime() {
        return;
    }
    let mut house = start_house().await;
    let (bus, states) = (&house.bus, &mut house.states);
    bus.ensure_device_state_stream().await.unwrap();
    report_motion(bus, false).await;
    let mut brightness = bus
        .raw()
        .subscribe("device.zigbee2mqtt.kitchen-bulb.brightness.state")
        .await
        .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let rule = rule::Rule::from_yaml(
        "id: film-on-motion\n\
         inputs: { motion: device.zigbee2mqtt.hall-motion.occupancy.state }\n\
         triggers: [{ state: motion, to: true }]\n\
         actions: [!scene film]",
    )
    .unwrap();
    let (api, tasks) = Api::new();
    let engine = Engine::new(vec![rule], bus.clone())
        .with_scenes(Dir::new(dir.path()))
        .with_api(tasks);
    tokio::spawn(engine.run());

    // Make the light nice, then save it.
    send(bus, "switch", "on", None).await;
    send(bus, "brightness", "set_value", Some(20.0.into())).await;
    wait_for(&mut brightness, 20.0.into()).await;
    // The engine has seen what the test has, or will within a report or two.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let scene = api
        .save_scene(tonic::Request::new(SaveSceneRequest {
            config_json: r#"{"name": "Film"}"#.into(),
            capture: vec!["zigbee2mqtt/kitchen-bulb".into()],
            requested_by: "test".into(),
        }))
        .await
        .unwrap()
        .into_inner()
        .scene
        .unwrap();
    assert_eq!(scene.id, "film");
    assert!(scene.status_json.contains("\"active\":true"));
    assert!(dir.path().join("film.yaml").exists());

    // From the panel.
    send(bus, "switch", "off", None).await;
    wait_for_switch(states, false).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    api.start_scene(tonic::Request::new(StartSceneRequest {
        id: "film".into(),
        requested_by: "test".into(),
    }))
    .await
    .unwrap();
    wait_for_switch(states, true).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let home = api
        .get_house(tonic::Request::new(GetHouseRequest {}))
        .await
        .unwrap()
        .into_inner()
        .house
        .unwrap();
    assert!(home.scenes[0].status_json.contains("\"active\":true"));
    assert_eq!((home.mode.as_str(), home.undo.as_str()), ("home", "film"));
    api.undo_scene(tonic::Request::new(UndoSceneRequest::default()))
        .await
        .unwrap();
    wait_for_switch(states, false).await;

    // What `iot-voice send "activate the film scene"` publishes.
    let intent = serde_json::json!({
        "domain": "scenes", "verb": "activate", "args": {"target": "film"},
        "raw": "activate the film scene", "confidence": 0.95,
    });
    bus.raw()
        .publish("command.intent.scenes.activate", intent.to_string().into())
        .await
        .unwrap();
    wait_for_switch(states, true).await;

    // From a rule.
    send(bus, "switch", "off", None).await;
    wait_for_switch(states, false).await;
    report_motion(bus, true).await;
    wait_for_switch(states, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rule_from_the_panel_works_and_two_editors_do_not_overwrite_each_other() {
    if !container_runtime() {
        return;
    }
    let mut house = start_house().await;
    let (bus, states) = (&house.bus, &mut house.states);
    bus.ensure_device_state_stream().await.unwrap();
    report_motion(bus, false).await;

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("broken.yaml"), "id: [").unwrap();
    let (api, tasks) = Api::new();
    let engine = Engine::from_dir(RuleDir::new(dir.path()), bus.clone()).with_api(tasks);
    tokio::spawn(engine.run());

    // As the form sends it.
    let mut form = serde_json::json!({
        "name": "Hall light",
        "inputs": { "motion": "device.zigbee2mqtt.hall-motion.occupancy.state" },
        "triggers": [{ "state": "motion", "to": true }],
        "actions": [{ "light": { "target": "zigbee2mqtt/kitchen-bulb", "on": true } }],
    });
    let save = |id: &str, version: &str, form: &serde_json::Value| {
        api.save_rule(tonic::Request::new(SaveRuleRequest {
            id: id.into(),
            version: version.into(),
            source: Some(RuleSource {
                config_json: form.to_string(),
                ..Default::default()
            }),
            requested_by: "test".into(),
        }))
    };
    let first = save("", "", &form)
        .await
        .unwrap()
        .into_inner()
        .rule
        .unwrap();
    assert_eq!(first.id, "hall-light");
    report_motion(bus, true).await;
    wait_for_switch(states, true).await;

    // Two people opened the same version.
    form["actions"][0]["light"]["on"] = false.into();
    let second = save("hall-light", &first.version, &form).await.unwrap();
    let second = second.into_inner().rule.unwrap();
    let late = save("hall-light", &first.version, &form).await.unwrap_err();
    assert_eq!(late.code(), tonic::Code::Aborted);
    let outside = save("../hall-light", &first.version, &form).await;
    assert_eq!(outside.unwrap_err().code(), tonic::Code::NotFound);
    report_motion(bus, false).await;
    report_motion(bus, true).await;
    wait_for_switch(states, false).await;

    let off = api
        .set_rule_enabled(tonic::Request::new(SetRuleEnabledRequest {
            id: "hall-light".into(),
            enabled: false,
            requested_by: "test".into(),
        }))
        .await
        .unwrap()
        .into_inner()
        .rule
        .unwrap();
    assert_ne!(off.version, second.version);
    let rules = api
        .list_rules(tonic::Request::new(ListRulesRequest {}))
        .await
        .unwrap()
        .into_inner()
        .rules;
    let ids: Vec<_> = rules
        .iter()
        .map(|r| (r.id.as_str(), r.error.is_empty()))
        .collect();
    assert_eq!(ids, [("broken", false), ("hall-light", true)]);
    assert!(rules[1].yaml.contains("enabled: false"));
    assert!(rules[1].status_json.contains("\"outcome\":\"ran\""));

    let traces = api
        .list_rule_traces(tonic::Request::new(ListRuleTracesRequest {
            id: "hall-light".into(),
        }))
        .await
        .unwrap()
        .into_inner();
    let traces: serde_json::Value = serde_json::from_str(&traces.traces_json).unwrap();
    assert_eq!(traces.as_array().unwrap().len(), 2);
    assert_eq!(traces[0]["detail"]["inputs"]["motion"], true);

    let deleted = api
        .delete_rule(tonic::Request::new(DeleteRuleRequest {
            id: "broken".into(),
            requested_by: "test".into(),
        }))
        .await
        .unwrap();
    assert!(deleted.into_inner().deleted);
    assert!(!dir.path().join("broken.yaml").exists());
}

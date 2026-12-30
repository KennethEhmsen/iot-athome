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
//! NATS (mTLS, as `iot_bus` requires) and Mosquitto run in containers.
//! Skipped when no container runtime is available.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt as _;
use iot_automation::engine::Engine;
use iot_automation::rule;
use iot_bus::Bus;
use iot_plugin_host::mqtt::{MqttBroker, MqttBrokerConfig, MqttRouter};
use iot_plugin_host::{build_engine, supervisor, HostBindings};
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

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// CA plus one leaf cert that both the server and the clients present.
fn write_certs(dir: &Path) {
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut ca_params = rcgen::CertificateParams::new(Vec::new()).unwrap();
    ca_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "rule-to-bulb test CA");
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).unwrap();

    let key = rcgen::KeyPair::generate().unwrap();
    let leaf = rcgen::CertificateParams::new(vec!["localhost".into(), "127.0.0.1".into()])
        .unwrap()
        .signed_by(&key, &ca, &ca_key)
        .unwrap();
    std::fs::write(dir.join("ca.crt"), ca.pem()).unwrap();
    std::fs::write(dir.join("leaf.crt"), leaf.pem()).unwrap();
    std::fs::write(dir.join("leaf.key"), key.serialize_pem()).unwrap();
}

async fn start_nats(certs: &Path) -> (ContainerAsync<GenericImage>, iot_bus::Config) {
    let conf = r#"port: 4222
tls { cert_file: "/c/leaf.crt", key_file: "/c/leaf.key", ca_file: "/c/ca.crt", verify: true }
"#;
    let mut image = GenericImage::new("nats", "2.10-alpine")
        .with_exposed_port(ContainerPort::Tcp(4222))
        .with_wait_for(WaitFor::message_on_stderr("Server is ready"))
        .with_cmd(["-c", "/c/nats.conf"])
        .with_copy_to("/c/nats.conf", conf.as_bytes().to_vec());
    for file in ["ca.crt", "leaf.crt", "leaf.key"] {
        image = image.with_copy_to(
            format!("/c/{file}"),
            std::fs::read(certs.join(file)).unwrap(),
        );
    }
    let nats = image.start().await.expect("start nats");
    let port = nats.get_host_port_ipv4(4222).await.unwrap();
    let cfg = iot_bus::Config {
        url: format!("tls://localhost:{port}"),
        ca_path: certs.join("ca.crt"),
        client_cert_path: certs.join("leaf.crt"),
        client_key_path: certs.join("leaf.key"),
        publisher: "rule-to-bulb".into(),
        creds_path: None,
    };
    (nats, cfg)
}

async fn start_mosquitto() -> (ContainerAsync<GenericImage>, u16) {
    let mosquitto = GenericImage::new("eclipse-mosquitto", "2.0.18")
        .with_exposed_port(ContainerPort::Tcp(1883))
        .with_wait_for(WaitFor::message_on_stderr("mosquitto version"))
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

/// Build the adapter and lay it out as `iotctl plugin install` would.
fn install_adapter(dest: &Path) {
    let src = repo_root().join("plugins/zigbee2mqtt-adapter");
    let status = std::process::Command::new("cargo")
        .args(["build", "--release"])
        .current_dir(&src)
        .status()
        .expect("run cargo");
    assert!(status.success(), "building the zigbee2mqtt adapter failed");
    std::fs::copy(src.join("manifest.yaml"), dest.join("manifest.yaml")).unwrap();
    std::fs::copy(
        src.join("target/wasm32-wasip2/release/zigbee2mqtt_adapter.wasm"),
        dest.join("plugin.wasm"),
    )
    .unwrap();
}

/// zigbee2mqtt with one bulb: starts OFF, merges in whatever `set` asks for
/// and reports the result.
fn spawn_fake_bulb(port: u16) {
    let mut opts = MqttOptions::new("fake-bulb", "localhost", port);
    opts.set_keep_alive(Duration::from_secs(5));
    let (client, mut events) = AsyncClient::new(opts, 16);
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
                event = events.poll() => {
                    if let Event::Incoming(Packet::Publish(p)) = event.expect("fake bulb mqtt") {
                        let set: serde_json::Map<_, _> =
                            serde_json::from_slice(&p.payload).expect("set body is JSON");
                        state.as_object_mut().unwrap().extend(set);
                    }
                }
                _ = report.tick() => {
                    client.try_publish(&topic, QoS::AtLeastOnce, false, state.to_string()).unwrap();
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

#[tokio::test(flavor = "multi_thread")]
async fn intent_turns_the_bulb_on_through_the_example_rule() {
    if std::env::var_os("DOCKER_HOST").is_none() && !Path::new("/var/run/docker.sock").exists() {
        eprintln!("no container runtime — skipping");
        return;
    }

    let plugin_dir = tempfile::tempdir().unwrap();
    install_adapter(plugin_dir.path());
    let certs = tempfile::tempdir().unwrap();
    write_certs(certs.path());
    let ((_nats, bus_cfg), (_mosquitto, mqtt_port)) =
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
    tokio::spawn(Engine::new(rules, bus.clone()).run());

    // The bulb is off, and the adapter is up and has seen its real name.
    spawn_fake_bulb(mqtt_port);
    wait_for_switch(&mut states, false).await;

    // What `iot-voice send "turn on the kitchen light"` publishes.
    let intent = serde_json::json!({
        "domain": "lights", "verb": "on", "args": {"target": "kitchen"},
        "raw": "turn on the kitchen light", "confidence": 0.95,
    });
    bus.raw()
        .publish("command.intent.lights.on", intent.to_string().into())
        .await
        .unwrap();
    wait_for_switch(&mut states, true).await;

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
    wait_for_switch(&mut states, false).await;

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
    assert!(!supervisor::is_dead_lettered(plugin_dir.path()));
}

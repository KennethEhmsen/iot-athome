//! From rtl_433's message about a radio code to a door state on the bus. Only
//! the radio and rtl_433 are faked. Skipped without a container runtime.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use common::{container_runtime, install_plugin, start_mosquitto, start_nats, write_certs};
use futures::StreamExt as _;
use iot_bus::Bus;
use iot_plugin_host::mqtt::{MqttBroker, MqttBrokerConfig, MqttRouter};
use iot_plugin_host::{build_engine, supervisor, HostBindings, PluginConfig};
use iot_proto::iot::device::v1::EntityState;
use prost::Message as _;
use rumqttc::{AsyncClient, MqttOptions, QoS};

/// The next value on the bus, as `<device>.<entity>` and the value.
async fn next(states: &mut async_nats::Subscriber) -> (String, prost_types::Value) {
    let msg = tokio::time::timeout(Duration::from_secs(20), states.next())
        .await
        .expect("nothing on the bus")
        .unwrap();
    let subject = msg.subject.as_str();
    let name = subject
        .strip_prefix("device.sdr433.")
        .and_then(|s| s.strip_suffix(".state"))
        .unwrap();
    let state = EntityState::decode(msg.payload.as_ref()).unwrap();
    (name.to_owned(), state.value.unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_radio_code_opens_the_configured_door_and_no_other() {
    if !container_runtime() {
        return;
    }
    let plugins = tempfile::tempdir().unwrap();
    install_plugin("sdr433-adapter", plugins.path());
    let certs = tempfile::tempdir().unwrap();
    write_certs(certs.path());
    let ((_nats, bus_cfg), (_mosquitto, port)) =
        tokio::join!(start_nats(certs.path()), start_mosquitto());
    let bus = Bus::connect(bus_cfg).await.unwrap();
    let mut states = bus.raw().subscribe("device.>").await.unwrap();
    let mqtt = MqttBroker::connect(
        MqttBrokerConfig {
            host: "localhost".into(),
            port,
            client_id: "iot-plugin-host-test".into(),
            tls: None,
        },
        MqttRouter::new(),
    )
    .await
    .unwrap();

    let settings: PluginConfig = serde_json::from_value(serde_json::json!({
        "sdr433-adapter": {
            "sensors": "front-door open=abcde7 closed=abcdec; cellar wet=12345a"
        }
    }))
    .unwrap();
    tokio::spawn(supervisor::supervise(
        build_engine().unwrap(),
        plugins.path().to_path_buf(),
        HostBindings {
            bus: Some(bus.clone()),
            mqtt: Some(mqtt),
            plugin_config: Arc::new(settings),
            ..HostBindings::default()
        },
    ));
    // The first timer tick: the plugin is up, and no leak has been heard.
    assert_eq!(
        next(&mut states).await,
        ("cellar.water_leak".to_owned(), false.into())
    );

    let mut options = MqttOptions::new("fake-rtl433", "localhost", port);
    options.set_keep_alive(Duration::from_secs(5));
    let (radio, mut events) = AsyncClient::new(options, 10);
    tokio::spawn(async move { while events.poll().await.is_ok() {} });
    // A neighbour's sensor, the door opening, a leak, the door closing.
    for code in [0x11_1111, 0xab_cde7, 0x12_345a, 0xab_cdec] {
        let message = serde_json::json!({
            "model": "EV1527", "count": 15, "num_rows": 15, "len": 25, "code": code
        });
        radio
            .publish(
                "rtl_433/events",
                QoS::AtLeastOnce,
                false,
                message.to_string(),
            )
            .await
            .unwrap();
    }
    let mut got = Vec::new();
    for _ in 0..3 {
        got.push(next(&mut states).await);
    }
    // Different devices may overtake each other, one door may not.
    let door: Vec<_> = got
        .iter()
        .filter(|(n, _)| n == "front-door.contact")
        .collect();
    assert_eq!(door.len(), 2, "{got:?}");
    assert_eq!((&door[0].1, &door[1].1), (&false.into(), &true.into()));
    let last: BTreeMap<_, _> = got.into_iter().collect();
    assert_eq!(last["cellar.water_leak"], true.into());
}

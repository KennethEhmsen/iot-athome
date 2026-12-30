//! From the host's config to weather on the bus, with only Open-Meteo faked.
//!
//! Starts the host the way the binary does, so this also covers that `run`
//! gives plugins an HTTP client, their settings and their timer. Skipped when
//! no container runtime is available.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::time::Duration;

use common::{container_runtime, install_plugin, start_nats, write_certs};
use futures::StreamExt as _;
use iot_bus::Bus;
use iot_proto::iot::device::v1::EntityState;
use prost::Message as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::mpsc;

const FORECAST: &str = r#"{"current":{"time":1798624800,"interval":900,"temperature_2m":-1.5,
"relative_humidity_2m":87,"pressure_msl":1012.3,"wind_speed_10m":6.2,"precipitation":0.0,
"cloud_cover":100}}"#;

/// Answers 500 once and then with [`FORECAST`]. Sends every request line on.
async fn spawn_fake_open_meteo() -> (String, mpsc::UnboundedReceiver<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        for n in 0.. {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            let request = String::from_utf8(request).unwrap();
            tx.send(request.lines().next().unwrap().to_owned()).unwrap();
            let (status, body) = if n == 0 {
                ("500 Internal Server Error", "{}")
            } else {
                ("200 OK", FORECAST)
            };
            let answer = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(answer.as_bytes()).await.unwrap();
        }
    });
    (base, rx)
}

#[tokio::test(flavor = "multi_thread")]
async fn weather_reaches_the_bus_and_survives_a_failed_poll() {
    if !container_runtime() {
        return;
    }
    let (api, mut requests) = spawn_fake_open_meteo().await;

    let plugins = tempfile::tempdir().unwrap();
    let dir = plugins.path().join("weather-poller");
    std::fs::create_dir(&dir).unwrap();
    install_plugin("weather-poller", &dir);
    // The shipped manifest, but allowed to call the fake and on a fast timer.
    let manifest = std::fs::read_to_string(dir.join("manifest.yaml")).unwrap();
    let patched = manifest
        .replace("https://api.open-meteo.com", &api)
        .replace("interval_seconds: 600", "interval_seconds: 10");
    assert!(patched.contains(&api) && patched.contains("interval_seconds: 10\n"));
    std::fs::write(dir.join("manifest.yaml"), patched).unwrap();

    let certs = tempfile::tempdir().unwrap();
    write_certs(certs.path());
    let (_nats, bus_cfg) = start_nats(certs.path()).await;
    let bus = Bus::connect(bus_cfg.clone()).await.unwrap();
    let mut states = bus.raw().subscribe("device.weather.>").await.unwrap();

    // Settings go through the real config loader, numbers as TOML numbers.
    let toml = certs.path().join("local.toml");
    std::fs::write(
        &toml,
        format!(
            "[plugin_config.weather-poller]\nlatitude = 55.5\nlongitude = 12\n\
             api_url = \"{api}/v1/forecast\"\n"
        ),
    )
    .unwrap();
    let mut cfg: iot_plugin_host::Config = iot_config::load(&iot_config::Paths {
        local_toml: toml,
        env_prefix: "WEATHER_TEST_UNUSED_".into(),
        ..iot_config::Paths::default()
    })
    .unwrap();
    cfg.plugin_dir = plugins.path().to_str().unwrap().to_owned();
    cfg.bus = Some(bus_cfg);
    tokio::spawn(iot_plugin_host::run(cfg));

    let got = tokio::time::timeout(Duration::from_secs(40), async {
        let mut got = BTreeMap::new();
        while got.len() < 6 {
            let msg = states.next().await.unwrap();
            let state = EntityState::decode(msg.payload.as_ref()).unwrap();
            assert_eq!(state.at.unwrap().seconds, 1_798_624_800);
            let Some(prost_types::value::Kind::NumberValue(v)) = state.value.unwrap().kind else {
                panic!("{} is not a number", msg.subject);
            };
            got.insert(msg.subject.to_string(), v);
        }
        got
    })
    .await
    .expect("weather on the bus");
    let want = [
        ("cloud_cover", 100.0),
        ("humidity", 87.0),
        ("precipitation", 0.0),
        ("pressure", 1012.3),
        ("temperature", -1.5),
        ("wind_speed", 6.2),
    ]
    .map(|(entity, v)| (format!("device.weather.home.{entity}.state"), v));
    assert_eq!(got, BTreeMap::from(want));

    let line = requests.recv().await.unwrap();
    assert!(
        line.starts_with("GET /v1/forecast?latitude=55.5&longitude=12&current=temperature_2m,"),
        "{line}"
    );
    assert!(
        requests.recv().await.is_some(),
        "the failed poll is retried"
    );
}

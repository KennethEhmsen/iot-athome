//! Boots nats-server on the shipped `nats.conf` with the trust root
//! `iotctl nats bootstrap` writes, and connects with the creds
//! `iotctl nats mint-services` writes.
//!
//! The unit tests only show that our own code accepts the JWTs we mint;
//! this shows that the broker does. Requires Docker.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::StreamExt as _;
use iot_bus::jwt::{format_creds_file, issue_user_jwt, UserAcl};
use iot_bus::Bus;
use testcontainers::core::{ContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner as _;
use testcontainers::{ContainerAsync, GenericImage, ImageExt as _};

const STATE: &str = "device.zigbee2mqtt.bulb.switch.state";
const ARRIVES: Duration = Duration::from_secs(5);
const STAYS_SILENT: Duration = Duration::from_millis(500);

fn no_docker() -> bool {
    let missing =
        std::env::var_os("DOCKER_HOST").is_none() && !Path::new("/var/run/docker.sock").exists();
    if missing {
        eprintln!("no container runtime — skipping");
    }
    missing
}

fn iotctl(args: &[&str]) {
    let status = Command::new(env!("CARGO_BIN_EXE_iotctl"))
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "iotctl {args:?}");
}

/// A CA plus one certificate that both the broker and the clients use.
fn mint_tls(dir: &Path) {
    let mut ca = rcgen::CertificateParams::new(vec![]).unwrap();
    ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    ca.distinguished_name
        .push(rcgen::DnType::CommonName, "broker-auth test CA");
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let ca = ca.self_signed(&ca_key).unwrap();

    let key = rcgen::KeyPair::generate().unwrap();
    let mut leaf = rcgen::CertificateParams::new(vec!["localhost".into()]).unwrap();
    leaf.extended_key_usages = vec![
        rcgen::ExtendedKeyUsagePurpose::ServerAuth,
        rcgen::ExtendedKeyUsagePurpose::ClientAuth,
    ];
    let leaf = leaf.signed_by(&key, &ca, &ca_key).unwrap();

    std::fs::write(dir.join("ca.crt"), ca.pem()).unwrap();
    std::fs::write(dir.join("nats.crt"), leaf.pem()).unwrap();
    std::fs::write(dir.join("nats.key"), key.serialize_pem()).unwrap();
}

/// Trust root + service creds in `dir`, and a broker that trusts them.
async fn start_broker(dir: &Path) -> (ContainerAsync<GenericImage>, String) {
    let dir_arg = dir.to_str().unwrap();
    iotctl(&["nats", "bootstrap", "--out", dir_arg]);
    iotctl(&["nats", "mint-services", "--dir", dir_arg]);
    mint_tls(dir);

    let nats_conf =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/compose/nats/nats.conf");
    let broker = GenericImage::new("nats", "2.10-alpine")
        .with_exposed_port(ContainerPort::Tcp(4222))
        .with_wait_for(WaitFor::message_on_stderr("Server is ready"))
        .with_cmd(["-c", "/etc/nats/nats.conf"])
        .with_copy_to("/etc/nats/nats.conf", nats_conf)
        .with_copy_to("/etc/nats/ca/ca.crt", dir.join("ca.crt"))
        .with_copy_to("/etc/nats/certs/nats.crt", dir.join("nats.crt"))
        .with_copy_to("/etc/nats/certs/nats.key", dir.join("nats.key"))
        .with_copy_to("/etc/nats/certs/resolver.conf", dir.join("resolver.conf"))
        .start()
        .await
        .unwrap();
    let port = broker.get_host_port_ipv4(4222).await.unwrap();
    (broker, format!("tls://localhost:{port}"))
}

async fn connect(dir: &Path, url: &str, creds: Option<&Path>) -> Result<Bus, iot_bus::BusError> {
    Bus::connect(iot_bus::Config {
        url: url.to_owned(),
        ca_path: dir.join("ca.crt"),
        client_cert_path: dir.join("nats.crt"),
        client_key_path: dir.join("nats.key"),
        publisher: "broker-auth-test".into(),
        creds_path: creds.map(Path::to_path_buf),
    })
    .await
}

async fn service(dir: &Path, url: &str, name: &str) -> Bus {
    let creds = dir.join(format!("creds/{name}.creds"));
    connect(dir, url, Some(&creds)).await.unwrap()
}

async fn subscribe(bus: &Bus, subject: &'static str) -> async_nats::Subscriber {
    let sub = bus.raw().subscribe(subject).await.unwrap();
    bus.raw().flush().await.unwrap();
    // `flush` only waits for the socket. Give the broker time to register
    // the subscription before another connection publishes.
    tokio::time::sleep(Duration::from_millis(300)).await;
    sub
}

async fn publish(bus: &Bus, subject: &'static str, payload: &'static str) {
    bus.raw().publish(subject, payload.into()).await.unwrap();
    bus.raw().flush().await.unwrap();
}

async fn next(sub: &mut async_nats::Subscriber, wait: Duration) -> Option<async_nats::Message> {
    tokio::time::timeout(wait, sub.next()).await.ok().flatten()
}

#[tokio::test]
async fn services_get_their_subjects_and_nothing_else() {
    if no_docker() {
        return;
    }
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let (_broker, url) = start_broker(dir).await;

    // A valid client certificate alone is not enough.
    assert!(connect(dir, &url, None).await.is_err());

    // The registry creates the state stream, the gateway replays from it.
    let registry = service(dir, &url, "registry").await;
    registry.ensure_device_state_stream().await.unwrap();
    let mut states = subscribe(&registry, "device.>").await;
    let host = service(dir, &url, "plugin-host").await;
    publish(&host, STATE, "true").await;
    assert_eq!(next(&mut states, ARRIVES).await.unwrap().payload, "true");

    let gateway = service(dir, &url, "gateway").await;
    assert_eq!(
        gateway.last_state_wildcard("device.>").await.unwrap(),
        vec![(STATE.to_owned(), b"true".to_vec())]
    );
    assert_eq!(
        gateway.last_state(STATE).await.unwrap(),
        Some(b"true".to_vec())
    );

    // Voice intent to automation, automation command to plugin host.
    let automation = service(dir, &url, "automation").await;
    assert_eq!(
        automation
            .last_state_wildcard("device.>")
            .await
            .unwrap()
            .len(),
        1
    );
    let voice = service(dir, &url, "iot-voice").await;
    let mut intents = subscribe(&automation, "command.intent.>").await;
    let mut commands = subscribe(&host, "cmd.>").await;
    publish(&voice, "command.intent.lights.on", "{}").await;
    assert!(next(&mut intents, ARRIVES).await.is_some());
    publish(&automation, "cmd.zigbee2mqtt.bulb.switch", "on").await;
    assert_eq!(next(&mut commands, ARRIVES).await.unwrap().payload, "on");

    // The gateway faces the network: on/off, brightness and colour for
    // Zigbee devices, no more.
    for subject in [
        "cmd.zigbee2mqtt.bulb.switch",
        "cmd.zigbee2mqtt.bulb.brightness",
        "cmd.zigbee2mqtt.bulb.color",
    ] {
        publish(&gateway, subject, "x").await;
        let got = next(&mut commands, ARRIVES).await.unwrap();
        assert_eq!(got.subject.as_str(), subject);
    }
    publish(&gateway, "cmd.zigbee2mqtt.front-door.lock", "unlock").await;
    publish(&gateway, "cmd.other.bulb.switch", "off").await;
    assert!(next(&mut commands, STAYS_SILENT).await.is_none());

    // Voice subscribes to nothing; an empty list must not mean "all".
    let mut snoop = subscribe(&voice, "device.>").await;
    publish(&host, STATE, "false").await;
    assert!(next(&mut states, ARRIVES).await.is_some());
    assert!(next(&mut snoop, STAYS_SILENT).await.is_none());
}

#[tokio::test]
async fn renewed_creds_file_survives_expiry() {
    if no_docker() {
        return;
    }
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let (_broker, url) = start_broker(dir).await;

    let account_seed = std::fs::read_to_string(dir.join("iot-account.nk")).unwrap();
    let account = nkeys::KeyPair::from_seed(&account_seed).unwrap();
    let creds = dir.join("short-lived.creds");
    let mint = |lifetime: u64| {
        let user = nkeys::KeyPair::new_user();
        let acl = UserAcl {
            allow_pub: vec!["device.>".into()],
            allow_sub: vec![],
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let exp = now + lifetime;
        let jwt = issue_user_jwt(&account, &user.public_key(), "x", &acl, now, exp, "x").unwrap();
        std::fs::write(&creds, format_creds_file(&jwt, &user.seed().unwrap())).unwrap();
    };

    mint(3);
    let client = connect(dir, &url, Some(&creds)).await.unwrap();
    let counters = client.raw().statistics();
    assert_eq!(counters.connects.load(Ordering::Relaxed), 1);
    mint(3600);

    // The broker drops the connection at expiry; the client must come back
    // with the renewed file.
    tokio::time::timeout(Duration::from_secs(15), async {
        while counters.connects.load(Ordering::Relaxed) < 2 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("client did not reconnect after its JWT expired");

    let registry = service(dir, &url, "registry").await;
    let mut states = subscribe(&registry, "device.>").await;
    publish(&client, STATE, "true").await;
    assert!(next(&mut states, ARRIVES).await.is_some());
}

//! Shared by the tests that run a real plugin against a real NATS.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use testcontainers::{
    core::{ContainerPort, WaitFor},
    runners::AsyncRunner,
    ContainerAsync, GenericImage, ImageExt,
};

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Tests that need containers skip themselves when this is false.
pub fn container_runtime() -> bool {
    let found =
        std::env::var_os("DOCKER_HOST").is_some() || Path::new("/var/run/docker.sock").exists();
    if !found {
        eprintln!("no container runtime — skipping");
    }
    found
}

/// CA plus one leaf cert that both the server and the clients present.
pub fn write_certs(dir: &Path) {
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut ca_params = rcgen::CertificateParams::new(Vec::new()).unwrap();
    ca_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "plugin-host test CA");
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

pub async fn start_nats(certs: &Path) -> (ContainerAsync<GenericImage>, iot_bus::Config) {
    let conf = r#"port: 4222
jetstream { store_dir: "/tmp/js" }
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
        publisher: "plugin-host".into(),
        creds_path: None,
    };
    (nats, cfg)
}

// Not every test file that shares this module talks MQTT.
#[allow(dead_code)]
pub async fn start_mosquitto() -> (ContainerAsync<GenericImage>, u16) {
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

/// Build a plugin and lay it out as `iotctl plugin install` would.
pub fn install_plugin(name: &str, dest: &Path) {
    let src = repo_root().join("plugins").join(name);
    let status = std::process::Command::new("cargo")
        .args(["build", "--release"])
        .current_dir(&src)
        .status()
        .expect("run cargo");
    assert!(status.success(), "building {name} failed");
    std::fs::copy(src.join("manifest.yaml"), dest.join("manifest.yaml")).unwrap();
    let wasm = format!("{}.wasm", name.replace('-', "_"));
    std::fs::copy(
        src.join("target/wasm32-wasip2/release").join(wasm),
        dest.join("plugin.wasm"),
    )
    .unwrap();
}

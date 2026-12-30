//! Automation engine.
//!
//! Loads rules (YAML with CEL conditions), wakes them on device state,
//! intents, clock times and the sun, and publishes what they ask for.
//! `docs/adr/0019-automation-engine.md` explains the design.
//!
//! [`run`] is the service; the gateway reaches it over gRPC ([`api`]). `iotctl rule` manages the rules directory.

#![forbid(unsafe_code)]

pub mod api;
pub mod core;
pub mod dir;
pub mod engine;
pub mod expr;
pub mod look;
pub mod room_light;
pub mod rule;
mod rule_edit;
pub mod rule_file;
pub mod scene;
pub mod store;
pub mod template;
pub mod time;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use iot_proto::iot::automation::v1::automation_service_server::AutomationServiceServer;
use serde::Deserialize;
use tracing::info;

use crate::time::Location;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    /// Directory of `*.yaml` rules. Changes take effect without a restart.
    /// Same default and `IOT_RULES_DIR` override as `iotctl rule`.
    #[serde(default = "default_rules_dir")]
    pub rules_dir: PathBuf,
    /// Directory of `*.yaml` room lights, one per room. The panel edits them,
    /// too.
    #[serde(default = "default_room_lights_dir")]
    pub room_lights_dir: PathBuf,
    /// Directory of `*.yaml` scenes. The panel edits them, too.
    #[serde(default = "default_scenes_dir")]
    pub scenes_dir: PathBuf,
    /// Where the gateway reaches this service over gRPC. It has no login of
    /// its own, so keep it on this machine.
    #[serde(default = "default_listen")]
    pub automation_listen: SocketAddr,
    /// Timers, waiting runs and traces.
    #[serde(default = "default_db")]
    pub automation_db: PathBuf,
    #[serde(default = "default_audit_path")]
    pub automation_audit_path: PathBuf,
    /// Where the house is, for `sun` in rules. Defaults to the weather
    /// plugin's location.
    #[serde(default)]
    pub location: Option<Location>,
    /// The plugin host's settings, only read for the default above.
    #[serde(default)]
    pub plugin_config: HashMap<String, HashMap<String, serde_json::Value>>,
    /// NATS connection. Rules trigger on and act through the bus, so the
    /// service refuses to start without it.
    #[serde(default)]
    pub bus: Option<iot_bus::Config>,
}

impl Config {
    fn location(&self) -> Option<Location> {
        self.location.or_else(|| {
            let weather = self.plugin_config.get("weather-poller")?;
            Some(Location {
                latitude: weather.get("latitude")?.as_f64()?,
                longitude: weather.get("longitude")?.as_f64()?,
            })
        })
    }
}

fn default_rules_dir() -> PathBuf {
    "/var/lib/iotathome/rules".into()
}

fn default_room_lights_dir() -> PathBuf {
    "/var/lib/iotathome/room-lights".into()
}

fn default_scenes_dir() -> PathBuf {
    "/var/lib/iotathome/scenes".into()
}

fn default_listen() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 50052))
}

fn default_db() -> PathBuf {
    "var/automation.db".into()
}

fn default_audit_path() -> PathBuf {
    "var/automation.audit.jsonl".into()
}

/// Run the automation service until Ctrl-C.
///
/// # Errors
/// Missing bus config, unreachable bus, or an unreadable rules directory.
pub async fn run(cfg: Config) -> Result<()> {
    let location = cfg.location();
    let bus_cfg = cfg
        .bus
        .context("no bus configured — set IOT_BUS__URL and the cert paths")?;
    info!(
        rules_dir = %cfg.rules_dir.display(),
        room_lights_dir = %cfg.room_lights_dir.display(),
        scenes_dir = %cfg.scenes_dir.display(),
        listen = %cfg.automation_listen,
        database = %cfg.automation_db.display(),
        location_set = location.is_some(),
        "iot-automation starting"
    );
    for path in [&cfg.automation_db, &cfg.automation_audit_path] {
        if let Some(dir) = path.parent().filter(|d| *d != Path::new("")) {
            tokio::fs::create_dir_all(dir)
                .await
                .with_context(|| format!("create {}", dir.display()))?;
        }
    }
    let store = store::Store::open(&cfg.automation_db)
        .await
        .with_context(|| format!("open {}", cfg.automation_db.display()))?;
    let audit = iot_audit::AuditLog::open(&cfg.automation_audit_path)
        .await
        .context("open audit log")?;
    let bus = iot_bus::Bus::connect(bus_cfg)
        .await
        .context("connect bus")?;
    let (api, tasks) = api::Api::new();
    let listener = tokio::net::TcpListener::bind(cfg.automation_listen)
        .await
        .with_context(|| format!("listen on {}", cfg.automation_listen))?;
    let server = tonic::transport::Server::builder()
        .add_service(AutomationServiceServer::new(api))
        .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener));
    let engine = engine::Engine::from_dir(rule::RuleDir::new(cfg.rules_dir), bus)
        .with_rooms(dir::Dir::new(cfg.room_lights_dir))
        .with_scenes(dir::Dir::new(cfg.scenes_dir))
        .with_api(tasks)
        .with_audit(Arc::new(audit))
        .with_store(store)
        .with_location(location);

    tokio::select! {
        result = engine.run() => {
            result?;
            anyhow::bail!("bus subscription ended");
        }
        result = server => {
            result.context("gRPC server")?;
            anyhow::bail!("gRPC server ended");
        }
        signal = tokio::signal::ctrl_c() => signal?,
    }
    info!("iot-automation shutting down");
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn location_falls_back_to_the_weather_plugins() {
        let read = |json: &str| {
            serde_json::from_str::<Config>(json)
                .unwrap()
                .location()
                .map(|l| (l.latitude, l.longitude))
        };
        let weather = r#""plugin_config": {"weather-poller": {"latitude": 55, "longitude": 12.5}}"#;
        assert_eq!(read(&format!("{{{weather}}}")), Some((55.0, 12.5)));
        assert_eq!(
            read(&format!(
                r#"{{{weather}, "location": {{"latitude": 1.0, "longitude": 2.0}}}}"#
            )),
            Some((1.0, 2.0))
        );
        assert_eq!(read("{}"), None);
    }
}

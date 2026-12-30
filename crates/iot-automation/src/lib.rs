//! Automation engine.
//!
//! Compiles declarative rules (YAML) into ready-to-evaluate shapes,
//! evaluates their conditions through a small built-in expression
//! language (M3 W2.1 subset — comparisons + boolean combinators, no
//! function calls), and dispatches actions as idempotent bus publishes.
//!
//! [`run`] is the service: it loads every rule in the rules directory and
//! hands them to [`engine::Engine`]. `iotctl rule` manages that directory.

#![forbid(unsafe_code)]

pub mod conditions;
pub mod engine;
pub mod expr;
pub mod rule;
pub mod template;

use std::path::PathBuf;

use anyhow::{Context as _, Result};
use serde::Deserialize;
use tracing::info;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    /// Directory of `*.yaml` rules, read once at startup. Same default and
    /// `IOT_RULES_DIR` override as `iotctl rule`.
    #[serde(default = "default_rules_dir")]
    pub rules_dir: PathBuf,
    /// NATS connection. Rules trigger on and act through the bus, so the
    /// service refuses to start without it.
    #[serde(default)]
    pub bus: Option<iot_bus::Config>,
}

fn default_rules_dir() -> PathBuf {
    "/var/lib/iotathome/rules".into()
}

/// Run the automation service until Ctrl-C.
///
/// # Errors
/// Missing bus config, unreachable bus, or an unreadable rules directory.
pub async fn run(cfg: Config) -> Result<()> {
    let bus_cfg = cfg
        .bus
        .context("no bus configured — set IOT_BUS__URL and the cert paths")?;
    let rules = rule::load_dir(&cfg.rules_dir)
        .with_context(|| format!("read rules from {}", cfg.rules_dir.display()))?;
    info!(
        rules_dir = %cfg.rules_dir.display(),
        loaded = rules.len(),
        "iot-automation starting"
    );
    let bus = iot_bus::Bus::connect(bus_cfg)
        .await
        .context("connect bus")?;

    tokio::select! {
        result = engine::Engine::new(rules, bus).run() => {
            result?;
            anyhow::bail!("bus subscription ended");
        }
        signal = tokio::signal::ctrl_c() => signal?,
    }
    info!("iot-automation shutting down");
    Ok(())
}

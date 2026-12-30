//! Plugin host.
//!
//! Supervises WASM Component plugins via Wasmtime, enforcing manifest-declared
//! capabilities at every host call. A parallel code path supervises
//! OCI-container plugins (hardware-access escape hatch, see ADR-0003) — not
//! present in M2.

#![forbid(unsafe_code)]

pub mod bus_router;
pub mod capabilities;
pub mod component;
pub mod manifest;
pub mod mqtt;
pub mod mqtt_acl;
pub mod plugin_creds;
pub mod runtime;
pub mod supervisor;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use iot_audit::AuditLog;
use iot_bus::Bus;
use serde::Deserialize;
use tracing::info;
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config as WtConfig, Engine, Store};

use crate::capabilities::CapabilityMap;
use crate::component::{Plugin, PluginState};
use crate::manifest::Manifest;

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Config {
    /// Directory scanned for installed plugins.
    #[serde(default = "default_plugin_dir")]
    pub plugin_dir: String,
    /// NATS connection. Without it plugins still load, but their
    /// `bus::publish` calls dry-run and no command reaches them.
    #[serde(default)]
    pub bus: Option<iot_bus::Config>,
    /// NATS account seed (`IOT_NATS_ACCOUNT_SEED`, the same file `iotctl
    /// plugin install` uses). With it the host keeps every plugin's
    /// `nats.creds` renewed; without it they stop working 90 days after
    /// install.
    #[serde(default)]
    pub nats_account_seed: Option<PathBuf>,
    /// MQTT broker this host connects to on startup. When present,
    /// plugins declaring `capabilities.mqtt.*` get a live broker
    /// handle; when absent, those plugins still load but their
    /// `mqtt::subscribe` / `publish` calls degrade to dry-run logs
    /// (the capability check still enforces). See ADR-0013.
    #[serde(default)]
    pub mqtt: Option<crate::mqtt::MqttBrokerConfig>,
    /// Settings per plugin id, e.g. where the weather plugin should look.
    /// They live here rather than in the manifest so a reinstall or an
    /// update of the plugin leaves them alone.
    #[serde(default)]
    pub plugin_config: PluginConfig,
}

/// Plugin id → setting → value. A plugin only ever sees its own settings.
pub type PluginConfig = HashMap<String, BTreeMap<String, SettingValue>>;

/// One setting. TOML and `IOT_*` variables give numbers and booleans their
/// own types; plugins receive all of them as text.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum SettingValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

impl std::fmt::Display for SettingValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bool(v) => v.fmt(f),
            Self::Int(v) => v.fmt(f),
            Self::Float(v) => v.fmt(f),
            Self::Text(v) => v.fmt(f),
        }
    }
}

fn default_plugin_dir() -> String {
    "/var/lib/iotathome/plugins".into()
}

/// Runtime bindings the host feeds into every loaded plugin. All are
/// optional so unit / offline tests can exercise the capability path
/// without a live NATS server, on-disk audit log, or MQTT broker.
#[derive(Debug, Clone, Default)]
pub struct HostBindings {
    /// The host's own connection, used by plugins without a `nats.creds`.
    pub bus: Option<Bus>,
    /// Broker address and client certificate for the connection each
    /// plugin with a `nats.creds` gets of its own, so the broker enforces
    /// that plugin's subjects too.
    pub plugin_bus: Option<iot_bus::Config>,
    pub audit: Option<Arc<AuditLog>>,
    /// Shared MQTT broker handle (per-host-process) — owns the rumqttc
    /// client and the `MqttRouter` that fans inbound messages out to
    /// plugins. Construct via `MqttBroker::connect(...)` at host
    /// startup; pass a clone of the `Arc` into every `load_plugin_dir`
    /// call.
    pub mqtt: Option<Arc<crate::mqtt::MqttBroker>>,
    /// gRPC channel to the registry service. M2-era plugins reached
    /// it via the `registry::upsert-device` host capability (ABI
    /// 1.2.0); that capability went away in ABI 1.3.0 (M5a W1) — the
    /// iot-registry bus-watcher (M3 W1.2) auto-registers devices
    /// from `device.>` publishes instead. The field stays for
    /// host-internal use (per-plugin admin RPCs in future) and may
    /// drop entirely in a later major.
    pub registry: Option<tonic::transport::Channel>,
    /// Shared `reqwest::Client` backing the ABI 1.4.0 `net.http`
    /// host capability. One client per host process so connection
    /// pooling is preserved across plugins. Build with
    /// [`build_net_client`] at host startup; tests + offline
    /// loaders pass `None` and `net::Host::http` then surfaces
    /// `net.not_configured` to plugins.
    pub net_client: Option<Arc<reqwest::Client>>,
    /// See [`Config::plugin_config`].
    pub plugin_config: Arc<PluginConfig>,
}

/// Build the shared `reqwest::Client` the host's `net.http`
/// capability uses.
///
/// Defaults chosen for safety / predictability:
///
/// * 10 s total request timeout — plugins can't wedge the host on a
///   slow upstream.
/// * Redirects disabled — auto-following redirects could land a
///   plugin's request on a host outside its `capabilities.net.outbound`
///   allow-list. Plugins handle 3xx explicitly.
/// * No automatic decompression — body bytes pass through opaque,
///   plugins decode if they want.
///
/// # Errors
/// Returns the underlying `reqwest::Error` when the client builder
/// fails. Should never happen in practice (no remote calls during
/// build), but kept on the public API so a misconfigured rustls
/// init surfaces fast.
pub fn build_net_client() -> Result<Arc<reqwest::Client>> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .build()
        .context("build host net.http reqwest client")?;
    Ok(Arc::new(client))
}

/// Construct a Wasmtime Engine preconfigured for the Component Model + async
/// + fuel-based CPU metering.
pub fn build_engine() -> Result<Engine> {
    let mut wt = WtConfig::new();
    wt.wasm_component_model(true);
    wt.async_support(true);
    // `consume_fuel` gives us per-plugin CPU metering (see ADR-0003 §resources).
    wt.consume_fuel(true);
    Engine::new(&wt).context("build wasmtime engine")
}

/// Load a plugin from its install directory.
///
/// The directory must contain:
///   * `manifest.yaml`  — see schemas/plugin-manifest.schema.json
///   * `<manifest.entrypoint>` — the .wasm component (usually `plugin.wasm`)
///
/// Capabilities + resource limits come straight from the manifest. The
/// returned `Store` is already fueled and the component instantiated; the
/// caller invokes exports via the returned [`Plugin`] handle.
pub async fn load_plugin_dir(
    engine: &Engine,
    plugin_dir: impl AsRef<Path>,
    bindings: HostBindings,
) -> Result<(Store<PluginState>, Plugin, Manifest)> {
    let plugin_dir = plugin_dir.as_ref();
    let manifest = Manifest::load(plugin_dir.join("manifest.yaml"))
        .with_context(|| format!("load manifest from {}", plugin_dir.display()))?;
    let wasm_path = plugin_dir.join(&manifest.entrypoint);
    let (store, plugin) = load_plugin(
        engine,
        &wasm_path,
        &manifest.id,
        manifest.capabilities.clone(),
        bindings,
    )
    .await?;
    Ok((store, plugin, manifest))
}

/// Lower-level loader: explicit `wasm_path` + already-parsed capabilities.
///
/// Callers that need manifest-aware install logic use [`load_plugin_dir`]
/// instead. This entry point exists for tests and for the install path
/// that's already parsed the manifest for signing / SBOM checks.
pub async fn load_plugin(
    engine: &Engine,
    wasm_path: impl AsRef<Path>,
    plugin_id: &str,
    capabilities: CapabilityMap,
    bindings: HostBindings,
) -> Result<(Store<PluginState>, Plugin)> {
    let bytes = std::fs::read(wasm_path.as_ref())
        .with_context(|| format!("read plugin {}", wasm_path.as_ref().display()))?;
    let component = Component::from_binary(engine, &bytes).context("parse component")?;

    // `HasSelf<PluginState>` tells wasmtime that PluginState itself carries
    // the Host-trait impls. See wasmtime::component::HasSelf docs.
    let mut linker = Linker::<PluginState>::new(engine);
    wasmtime_wasi::p2::add_to_linker_async(&mut linker).context("link wasi p2")?;
    crate::component::iot::plugin_host::bus::add_to_linker::<_, HasSelf<PluginState>>(
        &mut linker,
        |s| s,
    )
    .context("link bus host")?;
    crate::component::iot::plugin_host::log::add_to_linker::<_, HasSelf<PluginState>>(
        &mut linker,
        |s| s,
    )
    .context("link log host")?;
    crate::component::iot::plugin_host::mqtt::add_to_linker::<_, HasSelf<PluginState>>(
        &mut linker,
        |s| s,
    )
    .context("link mqtt host")?;
    // ABI 1.3.0 (M5a W1) removed the `registry::upsert-device`
    // capability — no `registry::add_to_linker` to call here. The
    // PluginState `registry` channel field remains for future per-
    // plugin admin RPCs.
    crate::component::iot::plugin_host::net::add_to_linker::<_, HasSelf<PluginState>>(
        &mut linker,
        |s| s,
    )
    .context("link net host")?;

    // Settings travel as environment variables, which needs no ABI change.
    // `PLUGIN_` keeps them apart from anything WASI or a runtime reads.
    let mut wasi = wasmtime_wasi::WasiCtxBuilder::new();
    wasi.inherit_stderr();
    for (key, value) in bindings.plugin_config.get(plugin_id).into_iter().flatten() {
        wasi.env(
            format!("PLUGIN_{}", key.to_ascii_uppercase()),
            value.to_string(),
        );
    }

    let state = PluginState {
        id: plugin_id.to_owned(),
        capabilities,
        bus: bindings.bus,
        audit: bindings.audit,
        mqtt: bindings.mqtt,
        registry: bindings.registry,
        net_client: bindings.net_client,
        // `self_tx` is filled in by `spawn_plugin_task` after the
        // mpsc channel is created — we can't know it here because
        // load_plugin is the synchronous side of construction.
        self_tx: None,
        wasi: wasi.build(),
        table: wasmtime::component::ResourceTable::default(),
    };
    let mut store = Store::new(engine, state);
    // Fuel is budgeted per host call in a later milestone; 1 billion is
    // plenty for instantiation + a few host calls.
    store.set_fuel(1_000_000_000).context("set fuel")?;

    let plugin = Plugin::instantiate_async(&mut store, &component, &linker)
        .await
        .context("instantiate component")?;
    Ok((store, plugin))
}

/// Walk `plugin_dir` for child directories each containing a `manifest.yaml`.
/// Returns their absolute paths. Used by [`run`] at startup.
pub fn discover_plugins(plugin_dir: impl AsRef<Path>) -> Result<Vec<PathBuf>> {
    let dir = plugin_dir.as_ref();
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("read_dir {}", dir.display()))? {
        let entry = entry?;
        if entry.file_type()?.is_dir() && entry.path().join("manifest.yaml").exists() {
            out.push(entry.path());
        }
    }
    Ok(out)
}

pub async fn run(cfg: Config) -> Result<()> {
    let engine = build_engine()?;
    let found = discover_plugins(&cfg.plugin_dir)?;
    info!(
        plugin_dir = %cfg.plugin_dir,
        discovered = found.len(),
        "iot-plugin-host starting"
    );

    if let Some(seed) = &cfg.nats_account_seed {
        let account = plugin_creds::load_account(seed)?;
        plugin_creds::renew_all(&account, &found);
        tokio::spawn(plugin_creds::keep_renewed(account, found.clone()));
    } else {
        tracing::warn!("no nats_account_seed configured — plugin creds are not renewed");
    }

    // A configured bus that can't be reached is fatal: without it no state
    // leaves the plugins and no command reaches them, so exit and let the
    // service manager retry rather than run a host that looks healthy.
    let bus = if let Some(bus_cfg) = cfg.bus.clone() {
        let bus = Bus::connect(bus_cfg).await.context("connect bus")?;
        info!("connected to bus");
        Some(bus)
    } else {
        tracing::warn!("no bus configured — plugin state and commands are not delivered");
        None
    };

    // Connect the shared MQTT broker up-front (before any plugins
    // spawn), so every plugin's init() that calls `mqtt::subscribe`
    // sees a live router + client. `None` is a valid outcome — hosts
    // with no MQTT-speaking plugins skip the broker entirely and the
    // capability impls quietly degrade to dry-run.
    let mqtt = if let Some(mqtt_cfg) = &cfg.mqtt {
        let router = crate::mqtt::MqttRouter::new();
        info!(host = %mqtt_cfg.host, port = mqtt_cfg.port, "connecting MQTT broker");
        match crate::mqtt::MqttBroker::connect(mqtt_cfg.clone(), router).await {
            Ok(broker) => Some(broker),
            Err(e) => {
                // Don't abort the whole host on MQTT failure — non-MQTT
                // plugins are still useful. Log loud and let the
                // capability calls degrade.
                tracing::error!(
                    error = %format!("{e:#}"),
                    "MQTT broker connect failed — continuing without broker"
                );
                None
            }
        }
    } else {
        info!("no MQTT broker configured — mqtt.* host calls will dry-run");
        None
    };

    // Per-plugin supervisor tasks. Each one owns its restart loop, its
    // CrashTracker, and eventually its DLQ marker. The host binary's
    // role is just to spawn them and wait for ctrl-c.
    let bindings = HostBindings {
        bus,
        plugin_bus: cfg.bus,
        mqtt,
        net_client: Some(build_net_client()?),
        plugin_config: Arc::new(cfg.plugin_config),
        ..HostBindings::default()
    };
    let mut supervisor_tasks = Vec::with_capacity(found.len());
    for dir in found {
        let engine = engine.clone();
        let bindings = bindings.clone();
        let dir_for_log = dir.clone();
        supervisor_tasks.push(tokio::spawn(async move {
            if let Err(e) = supervisor::supervise(engine, dir, bindings).await {
                tracing::error!(
                    dir = %dir_for_log.display(),
                    error = %format!("{e:#}"),
                    "supervisor exited with error"
                );
            }
        }));
    }

    tokio::signal::ctrl_c().await?;
    info!("iot-plugin-host shutting down");
    for task in supervisor_tasks {
        task.abort();
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The form `plugins/weather-poller/README.md` tells people to use: a
    /// dash in the plugin id can't be part of a shell variable's name.
    #[test]
    fn plugin_config_can_be_one_environment_variable() {
        std::env::set_var(
            "PCFG_TEST_PLUGIN_CONFIG",
            "{weather-poller={latitude=55.68,longitude=12,name=\"home\"},\
             sdr433-adapter={sensors=\"front-door open=abcde7 closed=abcdec; hall smoke=54321f\"}}",
        );
        let cfg: Config = iot_config::load(&iot_config::Paths {
            env_prefix: "PCFG_TEST_".into(),
            ..iot_config::Paths::default()
        })
        .unwrap();
        let weather = &cfg.plugin_config["weather-poller"];
        let text = |k: &str| weather[k].to_string();
        assert_eq!(text("latitude"), "55.68");
        assert_eq!(text("longitude"), "12");
        assert_eq!(text("name"), "home");
        assert_eq!(
            cfg.plugin_config["sdr433-adapter"]["sensors"].to_string(),
            "front-door open=abcde7 closed=abcdec; hall smoke=54321f"
        );
    }
}

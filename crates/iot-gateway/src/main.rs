use anyhow::{Context as _, Result};
use iot_gateway::Config;
use iot_observability::Config as ObsConfig;

#[tokio::main]
async fn main() -> Result<()> {
    iot_observability::init(&ObsConfig {
        service_name: "iot-gateway".into(),
        service_version: env!("CARGO_PKG_VERSION").into(),
        otlp_endpoint: std::env::var("IOT_OTLP_ENDPOINT").ok(),
    })?;

    let paths = iot_config::Paths::default();
    // Defaults cover missing files. A broken config must stop the gateway: falling
    // back to defaults would drop the operator's login settings.
    let cfg: Config = iot_config::load(&paths).context("load config")?;

    let result = iot_gateway::run(cfg).await;
    iot_observability::shutdown();
    result
}

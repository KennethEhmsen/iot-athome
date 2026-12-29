use anyhow::{Context as _, Result};
use iot_observability::Config as ObsConfig;
use iot_plugin_host::Config;

#[tokio::main]
async fn main() -> Result<()> {
    iot_observability::init(&ObsConfig {
        service_name: "iot-plugin-host".into(),
        service_version: env!("CARGO_PKG_VERSION").into(),
        otlp_endpoint: std::env::var("IOT_OTLP_ENDPOINT").ok(),
    })?;

    let paths = iot_config::Paths::default();
    let cfg: Config = iot_config::load(&paths).context("load config")?;

    let result = iot_plugin_host::run(cfg).await;
    iot_observability::shutdown();
    result
}

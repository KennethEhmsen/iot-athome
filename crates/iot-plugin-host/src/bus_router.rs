//! Bus → plugin delivery.
//!
//! The NATS counterpart of [`crate::mqtt::MqttRouter`]: every subject
//! pattern a plugin declares under `capabilities.bus.subscribe` becomes
//! one NATS subscription whose messages land in that plugin's mailbox as
//! [`PluginCommand::OnBusMessage`]. This is how commands (`cmd.<plugin>.>`,
//! ADR-0004) reach the adapters.
//!
//! The manifest is the whole contract: a plugin has no host call to widen
//! its subscriptions, so nothing outside the declared patterns can reach it.
//!
//! Delivery is plain core NATS. A command published while the plugin is
//! down is dropped, not replayed: a light that turns on minutes after the
//! button press is worse than one that didn't react.

use futures::StreamExt as _;
use iot_bus::Bus;
use iot_proto::headers::IOT_TYPE;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::runtime::PluginCommand;

/// Subscribe to every pattern in `patterns` and forward what arrives to
/// `tx`. Dropping the returned set stops the forwarding and unsubscribes.
///
/// A pattern the client refuses is logged and skipped, so the plugin's
/// other subscriptions (and its MQTT side) keep working.
pub async fn forward(
    bus: &Bus,
    plugin_id: &str,
    patterns: &[String],
    tx: &mpsc::Sender<PluginCommand>,
) -> JoinSet<()> {
    let mut tasks = JoinSet::new();
    for pattern in patterns {
        let mut sub = match bus.raw().subscribe(pattern.clone()).await {
            Ok(sub) => sub,
            Err(e) => {
                tracing::error!(plugin = %plugin_id, pattern = %pattern, error = %e, "bus subscribe failed");
                continue;
            }
        };
        tracing::info!(plugin = %plugin_id, pattern = %pattern, "bus subscription active");

        let tx = tx.clone();
        let plugin_id = plugin_id.to_owned();
        tasks.spawn(async move {
            while let Some(msg) = sub.next().await {
                let iot_type = msg
                    .headers
                    .as_ref()
                    .and_then(|h| h.get(IOT_TYPE))
                    .map(ToString::to_string)
                    .unwrap_or_default();
                tracing::debug!(plugin = %plugin_id, subject = %msg.subject, "bus message");
                let cmd = PluginCommand::OnBusMessage {
                    subject: msg.subject.to_string(),
                    iot_type,
                    payload: msg.payload.to_vec(),
                };
                if tx.send(cmd).await.is_err() {
                    break; // Plugin task is gone; the supervisor cleans up.
                }
            }
        });
    }
    tasks
}

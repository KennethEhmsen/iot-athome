//! Matter (CSA) bridge — third WASM plugin (scaffold).
//!
//! Compiles to `wasm32-wasip2`, installs, and logs inbound MQTT
//! messages. The translator is step C in docs/MATTER-PLAN.md.
//!
//! Architecture: per ADR-0014, matterjs-server plus a small WS→MQTT
//! link publish on
//! `matter/nodes/<node_id>/endpoints/<endpoint_id>/clusters/<cluster_id>/<attribute>`.
//! The plugin will translate each to canonical
//! `iot.device.v1.EntityState` and publish on
//! `device.matter.<node_id>-<endpoint_id>.<entity>.state`.
//!
//! All bus + log calls are capability-checked against the manifest's
//! `capabilities.bus.publish` / `capabilities.mqtt.subscribe`
//! allow-lists. Out-of-scope calls return `PluginError { code:
//! "capability.denied", … }` per ADR-0003 — handled as a value, not
//! a trap.

#![forbid(unsafe_code)]

use iot_plugin_sdk_rust::exports::iot::plugin_host::runtime::{Guest, Payload, PluginError};
use iot_plugin_sdk_rust::iot::plugin_host::{log, mqtt};

struct Component;

/// MQTT filter we subscribe to. Must be covered by the manifest's
/// `capabilities.mqtt.subscribe` allow-list or the host rejects it.
///
/// Topic shape from ADR-0014:
/// `matter/nodes/<node_id>/endpoints/<endpoint_id>/clusters/<cluster_id>/<attribute>`
/// has six segments after `matter/nodes/`, one more than this filter, so it
/// matches nothing yet. Fix it here and in the manifest with the translator.
const FILTER: &str = "matter/nodes/+/+/+/+/+";

impl Guest for Component {
    fn init() -> Result<(), PluginError> {
        log::emit(log::Level::Info, "matter-bridge", "init (scaffold)");
        mqtt::subscribe(FILTER)?;
        log::emit(
            log::Level::Info,
            "matter-bridge",
            &format!("subscribed to `{FILTER}`"),
        );
        Ok(())
    }

    /// We're MQTT-driven; no bus subscriptions. A bus `on_message`
    /// arrival would be a host-side bug — log + ignore.
    fn on_message(
        subject: String,
        _iot_type: String,
        _payload: Payload,
    ) -> Result<(), PluginError> {
        log::emit(
            log::Level::Warn,
            "matter-bridge",
            &format!("unexpected bus on_message on subject={subject}"),
        );
        Ok(())
    }

    fn on_mqtt_message(topic: String, payload: Payload) -> Result<(), PluginError> {
        // Scaffold: log only. The translator will route to
        // `translator::parse_topic + translator::cluster_event` and
        // emit one EntityState per recognised cluster type via
        // `state_publisher::publish_all`.
        log::emit(
            log::Level::Debug,
            "matter-bridge",
            &format!(
                "(scaffold) mqtt {topic} ({} bytes), not translated",
                payload.len()
            ),
        );
        Ok(())
    }
}

iot_plugin_sdk_rust::export_plugin!(Component with_types_in iot_plugin_sdk_rust);

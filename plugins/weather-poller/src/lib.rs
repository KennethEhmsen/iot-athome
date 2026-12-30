//! Weather plugin: current weather for one location from Open-Meteo.
//!
//! The manifest's `schedule` makes the host call `on_message` with
//! `TIMER_SUBJECT`. Each tick is one request and one `EntityState` per value
//! on `device.weather.<name>.<entity>.state`. The registry registers the
//! device the first time it sees it.
//!
//! A failed tick returns an error, which the host logs. The next tick tries
//! again.

#![forbid(unsafe_code)]

mod forecast;

use iot_plugin_sdk_rust::exports::iot::plugin_host::runtime::{Guest, Payload, PluginError};
use iot_plugin_sdk_rust::iot::plugin_host::{bus, log, net};
use iot_plugin_sdk_rust::{setting, DEVICE_SCHEMA_VERSION, TIMER_SUBJECT};
use iot_proto_core::iot::device::v1::EntityState;
use iot_proto_core::Ulid;
use prost::Message as _;
use prost_types::value::Kind;

use forecast::Location;

const TARGET: &str = "weather-poller";

struct Component;

fn error(code: &str, message: String) -> PluginError {
    PluginError {
        code: code.to_owned(),
        message,
    }
}

fn poll() -> Result<(), PluginError> {
    let location =
        Location::from_settings(setting).map_err(|e| error("weather.config_invalid", e))?;
    let api_url = setting("api_url").unwrap_or_else(|| forecast::DEFAULT_API_URL.to_owned());
    let response = net::http(&net::HttpRequest {
        method: "GET".to_owned(),
        url: location.url(&api_url),
        headers: vec![("user-agent".to_owned(), "iot-athome-weather".to_owned())],
        body: None,
    })?;
    if response.status != 200 {
        let reason = forecast::error_reason(&response.body).unwrap_or_default();
        return Err(error(
            "weather.http_status",
            format!("status {} {reason}", response.status),
        ));
    }
    let current = forecast::parse(&response.body).map_err(|e| error("weather.bad_response", e))?;

    // Daylight first, so a rule that combines it with another value never sees
    // a new value with old daylight.
    let states: Vec<(&str, Kind)> = current
        .daylight
        .map(|up| ("daylight", Kind::BoolValue(up)))
        .into_iter()
        .chain(
            current
                .values
                .iter()
                .map(|(entity, v)| (*entity, Kind::NumberValue(*v))),
        )
        .collect();
    let count = states.len();
    for (entity, kind) in states {
        let state = EntityState {
            device_id: Some(Ulid {
                value: location.name.clone(),
            }),
            entity_id: Some(Ulid {
                value: format!("{}::{entity}", location.name),
            }),
            value: Some(prost_types::Value { kind: Some(kind) }),
            at: Some(prost_types::Timestamp {
                seconds: current.time,
                nanos: 0,
            }),
            schema_version: DEVICE_SCHEMA_VERSION,
        };
        bus::publish(
            &format!("device.weather.{}.{entity}.state", location.name),
            "iot.device.v1.EntityState",
            &state.encode_to_vec(),
        )?;
    }
    log::emit(
        log::Level::Info,
        TARGET,
        &format!("published {count} values"),
    );
    Ok(())
}

impl Guest for Component {
    fn init() -> Result<(), PluginError> {
        Ok(())
    }

    fn on_message(
        subject: String,
        _iot_type: String,
        _payload: Payload,
    ) -> Result<(), PluginError> {
        if subject == TIMER_SUBJECT {
            poll()?;
        }
        Ok(())
    }

    fn on_mqtt_message(_topic: String, _payload: Payload) -> Result<(), PluginError> {
        Ok(())
    }
}

iot_plugin_sdk_rust::export_plugin!(Component with_types_in iot_plugin_sdk_rust);

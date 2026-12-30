//! `POST /api/v1/devices/{id}/commands` — switch a device on or off, or set
//! a light's brightness or colour.
//!
//! The gateway publishes an `iot.device.v1.Command` and answers `202`. That
//! means "sent", not "done": the device confirms with a new state on
//! `/stream`.

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::Json;
use iot_proto::iot::common::v1::Ulid as PbUlid;
use iot_proto::iot::device::v1::{Command, Device};
use iot_proto::iot::registry::v1::GetDeviceRequest;
use iot_proto::subjects;
use prost::Message as _;
use serde::Deserialize;
use tracing::{info, instrument};

use crate::auth::Claims;
use crate::handlers::{grpc_to_api, internal, ApiError};
use crate::state::AppState;

/// `(integration, entity)` pairs that take commands. The gateway's NATS
/// credentials must allow the same subjects (`SERVICES` in
/// `crates/iot-cli/src/nats.rs`); the broker drops anything else silently.
const COMMANDABLE: &[(&str, &str)] = &[
    ("zigbee2mqtt", "switch"),
    ("zigbee2mqtt", "brightness"),
    ("zigbee2mqtt", "color"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    On,
    Off,
    SetValue,
}

impl Action {
    const fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::SetValue => "set_value",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandRequest {
    pub entity: String,
    pub action: Action,
    /// Only for [`Action::SetValue`]: percent (1-100) for `brightness`,
    /// `{"hue": 0-360, "saturation": 0-100}` for `color`.
    #[serde(default)]
    pub value: Option<Value>,
}

/// The same shapes devices report as state.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Number(f64),
    Color(Color),
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Color {
    hue: f64,
    saturation: f64,
}

type Rejection = (StatusCode, Json<ApiError>);

fn reject(status: StatusCode, code: &str, message: impl Into<String>) -> Rejection {
    (
        status,
        Json(ApiError {
            code: code.into(),
            message: message.into(),
        }),
    )
}

#[instrument(skip(state, claims))]
pub async fn send_command(
    State(state): State<AppState>,
    Path(id): Path<String>,
    claims: Option<Extension<Claims>>,
    Json(body): Json<CommandRequest>,
) -> Result<StatusCode, Rejection> {
    // While disconnected the NATS client queues publishes and sends them on
    // reconnect. A light that switches minutes later is worse than an error.
    let bus = state
        .bus
        .as_ref()
        .filter(|b| b.raw().connection_state() == async_nats::connection::State::Connected)
        .ok_or_else(|| {
            reject(
                StatusCode::SERVICE_UNAVAILABLE,
                "bus.unavailable",
                "not connected to the message bus",
            )
        })?;

    let device = state
        .registry_client
        .clone()
        .get_device(GetDeviceRequest {
            id: Some(PbUlid { value: id }),
        })
        .await
        .map_err(|e| grpc_to_api(&e))?
        .into_inner()
        .device
        .ok_or_else(|| internal("registry returned empty device"))?;

    let subject = command_subject(&device, &body.entity)?;
    let value = command_value(&body)?;
    let issued_by = claims.map(|Extension(c)| c.sub).unwrap_or_default();
    let command = Command {
        device_id: device.id,
        action: body.action.as_str().into(),
        value,
        issued_by: issued_by.clone(),
        at: Some(std::time::SystemTime::now().into()),
        schema_version: iot_core::DEVICE_SCHEMA_VERSION,
        ..Command::default()
    };
    bus.publish_proto(
        &subject,
        "iot.device.v1.Command",
        command.encode_to_vec(),
        None,
    )
    .await
    .map_err(|e| reject(StatusCode::BAD_GATEWAY, "bus.publish_failed", e.to_string()))?;
    info!(subject, action = %body.action.as_str(), issued_by, "command sent");
    Ok(StatusCode::ACCEPTED)
}

/// Adapters address devices by the name the registry stores as `external_id`.
fn command_subject(device: &Device, entity: &str) -> Result<String, Rejection> {
    if !COMMANDABLE.contains(&(device.integration.as_str(), entity)) {
        return Err(reject(
            StatusCode::UNPROCESSABLE_ENTITY,
            "command.unsupported",
            format!("`{entity}` on {} takes no commands", device.integration),
        ));
    }
    let name = device.external_id.to_ascii_lowercase();
    subjects::command(&device.integration, &name, entity).map_err(|e| {
        reject(
            StatusCode::UNPROCESSABLE_ENTITY,
            "command.bad_device_name",
            e.to_string(),
        )
    })
}

/// The command's value, or a rejection if entity, action and value don't fit
/// together.
fn command_value(body: &CommandRequest) -> Result<Option<prost_types::Value>, Rejection> {
    match (body.entity.as_str(), body.action, body.value) {
        ("switch", Action::On | Action::Off, None) => Ok(None),
        ("brightness", Action::SetValue, Some(Value::Number(percent)))
            if (1.0..=100.0).contains(&percent) =>
        {
            Ok(Some(percent.into()))
        }
        ("color", Action::SetValue, Some(Value::Color(Color { hue, saturation })))
            if (0.0..=360.0).contains(&hue) && (0.0..=100.0).contains(&saturation) =>
        {
            let fields = [("hue", hue), ("saturation", saturation)]
                .map(|(name, n)| (name.to_owned(), n.into()));
            Ok(Some(prost_types::Value {
                kind: Some(prost_types::value::Kind::StructValue(prost_types::Struct {
                    fields: fields.into(),
                })),
            }))
        }
        _ => Err(reject(
            StatusCode::UNPROCESSABLE_ENTITY,
            "command.bad_value",
            "switch takes on/off; brightness takes set_value 1-100; color takes set_value \
             with hue 0-360 and saturation 0-100",
        )),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    fn device(integration: &str, external_id: &str) -> Device {
        Device {
            integration: integration.into(),
            external_id: external_id.into(),
            ..Device::default()
        }
    }

    #[test]
    fn subject_uses_the_lowercase_external_id() {
        assert_eq!(
            command_subject(&device("zigbee2mqtt", "Kitchen-Bulb"), "switch").unwrap(),
            "cmd.zigbee2mqtt.kitchen-bulb.switch"
        );
    }

    #[test]
    fn refuses_what_the_broker_would_drop_or_misroute() {
        for (integration, name, entity) in [
            ("sdr433", "door", "switch"),
            ("zigbee2mqtt", "bulb", "temperature"),
            ("zigbee2mqtt", "*", "switch"),
            ("zigbee2mqtt", "a.b", "switch"),
            ("zigbee2mqtt", "", "switch"),
        ] {
            let (status, _) = command_subject(&device(integration, name), entity).unwrap_err();
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{name}.{entity}");
        }
    }

    #[test]
    fn request_accepts_only_known_actions() {
        let parse = serde_json::from_str::<CommandRequest>;
        assert_eq!(
            parse(r#"{"entity":"switch","action":"on"}"#)
                .unwrap()
                .action,
            Action::On
        );
        assert!(parse(r#"{"entity":"switch","action":"explode"}"#).is_err());
    }

    #[test]
    fn value_must_fit_the_entity_and_action() {
        let value = |json: &str| command_value(&serde_json::from_str(json).unwrap());
        assert_eq!(value(r#"{"entity":"switch","action":"on"}"#).unwrap(), None);
        assert_eq!(
            value(r#"{"entity":"brightness","action":"set_value","value":60}"#).unwrap(),
            Some(60.0.into())
        );
        let color =
            value(r#"{"entity":"color","action":"set_value","value":{"hue":120,"saturation":80}}"#)
                .unwrap();
        assert_eq!(
            crate::stream::prost_to_json(color),
            serde_json::json!({"hue": 120.0, "saturation": 80.0})
        );

        for bad in [
            r#"{"entity":"switch","action":"set_value","value":1}"#,
            r#"{"entity":"switch","action":"on","value":1}"#,
            r#"{"entity":"brightness","action":"on"}"#,
            r#"{"entity":"brightness","action":"set_value"}"#,
            r#"{"entity":"brightness","action":"set_value","value":0}"#,
            r#"{"entity":"brightness","action":"set_value","value":101}"#,
            r#"{"entity":"color","action":"set_value","value":60}"#,
            r#"{"entity":"color","action":"set_value","value":{"hue":361,"saturation":80}}"#,
        ] {
            assert!(value(bad).is_err(), "{bad}");
        }
    }
}

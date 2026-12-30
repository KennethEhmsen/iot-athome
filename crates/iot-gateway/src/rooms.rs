//! `/api/v1/rooms`: rooms, which devices are in them, and automatic light.
//!
//! Rooms live in the registry, automatic light in the automation engine.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use iot_proto::iot::automation::v1::{
    DeleteRoomLightRequest, ListRoomLightsRequest, PutRoomLightRequest, RoomLight,
};
use iot_proto::iot::common::v1::Ulid as PbUlid;
use iot_proto::iot::registry::v1::{
    DeleteRoomRequest, ListRoomsRequest, Room, SetDeviceRoomsRequest, UpsertRoomRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::instrument;

use crate::handlers::{grpc_to_api, internal, service_to_api, ApiError, DeleteResponse};
use crate::json::DeviceJson;
use crate::state::AppState;

pub type ApiResult<T> = Result<Json<T>, (StatusCode, Json<ApiError>)>;

#[derive(Debug, Serialize)]
pub struct RoomJson {
    pub id: String,
    pub name: String,
    pub icon: String,
}

impl From<Room> for RoomJson {
    fn from(r: Room) -> Self {
        Self {
            id: r.id,
            name: r.name,
            icon: r.icon,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RoomsResponse {
    pub rooms: Vec<RoomJson>,
}

#[derive(Debug, Deserialize)]
pub struct RoomBody {
    pub name: String,
    #[serde(default)]
    pub icon: String,
}

#[derive(Debug, Deserialize)]
pub struct DeviceRoomsBody {
    pub rooms: Vec<String>,
}

/// Both are `null` for a room without automatic light. `status` is also
/// `null` while it is turned off.
#[derive(Debug, Default, Serialize)]
pub struct LightJson {
    pub config: Value,
    pub status: Value,
}

impl From<RoomLight> for LightJson {
    fn from(l: RoomLight) -> Self {
        let read = |json: &str| serde_json::from_str(json).unwrap_or_default();
        Self {
            config: read(&l.config_json),
            status: read(&l.status_json),
        }
    }
}

pub fn automation_error(status: &tonic::Status) -> (StatusCode, Json<ApiError>) {
    let mut error = service_to_api("automation", status);
    if status.code() == tonic::Code::Unavailable {
        error.0 = StatusCode::SERVICE_UNAVAILABLE;
        error.1.message = "the automation service is not running".into();
    }
    error
}

#[instrument(skip(state))]
pub async fn list(State(state): State<AppState>) -> ApiResult<RoomsResponse> {
    let mut registry = state.registry_client.clone();
    let rooms = registry
        .list_rooms(ListRoomsRequest {})
        .await
        .map_err(|e| grpc_to_api(&e))?
        .into_inner()
        .rooms;
    Ok(Json(RoomsResponse {
        rooms: rooms.into_iter().map(Into::into).collect(),
    }))
}

async fn upsert(state: &AppState, id: String, body: RoomBody) -> ApiResult<RoomJson> {
    let room = Room {
        id,
        name: body.name,
        icon: body.icon,
    };
    let mut registry = state.registry_client.clone();
    registry
        .upsert_room(UpsertRoomRequest { room: Some(room) })
        .await
        .map_err(|e| grpc_to_api(&e))?
        .into_inner()
        .room
        .map(|room| Json(room.into()))
        .ok_or_else(|| internal("registry returned no room"))
}

#[instrument(skip(state))]
pub async fn create(
    State(state): State<AppState>,
    Json(body): Json<RoomBody>,
) -> ApiResult<RoomJson> {
    upsert(&state, String::new(), body).await
}

#[instrument(skip(state))]
pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<RoomBody>,
) -> ApiResult<RoomJson> {
    upsert(&state, id, body).await
}

/// Also ends the room's automatic light. That goes first: the other way
/// round, an error would leave lamps switching for a room nobody can open.
#[instrument(skip(state))]
pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<DeleteResponse> {
    let _ = delete_light(State(state.clone()), Path(id.clone())).await?;
    let mut registry = state.registry_client.clone();
    let deleted = registry
        .delete_room(DeleteRoomRequest { id })
        .await
        .map_err(|e| grpc_to_api(&e))?
        .into_inner()
        .deleted;
    Ok(Json(DeleteResponse { deleted }))
}

#[instrument(skip(state))]
pub async fn set_device_rooms(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<DeviceRoomsBody>,
) -> ApiResult<DeviceJson> {
    let mut registry = state.registry_client.clone();
    registry
        .set_device_rooms(SetDeviceRoomsRequest {
            id: Some(PbUlid { value: id }),
            rooms: body.rooms,
        })
        .await
        .map_err(|e| grpc_to_api(&e))?
        .into_inner()
        .device
        .map(|device| Json(device.into()))
        .ok_or_else(|| internal("registry returned no device"))
}

#[instrument(skip(state))]
pub async fn get_light(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<LightJson> {
    let mut automation = state.automation_client.clone();
    let lights = automation
        .list_room_lights(ListRoomLightsRequest {})
        .await
        .map_err(|e| automation_error(&e))?
        .into_inner()
        .room_lights;
    let light = lights.into_iter().find(|l| l.room == id);
    Ok(Json(light.map(Into::into).unwrap_or_default()))
}

/// The body is the settings, as in the YAML file. The room is the one in the
/// path.
#[instrument(skip(state, config))]
pub async fn put_light(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(mut config): Json<serde_json::Map<String, Value>>,
) -> ApiResult<LightJson> {
    config.insert("room".into(), id.into());
    let mut automation = state.automation_client.clone();
    automation
        .put_room_light(PutRoomLightRequest {
            config_json: Value::Object(config).to_string(),
        })
        .await
        .map_err(|e| automation_error(&e))?
        .into_inner()
        .room_light
        .map(|light| Json(light.into()))
        .ok_or_else(|| internal("automation returned no room light"))
}

#[instrument(skip(state))]
pub async fn delete_light(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<DeleteResponse> {
    let mut automation = state.automation_client.clone();
    let deleted = automation
        .delete_room_light(DeleteRoomLightRequest { room: id })
        .await
        .map_err(|e| automation_error(&e))?
        .into_inner()
        .deleted;
    Ok(Json(DeleteResponse { deleted }))
}

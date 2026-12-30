//! `/api/v1/house` and `/api/v1/scenes`: the house mode, and scenes.
//!
//! Both live in the automation engine. What starts a scene or changes the
//! mode answers with the whole house, so that the panel can show it at once.

use axum::extract::{Path, State};
use axum::{Extension, Json};
use iot_proto::iot::automation::v1::{
    DeleteSceneRequest, GetHouseRequest, House, SaveSceneRequest, Scene, SetHouseModeRequest,
    StartSceneRequest, UndoSceneRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::instrument;

use crate::auth::Claims;
use crate::handlers::{internal, DeleteResponse};
use crate::rooms::{automation_error, ApiResult};
use crate::state::AppState;

pub type User = Option<Extension<Claims>>;

#[derive(Debug, Serialize)]
pub struct SceneJson {
    pub config: Value,
    pub status: Value,
}

impl From<Scene> for SceneJson {
    fn from(s: Scene) -> Self {
        let read = |json: &str| serde_json::from_str(json).unwrap_or_default();
        Self {
            config: read(&s.config_json),
            status: read(&s.status_json),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct HouseJson {
    pub mode: String,
    pub scenes: Vec<SceneJson>,
    /// The id of the scene that can be undone.
    pub undo: Option<String>,
}

fn answer(house: Option<House>) -> ApiResult<HouseJson> {
    let house = house.ok_or_else(|| internal("automation returned no house"))?;
    Ok(Json(HouseJson {
        mode: house.mode,
        scenes: house.scenes.into_iter().map(Into::into).collect(),
        undo: Some(house.undo).filter(|id| !id.is_empty()),
    }))
}

/// Who asked, for the audit log.
pub fn name(user: User) -> String {
    user.map_or_else(|| "panel".into(), |Extension(claims)| claims.sub)
}

#[derive(Debug, Deserialize)]
pub struct ModeBody {
    pub mode: String,
}

/// A scene's settings, as in its YAML file.
#[derive(Debug, Deserialize)]
pub struct SceneBody {
    pub config: serde_json::Map<String, Value>,
    /// Lamps to save as they look now, instead of `config.lights`.
    #[serde(default)]
    pub capture: Vec<String>,
}

#[instrument(skip(state))]
pub async fn get(State(state): State<AppState>) -> ApiResult<HouseJson> {
    let mut automation = state.automation_client.clone();
    let response = automation.get_house(GetHouseRequest {}).await;
    answer(
        response
            .map_err(|e| automation_error(&e))?
            .into_inner()
            .house,
    )
}

#[instrument(skip(state, user))]
pub async fn set_mode(
    State(state): State<AppState>,
    user: User,
    Json(body): Json<ModeBody>,
) -> ApiResult<HouseJson> {
    let request = SetHouseModeRequest {
        mode: body.mode,
        requested_by: name(user),
    };
    let mut automation = state.automation_client.clone();
    let response = automation.set_house_mode(request).await;
    answer(
        response
            .map_err(|e| automation_error(&e))?
            .into_inner()
            .house,
    )
}

#[instrument(skip(state, user))]
pub async fn start_scene(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
) -> ApiResult<HouseJson> {
    let request = StartSceneRequest {
        id,
        requested_by: name(user),
    };
    let mut automation = state.automation_client.clone();
    let response = automation.start_scene(request).await;
    answer(
        response
            .map_err(|e| automation_error(&e))?
            .into_inner()
            .house,
    )
}

#[instrument(skip(state, user))]
pub async fn undo_scene(State(state): State<AppState>, user: User) -> ApiResult<HouseJson> {
    let request = UndoSceneRequest {
        requested_by: name(user),
    };
    let mut automation = state.automation_client.clone();
    let response = automation.undo_scene(request).await;
    answer(
        response
            .map_err(|e| automation_error(&e))?
            .into_inner()
            .house,
    )
}

async fn save(state: &AppState, user: User, id: String, body: SceneBody) -> ApiResult<SceneJson> {
    let mut config = body.config;
    config.insert("id".into(), id.into());
    let request = SaveSceneRequest {
        config_json: Value::Object(config).to_string(),
        capture: body.capture,
        requested_by: name(user),
    };
    let mut automation = state.automation_client.clone();
    automation
        .save_scene(request)
        .await
        .map_err(|e| automation_error(&e))?
        .into_inner()
        .scene
        .map(|scene| Json(scene.into()))
        .ok_or_else(|| internal("automation returned no scene"))
}

#[instrument(skip(state, user, body))]
pub async fn create_scene(
    State(state): State<AppState>,
    user: User,
    Json(body): Json<SceneBody>,
) -> ApiResult<SceneJson> {
    save(&state, user, String::new(), body).await
}

#[instrument(skip(state, user, body))]
pub async fn update_scene(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<SceneBody>,
) -> ApiResult<SceneJson> {
    save(&state, user, id, body).await
}

#[instrument(skip(state, user))]
pub async fn delete_scene(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
) -> ApiResult<DeleteResponse> {
    let request = DeleteSceneRequest {
        id,
        requested_by: name(user),
    };
    let mut automation = state.automation_client.clone();
    let deleted = automation
        .delete_scene(request)
        .await
        .map_err(|e| automation_error(&e))?
        .into_inner()
        .deleted;
    Ok(Json(DeleteResponse { deleted }))
}

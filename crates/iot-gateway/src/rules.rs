//! `/api/v1/rules`: the automation engine's rules.
//!
//! A rule travels as its YAML text or as the same thing in JSON, which the
//! panel's form edits. The engine checks both.

use axum::extract::{Path, State};
use axum::Json;
use iot_proto::iot::automation::v1::{
    DeleteRuleRequest, ListRuleTracesRequest, ListRulesRequest, Rule, RuleSource, SaveRuleRequest,
    SetRuleEnabledRequest, TryRuleRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::instrument;

use crate::handlers::{internal, DeleteResponse};
use crate::house::{name, User};
use crate::rooms::{automation_error, ApiResult};
use crate::state::AppState;

fn read(json: &str) -> Value {
    serde_json::from_str(json).unwrap_or_default()
}

#[derive(Debug, Serialize)]
pub struct RuleJson {
    pub id: String,
    pub yaml: String,
    /// `null` if the file isn't YAML.
    pub config: Value,
    pub version: String,
    /// What is wrong with the file.
    pub error: Option<String>,
    pub status: Value,
}

impl From<Rule> for RuleJson {
    fn from(r: Rule) -> Self {
        Self {
            config: read(&r.config_json),
            status: read(&r.status_json),
            id: r.id,
            yaml: r.yaml,
            version: r.version,
            error: Some(r.error).filter(|e| !e.is_empty()),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RulesResponse {
    pub rules: Vec<RuleJson>,
}

#[derive(Debug, Serialize)]
pub struct SavedRule {
    pub rule: RuleJson,
    pub notes: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct TriedRule {
    pub yaml: String,
    pub config: Value,
    pub result: Value,
    pub notes: Vec<String>,
}

/// A rule in one of its two shapes.
#[derive(Debug, Deserialize)]
pub struct SourceBody {
    #[serde(default)]
    pub yaml: String,
    pub config: Option<serde_json::Map<String, Value>>,
    /// The version that was edited; nothing for a new rule.
    #[serde(default)]
    pub version: String,
}

impl SourceBody {
    fn source(self) -> RuleSource {
        RuleSource {
            yaml: self.yaml,
            config_json: self
                .config
                .map(|c| Value::Object(c).to_string())
                .unwrap_or_default(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct EnabledBody {
    pub enabled: bool,
}

#[instrument(skip(state))]
pub async fn list(State(state): State<AppState>) -> ApiResult<RulesResponse> {
    let mut automation = state.automation_client.clone();
    let rules = automation
        .list_rules(ListRulesRequest {})
        .await
        .map_err(|e| automation_error(&e))?
        .into_inner()
        .rules;
    Ok(Json(RulesResponse {
        rules: rules.into_iter().map(Into::into).collect(),
    }))
}

async fn save(state: &AppState, user: User, id: String, body: SourceBody) -> ApiResult<SavedRule> {
    let request = SaveRuleRequest {
        id,
        version: body.version.clone(),
        source: Some(body.source()),
        requested_by: name(user),
    };
    let mut automation = state.automation_client.clone();
    let saved = automation
        .save_rule(request)
        .await
        .map_err(|e| automation_error(&e))?
        .into_inner();
    let rule = saved
        .rule
        .ok_or_else(|| internal("automation returned no rule"))?;
    Ok(Json(SavedRule {
        rule: rule.into(),
        notes: saved.notes,
    }))
}

#[instrument(skip(state, user, body))]
pub async fn create(
    State(state): State<AppState>,
    user: User,
    Json(body): Json<SourceBody>,
) -> ApiResult<SavedRule> {
    save(&state, user, String::new(), body).await
}

#[instrument(skip(state, user, body))]
pub async fn update(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<SourceBody>,
) -> ApiResult<SavedRule> {
    save(&state, user, id, body).await
}

#[instrument(skip(state, user))]
pub async fn set_enabled(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<EnabledBody>,
) -> ApiResult<RuleJson> {
    let request = SetRuleEnabledRequest {
        id,
        enabled: body.enabled,
        requested_by: name(user),
    };
    let mut automation = state.automation_client.clone();
    automation
        .set_rule_enabled(request)
        .await
        .map_err(|e| automation_error(&e))?
        .into_inner()
        .rule
        .map(|rule| Json(rule.into()))
        .ok_or_else(|| internal("automation returned no rule"))
}

#[instrument(skip(state, user))]
pub async fn delete(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
) -> ApiResult<DeleteResponse> {
    let request = DeleteRuleRequest {
        id,
        requested_by: name(user),
    };
    let mut automation = state.automation_client.clone();
    let deleted = automation
        .delete_rule(request)
        .await
        .map_err(|e| automation_error(&e))?
        .into_inner()
        .deleted;
    Ok(Json(DeleteResponse { deleted }))
}

/// What a rule would do now. Saves and sends nothing.
#[instrument(skip(state, body))]
pub async fn try_out(
    State(state): State<AppState>,
    Json(body): Json<SourceBody>,
) -> ApiResult<TriedRule> {
    let request = TryRuleRequest {
        source: Some(body.source()),
    };
    let mut automation = state.automation_client.clone();
    let tried = automation
        .try_rule(request)
        .await
        .map_err(|e| automation_error(&e))?
        .into_inner();
    Ok(Json(TriedRule {
        config: read(&tried.config_json),
        result: read(&tried.result_json),
        yaml: tried.yaml,
        notes: tried.notes,
    }))
}

#[instrument(skip(state))]
pub async fn traces(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Value> {
    let mut automation = state.automation_client.clone();
    let traces = automation
        .list_rule_traces(ListRuleTracesRequest { id })
        .await
        .map_err(|e| automation_error(&e))?
        .into_inner()
        .traces_json;
    Ok(Json(serde_json::json!({ "traces": read(&traces) })))
}

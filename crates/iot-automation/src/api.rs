//! The gRPC service the gateway talks to.
//!
//! The engine loop owns all state, so [`Api`] only passes requests on to it
//! and waits for the answer.

use iot_proto::iot::automation::v1::automation_service_server::AutomationService;
use iot_proto::iot::automation::v1::{
    DeleteRoomLightRequest, DeleteRoomLightResponse, DeleteRuleRequest, DeleteRuleResponse,
    DeleteSceneRequest, DeleteSceneResponse, GetHouseRequest, GetHouseResponse, House,
    ListRoomLightsRequest, ListRoomLightsResponse, ListRuleTracesRequest, ListRuleTracesResponse,
    ListRulesRequest, ListRulesResponse, PutRoomLightRequest, PutRoomLightResponse, RoomLight,
    Rule as RuleProto, RuleSource, SaveRuleRequest, SaveRuleResponse, SaveSceneRequest,
    SaveSceneResponse, Scene as SceneProto, SetHouseModeRequest, SetHouseModeResponse,
    SetRuleEnabledRequest, SetRuleEnabledResponse, StartSceneRequest, StartSceneResponse,
    TryRuleRequest, TryRuleResponse, UndoSceneRequest, UndoSceneResponse,
};
use tokio::sync::{mpsc, oneshot};
use tonic::{Request, Response, Status};

use crate::dir::valid_id;
use crate::room_light;
use crate::scene::{HouseMode, Scene};
use crate::store::Trace;

type Reply<T> = oneshot::Sender<Result<T, Status>>;

/// Something for the engine to do.
#[derive(Debug)]
pub enum Task {
    ListRoomLights(Reply<Vec<RoomLight>>),
    /// The settings are checked already.
    PutRoomLight(Box<room_light::Config>, Reply<RoomLight>),
    DeleteRoomLight(String, Reply<bool>),
    House(HouseTask, Reply<House>),
    SaveScene(Box<SaveScene>, Reply<SceneProto>),
    /// The id, and who asked.
    DeleteScene(String, String, Reply<bool>),
    Rules(RuleTask),
}

#[derive(Debug)]
pub enum RuleTask {
    List(Reply<Vec<RuleProto>>),
    Save(Box<SaveRule>, Reply<SaveRuleResponse>),
    Enable {
        id: String,
        enabled: bool,
        by: String,
        reply: Reply<RuleProto>,
    },
    /// The id, and who asked.
    Delete(String, String, Reply<bool>),
    Try(Source, Reply<TryRuleResponse>),
    Traces(String, Reply<Vec<Trace>>),
}

/// A rule as someone wrote it. Not checked.
#[derive(Debug)]
pub enum Source {
    Yaml(String),
    /// See [`crate::rule_file`].
    Form(serde_json::Value),
}

#[derive(Debug)]
pub struct SaveRule {
    /// `None` for a new rule.
    pub id: Option<String>,
    pub source: Source,
    /// The version that was edited.
    pub version: String,
    pub by: String,
}

/// A long rule is 2 KB.
const MAX_RULE_BYTES: usize = 64 * 1024;

fn read_source(source: Option<RuleSource>) -> Result<Source, Status> {
    let RuleSource { yaml, config_json } = source.unwrap_or_default();
    if yaml.len().max(config_json.len()) > MAX_RULE_BYTES {
        return Err(Status::invalid_argument("the rule is too long"));
    }
    if config_json.is_empty() {
        return Ok(Source::Yaml(yaml));
    }
    serde_json::from_str(&config_json)
        .map(|fields: serde_json::Map<_, _>| Source::Form(fields.into()))
        .map_err(|e| Status::invalid_argument(e.to_string()))
}

/// These all answer with how the house is afterwards.
#[derive(Debug)]
pub enum HouseTask {
    Look,
    SetMode { mode: HouseMode, by: String },
    Start { scene: String, by: String },
    Undo { by: String },
}

#[derive(Debug)]
pub struct SaveScene {
    /// Not checked. Without an id, it is a new one.
    pub scene: Scene,
    /// Lamps to save as they look now, instead of the scene's own.
    pub capture: Vec<String>,
    pub by: String,
}

#[derive(Debug)]
pub struct Api {
    engine: mpsc::Sender<Task>,
}

impl Api {
    /// The service, and what [`crate::engine::Engine::with_api`] takes.
    #[must_use]
    pub fn new() -> (Self, mpsc::Receiver<Task>) {
        let (engine, tasks) = mpsc::channel(16);
        (Self { engine }, tasks)
    }

    async fn ask<T: Send>(&self, task: impl FnOnce(Reply<T>) -> Task + Send) -> Result<T, Status> {
        let gone = |()| Status::unavailable("the automation engine is stopping");
        let (reply, answer) = oneshot::channel();
        self.engine.send(task(reply)).await.map_err(|_| gone(()))?;
        answer.await.map_err(|_| gone(()))?
    }

    async fn house(&self, task: HouseTask) -> Result<House, Status> {
        self.ask(|reply| Task::House(task, reply)).await
    }
}

#[tonic::async_trait]
impl AutomationService for Api {
    async fn list_room_lights(
        &self,
        _request: Request<ListRoomLightsRequest>,
    ) -> Result<Response<ListRoomLightsResponse>, Status> {
        let room_lights = self.ask(Task::ListRoomLights).await?;
        Ok(Response::new(ListRoomLightsResponse { room_lights }))
    }

    async fn put_room_light(
        &self,
        request: Request<PutRoomLightRequest>,
    ) -> Result<Response<PutRoomLightResponse>, Status> {
        let config: room_light::Config = serde_json::from_str(&request.into_inner().config_json)
            .map_err(|e| Status::invalid_argument(e.to_string()))?;
        config.check().map_err(Status::invalid_argument)?;
        let room_light = self
            .ask(|reply| Task::PutRoomLight(Box::new(config), reply))
            .await?;
        Ok(Response::new(PutRoomLightResponse {
            room_light: Some(room_light),
        }))
    }

    async fn delete_room_light(
        &self,
        request: Request<DeleteRoomLightRequest>,
    ) -> Result<Response<DeleteRoomLightResponse>, Status> {
        let room = request.into_inner().room;
        // It names a file.
        if !valid_id(&room) {
            return Err(Status::invalid_argument("not a room id"));
        }
        let deleted = self.ask(|reply| Task::DeleteRoomLight(room, reply)).await?;
        Ok(Response::new(DeleteRoomLightResponse { deleted }))
    }

    async fn get_house(
        &self,
        _request: Request<GetHouseRequest>,
    ) -> Result<Response<GetHouseResponse>, Status> {
        let house = Some(self.house(HouseTask::Look).await?);
        Ok(Response::new(GetHouseResponse { house }))
    }

    async fn set_house_mode(
        &self,
        request: Request<SetHouseModeRequest>,
    ) -> Result<Response<SetHouseModeResponse>, Status> {
        let SetHouseModeRequest { mode, requested_by } = request.into_inner();
        let mode = mode.parse().map_err(Status::invalid_argument)?;
        let by = requested_by;
        let house = Some(self.house(HouseTask::SetMode { mode, by }).await?);
        Ok(Response::new(SetHouseModeResponse { house }))
    }

    async fn start_scene(
        &self,
        request: Request<StartSceneRequest>,
    ) -> Result<Response<StartSceneResponse>, Status> {
        let StartSceneRequest { id, requested_by } = request.into_inner();
        let task = HouseTask::Start {
            scene: id,
            by: requested_by,
        };
        let house = Some(self.house(task).await?);
        Ok(Response::new(StartSceneResponse { house }))
    }

    async fn undo_scene(
        &self,
        request: Request<UndoSceneRequest>,
    ) -> Result<Response<UndoSceneResponse>, Status> {
        let by = request.into_inner().requested_by;
        let house = Some(self.house(HouseTask::Undo { by }).await?);
        Ok(Response::new(UndoSceneResponse { house }))
    }

    async fn save_scene(
        &self,
        request: Request<SaveSceneRequest>,
    ) -> Result<Response<SaveSceneResponse>, Status> {
        let request = request.into_inner();
        let save = SaveScene {
            scene: serde_json::from_str(&request.config_json)
                .map_err(|e| Status::invalid_argument(e.to_string()))?,
            capture: request.capture,
            by: request.requested_by,
        };
        let scene = self
            .ask(|reply| Task::SaveScene(Box::new(save), reply))
            .await?;
        Ok(Response::new(SaveSceneResponse { scene: Some(scene) }))
    }

    async fn delete_scene(
        &self,
        request: Request<DeleteSceneRequest>,
    ) -> Result<Response<DeleteSceneResponse>, Status> {
        let DeleteSceneRequest { id, requested_by } = request.into_inner();
        // It names a file.
        if !valid_id(&id) {
            return Err(Status::invalid_argument("not a scene id"));
        }
        let deleted = self
            .ask(|reply| Task::DeleteScene(id, requested_by, reply))
            .await?;
        Ok(Response::new(DeleteSceneResponse { deleted }))
    }

    async fn list_rules(
        &self,
        _request: Request<ListRulesRequest>,
    ) -> Result<Response<ListRulesResponse>, Status> {
        let rules = self.ask(|reply| Task::Rules(RuleTask::List(reply))).await?;
        Ok(Response::new(ListRulesResponse { rules }))
    }

    async fn save_rule(
        &self,
        request: Request<SaveRuleRequest>,
    ) -> Result<Response<SaveRuleResponse>, Status> {
        let request = request.into_inner();
        let save = SaveRule {
            id: Some(request.id).filter(|id| !id.is_empty()),
            source: read_source(request.source)?,
            version: request.version,
            by: request.requested_by,
        };
        self.ask(|reply| Task::Rules(RuleTask::Save(Box::new(save), reply)))
            .await
            .map(Response::new)
    }

    async fn set_rule_enabled(
        &self,
        request: Request<SetRuleEnabledRequest>,
    ) -> Result<Response<SetRuleEnabledResponse>, Status> {
        let request = request.into_inner();
        let task = |reply| {
            Task::Rules(RuleTask::Enable {
                id: request.id,
                enabled: request.enabled,
                by: request.requested_by,
                reply,
            })
        };
        let rule = Some(self.ask(task).await?);
        Ok(Response::new(SetRuleEnabledResponse { rule }))
    }

    async fn delete_rule(
        &self,
        request: Request<DeleteRuleRequest>,
    ) -> Result<Response<DeleteRuleResponse>, Status> {
        let DeleteRuleRequest { id, requested_by } = request.into_inner();
        let deleted = self
            .ask(|reply| Task::Rules(RuleTask::Delete(id, requested_by, reply)))
            .await?;
        Ok(Response::new(DeleteRuleResponse { deleted }))
    }

    async fn try_rule(
        &self,
        request: Request<TryRuleRequest>,
    ) -> Result<Response<TryRuleResponse>, Status> {
        let source = read_source(request.into_inner().source)?;
        self.ask(|reply| Task::Rules(RuleTask::Try(source, reply)))
            .await
            .map(Response::new)
    }

    async fn list_rule_traces(
        &self,
        request: Request<ListRuleTracesRequest>,
    ) -> Result<Response<ListRuleTracesResponse>, Status> {
        let id = request.into_inner().id;
        let traces = self
            .ask(|reply| Task::Rules(RuleTask::Traces(id, reply)))
            .await?;
        Ok(Response::new(ListRuleTracesResponse {
            traces_json: serde_json::json!(traces).to_string(),
        }))
    }
}

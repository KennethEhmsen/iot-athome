//! The gRPC service the gateway talks to.
//!
//! The engine loop owns all state, so [`Api`] only passes requests on to it
//! and waits for the answer.

use iot_proto::iot::automation::v1::automation_service_server::AutomationService;
use iot_proto::iot::automation::v1::{
    DeleteRoomLightRequest, DeleteRoomLightResponse, DeleteSceneRequest, DeleteSceneResponse,
    GetHouseRequest, GetHouseResponse, House, ListRoomLightsRequest, ListRoomLightsResponse,
    PutRoomLightRequest, PutRoomLightResponse, RoomLight, SaveSceneRequest, SaveSceneResponse,
    Scene as SceneProto, SetHouseModeRequest, SetHouseModeResponse, StartSceneRequest,
    StartSceneResponse, UndoSceneRequest, UndoSceneResponse,
};
use tokio::sync::{mpsc, oneshot};
use tonic::{Request, Response, Status};

use crate::dir::valid_id;
use crate::room_light;
use crate::scene::{HouseMode, Scene};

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
}

//! The gRPC service the gateway talks to.
//!
//! The engine loop owns all state, so [`Api`] only passes requests on to it
//! and waits for the answer.

use iot_proto::iot::automation::v1::automation_service_server::AutomationService;
use iot_proto::iot::automation::v1::{
    DeleteRoomLightRequest, DeleteRoomLightResponse, ListRoomLightsRequest, ListRoomLightsResponse,
    PutRoomLightRequest, PutRoomLightResponse, RoomLight,
};
use tokio::sync::{mpsc, oneshot};
use tonic::{Request, Response, Status};

use crate::room_light::{self, valid_room_id};

type Reply<T> = oneshot::Sender<Result<T, Status>>;

/// Something for the engine to do.
#[derive(Debug)]
pub enum Task {
    ListRoomLights(Reply<Vec<RoomLight>>),
    /// The settings are checked already.
    PutRoomLight(Box<room_light::Config>, Reply<RoomLight>),
    DeleteRoomLight(String, Reply<bool>),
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
        if !valid_room_id(&room) {
            return Err(Status::invalid_argument("not a room id"));
        }
        let deleted = self.ask(|reply| Task::DeleteRoomLight(room, reply)).await?;
        Ok(Response::new(DeleteRoomLightResponse { deleted }))
    }
}

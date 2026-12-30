//! `iot.registry.v1.RegistryService` gRPC implementation.
//!
//! Each mutating call:
//!   1. Persists to sqlx
//!   2. Appends a hash-chained audit entry
//!   3. Publishes a `device.<plugin>.<id>.state` notification on the bus
//!      (if a bus is configured)

use std::pin::Pin;
use std::sync::Arc;

use futures::Stream;
use iot_audit::AuditLog;
use iot_bus::Bus;
use iot_proto::iot::registry::v1::registry_service_server::RegistryService;
use iot_proto::iot::registry::v1::{
    DeleteDeviceRequest, DeleteDeviceResponse, DeleteRoomRequest, DeleteRoomResponse,
    GetDeviceRequest, GetDeviceResponse, ListDevicesRequest, ListDevicesResponse, ListRoomsRequest,
    ListRoomsResponse, SetDeviceRoomsRequest, SetDeviceRoomsResponse, UpsertDeviceRequest,
    UpsertDeviceResponse, UpsertRoomRequest, UpsertRoomResponse,
};
use prost::Message as _;
use sqlx::SqlitePool;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Request, Response, Status};
use tracing::{error, info, instrument};

use crate::repo::{DeviceRepo, RepoError};

/// Pull a `TraceContext` out of the inbound gRPC request's metadata,
/// taking `child_of(...)` on a parsed upstream, or minting a fresh
/// root when nothing's there. Symmetric to the gateway's inbound
/// HTTP middleware + the bus subscriber helper.
fn extract_ctx(
    meta: &tonic::metadata::MetadataMap,
) -> iot_observability::traceparent::TraceContext {
    meta.get("traceparent")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| iot_observability::traceparent::TraceContext::parse(s).ok())
        .map_or_else(
            iot_observability::traceparent::TraceContext::new_root,
            |p| p.child_of(),
        )
}

#[derive(Debug)]
pub struct RegistrySvc {
    repo: DeviceRepo,
    audit: Arc<AuditLog>,
    bus: Option<Bus>,
}

impl RegistrySvc {
    pub fn new(pool: SqlitePool, audit: AuditLog, bus: Option<Bus>) -> Self {
        Self {
            repo: DeviceRepo::new(pool),
            audit: Arc::new(audit),
            bus,
        }
    }

    async fn audit_write(&self, kind: &'static str, payload: serde_json::Value) {
        if let Err(e) = self.audit.append(kind, payload).await {
            error!(error = %e, "audit append failed");
        }
    }

    async fn bus_publish_state(&self, device: &iot_proto::Device) {
        let Some(bus) = &self.bus else { return };
        let Some(id) = device.id.as_ref().map(|u| u.value.as_str()) else {
            return;
        };
        let subject = match device_subject(&device.integration, id) {
            Ok(s) => s,
            Err(e) => {
                error!(error = %e, "bad device subject");
                return;
            }
        };
        let bytes = device.encode_to_vec();
        if let Err(e) = bus
            .publish_proto(&subject, "iot.device.v1.Device", bytes, None)
            .await
        {
            error!(error = %e, subject, "bus publish failed");
        }
    }
}

/// Where a changed device is announced; open panels then read it again.
fn device_subject(
    integration: &str,
    id: &str,
) -> Result<String, iot_proto::subjects::SubjectError> {
    // Ids are uppercase, subjects lowercase.
    iot_proto::subjects::device_state(integration, &id.to_lowercase(), "_device")
}

#[tonic::async_trait]
impl RegistryService for RegistrySvc {
    type ListDevicesStream =
        Pin<Box<dyn Stream<Item = Result<ListDevicesResponse, Status>> + Send + 'static>>;

    #[instrument(skip(self, request))]
    async fn upsert_device(
        &self,
        request: Request<UpsertDeviceRequest>,
    ) -> Result<Response<UpsertDeviceResponse>, Status> {
        let ctx = extract_ctx(request.metadata());
        iot_observability::traceparent::with_context(ctx, async move {
            let req = request.into_inner();
            let device = req
                .device
                .ok_or_else(|| Status::invalid_argument("device is required"))?;
            let created_before = device.id.as_ref().is_none_or(|u| u.value.is_empty());

            let stored = self.repo.upsert(device).await.map_err(map_repo_err)?;

            let id = stored
                .id
                .as_ref()
                .map(|u| u.value.clone())
                .unwrap_or_default();
            self.audit_write(
                if created_before {
                    "device.created"
                } else {
                    "device.updated"
                },
                serde_json::json!({
                    "id": id,
                    "integration": stored.integration,
                    "external_id": stored.external_id,
                }),
            )
            .await;

            self.bus_publish_state(&stored).await;

            info!(device.id = %id, "upsert_device ok");
            Ok(Response::new(UpsertDeviceResponse {
                device: Some(stored),
                created: created_before,
            }))
        })
        .await
    }

    #[instrument(skip(self, request))]
    async fn get_device(
        &self,
        request: Request<GetDeviceRequest>,
    ) -> Result<Response<GetDeviceResponse>, Status> {
        let ctx = extract_ctx(request.metadata());
        iot_observability::traceparent::with_context(ctx, async move {
            let id = request
                .into_inner()
                .id
                .ok_or_else(|| Status::invalid_argument("id is required"))?
                .value;
            let d = self.repo.get(&id).await.map_err(map_repo_err)?;
            Ok(Response::new(GetDeviceResponse { device: Some(d) }))
        })
        .await
    }

    #[instrument(skip(self, request))]
    async fn list_devices(
        &self,
        request: Request<ListDevicesRequest>,
    ) -> Result<Response<Self::ListDevicesStream>, Status> {
        let ctx = extract_ctx(request.metadata());
        iot_observability::traceparent::with_context(ctx, async move {
            let req = request.into_inner();
            let integ = if req.integration.is_empty() {
                None
            } else {
                Some(req.integration)
            };
            let room = if req.room.is_empty() {
                None
            } else {
                Some(req.room)
            };
            let devices = self
                .repo
                .list(integ.as_deref(), room.as_deref())
                .await
                .map_err(map_repo_err)?;

            let (tx, rx) = mpsc::channel::<Result<ListDevicesResponse, Status>>(16);
            // The spawned pump outlives the with_context scope, so
            // each send doesn't inherit the trace id. For M4 that's
            // a deliberate simplification — streaming listings are
            // bulk reads, not a cross-service-trace concern.
            tokio::spawn(async move {
                for d in devices {
                    if tx
                        .send(Ok(ListDevicesResponse { device: Some(d) }))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            });

            let stream = ReceiverStream::new(rx);
            Ok(Response::new(Box::pin(stream) as Self::ListDevicesStream))
        })
        .await
    }

    #[instrument(skip(self, request))]
    async fn delete_device(
        &self,
        request: Request<DeleteDeviceRequest>,
    ) -> Result<Response<DeleteDeviceResponse>, Status> {
        let ctx = extract_ctx(request.metadata());
        iot_observability::traceparent::with_context(ctx, async move {
            let id = request
                .into_inner()
                .id
                .ok_or_else(|| Status::invalid_argument("id is required"))?
                .value;
            let deleted = self.repo.delete(&id).await.map_err(map_repo_err)?;
            if deleted {
                self.audit_write("device.deleted", serde_json::json!({ "id": id }))
                    .await;
            }
            Ok(Response::new(DeleteDeviceResponse { deleted }))
        })
        .await
    }

    #[instrument(skip(self, request))]
    async fn set_device_rooms(
        &self,
        request: Request<SetDeviceRoomsRequest>,
    ) -> Result<Response<SetDeviceRoomsResponse>, Status> {
        let ctx = extract_ctx(request.metadata());
        iot_observability::traceparent::with_context(ctx, async move {
            let SetDeviceRoomsRequest { id, rooms } = request.into_inner();
            let id = id
                .ok_or_else(|| Status::invalid_argument("id is required"))?
                .value;
            let device = self
                .repo
                .set_device_rooms(&id, &rooms)
                .await
                .map_err(map_repo_err)?;
            self.audit_write(
                "device.rooms_set",
                serde_json::json!({ "id": id, "rooms": rooms }),
            )
            .await;
            // Tells open panels to read the device again.
            self.bus_publish_state(&device).await;
            Ok(Response::new(SetDeviceRoomsResponse {
                device: Some(device),
            }))
        })
        .await
    }

    #[instrument(skip(self, _request))]
    async fn list_rooms(
        &self,
        _request: Request<ListRoomsRequest>,
    ) -> Result<Response<ListRoomsResponse>, Status> {
        let rooms = self.repo.list_rooms().await.map_err(map_repo_err)?;
        Ok(Response::new(ListRoomsResponse { rooms }))
    }

    #[instrument(skip(self, request))]
    async fn upsert_room(
        &self,
        request: Request<UpsertRoomRequest>,
    ) -> Result<Response<UpsertRoomResponse>, Status> {
        let room = request
            .into_inner()
            .room
            .ok_or_else(|| Status::invalid_argument("room is required"))?;
        let kind = if room.id.is_empty() {
            "room.created"
        } else {
            "room.updated"
        };
        let room = self.repo.upsert_room(room).await.map_err(map_repo_err)?;
        self.audit_write(
            kind,
            serde_json::json!({ "id": room.id, "name": room.name, "icon": room.icon }),
        )
        .await;
        Ok(Response::new(UpsertRoomResponse { room: Some(room) }))
    }

    #[instrument(skip(self, request))]
    async fn delete_room(
        &self,
        request: Request<DeleteRoomRequest>,
    ) -> Result<Response<DeleteRoomResponse>, Status> {
        let id = request.into_inner().id;
        let deleted = self.repo.delete_room(&id).await.map_err(map_repo_err)?;
        if deleted {
            self.audit_write("room.deleted", serde_json::json!({ "id": id }))
                .await;
        }
        Ok(Response::new(DeleteRoomResponse { deleted }))
    }
}

fn map_repo_err(e: RepoError) -> Status {
    match e {
        RepoError::NotFound(_) => Status::not_found(e.to_string()),
        RepoError::Invalid(why) => Status::invalid_argument(why),
        RepoError::Sqlx(err) => Status::internal(format!("storage: {err}")),
        RepoError::Json(err) => Status::internal(format!("serde: {err}")),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    #[test]
    fn a_changed_device_is_announced_under_its_id() {
        let id = iot_core::DeviceId::new().to_string();
        let subject = super::device_subject("zigbee2mqtt", &id).unwrap();
        assert_eq!(
            subject,
            format!("device.zigbee2mqtt.{}._device.state", id.to_lowercase())
        );
    }
}

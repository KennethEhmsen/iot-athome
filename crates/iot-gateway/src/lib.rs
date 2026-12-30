//! HTTP + WebSocket gateway.
//!
//! Behind Envoy. Speaks REST on `/api/v1/*`, WS on `/stream`, health on
//! `/healthz`. Forwards REST to the registry via gRPC; `/stream` bridges
//! selected NATS subjects out to browser clients as JSON.
//!
//! `/api/v1/*` and `/stream` need a login (OIDC bearer token, ADR-0017)
//! unless the config says `allow_anonymous`.

#![forbid(unsafe_code)]

pub mod auth;
pub mod commands;
mod crypto;
pub mod handlers;
pub mod house;
pub mod json;
pub mod rooms;
pub mod rules;
pub mod state;
pub mod stream;
pub mod tracing_mw;

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{bail, Context as _, Result};
use axum::middleware;
use axum::routing::{delete, get, post, put};
use axum::Router;
use iot_proto::iot::automation::v1::automation_service_client::AutomationServiceClient;
use iot_proto::iot::registry::v1::registry_service_client::RegistryServiceClient;
use serde::Deserialize;
use tokio::net::TcpListener;
use tonic::transport::Endpoint;
use tracing::info;

use crate::auth::{OidcConfig, Verifier};
use crate::tracing_mw::traceparent_mw;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,

    /// Where to reach `iot-registry` over gRPC. Plaintext localhost by
    /// default; mTLS story lands with Envoy wiring.
    #[serde(default = "default_registry_url")]
    pub registry_url: String,

    /// Where to reach `iot-automation` over gRPC. Everything but automatic
    /// light works without it.
    #[serde(default = "default_automation_url")]
    pub automation_url: String,

    /// Optional NATS connection for the `/stream` endpoint.
    #[serde(default)]
    pub bus: Option<iot_bus::Config>,

    /// OIDC bearer-token verification: every `/api/v1/*` and `/stream`
    /// request must carry a valid RS256 JWT from `issuer_url`. Required
    /// unless `allow_anonymous` is set.
    #[serde(default)]
    pub oidc: Option<OidcConfig>,

    /// Run without login when `oidc` is absent. Anyone who can reach the
    /// gateway can then read and switch every device.
    #[serde(default)]
    pub allow_anonymous: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: default_listen(),
            registry_url: default_registry_url(),
            automation_url: default_automation_url(),
            bus: None,
            oidc: None,
            allow_anonymous: false,
        }
    }
}

fn default_listen() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 8081))
}

fn default_registry_url() -> String {
    "http://127.0.0.1:50051".into()
}

fn default_automation_url() -> String {
    "http://127.0.0.1:50052".into()
}

/// The login check the config asks for. `None` only when the config says that
/// anonymous access is fine.
fn verifier(cfg: &Config) -> Result<Option<Verifier>> {
    match &cfg.oidc {
        Some(o) => {
            info!(issuer = %o.issuer_url, aud = %o.audience, "login required");
            Ok(Some(Verifier::new(o.clone())))
        }
        None if cfg.allow_anonymous => {
            tracing::warn!("allow_anonymous is set: no login, anyone can control devices");
            Ok(None)
        }
        None => bail!(
            "no login configured: set oidc.issuer_url and oidc.audience \
             (IOT_OIDC__ISSUER_URL, IOT_OIDC__AUDIENCE), or allow_anonymous = true \
             (IOT_ALLOW_ANONYMOUS=true) to run without one"
        ),
    }
}

pub async fn run(cfg: Config) -> Result<()> {
    info!(listen = %cfg.listen, registry = %cfg.registry_url, "iot-gateway starting");

    let verifier = verifier(&cfg)?;

    let channel = Endpoint::from_shared(cfg.registry_url.clone())
        .context("invalid registry URL")?
        .timeout(Duration::from_secs(10))
        .connect()
        .await
        .with_context(|| format!("connect to registry at {}", cfg.registry_url))?;

    // `with_interceptor` stamps the task-local TraceContext onto the
    // outbound gRPC metadata; the gateway's `traceparent_mw`
    // populates that task-local on every inbound request, so the
    // registry sees the same trace id (M3 post-v0.3.0 follow-up).
    let registry_client: state::RegistryClient = RegistryServiceClient::with_interceptor(
        channel,
        state::inject_traceparent as state::TraceparentInterceptor,
    );

    let automation = Endpoint::from_shared(cfg.automation_url.clone())
        .context("invalid automation URL")?
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(10))
        .connect_lazy();
    let automation_client: state::AutomationClient = AutomationServiceClient::with_interceptor(
        automation,
        state::inject_traceparent as state::TraceparentInterceptor,
    );

    let bus = if let Some(bus_cfg) = cfg.bus {
        match iot_bus::Bus::connect(bus_cfg).await {
            Ok(b) => {
                info!("connected to bus");
                Some(b)
            }
            Err(e) => {
                tracing::warn!(error = %e, "bus connect failed — /stream will return an error");
                None
            }
        }
    } else {
        None
    };

    // M5a W4.1: optional long-term history. Reads IOT_TIMESCALE_URL
    // exactly the same way the registry's bus_watcher does, so an
    // operator either gets history end-to-end (write side from the
    // registry, read side from this gateway endpoint) or not at all.
    let history = match iot_history::from_env().await {
        Ok(Some(h)) => {
            info!("history backend connected (read path)");
            Some(h)
        }
        Ok(None) => {
            info!("no IOT_TIMESCALE_URL — /devices/{{id}}/history will 503");
            None
        }
        Err(e) => {
            tracing::warn!(
                error = %format!("{e:#}"),
                "IOT_TIMESCALE_URL set but read-side history connect failed — \
                 the endpoint will 502 until the backend is reachable"
            );
            None
        }
    };

    let state = state::AppState {
        registry_client,
        automation_client,
        bus,
        verifier,
        history,
    };

    let app = router(state);

    let listener = TcpListener::bind(cfg.listen).await?;
    info!("listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

/// Every route the gateway serves.
pub fn router(state: state::AppState) -> Router {
    // REST routes under /api/v1 are gated by Bearer header. Middleware is
    // a no-op when state.verifier is None (allow_anonymous).
    //
    // What changes how the house works. Everyone who has signed in may use it
    // and look at it, but only administrators may change it.
    let admin = Router::new()
        .route("/api/v1/devices", post(handlers::upsert_device))
        .route("/api/v1/devices/{id}", delete(handlers::delete_device))
        .route("/api/v1/devices/{id}/rooms", put(rooms::set_device_rooms))
        .route("/api/v1/rooms", post(rooms::create))
        .route(
            "/api/v1/rooms/{id}",
            put(rooms::update).delete(rooms::delete),
        )
        .route(
            "/api/v1/rooms/{id}/light",
            put(rooms::put_light).delete(rooms::delete_light),
        )
        .route("/api/v1/scenes", post(house::create_scene))
        .route(
            "/api/v1/scenes/{id}",
            put(house::update_scene).delete(house::delete_scene),
        )
        .route("/api/v1/rules", post(rules::create))
        .route(
            "/api/v1/rules/{id}",
            put(rules::update).delete(rules::delete),
        )
        .route("/api/v1/rules/{id}/enabled", put(rules::set_enabled))
        // Not under `rules/`, where it could be a rule's id.
        .route("/api/v1/rule-test", post(rules::try_out))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::admin_middleware,
        ));
    let rest = Router::new()
        .route("/api/v1/me", get(handlers::me))
        .route("/api/v1/version", get(handlers::version))
        .route("/api/v1/devices", get(handlers::list_devices))
        .route("/api/v1/devices/{id}", get(handlers::get_device))
        .route(
            "/api/v1/devices/{id}/commands",
            post(commands::send_command),
        )
        .route("/api/v1/rooms", get(rooms::list))
        .route("/api/v1/rooms/{id}/light", get(rooms::get_light))
        .route("/api/v1/house", get(house::get))
        .route("/api/v1/house/mode", put(house::set_mode))
        .route("/api/v1/house/undo", post(house::undo_scene))
        .route("/api/v1/scenes/{id}/start", post(house::start_scene))
        .route("/api/v1/rules", get(rules::list))
        .route("/api/v1/rules/{id}/traces", get(rules::traces))
        // M5a W4.1: optional long-term history. Returns 503 with
        // code `history.disabled` when the host wasn't started with
        // IOT_TIMESCALE_URL (no surprise empty 200s).
        .route(
            "/api/v1/devices/{id}/history",
            get(handlers::get_device_history),
        )
        .merge(admin)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::bearer_middleware,
        ));

    Router::new()
        .route("/healthz", get(handlers::health))
        // RFC 9116 vulnerability-disclosure pointer (M6 W0 prep).
        // No auth, no CORS — security.txt is conventionally
        // served as plain text from the well-known URI on every
        // public-facing host. The panel ships the same file as a
        // static asset for prod-Envoy deployments; the gateway
        // route is the dev / direct-hub fallback so an external
        // researcher pointing a tool at the host always finds a
        // disclosure path.
        .route(
            "/.well-known/security.txt",
            get(handlers::well_known_security_txt),
        )
        // `/stream` self-authenticates via ?token= (WS handshakes can't set
        // Authorization headers on the browser side).
        .route("/stream", get(stream::stream_handler))
        .merge(rest)
        // Applied to every route — extracts inbound W3C traceparent
        // (or mints a fresh root) and scopes the handler in a
        // TraceContext so bus publishes from the handler inherit it.
        .layer(middleware::from_fn(traceparent_mw))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn no_login_config_is_refused_unless_anonymous_is_explicit() {
        assert!(verifier(&Config::default()).is_err());

        let anonymous = Config {
            allow_anonymous: true,
            ..Config::default()
        };
        assert!(verifier(&anonymous).unwrap().is_none());

        // With both, the login wins.
        let both = Config {
            oidc: Some(OidcConfig {
                issuer_url: "http://idp".into(),
                public_issuer_url: None,
                audience: "iot-gateway".into(),
                jwks_cache_secs: 300,
            }),
            ..anonymous
        };
        assert!(verifier(&both).unwrap().is_some());
    }
}

//! The gateway against a stand-in OIDC issuer: which tokens open which doors.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use axum::routing::get;
use axum::{Json, Router};
use base64::prelude::*;
use iot_gateway::auth::{OidcConfig, Verifier};
use iot_gateway::state::{inject_traceparent, AppState, TraceparentInterceptor};
use iot_proto::iot::automation::v1::automation_service_client::AutomationServiceClient;
use iot_proto::iot::registry::v1::registry_service_client::RegistryServiceClient;
use reqwest::StatusCode;
use ring::rand::SystemRandom;
use ring::signature::{KeyPair as _, RsaKeyPair, RsaPublicKeyComponents, RSA_PKCS1_SHA256};
use serde_json::{json, Value};
use tonic::transport::Endpoint;

/// Made for this test; opens nothing.
const TEST_KEY_PKCS8: &str = "\
    MIIEvwIBADANBgkqhkiG9w0BAQEFAASCBKkwggSlAgEAAoIBAQC0pwMSF2hA4CJLgUN4HxVhqgRw\
    1BB5M4PScccSf0dJnnOSK4WWwkCNE/gtIGrSe6+n+JJI8WBkJfdBEaCzsz8N7m604+NU/t0BgQAo\
    C8r7sXzUfsJSXkM0tit0Wlx7+hzrcNdnxAld3s3mbPyo73iB+jkIbt1VSlTegkXltHFhfYZAK8WJ\
    7dLcpnvPhSkQX1zFo7WxnoxCLA/DCbgOG/EDCmY4g+FI5C1izqU4RPBfgZN0pwFdA8tavSGxSSfP\
    3RF+EGG8e3ExNUYcU1A6YmyOp0jfPc16Gbfu8UdI/4OQmQk024+chLIBvUrkbtL2rp7nlh90n+5a\
    LUo48ctl+r5zAgMBAAECggEADW6Tjwn4LEazVhYyNuFnchUK8nwEuODzLrewpmKZ9tKAuQANFT9e\
    lFQanPmu55/fA31lxxBSFfAwDlb/XLfO+uayYDcc2oopUujNYwI0IVBk6IR/nKc566vrLDdhxAK9\
    7rrmUTv6uaTiKKgMMIq+/48Ozt6LYhbo8N29JmNVwM/37Oj9oIE95awBi3eOWU2XEjjbK1oIZdSo\
    ZtC6sMhe3/TKn84JkPkI5i2MOH4AbMp65Gbe/c1GWMk3gq3FkMe74nkj4m1bvokzPJfkTVY04GTT\
    Z4rSMlvuenNNeMR9TuYk4FqHFAM8DYvJ9BX/d8oUyBubvm1OT7GA6fIClyHlJQKBgQDmk4Z0O2Cg\
    STBCmOuA1P6H5ofcPSNV3ULJ3xG/L25ak3K+UojD6DiWZ9vwDvOg8SrQYs7V5Znr9rXYyogA5t7v\
    88zwcjcbaDq/ZnxxIwq4NnhuU2W/B9t/4YIu8YwTageHUqYJcrRzcXxqF+N9sQees5qY2pMzYYXl\
    PmL3oQ3+VQKBgQDIkkkokLXSacDQP1eaQ8UNBmjfh48O2/AQcfMTxInCKfJs5Sq4I8+BRYshEY9B\
    ONyxfmoBzhEWYlgNZGOAj3SQraCzo8abZqs53peG7qci/3TQ8qU5UKgs6Yl46rq3iSD13bjnMg3Q\
    NsrqvCNVvRK/rb/nr85LzgfPaTP9hO2BpwKBgQCprqVCwjOgoVuvluOwoo5RqpgOvrtTRAoTj2J7\
    BMe8RkgpwYk+SpXiMbpMVmR56yCrzBsUk+wLFzrJuHoP19b2VL9br2HYfILHOf+YLsaDvCoyXpNA\
    2uJwoJ7yNvXzj5LMxkjEKTKcxkZduQjEBdRquRerJycup7UmeBvSyiYHJQKBgQDBOSyBh+eh7X9z\
    H5KlauRKyAIAVffbuMZtEVm7kXulMgP6JEwjWVxujTCbiu8XRlBWLhKx6nNLvTJWtH+nOoxxVNOc\
    PAr5as9J0MbplsAtVyySny/NJ4bcvZ9Sfc+jQNggBJo9IFtuW1rhCJ6B2sRVJG3cJeH35WRgzFjp\
    w0WLwQKBgQCumAgk8AwqYVqtqUmaMVz8H8XpsupPZCbW2VUj/b+MUzT2G5q9b5LZLLPCZvHZgzCy\
    3cDr8P1dcXpmaoAAgHxT22a9W0SIDiFW8OgAU7hNGHrqis3JiLkjDBXlPvhny/hU3O8AOEwOkWUi\
    RaW7CSeJe42AnguWIO6s9u7KzUkx5g==";

const AUDIENCE: &str = "iot-gateway";
const PUBLIC_ISSUER: &str = "https://home.example:8443/realms/iotathome";

struct Setup {
    key: RsaKeyPair,
    issuer: String,
    gateway: String,
}

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{addr}")
}

async fn setup() -> Setup {
    let key = RsaKeyPair::from_pkcs8(&BASE64_STANDARD.decode(TEST_KEY_PKCS8).unwrap()).unwrap();
    let public = RsaPublicKeyComponents::<Vec<u8>>::from(key.public_key());
    let part = |bytes: &[u8]| BASE64_URL_SAFE_NO_PAD.encode(bytes);
    let jwks = json!({"keys": [{
        "kty": "RSA", "alg": "RS256", "kid": "k1",
        "n": part(&public.n),
        "e": part(&public.e),
    }]});
    let issuer = serve(Router::new().route(
        "/protocol/openid-connect/certs",
        get(move || async move { Json(jwks) }),
    ))
    .await;

    // No registry runs here, so a request that gets past the login fails later.
    let registry = Endpoint::from_static("http://127.0.0.1:1").connect_lazy();
    let gateway = serve(iot_gateway::router(AppState {
        registry_client: RegistryServiceClient::with_interceptor(
            registry.clone(),
            inject_traceparent as TraceparentInterceptor,
        ),
        automation_client: AutomationServiceClient::with_interceptor(
            registry,
            inject_traceparent as TraceparentInterceptor,
        ),
        bus: None,
        verifier: Some(Verifier::new(OidcConfig {
            issuer_url: issuer.clone(),
            public_issuer_url: Some(PUBLIC_ISSUER.into()),
            audience: AUDIENCE.into(),
            jwks_cache_secs: 300,
        })),
        history: None,
    }))
    .await;
    Setup {
        key,
        issuer,
        gateway,
    }
}

impl Setup {
    fn claims(&self) -> Value {
        json!({
            "sub": "someone",
            "iss": self.issuer,
            "aud": [AUDIENCE, "account"],
            "exp": chrono::Utc::now().timestamp() + 300,
        })
    }

    fn token(&self, claims: &Value) -> String {
        let part = |v: &Value| BASE64_URL_SAFE_NO_PAD.encode(v.to_string());
        let head = part(&json!({"alg": "RS256", "kid": "k1"}));
        let message = format!("{head}.{}", part(claims));
        let mut sig = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                message.as_bytes(),
                &mut sig,
            )
            .unwrap();
        format!("{message}.{}", BASE64_URL_SAFE_NO_PAD.encode(sig))
    }

    /// Status of the device list and of the stream's handshake.
    async fn try_token(&self, token: Option<&str>) -> (StatusCode, StatusCode) {
        let http = reqwest::Client::new();
        let mut rest = http.get(format!("{}/api/v1/devices", self.gateway));
        let mut stream_url = format!("{}/stream", self.gateway);
        if let Some(t) = token {
            rest = rest.bearer_auth(t);
            stream_url = format!("{stream_url}?token={t}");
        }
        let stream = http
            .get(stream_url)
            .header("connection", "upgrade")
            .header("upgrade", "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==");
        (
            rest.send().await.unwrap().status(),
            stream.send().await.unwrap().status(),
        )
    }
}

const REFUSED: (StatusCode, StatusCode) = (StatusCode::UNAUTHORIZED, StatusCode::UNAUTHORIZED);

#[tokio::test]
async fn a_valid_token_gets_in() {
    let s = setup().await;
    let (rest, stream) = s.try_token(Some(&s.token(&s.claims()))).await;
    assert_ne!(rest, StatusCode::UNAUTHORIZED);
    assert_eq!(stream, StatusCode::SWITCHING_PROTOCOLS);
}

#[tokio::test]
async fn a_token_issued_under_the_public_address_gets_in() {
    let s = setup().await;
    let mut claims = s.claims();
    claims["iss"] = json!(PUBLIC_ISSUER);
    let (rest, stream) = s.try_token(Some(&s.token(&claims))).await;
    assert_ne!(rest, StatusCode::UNAUTHORIZED);
    assert_eq!(stream, StatusCode::SWITCHING_PROTOCOLS);
}

#[tokio::test]
async fn no_token_is_refused_but_health_answers() {
    let s = setup().await;
    assert_eq!(s.try_token(None).await, REFUSED);
    let health = reqwest::get(format!("{}/healthz", s.gateway)).await;
    assert_eq!(health.unwrap().status(), StatusCode::OK);

    let command = reqwest::Client::new()
        .post(format!("{}/api/v1/devices/x/commands", s.gateway))
        .json(&json!({"entity": "switch", "action": "on"}))
        .send()
        .await;
    assert_eq!(command.unwrap().status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn tokens_that_are_not_for_the_gateway_are_refused() {
    let s = setup().await;
    let now = chrono::Utc::now().timestamp();
    for (claim, value) in [
        ("aud", json!("iot-panel")),
        ("aud", Value::Null),
        ("iss", json!("http://someone-else")),
        ("iss", Value::Null),
        ("exp", json!(now - 60)),
        ("exp", Value::Null),
    ] {
        let mut claims = s.claims();
        if value.is_null() {
            claims.as_object_mut().unwrap().remove(claim);
        } else {
            claims[claim] = value.clone();
        }
        let got = s.try_token(Some(&s.token(&claims))).await;
        assert_eq!(got, REFUSED, "{claim} = {value}");
    }
}

#[tokio::test]
async fn a_changed_or_unsigned_token_is_refused() {
    let s = setup().await;
    let token = s.token(&s.claims());
    let (_, signature) = token.rsplit_once('.').unwrap();
    let other = s.token(&json!({"sub": "admin"}));
    let (other_message, _) = other.rsplit_once('.').unwrap();
    let forged = format!("{other_message}.{signature}");
    assert_eq!(s.try_token(Some(&forged)).await, REFUSED);

    let part = |v: Value| BASE64_URL_SAFE_NO_PAD.encode(v.to_string());
    for alg in ["none", "HS256"] {
        let head = part(json!({"alg": alg, "kid": "k1"}));
        let unsigned = format!("{head}.{}.", part(s.claims()));
        assert_eq!(s.try_token(Some(&unsigned)).await, REFUSED, "{alg}");
    }
}

#[tokio::test]
async fn only_an_administrator_changes_how_the_house_works() {
    let s = setup().await;
    let user = s.token(&s.claims());
    let mut claims = s.claims();
    claims["realm_access"] = json!({ "roles": ["iot-user", "iot-operator"] });
    let operator = s.token(&claims);
    claims["realm_access"] = json!({ "roles": ["iot-user", "iot-admin"] });
    let admin = s.token(&claims);
    let status = |token: String, method: &'static str, path: &'static str, body: Value| {
        let request = reqwest::Client::new()
            .request(method.parse().unwrap(), format!("{}{path}", s.gateway))
            .bearer_auth(token)
            .json(&body);
        async move { request.send().await.unwrap().status() }
    };

    for (method, path, body) in [
        ("POST", "/api/v1/devices", json!({})),
        ("DELETE", "/api/v1/devices/x", json!({})),
        ("PUT", "/api/v1/devices/x/rooms", json!({ "rooms": [] })),
        ("POST", "/api/v1/rooms", json!({ "name": "a" })),
        ("PUT", "/api/v1/rooms/a", json!({ "name": "a" })),
        ("DELETE", "/api/v1/rooms/a", json!({})),
        ("PUT", "/api/v1/rooms/a/light", json!({})),
        ("DELETE", "/api/v1/rooms/a/light", json!({})),
        ("POST", "/api/v1/scenes", json!({ "config": {} })),
        ("PUT", "/api/v1/scenes/a", json!({ "config": {} })),
        ("DELETE", "/api/v1/scenes/a", json!({})),
        ("POST", "/api/v1/rules", json!({})),
        ("PUT", "/api/v1/rules/a", json!({})),
        ("DELETE", "/api/v1/rules/a", json!({})),
        ("PUT", "/api/v1/rules/a/enabled", json!({ "enabled": true })),
        ("POST", "/api/v1/rule-test", json!({})),
    ] {
        for token in [&user, &operator] {
            let got = status(token.clone(), method, path, body.clone()).await;
            assert_eq!(got, StatusCode::FORBIDDEN, "{method} {path}");
        }
        // Past the door; the services behind it don't run here.
        let got = status(admin.clone(), method, path, body).await;
        assert!(
            ![
                StatusCode::FORBIDDEN,
                StatusCode::UNAUTHORIZED,
                StatusCode::NOT_FOUND
            ]
            .contains(&got),
            "{method} {path}: {got}"
        );
    }
    for (method, path, body) in [
        ("GET", "/api/v1/rooms", json!({})),
        ("GET", "/api/v1/rooms/a/light", json!({})),
        ("GET", "/api/v1/house", json!({})),
        ("PUT", "/api/v1/house/mode", json!({ "mode": "night" })),
        ("POST", "/api/v1/house/undo", json!({})),
        ("POST", "/api/v1/scenes/a/start", json!({})),
        ("GET", "/api/v1/rules", json!({})),
        ("GET", "/api/v1/rules/a/traces", json!({})),
    ] {
        let got = status(user.clone(), method, path, body).await;
        assert!(got.is_server_error(), "{method} {path}: {got}");
    }

    for (token, admin) in [(user, false), (admin, true)] {
        let me: Value = reqwest::Client::new()
            .get(format!("{}/api/v1/me", s.gateway))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(me["admin"], admin);
    }
}

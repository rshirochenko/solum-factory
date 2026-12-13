use axum::{
    extract::State,
    http::StatusCode,
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};
use tower_http::cors::{Any, CorsLayer};

#[derive(Clone)]
struct AppState {
    request_counter: Arc<AtomicU64>,
    service: String,
    version: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct PingRequest {
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    client_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct PongResponse {
    reply: String,
    echo: Option<String>,
    request_id: u64,
    server_time: DateTime<Utc>,
    service: String,
    version: String,
    client_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct HealthResponse {
    status: String,
    service: String,
    version: String,
    server_time: DateTime<Utc>,
}

fn build_pong(state: &AppState, request: PingRequest) -> PongResponse {
    let request_id = state.request_counter.fetch_add(1, Ordering::Relaxed) + 1;
    PongResponse {
        reply: "pong".to_string(),
        echo: request.message,
        request_id,
        server_time: Utc::now(),
        service: state.service.clone(),
        version: state.version.clone(),
        client_id: request.client_id,
    }
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
        service: state.service.clone(),
        version: state.version.clone(),
        server_time: Utc::now(),
    })
}

async fn ping_get(State(state): State<AppState>) -> Json<PongResponse> {
    Json(build_pong(
        &state,
        PingRequest {
            message: None,
            client_id: None,
        },
    ))
}

async fn ping_post(
    State(state): State<AppState>,
    Json(request): Json<PingRequest>,
) -> Result<Json<PongResponse>, StatusCode> {
    if let Some(message) = request.message.as_ref() {
        if message.chars().count() > 280 {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    Ok(Json(build_pong(&state, request)))
}

fn app(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    Router::new()
        .route("/healthz", get(health))
        .route("/api/ping", get(ping_get).post(ping_post))
        .layer(cors)
        .with_state(state)
}

fn default_state() -> AppState {
    AppState {
        request_counter: Arc::new(AtomicU64::new(0)),
        service: "solum-backend".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

#[tokio::main]
async fn main() {
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(8080);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("failed to bind listener");
    println!("solum-backend listening on http://{addr}");
    axum::serve(listener, app(default_state()))
        .await
        .expect("server error");
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn json_body<T: for<'de> Deserialize<'de>>(response: axum::response::Response) -> T {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).expect("response should be valid JSON")
    }

    #[tokio::test]
    async fn health_returns_ok() {
        let response = app(default_state())
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body: HealthResponse = json_body(response).await;
        assert_eq!(body.status, "ok");
        assert_eq!(body.service, "solum-backend");
    }

    #[tokio::test]
    async fn get_ping_returns_pong() {
        let response = app(default_state())
            .oneshot(
                Request::builder()
                    .uri("/api/ping")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body: PongResponse = json_body(response).await;
        assert_eq!(body.reply, "pong");
        assert_eq!(body.request_id, 1);
        assert!(body.echo.is_none());
    }

    #[tokio::test]
    async fn post_ping_echoes_message_and_client_id() {
        let payload = serde_json::json!({
            "message": "hello factory",
            "clientId": "ui-1"
        });
        let response = app(default_state())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/ping")
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body: PongResponse = json_body(response).await;
        assert_eq!(body.reply, "pong");
        assert_eq!(body.echo.as_deref(), Some("hello factory"));
        assert_eq!(body.client_id.as_deref(), Some("ui-1"));
        assert_eq!(body.request_id, 1);
    }

    #[tokio::test]
    async fn post_ping_rejects_oversized_message() {
        let payload = serde_json::json!({
            "message": "x".repeat(281)
        });
        let response = app(default_state())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/ping")
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

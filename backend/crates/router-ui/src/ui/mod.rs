//! Pure-Rust server-rendered `/ui` pages (embedded HTML + CSS, zero Node).

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::Router;

use crate::beacon::inject_web_analytics_beacon;
use crate::session::session_token_from_headers;
use crate::state::AdminUiState;

const LOGIN_HTML: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../frontend/login.html"
));
const DASHBOARD_HTML: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../frontend/dashboard.html"
));
const STYLE_CSS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../frontend/style.css"
));

pub fn ui_router() -> Router<AdminUiState> {
    Router::new()
        .route("/ui", get(dashboard))
        .route("/ui/", get(dashboard))
        .route("/ui/login", get(login_page))
        .route("/ui/assets/style.css", get(style_css))
}

async fn login_page(State(state): State<AdminUiState>) -> Html<String> {
    Html(inject_web_analytics_beacon(
        LOGIN_HTML,
        state.cf_web_analytics_token.as_deref(),
    ))
}

async fn dashboard(State(state): State<AdminUiState>, headers: HeaderMap) -> Response {
    match session_token_from_headers(&headers)
        .and_then(|token| state.admin_auth.verify_session(&token).ok())
    {
        Some(_) => Html(inject_web_analytics_beacon(
            DASHBOARD_HTML,
            state.cf_web_analytics_token.as_deref(),
        ))
        .into_response(),
        None => Redirect::temporary("/ui/login").into_response(),
    }
}

async fn style_css() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        STYLE_CSS,
    )
}

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use router_auth::{
    byok_fingerprint, Aes256GcmEncryptor, Encryptor, ADMIN_INSTALLATION_EXTERNAL_ID,
    ADMIN_SESSION_COOKIE_NAME,
};
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::{admin_ui_router, AdminUiState};

fn test_state() -> AdminUiState {
    let key = [9u8; 32];
    let encryptor: Arc<dyn Encryptor> = Arc::new(Aes256GcmEncryptor::new(&key));
    AdminUiState::for_tests("test-admin-password", encryptor).unwrap()
}

fn app() -> axum::Router {
    admin_ui_router(test_state())
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).expect("json body")
}

async fn body_text(response: axum::response::Response) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).expect("utf8")
}

fn cookie_from(response: &axum::response::Response) -> String {
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(ADMIN_SESSION_COOKIE_NAME))
        .expect("session cookie")
        .to_string()
}

fn session_header(set_cookie: &str) -> String {
    let value = set_cookie
        .split(';')
        .next()
        .expect("cookie pair")
        .trim()
        .to_string();
    value
}

async fn login(app: axum::Router, password: &str) -> (axum::Router, Option<String>, StatusCode) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "password": password }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let cookie = if status.is_success() {
        Some(session_header(&cookie_from(&response)))
    } else {
        None
    };
    (app, cookie, status)
}

#[tokio::test]
async fn ui_redirects_unauthenticated_to_login() {
    let response = app()
        .oneshot(Request::builder().uri("/ui").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(
        response
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok()),
        Some("/ui/login")
    );
}

#[tokio::test]
async fn ui_login_page_renders() {
    let response = app()
        .oneshot(
            Request::builder()
                .uri("/ui/login")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let html = body_text(response).await;
    assert!(html.contains("Solum Router"));
    assert!(html.contains("Admin password"));
}

#[tokio::test]
async fn ui_dashboard_renders_when_authenticated() {
    let (app, cookie, status) = login(app(), "test-admin-password").await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("cookie");

    let response = app
        .oneshot(
            Request::builder()
                .uri("/ui")
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let html = body_text(response).await;
    assert!(html.contains("Router status"));
    assert!(html.contains("Usage"));
    assert!(html.contains("API keys"));
    assert!(html.contains("BYOK provider keys"));
    assert!(!html.contains("cloudflareinsights"));
    assert!(!html.contains("<!--CF_WEB_ANALYTICS-->"));
}

#[tokio::test]
async fn ui_renders_web_analytics_beacon_when_token_configured() {
    let mut state = test_state();
    state.cf_web_analytics_token = Some("beacon-token-xyz".into());
    let app = admin_ui_router(state);

    let login_page = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/ui/login")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_page.status(), StatusCode::OK);
    let login_html = body_text(login_page).await;
    assert!(login_html.contains("static.cloudflareinsights.com/beacon.min.js"));
    assert!(login_html.contains("beacon-token-xyz"));

    let (app, cookie, status) = login(app, "test-admin-password").await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("cookie");
    let dash = app
        .oneshot(
            Request::builder()
                .uri("/ui")
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dash.status(), StatusCode::OK);
    let dash_html = body_text(dash).await;
    assert!(dash_html.contains("static.cloudflareinsights.com/beacon.min.js"));
    assert!(dash_html.contains("beacon-token-xyz"));
}

#[tokio::test]
async fn metrics_usage_requires_auth_and_returns_empty_without_db() {
    let unauth = app()
        .oneshot(
            Request::builder()
                .uri("/admin/v1/metrics/usage")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let (app, cookie, status) = login(app(), "test-admin-password").await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("cookie");
    let response = app
        .oneshot(
            Request::builder()
                .uri("/admin/v1/metrics/usage")
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert!(body["by_day"].as_array().unwrap().is_empty());
    assert!(body["by_model"].as_array().unwrap().is_empty());
    assert!(body["by_provider"].as_array().unwrap().is_empty());
    assert_eq!(body["failover"]["request_count"], 0);
    assert_eq!(body["failover"]["failover_count"], 0);
}

#[tokio::test]
async fn login_rejects_wrong_password() {
    let response = app()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"password":"nope"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let body = body_json(response).await;
    assert_eq!(body["error"], "invalid_credentials");
}

#[tokio::test]
async fn login_rejects_oversized_body() {
    // Must stay above auth::MAX_ADMIN_LOGIN_BODY_BYTES (4 KiB).
    const MAX_ADMIN_LOGIN_BODY_BYTES: usize = 4 << 10;

    let cases = [
        format!(r#"{{"password":"{}"}}"#, "a".repeat(1 << 20)),
        format!(
            r#"{{"password":"operator-password"}}{}"#,
            " ".repeat(1 << 20)
        ),
    ];
    for payload in cases {
        assert!(payload.len() > MAX_ADMIN_LOGIN_BODY_BYTES);
        let response = app()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/admin/v1/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let body = body_json(response).await;
        assert_eq!(body["error"], "request_too_large");
    }
}

#[tokio::test]
async fn login_rejects_trailing_json() {
    let response = app()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"password":"operator-password"}{"extra":1}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = body_json(response).await;
    assert_eq!(body["error"], "missing_password");
}

#[tokio::test]
async fn login_rate_limits_after_max_failures() {
    use std::net::SocketAddr;

    use axum::extract::ConnectInfo;
    use router_auth::ADMIN_LOGIN_MAX_FAILURES;

    let app = admin_ui_router(test_state());
    let peer = ConnectInfo(SocketAddr::from(([203, 0, 113, 77], 4321)));

    for i in 0..ADMIN_LOGIN_MAX_FAILURES {
        let mut request = Request::builder()
            .method("POST")
            .uri("/admin/v1/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"password":"nope"}"#))
            .unwrap();
        request.extensions_mut().insert(peer);
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "attempt {i} should still evaluate the password"
        );
    }

    let mut locked = Request::builder()
        .method("POST")
        .uri("/admin/v1/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"password":"nope"}"#))
        .unwrap();
    locked.extensions_mut().insert(peer);
    let response = app.oneshot(locked).await.unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let body = body_json(response).await;
    assert_eq!(body["error"], "too_many_attempts");
}

#[tokio::test]
async fn admin_mutation_rejects_cross_origin() {
    let (app, cookie, status) = login(app(), "test-admin-password").await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("cookie");

    let cases: &[(&str, &str)] = &[
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-site", "same-site"),
        ("origin", "http://localhost:3000"),
        ("origin", "null"),
    ];
    for (name, value) in cases {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/admin/v1/keys")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .header(header::HOST, "localhost:8080")
                    .header(*name, *value)
                    .body(Body::from(r#"{"name":"x"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "expected forbid for {name}={value}"
        );
        let body = body_json(response).await;
        assert_eq!(body["error"], "admin_cross_origin_rejected");
    }
}

#[tokio::test]
async fn admin_mutation_allows_same_origin() {
    let (app, cookie, status) = login(app(), "test-admin-password").await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("cookie");

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/v1/keys")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .header(header::HOST, "localhost:8080")
                .header("sec-fetch-site", "same-origin")
                .body(Body::from(r#"{"name":"ok"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn login_sets_session_cookie_on_valid_password() {
    let response = app()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"password":"test-admin-password"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = cookie_from(&response);
    assert!(cookie.contains("HttpOnly"));
    assert!(cookie.contains("SameSite=Lax"));
    assert!(cookie.starts_with(&format!("{ADMIN_SESSION_COOKIE_NAME}=")));
    let body = body_json(response).await;
    assert_eq!(body["ok"], true);
}

#[tokio::test]
async fn keys_require_auth_and_create_rk_then_revoke() {
    let state = test_state();
    let app = admin_ui_router(state);

    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/v1/keys")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let (app, cookie, status) = login(app, "test-admin-password").await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("cookie");

    let created = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/v1/keys")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(r#"{"name":"ci"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created_body = body_json(created).await;
    let key = created_body["key"].as_str().expect("key");
    assert!(key.starts_with("rk_"));
    let id = created_body["id"].as_str().expect("id").to_string();

    let listed = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/v1/keys")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(listed.status(), StatusCode::OK);
    let list_body = body_json(listed).await;
    assert_eq!(list_body.as_array().unwrap().len(), 1);
    assert!(list_body[0].get("key").is_none());

    let revoked = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/admin/v1/keys/{id}"))
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::OK);

    let listed_after = app
        .oneshot(
            Request::builder()
                .uri("/admin/v1/keys")
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let after = body_json(listed_after).await;
    assert!(after.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn auth_me_and_logout_clear_cookie() {
    let (app, cookie, status) = login(app(), "test-admin-password").await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("cookie");

    let me = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/v1/auth/me")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me.status(), StatusCode::OK);
    let me_body = body_json(me).await;
    assert_eq!(me_body["subject"], "admin");

    let logout = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/v1/auth/logout")
                .header(header::COOKIE, cookie)
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(logout.status(), StatusCode::OK);
    let clear = cookie_from(&logout);
    assert!(clear.contains("Max-Age=0"));
}

#[tokio::test]
async fn byok_stores_encrypted_and_masks_plaintext() {
    use crate::store::MemoryAdminStore;
    use router_auth::ADMIN_INSTALLATION_EXTERNAL_ID as EXT;

    let key = [9u8; 32];
    let encryptor: Arc<dyn Encryptor> = Arc::new(Aes256GcmEncryptor::new(&key));
    let memory = Arc::new(MemoryAdminStore::new());
    let catalog = router_core::StaticCatalog;
    let roster = router_hmm::roster_from_catalog(&catalog);
    let state = AdminUiState {
        admin_auth: router_auth::AdminAuth::new("test-admin-password").unwrap(),
        encryptor: encryptor.clone(),
        store: memory.clone(),
        usage: Arc::new(crate::EmptyUsageStore),
        cookie_secure: false,
        active_strategy: "stub".into(),
        configured_providers: vec!["openai".into()],
        catalog_summary: crate::CatalogSummary::from_catalog(&catalog),
        catalog: Arc::new(catalog),
        distribution_roster: Arc::new(roster),
        installation_external_id: EXT.into(),
        cf_web_analytics_token: None,
        posthog: None,
        analytics: std::sync::Arc::new(router_analytics::NoopEmitter),
    };
    let app = admin_ui_router(state);

    let (app, cookie, status) = login(app, "test-admin-password").await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("cookie");

    let plaintext = "sk-openai-super-secret-key-value";
    let put = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/admin/v1/byok/openai")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(json!({ "api_key": plaintext }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put.status(), StatusCode::OK);
    let put_body = body_json(put).await;
    assert_eq!(put_body["provider"], "openai");
    assert!(put_body.get("api_key").is_none());
    assert!(put_body.get("key_ciphertext").is_none());
    let (_, want_prefix, want_suffix) = byok_fingerprint(plaintext);
    assert_eq!(put_body["key_prefix"], want_prefix);
    assert_eq!(put_body["key_suffix"], want_suffix);

    let get = app
        .oneshot(
            Request::builder()
                .uri("/admin/v1/byok")
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get.status(), StatusCode::OK);
    let get_body = body_json(get).await;
    assert_eq!(get_body.as_array().unwrap().len(), 1);
    let row = &get_body[0];
    let serialized = row.to_string();
    assert!(!serialized.contains(plaintext));
    assert_eq!(row["key_prefix"], want_prefix);
    assert_eq!(row["key_suffix"], want_suffix);

    let ct = memory.byok_ciphertext("openai").expect("stored ciphertext");
    assert_ne!(ct, plaintext.as_bytes());
    let pt = encryptor
        .decrypt(&ct, ADMIN_INSTALLATION_EXTERNAL_ID, "openai")
        .unwrap();
    assert_eq!(pt, plaintext.as_bytes());
}

#[tokio::test]
async fn routing_distribution_projects_grid_and_honors_exclusions() {
    let (app, cookie, status) = login(app(), "test-admin-password").await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("cookie");

    let ok = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/v1/routing/distribution?grid=3&strategy=hmm")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let body = body_json(ok).await;
    assert_eq!(body["points"].as_array().unwrap().len(), 3);
    assert!(body["points"][0]["models"].as_array().unwrap().len() >= 1);

    let bad_grid = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/v1/routing/distribution?grid=1")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_grid.status(), StatusCode::BAD_REQUEST);

    // Exclude every self-hosted model → client config error.
    use router_core::Catalog;
    let catalog = router_core::StaticCatalog;
    let all = catalog.model_ids().join(",");
    let empty = app
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/admin/v1/routing/distribution?grid=2&excluded_models={all}"
                ))
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(empty.status(), StatusCode::BAD_REQUEST);
}

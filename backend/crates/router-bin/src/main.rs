//! Weave Router binary — Axum serve + config / DB / admin UI wiring.

use std::env;
use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use router_analytics::{emitter_from_config, PostHogConfig, PostHogUiConfig};
use router_api::{build_app, AppState, RouteServices};
use router_auth::{
    api_token_fingerprint, generate_routing_key, hash_api_key_sha256, AdminAuth,
    Aes256GcmEncryptor, Encryptor, MemoryAuthStore, NoOpEncryptor, ResolvedApiKey,
    ADMIN_INSTALLATION_EXTERNAL_ID, ADMIN_INSTALLATION_NAME,
};
use router_config::{Config, DeploymentMode};
use router_core::{NoopInvalidationBus, StaticCatalog};
use router_db::{
    create_api_key_tx, ensure_installation, soft_delete_api_keys_for_installation_tx, CreateApiKey,
    CreateInstallation, DbAuthStore,
};
use router_providers::ProviderRegistry;
use router_ui::{
    AdminUiState, CatalogSummary, EmptyUsageStore, MemoryAdminStore, PostgresUsageStore,
};
use tokio::net::TcpListener;
use tower_http::trace::TraceLayer;
use tracing::info;
use uuid::Uuid;

#[tokio::main]
async fn main() -> Result<()> {
    router_telemetry::init_tracing().context("telemetry init")?;

    let config = Config::from_env().context("load config")?;
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("seed") | Some("--seed") => seed(&config).await,
        Some(other) if other.starts_with('-') && other != "--seed" => {
            bail!("unknown flag {other}; supported: --seed / seed")
        }
        Some(other) => bail!("unknown command {other}; supported: seed"),
        None => run(config).await,
    }
}

async fn run(config: Config) -> Result<()> {
    // MVP: in-process no-op replaces GCP PubSub invalidation.
    let _invalidation = NoopInvalidationBus;

    let routing = RouteServices::with_baseline(
        config.baseline_model.clone(),
        config.default_strategy.clone(),
    );
    let providers = Arc::new(
        ProviderRegistry::from_provider_keys(&config.provider_keys)
            .context("build provider registry")?,
    );

    let posthog_cfg = PostHogConfig {
        api_key: config.posthog.api_key.clone(),
        host: config.posthog.host.clone(),
        disabled: config.posthog.disabled,
    };
    let analytics = emitter_from_config(&posthog_cfg);
    if posthog_cfg.enabled() {
        info!(host = %posthog_cfg.host, "posthog product analytics enabled");
    }

    let state = if let Some(database_url) = config.database_url.as_deref() {
        let pool = router_db::connect_and_migrate(database_url)
            .await
            .context("connect and migrate postgres")?;
        info!("postgres connected; migrations applied");
        AppState {
            auth: Some(Arc::new(DbAuthStore::new(pool.clone()))),
            db: Some(pool),
            routing,
            providers: providers.clone(),
            telemetry: None,
            analytics: analytics.clone(),
            excluded_providers: Default::default(),
            gateway_providers: Default::default(),
        }
    } else {
        info!("DATABASE_URL unset; starting without postgres");
        let staging_mode = env::var("ROUTER_STAGING_MODE")
            .ok()
            .map(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
            .unwrap_or(false);
        let auth = if staging_mode {
            let store = MemoryAuthStore::new();
            match env::var("ROUTER_API_KEY").ok().filter(|v| !v.is_empty()) {
                Some(raw) => {
                    store.insert(ResolvedApiKey {
                        installation_id: Uuid::nil(),
                        installation_external_id: ADMIN_INSTALLATION_EXTERNAL_ID.into(),
                        installation_name: format!("{ADMIN_INSTALLATION_NAME} (staging)"),
                        api_key_id: Uuid::from_u128(1),
                        api_key_scope: "routing".into(),
                        key_hash: hash_api_key_sha256(&raw),
                    });
                    info!("staging memory auth registered ROUTER_API_KEY");
                }
                None => {
                    let issued = store
                        .issue_routing_key(
                            Uuid::nil(),
                            ADMIN_INSTALLATION_EXTERNAL_ID,
                            ADMIN_INSTALLATION_NAME,
                        )
                        .context("issue staging routing key")?;
                    info!(%issued, "staging issued ephemeral rk_ key (set ROUTER_API_KEY to pin)");
                }
            }
            Some(Arc::new(store) as Arc<dyn router_auth::AuthStore>)
        } else {
            None
        };
        AppState {
            auth,
            db: None,
            routing,
            providers: providers.clone(),
            telemetry: None,
            analytics: analytics.clone(),
            excluded_providers: Default::default(),
            gateway_providers: Default::default(),
        }
    };

    let admin = build_admin_ui_state(
        &config,
        providers.as_ref(),
        state.db.clone(),
        analytics.clone(),
    )?;
    if admin.is_some() {
        info!("admin UI mounted at /ui (self-hosted)");
    } else if config.deployment_mode == DeploymentMode::SelfHosted {
        info!("admin UI skipped — set ROUTER_ADMIN_PASSWORD to enable /ui");
    }

    let addr = SocketAddr::from(([0, 0, 0, 0], config.port));
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("bind {addr}"))?;

    info!(
        %addr,
        service = %config.service_name,
        deployment_mode = config.deployment_mode.as_str(),
        strategy = %config.default_strategy,
        baseline_model = %config.baseline_model,
        "router listening"
    );

    let app = build_app(state, admin).layer(TraceLayer::new_for_http());

    // ConnectInfo so admin login lockout keys on the immediate TCP peer
    // (never X-Forwarded-For), matching upstream remotePeerIP behaviour.
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .context("server error")?;

    info!("router shut down cleanly");
    Ok(())
}

fn build_admin_ui_state(
    config: &Config,
    providers: &ProviderRegistry,
    db: Option<router_db::DbPool>,
    analytics: Arc<dyn router_analytics::AnalyticsEmitter>,
) -> Result<Option<AdminUiState>> {
    if config.deployment_mode != DeploymentMode::SelfHosted {
        return Ok(None);
    }
    let Some(password) = config.admin_password.as_deref() else {
        return Ok(None);
    };

    let admin_auth = AdminAuth::new(password).context("ROUTER_ADMIN_PASSWORD for admin session")?;

    let encryptor: Arc<dyn Encryptor> = match config.encryption_key.as_deref() {
        Some(raw) => {
            Arc::new(Aes256GcmEncryptor::from_key_material(raw).context("ROUTER_ENCRYPTION_KEY")?)
        }
        None => {
            info!("ROUTER_ENCRYPTION_KEY unset; admin BYOK uses no-op encryptor");
            Arc::new(NoOpEncryptor)
        }
    };

    let usage: Arc<dyn router_ui::UsageStore> = match db {
        Some(pool) => Arc::new(PostgresUsageStore::new(pool)),
        None => Arc::new(EmptyUsageStore),
    };

    let posthog_ui = config.posthog.api_key.as_ref().and_then(|key| {
        if config.posthog.disabled || key.is_empty() {
            None
        } else {
            Some(PostHogUiConfig::new(
                key.clone(),
                config.posthog.host.clone(),
            ))
        }
    });

    let catalog = StaticCatalog;
    let distribution_roster = router_hmm::roster_from_catalog(&catalog);
    Ok(Some(AdminUiState {
        admin_auth,
        encryptor,
        store: Arc::new(MemoryAdminStore::new()),
        usage,
        cookie_secure: !config.cookie_insecure,
        active_strategy: config.default_strategy.clone(),
        configured_providers: providers.configured_provider_names(),
        catalog_summary: CatalogSummary::from_catalog(&catalog),
        catalog: Arc::new(catalog),
        distribution_roster: Arc::new(distribution_roster),
        installation_external_id: ADMIN_INSTALLATION_EXTERNAL_ID.to_string(),
        cf_web_analytics_token: config.cf_web_analytics_token.clone(),
        posthog: posthog_ui,
        analytics,
    }))
}

/// Create (or reuse) the dashboard installation and print a fresh `rk_…` key.
async fn seed(config: &Config) -> Result<()> {
    let database_url = config
        .database_url
        .as_deref()
        .context("DATABASE_URL (or POSTGRES_*) required for seed")?;

    let pool = router_db::connect_and_migrate(database_url)
        .await
        .context("connect and migrate postgres")?;

    let external_id = env::var("SEED_EXTERNAL_ID")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| ADMIN_INSTALLATION_EXTERNAL_ID.to_string());
    let name = ADMIN_INSTALLATION_NAME;
    let created_by = "router seed";

    let installation = ensure_installation(
        &pool,
        CreateInstallation {
            external_id: external_id.clone(),
            name: name.to_string(),
            created_by: Some(created_by.to_string()),
        },
    )
    .await
    .context("ensure installation")?;

    let raw_token = generate_routing_key().context("generate routing key")?;
    let (key_hash, key_prefix, key_suffix) = api_token_fingerprint(&raw_token);

    let mut tx = pool.begin().await.context("begin seed transaction")?;

    soft_delete_api_keys_for_installation_tx(&mut tx, installation.id)
        .await
        .context("soft-delete existing API keys")?;

    let api_key = create_api_key_tx(
        &mut tx,
        CreateApiKey {
            installation_id: installation.id,
            external_id: external_id.clone(),
            name: Some(name.to_string()),
            key_prefix,
            key_hash,
            key_suffix: key_suffix.clone(),
            scope: "routing".to_string(),
            created_by: Some(created_by.to_string()),
        },
    )
    .await
    .context("create API key")?;

    tx.commit().await.context("commit seed transaction")?;

    let base_url = format!("http://localhost:{}", config.port);

    println!(
        "Created installation {} (external_id: {})",
        installation.id, external_id
    );
    println!(
        "Created API key      {} (suffix: ...{})\n",
        api_key.id, key_suffix
    );
    println!("Router key (shown once — store it now):");
    println!("  {raw_token}\n");
    println!("Quick smoke test:");
    println!("  curl -i -H 'Authorization: Bearer {raw_token}' {base_url}/validate");
    println!(
        "  curl -s -H 'Authorization: Bearer {raw_token}' -H 'content-type: application/json' \\"
    );
    println!(
        "    -d '{{\"messages\":[{{\"role\":\"user\",\"content\":\"hi\"}}]}}' {base_url}/v1/route\n"
    );

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        match tokio::signal::ctrl_c().await {
            Ok(()) => {}
            Err(err) => {
                tracing::error!(?err, "failed to install Ctrl+C handler");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(err) => {
                tracing::error!(?err, "failed to install SIGTERM handler");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }

    info!("shutdown signal received");
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use http_body_util::BodyExt;
    use router_api::{app_router, AppState, HealthResponse, StartupResponse};
    use tower::ServiceExt;

    async fn body_bytes(response: axum::response::Response) -> Vec<u8> {
        response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec()
    }

    #[tokio::test]
    async fn healthz_returns_ok_json() {
        let response = app_router(AppState::default())
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body: HealthResponse =
            serde_json::from_slice(&body_bytes(response).await).expect("json");
        assert_eq!(body.status, "ok");
    }

    #[tokio::test]
    async fn livez_returns_ok_text() {
        let response = app_router(AppState::default())
            .oneshot(
                Request::builder()
                    .uri("/livez")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = String::from_utf8(body_bytes(response).await).expect("utf8");
        assert_eq!(body, "ok");
    }

    #[tokio::test]
    async fn startupz_reports_database_not_configured() {
        let response = app_router(AppState::default())
            .oneshot(
                Request::builder()
                    .uri("/startupz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body: StartupResponse =
            serde_json::from_slice(&body_bytes(response).await).expect("json");
        assert_eq!(body.status, "ok");
        assert_eq!(body.database, "not_configured");
    }

    #[tokio::test]
    async fn validate_without_key_is_unauthorized() {
        let response = app_router(AppState::default())
            .oneshot(
                Request::builder()
                    .uri("/validate")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn unauthenticated_inference_is_unauthorized() {
        let response = app_router(AppState::default())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn ping_routes_are_gone() {
        let response = app_router(AppState::default())
            .oneshot(
                Request::builder()
                    .uri("/api/ping")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
}

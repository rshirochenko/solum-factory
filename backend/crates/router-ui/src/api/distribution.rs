//! `GET /admin/v1/routing/distribution` — HMM routing mix preview.

use std::collections::HashSet;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::Json;
use router_core::{DistributionPoint, RouteError};
use router_hmm::routing_distribution;
use serde::{Deserialize, Serialize};

use crate::error::UiError;
use crate::session::require_admin;
use crate::state::AdminUiState;

const MAX_DISTRIBUTION_GRID: usize = 101;

#[derive(Debug, Deserialize, Default)]
pub(super) struct DistributionQuery {
    pub grid: Option<String>,
    pub excluded_models: Option<String>,
    pub excluded_providers: Option<String>,
    pub strategy: Option<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct RoutingDistributionResponse {
    pub points: Vec<DistributionPoint>,
}

pub(crate) async fn routing_distribution_handler(
    State(state): State<AdminUiState>,
    headers: HeaderMap,
    Query(query): Query<DistributionQuery>,
) -> Result<Json<RoutingDistributionResponse>, UiError> {
    require_admin(&state.admin_auth, &headers)?;

    if let Some(strategy) = query
        .strategy
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !is_stable_hmm_strategy(strategy) && strategy != "stub" {
            return Err(UiError::BadRequest(
                "routing distribution requires an HMM strategy".into(),
            ));
        }
    }

    let grid_n = match query
        .grid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => 0,
        Some(raw) => {
            let n: usize = raw
                .parse()
                .map_err(|_| UiError::BadRequest("grid must be an integer in [2, 101]".into()))?;
            if !(2..=MAX_DISTRIBUTION_GRID).contains(&n) {
                return Err(UiError::BadRequest(
                    "grid must be an integer in [2, 101]".into(),
                ));
            }
            n
        }
    };

    let excluded_models = parse_csv_set(query.excluded_models.as_deref());
    let excluded_providers = parse_csv_set(query.excluded_providers.as_deref());

    let points = routing_distribution(
        state.catalog.as_ref(),
        state.distribution_roster.as_ref(),
        grid_n,
        excluded_models,
        excluded_providers,
    )
    .map_err(map_distribution_error)?;

    Ok(Json(RoutingDistributionResponse { points }))
}

fn map_distribution_error(err: RouteError) -> UiError {
    match err {
        RouteError::NoEligibleProvider | RouteError::AllowlistEmptiesPool => {
            UiError::BadRequest("exclusions leave no eligible models".into())
        }
        RouteError::InvalidKnobs(msg) => UiError::BadRequest(msg),
        RouteError::Unavailable(_) => {
            UiError::ServiceUnavailable("routing distribution unavailable".into())
        }
    }
}

fn is_stable_hmm_strategy(strategy: &str) -> bool {
    matches!(strategy, "hmm" | "hmm_embedding" | "hmm_stub")
}

fn parse_csv_set(raw: Option<&str>) -> HashSet<String> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return HashSet::new();
    };
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

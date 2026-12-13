//! User `force_model` resolution (turn-loop precedence step 1).

use router_core::{Catalog, Decision, RoutingMetadata};

use crate::error::ServingError;
use crate::types::TurnRequest;

/// Honour `force_model` when present and eligible.
///
/// Hard exclusions / unknown ids / missing capabilities fail closed with an
/// explicit [`ServingError`]. Automatic (soft) exclusions do **not** block a
/// user force — matching `docs/PROXY_TURN_LOOP.md`.
pub fn resolve_force_model(
    catalog: &dyn Catalog,
    turn: &TurnRequest,
) -> Result<Option<Decision>, ServingError> {
    let Some(model_id) = turn.force_model() else {
        return Ok(None);
    };

    if turn
        .request
        .candidates
        .hard_filter_violation(model_id)
        .is_some()
    {
        return Err(ServingError::ForceModelExcluded {
            model: model_id.to_string(),
        });
    }

    let Some(model) = catalog.by_id(model_id) else {
        return Err(ServingError::ForceModelUnknown {
            model: model_id.to_string(),
        });
    };

    if turn.request.has_images && !model.capabilities.supports_images {
        return Err(ServingError::ForceModelIncapable {
            model: model_id.to_string(),
            reason: "images".into(),
        });
    }
    if turn.request.has_tools && !model.capabilities.supports_tools {
        return Err(ServingError::ForceModelIncapable {
            model: model_id.to_string(),
            reason: "tools".into(),
        });
    }

    let preferred = turn.request.preferred_provider.as_deref().or(turn
        .request
        .candidates
        .preferred_provider
        .as_deref());

    let Some(binding) = model.binding_preferring(preferred) else {
        return Err(ServingError::ForceModelExcluded {
            model: model_id.to_string(),
        });
    };

    if let Some(enabled) = &turn.enabled_providers {
        if !enabled.contains(&binding.provider) {
            return Err(ServingError::ForceModelExcluded {
                model: model_id.to_string(),
            });
        }
    }

    Ok(Some(Decision {
        provider: binding.provider.clone(),
        model: model.id.clone(),
        effort: String::new(),
        reason: "force_model".into(),
        metadata: Some(RoutingMetadata {
            strategy: Some("force_model".into()),
            policy_group: None,
            paired_model: None,
            paired_provider: None,
            candidate_models: turn.request.candidates.models.clone(),
        }),
    }))
}

//! Weight routing distribution by production bucket mix + eligibility filters.
//!
//! Pure-Rust port of upstream `hmm/selection/distribution.go` (commit
//! `1f9373563d2f`). In-process selection only — no hosted production-bucket SaaS.

use std::collections::{HashMap, HashSet};

use router_core::{
    check_eligibility, Boundary, Candidates, Catalog, DistributionPoint, Model, ModelShare,
    ProviderPolicy, RouteError,
};

use crate::armid::{catalog_id_for_roster, split_effort};
use crate::groups::{arm_order, select_groups_with_preference, Group};
use crate::roster::{Harness, Roster};

const DEFAULT_DISTRIBUTION_GRID: usize = 21;

/// Production traffic mix over harness × complexity buckets.
#[derive(Debug, Clone, PartialEq)]
pub struct BucketWeight {
    pub harness: Harness,
    pub cluster: String,
    pub weight: f64,
}

/// Options for [`routing_distribution_with_options`].
#[derive(Debug, Clone, Default)]
pub struct DistributionOptions {
    pub excluded_models: HashSet<String>,
    pub excluded_providers: HashSet<String>,
    /// `None` = unrestricted; `Some(empty)` denies every model.
    pub allowed_models: Option<HashSet<String>>,
    pub automatic_excluded_models: HashSet<String>,
    pub boundary: Boundary,
}

/// Upstream `ProductionBucketWeights`.
pub fn production_bucket_weights() -> Vec<BucketWeight> {
    vec![
        BucketWeight {
            harness: Harness::claude_code(),
            cluster: "low".into(),
            weight: 0.128275,
        },
        BucketWeight {
            harness: Harness::claude_code(),
            cluster: "medium".into(),
            weight: 0.140764,
        },
        BucketWeight {
            harness: Harness::claude_code(),
            cluster: "high".into(),
            weight: 0.179149,
        },
        BucketWeight {
            harness: Harness::claude_code(),
            cluster: "maximum".into(),
            weight: 0.003961,
        },
        BucketWeight {
            harness: Harness::codex(),
            cluster: "low".into(),
            weight: 0.067176,
        },
        BucketWeight {
            harness: Harness::codex(),
            cluster: "medium".into(),
            weight: 0.069660,
        },
        BucketWeight {
            harness: Harness::codex(),
            cluster: "high".into(),
            weight: 0.183610,
        },
        BucketWeight {
            harness: Harness::codex(),
            cluster: "maximum".into(),
            weight: 0.010142,
        },
        BucketWeight {
            harness: Harness::from(""),
            cluster: "low".into(),
            weight: 0.050424,
        },
        BucketWeight {
            harness: Harness::from(""),
            cluster: "medium".into(),
            weight: 0.046883,
        },
        BucketWeight {
            harness: Harness::from(""),
            cluster: "high".into(),
            weight: 0.116764,
        },
        BucketWeight {
            harness: Harness::from(""),
            cluster: "maximum".into(),
            weight: 0.003191,
        },
    ]
}

/// Project routing distribution across a quality-bias grid.
pub fn routing_distribution(
    catalog: &dyn Catalog,
    roster: &Roster,
    grid_n: usize,
    excluded_models: HashSet<String>,
    excluded_providers: HashSet<String>,
) -> Result<Vec<DistributionPoint>, RouteError> {
    routing_distribution_with_options(
        catalog,
        roster,
        grid_n,
        DistributionOptions {
            excluded_models,
            excluded_providers,
            ..DistributionOptions::default()
        },
    )
}

/// Project routing distribution with full eligibility options.
pub fn routing_distribution_with_options(
    catalog: &dyn Catalog,
    roster: &Roster,
    mut grid_n: usize,
    opts: DistributionOptions,
) -> Result<Vec<DistributionPoint>, RouteError> {
    if roster.clusters.is_empty() {
        return Err(RouteError::Unavailable("roster has no clusters".into()));
    }
    if grid_n == 0 {
        grid_n = DEFAULT_DISTRIBUTION_GRID;
    }
    if grid_n < 2 {
        return Err(RouteError::InvalidKnobs(format!(
            "gridN must be >= 2, got {grid_n}"
        )));
    }

    let buckets = distribution_buckets(roster);
    let mut points = Vec::with_capacity(grid_n);
    for i in 0..grid_n {
        let quality_bias = i as f64 / (grid_n - 1) as f64;
        points.push(project_distribution_point(
            catalog,
            roster,
            &buckets,
            quality_bias,
            &opts,
        )?);
    }
    Ok(points)
}

fn project_distribution_point(
    catalog: &dyn Catalog,
    roster: &Roster,
    buckets: &[BucketWeight],
    quality_bias: f64,
    opts: &DistributionOptions,
) -> Result<DistributionPoint, RouteError> {
    if let Some(point) =
        project_distribution_pass(catalog, roster, buckets, quality_bias, opts, false)
    {
        return Ok(point);
    }
    if !opts.automatic_excluded_models.is_empty() {
        if let Some(point) =
            project_distribution_pass(catalog, roster, buckets, quality_bias, opts, true)
        {
            return Ok(point);
        }
    }
    Err(RouteError::NoEligibleProvider)
}

fn project_distribution_pass(
    catalog: &dyn Catalog,
    roster: &Roster,
    buckets: &[BucketWeight],
    quality_bias: f64,
    opts: &DistributionOptions,
    allow_automatic_excluded: bool,
) -> Option<DistributionPoint> {
    let mut weights: HashMap<String, f64> = HashMap::new();
    let mut prices: HashMap<String, f64> = HashMap::new();
    let mut total_weight = 0.0;

    for bucket in buckets {
        let Some(cluster) = roster.clusters.get(&bucket.cluster) else {
            continue;
        };
        let candidates = cluster_distribution_candidates(
            catalog,
            cluster,
            bucket.harness.as_str(),
            opts,
            allow_automatic_excluded,
            &mut prices,
        );
        let Some((pick, _)) = select_groups_with_preference(
            roster,
            &[Group::new(bucket.cluster.clone())],
            bucket.harness.as_str(),
            &candidates,
            Some(quality_bias),
        ) else {
            continue;
        };
        total_weight += bucket.weight;
        let catalog_id = catalog_id_for_roster(catalog, &pick.arm);
        *weights.entry(catalog_id).or_insert(0.0) += bucket.weight;
    }

    if total_weight == 0.0 {
        return None;
    }

    let mut model_shares: Vec<ModelShare> = weights
        .into_iter()
        .map(|(model, weight)| {
            let share = weight / total_weight;
            ModelShare { model, share }
        })
        .collect();
    let mut projected_cost = 0.0;
    for share in &model_shares {
        projected_cost += share.share * prices.get(&share.model).copied().unwrap_or(0.0);
    }
    model_shares.sort_by(|a, b| {
        b.share
            .partial_cmp(&a.share)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.model.cmp(&b.model))
    });

    Some(DistributionPoint {
        quality_bias,
        models: model_shares,
        projected_cost_per_1k_input_usd: projected_cost,
    })
}

fn distribution_buckets(roster: &Roster) -> Vec<BucketWeight> {
    let mut covered: HashSet<String> = HashSet::new();
    let mut buckets = Vec::with_capacity(production_bucket_weights().len());
    let mut covered_weight = 0.0;
    for cell in production_bucket_weights() {
        if !roster.clusters.contains_key(&cell.cluster) {
            continue;
        }
        covered.insert(cell.cluster.clone());
        covered_weight += cell.weight;
        buckets.push(cell);
    }
    let extra_weight = if covered.is_empty() {
        1.0
    } else {
        covered_weight / covered.len() as f64
    };
    let mut extra_labels: Vec<String> = roster
        .clusters
        .keys()
        .filter(|label| !covered.contains(*label))
        .cloned()
        .collect();
    extra_labels.sort();
    for label in extra_labels {
        buckets.push(BucketWeight {
            harness: Harness::from(""),
            cluster: label,
            weight: extra_weight,
        });
    }
    buckets
}

fn cluster_distribution_candidates(
    catalog: &dyn Catalog,
    cluster: &crate::roster::Cluster,
    harness: &str,
    opts: &DistributionOptions,
    allow_automatic_excluded: bool,
    prices: &mut HashMap<String, f64>,
) -> HashMap<String, ()> {
    let (arms, _) = arm_order(cluster, harness);
    let filter = Candidates {
        allowed_models: opts.allowed_models.clone(),
        excluded_models: opts.excluded_models.clone(),
        automatic_excluded_models: opts.automatic_excluded_models.clone(),
        ..Candidates::default()
    };
    let mut candidates = HashMap::new();
    for arm in arms {
        let (base_roster_id, _) = split_effort(&arm);
        let catalog_id = catalog_id_for_roster(catalog, base_roster_id);
        let Some(model) = catalog.by_id(&catalog_id) else {
            continue;
        };
        if model.capabilities.force_model_only {
            continue;
        }
        if check_eligibility(catalog, &opts.boundary, &catalog_id).is_err() {
            continue;
        }
        if filter.hard_filter_violation(&catalog_id).is_some() {
            continue;
        }
        if !allow_automatic_excluded && filter.automatically_excludes(&catalog_id) {
            continue;
        }
        let Some(price) = eligible_serving_price(model, &opts.excluded_providers) else {
            continue;
        };
        prices.insert(catalog_id, price);
        candidates.insert(base_roster_id.to_string(), ());
    }
    candidates
}

fn eligible_serving_price(model: &Model, excluded_providers: &HashSet<String>) -> Option<f64> {
    let provider_policy = ProviderPolicy::managed();
    for binding in model.routable_bindings() {
        if !provider_policy.allows(binding.provider.as_str()) {
            continue;
        }
        if excluded_providers.contains(binding.provider.as_str()) {
            continue;
        }
        return Some(binding.price.input_usd_per_1m / 1000.0);
    }
    None
}

/// Build a default self-hosted roster from a catalog (tier → cluster).
pub fn roster_from_catalog(catalog: &dyn Catalog) -> Roster {
    use crate::roster::{Cluster, Ranking, SchemaVersion};
    use router_core::Tier;

    let mut clusters: HashMap<String, Cluster> = HashMap::new();
    for model in catalog.models() {
        if model.capabilities.force_model_only {
            continue;
        }
        if model.primary_binding().is_none() {
            continue;
        }
        let label = match model.tier {
            Tier::Low => "low",
            Tier::Mid => "medium",
            Tier::High => "high",
            Tier::Unknown => continue,
        };
        clusters
            .entry(label.to_string())
            .or_default()
            .arms
            .push(model.id.clone());
    }
    for cluster in clusters.values_mut() {
        cluster.arms.sort();
    }
    let mut alpha = HashMap::new();
    let mut alpha_min = HashMap::new();
    let mut alpha_max = HashMap::new();
    for label in ["low", "medium", "high"] {
        if clusters.contains_key(label) {
            let (a, amin, amax) = match label {
                "low" => (0.4, 0.05, 0.8),
                "medium" => (0.65, 0.25, 0.92),
                _ => (0.85, 0.6, 0.98),
            };
            alpha.insert(label.to_string(), a);
            alpha_min.insert(label.to_string(), amin);
            alpha_max.insert(label.to_string(), amax);
        }
    }
    Roster {
        schema_version: SchemaVersion::v7(),
        ranking: Ranking {
            alpha,
            alpha_min,
            alpha_max,
            quality_bias_neutral: 0.7,
        },
        clusters,
    }
}

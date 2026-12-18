//! The reconcile loop.
//!
//! One pass:
//!
//! 1. resolve the spec into an [`EffectiveConfig`] (mode defaults + validation)
//! 2. refuse immutable changes against `status.applied*`
//! 3. make sure the IPsec keyfile Secret exists (and rotate it on request)
//!    when IPsec is on, then render and server-side apply
//! 4. reap objects we used to render but no longer do (the keyfile Secret too)
//! 5. observe health and write the conditions back
//!
//! Only the `Network` named `cluster` ([`NETWORK_NAME`]) is reconciled (#46):
//! the render writes fixed `kube-system` names, so a second `Network` would
//! fight the first over the same objects (each requeue undoing the other) and
//! deleting it would garbage-collect the shared install through its owner
//! references. Any other `Network` gets only a `Degraded` condition saying so.
//!
//! Drift-heal comes from watching the objects we own: any modification or
//! deletion of the DaemonSet, Deployment or ConfigMap maps back to the owning
//! `Network` and re-triggers the pass, which re-applies our intent.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use k8s_openapi::api::apps::v1::{DaemonSet, Deployment};
use k8s_openapi::api::core::v1::ConfigMap;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Time;
use kube::runtime::controller::Action;
use kube::runtime::watcher::Config as WatcherConfig;
use kube::runtime::Controller;
use kube::{Api, Client, Resource};
use tracing::{error, info, warn};

use crate::crd::{EncryptionType, Network, NetworkStatus, NETWORK_NAME};
use crate::metrics::{FailureReason, Metrics};
use crate::modes::{resolve_network, EffectiveConfig, NAMESPACE};
use crate::render::Rendered;
use crate::{apply, health, immutable, ipsec, render, status};

/// Resync even when nothing has changed. Catches anything a watch could miss —
/// notably rollout progress, which changes pod status without touching an
/// object we own.
const RESYNC: Duration = Duration::from_secs(60);
/// Backoff after a failed pass.
const RETRY: Duration = Duration::from_secs(15);
/// Faster requeue while we are waiting on cilium-operator to register its CRDs.
const DEFERRED_RETRY: Duration = Duration::from_secs(10);

pub struct Context {
    pub client: Client,
    pub metrics: Arc<Metrics>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid Network spec — {0}")]
    Invalid(#[from] crate::modes::ValidationError),

    #[error("rejected: {0}")]
    Immutable(String),

    #[error(transparent)]
    Apply(#[from] apply::ApplyError),

    #[error("kubernetes: {0}")]
    Kube(#[from] kube::Error),

    #[error(transparent)]
    Ipsec(#[from] ipsec::IpsecError),
}

impl Error {
    fn reason(&self) -> FailureReason {
        match self {
            Error::Invalid(_) => FailureReason::Invalid,
            Error::Immutable(_) => FailureReason::Immutable,
            Error::Apply(_) => FailureReason::Apply,
            Error::Kube(_) => FailureReason::Kube,
            // The keyfile Secret is an object the install needs in place.
            Error::Ipsec(_) => FailureReason::Apply,
        }
    }
}

/// Run the controller until the process is signalled. `metrics` is marked
/// ready here and counts every pass.
pub async fn run(client: Client, metrics: Arc<Metrics>) -> anyhow::Result<()> {
    let networks: Api<Network> = Api::all(client.clone());
    let ctx = Arc::new(Context {
        client: client.clone(),
        metrics: metrics.clone(),
    });

    // Owned objects, watched so drift and deletions self-heal.
    let daemonsets: Api<DaemonSet> = Api::namespaced(client.clone(), NAMESPACE);
    let deployments: Api<Deployment> = Api::namespaced(client.clone(), NAMESPACE);
    let configmaps: Api<ConfigMap> = Api::namespaced(client.clone(), NAMESPACE);

    info!(namespace = NAMESPACE, "starting network-operator");
    metrics.set_ready();

    Controller::new(networks, WatcherConfig::default())
        .owns(daemonsets, WatcherConfig::default())
        .owns(deployments, WatcherConfig::default())
        .owns(configmaps, WatcherConfig::default())
        .run(reconcile_counted, on_error, ctx)
        .for_each(|res| async move {
            match res {
                Ok((obj, _)) => info!(network = %obj.name, "reconciled"),
                Err(e) => warn!(error = %e, "reconcile failed"),
            }
        })
        .await;
    Ok(())
}

/// [`reconcile`], counted into the `/metrics` listener.
async fn reconcile_counted(net: Arc<Network>, ctx: Arc<Context>) -> Result<Action, Error> {
    let started = Instant::now();
    let result = reconcile(net, ctx.clone()).await;
    let took = started.elapsed().as_micros() as u64;
    match &result {
        Ok(_) => ctx
            .metrics
            .record_success(chrono::Utc::now().timestamp(), took),
        Err(e) => ctx.metrics.record_failure(e.reason(), took),
    }
    result
}

async fn reconcile(net: Arc<Network>, ctx: Arc<Context>) -> Result<Action, Error> {
    let name = net.meta().name.clone().unwrap_or_default();
    let generation = net.meta().generation.unwrap_or(0);
    let previous = net.status.clone().unwrap_or_default();

    // 0. the singleton only: never render, apply, reap or own anything for
    // another Network.
    if !is_singleton(&name) {
        warn!(network = %name, "ignored: only the Network named {NETWORK_NAME} is reconciled");
        let mut next = previous.clone();
        next.conditions =
            health::not_the_cluster_network(&previous.conditions, &name, generation, &now());
        next.observed_generation = Some(generation);
        // Unchanged status is not rewritten, so the write cannot re-trigger us.
        if next != previous {
            status::write(&ctx.client, &name, &next).await?;
        }
        return Ok(Action::await_change());
    }

    // 1. resolve
    let cfg = match resolve_network(&net) {
        Ok(cfg) => cfg,
        Err(e) => {
            // A spec we cannot resolve is a user error, not a transient one:
            // record it and stop rather than hot-looping on it.
            // The spec did not resolve, so whether envoy is wanted is unknown;
            // leave it out of the rollup rather than guess.
            report_failure(&ctx, &name, &previous, generation, false, &e.to_string()).await?;
            return Err(Error::Invalid(e));
        }
    };

    // 2. refuse changes that cannot be made under a live dataplane
    let violations = immutable::check(&cfg, net.status.as_ref());
    if !violations.is_empty() {
        let message = violations
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join("; ");
        report_failure(&ctx, &name, &previous, generation, cfg.envoy, &message).await?;
        return Err(Error::Immutable(message));
    }

    // 3. apply. The keyfile Secret first: the agent pods mount it and would
    // sit in ContainerCreating until it exists.
    let ipsec_wait = if cfg.encryption == EncryptionType::Ipsec {
        let requested = net
            .meta()
            .annotations
            .as_ref()
            .and_then(|a| a.get(ipsec::ROTATE_ANNOTATION))
            .map(String::as_str);
        match ipsec::reconcile(&ctx.client, &cfg, requested).await {
            Ok(wait) => wait,
            Err(e) => {
                report_failure(
                    &ctx,
                    &name,
                    &previous,
                    generation,
                    cfg.envoy,
                    &e.to_string(),
                )
                .await?;
                return Err(Error::Ipsec(e));
            }
        }
    } else {
        None
    };
    let objects = render::render(&cfg);
    let deferred = match apply::apply_all(&ctx.client, &objects).await {
        Ok(deferred) => deferred,
        Err(e) => {
            report_failure(
                &ctx,
                &name,
                &previous,
                generation,
                cfg.envoy,
                &e.to_string(),
            )
            .await?;
            return Err(Error::Apply(e));
        }
    };

    // 4. reap what this config no longer wants
    reap(&ctx, &cfg, &objects).await?;

    // 5. observe and report
    let snapshot = health::observe(&ctx.client, deferred.clone(), cfg.envoy).await?;

    let mut next = previous.clone();
    next.conditions = health::conditions(&previous.conditions, &snapshot, generation, &now());
    next.observed_generation = Some(generation);
    immutable::applied_from(&cfg, &mut next);
    status::write(&ctx.client, &name, &next).await?;

    let next_pass = if deferred.is_empty() {
        RESYNC
    } else {
        DEFERRED_RETRY
    };
    // A held-back key rotation goes ahead as soon as its window has passed.
    Ok(Action::requeue(
        ipsec_wait.map_or(next_pass, |w| w.min(next_pass)),
    ))
}

/// Delete objects a previous config rendered but this one does not — otherwise
/// turning BGP off would leave the peering CRs behind, still advertising.
async fn reap(ctx: &Context, cfg: &EffectiveConfig, keep: &[Rendered]) -> Result<(), Error> {
    let wanted: Vec<String> = keep.iter().map(|r| r.id()).collect();
    for candidate in render::reapable(cfg) {
        if !wanted.contains(&candidate.id()) {
            info!(object = %candidate.id(), "removing — no longer part of the desired config");
            apply::delete_one(&ctx.client, &candidate).await?;
        }
    }
    // Not rendered (its key is random), so not in `reapable`: IPsec off
    // deletes the keyfile Secret, if this operator made it.
    if cfg.encryption != EncryptionType::Ipsec {
        ipsec::remove(&ctx.client).await?;
    }
    Ok(())
}

/// Record a `Degraded` reason without touching `applied*` — the install on the
/// cluster is unchanged, so the immutability baseline must not move.
async fn report_failure(
    ctx: &Context,
    name: &str,
    previous: &NetworkStatus,
    generation: i64,
    envoy: bool,
    message: &str,
) -> Result<(), Error> {
    error!(network = %name, %message, "reconcile failed");
    // Still report on whatever is running — a bad spec edit does not stop the
    // installed dataplane, and Available should keep saying so.
    let mut snapshot = health::observe(&ctx.client, Vec::new(), envoy)
        .await
        .unwrap_or_default();
    snapshot.failure = Some(message.to_string());

    let mut next = previous.clone();
    next.conditions = health::conditions(&previous.conditions, &snapshot, generation, &now());
    next.observed_generation = Some(generation);
    status::write(&ctx.client, name, &next).await?;
    Ok(())
}

/// Whether this `Network` is the one the operator reconciles.
fn is_singleton(name: &str) -> bool {
    name == NETWORK_NAME
}

fn on_error(_net: Arc<Network>, _err: &Error, _ctx: Arc<Context>) -> Action {
    Action::requeue(RETRY)
}

fn now() -> Time {
    Time(chrono::Utc::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_network_named_cluster_is_reconciled() {
        assert!(is_singleton("cluster"));
        for other in ["", "second", "Cluster", "cluster-2", "default"] {
            assert!(!is_singleton(other), "{other:?} must not drive the install");
        }
    }
}

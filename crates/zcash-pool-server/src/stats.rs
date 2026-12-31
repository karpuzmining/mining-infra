//! Lightweight JSON stats for a home dashboard.
//!
//! Serves `GET /stats` with per-worker hashrate, share counts, best share
//! difficulty, blocks found, and the current template height.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;

use hyper::service::{make_service_fn, service_fn};
use hyper::{Body, Method, Request, Response, Server, StatusCode};
use serde::Serialize;
use tokio::sync::RwLock;
use tracing::{error, info};

/// Per-worker counters kept in memory for the stats endpoint.
#[derive(Debug, Clone, Default)]
struct WorkerCounters {
    accepted: u64,
    rejected: u64,
    best_share_difficulty: f64,
    blocks_found: u64,
}

/// Snapshot returned by `GET /stats`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct StatsSnapshot {
    pub mode: String,
    pub template_height: Option<u64>,
    pub connected_workers: usize,
    pub blocks_found: u64,
    pub workers: Vec<WorkerSnapshot>,
}

/// One worker row in [`StatsSnapshot`].
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct WorkerSnapshot {
    pub name: String,
    pub hashrate_sol_s: f64,
    pub accepted: u64,
    pub rejected: u64,
    pub best_share_difficulty: f64,
    pub blocks_found: u64,
}

/// In-memory stats collector.
#[derive(Debug, Default)]
pub struct StatsCollector {
    inner: RwLock<StatsInner>,
}

#[derive(Debug, Default)]
struct StatsInner {
    template_height: Option<u64>,
    blocks_found: u64,
    workers: HashMap<String, WorkerCounters>,
}

impl StatsCollector {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn set_template_height(&self, height: u64) {
        self.inner.write().await.template_height = Some(height);
    }

    pub async fn record_accepted(&self, worker: &str, achieved_difficulty: Option<f64>) {
        let mut inner = self.inner.write().await;
        let entry = inner.workers.entry(worker.to_string()).or_default();
        entry.accepted += 1;
        if let Some(difficulty) = achieved_difficulty
            && difficulty.is_finite()
            && difficulty > entry.best_share_difficulty
        {
            entry.best_share_difficulty = difficulty;
        }
    }

    pub async fn record_rejected(&self, worker: &str) {
        let mut inner = self.inner.write().await;
        inner
            .workers
            .entry(worker.to_string())
            .or_default()
            .rejected += 1;
    }

    pub async fn record_block(&self, worker: &str) {
        let mut inner = self.inner.write().await;
        inner.blocks_found += 1;
        inner
            .workers
            .entry(worker.to_string())
            .or_default()
            .blocks_found += 1;
    }

    pub async fn snapshot(
        &self,
        mode: &str,
        connected_workers: usize,
        hashrates: &HashMap<String, f64>,
    ) -> StatsSnapshot {
        let inner = self.inner.read().await;
        let mut names: Vec<String> = inner.workers.keys().cloned().collect();
        for name in hashrates.keys() {
            if !inner.workers.contains_key(name) {
                names.push(name.clone());
            }
        }
        names.sort();
        names.dedup();

        let workers = names
            .into_iter()
            .map(|name| {
                let counters = inner.workers.get(&name).cloned().unwrap_or_default();
                WorkerSnapshot {
                    hashrate_sol_s: hashrates.get(&name).copied().unwrap_or(0.0),
                    name,
                    accepted: counters.accepted,
                    rejected: counters.rejected,
                    best_share_difficulty: counters.best_share_difficulty,
                    blocks_found: counters.blocks_found,
                }
            })
            .collect();

        StatsSnapshot {
            mode: mode.to_string(),
            template_height: inner.template_height,
            connected_workers,
            blocks_found: inner.blocks_found,
            workers,
        }
    }
}

/// Serve `GET /stats` until the process exits.
pub async fn start_stats_server<F, Fut>(addr: SocketAddr, snapshot: F)
where
    F: Fn() -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = StatsSnapshot> + Send + 'static,
{
    let make_svc = make_service_fn(move |_| {
        let snapshot = snapshot.clone();
        async move {
            Ok::<_, Infallible>(service_fn(move |req| {
                let snapshot = snapshot.clone();
                async move { handle(req, snapshot).await }
            }))
        }
    });

    info!("Stats server listening on {}", addr);
    if let Err(e) = Server::bind(&addr).serve(make_svc).await {
        error!("Stats server error: {}", e);
    }
}

async fn handle<F, Fut>(req: Request<Body>, snapshot: F) -> Result<Response<Body>, Infallible>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = StatsSnapshot>,
{
    if req.method() != Method::GET || req.uri().path() != "/stats" {
        return Ok(Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from(r#"{"error":"not found"}"#))
            .unwrap());
    }

    let body = serde_json::to_string(&snapshot().await)
        .unwrap_or_else(|_| r#"{"error":"stats serialization failed"}"#.to_string());
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(hyper::header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .unwrap())
}

/// Shared handle used by the pool server.
pub type SharedStats = Arc<StatsCollector>;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn snapshot_tracks_shares_best_difficulty_and_blocks() {
        let stats = StatsCollector::new();
        stats.set_template_height(42).await;
        stats.record_accepted("rig-a", Some(8.0)).await;
        stats.record_accepted("rig-a", Some(12.5)).await;
        stats.record_rejected("rig-a").await;
        stats.record_block("rig-a").await;
        stats.record_accepted("rig-b", Some(3.0)).await;

        let mut hashrates = HashMap::new();
        hashrates.insert("rig-a".to_string(), 100.0);
        let snap = stats.snapshot("solo", 2, &hashrates).await;

        assert_eq!(snap.mode, "solo");
        assert_eq!(snap.template_height, Some(42));
        assert_eq!(snap.connected_workers, 2);
        assert_eq!(snap.blocks_found, 1);
        assert_eq!(snap.workers.len(), 2);
        assert_eq!(snap.workers[0].name, "rig-a");
        assert_eq!(snap.workers[0].accepted, 2);
        assert_eq!(snap.workers[0].rejected, 1);
        assert_eq!(snap.workers[0].best_share_difficulty, 12.5);
        assert_eq!(snap.workers[0].blocks_found, 1);
        assert_eq!(snap.workers[0].hashrate_sol_s, 100.0);
    }
}

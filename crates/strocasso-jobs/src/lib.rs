//! # strocasso-jobs
//!
//! 长任务句柄 + 事件总线（v0.6 §5.6）。
//! A1b：查询/产物型 job（render/export），幂等 spawn。
//! A2：变更型 job（C-05）——worker 异步产出 ops，完成时经 kernel 三分支验证；
//! 产物无论提交与否均存档于 job 结果。

pub mod sidecar;

use serde_json::Value;
use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;
use strocasso_kernel::{Kernel, MutationSpec, Op};
use strocasso_types::{
    Event, EventSink, Job, JobId, JobKind, JobStatus, MutationBlock, Provenance,
};
use tokio::sync::{broadcast, Mutex};

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<Event>,
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        Self { tx }
    }
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventSink for EventBus {
    fn emit(&self, event: Event) {
        let _ = self.tx.send(event);
    }
}

struct Record {
    job: Job,
    result: Option<Value>,
}

#[derive(Clone)]
pub struct JobManager {
    inner: Arc<Mutex<Inner>>,
    pub events: EventBus,
}

#[derive(Default)]
struct Inner {
    jobs: BTreeMap<JobId, Record>,
    idem: BTreeMap<String, JobId>,
    counter: u64,
}

impl JobManager {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner::default())),
            events: EventBus::new(),
        }
    }

    async fn register(
        &self,
        kind: JobKind,
        idem_key: Option<String>,
        mutation: Option<MutationBlock>,
    ) -> (JobId, bool) {
        let mut g = self.inner.lock().await;
        if let Some(k) = &idem_key {
            if let Some(id) = g.idem.get(k) {
                return (id.clone(), false);
            }
        }
        g.counter += 1;
        let id = JobId::from(format!("job_{:04}", g.counter));
        let job = Job {
            job_id: id.clone(),
            kind,
            status: JobStatus::Queued,
            idempotency_key: idem_key.clone(),
            input_hash: None,
            result_ref: None,
            error: None,
            mutation,
            provenance: Provenance::default(),
        };
        g.jobs.insert(id.clone(), Record { job, result: None });
        if let Some(k) = idem_key {
            g.idem.insert(k, id.clone());
        }
        (id, true)
    }

    async fn run<F>(&self, id: JobId, fut: F)
    where
        F: Future<Output = Result<Value, String>> + Send + 'static,
    {
        let inner = self.inner.clone();
        let events = self.events.clone();
        tokio::spawn(async move {
            {
                let mut g = inner.lock().await;
                if let Some(r) = g.jobs.get_mut(&id) {
                    r.job.status = JobStatus::Running;
                }
            }
            events.emit(Event::JobStatus {
                job_id: id.clone(),
                status: JobStatus::Running,
            });
            let outcome = fut.await;
            let mut g = inner.lock().await;
            if let Some(r) = g.jobs.get_mut(&id) {
                match outcome {
                    Ok(v) => {
                        r.job.status = JobStatus::Succeeded;
                        r.job.result_ref = Some("inline".into());
                        r.result = Some(v);
                    }
                    Err(e) => {
                        r.job.status = JobStatus::Failed;
                        r.job.error = Some(serde_json::json!({"error": e}));
                    }
                }
                events.emit(Event::JobStatus {
                    job_id: id,
                    status: r.job.status,
                });
            }
        });
    }

    /// 幂等 spawn：同键返回既有 job。
    pub async fn spawn<F>(&self, kind: JobKind, idem_key: Option<String>, fut: F) -> JobId
    where
        F: Future<Output = Result<Value, String>> + Send + 'static,
    {
        let (id, new) = self.register(kind, idem_key, None).await;
        if new {
            self.run(id.clone(), fut).await;
        }
        id
    }

    /// C-05：变更型 job。pinned 在 spawn 时固定 base+闭包；worker 异步产出 (ops, artifact)；
    /// 完成时 kernel 三分支验证；mutation 块回写 validation/result_commit。
    pub async fn spawn_mutation<F>(
        &self,
        kernel: Arc<Mutex<Kernel>>,
        kind: JobKind,
        pinned: MutationSpec,
        worker: F,
    ) -> JobId
    where
        F: Future<Output = Result<(Vec<Op>, Value), String>> + Send + 'static,
    {
        let block = MutationBlock {
            base_commit: pinned.base_commit.clone(),
            target_regions: vec![],
            dependency_closure: pinned.closure.iter().map(|e| e.to_string()).collect(),
            validation: None,
            result_commit: None,
        };
        let (id, _) = self.register(kind, None, Some(block)).await;
        let inner = self.inner.clone();
        let jid = id.clone();
        let fut = async move {
            let (ops, artifact) = worker.await?;
            let mut spec = pinned;
            spec.ops = ops;
            let outcome = {
                let mut k = kernel.lock().await;
                k.apply_mutation(spec)
            };
            let validation = outcome.validation();
            let result_commit = outcome.tx().and_then(|t| t.result_commit.clone());
            {
                let mut g = inner.lock().await;
                if let Some(r) = g.jobs.get_mut(&jid) {
                    if let Some(m) = r.job.mutation.as_mut() {
                        m.validation = Some(validation);
                        m.result_commit = result_commit.clone();
                    }
                }
            }
            let mut result = serde_json::json!({"validation": validation, "artifact": artifact});
            match &outcome {
                strocasso_kernel::MutationOutcome::StaleRejected { reason } => {
                    result["reason"] = serde_json::json!(reason);
                }
                _ => {
                    result["tx"] = serde_json::to_value(outcome.tx().unwrap()).unwrap();
                }
            }
            Ok(result)
        };
        self.run(id.clone(), fut).await;
        id
    }

    pub async fn status(&self, id: &JobId) -> Option<Job> {
        self.inner.lock().await.jobs.get(id).map(|r| r.job.clone())
    }

    pub async fn result(&self, id: &JobId) -> Option<Value> {
        self.inner
            .lock()
            .await
            .jobs
            .get(id)
            .and_then(|r| r.result.clone())
    }

    pub async fn list(&self) -> Vec<Job> {
        self.inner
            .lock()
            .await
            .jobs
            .values()
            .map(|r| r.job.clone())
            .collect()
    }
}

impl Default for JobManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn idempotent_spawn_and_events() {
        let jm = JobManager::new();
        let mut rx = jm.events.subscribe();
        let a = jm
            .spawn(JobKind::Render, Some("k1".into()), async {
                Ok(serde_json::json!({"png": "x"}))
            })
            .await;
        let b = jm
            .spawn(JobKind::Render, Some("k1".into()), async {
                Ok(serde_json::json!({"png": "y"}))
            })
            .await;
        assert_eq!(a, b, "同幂等键返回同 job");
        let mut done = false;
        for _ in 0..10 {
            if let Ok(Event::JobStatus {
                status: JobStatus::Succeeded,
                ..
            }) = rx.recv().await
            {
                done = true;
                break;
            }
        }
        assert!(done);
        assert_eq!(jm.result(&a).await.unwrap()["png"], "x");
    }
}

//! # strocasso-jobs
//!
//! 长任务句柄 + 事件总线（v0.6 §5.6）。A1b：查询/产物型 job（render/export）。
//! 变更型 job 三分支验证（C-05）在 A2 经 `MutationValidator` 接入。
//! 幂等键去重；状态事件广播；结果内联存储（A2 换对象存储引用）。

use serde_json::Value;
use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;
use strocasso_types::{Event, EventSink, Job, JobId, JobKind, JobStatus, Provenance};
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

    /// 幂等 spawn：同键返回既有 job。fut 产出 JSON 结果或错误字符串。
    pub async fn spawn<F>(&self, kind: JobKind, idem_key: Option<String>, fut: F) -> JobId
    where
        F: Future<Output = Result<Value, String>> + Send + 'static,
    {
        let mut g = self.inner.lock().await;
        if let Some(k) = &idem_key {
            if let Some(id) = g.idem.get(k) {
                return id.clone();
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
            mutation: None,
            provenance: Provenance::default(),
        };
        g.jobs.insert(id.clone(), Record { job, result: None });
        if let Some(k) = idem_key {
            g.idem.insert(k, id.clone());
        }
        let inner = self.inner.clone();
        let events = self.events.clone();
        let jid = id.clone();
        tokio::spawn(async move {
            {
                let mut g = inner.lock().await;
                if let Some(r) = g.jobs.get_mut(&jid) {
                    r.job.status = JobStatus::Running;
                }
            }
            events.emit(Event::JobStatus {
                job_id: jid.clone(),
                status: JobStatus::Running,
            });
            let outcome = fut.await;
            let mut g = inner.lock().await;
            if let Some(r) = g.jobs.get_mut(&jid) {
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
                    job_id: jid,
                    status: r.job.status,
                });
            }
        });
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
        // 等待完成事件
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

//! 事件契约（types 层）：kernel 发射，jobs/REST/WS 消费。
//! 预览事件非权威（C-16）；提交事件携带 commit。

use crate::{CommitId, Diff, ElementId, JobId, JobStatus, Rect, RequestId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    JobStatus {
        job_id: JobId,
        status: JobStatus,
    },
    /// 手势预览：非权威，不产生 commit（C-16）。
    GesturePreview {
        gesture_id: String,
        element_id: ElementId,
        rect: Rect,
    },
    GestureEnded {
        gesture_id: String,
        commit: Option<CommitId>,
    },
    Committed {
        commit: CommitId,
        diff: Diff,
    },
    GateRequired {
        request_id: RequestId,
        op: String,
    },
    Rejected {
        error: Value,
    },
}

/// 事件汇（kernel 持有 Arc<dyn EventSink>；jobs/REST 实现）。
pub trait EventSink: Send + Sync {
    fn emit(&self, event: Event);
}

/// 空汇（A0 默认）。
pub struct NoopSink;

impl EventSink for NoopSink {
    fn emit(&self, _: Event) {}
}

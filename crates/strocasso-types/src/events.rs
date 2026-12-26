//! 事件契约（types 层）：kernel 发射，jobs/REST/WS 消费。
//! 预览事件非权威（C-16）；提交事件携带 commit。

use crate::{CommitId, Diff, ElementId, JobId, JobStatus, Rect, RequestId, Stroke};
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
    /// 审稿 P7.1：笔触向量差流——携带真实几何/样式，客户端增量渲染（无需整帧光栅）。
    /// added/updated 为完整 Stroke（含 control_points/style/z）；removed 为 id。
    StrokeDelta {
        commit: CommitId,
        added: Vec<Stroke>,
        updated: Vec<Stroke>,
        removed: Vec<String>,
    },
    /// 审稿 P7.2：渲染就绪推送——图像主动推给订阅者（人+agent），取代 poll。
    RenderReady {
        commit: CommitId,
        mode: String,
        png_base64: String,
    },
    /// 审稿 P8.1：渐进光栅部分帧（单 commit 内逐批，drawn/total）——看着它长。
    RenderProgress {
        commit: CommitId,
        mode: String,
        png_base64: String,
        drawn: usize,
        total: usize,
    },
    /// 审稿 P9：流式去噪进度帧（Track B diffusion，step/total）。
    DiffusionProgress {
        target: String,
        step: usize,
        total: usize,
        png_base64: Option<String>,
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

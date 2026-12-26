//! Kernel 错误契约（C-14）：结构化、可执行修复建议。

use serde_json::Value;
use strocasso_types::{CommitId, Diff, RequestId};

#[derive(Debug, thiserror::Error)]
pub enum KernelError {
    #[error("base_commit stale (retry-on-stale)")]
    StaleBase {
        current_head: CommitId,
        changes_since_base: Diff,
    },
    #[error("idempotency_key_reuse: key bound to different (actor, scene, ops_hash)")]
    IdempotencyKeyReuse,
    #[error("gate_required")]
    GateRequired {
        request_id: RequestId,
        op: String,
        target: Value,
    },
    #[error("rejected: {explanation}")]
    Rejected {
        explanation: String,
        conflicts: Vec<Value>,
        repair_options: Vec<Value>,
    },
    #[error("evidence stale for current content (C-04): re-measure or explicit override")]
    EvidenceStale { report: String },
    #[error("declared-only cannot freeze (C-12): evidence or explicit override required")]
    DeclaredOnlyFreeze,
    #[error("unknown element: {0}")]
    UnknownElement(String),
    #[error("critic backend unavailable (B0: wire SidecarCritic or StubCritic)")]
    CriticUnavailable,
    #[error("render backend unavailable for raster (critique needs line_only)")]
    RenderUnavailable,
    #[error("CAS conflict")]
    Cas,
    #[error("store locked by another process (single-writer interim until rusqlite #9): {0}")]
    StoreLocked(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("solver: {0}")]
    Solver(#[from] strocasso_solver::SolveError),
    #[error("sanitize: {0}")]
    Sanitize(String),
}

impl KernelError {
    /// 结构化 JSON（MCP/CLI 消费）。
    pub fn to_json(&self) -> Value {
        match self {
            Self::StaleBase {
                current_head,
                changes_since_base,
            } => serde_json::json!({
                "error": "base_commit_stale",
                "current_head": current_head,
                "changes_since_base": changes_since_base,
                "repair_options": ["重读描述后基于 current_head 重规划（retry-on-stale，非 rebase）"]
            }),
            Self::IdempotencyKeyReuse => serde_json::json!({
                "error": "idempotency_key_reuse",
                "repair_options": ["使用新键或原 ops 重试"]
            }),
            Self::GateRequired {
                request_id,
                op,
                target,
            } => serde_json::json!({
                "error": "gate_required", "request_id": request_id, "op": op, "target": target
            }),
            Self::Rejected {
                explanation,
                conflicts,
                repair_options,
            } => serde_json::json!({
                "error": "rejected", "explanation": explanation,
                "conflicts": conflicts, "repair_options": repair_options
            }),
            Self::EvidenceStale { report } => serde_json::json!({
                "error": "evidence_stale", "report": report,
                "repair_options": ["request_critique 重新测量", "显式 override + 理由（审计）"]
            }),
            Self::DeclaredOnlyFreeze => serde_json::json!({
                "error": "declared_only_cannot_freeze",
                "repair_options": ["提供 measured/judged 证据", "override_reason 显式覆盖（审计）"]
            }),
            Self::CriticUnavailable => serde_json::json!({
                "error": "critic_unavailable",
                "repair_options": ["装配 CriticBackend（sidecar 或 stub）后重试"]
            }),
            Self::RenderUnavailable => serde_json::json!({
                "error": "render_unavailable",
                "repair_options": ["装配 RenderBackend 后重试；结构查询不受影响（C-03）"]
            }),
            Self::StoreLocked(path) => serde_json::json!({
                "error": "store_locked", "store": path,
                "repair_options": ["同一 store 单写者（过渡语义，open_questions #9）：经运行中服务的 REST/MCP 接口操作，或停止该服务后重试"]
            }),
            other => serde_json::json!({"error": other.to_string()}),
        }
    }
}

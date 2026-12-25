//! Job 与变更型事务契约（C-05）：pin base + 依赖闭包，三分支验证，不得静默提交。

use crate::{CommitId, ContentKey, JobId, Provenance};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Render,
    Critique,
    Diffusion,
    Export,
    Replay,
    Suppress,
    Generate,
}

impl JobKind {
    /// 变更型 job 需要三分支验证（C-05）。
    pub fn is_mutation(&self) -> bool {
        matches!(self, Self::Diffusion | Self::Suppress | Self::Generate)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

/// C-05 三分支。serde 命名遵循 v0.6.1：reapply_on_new_head（不叫 rebase）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum MutationValidation {
    #[serde(rename = "committed")]
    Committed,
    #[serde(rename = "reapply_on_new_head")]
    ReappliedOnNewHead,
    #[serde(rename = "stale_rejected")]
    StaleRejected,
}

impl MutationValidation {
    /// 提交路径只接受前两者；StaleRejected 不得产生 commit。
    pub fn allows_commit(&self) -> bool {
        matches!(self, Self::Committed | Self::ReappliedOnNewHead)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MutationBlock {
    pub base_commit: CommitId,
    pub target_regions: Vec<String>,
    /// v0.6.1：验证范围是依赖闭包/影响区域，不只目标区域。
    pub dependency_closure: Vec<String>,
    pub validation: Option<MutationValidation>,
    pub result_commit: Option<CommitId>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Job {
    pub job_id: JobId,
    pub kind: JobKind,
    pub status: JobStatus,
    pub idempotency_key: Option<String>,
    pub input_hash: Option<ContentKey>,
    pub result_ref: Option<String>,
    pub error: Option<Value>,
    /// 仅变更型 job 填写；查询/产物型为 None。
    pub mutation: Option<MutationBlock>,
    pub provenance: Provenance,
}

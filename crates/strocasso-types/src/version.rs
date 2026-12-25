//! 版本模型：commit DAG、pinned versions（含字体 pin，C-10）、事务、幂等键（C-06）。

use crate::{canonical::content_key, CommitId, ContentKey, SceneId, TxId, TypesError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Seeds {
    pub jitter: Option<u64>,
    pub prior: Option<u64>,
    pub diffusion: Option<u64>,
}

fn default_solver_rules() -> String {
    "solver_rules_v1".into()
}
fn default_canonical() -> String {
    crate::CANONICAL_VERSION.into()
}

/// 重放确定性前提（C-10）。font_metrics/font_files 为 v0.6.1 新增 pin。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PinnedVersions {
    pub prior: Option<String>,
    pub recognizer: Option<String>,
    pub diffusion: Option<String>,
    /// 字体度量实现版本。
    pub font_metrics: Option<String>,
    /// 字体文件路径 → sha256。
    pub font_files: BTreeMap<String, String>,
    #[serde(default = "default_solver_rules")]
    pub solver_rules: String,
    #[serde(default = "default_canonical")]
    pub canonical: String,
}

impl Default for PinnedVersions {
    fn default() -> Self {
        Self {
            prior: None,
            recognizer: None,
            diffusion: None,
            font_metrics: None,
            font_files: BTreeMap::new(),
            solver_rules: default_solver_rules(),
            canonical: default_canonical(),
        }
    }
}

/// commit DAG 节点。内容权威（C-17）。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Commit {
    pub commit_id: CommitId,
    pub parents: Vec<CommitId>,
    pub branch: String,
    pub tx_id: Option<TxId>,
    pub scene_hash: ContentKey,
    pub seeds: Seeds,
    pub pinned_versions: PinnedVersions,
}

/// C-06：幂等键绑定 (actor, scene, ops_hash)，构造即绑定，无法伪造单字段键。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct IdempotencyKey {
    pub actor: String,
    pub scene: SceneId,
    pub ops_hash: ContentKey,
}

impl IdempotencyKey {
    pub fn new(
        actor: impl Into<String>,
        scene: SceneId,
        ops: &[Value],
    ) -> Result<Self, TypesError> {
        Ok(Self {
            actor: actor.into(),
            scene,
            ops_hash: content_key(ops)?,
        })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Diff {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub moved: Vec<String>,
    pub affected_regions: Vec<String>,
}

/// C-14：原子拒绝 + 冲突解释 + 可执行修复建议。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Rejection {
    pub conflicts: Vec<Value>,
    pub explanation: String,
    pub repair_options: Vec<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TxStatus {
    Committed,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Transaction {
    pub tx_id: TxId,
    pub actor: String,
    pub intent: String,
    pub ops: Vec<Value>,
    pub base_commit: Option<CommitId>,
    pub result_commit: Option<CommitId>,
    pub status: TxStatus,
    pub diff: Diff,
    pub rejection: Option<Rejection>,
    pub idempotency_key: Option<IdempotencyKey>,
}

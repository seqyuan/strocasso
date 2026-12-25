//! 证据库类型（C-01/C-04/C-07/C-10）：内容寻址、追加-only、不入 scene_hash。

use crate::{canonical::content_key, CommitId, ContentKey, ReportId, TypesError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    Computed,
    Measured,
    Judged,
}

/// C-10 重放三分：computed 重算；measured 重算或取回；judged 只取回。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReplayPolicy {
    Recompute,
    Fetch,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EvidenceEntry {
    /// hash(目标内容 + brush + 渲染上下文 + instrument + seed)。
    pub content_key: ContentKey,
    pub target: String,
    pub kind: EvidenceKind,
    pub instrument: String,
    pub seed: Option<u64>,
    pub report_ref: String,
    pub created_at_commit: CommitId,
    pub replay_policy: ReplayPolicy,
}

impl EvidenceEntry {
    /// 构造即校验重放策略（C-10）：judged 必须 fetch，computed 必须 recompute。
    #[allow(clippy::too_many_arguments)] // 契约构造器：参数即证据键要素，拆 builder 反而弱化绑定
    pub fn new(
        content_key: ContentKey,
        target: impl Into<String>,
        kind: EvidenceKind,
        instrument: impl Into<String>,
        seed: Option<u64>,
        report_ref: impl Into<String>,
        created_at_commit: CommitId,
        replay_policy: ReplayPolicy,
    ) -> Result<Self, TypesError> {
        match (kind, replay_policy) {
            (EvidenceKind::Judged, ReplayPolicy::Fetch)
            | (EvidenceKind::Computed, ReplayPolicy::Recompute) => {}
            (EvidenceKind::Judged, _) => return Err(TypesError::JudgedMustFetch),
            (EvidenceKind::Computed, _) => return Err(TypesError::ComputedMustRecompute),
            (EvidenceKind::Measured, _) => {}
        }
        Ok(Self {
            content_key,
            target: target.into(),
            kind,
            instrument: instrument.into(),
            seed,
            report_ref: report_ref.into(),
            created_at_commit,
            replay_policy,
        })
    }
}

/// C-04：证据键 = 内容指纹 + 渲染上下文 + instrument + seed。
pub fn evidence_key(
    fingerprint: &ContentKey,
    render_context: &Value,
    instrument: &str,
    seed: Option<u64>,
) -> Result<ContentKey, TypesError> {
    content_key(&json!({
        "content": fingerprint.to_hex(),
        "render_context": render_context,
        "instrument": instrument,
        "seed": seed,
    }))
}

/// CriticReport：证据不是真理。judged 报告是不可变工件（重放只取回）。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CriticReport {
    pub report_id: ReportId,
    pub content_key: ContentKey,
    pub commit: CommitId,
    pub method: String,
    pub instrument: String,
    pub seed: Option<u64>,
    pub questions: Vec<String>,
    pub answers: Value,
    pub derived: Value,
    pub confidence: Option<f64>,
    pub regions: Vec<String>,
    pub caveats: Vec<String>,
}

//! C-02 四源标签与证据状态（declared 永不冒充 measured）。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// 度量来源四分法。描述与决策依据中四类不得混写。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceTag {
    /// 确定性几何计算（公式版本化）。
    Computed { formula: String },
    /// 识别模型测量（仪器版本化）。
    Measured { instrument: String },
    /// VLM/人工评审（不可变工件，重放只取回）。
    Judged { instrument: String },
    /// actor 声明的意图——不是证据。
    Declared { actor: String },
}

impl SourceTag {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Computed { .. } => "computed",
            Self::Measured { .. } => "measured",
            Self::Judged { .. } => "judged",
            Self::Declared { .. } => "declared",
        }
    }

    pub fn is_declared(&self) -> bool {
        matches!(self, Self::Declared { .. })
    }

    /// C-12：可否作为 freeze 的感知依据（declared 不可，除非显式 override 走另一通道）。
    pub fn admissible_as_freeze_evidence(&self) -> bool {
        matches!(self, Self::Measured { .. } | Self::Judged { .. })
    }
}

/// 描述中逐字段证据状态（含 v0.6.1 降级与 stale 标记）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceStatus {
    Measured,
    Judged,
    DeclaredOnly,
    NotMeasured,
    /// C-03：Render 不可用时的 computed 降级。
    NotComputed,
    /// C-04：证据内容键与当前内容不匹配。
    StaleForCurrentContent,
}

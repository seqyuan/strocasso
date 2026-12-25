//! 闸门类型（C-08）：审批状态机、token claims。agent 不得自签。

use crate::{RequestId, SceneId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalState {
    Pending,
    Approved,
    Denied,
    Expired,
    Revoked,
}

impl ApprovalState {
    /// 穷尽转移表。拒绝也审计（调用方责任）。
    pub fn can_transition_to(&self, next: &Self) -> bool {
        match self {
            Self::Pending => matches!(
                next,
                Self::Approved | Self::Denied | Self::Expired | Self::Revoked
            ),
            Self::Approved => matches!(next, Self::Revoked | Self::Expired),
            Self::Denied | Self::Expired | Self::Revoked => false,
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Denied | Self::Expired | Self::Revoked)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ApprovalRequest {
    pub request_id: RequestId,
    pub actor: String,
    pub op: String,
    pub target: Value,
    pub scene: SceneId,
    pub commit_range: Option<String>,
    pub state: ApprovalState,
    pub reason: Option<String>,
}

/// token 绑定范围 + 单次 nonce + 短 TTL。策略预授权带 policy_version（可审计）。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct GateTokenClaims {
    pub nonce: String,
    pub actor: String,
    pub op: String,
    pub target: Value,
    pub scene: SceneId,
    pub commit_range: Option<String>,
    pub ttl_secs: u64,
    pub policy_version: Option<String>,
}

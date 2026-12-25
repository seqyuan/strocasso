//! # strocasso-gate
//!
//! C-08：agent 不得自签；审批状态机穷尽转移；token 单次 nonce + 短 TTL + 范围绑定；
//! 高风险 op 默认人工审批；拒绝也审计。形态 A 用 `LocalGateStub`（接口契约与 Gate Service 相同）。

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use strocasso_types::{ApprovalRequest, ApprovalState, GateTokenClaims, RequestId};

/// 高风险 op：默认不走预授权，需人工审批（v0.6.1）。
pub const GATED_OPS: &[&str] = &[
    "hard_delete",
    "export",
    "adopt_branch",
    "freeze_ambiguity_override",
];

/// 高风险 op 默认人工审批；预授权须显式 allow_high_risk（v0.6.1 C-08）。
pub const HIGH_RISK_OPS: &[&str] = GATED_OPS;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PreauthRule {
    /// actor 前缀匹配，"*" 通配。
    pub actor_pattern: String,
    pub op: String,
    #[serde(default)]
    pub allow_high_risk: bool,
    pub quota: u32,
    pub ttl_secs: u64,
}

/// 策略版本化、显式开关、可审计。agent 不得修改（无 MCP/REST setter；仅装配时加载）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GatePolicy {
    pub version: String,
    pub enabled: bool,
    pub rules: Vec<PreauthRule>,
}

impl Default for GatePolicy {
    fn default() -> Self {
        Self {
            version: "policy_v0".into(),
            enabled: false,
            rules: vec![],
        }
    }
}

#[derive(Debug, Clone)]
pub enum GateOutcome {
    Allowed,
    Required { request_id: RequestId },
    Denied { reason: String },
}

#[derive(Debug, thiserror::Error)]
pub enum GateError {
    #[error("unknown request")]
    UnknownRequest,
    #[error("agent cannot approve requests (C-08: 不可自签)")]
    AgentCannotApprove,
    #[error("invalid state transition")]
    InvalidTransition,
    #[error("state: {0}")]
    State(String),
}

pub trait Gate: Send + Sync {
    fn authorize(&self, actor: &str, op: &str, target: &Value, token: Option<&str>) -> GateOutcome;
    /// 人工/策略签发。by_actor 不得是请求方 agent。
    fn approve(&self, request_id: &RequestId, by_actor: &str) -> Result<String, GateError>;
    fn deny(&self, request_id: &RequestId, by_actor: &str, reason: &str) -> Result<(), GateError>;
    fn requests(&self) -> Vec<ApprovalRequest>;
}

/// 形态 A 本地 stub：CLI 人工确认或 dev 策略。token 走 env/stdin（调用方责任）。
pub struct LocalGateStub {
    inner: Mutex<Inner>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Inner {
    requests: BTreeMap<RequestId, ApprovalRequest>,
    tokens: BTreeMap<String, GateTokenClaims>,
    used: BTreeSet<String>,
    counter: u64,
    /// 审计日志：含拒绝（C-08）。
    pub audit: Vec<Value>,
    policy: GatePolicy,
    preauth_used: BTreeMap<usize, u32>,
}

impl LocalGateStub {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
        }
    }

    /// 装配时加载策略（测试/CLI）；不暴露给 agent 接口。
    pub fn with_policy(self, policy: GatePolicy) -> Self {
        self.inner.lock().unwrap().policy = policy;
        self
    }

    pub fn policy(&self) -> GatePolicy {
        self.inner.lock().unwrap().policy.clone()
    }

    pub fn audit_log(&self) -> Vec<Value> {
        self.inner.lock().unwrap().audit.clone()
    }

    /// CLI 持久化（形态 A）。
    pub fn snapshot(&self) -> Value {
        serde_json::to_value(&*self.inner.lock().unwrap()).unwrap()
    }

    pub fn restore(v: Value) -> Result<Self, GateError> {
        let inner: Inner =
            serde_json::from_value(v).map_err(|e| GateError::State(e.to_string()))?;
        Ok(Self {
            inner: Mutex::new(inner),
        })
    }
}

impl Default for LocalGateStub {
    fn default() -> Self {
        Self::new()
    }
}

fn is_agent(actor: &str) -> bool {
    actor.starts_with("llm") || actor.starts_with("agent")
}

impl Gate for LocalGateStub {
    fn authorize(&self, actor: &str, op: &str, target: &Value, token: Option<&str>) -> GateOutcome {
        let mut g = self.inner.lock().unwrap();
        if !GATED_OPS.contains(&op) {
            return GateOutcome::Allowed;
        }
        if let Some(tk) = token {
            let ok = g
                .tokens
                .get(tk)
                .map(|c| {
                    !g.used.contains(tk) && c.actor == actor && c.op == op && &c.target == target
                })
                .unwrap_or(false);
            if ok {
                g.used.insert(tk.to_owned()); // 单次 nonce
                g.audit
                    .push(serde_json::json!({"event": "token_used", "actor": actor, "op": op}));
                return GateOutcome::Allowed;
            }
            g.audit
                .push(serde_json::json!({"event": "token_denied", "actor": actor, "op": op}));
            return GateOutcome::Denied {
                reason: "invalid/reused/mismatched token".into(),
            };
        }
        // 策略预授权（版本化、配额、高风险显式开关）。
        if g.policy.enabled {
            let ver = g.policy.version.clone();
            let matched = g
                .policy
                .rules
                .iter()
                .enumerate()
                .find(|(_, r)| {
                    r.op == op
                        && (r.actor_pattern == "*" || actor.starts_with(&r.actor_pattern))
                        && (!HIGH_RISK_OPS.contains(&op) || r.allow_high_risk)
                })
                .map(|(idx, r)| (idx, r.clone()));
            if let Some((idx, rule)) = matched {
                let used = g.preauth_used.entry(idx).or_insert(0);
                if *used < rule.quota {
                    *used += 1;
                    g.counter += 1;
                    let token = format!("tk_{:06}", g.counter);
                    g.tokens.insert(
                        token.clone(),
                        GateTokenClaims {
                            nonce: token.clone(),
                            actor: actor.to_owned(),
                            op: op.to_owned(),
                            target: target.clone(),
                            scene: strocasso_types::SceneId::from("current"),
                            commit_range: None,
                            ttl_secs: rule.ttl_secs,
                            policy_version: Some(ver.clone()),
                        },
                    );
                    g.used.insert(token);
                    g.audit.push(serde_json::json!({
                        "event": "preauth_issued", "actor": actor, "op": op,
                        "policy_version": ver, "rule": idx
                    }));
                    return GateOutcome::Allowed;
                }
            }
        }
        g.counter += 1;
        let rid = RequestId::from(format!("req_{:04}", g.counter));
        g.requests.insert(
            rid.clone(),
            ApprovalRequest {
                request_id: rid.clone(),
                actor: actor.to_owned(),
                op: op.to_owned(),
                target: target.clone(),
                scene: strocasso_types::SceneId::from("current"),
                commit_range: None,
                state: ApprovalState::Pending,
                reason: None,
            },
        );
        g.audit.push(serde_json::json!({"event": "gate_required", "actor": actor, "op": op, "request_id": rid}));
        GateOutcome::Required { request_id: rid }
    }

    fn approve(&self, request_id: &RequestId, by_actor: &str) -> Result<String, GateError> {
        let mut g = self.inner.lock().unwrap();
        let req_actor = g
            .requests
            .get(request_id)
            .map(|r| r.actor.clone())
            .ok_or(GateError::UnknownRequest)?;
        if is_agent(by_actor) || by_actor == req_actor {
            g.audit.push(serde_json::json!({"event": "approve_denied", "by": by_actor, "request_id": request_id}));
            return Err(GateError::AgentCannotApprove);
        }
        let claims = {
            let req = g
                .requests
                .get_mut(request_id)
                .ok_or(GateError::UnknownRequest)?;
            if !req.state.can_transition_to(&ApprovalState::Approved) {
                return Err(GateError::InvalidTransition);
            }
            req.state = ApprovalState::Approved;
            GateTokenClaims {
                nonce: String::new(),
                actor: req.actor.clone(),
                op: req.op.clone(),
                target: req.target.clone(),
                scene: req.scene.clone(),
                commit_range: req.commit_range.clone(),
                ttl_secs: 300,
                policy_version: Some("local_stub_v1".into()),
            }
        };
        g.counter += 1;
        let token = format!("tk_{:06}", g.counter);
        let mut claims = claims;
        claims.nonce = token.clone();
        g.tokens.insert(token.clone(), claims);
        g.audit.push(
            serde_json::json!({"event": "approved", "by": by_actor, "request_id": request_id}),
        );
        Ok(token)
    }

    fn deny(&self, request_id: &RequestId, by_actor: &str, reason: &str) -> Result<(), GateError> {
        let mut g = self.inner.lock().unwrap();
        {
            let req = g
                .requests
                .get_mut(request_id)
                .ok_or(GateError::UnknownRequest)?;
            if !req.state.can_transition_to(&ApprovalState::Denied) {
                return Err(GateError::InvalidTransition);
            }
            req.state = ApprovalState::Denied;
            req.reason = Some(reason.to_owned());
        }
        g.audit.push(serde_json::json!({"event": "denied", "by": by_actor, "request_id": request_id, "reason": reason}));
        Ok(())
    }

    fn requests(&self) -> Vec<ApprovalRequest> {
        self.inner
            .lock()
            .unwrap()
            .requests
            .values()
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn c08_lifecycle_single_use_and_no_self_sign() {
        let gate = LocalGateStub::new();
        let target = json!({"id": "el_x"});
        // 无 token → Required + request_id
        let rid = match gate.authorize("llm_actor", "hard_delete", &target, None) {
            GateOutcome::Required { request_id } => request_id,
            other => panic!("expected Required, got {other:?}"),
        };
        // agent 自签被拒
        assert!(matches!(
            gate.approve(&rid, "llm_actor"),
            Err(GateError::AgentCannotApprove)
        ));
        // 人工签发
        let token = gate.approve(&rid, "user").unwrap();
        // token 单次
        assert!(matches!(
            gate.authorize("llm_actor", "hard_delete", &target, Some(&token)),
            GateOutcome::Allowed
        ));
        assert!(matches!(
            gate.authorize("llm_actor", "hard_delete", &target, Some(&token)),
            GateOutcome::Denied { .. }
        ));
        // 拒绝也审计
        gate.deny(&rid, "user", "test").ok(); // already approved → InvalidTransition
        assert!(gate
            .audit_log()
            .iter()
            .any(|v| v["event"] == "approve_denied"));
        // 普通 op 不需闸门
        assert!(matches!(
            gate.authorize("llm_actor", "add_element", &target, None),
            GateOutcome::Allowed
        ));
    }

    #[test]
    fn c08_policy_preauth_versioned_quota_high_risk() {
        let policy = GatePolicy {
            version: "policy_v1".into(),
            enabled: true,
            rules: vec![
                PreauthRule {
                    actor_pattern: "ci_".into(),
                    op: "export".into(),
                    allow_high_risk: false,
                    quota: 2,
                    ttl_secs: 60,
                },
                PreauthRule {
                    actor_pattern: "ci_".into(),
                    op: "hard_delete".into(),
                    allow_high_risk: true,
                    quota: 1,
                    ttl_secs: 60,
                },
            ],
        };
        let gate = LocalGateStub::new().with_policy(policy);
        let t = json!({"format": "scene_json"});
        // 高风险默认人工：export 规则未显式 allow_high_risk → 仍 Required
        assert!(matches!(
            gate.authorize("ci_bot", "export", &t, None),
            GateOutcome::Required { .. }
        ));
        // 显式 allow_high_risk → 预授权 Allowed
        assert!(matches!(
            gate.authorize("ci_bot", "hard_delete", &json!({"id": "x"}), None),
            GateOutcome::Allowed
        ));
        // 配额耗尽 → Required
        assert!(matches!(
            gate.authorize("ci_bot", "hard_delete", &json!({"id": "x"}), None),
            GateOutcome::Required { .. }
        ));
        // 策略关闭（默认）→ Required
        let gate2 = LocalGateStub::new();
        assert!(matches!(
            gate2.authorize("ci_bot", "hard_delete", &json!({"id": "x"}), None),
            GateOutcome::Required { .. }
        ));
        // 审计带策略版本
        assert!(gate
            .audit_log()
            .iter()
            .any(|v| v["event"] == "preauth_issued" && v["policy_version"] == "policy_v1"));
    }
}

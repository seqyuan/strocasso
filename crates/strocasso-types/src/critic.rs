//! Critic 契约（types 层，B0 / ADR-0006）：仪器可替换（StubCritic ↔ Python sidecar）。
//! 感知即证据：测量产出 CriticReport → 证据库，不产生 commit、不移动 head（C-07）。
//! 公式版本化：normalized_entropy / recognizability 按 v0.6.1 §8.3（metrics_v1）。

use crate::content_key;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// 内环（识别模型，廉价确定性）/ 外环（VLM 问卷，贵，按触发）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CriticLoop {
    Inner,
    Outer,
}

/// Critic 请求（跨 sidecar 边界：stdin/stdout JSON）。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CriticRequest {
    pub target: String,
    /// line_only 光栅（PNG base64）。
    pub png_base64: String,
    /// 渲染上下文（mode/canvas/versions）——证据键要素（C-04）。
    pub render_context: Value,
    /// 零样本 role 词表（消歧候选）。
    pub roles: Vec<String>,
    pub seed: Option<u64>,
    /// 外环结构化问卷；内环忽略。
    #[serde(default)]
    pub questions: Vec<String>,
}

/// 内环产物：归一化 role 分布（measured）。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Recognition {
    /// Σp = 1；覆盖全词表。
    pub role_probs: BTreeMap<String, f64>,
    /// 仪器版本串（含模型 revision），可重放。
    pub instrument: String,
    /// B0 验收：报告必须带 caveats（域差声明等）。
    pub caveats: Vec<String>,
    #[serde(default)]
    pub raw: Value,
}

/// 外环产物：结构化问卷回答（judged，重放只取回）。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Judgement {
    pub answers: Value,
    pub instrument: String,
    pub confidence: Option<f64>,
    pub caveats: Vec<String>,
}

/// Critic 后端 trait：kernel 定义需求，sidecar 适配器实现，组合根装配。
/// 仿 RenderBackend/DiffusionWorker 先例——进程可合，边界不可合（ADR-0003）。
pub trait CriticBackend: Send + Sync {
    fn recognize(&self, req: &CriticRequest) -> Result<Recognition, String>;
    fn judge(&self, req: &CriticRequest) -> Result<Judgement, String>;
    fn version(&self) -> &str;
}

/// critique 选项（MCP/CLI 共用）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct CritiqueOpts {
    #[serde(default)]
    pub questions: Vec<String>,
    pub seed: Option<u64>,
    /// 缺省由 kernel 派生：stroke 候选 ∪ 场景角色。
    pub roles: Option<Vec<String>>,
}

/// §8.3 多义熵：−Σ p·ln p / ln|roles|，归一化 [0,1]。
/// |roles| ≤ 1 → 0（无多义）；零概率不参与求和；Σp≠1 时防御归一。
pub fn normalized_entropy(probs: &BTreeMap<String, f64>) -> f64 {
    let n = probs.len();
    if n <= 1 {
        return 0.0;
    }
    let positive: Vec<f64> = probs
        .values()
        .copied()
        .filter(|p| p.is_finite() && *p > 0.0)
        .collect();
    let sum: f64 = positive.iter().sum();
    if sum <= 0.0 {
        return 0.0;
    }
    let h: f64 = positive
        .iter()
        .map(|p| {
            let q = p / sum;
            -q * q.ln()
        })
        .sum();
    h / (n as f64).ln()
}

/// 识别度 = max p(role)（§8.4 measured 量）。
pub fn recognizability(probs: &BTreeMap<String, f64>) -> f64 {
    probs
        .values()
        .copied()
        .filter(|p| p.is_finite())
        .fold(0.0, f64::max)
}

/// 确定性 stub 仪器（测试 / 无 sidecar 时的诚实占位）。
/// 分布由请求内容哈希导出——内容敏感、跨进程确定；**不是真实测量**。
pub struct StubCritic;

impl CriticBackend for StubCritic {
    fn recognize(&self, req: &CriticRequest) -> Result<Recognition, String> {
        if req.roles.is_empty() {
            return Err("empty role vocabulary".into());
        }
        let h = content_key(&json!({
            "png": req.png_base64,
            "roles": req.roles,
            "seed": req.seed,
            "render_context": req.render_context,
        }))
        .map_err(|e| e.to_string())?;
        let mut weights: Vec<f64> = Vec::with_capacity(req.roles.len());
        for i in 0..req.roles.len() {
            // 每角色取 4 字节（环形）→ 大端 u32 → 权重 ≥ 1。
            let mut w: u32 = 0;
            for k in 0..4 {
                w = (w << 8) | u32::from(h.0[(i * 4 + k) % 32]);
            }
            weights.push(1.0 + f64::from(w));
        }
        let sum: f64 = weights.iter().sum();
        let role_probs: BTreeMap<String, f64> = req
            .roles
            .iter()
            .zip(weights)
            .map(|(r, w)| (r.clone(), w / sum))
            .collect();
        Ok(Recognition {
            role_probs,
            instrument: "stub_recognizer_v1".into(),
            caveats: vec![
                "stub instrument: deterministic placeholder, not a real measurement (B0 sidecar replaces)".into(),
            ],
            raw: json!({"stub": true}),
        })
    }

    fn judge(&self, req: &CriticRequest) -> Result<Judgement, String> {
        let h = content_key(&json!({
            "png": req.png_base64,
            "questions": req.questions,
            "seed": req.seed,
        }))
        .map_err(|e| e.to_string())?;
        let answers: Vec<Value> = req
            .questions
            .iter()
            .enumerate()
            .map(|(i, q)| {
                json!({"q": q, "answer": h.0[i % 32] % 2 == 0, "stub": true})
            })
            .collect();
        Ok(Judgement {
            answers: json!(answers),
            instrument: "stub_judge_v1".into(),
            confidence: Some(0.5),
            caveats: vec![
                "stub judgement: deterministic placeholder, not a real VLM review".into(),
            ],
        })
    }

    fn version(&self) -> &str {
        "stub_v1"
    }
}

/// PNG → base64（sidecar 边界编码）。
pub fn encode_png_base64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

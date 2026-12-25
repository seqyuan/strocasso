//! Diffusion 契约（types 层）：worker 可替换（A2 stub / Track B GPU sidecar）。
//! C-18：回写只提交内容层；measured/confidence 入证据库。

use crate::Rect;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffusionRequest {
    pub region: Rect,
    pub prompt: String,
    pub base_image_ref: Option<String>,
    pub seed: u64,
    /// 结构引导（stroke 候选），diffusion 不拥有全局布局决策权。
    pub structure_hint: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffusionArtifact {
    pub artifact_ref: String,
    pub png_base64: Option<String>,
    pub metadata: Value,
}

pub trait DiffusionWorker: Send + Sync {
    fn inpaint(&self, req: DiffusionRequest) -> Result<DiffusionArtifact, String>;
    fn version(&self) -> &str;
}

/// A2 确定性 stub：占位产物（真实 GPU worker 在 Track B sidecar）。
pub struct StubDiffusion;

impl DiffusionWorker for StubDiffusion {
    fn inpaint(&self, req: DiffusionRequest) -> Result<DiffusionArtifact, String> {
        Ok(DiffusionArtifact {
            artifact_ref: format!("stub://diffusion/{}", req.seed),
            png_base64: None,
            metadata: serde_json::json!({
                "worker": "stub_v1",
                "seed": req.seed,
                "region": req.region,
                "prompt": req.prompt,
            }),
        })
    }
    fn version(&self) -> &str {
        "stub_v1"
    }
}

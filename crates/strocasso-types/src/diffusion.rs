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

/// 审稿 P9：流式去噪进度帧（step/total）。png_base64 可选（stub 仅元数据，
/// 真实 sidecar 逐 step 解码 latent 推帧）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffusionProgress {
    pub step: usize,
    pub total: usize,
    pub png_base64: Option<String>,
}

pub trait DiffusionWorker: Send + Sync {
    fn inpaint(&self, req: DiffusionRequest) -> Result<DiffusionArtifact, String>;
    fn version(&self) -> &str;
    /// 审稿 P9：流式去噪——逐步回调进度帧。缺省单阶段（无进度，兼容旧 worker）。
    fn inpaint_stream(
        &self,
        req: DiffusionRequest,
        on_progress: &mut dyn FnMut(DiffusionProgress),
    ) -> Result<DiffusionArtifact, String> {
        let _ = on_progress;
        self.inpaint(req)
    }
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
    /// 审稿 P9：stub 流式——发射确定性进度步（诚实占位，无真实光栅）。
    fn inpaint_stream(
        &self,
        req: DiffusionRequest,
        on_progress: &mut dyn FnMut(DiffusionProgress),
    ) -> Result<DiffusionArtifact, String> {
        let total = 4;
        for step in 1..=total {
            on_progress(DiffusionProgress {
                step,
                total,
                png_base64: None,
            });
        }
        self.inpaint(req)
    }
    fn version(&self) -> &str {
        "stub_v1"
    }
}

//! C-05 变更型 job 事务契约：pin base + 依赖闭包；完成时三分支验证。
//! (a) committed  (b) reapply_on_new_head（重验约束，新冲突转 stale）  (c) stale_rejected。
//! 不得静默提交；产物无论提交与否均存档（调用方责任）。
//!
//! C-18：diffusion 回写只提交内容层（source/artifact_ref/provenance/affected_regions）；
//! measured/confidence 不入内容（类型层无字段），调用方另行 evidence.put。

use crate::ops::Op;
use crate::{Kernel, KernelError, TxResult};
use std::collections::BTreeSet;
use strocasso_types::{CommitId, ElementId, MutationValidation, Scene};

#[derive(Debug, Clone)]
pub struct MutationSpec {
    pub actor: String,
    pub intent: String,
    pub base_commit: CommitId,
    /// 依赖闭包：这些元素（及其约束）内容必须未变才可 reapply。
    pub closure: Vec<ElementId>,
    pub ops: Vec<Op>,
}

#[derive(Debug)]
pub enum MutationOutcome {
    Committed(TxResult),
    Reapplied(TxResult),
    StaleRejected { reason: String },
}

impl MutationOutcome {
    pub fn validation(&self) -> MutationValidation {
        match self {
            Self::Committed(_) => MutationValidation::Committed,
            Self::Reapplied(_) => MutationValidation::ReappliedOnNewHead,
            Self::StaleRejected { .. } => MutationValidation::StaleRejected,
        }
    }
    pub fn tx(&self) -> Option<&TxResult> {
        match self {
            Self::Committed(t) | Self::Reapplied(t) => Some(t),
            _ => None,
        }
    }
}

impl Kernel {
    /// 依赖闭包 v2：种子 + 约束引用全传递闭包（BFS 到不动点，与约束 ID 序无关）。
    /// 确定性：BTreeSet 输出升序。
    pub fn dependency_closure(&self, seeds: &[ElementId]) -> Vec<ElementId> {
        let mut set: BTreeSet<ElementId> = seeds.iter().cloned().collect();
        let mut frontier: Vec<ElementId> = set.iter().cloned().collect();
        while let Some(id) = frontier.pop() {
            for c in self.scene().constraints.values() {
                let subj = ElementId::from(c.subject.clone());
                let obj = c.object.clone().map(ElementId::from);
                if subj == id {
                    if let Some(o) = &obj {
                        if set.insert(o.clone()) {
                            frontier.push(o.clone());
                        }
                    }
                }
                if let Some(o) = &obj {
                    if *o == id && set.insert(subj.clone()) {
                        frontier.push(subj.clone());
                    }
                }
            }
        }
        set.into_iter().collect()
    }

    /// 三分支验证 + 应用。reapply 经 apply_ops 重新求解 → 新冲突自动转 stale。
    pub fn apply_mutation(&mut self, spec: MutationSpec) -> MutationOutcome {
        let head = self.head();
        if spec.base_commit == head {
            return match self.apply_ops(&spec.actor, &spec.intent, spec.ops, Some(head), None) {
                Ok(t) => MutationOutcome::Committed(t),
                Err(e) => MutationOutcome::StaleRejected {
                    reason: e.to_json().to_string(),
                },
            };
        }
        let changed = match (
            self.store_snapshot(&spec.base_commit),
            self.store_snapshot(&head),
        ) {
            (Some(b), Some(h)) => closure_changed(b, h, &spec.closure),
            _ => true,
        };
        if changed {
            return MutationOutcome::StaleRejected {
                reason: "dependency closure changed since base_commit".into(),
            };
        }
        match self.apply_ops(&spec.actor, &spec.intent, spec.ops, Some(head), None) {
            Ok(t) => MutationOutcome::Reapplied(t),
            Err(e) => MutationOutcome::StaleRejected {
                reason: format!("reapply revalidation failed: {}", e.to_json()),
            },
        }
    }

    /// C-18：diffusion 回写（单阶段，内容层 only）。
    pub fn diffusion_writeback(
        &mut self,
        worker: &dyn strocasso_types::DiffusionWorker,
        target: &ElementId,
        prompt: &str,
        seed: u64,
    ) -> Result<MutationOutcome, KernelError> {
        self.diffusion_writeback_stream(worker, target, prompt, seed, &mut |_| {})
    }

    /// 审稿 P9：流式 diffusion 回写——逐步回调进度帧，终态内容层回写（C-18）。
    /// measured/confidence 不入内容；source/artifact_ref/provenance/affected_regions 入内容层。
    pub fn diffusion_writeback_stream(
        &mut self,
        worker: &dyn strocasso_types::DiffusionWorker,
        target: &ElementId,
        prompt: &str,
        seed: u64,
        on_progress: &mut dyn FnMut(strocasso_types::DiffusionProgress),
    ) -> Result<MutationOutcome, KernelError> {
        let d = self.describe(strocasso_types::Lod::Full, false);
        let rect = d
            .elements
            .iter()
            .find(|e| &e.id == target)
            .map(|e| {
                let [x, y, w, h] = e.bbox_px;
                strocasso_types::Rect { x, y, w, h }
            })
            .ok_or_else(|| KernelError::UnknownElement(target.to_string()))?;
        let base = self.head();
        let closure = self.dependency_closure(std::slice::from_ref(target));
        let artifact = worker
            .inpaint_stream(
                strocasso_types::DiffusionRequest {
                    region: rect,
                    prompt: prompt.to_owned(),
                    base_image_ref: None,
                    seed,
                    structure_hint: None,
                },
                on_progress,
            )
            .map_err(KernelError::Unsupported)?;
        let payload = serde_json::json!({
            "source": "diffusion",
            "artifact_ref": artifact.artifact_ref,
            "worker": worker.version(),
            "seed": seed,
        });
        let ops = vec![Op::AddElement {
            id: Some(format!("{}_raster", target.0)),
            role: "diffusion_fill".into(),
            kind: Some(strocasso_types::ElementType::RasterLayer),
            parent: Some(target.0.clone()),
            layer: Some("content".into()),
            size: Some(serde_json::json!({"w": rect.w, "h": rect.h})),
            at: Some(serde_json::json!({"x": rect.x, "y": rect.y})),
            text: None,
            fit_content: None,
            style: None,
            payload: Some(payload),
        }];
        let spec = MutationSpec {
            actor: "diffusion_worker".into(),
            intent: format!("diffusion writeback {target}"),
            base_commit: base,
            closure,
            ops,
        };
        Ok(self.apply_mutation(spec))
    }
}

fn closure_changed(
    b: &(Scene, BTreeSet<ElementId>),
    h: &(Scene, BTreeSet<ElementId>),
    closure: &[ElementId],
) -> bool {
    use strocasso_types::canonical_bytes;
    for id in closure {
        match (b.0.elements.get(id), h.0.elements.get(id)) {
            (Some(x), Some(y)) => {
                if canonical_bytes(x).ok() != canonical_bytes(y).ok() {
                    return true;
                }
            }
            _ => return true,
        }
    }
    let cons = |s: &Scene| -> Vec<Vec<u8>> {
        let mut v: Vec<Vec<u8>> = s
            .constraints
            .values()
            .filter(|c| {
                closure
                    .iter()
                    .any(|id| id.0 == c.subject || c.object.as_deref() == Some(id.0.as_str()))
            })
            .filter_map(|c| canonical_bytes(c).ok())
            .collect();
        v.sort();
        v
    };
    cons(&b.0) != cons(&h.0)
}

//! VisualDescription：Kernel 状态投影 ⋈ Render computed ⋈ Evidence 证据（C-03/C-17）。
//! 描述类型可携带测量投影值；内容类型不可（C-01）。

use crate::{
    Canvas, CommitId, ConstraintId, ConstraintStatus, ElementId, ElementState, EvidenceStatus,
    SourceTag, StrokeId, StrokeState,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RenderMode {
    Draft,
    Formal,
    Debug,
    Summary,
    Diff,
    LineOnly,
    AmbiguityOverlay,
    Underdrawing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Lod {
    Relations,
    Regions,
    Full,
}

/// 求解器事实——描述的信息增益核心（反馈信息公理）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SolverFacts {
    pub violated: Vec<ConstraintId>,
    pub underdetermined: Vec<String>,
    pub moved_by_solver: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ElementView {
    pub id: ElementId,
    pub role: String,
    pub layer: String,
    pub z: i64,
    pub region_qualitative: String,
    pub bbox_norm: [f64; 4],
    pub bbox_px: [f64; 4],
    pub visibility: String,
    pub occlusion: String,
    pub constraint_status: ConstraintStatus,
    pub state: ElementState,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct StrokeView {
    pub id: StrokeId,
    pub declared_candidates: Vec<String>,
    /// 以下测量字段是查询时 join 的投影，不入 scene_hash（C-01/C-07）。
    pub measured_ambiguity: Option<f64>,
    /// B0：识别度 = max p(role)（measured join 投影，§8.4）。
    #[serde(default)]
    pub measured_recognizability: Option<f64>,
    pub measurement_source: Option<SourceTag>,
    pub evidence_ref: Option<String>,
    pub evidence_status: EvidenceStatus,
    pub closure_gap: Option<f64>,
    pub cost: f64,
    pub state: StrokeState,
    /// 审稿 P5.2：几何/样式摘要（declared + computed），让 agent 不看图也能推理结构。
    /// 控制点包围盒（归一化 [x,y,w,h]，computed:geometry_v1）。
    #[serde(default)]
    pub bbox_norm: [f64; 4],
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub fill: Option<String>,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub n_ctrl: u64,
    #[serde(default)]
    pub z: i64,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub layer: String,
    /// 审稿 P6.1：subject 为本 stroke 的约束状态折叠（可操控构图）。
    #[serde(default)]
    pub constraint_status: ConstraintStatus,
    /// 审稿 P7.1：几何（客户端增量渲染 / agent 向量推理）。归一化控制点。
    #[serde(default)]
    pub geometry_kind: String,
    #[serde(default)]
    pub control_points: Vec<[f64; 2]>,
    #[serde(default)]
    pub cap: Option<String>,
    #[serde(default)]
    pub join: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EconomyView {
    pub budget: Option<f64>,
    pub spent: f64,
    pub remaining: Option<f64>,
    pub calibration: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Unresolved {
    pub id: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VisualDescription {
    pub render_id: String,
    pub commit: CommitId,
    pub mode: RenderMode,
    pub lod: Lod,
    /// 画布尺寸（UI 适配与坐标换算的单一事实源，审稿 P1.4）。
    pub canvas: Canvas,
    /// 关系优先的自然语言布局摘要。
    pub layout_summary: String,
    pub elements: Vec<ElementView>,
    pub strokes: Vec<StrokeView>,
    pub solver_facts: SolverFacts,
    pub economy: EconomyView,
    pub unresolved: Vec<Unresolved>,
    pub warnings: Vec<String>,
    /// 逐字段来源标签（C-02）。
    pub metric_sources: BTreeMap<String, SourceTag>,
    pub affected_regions: Vec<String>,
}

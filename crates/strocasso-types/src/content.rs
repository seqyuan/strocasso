//! 内容类型（C-01：无 measured/confidence 字段；证据见 evidence.rs）。

use crate::{
    canonical::content_key, CommitId, ConstraintId, ContentKey, ElementId, SceneId, StrokeId, TxId,
    TypesError,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Canvas {
    pub w: f64,
    pub h: f64,
    pub unit: String,
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            w: 1200.0,
            h: 800.0,
            unit: "px".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SceneMode {
    #[default]
    Production,
    Exploration,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProcessVisibility {
    pub ghost: String,
    pub archive: String,
}

impl Default for ProcessVisibility {
    fn default() -> Self {
        Self {
            ghost: "hidden_in_formal".into(),
            archive: "always".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ElementState {
    Placeholder,
    Hypothesis,
    Resolved,
    Frozen,
    Deprecated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StrokeState {
    Hypothesis,
    Resolved,
    Ghost,
    Frozen,
    Deprecated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ElementType {
    Group,
    Shape,
    Text,
    Chart,
    Image,
    RasterLayer,
}

/// 操作来源（审计）。Option 恒序列化为 null，保证 canonical 稳定。
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Provenance {
    #[serde(default)]
    pub tx: Option<TxId>,
    #[serde(default)]
    pub actor: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub prior: Option<String>,
    #[serde(default)]
    pub seed: Option<u64>,
    #[serde(default)]
    pub tier: Option<String>,
    /// C-12：freeze 决策引用的证据报告（决策是内容，证据本身不是）。
    #[serde(default)]
    pub evidence: Vec<crate::ReportId>,
    #[serde(default)]
    pub gate_token: Option<String>,
    #[serde(default)]
    pub job: Option<crate::JobId>,
}

/// 可渲染元素。**无 measured 字段（C-01）。**
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Element {
    pub id: ElementId,
    #[serde(rename = "type")]
    pub kind: ElementType,
    pub parent: Option<ElementId>,
    pub layer: String,
    pub z: i64,
    pub semantic_role: String,
    pub role_description: Option<String>,
    /// 主题解析后的显式值（无运行时隐式继承）。
    pub style_resolved: BTreeMap<String, Value>,
    pub theme_ref: Option<String>,
    /// chart_spec / text / data 等 payload。
    pub payload: Value,
    pub constraints: Vec<ConstraintId>,
    pub state: ElementState,
    /// C-11：图表展开生成元素的来源；用户编辑后标 detached，再生成时幸存。
    #[serde(default)]
    pub generated_from: Option<ElementId>,
    #[serde(default)]
    pub detached: bool,
    pub provenance: Provenance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GeometryKind {
    Bezier,
    Polyline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Closure {
    Open,
    Closed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Geometry {
    #[serde(rename = "type")]
    pub kind: GeometryKind,
    pub control_points: Vec<[f64; 2]>,
    pub closure: Closure,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Dynamics {
    pub speed_profile: String,
    pub pressure_profile: String,
    pub jitter: f64,
    pub breaks: Vec<f64>,
    pub retrace: bool,
    pub overshoot: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Brush {
    pub prior: String,
    pub seed: u64,
}

/// 声明候选：plausibility 是独立可信度，不是分布（不要求和为 1）。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SemanticCandidate {
    pub role: String,
    pub plausibility: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct StrokeIntent {
    pub tension: String,
    pub economy: String,
    pub ambiguity: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EconomyCost {
    pub total: f64,
    pub n_ctrl: u64,
    pub arc_norm: f64,
    pub curv_energy: f64,
}

/// 手势线条。**无 measured 字段（C-01）；证据外置于证据库。**
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Stroke {
    pub id: StrokeId,
    pub geometry: Geometry,
    pub dynamics: Dynamics,
    pub brush: Brush,
    pub semantic_candidates: Vec<SemanticCandidate>,
    pub intent: StrokeIntent,
    pub economy_cost: EconomyCost,
    pub state: StrokeState,
    pub layer: String,
    pub z: i64,
    pub parent: Option<ElementId>,
    pub provenance: Provenance,
}

impl Stroke {
    /// C-04：内容指纹 = hash(geometry + dynamics + brush)。
    /// 证据键再叠加渲染上下文 + instrument + seed（evidence::evidence_key）。
    pub fn content_fingerprint(&self) -> Result<ContentKey, TypesError> {
        content_key(&json!({
            "geometry": self.geometry,
            "dynamics": self.dynamics,
            "brush": self.brush,
        }))
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Required,
    Strong,
    Medium,
    Weak,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConstraintStatus {
    Satisfied,
    Violated,
    Conflicted,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Constraint {
    pub id: ConstraintId,
    #[serde(rename = "type")]
    pub kind: String,
    pub subject: String,
    pub object: Option<String>,
    pub params: Value,
    pub priority: Priority,
    pub stay: bool,
    pub status: ConstraintStatus,
    pub provenance: Provenance,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SpatialIndexMeta {
    pub kind: String,
    pub rebuilt_at: Option<CommitId>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Economy {
    pub global_cost_budget: Option<f64>,
    pub region_budgets: BTreeMap<String, Value>,
}

/// 任务级完成定义。
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Dod {
    pub recognizability_floor: Option<f64>,
    pub required_constraints: Vec<ConstraintId>,
    pub evidence_required: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ThemeMeta {
    pub resolved_at: Option<CommitId>,
}

/// 权威场景状态。内容权威是 commit DAG（C-17）；Scene 是其投影。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Scene {
    pub scene_id: SceneId,
    pub head: Option<CommitId>,
    pub branch: String,
    pub canvas: Canvas,
    pub mode: SceneMode,
    pub process_visibility: ProcessVisibility,
    pub layers: Vec<String>,
    pub elements: BTreeMap<ElementId, Element>,
    pub strokes: BTreeMap<StrokeId, Stroke>,
    pub constraints: BTreeMap<ConstraintId, Constraint>,
    pub themes: BTreeMap<String, ThemeMeta>,
    pub economy: Economy,
    pub spatial_index: SpatialIndexMeta,
    pub semantic_index: BTreeMap<String, Value>,
    pub process_archive: String,
    pub evidence_store: String,
    pub dod: Dod,
}

impl Scene {
    /// C-10：scene_hash 的内容投影——不含 head/branch/scene_id/索引元数据/存储引用（避免循环）。
    pub fn content_value(&self) -> Value {
        json!({
            "canvas": self.canvas,
            "mode": self.mode,
            "process_visibility": self.process_visibility,
            "layers": self.layers,
            "elements": self.elements,
            "strokes": self.strokes,
            "constraints": self.constraints,
            "themes": self.themes,
            "economy": self.economy,
            "dod": self.dod,
        })
    }

    pub fn scene_hash(&self) -> Result<ContentKey, TypesError> {
        content_key(&self.content_value())
    }
}

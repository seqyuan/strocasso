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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StrokeState {
    Hypothesis,
    #[default]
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
#[serde(deny_unknown_fields)]
pub struct Geometry {
    #[serde(rename = "type")]
    pub kind: GeometryKind,
    pub control_points: Vec<[f64; 2]>,
    pub closure: Closure,
}

/// 笔触动力学。全字段可省：中性默认（uniform/0/无断笔），见 `Default`。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Dynamics {
    #[serde(default = "uniform_profile")]
    pub speed_profile: String,
    #[serde(default = "uniform_profile")]
    pub pressure_profile: String,
    #[serde(default)]
    pub jitter: f64,
    #[serde(default)]
    pub breaks: Vec<f64>,
    #[serde(default)]
    pub retrace: bool,
    #[serde(default)]
    pub overshoot: f64,
}

fn uniform_profile() -> String {
    "uniform".into()
}

impl Default for Dynamics {
    fn default() -> Self {
        Self {
            speed_profile: uniform_profile(),
            pressure_profile: uniform_profile(),
            jitter: 0.0,
            breaks: vec![],
            retrace: false,
            overshoot: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Brush {
    #[serde(default = "neutral_prior")]
    pub prior: String,
    #[serde(default)]
    pub seed: u64,
}

fn neutral_prior() -> String {
    "neutral".into()
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            prior: neutral_prior(),
            seed: 0,
        }
    }
}

/// 声明候选：plausibility 是独立可信度，不是分布（不要求和为 1）。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SemanticCandidate {
    pub role: String,
    pub plausibility: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StrokeIntent {
    #[serde(default = "low_level")]
    pub tension: String,
    #[serde(default = "minimal_level")]
    pub economy: String,
    #[serde(default = "low_level")]
    pub ambiguity: String,
}

fn low_level() -> String {
    "low".into()
}

fn minimal_level() -> String {
    "minimal".into()
}

impl Default for StrokeIntent {
    fn default() -> Self {
        Self {
            tension: low_level(),
            economy: minimal_level(),
            ambiguity: low_level(),
        }
    }
}

/// 图元类型（审稿 P2.6）：内核侧展开为闭合 bezier，agent 不再手写四段 cubic。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrimitiveKind {
    Circle,
    Ellipse,
    /// 矩形（反馈修复）：rx/ry = 半宽/半高；展开为 4 段直线 cubic（1+3k=13 控制点）。
    Rect,
}

/// 图元规格（归一化坐标，C-10）。展开几何的权威来源；用户编辑后 detached（C-11）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrimitiveSpec {
    pub kind: PrimitiveKind,
    pub cx: f64,
    pub cy: f64,
    pub rx: f64,
    pub ry: f64,
    /// 旋转角（度；屏幕坐标，正 = 顺时针）。0 时省略序列化，旧 canonical 逐字节不变（C-10）。
    #[serde(default, skip_serializing_if = "rot_is_zero")]
    pub rot: f64,
}

fn rot_is_zero(r: &f64) -> bool {
    *r == 0.0
}

/// 线帽（审稿 P5.1）。None = butt（tiny-skia 默认，旧行为）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LineCap {
    Butt,
    Round,
    Square,
}

impl LineCap {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Butt => "butt",
            Self::Round => "round",
            Self::Square => "square",
        }
    }
}

/// 线连接（审稿 P5.1）。None = miter（tiny-skia 默认，旧行为）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LineJoin {
    Miter,
    Round,
    Bevel,
}

impl LineJoin {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Miter => "miter",
            Self::Round => "round",
            Self::Bevel => "bevel",
        }
    }
}

/// 声明笔触样式（审稿 P2.5）。语义 = declared（C-02）：caller 声明，非测量；
/// 渲染/导出直接消费。默认值保持 geometry_v1 旧行为（#141414 / 2px）。
///
/// 审稿 P5.1：fill 与描边色分离 + 线帽/连接。新字段均 `skip_serializing_if=None`，
/// 未设置时 canonical JSON 与旧版逐字节一致（C-10 重放不变）。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StrokeStyle {
    /// #RRGGBB（op 层校验；渲染/导出白名单兜底，C-15）。
    #[serde(default = "default_stroke_color")]
    pub color: String,
    #[serde(default = "default_stroke_width")]
    pub width: f64,
    /// 闭合填充色：None = 沿用 color（旧行为）；Some("none") = 只描边不填充；
    /// Some(#RRGGBB) = 独立填充色。开放路径忽略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap: Option<LineCap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<LineJoin>,
}

fn default_stroke_color() -> String {
    "#141414".into()
}

fn default_stroke_width() -> f64 {
    2.0
}

impl Default for StrokeStyle {
    fn default() -> Self {
        Self {
            color: default_stroke_color(),
            width: default_stroke_width(),
            fill: None,
            cap: None,
            join: None,
        }
    }
}

/// 几何经济成本。**内核权威推导**（design v0.6.1 §8.3，geometry_v1）：
/// 提交时 caller 供给值被覆盖；SourceTag = computed:geometry_v1（C-02）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EconomyCost {
    #[serde(default)]
    pub total: f64,
    #[serde(default)]
    pub n_ctrl: u64,
    #[serde(default)]
    pub arc_norm: f64,
    #[serde(default)]
    pub curv_energy: f64,
}

/// 公式版本标签（C-02 `computed:<公式版本>`）。
pub const ECONOMY_FORMULA: &str = "geometry_v1";

/// geometry_v1 确定性几何度量（控制多边形近似）。单一事实源：
/// kernel economy 推导与 render computed 共用（design v0.6.1 §8.3）。
pub struct GeomMetrics {
    pub n_ctrl: u64,
    pub closure_gap: f64,
    pub arc_norm: f64,
    pub curv_energy: f64,
}

pub fn geometry_metrics(geom: &Geometry, canvas: &Canvas) -> GeomMetrics {
    let pts = &geom.control_points;
    let n_ctrl = pts.len() as u64;
    if pts.len() < 2 {
        return GeomMetrics {
            n_ctrl,
            closure_gap: 0.0,
            arc_norm: 0.0,
            curv_energy: 0.0,
        };
    }
    let diag = (canvas.w.powi(2) + canvas.h.powi(2)).sqrt();
    let mut len = 0.0;
    let mut turn = 0.0;
    for w in pts.windows(2) {
        len += ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
    }
    for w in pts.windows(3) {
        let a = (w[1][1] - w[0][1]).atan2(w[1][0] - w[0][0]);
        let b = (w[2][1] - w[1][1]).atan2(w[2][0] - w[1][0]);
        let mut d = b - a;
        while d > std::f64::consts::PI {
            d -= 2.0 * std::f64::consts::PI;
        }
        while d < -std::f64::consts::PI {
            d += 2.0 * std::f64::consts::PI;
        }
        turn += d.abs();
    }
    let len_px = len * diag; // 归一化 → 像素近似
    let closure_gap = if geom.closure == Closure::Closed {
        0.0
    } else {
        let d = ((pts[pts.len() - 1][0] - pts[0][0]).powi(2)
            + (pts[pts.len() - 1][1] - pts[0][1]).powi(2))
        .sqrt();
        if len > 0.0 {
            d / len
        } else {
            0.0
        }
    };
    GeomMetrics {
        n_ctrl,
        closure_gap,
        arc_norm: if diag > 0.0 { len_px / diag } else { 0.0 },
        curv_energy: if len_px > 0.0 { turn / len_px } else { 0.0 },
    }
}

impl EconomyCost {
    /// design v0.6.1 §8.3：total = 1 + 0.15·max(0, n_ctrl−4) + 2·arc_norm + 0.5·curv_energy。
    pub fn from_geometry(geom: &Geometry, canvas: &Canvas) -> Self {
        let m = geometry_metrics(geom, canvas);
        Self {
            total: 1.0
                + 0.15 * m.n_ctrl.saturating_sub(4) as f64
                + 2.0 * m.arc_norm
                + 0.5 * m.curv_energy,
            n_ctrl: m.n_ctrl,
            arc_norm: m.arc_norm,
            curv_energy: m.curv_energy,
        }
    }
}

/// 坐标空间（op 层输入便利；canonical 存储恒为归一化，C-10 不变）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CoordinateSpace {
    #[default]
    Normalized,
    Px,
}

/// 手势线条。**无 measured 字段（C-01）；证据外置于证据库。**
/// 最小输入只需 id + geometry；其余字段中性默认（LLM 可操作性，审稿 P1.2）。
/// economy_cost 由内核在提交时权威推导，输入值被覆盖。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Stroke {
    pub id: StrokeId,
    pub geometry: Geometry,
    #[serde(default)]
    pub dynamics: Dynamics,
    #[serde(default)]
    pub brush: Brush,
    /// 声明样式（declared，C-02）；渲染消费 color/width。
    #[serde(default)]
    pub style: StrokeStyle,
    /// C-11：图元展开来源规格；用户编辑后 detached，再生成时幸存。
    #[serde(default)]
    pub primitive: Option<PrimitiveSpec>,
    #[serde(default)]
    pub detached: bool,
    #[serde(default)]
    pub semantic_candidates: Vec<SemanticCandidate>,
    #[serde(default)]
    pub intent: StrokeIntent,
    #[serde(default)]
    pub economy_cost: EconomyCost,
    #[serde(default)]
    pub state: StrokeState,
    #[serde(default = "default_stroke_layer")]
    pub layer: String,
    #[serde(default)]
    pub z: i64,
    #[serde(default)]
    pub parent: Option<ElementId>,
    #[serde(default)]
    pub provenance: Provenance,
}

fn default_stroke_layer() -> String {
    "content".into()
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

    /// 审稿 P6.1：控制点包围盒（px）。空点列 → 零盒。约束寻址与求解基准。
    pub fn bbox_px(&self, canvas: &Canvas) -> [f64; 4] {
        let pts = &self.geometry.control_points;
        if pts.is_empty() {
            return [0.0; 4];
        }
        let (mut x0, mut y0) = (f64::INFINITY, f64::INFINITY);
        let (mut x1, mut y1) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for [x, y] in pts {
            let (px, py) = (x * canvas.w, y * canvas.h);
            x0 = x0.min(px);
            y0 = y0.min(py);
            x1 = x1.max(px);
            y1 = y1.max(py);
        }
        [x0, y0, x1 - x0, y1 - y0]
    }

    /// 审稿 P6.1：锚点（px）。center/first/last/四角。未知锚点 → None。
    /// 约束「轮心=后叉端点」即 coincide(subject_anchor=center, object_anchor=last)。
    pub fn anchor_px(&self, name: &str, canvas: &Canvas) -> Option<[f64; 2]> {
        let [bx, by, bw, bh] = self.bbox_px(canvas);
        let pts = &self.geometry.control_points;
        let scale = |[x, y]: &[f64; 2]| [x * canvas.w, y * canvas.h];
        match name {
            "center" => Some([bx + bw / 2.0, by + bh / 2.0]),
            "first" => pts.first().map(scale),
            "last" => pts.last().map(scale),
            "tl" | "top_left" => Some([bx, by]),
            "tr" | "top_right" => Some([bx + bw, by]),
            "bl" | "bottom_left" => Some([bx, by + bh]),
            "br" | "bottom_right" => Some([bx + bw, by + bh]),
            _ => None,
        }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConstraintStatus {
    #[default]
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

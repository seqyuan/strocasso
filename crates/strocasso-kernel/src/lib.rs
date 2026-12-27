//! # strocasso-kernel
//!
//! 场景权威 + commit DAG + head CAS + apply_ops（原子/幂等/retry-on-stale）+ describe 单源。
//! 契约：C-03/06/07/12/13/14/15/17。依赖铁律：kernel ✗→ render（RenderBackend trait 在此定义）。
//!
//! A0 求解器集成（solver_rules_v1）：每事务重建求解器 + 注入上次解为 stay 目标，
//! 保证跨事务稳定性；增量 live solver 是 A2 优化。重建按 ID 升序 → 确定性。

pub mod chart;
pub mod dag;
pub mod describe;
pub mod error;
pub mod index;
pub mod mutation;
pub mod ops;
pub mod store_db;

pub use describe::RenderBackend;
pub use error::KernelError;
pub use mutation::{MutationOutcome, MutationSpec};
pub use ops::Op;

use dag::{diff_scenes, CommitStore};
use ops::{execute, Effects, ExecCtx};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use strocasso_evidence::EvidenceStore;
use strocasso_fonts::FontMetrics;
use strocasso_gate::{Gate, GateOutcome};
use strocasso_solver::{LayoutSolver, Rect, SolveError, SolveOutcome, MOVE_EPS};
use strocasso_types::*;
use strocasso_types::{Event, EventSink, NoopSink};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TxResult {
    pub tx_id: TxId,
    pub status: TxStatus,
    pub result_commit: Option<CommitId>,
    pub diff: Diff,
    pub solver_facts: SolverFacts,
    pub affected_regions: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub hints: Vec<String>,
    /// 幂等重放时附当前 head，客户端决定是否重规划（C-06）。
    pub current_head: Option<CommitId>,
}

/// Op 联合的自包含 JSON Schema（无 $ref；供 MCP tools/list 暴露，agent 不必翻源码）。
/// rmcp 3.17 依赖 schemars 1.x 而 types 用 0.8，故以 serde_json::Value 桥接。
pub fn op_schema_value() -> Value {
    let settings = schemars::gen::SchemaSettings::draft07().with(|s| {
        s.inline_subschemas = true;
        s.meta_schema = None;
    });
    let root = settings.into_generator().into_root_schema_for::<Op>();
    let mut v = serde_json::to_value(root.schema).expect("Op schema serializes");
    // 每个 op 变体附一条最小可用示例（review：agent 不读源码也能一次写对字段）。
    if let Some(variants) = v.get_mut("oneOf").and_then(Value::as_array_mut) {
        for var in variants {
            let name = var
                .get("properties")
                .and_then(|p| p.get("op"))
                .and_then(|o| o.get("enum"))
                .and_then(|e| e.get(0))
                .and_then(Value::as_str)
                .map(str::to_owned);
            if let Some(name) = name {
                if let Some(ex) = op_example(&name) {
                    var["examples"] = json!([ex]);
                }
            }
        }
    }
    v
}

/// 各 op 的最小示例（schema `examples`，也是 docs 的单一事实源补充）。
fn op_example(op: &str) -> Option<Value> {
    Some(match op {
        "add_element" => json!({"op":"add_element","id":"el_title","role":"title","type":"text",
            "text":"Hello","at":{"x":100,"y":80},"size":{"w":300,"h":60}}),
        "remove_element" => json!({"op":"remove_element","id":"el_title"}),
        "set_constraint" => json!({"op":"set_constraint","id":"c_attach","subject":"wheel",
            "type":"coincide","object":"fork",
            "params":{"subject_anchor":"center","object_anchor":"last"},"priority":"required"}),
        "remove_constraint" => json!({"op":"remove_constraint","id":"c_attach"}),
        "anchor" => json!({"op":"anchor","id":"fork"}),
        "resize" => json!({"op":"resize","id":"el_title","w":300,"h":60}),
        "move" => json!({"op":"move","id":"el_title","dx":10,"dy":-5}),
        "set_style" => json!({"op":"set_style","id":"el_title","style":{"font_size":24}}),
        "set_semantic_role" => json!({"op":"set_semantic_role","id":"el_title","role":"headline"}),
        "placeholder" => json!({"op":"placeholder","id":"el_sky","role":"sky","hint":"背景"}),
        "set_mode" => json!({"op":"set_mode","mode":"production"}),
        "set_canvas" => json!({"op":"set_canvas","w":1000,"h":1000}),
        "freeze" => json!({"op":"freeze","targets":["s_body"],"reason":"定稿",
            "override_reason":"人工确认"}),
        "set_stroke_geometry" => json!({"op":"set_stroke_geometry","id":"s1",
            "control_points":[[0.1,0.1],[0.3,0.05],[0.6,0.15],[0.9,0.1]],
            "coordinate_space":"normalized"}),
        "set_stroke_style" => json!({"op":"set_stroke_style","id":"s1","color":"#141414",
            "width":3,"fill":"#ffffff","cap":"round","join":"round"}),
        "remove_stroke" => json!({"op":"remove_stroke","id":"s1"}),
        "set_z" => json!({"op":"set_z","id":"s1","z":20}),
        "add_stroke" => json!({"op":"add_stroke","coordinate_space":"px","stroke":{
            "id":"s_body","z":10,
            "geometry":{"type":"polyline","closure":"closed",
                "control_points":[[100,100],[300,100],[320,200],[80,200]]},
            "style":{"color":"#141414","width":4,"fill":"#ffffff"}}}),
        "add_primitive" => json!({"op":"add_primitive","id":"head","kind":"ellipse",
            "center":[500,300],"rx":120,"ry":90,"rot":-15,"coordinate_space":"px","z":10,
            "style":{"color":"#141414","width":4,"fill":"#ffffff"}}),
        "set_primitive" => json!({"op":"set_primitive","id":"head","rot":20,"z":15}),
        "set_payload" => json!({"op":"set_payload","id":"el_title","payload":{"text":"Hello"}}),
        "ungroup" => json!({"op":"ungroup","id":"el_group"}),
        "group" => json!({"op":"group","id":"el_group","ids":["el_a","el_b"],"role":"cluster"}),
        _ => return None,
    })
}

/// `validate_ops` / MCP `apply_ops{dry_run:true}` 干跑结果：与 TxResult 同形，
/// 但不提交、不移动 head、不写去重表（改动可安全丢弃）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationReport {
    pub valid: bool,
    pub diff: Diff,
    pub solver_facts: SolverFacts,
    pub affected_regions: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub hints: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "branch_op", rename_all = "snake_case", deny_unknown_fields)]
pub enum BranchOp {
    Branch {
        name: String,
        #[serde(default)]
        from: Option<CommitId>,
    },
    Rollback {
        commit: CommitId,
    },
    /// 撤销最近 n 个 commit（缺省 1）：head 沿 first-parent 回退 n 步；被撤销 head 入 redo 栈。
    UndoLast {
        #[serde(default)]
        steps: Option<u32>,
    },
    /// 重放最近一次 rollback/undo_last（redo 栈由 store 持久化；新提交清空）。
    Redo,
    Adopt {
        branch: String,
        #[serde(default)]
        gate_token: Option<String>,
    },
    Diff {
        a: CommitId,
        b: CommitId,
    },
}

pub struct Kernel {
    scene: Scene,
    anchors: BTreeSet<ElementId>,
    store: CommitStore,
    dedup: BTreeMap<IdempotencyKey, TxResult>,
    evidence: Arc<dyn EvidenceStore>,
    gate: Arc<dyn Gate>,
    fonts: Arc<dyn FontMetrics>,
    /// P3：字体 pin 随 commit 记录（C-10）；历史 commit 保留各自版本。
    pinned: PinnedVersions,
    render: Option<Arc<dyn RenderBackend>>,
    critic: Option<Arc<dyn CriticBackend>>,
    last_outcome: Option<SolveOutcome>,
    touched: BTreeSet<ElementId>,
    tx_counter: u64,
    index: Option<index::SpatialIndex>,
    expansions: BTreeMap<ElementId, chart::ExpansionRec>,
    /// redo 栈：rollback/undo_last 压入被撤销 head；apply_ops 新提交清空。
    redo_stack: Vec<CommitId>,
    events: Arc<dyn EventSink>,
    gestures: BTreeMap<String, GestureSession>,
    gesture_counter: u64,
    /// 审稿 P11：多写者——loaded kernel 持 store 路径，变更经 redb head CAS 自动持久化。
    /// new() 为 None（纯内存，显式 save 落盘）。flock 已移除，redb 写事务跨进程序列化。
    store_dir: Option<std::path::PathBuf>,
}

/// C-16：手势会话。预览非权威；end 时单个 commit。
struct GestureSession {
    actor: String,
    element: ElementId,
    base_commit: CommitId,
    start: Rect,
    preview: Rect,
}

impl Kernel {
    pub fn new(
        scene: Scene,
        fonts: Arc<dyn FontMetrics>,
        evidence: Arc<dyn EvidenceStore>,
        gate: Arc<dyn Gate>,
    ) -> Self {
        let pinned = PinnedVersions {
            font_metrics: Some(fonts.version().to_owned()),
            font_files: fonts.pin().files,
            ..Default::default()
        };
        let store = CommitStore::new(scene.clone(), pinned.clone());
        let head = store.head("main").unwrap();
        let mut k = Self {
            scene,
            anchors: BTreeSet::new(),
            store,
            dedup: BTreeMap::new(),
            evidence,
            gate,
            fonts,
            pinned,
            render: None,
            critic: None,
            last_outcome: None,
            touched: BTreeSet::new(),
            tx_counter: 0,
            index: None,
            expansions: BTreeMap::new(),
            redo_stack: Vec::new(),
            events: Arc::new(NoopSink),
            gestures: BTreeMap::new(),
            gesture_counter: 0,
            store_dir: None,
        };
        k.scene.head = Some(head);
        k
    }

    pub fn with_render(mut self, render: Arc<dyn RenderBackend>) -> Self {
        self.render = Some(render);
        self
    }

    pub fn with_events(mut self, events: Arc<dyn EventSink>) -> Self {
        self.events = events;
        self
    }

    /// B0：注入 Critic 仪器（stub 或 sidecar 适配器，组合根装配）。
    pub fn with_critic(mut self, critic: Arc<dyn CriticBackend>) -> Self {
        self.critic = Some(critic);
        self
    }

    /// B0（ADR-0006）：Critic 测量编排。测量不产生 commit、不移动 head（C-07）；
    /// 报告内容寻址存档（C-04/C-10）；describe 查询时 join（C-03）。
    pub fn request_critique(
        &mut self,
        _actor: &str,
        target: &str,
        loop_kind: CriticLoop,
        opts: CritiqueOpts,
    ) -> Result<CriticReport, KernelError> {
        let fp = ops::target_fingerprint(&self.scene, target)
            .ok_or_else(|| KernelError::UnknownElement(target.to_owned()))?;
        // 先 clone Arc 再变更共享状态（借用检查）。
        let render = self.render.clone().ok_or(KernelError::RenderUnavailable)?;
        let critic = self.critic.clone().ok_or(KernelError::CriticUnavailable)?;
        if self.last_outcome.is_none() {
            let seed = self.seed_values();
            self.last_outcome = self.solve_scene(&self.scene, &self.anchors, &seed).ok();
        }
        let values = self.seed_values();
        let png = render
            .raster(&self.scene, &values, RenderMode::LineOnly)
            .map_err(KernelError::Unsupported)?;
        let roles = match opts.roles {
            Some(r) if !r.is_empty() => r,
            _ => self.default_roles(target),
        };
        if roles.is_empty() {
            return Err(KernelError::Unsupported(
                "no role vocabulary: pass roles or declare semantic_candidates".into(),
            ));
        }
        let head = self.head();
        let pinned = self
            .store
            .commit(&head)
            .map(|c| c.pinned_versions.clone())
            .unwrap_or_default();
        let render_context = json!({
            "mode": "line_only",
            "canvas": [self.scene.canvas.w, self.scene.canvas.h],
            "geometry": "geometry_v1",
            "solver_rules": pinned.solver_rules,
            "font_metrics": pinned.font_metrics,
        });
        let req = CriticRequest {
            target: target.to_owned(),
            png_base64: encode_png_base64(&png),
            render_context: render_context.clone(),
            roles,
            seed: opts.seed,
            questions: opts.questions.clone(),
        };
        let (kind, method, instrument, answers, derived, confidence, mut caveats, replay) =
            match loop_kind {
                CriticLoop::Inner => {
                    let rec = critic.recognize(&req).map_err(KernelError::Unsupported)?;
                    let derived = json!({
                        "recognizability": round6(recognizability(&rec.role_probs)),
                        "ambiguity_entropy": round6(normalized_entropy(&rec.role_probs)),
                        "role_probs": rec.role_probs,
                    });
                    (
                        EvidenceKind::Measured,
                        "recognize",
                        rec.instrument,
                        Value::Null,
                        derived,
                        None,
                        rec.caveats,
                        ReplayPolicy::Recompute,
                    )
                }
                CriticLoop::Outer => {
                    let j = critic.judge(&req).map_err(KernelError::Unsupported)?;
                    (
                        EvidenceKind::Judged,
                        "judge",
                        j.instrument,
                        j.answers,
                        json!({}),
                        j.confidence,
                        j.caveats,
                        ReplayPolicy::Fetch,
                    )
                }
            };
        if caveats.is_empty() {
            caveats.push("instrument caveats unspecified".into());
        }
        let content_key = evidence_key(&fp, &render_context, &instrument, opts.seed)
            .map_err(|e| KernelError::Unsupported(e.to_string()))?;
        let report = CriticReport {
            report_id: ReportId::from(format!("cr_{}", &content_key.to_hex()[..16])),
            content_key,
            commit: head.clone(),
            method: method.to_owned(),
            instrument: instrument.clone(),
            seed: opts.seed,
            questions: opts.questions,
            answers,
            derived,
            confidence,
            regions: self.target_regions(target, &values),
            caveats,
        };
        let report_value =
            serde_json::to_value(&report).map_err(|e| KernelError::Unsupported(e.to_string()))?;
        let entry = EvidenceEntry::new(
            content_key,
            target,
            kind,
            instrument,
            opts.seed,
            format!("object://evidence/{}", content_key.to_hex()),
            head,
            replay,
        )
        .map_err(|e| KernelError::Unsupported(e.to_string()))?;
        // C-07：put 签名不返回 CommitId——测量移动 head 不可表达。
        self.evidence
            .put(entry, report_value, &fp)
            .map_err(|e| KernelError::Unsupported(e.to_string()))?;
        Ok(report)
    }

    /// 默认 role 词表：stroke 消歧候选 ∪ 场景元素角色（去重有序）。
    fn default_roles(&self, target: &str) -> Vec<String> {
        let mut set = BTreeSet::new();
        if let Some(st) = self.scene.strokes.get(&StrokeId::from(target)) {
            for c in &st.semantic_candidates {
                set.insert(c.role.clone());
            }
        }
        for el in self.scene.elements.values() {
            if !el.semantic_role.is_empty() {
                set.insert(el.semantic_role.clone());
            }
        }
        set.into_iter().collect()
    }

    /// 目标定性区域（stroke 控制点 bbox / element 求解矩形）。
    fn target_regions(&self, target: &str, values: &BTreeMap<ElementId, Rect>) -> Vec<String> {
        let c = &self.scene.canvas;
        let rect = if let Some(st) = self.scene.strokes.get(&StrokeId::from(target)) {
            let pts = &st.geometry.control_points;
            if pts.is_empty() {
                None
            } else {
                let min_x = pts.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
                let min_y = pts.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
                let max_x = pts.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
                let max_y = pts.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
                Some(Rect {
                    x: min_x * c.w,
                    y: min_y * c.h,
                    w: (max_x - min_x) * c.w,
                    h: (max_y - min_y) * c.h,
                })
            }
        } else {
            values.get(&ElementId::from(target)).copied()
        };
        rect.map(|r| describe::region_qualitative(&r, c))
            .into_iter()
            .collect()
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// DAG 快照访问（变更型 job 闭包校验用）。
    pub fn store_snapshot(&self, id: &CommitId) -> Option<&(Scene, BTreeSet<ElementId>)> {
        self.store.snapshot(id)
    }

    pub fn head(&self) -> CommitId {
        self.store.head("main").unwrap()
    }

    /// 当前 head commit（含 pinned_versions，C-10 审计）。
    pub fn head_commit(&self) -> Commit {
        self.store.commit(&self.head()).unwrap().clone()
    }

    /// C-15：SVG 导出（经 RenderBackend trait，消毒在 render）。
    pub fn export_svg(&mut self) -> Result<String, KernelError> {
        let render = self.render.clone().ok_or(KernelError::RenderUnavailable)?;
        let d = self.describe(Lod::Full, false);
        let values: BTreeMap<ElementId, Rect> = d
            .elements
            .iter()
            .map(|e| {
                let [x, y, w, h] = e.bbox_px;
                (e.id.clone(), Rect { x, y, w, h })
            })
            .collect();
        render
            .export_svg(&self.scene, &values)
            .map_err(KernelError::Unsupported)
    }

    /// 审稿 P5.3：headless 光栅（agent 的眼睛）。经 RenderBackend trait（mcp ✗→ render）；
    /// 后端未装配 → RenderUnavailable（结构查询不受影响，C-03）。不移动 head（C-17）。
    pub fn render_png(&mut self, mode: RenderMode) -> Result<Vec<u8>, KernelError> {
        self.render_png_sized(mode, None)
    }

    /// 渲染 PNG；`max_px` = 最长边像素上限（缩略图，缺省/None = 原尺寸）。
    pub fn render_png_sized(
        &mut self,
        mode: RenderMode,
        max_px: Option<u32>,
    ) -> Result<Vec<u8>, KernelError> {
        let render = self.render.clone().ok_or(KernelError::RenderUnavailable)?;
        let d = self.describe(Lod::Full, false);
        let values: BTreeMap<ElementId, Rect> = d
            .elements
            .iter()
            .map(|e| {
                let [x, y, w, h] = e.bbox_px;
                (e.id.clone(), Rect { x, y, w, h })
            })
            .collect();
        render
            .raster_sized(&self.scene, &values, mode, max_px)
            .map_err(KernelError::Unsupported)
    }

    /// 审稿 P6.4：commit 日志（main 分支历史，回放时间轴用）。
    pub fn commit_log(&self) -> Vec<CommitId> {
        self.store.log().to_vec()
    }

    /// 审稿 P6.4：历史 commit 的渲染输入（快照场景 + 求解后的元素矩形）。
    /// stroke 几何已含当时平移；元素由约束重新求解。不移动 head（C-17）。
    pub fn snapshot_for_render(
        &mut self,
        commit: &CommitId,
    ) -> Result<(Scene, BTreeMap<ElementId, Rect>), KernelError> {
        let (scene, anchors) = self
            .store
            .snapshot(commit)
            .cloned()
            .ok_or_else(|| KernelError::UnknownElement(commit.to_string()))?;
        let outcome = self
            .solve_scene(&scene, &anchors, &BTreeMap::new())
            .map_err(map_solve_err)?;
        Ok((scene, outcome.values))
    }

    pub fn gate(&self) -> &dyn Gate {
        self.gate.as_ref()
    }

    pub fn evidence(&self) -> &dyn EvidenceStore {
        self.evidence.as_ref()
    }

    fn seed_values(&self) -> BTreeMap<ElementId, Rect> {
        self.last_outcome
            .as_ref()
            .map(|o| o.values.clone())
            .unwrap_or_default()
    }

    /// 审稿 P6.1：stroke 刚性平移回写。平移是每次求解增量（px）→ 归一化后叠加到控制点。
    /// 平移不改变弧长/曲率/控制点数 → economy 不变（无需重推）。
    fn apply_stroke_translations(
        scene: &mut Scene,
        translations: &BTreeMap<StrokeId, [f64; 2]>,
        canvas: &Canvas,
    ) {
        if canvas.w <= 0.0 || canvas.h <= 0.0 {
            return;
        }
        for (sid, [tx, ty]) in translations {
            if tx.abs() <= MOVE_EPS && ty.abs() <= MOVE_EPS {
                continue;
            }
            if let Some(st) = scene.strokes.get_mut(sid) {
                let (dx, dy) = (tx / canvas.w, ty / canvas.h);
                for p in &mut st.geometry.control_points {
                    p[0] += dx;
                    p[1] += dy;
                }
            }
        }
    }

    fn solve_scene(
        &self,
        scene: &Scene,
        anchors: &BTreeSet<ElementId>,
        seed: &BTreeMap<ElementId, Rect>,
    ) -> Result<SolveOutcome, SolveError> {
        let mut sv = LayoutSolver::new(scene.canvas.clone());
        sv.sync_elements(&scene.elements)?;
        // 审稿 P6.1：stroke 以平移自由度接入求解（锚点约束）。
        sv.sync_strokes(&scene.strokes)?;
        for (id, rect) in seed {
            if scene.elements.contains_key(id) {
                sv.seed_values(id, rect)?;
            }
        }
        for id in anchors {
            if scene.elements.contains_key(id) {
                sv.set_anchor(id, true)?;
            } else if scene.strokes.contains_key(&StrokeId::from(id.0.clone())) {
                // 审稿 P6.1：stroke 锚定。
                sv.set_anchor_stroke(&StrokeId::from(id.0.clone()), true)?;
            }
        }
        for c in scene.constraints.values() {
            sv.set_constraint(c, &scene.elements)?;
        }
        sv.solve()
    }

    /// 原子事务：幂等 → base CAS → 工作副本执行 → 求解 → 提交。任何失败状态不变。
    pub fn apply_ops(
        &mut self,
        actor: &str,
        _intent: &str,
        ops: Vec<Op>,
        base: Option<CommitId>,
        idem: Option<IdempotencyKey>,
    ) -> Result<TxResult, KernelError> {
        // C-06：幂等键绑定校验 + 去重。
        let ops_value =
            serde_json::to_value(&ops).map_err(|e| KernelError::Unsupported(e.to_string()))?;
        let ops_hash =
            content_key(&ops_value).map_err(|e| KernelError::Unsupported(e.to_string()))?;
        if let Some(k) = &idem {
            if k.actor != actor || k.scene != self.scene.scene_id || k.ops_hash != ops_hash {
                return Err(KernelError::IdempotencyKeyReuse);
            }
            if let Some(prev) = self.dedup.get(k) {
                let mut r = prev.clone();
                r.current_head = Some(self.head());
                return Ok(r);
            }
        }
        // 审稿 P11：多写者——同步 durable head（外部进程可能已推进）。
        if let Some(dir) = self.store_dir.clone() {
            if let Some(dh) = store_db::durable_head(&dir)? {
                if dh != self.head() {
                    self.reload_from_store()?;
                }
            }
        }
        // retry-on-stale（不叫 rebase）。
        let head = self.head();
        let expected = base.unwrap_or_else(|| head.clone());
        if expected != head {
            let changes = match (self.store.snapshot(&expected), self.store.snapshot(&head)) {
                (Some((a, _)), Some((b, _))) => diff_scenes(a, b),
                _ => Diff::default(),
            };
            return Err(KernelError::StaleBase {
                current_head: head,
                changes_since_base: changes,
            });
        }
        // 工作副本执行。
        let mut working = self.scene.clone();
        let mut working_anchors = self.anchors.clone();
        let values = self.seed_values();
        let ctx = ExecCtx {
            actor,
            fonts: self.fonts.as_ref(),
            gate: self.gate.as_ref(),
            evidence: self.evidence.as_ref(),
            values: &values,
        };
        let fx: Effects = execute(&mut working, &mut working_anchors, &ops, &ctx)?;
        // 求解（重建 + 注入上次解）。
        let mut outcome = self
            .solve_scene(&working, &working_anchors, &values)
            .map_err(map_solve_err)?;
        // A1a：图表展开（两阶段求解；再生成检查约束引用，C-11）。
        let mut warnings: Vec<String> = Vec::new();
        let chart_ids: Vec<ElementId> = working
            .elements
            .values()
            .filter(|e| e.kind == ElementType::Chart)
            .map(|e| e.id.clone())
            .collect();
        let mut expanded = false;
        for cid in chart_ids {
            let bbox = outcome.values.get(&cid).copied().unwrap_or_default();
            let rec = self.expansions.get(&cid).cloned();
            let (changed, mut w) =
                chart::sync_chart(&mut working, &cid, &bbox, rec.as_ref(), self.fonts.as_ref());
            warnings.append(&mut w);
            if changed {
                expanded = true;
                if let Some(h) = working.elements.get(&cid).and_then(chart::chart_spec_hash) {
                    self.expansions
                        .insert(cid.clone(), chart::ExpansionRec { spec_hash: h, bbox });
                }
            }
        }
        self.expansions
            .retain(|id, _| working.elements.contains_key(id));
        if expanded {
            outcome = self
                .solve_scene(&working, &working_anchors, &outcome.values)
                .map_err(map_solve_err)?;
        }
        // 审稿 P6.1：stroke 刚性平移回写控制点（几何即内容；平移不改变 economy）。
        let canvas = working.canvas.clone();
        Self::apply_stroke_translations(&mut working, &outcome.stroke_translations, &canvas);
        // 提交（head CAS）。
        self.tx_counter += 1;
        let tx_id = TxId::from(format!("tx_{:04}", self.tx_counter));
        let commit = self
            .store
            .append(
                "main",
                &head,
                working.clone(),
                working_anchors.clone(),
                tx_id.clone(),
                self.pinned.clone(),
            )
            .map_err(|_| KernelError::Cas)?;
        let old_strokes = self.scene.strokes.clone();
        self.scene = working;
        // 快照卫生：append 只回填它持有的快照克隆（dag.rs）；内存工作副本须同步，
        // 否则持久化/导出的 scene.head 滞后一个 commit。DAG 仍是权威（C-17）。
        self.scene.head = Some(commit.commit_id.clone());
        self.scene.branch = commit.branch.clone();
        self.anchors = working_anchors;
        self.touched = fx.touched.clone();
        self.redo_stack.clear();
        self.last_outcome = Some(outcome.clone());
        self.rebuild_index();

        let mut hints = Vec::new();
        if !outcome.underdetermined.is_empty() {
            hints.push(format!(
                "underdetermined [{}]: 用弱优先级 absolute/relative 约束补自由度，避免与既有 required 关系冲突",
                outcome.underdetermined.join(", ")
            ));
        }
        let mut moved_by_solver: Vec<String> = outcome
            .changed
            .iter()
            .filter(|(id, _)| !fx.touched.contains(id))
            .map(|(id, a)| format!("{id}.{}", a.as_str()))
            .collect();
        // 审稿 P6.1：被动移动的 stroke（过滤本事务触碰者）。
        for sid in &outcome.stroke_changed {
            if !fx.touched.contains(&ElementId::from(sid.0.clone())) {
                moved_by_solver.push(format!("{sid}.translate"));
            }
        }
        let affected_regions: Vec<String> = outcome
            .changed
            .iter()
            .filter_map(|(id, _)| {
                outcome
                    .values
                    .get(id)
                    .map(|r| describe::region_qualitative(r, &self.scene.canvas))
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let result = TxResult {
            tx_id,
            status: TxStatus::Committed,
            result_commit: Some(commit.commit_id),
            diff: Diff {
                added: fx.added,
                removed: fx.removed,
                moved: {
                    let mut m: BTreeSet<String> = outcome
                        .changed
                        .iter()
                        .map(|(id, _)| id.to_string())
                        .collect();
                    m.extend(outcome.stroke_changed.iter().map(|id| id.to_string()));
                    m.into_iter().collect()
                },
                affected_regions: affected_regions.clone(),
            },
            solver_facts: SolverFacts {
                violated: outcome.violated,
                underdetermined: outcome.underdetermined,
                moved_by_solver,
            },
            affected_regions,
            warnings,
            hints,
            current_head: None,
        };
        if let Some(k) = idem {
            self.dedup.insert(k, result.clone());
        }
        // 审稿 P11：多写者 CAS 持久化（含 dedup；事件发射前）。CAS 失败 → reload + retry-on-stale。
        if !self.auto_persist(&head)? {
            self.reload_from_store()?;
            return Err(KernelError::StaleBase {
                current_head: self.head(),
                changes_since_base: Diff::default(),
            });
        }
        self.events.emit(Event::Committed {
            commit: result.result_commit.clone().unwrap(),
            diff: result.diff.clone(),
        });
        // 审稿 P7.1：笔触向量差流（携带真实几何/样式，客户端增量渲染）。
        {
            let new_strokes = &self.scene.strokes;
            let mut added = Vec::new();
            let mut updated = Vec::new();
            let mut removed = Vec::new();
            for (id, st) in new_strokes {
                match old_strokes.get(id) {
                    None => added.push(st.clone()),
                    Some(old) => {
                        let changed = serde_json::to_value(&st.geometry).unwrap()
                            != serde_json::to_value(&old.geometry).unwrap()
                            || serde_json::to_value(&st.style).unwrap()
                                != serde_json::to_value(&old.style).unwrap()
                            || st.z != old.z
                            || st.state != old.state
                            || st.layer != old.layer
                            || st.parent != old.parent;
                        if changed {
                            updated.push(st.clone());
                        }
                    }
                }
            }
            for id in old_strokes.keys() {
                if !new_strokes.contains_key(id) {
                    removed.push(id.0.clone());
                }
            }
            if !added.is_empty() || !updated.is_empty() || !removed.is_empty() {
                self.events.emit(Event::StrokeDelta {
                    commit: result.result_commit.clone().unwrap(),
                    added,
                    updated,
                    removed,
                });
            }
        }
        Ok(result)
    }

    /// 干跑校验（MCP `apply_ops{dry_run:true}` / CLI `apply --dry-run`）：
    /// 在克隆的工作副本上执行 ops + 求解（含图表展开），不提交、不移动 head、
    /// 不写去重表。失败与提交路径返回同一套结构化拒绝（C-14）。
    pub fn validate_ops(
        &self,
        actor: &str,
        ops: &[Op],
        base: Option<CommitId>,
    ) -> Result<ValidationReport, KernelError> {
        let head = self.head();
        if let Some(expected) = base {
            if expected != head {
                let changes = match (self.store.snapshot(&expected), self.store.snapshot(&head)) {
                    (Some((a, _)), Some((b, _))) => diff_scenes(a, b),
                    _ => Diff::default(),
                };
                return Err(KernelError::StaleBase {
                    current_head: head,
                    changes_since_base: changes,
                });
            }
        }
        let mut working = self.scene.clone();
        let mut working_anchors = self.anchors.clone();
        let values = self.seed_values();
        let ctx = ExecCtx {
            actor,
            fonts: self.fonts.as_ref(),
            gate: self.gate.as_ref(),
            evidence: self.evidence.as_ref(),
            values: &values,
        };
        let fx = execute(&mut working, &mut working_anchors, ops, &ctx)?;
        let mut outcome = self
            .solve_scene(&working, &working_anchors, &values)
            .map_err(map_solve_err)?;
        let mut warnings: Vec<String> = Vec::new();
        let chart_ids: Vec<ElementId> = working
            .elements
            .values()
            .filter(|e| e.kind == ElementType::Chart)
            .map(|e| e.id.clone())
            .collect();
        let mut expanded = false;
        for cid in chart_ids {
            let bbox = outcome.values.get(&cid).copied().unwrap_or_default();
            let rec = self.expansions.get(&cid).cloned();
            let (changed, mut w) =
                chart::sync_chart(&mut working, &cid, &bbox, rec.as_ref(), self.fonts.as_ref());
            warnings.append(&mut w);
            if changed {
                expanded = true;
            }
        }
        if expanded {
            outcome = self
                .solve_scene(&working, &working_anchors, &outcome.values)
                .map_err(map_solve_err)?;
        }
        let mut hints = Vec::new();
        if !outcome.underdetermined.is_empty() {
            hints.push(format!(
                "underdetermined [{}]: 用弱优先级 absolute/relative 约束补自由度，避免与既有 required 关系冲突",
                outcome.underdetermined.join(", ")
            ));
        }
        let mut moved_by_solver: Vec<String> = outcome
            .changed
            .iter()
            .filter(|(id, _)| !fx.touched.contains(id))
            .map(|(id, a)| format!("{id}.{}", a.as_str()))
            .collect();
        for sid in &outcome.stroke_changed {
            if !fx.touched.contains(&ElementId::from(sid.0.clone())) {
                moved_by_solver.push(format!("{sid}.translate"));
            }
        }
        let affected_regions: Vec<String> = outcome
            .changed
            .iter()
            .filter_map(|(id, _)| {
                outcome
                    .values
                    .get(id)
                    .map(|r| describe::region_qualitative(r, &working.canvas))
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        Ok(ValidationReport {
            valid: true,
            diff: Diff {
                added: fx.added,
                removed: fx.removed,
                moved: {
                    let mut m: BTreeSet<String> = outcome
                        .changed
                        .iter()
                        .map(|(id, _)| id.to_string())
                        .collect();
                    m.extend(outcome.stroke_changed.iter().map(|id| id.to_string()));
                    m.into_iter().collect()
                },
                affected_regions: affected_regions.clone(),
            },
            solver_facts: SolverFacts {
                violated: outcome.violated,
                underdetermined: outcome.underdetermined,
                moved_by_solver,
            },
            affected_regions,
            warnings,
            hints,
        })
    }

    /// C-16：开始手势（记录基准 commit 与起始矩形）。
    pub fn begin_gesture(
        &mut self,
        actor: &str,
        element: &ElementId,
    ) -> Result<String, KernelError> {
        let d = self.describe(Lod::Full, false);
        let rect = d
            .elements
            .iter()
            .find(|e| &e.id == element)
            .map(|e| {
                let [x, y, w, h] = e.bbox_px;
                Rect { x, y, w, h }
            })
            .ok_or_else(|| KernelError::UnknownElement(element.to_string()))?;
        self.gesture_counter += 1;
        let gid = format!("g_{:04}", self.gesture_counter);
        self.gestures.insert(
            gid.clone(),
            GestureSession {
                actor: actor.to_owned(),
                element: element.clone(),
                base_commit: self.head(),
                start: rect,
                preview: rect,
            },
        );
        Ok(gid)
    }

    /// C-16：预览（相对起始的累计位移）。非权威：不提交、不移动 head。
    pub fn gesture_preview(&mut self, gid: &str, dx: f64, dy: f64) -> Result<Rect, KernelError> {
        let canvas = self.scene.canvas.clone();
        let sess = self
            .gestures
            .get_mut(gid)
            .ok_or_else(|| KernelError::Unsupported(format!("unknown gesture {gid}")))?;
        sess.preview = Rect {
            x: sess.start.x + dx,
            y: sess.start.y + dy,
            w: sess.start.w,
            h: sess.start.h,
        };
        let ev = Event::GesturePreview {
            gesture_id: gid.to_owned(),
            element_id: sess.element.clone(),
            rect: sess.preview,
        };
        let sink = self.events.clone();
        sink.emit(ev);
        let _ = canvas;
        Ok(sess.preview)
    }

    /// C-16：结束手势 → 单个 commit（乐观并发：base 过期则 StaleBase）。
    pub fn end_gesture(&mut self, gid: &str) -> Result<TxResult, KernelError> {
        let sess = self
            .gestures
            .remove(gid)
            .ok_or_else(|| KernelError::Unsupported(format!("unknown gesture {gid}")))?;
        let dx = sess.preview.x - sess.start.x;
        let dy = sess.preview.y - sess.start.y;
        let r = self.apply_ops(
            &sess.actor,
            "gesture",
            vec![Op::Move {
                id: sess.element.0.clone(),
                dx: Some(dx),
                dy: Some(dy),
            }],
            Some(sess.base_commit.clone()),
            None,
        );
        self.events.emit(Event::GestureEnded {
            gesture_id: gid.to_owned(),
            commit: r.as_ref().ok().and_then(|t| t.result_commit.clone()),
        });
        r
    }

    pub fn cancel_gesture(&mut self, gid: &str) {
        if self.gestures.remove(gid).is_some() {
            self.events.emit(Event::GestureEnded {
                gesture_id: gid.to_owned(),
                commit: None,
            });
        }
    }

    /// C-03：describe 由 Kernel 直接服务；默认不触发 Render；结构查询永不阻塞。
    pub fn describe(&mut self, lod: Lod, include_computed: bool) -> VisualDescription {
        if self.last_outcome.is_none() {
            let seed = self.seed_values();
            self.last_outcome = self.solve_scene(&self.scene, &self.anchors, &seed).ok();
        }
        let outcome = self.last_outcome.clone().unwrap_or(SolveOutcome {
            values: BTreeMap::new(),
            changed: vec![],
            underdetermined: vec![],
            statuses: BTreeMap::new(),
            violated: vec![],
            stroke_translations: BTreeMap::new(),
            stroke_changed: vec![],
        });
        self.rebuild_index();
        describe::build(
            &self.scene,
            &outcome,
            lod,
            include_computed,
            self.render.as_deref(),
            self.evidence.as_ref(),
            &self.touched,
            self.head(),
            None,
        )
    }

    /// 区域过滤描述（派生索引服务，C-17）。
    pub fn describe_region(
        &mut self,
        lod: Lod,
        include_computed: bool,
        region_norm: [f64; 4],
    ) -> VisualDescription {
        let c = &self.scene.canvas;
        let region = Rect {
            x: region_norm[0] * c.w,
            y: region_norm[1] * c.h,
            w: region_norm[2] * c.w,
            h: region_norm[3] * c.h,
        };
        let d = self.describe(lod, include_computed);
        let mut d2 = d.clone();
        d2.elements.retain(|e| {
            let [x, y, w, h] = e.bbox_px;
            let r = Rect { x, y, w, h };
            r.x < region.x + region.w
                && region.x < r.x + r.w
                && r.y < region.y + region.h
                && region.y < r.y + r.h
        });
        d2
    }

    /// 双向寻址：视觉区域 → 元素（索引）。
    pub fn elements_in_region(&mut self, region_norm: [f64; 4]) -> Vec<ElementId> {
        self.describe(Lod::Full, false);
        let c = &self.scene.canvas;
        let r = Rect {
            x: region_norm[0] * c.w,
            y: region_norm[1] * c.h,
            w: region_norm[2] * c.w,
            h: region_norm[3] * c.h,
        };
        match &self.index {
            Some(idx) => idx.rect_query(&r),
            None => vec![],
        }
    }

    /// 场景图遍历：子元素。
    pub fn children_of(&self, id: &ElementId) -> Vec<ElementId> {
        self.scene
            .elements
            .values()
            .filter(|e| e.parent.as_ref() == Some(id))
            .map(|e| e.id.clone())
            .collect()
    }

    fn rebuild_index(&mut self) {
        if let Some(o) = &self.last_outcome {
            let entries: Vec<(ElementId, Rect)> =
                o.values.iter().map(|(i, r)| (i.clone(), *r)).collect();
            let c = &self.scene.canvas;
            let bounds = Rect {
                x: 0.0,
                y: 0.0,
                w: c.w,
                h: c.h,
            };
            self.index = Some(index::SpatialIndex::build(&entries, bounds));
        }
    }

    /// C-17：缓存不是权威——丢弃后从 DAG 状态重建，描述一致。
    pub fn rebuild_cache(&mut self) {
        self.last_outcome = None;
        self.index = None;
    }

    pub fn what_is_at(&mut self, x_norm: f64, y_norm: f64) -> Option<ElementId> {
        self.describe(Lod::Full, false); // 确保求解+索引
        let x = x_norm * self.scene.canvas.w;
        let y = y_norm * self.scene.canvas.h;
        let ids = match &self.index {
            Some(idx) => idx.point(x, y),
            None => vec![],
        };
        ids.into_iter()
            .filter(|id| {
                self.scene
                    .elements
                    .get(id)
                    .map(|e| e.state != ElementState::Deprecated)
                    .unwrap_or(false)
            })
            .max_by_key(|id| self.scene.elements.get(id).map(|e| e.z).unwrap_or(0))
    }

    pub fn resolve(&self, text: &str) -> Vec<ElementId> {
        self.scene
            .elements
            .values()
            .filter(|e| {
                e.semantic_role.contains(text)
                    || e.role_description
                        .as_deref()
                        .map(|d| d.contains(text))
                        .unwrap_or(false)
                    || e.id.0.contains(text)
            })
            .map(|e| e.id.clone())
            .collect()
    }

    pub fn explain_constraint(&mut self, id: &ConstraintId) -> Value {
        let d = self.describe(Lod::Relations, false);
        let status = d.solver_facts.violated.contains(id);
        match self.scene.constraints.get(id) {
            Some(c) => json!({
                "id": id, "type": c.kind, "subject": c.subject, "object": c.object,
                "priority": c.priority,
                "status": if status { "violated" } else { "satisfied" },
                "explanation": describe::constraint_sentence(c),
                "repair_options": if status { vec![json!({"op": "remove_constraint", "id": id})] } else { vec![] }
            }),
            None => json!({"error": "unknown constraint"}),
        }
    }

    pub fn list_unresolved(&mut self) -> Vec<Unresolved> {
        self.describe(Lod::Relations, false).unresolved
    }

    pub fn scene_info(&self) -> Value {
        json!({
            "scene_id": self.scene.scene_id, "head": self.head(), "branch": "main",
            "canvas": self.scene.canvas,
            "mode": self.scene.mode, "layers": self.scene.layers,
            "economy": self.scene.economy, "dod": self.scene.dod,
            "branches": self.store.branches(),
        })
    }

    pub fn branch_op(&mut self, actor: &str, op: BranchOp) -> Result<Value, KernelError> {
        let is_diff = matches!(op, BranchOp::Diff { .. });
        let base_head = self.head();
        let result = match op {
            BranchOp::Branch { name, from } => {
                let from = from.unwrap_or_else(|| self.head());
                self.store
                    .create_branch(&name, &from)
                    .map_err(|_| KernelError::Cas)?;
                Ok(json!({"branch": name, "head": from}))
            }
            BranchOp::Rollback { commit } => {
                let c = self.store.commit(&commit).ok_or(KernelError::Cas)?.clone();
                let parent = c.parents.first().cloned().ok_or(KernelError::Cas)?;
                self.store
                    .move_head("main", &parent)
                    .map_err(|_| KernelError::Cas)?;
                let (scene, anchors) = self.store.snapshot(&parent).unwrap().clone();
                self.scene = scene;
                self.anchors = anchors;
                self.last_outcome = None;
                self.redo_stack.push(base_head.clone());
                Ok(json!({"head": parent, "redo_depth": self.redo_stack.len()}))
            }
            BranchOp::UndoLast { steps } => {
                let n = steps.unwrap_or(1).max(1);
                let mut target = base_head.clone();
                let mut undone = 0u32;
                for _ in 0..n {
                    let c = self.store.commit(&target).ok_or(KernelError::Cas)?;
                    let Some(parent) = c.parents.first() else {
                        return Err(KernelError::Rejected {
                            explanation: format!(
                                "undo_last: {target} has no parent (already at initial commit)"
                            ),
                            conflicts: vec![],
                            repair_options: vec![
                                json!({"op": "branch_op", "branch_op": "diff", "a": "cm_0001", "b": base_head}),
                            ],
                        });
                    };
                    target = parent.clone();
                    undone += 1;
                }
                self.store
                    .move_head("main", &target)
                    .map_err(|_| KernelError::Cas)?;
                let (scene, anchors) = self.store.snapshot(&target).unwrap().clone();
                self.scene = scene;
                self.anchors = anchors;
                self.last_outcome = None;
                self.redo_stack.push(base_head.clone());
                Ok(json!({"head": target, "undone": undone, "redo_depth": self.redo_stack.len()}))
            }
            BranchOp::Redo => {
                let Some(target) = self.redo_stack.last().cloned() else {
                    return Err(KernelError::Rejected {
                        explanation: "redo: redo stack is empty".into(),
                        conflicts: vec![],
                        repair_options: vec![
                            json!({"op": "branch_op", "branch_op": "diff", "a": "cm_0001", "b": base_head}),
                        ],
                    });
                };
                if self.store.snapshot(&target).is_none() {
                    return Err(KernelError::Rejected {
                        explanation: format!("redo: commit {target} not found in store"),
                        conflicts: vec![],
                        repair_options: vec![],
                    });
                }
                self.redo_stack.pop();
                self.store
                    .move_head("main", &target)
                    .map_err(|_| KernelError::Cas)?;
                let (scene, anchors) = self.store.snapshot(&target).unwrap().clone();
                self.scene = scene;
                self.anchors = anchors;
                self.last_outcome = None;
                Ok(json!({"head": target, "redo_depth": self.redo_stack.len()}))
            }
            BranchOp::Adopt { branch, gate_token } => {
                let target = json!({"branch": branch});
                match self
                    .gate
                    .authorize(actor, "adopt_branch", &target, gate_token.as_deref())
                {
                    GateOutcome::Allowed => {}
                    GateOutcome::Required { request_id } => {
                        return Err(KernelError::GateRequired {
                            request_id,
                            op: "adopt_branch".into(),
                            target,
                        });
                    }
                    GateOutcome::Denied { reason } => {
                        return Err(KernelError::Rejected {
                            explanation: reason,
                            conflicts: vec![],
                            repair_options: vec![],
                        });
                    }
                }
                let bh = self.store.head(&branch).ok_or(KernelError::Cas)?;
                self.store
                    .move_head("main", &bh)
                    .map_err(|_| KernelError::Cas)?;
                let (scene, anchors) = self.store.snapshot(&bh).unwrap().clone();
                self.scene = scene;
                self.anchors = anchors;
                self.last_outcome = None;
                self.redo_stack.clear();
                Ok(json!({"head": bh, "adopted": branch}))
            }
            BranchOp::Diff { a, b } => {
                let sa = self.store.snapshot(&a).ok_or(KernelError::Cas)?;
                let sb = self.store.snapshot(&b).ok_or(KernelError::Cas)?;
                Ok(serde_json::to_value(diff_scenes(&sa.0, &sb.0)).unwrap())
            }
        };
        // 审稿 P11：分支/回滚/采纳自动 CAS 持久化（Diff 只读除外）。
        if !is_diff && !self.auto_persist(&base_head)? {
            self.reload_from_store()?;
            return Err(KernelError::Cas);
        }
        result
    }

    /// C-15：外部场景导入消毒。控制字符剥离；脚本样内容拒绝；画布尺寸校验。
    pub fn import_scene(v: Value) -> Result<Scene, KernelError> {
        fn sanitize(v: &mut Value) -> Result<(), KernelError> {
            match v {
                Value::String(s) => {
                    let lower = s.to_lowercase();
                    if lower.contains("<script") || lower.contains("javascript:") {
                        return Err(KernelError::Sanitize("script-like content rejected".into()));
                    }
                    s.retain(|c| !c.is_control() || c == '\n' || c == '\t');
                }
                Value::Array(a) => {
                    for x in a {
                        sanitize(x)?;
                    }
                }
                Value::Object(m) => {
                    for (_, x) in m.iter_mut() {
                        sanitize(x)?;
                    }
                }
                _ => {}
            }
            Ok(())
        }
        let mut v = v;
        sanitize(&mut v)?;
        let scene: Scene =
            serde_json::from_value(v).map_err(|e| KernelError::Sanitize(e.to_string()))?;
        if !scene.canvas.w.is_finite()
            || !scene.canvas.h.is_finite()
            || scene.canvas.w <= 0.0
            || scene.canvas.h <= 0.0
            || scene.canvas.w > 1e5
            || scene.canvas.h > 1e5
        {
            return Err(KernelError::Sanitize("invalid canvas dimensions".into()));
        }
        Ok(scene)
    }

    /// 审稿 P11：持久化。loaded kernel（store_dir Some）的变更已由 apply_ops/branch_op
    /// 自动 CAS 持久化——显式 save 为 no-op（避免双写竞争）。in-memory kernel 落盘。
    pub fn save(&self, dir: &std::path::Path) -> Result<(), KernelError> {
        if self.store_dir.is_some() {
            return Ok(());
        }
        store_db::save(dir, &self.work_state(), &self.store)
    }

    fn work_state(&self) -> store_db::WorkState {
        store_db::WorkState {
            scene: self.scene.clone(),
            anchors: self.anchors.clone(),
            dedup: self.dedup.clone().into_iter().collect(),
            tx_counter: self.tx_counter,
            touched: self.touched.clone(),
            values: self.seed_values(),
            expansions: self.expansions.clone(),
            commit_counter: self.store.counter(),
            redo_stack: self.redo_stack.clone(),
        }
    }

    /// 审稿 P11：多写者 CAS 持久化。内存 kernel → 恒 true；loaded → save_cas（redb 写锁序列化）。
    fn auto_persist(&self, expected: &CommitId) -> Result<bool, KernelError> {
        match &self.store_dir {
            None => Ok(true),
            Some(dir) => store_db::save_cas(dir, expected, &self.work_state(), &self.store),
        }
    }

    /// 审稿 P11：从 redb 重载内存态（CAS 失败或外部写入后同步）。
    fn reload_from_store(&mut self) -> Result<(), KernelError> {
        let dir = match self.store_dir.clone() {
            Some(d) => d,
            None => return Ok(()),
        };
        let loaded = store_db::load(&dir)?;
        self.scene = loaded.work.scene;
        self.anchors = loaded.work.anchors;
        self.store = loaded.store;
        self.dedup = loaded.work.dedup.into_iter().collect();
        self.tx_counter = loaded.work.tx_counter;
        self.touched = loaded.work.touched;
        self.expansions = loaded.work.expansions;
        self.redo_stack = loaded.work.redo_stack;
        let values = loaded.work.values;
        self.last_outcome = self
            .solve_scene(&self.scene.clone(), &self.anchors.clone(), &values)
            .ok();
        Ok(())
    }

    /// 审稿 P11：serve watcher 用——durable head 领先内存时重载，返回新 head（否则 None）。
    pub fn reload_external(&mut self) -> Result<Option<CommitId>, KernelError> {
        let dir = match self.store_dir.clone() {
            Some(d) => d,
            None => return Ok(None),
        };
        match store_db::durable_head(&dir)? {
            Some(h) if h != self.head() => {
                self.reload_from_store()?;
                Ok(Some(h))
            }
            _ => Ok(None),
        }
    }

    pub fn load(
        dir: &std::path::Path,
        fonts: Arc<dyn FontMetrics>,
        evidence: Arc<dyn EvidenceStore>,
        gate: Arc<dyn Gate>,
    ) -> Result<Self, KernelError> {
        // 审稿 P11：移除 flock——redb 写事务跨进程序列化 + head CAS 乐观并发。
        // 存量 state.json 迁移到 redb，再读 meta.redb。
        store_db::migrate_state_json(dir)?;
        let loaded = store_db::load(dir)?;
        let p = loaded.work;
        let pinned = PinnedVersions {
            font_metrics: Some(fonts.version().to_owned()),
            font_files: fonts.pin().files,
            ..Default::default()
        };
        let mut k = Self {
            scene: p.scene,
            anchors: p.anchors,
            store: loaded.store,
            dedup: p.dedup.into_iter().collect(),
            evidence,
            gate,
            fonts,
            pinned,
            render: None,
            critic: None,
            last_outcome: None,
            touched: p.touched,
            tx_counter: p.tx_counter,
            index: None,
            expansions: p.expansions,
            redo_stack: p.redo_stack,
            events: Arc::new(NoopSink),
            gestures: BTreeMap::new(),
            gesture_counter: 0,
            store_dir: Some(dir.to_path_buf()),
        };
        // 跨进程稳定性：以持久化的上次解为 stay 基准重建。
        k.last_outcome = k
            .solve_scene(&k.scene.clone(), &k.anchors.clone(), &p.values)
            .ok();
        Ok(k)
    }
}

/// 定点 6 位小数（与 canonical_v1 对齐，报告跨平台稳定）。
fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

fn map_solve_err(e: SolveError) -> KernelError {
    match e {
        SolveError::Conflict {
            conflicts,
            explanation,
            repair_options,
        } => KernelError::Rejected {
            explanation,
            conflicts: conflicts.iter().map(|c| json!(c)).collect(),
            repair_options,
        },
        other => KernelError::Solver(other),
    }
}

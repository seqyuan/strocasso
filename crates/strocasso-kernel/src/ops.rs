//! 操作原语（A0 子集）与工作副本执行。原子性：任何 op 失败 → 整个事务丢弃。

use crate::error::KernelError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use strocasso_fonts::FontMetrics;
use strocasso_gate::{Gate, GateOutcome};
use strocasso_solver::Rect;
use strocasso_types::*;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    AddElement {
        id: Option<String>,
        role: String,
        #[serde(rename = "type", default)]
        kind: Option<ElementType>,
        #[serde(default)]
        parent: Option<String>,
        #[serde(default)]
        layer: Option<String>,
        #[serde(default)]
        size: Option<Value>,
        #[serde(default)]
        at: Option<Value>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        fit_content: Option<bool>,
        #[serde(default)]
        style: Option<Value>,
        #[serde(default)]
        payload: Option<Value>,
    },
    RemoveElement {
        id: String,
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        gate_token: Option<String>,
    },
    SetConstraint {
        id: Option<String>,
        subject: String,
        #[serde(rename = "type")]
        kind: String,
        #[serde(default)]
        object: Option<String>,
        #[serde(default)]
        params: Option<Value>,
        #[serde(default)]
        priority: Option<Priority>,
    },
    RemoveConstraint {
        id: String,
    },
    Anchor {
        id: String,
        #[serde(default)]
        anchored: Option<bool>,
    },
    Resize {
        id: String,
        #[serde(default)]
        w: Option<Value>,
        #[serde(default)]
        h: Option<Value>,
    },
    Move {
        id: String,
        #[serde(default)]
        dx: Option<f64>,
        #[serde(default)]
        dy: Option<f64>,
    },
    SetStyle {
        id: String,
        style: Value,
    },
    SetSemanticRole {
        id: String,
        role: String,
        #[serde(default)]
        description: Option<String>,
    },
    Placeholder {
        id: Option<String>,
        role: String,
        #[serde(default)]
        hint: Option<String>,
    },
    SetMode {
        mode: SceneMode,
    },
    /// 画布尺寸（审稿 P1.4）。相对约束（%canvas）随求解重缩放；绝对 px 尺寸不变；
    /// 归一化 stroke 几何不变（C-10）。上限 8192 = 渲染器 InvalidCanvas 边界。
    SetCanvas {
        w: f64,
        h: f64,
    },
    Freeze {
        targets: Vec<String>,
        reason: String,
        #[serde(default)]
        evidence: Option<String>,
        #[serde(default)]
        override_reason: Option<String>,
    },
    SetStrokeGeometry {
        id: String,
        control_points: Vec<[f64; 2]>,
        /// 输入坐标空间；canonical 存储恒为归一化（C-10）。
        #[serde(default)]
        coordinate_space: CoordinateSpace,
    },
    /// 声明样式部分更新（审稿 P2.5）；缺省字段不动。图元 stroke 编辑后 detached（C-11）。
    /// 审稿 P5.1：fill/cap/join 双层 Option——缺省不动，null 重置为旧行为，值则设置。
    SetStrokeStyle {
        id: String,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        width: Option<f64>,
        #[serde(
            default,
            deserialize_with = "double_option",
            skip_serializing_if = "Option::is_none"
        )]
        fill: Option<Option<String>>,
        #[serde(
            default,
            deserialize_with = "double_option",
            skip_serializing_if = "Option::is_none"
        )]
        cap: Option<Option<LineCap>>,
        #[serde(
            default,
            deserialize_with = "double_option",
            skip_serializing_if = "Option::is_none"
        )]
        join: Option<Option<LineJoin>>,
    },
    /// 图元（审稿 P2.6）：内核展开为闭合 bezier（四段 cubic，kappa 近似）。
    /// circle 用 r；ellipse 用 rx/ry。coordinate_space 同 stroke ops（C-10）。
    /// 语义注：归一化 r 在非标方画布上 px 呈椭圆（与所有归一化几何同语义）；
    /// 要像素正圆用 coordinate_space:"px"。
    AddPrimitive {
        id: String,
        kind: PrimitiveKind,
        center: [f64; 2],
        #[serde(default)]
        r: Option<f64>,
        #[serde(default)]
        rx: Option<f64>,
        #[serde(default)]
        ry: Option<f64>,
        #[serde(default)]
        coordinate_space: CoordinateSpace,
        /// 旋转角（度；正 = 屏幕顺时针）。缺省 0。
        #[serde(default)]
        rot: Option<f64>,
        #[serde(default)]
        style: Option<StrokeStyle>,
        /// 审稿 P6.5：分层/归属（与 add_stroke 同权；缺省 z=0/content/无 parent）。
        #[serde(default)]
        z: Option<i64>,
        #[serde(default)]
        parent: Option<String>,
        #[serde(default)]
        layer: Option<String>,
    },
    /// 图元规格部分更新 + 再生成（C-11）；detached 后拒绝几何编辑，z 仍可改。
    SetPrimitive {
        id: String,
        #[serde(default)]
        center: Option<[f64; 2]>,
        #[serde(default)]
        r: Option<f64>,
        #[serde(default)]
        rx: Option<f64>,
        #[serde(default)]
        ry: Option<f64>,
        /// 旋转角（度；正 = 屏幕顺时针）。
        #[serde(default)]
        rot: Option<f64>,
        #[serde(default)]
        coordinate_space: CoordinateSpace,
        /// 审稿 P6.5：z 分层（z-only 更新即使 detached 也允许）。
        #[serde(default)]
        z: Option<i64>,
    },
    /// 删除笔触（反馈修复）：引用它的约束一并清理（同 remove_element，不静默）。
    RemoveStroke {
        id: String,
    },
    /// 层级 z 更新（反馈修复）：元素或笔触皆可寻址（同 anchor）；不改几何、不触发 detached。
    SetZ {
        id: String,
        z: i64,
    },
    /// B0 中性逃生舱（§7.5 propose_points 语义）：录入完整 stroke，不经 prior 引擎。
    /// B1 换 add_stroke(candidate_id) 流。
    /// 最小输入只需 id + geometry（其余中性默认）；economy_cost 内核权威推导，
    /// 输入值被覆盖（C-02 computed:geometry_v1）。
    AddStroke {
        stroke: Box<Stroke>,
        /// 输入坐标空间；px 按 canvas 换算为归一化后存储（C-10）。
        #[serde(default)]
        coordinate_space: CoordinateSpace,
    },
    SetPayload {
        id: String,
        payload: Value,
    },
    Ungroup {
        id: String,
    },
    Group {
        id: Option<String>,
        ids: Vec<String>,
        #[serde(default)]
        role: Option<String>,
    },
}

#[derive(Default)]
pub struct Effects {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub touched: BTreeSet<ElementId>,
}

pub struct ExecCtx<'a> {
    pub actor: &'a str,
    pub fonts: &'a dyn FontMetrics,
    pub gate: &'a dyn Gate,
    pub evidence: &'a dyn strocasso_evidence::EvidenceStore,
    pub values: &'a BTreeMap<ElementId, Rect>,
}

fn next_id(scene: &Scene, prefix: &str) -> String {
    let mut max = 0u64;
    let scan = |s: &str| {
        if let Some(rest) = s.strip_prefix(prefix) {
            if let Ok(n) = rest.parse::<u64>() {
                return Some(n);
            }
        }
        None
    };
    for k in scene
        .elements
        .keys()
        .map(|k| k.0.as_str())
        .chain(scene.strokes.keys().map(|k| k.0.as_str()))
    {
        if let Some(n) = scan(k) {
            max = max.max(n);
        }
    }
    for k in scene.constraints.keys() {
        if let Some(n) = scan(&k.0) {
            max = max.max(n);
        }
    }
    format!("{prefix}{:04}", max + 1)
}

fn reject(explanation: impl Into<String>, repairs: Vec<Value>) -> KernelError {
    KernelError::Rejected {
        explanation: explanation.into(),
        conflicts: vec![],
        repair_options: repairs,
    }
}

/// 归一化域出血容忍：笔触可越界 50%（overshoot）；超出即拒（审稿 P1.3：
/// px 误用必须在边界被捕获，而非静默接受）。
const NORM_BLEED: f64 = 0.5;

/// 样式校验（审稿 P2.5）：颜色白名单与渲染/导出 C-15 一致；宽度上限防退化。
const MAX_STROKE_WIDTH: f64 = 128.0;

fn valid_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// 双层 Option 反序列化（审稿 P5.1）：缺省 → None（不动，由 serde default 提供）；
/// null → Some(None)（重置为旧行为）；值 → Some(Some(v))。
/// serde 内置 Option 把 null 解为外层 None，无法表达「显式重置」，故需此适配器。
fn double_option<'de, T, D>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    serde::Deserialize::deserialize(de).map(Some)
}

fn validate_style(style: &StrokeStyle) -> Result<(), KernelError> {
    if !valid_color(&style.color) {
        return Err(reject(
            format!("stroke color '{}' invalid: #RRGGBB required", style.color),
            vec![json!({"op": "set_stroke_style", "color": "#141414"})],
        ));
    }
    if !style.width.is_finite() || style.width <= 0.0 || style.width > MAX_STROKE_WIDTH {
        return Err(reject(
            format!(
                "stroke width {} invalid: (0, {MAX_STROKE_WIDTH}] required",
                style.width
            ),
            vec![json!({"op": "set_stroke_style", "width": 2.0})],
        ));
    }
    // 审稿 P5.1：fill = "none"（只描边）或 #RRGGBB；None 沿用 color 不校验。
    if let Some(f) = &style.fill {
        if f != "none" && !valid_color(f) {
            return Err(reject(
                format!("stroke fill '{f}' invalid: #RRGGBB or \"none\" required"),
                vec![json!({"op": "set_stroke_style", "fill": "#ffffff"})],
            ));
        }
    }
    Ok(())
}

/// 四段 cubic 圆/椭圆近似常数（最大径向误差 ~0.027%，geometry_v1）。
const KAPPA: f64 = 0.5522847498307936;

/// 图元展开：13 控制点（4 段 cubic）。圆/椭圆为 kappa 近似（起点 (cx+rx, cy)），
/// 矩形为 4 段直线 cubic（角点顺时针）；随后按 `rot`（度，顺时针为正）绕中心旋转。
fn primitive_points(sp: &PrimitiveSpec) -> Vec<[f64; 2]> {
    let (cx, cy, rx, ry) = (sp.cx, sp.cy, sp.rx, sp.ry);
    let pts: Vec<[f64; 2]> = match sp.kind {
        PrimitiveKind::Circle | PrimitiveKind::Ellipse => {
            let (kx, ky) = (rx * KAPPA, ry * KAPPA);
            vec![
                [cx + rx, cy],
                [cx + rx, cy + ky],
                [cx + kx, cy + ry],
                [cx, cy + ry],
                [cx - kx, cy + ry],
                [cx - rx, cy + ky],
                [cx - rx, cy],
                [cx - rx, cy - ky],
                [cx - kx, cy - ry],
                [cx, cy - ry],
                [cx + kx, cy - ry],
                [cx + rx, cy - ky],
                [cx + rx, cy],
            ]
        }
        PrimitiveKind::Rect => {
            let p0 = [cx - rx, cy - ry];
            let p1 = [cx + rx, cy - ry];
            let p2 = [cx + rx, cy + ry];
            let p3 = [cx - rx, cy + ry];
            vec![p0, p0, p1, p1, p1, p2, p2, p2, p3, p3, p3, p0, p0]
        }
    };
    if sp.rot == 0.0 {
        return pts;
    }
    let (s, c) = sp.rot.to_radians().sin_cos();
    pts.iter()
        .map(|[x, y]| {
            let (dx, dy) = (x - cx, y - cy);
            [cx + dx * c - dy * s, cy + dx * s + dy * c]
        })
        .collect()
}

/// 图元域校验：中心同 stroke 出血域；半径 (0, 1.5]（归一化）；rot 有限。
fn validate_primitive(cx: f64, cy: f64, rx: f64, ry: f64, rot: f64) -> Result<(), KernelError> {
    if !cx.is_finite() || !cy.is_finite() || !rx.is_finite() || !ry.is_finite() || !rot.is_finite()
    {
        return Err(reject("primitive center/radii/rot must be finite", vec![]));
    }
    let lim = 1.0 + NORM_BLEED;
    if cx < -NORM_BLEED || cx > lim || cy < -NORM_BLEED || cy > lim {
        return Err(reject(
            format!("primitive center ({cx}, {cy}) outside normalized domain; if pixels, use coordinate_space:\"px\""),
            vec![json!({"op": "add_primitive", "coordinate_space": "px"})],
        ));
    }
    if rx <= 0.0 || ry <= 0.0 || rx > 1.5 || ry > 1.5 {
        return Err(reject(
            format!("primitive radii ({rx}, {ry}) invalid: (0, 1.5] normalized required"),
            vec![json!({"op": "add_primitive", "kind": "circle", "r": 0.1})],
        ));
    }
    Ok(())
}

/// px → 归一化除数（canvas 正尺寸守卫）。
fn space_divisors(space: CoordinateSpace, canvas: &Canvas) -> Result<(f64, f64), KernelError> {
    match space {
        CoordinateSpace::Px => {
            if canvas.w <= 0.0 || canvas.h <= 0.0 {
                return Err(reject(
                    "canvas dimensions must be positive for px input",
                    vec![],
                ));
            }
            Ok((canvas.w, canvas.h))
        }
        CoordinateSpace::Normalized => Ok((1.0, 1.0)),
    }
}

/// 坐标换算 + 域校验（C-14 修复提示）。返回归一化点列。
fn normalize_points(
    pts: &[[f64; 2]],
    space: CoordinateSpace,
    canvas: &Canvas,
) -> Result<Vec<[f64; 2]>, KernelError> {
    let mut out = Vec::with_capacity(pts.len());
    for p in pts {
        if !p[0].is_finite() || !p[1].is_finite() {
            return Err(reject("stroke control_points must be finite", vec![]));
        }
        let (x, y) = match space {
            CoordinateSpace::Px => {
                if canvas.w <= 0.0 || canvas.h <= 0.0 {
                    return Err(reject(
                        "canvas dimensions must be positive for px input",
                        vec![],
                    ));
                }
                (p[0] / canvas.w, p[1] / canvas.h)
            }
            CoordinateSpace::Normalized => (p[0], p[1]),
        };
        let lim = 1.0 + NORM_BLEED;
        if x < -NORM_BLEED || x > lim || y < -NORM_BLEED || y > lim {
            return Err(reject(
                format!(
                    "control point ({x}, {y}) outside normalized domain [-{NORM_BLEED}, {lim}]; \
                     if input is pixels, use coordinate_space:\"px\""
                ),
                vec![json!({"op": "add_stroke", "coordinate_space": "px",
                            "note": "resubmit pixel coordinates with coordinate_space=px"})],
            ));
        }
        out.push([x, y]);
    }
    Ok(out)
}

/// C-11：用户编辑生成元素 → 标 detached，再生成时幸存。
fn mark_detached(scene: &mut Scene, id: &str) {
    if let Some(el) = scene.elements.get_mut(&ElementId::from(id)) {
        if el.generated_from.is_some() {
            el.detached = true;
        }
    }
}

fn get_el<'a>(scene: &'a mut Scene, id: &str) -> Result<&'a mut Element, KernelError> {
    scene
        .elements
        .get_mut(&ElementId::from(id))
        .ok_or_else(|| KernelError::UnknownElement(id.to_owned()))
}

/// 在**工作副本**上执行 ops。失败即丢弃（调用方负责）。
pub fn execute(
    scene: &mut Scene,
    anchors: &mut BTreeSet<ElementId>,
    ops: &[Op],
    ctx: &ExecCtx<'_>,
) -> Result<Effects, KernelError> {
    let mut fx = Effects::default();
    for op in ops {
        match op {
            Op::AddElement {
                id,
                role,
                kind,
                parent,
                layer,
                size,
                at,
                text,
                fit_content,
                style,
                payload,
            } => {
                let eid = id.clone().unwrap_or_else(|| next_id(scene, "el_"));
                if scene.elements.contains_key(&ElementId::from(eid.clone())) {
                    return Err(reject(
                        format!("element {eid} exists"),
                        vec![json!({"op": "replace_element", "id": eid})],
                    ));
                }
                let mut style_resolved = BTreeMap::new();
                if let Some(Value::Object(m)) = style {
                    for (k, v) in m {
                        style_resolved.insert(k.clone(), v.clone());
                    }
                }
                let payload = match (payload, text) {
                    (Some(p), _) => p.clone(),
                    (None, Some(t)) => json!({"text": t}),
                    (None, None) => Value::Null,
                };
                let font_size = style_resolved
                    .get("font_size")
                    .and_then(Value::as_f64)
                    .unwrap_or(12.0);
                scene.elements.insert(
                    ElementId::from(eid.clone()),
                    Element {
                        id: ElementId::from(eid.clone()),
                        kind: kind.unwrap_or(ElementType::Shape),
                        parent: parent.clone().map(ElementId::from),
                        layer: layer.clone().unwrap_or_else(|| "content".into()),
                        z: scene.elements.len() as i64,
                        semantic_role: role.clone(),
                        role_description: None,
                        style_resolved,
                        theme_ref: None,
                        payload,
                        constraints: vec![],
                        state: ElementState::Hypothesis,
                        generated_from: None,
                        detached: false,
                        provenance: Provenance {
                            actor: ctx.actor.into(),
                            ..Default::default()
                        },
                    },
                );
                fx.added.push(eid.clone());
                fx.touched.insert(ElementId::from(eid.clone()));
                if let Some(sz) = size {
                    let cid = next_id(scene, "c_");
                    insert_constraint(
                        scene,
                        cid,
                        &eid,
                        "size",
                        None,
                        sz.clone(),
                        Priority::Required,
                        ctx.actor,
                    );
                }
                if let Some(at) = at {
                    let mut params = at.clone();
                    if let Value::Object(m) = &mut params {
                        m.insert("absolute_override".into(), Value::Bool(true));
                    }
                    let cid = next_id(scene, "c_");
                    insert_constraint(
                        scene,
                        cid,
                        &eid,
                        "absolute",
                        None,
                        params,
                        Priority::Required,
                        ctx.actor,
                    );
                }
                if fit_content.unwrap_or(false) {
                    if let Some(t) = text {
                        let ts = ctx.fonts.measure(t, font_size);
                        let cid = next_id(scene, "c_");
                        insert_constraint(
                            scene,
                            cid,
                            &eid,
                            "size",
                            None,
                            json!({"w": ts.w, "h": ts.h, "resolved_from": "fit_content", "metrics": ctx.fonts.version()}),
                            Priority::Required,
                            ctx.actor,
                        );
                    }
                }
            }
            Op::RemoveElement {
                id,
                mode,
                gate_token,
            } => {
                let eid = ElementId::from(id.clone());
                if !scene.elements.contains_key(&eid) {
                    return Err(KernelError::UnknownElement(id.clone()));
                }
                if mode.as_deref() == Some("hard") {
                    let target = json!({"id": id});
                    match ctx.gate.authorize(
                        ctx.actor,
                        "hard_delete",
                        &target,
                        gate_token.as_deref(),
                    ) {
                        GateOutcome::Allowed => {}
                        GateOutcome::Required { request_id } => {
                            return Err(KernelError::GateRequired {
                                request_id,
                                op: "hard_delete".into(),
                                target,
                            });
                        }
                        GateOutcome::Denied { reason } => {
                            return Err(reject(format!("gate denied: {reason}"), vec![]));
                        }
                    }
                }
                scene.elements.remove(&eid);
                crate::chart::cascade_remove(scene, &eid);
                // 清理引用该元素的约束（不静默：记入 diff.removed）。
                let dangling: Vec<ConstraintId> = scene
                    .constraints
                    .iter()
                    .filter(|(_, c)| c.subject == *id || c.object.as_deref() == Some(id))
                    .map(|(k, _)| k.clone())
                    .collect();
                for k in dangling {
                    scene.constraints.remove(&k);
                }
                anchors.remove(&eid);
                fx.removed.push(id.clone());
                fx.touched.insert(eid);
            }
            Op::SetConstraint {
                id,
                subject,
                kind,
                object,
                params,
                priority,
            } => {
                // 约束引用不算"用户编辑"：外部约束引用的生成元素在再生成时走 placeholder 路径（C-11）。
                let cid = id.clone().unwrap_or_else(|| next_id(scene, "c_"));
                let mut p = params.clone().unwrap_or(json!({}));
                let mut k = kind.clone();
                if kind == "fit_content" {
                    // kernel 同步解析 fit_content（字体度量是同步依赖，C-03）。
                    let text = p
                        .get("text")
                        .and_then(Value::as_str)
                        .map(String::from)
                        .or_else(|| {
                            scene
                                .elements
                                .get(&ElementId::from(subject.clone()))
                                .and_then(|e| {
                                    e.payload
                                        .get("text")
                                        .and_then(Value::as_str)
                                        .map(String::from)
                                })
                        });
                    let t = text.ok_or_else(|| reject("fit_content requires text", vec![]))?;
                    let fs = p.get("font_size").and_then(Value::as_f64).unwrap_or(12.0);
                    let ts = ctx.fonts.measure(&t, fs);
                    p = json!({"w": ts.w, "h": ts.h, "resolved_from": "fit_content", "metrics": ctx.fonts.version()});
                    k = "size".into();
                }
                insert_constraint(
                    scene,
                    cid,
                    subject,
                    &k,
                    object.clone(),
                    p,
                    priority.unwrap_or(Priority::Required),
                    ctx.actor,
                );
                fx.touched.insert(ElementId::from(subject.clone()));
            }
            Op::RemoveConstraint { id } => {
                scene.constraints.remove(&ConstraintId::from(id.clone()));
            }
            Op::Anchor { id, anchored } => {
                let eid = ElementId::from(id.clone());
                let sid = StrokeId::from(id.clone());
                if scene.elements.contains_key(&eid) {
                    mark_detached(scene, id);
                    if anchored.unwrap_or(true) {
                        anchors.insert(eid);
                    } else {
                        anchors.remove(&eid);
                    }
                } else if let Some(st) = scene.strokes.get_mut(&sid) {
                    // 审稿 P6.1：stroke 锚定（提升平移 stay 为 strong，作固定参考）；
                    // 图元锚定后 detached。anchors 集复用 ElementId 命名空间持久化。
                    if st.primitive.is_some() {
                        st.detached = true;
                    }
                    if anchored.unwrap_or(true) {
                        anchors.insert(eid.clone());
                    } else {
                        anchors.remove(&eid);
                    }
                    fx.touched.insert(eid);
                } else {
                    return Err(KernelError::UnknownElement(id.clone()));
                }
            }
            Op::Resize { id, w, h } => {
                mark_detached(scene, id);
                if !scene.elements.contains_key(&ElementId::from(id.clone())) {
                    return Err(KernelError::UnknownElement(id.clone()));
                }
                // 替换已有 size 约束（而非叠加第二个 required size）。
                let existing = scene
                    .constraints
                    .iter()
                    .find(|(_, c)| c.subject == *id && c.kind == "size")
                    .map(|(k, _)| k.clone());
                let cid = existing
                    .map(|c| c.0)
                    .unwrap_or_else(|| format!("c_size_{id}"));
                let mut p = json!({});
                if let Some(w) = w {
                    p["w"] = w.clone();
                }
                if let Some(h) = h {
                    p["h"] = h.clone();
                }
                if let Some(old) = scene.constraints.get(&ConstraintId::from(cid.clone())) {
                    if let Value::Object(m) = &old.params {
                        for (k, v) in m {
                            if p.get(k).is_none() {
                                p[k] = v.clone();
                            }
                        }
                    }
                }
                insert_constraint(
                    scene,
                    cid,
                    id,
                    "size",
                    None,
                    p,
                    Priority::Required,
                    ctx.actor,
                );
                fx.touched.insert(ElementId::from(id.clone()));
            }
            Op::Move { id, dx, dy } => {
                mark_detached(scene, id);
                let eid = ElementId::from(id.clone());
                let cur = ctx.values.get(&eid).copied().unwrap_or_default();
                let nx = cur.x + dx.unwrap_or(0.0);
                let ny = cur.y + dy.unwrap_or(0.0);
                // 更新现有 absolute 约束；无则创建（逃生舱，标记 absolute_override）。
                let existing = scene
                    .constraints
                    .iter()
                    .find(|(_, c)| c.subject == *id && c.kind == "absolute")
                    .map(|(k, _)| k.clone());
                let cid = existing
                    .map(|c| c.0)
                    .unwrap_or_else(|| next_id(scene, "c_"));
                let mut p = json!({"x": nx, "y": ny, "absolute_override": true});
                if let Some(old) = scene.constraints.get(&ConstraintId::from(cid.clone())) {
                    if let Value::Object(m) = &old.params {
                        for (k, v) in m {
                            if k != "x" && k != "y" {
                                p[k] = v.clone();
                            }
                        }
                    }
                }
                insert_constraint(
                    scene,
                    cid,
                    id,
                    "absolute",
                    None,
                    p,
                    Priority::Required,
                    ctx.actor,
                );
                fx.touched.insert(eid);
            }
            Op::SetStyle { id, style } => {
                mark_detached(scene, id);
                let el = get_el(scene, id)?;
                if let Value::Object(m) = style {
                    for (k, v) in m {
                        el.style_resolved.insert(k.clone(), v.clone());
                    }
                }
                fx.touched.insert(ElementId::from(id.clone()));
            }
            Op::SetSemanticRole {
                id,
                role,
                description,
            } => {
                mark_detached(scene, id);
                let el = get_el(scene, id)?;
                el.semantic_role = role.clone();
                el.role_description = description.clone();
                fx.touched.insert(ElementId::from(id.clone()));
            }
            Op::Placeholder { id, role, hint } => {
                let eid = id.clone().unwrap_or_else(|| next_id(scene, "el_"));
                scene.elements.insert(
                    ElementId::from(eid.clone()),
                    Element {
                        id: ElementId::from(eid.clone()),
                        kind: ElementType::Shape,
                        parent: None,
                        layer: "content".into(),
                        z: scene.elements.len() as i64,
                        semantic_role: role.clone(),
                        role_description: hint.clone(),
                        style_resolved: BTreeMap::new(),
                        theme_ref: None,
                        payload: json!({"hint": hint}),
                        constraints: vec![],
                        state: ElementState::Placeholder,
                        generated_from: None,
                        detached: false,
                        provenance: Provenance {
                            actor: ctx.actor.into(),
                            ..Default::default()
                        },
                    },
                );
                fx.added.push(eid.clone());
                fx.touched.insert(ElementId::from(eid));
            }
            Op::SetMode { mode } => {
                scene.mode = *mode;
            }
            Op::SetCanvas { w, h } => {
                let (w, h) = (*w, *h);
                if !w.is_finite()
                    || !h.is_finite()
                    || w <= 0.0
                    || h <= 0.0
                    || w > 8192.0
                    || h > 8192.0
                {
                    return Err(reject(
                        format!("canvas {w}x{h} invalid: finite, positive, <= 8192 required"),
                        vec![json!({"op": "set_canvas", "w": 1200, "h": 800})],
                    ));
                }
                scene.canvas.w = w;
                scene.canvas.h = h;
            }
            Op::Freeze {
                targets,
                reason,
                evidence,
                override_reason,
            } => {
                for t in targets {
                    // C-04：证据必须匹配当前内容指纹。
                    if let Some(rid) = evidence {
                        let report_id = ReportId::from(rid.clone());
                        let (entry, _report) =
                            ctx.evidence.by_report(&report_id).ok_or_else(|| {
                                KernelError::EvidenceStale {
                                    report: rid.clone(),
                                }
                            })?;
                        let fp = target_fingerprint(scene, t)
                            .ok_or_else(|| KernelError::UnknownElement(t.clone()))?;
                        let join = ctx.evidence.join(t, &fp);
                        if join.status != strocasso_evidence::JoinStatus::Matched
                            || join.entry.as_ref().map(|e| e.content_key) != Some(entry.content_key)
                        {
                            return Err(KernelError::EvidenceStale {
                                report: rid.clone(),
                            });
                        }
                    } else if override_reason.is_none() {
                        return Err(KernelError::DeclaredOnlyFreeze);
                    }
                    let prov = Provenance {
                        actor: ctx.actor.into(),
                        reason: Some(if let Some(ov) = override_reason {
                            format!("{reason} [override: {ov}]")
                        } else {
                            reason.clone()
                        }),
                        evidence: evidence.iter().map(|r| ReportId::from(r.clone())).collect(),
                        ..Default::default()
                    };
                    if let Some(el) = scene.elements.get_mut(&ElementId::from(t.clone())) {
                        el.state = ElementState::Frozen;
                        el.provenance = prov;
                    } else if let Some(st) = scene.strokes.get_mut(&StrokeId::from(t.clone())) {
                        st.state = StrokeState::Frozen;
                        st.provenance = prov;
                    } else {
                        return Err(KernelError::UnknownElement(t.clone()));
                    }
                    fx.touched.insert(ElementId::from(t.clone()));
                }
            }
            Op::SetStrokeGeometry {
                id,
                control_points,
                coordinate_space,
            } => {
                let pts = normalize_points(control_points, *coordinate_space, &scene.canvas)?;
                let st = scene
                    .strokes
                    .get_mut(&StrokeId::from(id.clone()))
                    .ok_or_else(|| KernelError::UnknownElement(id.clone()))?;
                st.geometry.control_points = pts;
                // 几何变更 → economy 同步重推（不得残留旧成本）。
                st.economy_cost = EconomyCost::from_geometry(&st.geometry, &scene.canvas);
                // C-11：用户编辑图元生成几何 → detached，再生成时幸存。
                if st.primitive.is_some() {
                    st.detached = true;
                }
            }
            Op::RemoveStroke { id } => {
                let sid = StrokeId::from(id.clone());
                if scene.strokes.remove(&sid).is_none() {
                    return Err(KernelError::UnknownElement(id.clone()));
                }
                // 清理引用该笔触的约束（同 remove_element：不静默，记入 diff.removed）。
                let dangling: Vec<ConstraintId> = scene
                    .constraints
                    .iter()
                    .filter(|(_, c)| c.subject == *id || c.object.as_deref() == Some(id))
                    .map(|(k, _)| k.clone())
                    .collect();
                for k in dangling {
                    scene.constraints.remove(&k);
                }
                anchors.remove(&ElementId::from(id.clone()));
                fx.removed.push(id.clone());
                fx.touched.insert(ElementId::from(id.clone()));
            }
            Op::SetZ { id, z } => {
                let eid = ElementId::from(id.clone());
                let sid = StrokeId::from(id.clone());
                if let Some(el) = scene.elements.get_mut(&eid) {
                    el.z = *z;
                } else if let Some(st) = scene.strokes.get_mut(&sid) {
                    st.z = *z;
                } else {
                    return Err(KernelError::UnknownElement(id.clone()));
                }
                fx.touched.insert(eid);
            }
            Op::AddStroke {
                stroke,
                coordinate_space,
            } => {
                if scene.strokes.contains_key(&stroke.id) {
                    return Err(reject(
                        format!("stroke {} exists", stroke.id),
                        vec![json!({"op": "set_stroke_geometry", "id": stroke.id.0})],
                    ));
                }
                let mut st = (**stroke).clone();
                st.geometry.control_points = normalize_points(
                    &st.geometry.control_points,
                    *coordinate_space,
                    &scene.canvas,
                )?;
                validate_style(&st.style)?;
                // economy_cost 内核权威（geometry_v1）；declared 值被覆盖（C-02）。
                st.economy_cost = EconomyCost::from_geometry(&st.geometry, &scene.canvas);
                fx.added.push(st.id.0.clone());
                fx.touched.insert(ElementId::from(st.id.0.clone()));
                scene.strokes.insert(st.id.clone(), st);
            }
            Op::SetStrokeStyle {
                id,
                color,
                width,
                fill,
                cap,
                join,
            } => {
                let st = scene
                    .strokes
                    .get_mut(&StrokeId::from(id.clone()))
                    .ok_or_else(|| KernelError::UnknownElement(id.clone()))?;
                if let Some(c) = color {
                    st.style.color = c.clone();
                }
                if let Some(w) = width {
                    st.style.width = *w;
                }
                if let Some(f) = fill {
                    st.style.fill = f.clone();
                }
                if let Some(c) = cap {
                    st.style.cap = *c;
                }
                if let Some(j) = join {
                    st.style.join = *j;
                }
                validate_style(&st.style)?;
                if st.primitive.is_some() {
                    st.detached = true;
                }
                fx.touched.insert(ElementId::from(id.clone()));
            }
            Op::AddPrimitive {
                id,
                kind,
                center,
                r,
                rx,
                ry,
                rot,
                coordinate_space,
                style,
                z,
                parent,
                layer,
            } => {
                if scene.strokes.contains_key(&StrokeId::from(id.clone())) {
                    return Err(reject(
                        format!("stroke {id} exists"),
                        vec![json!({"op": "set_primitive", "id": id})],
                    ));
                }
                let (rw, rh) = match kind {
                    PrimitiveKind::Circle => {
                        let r = r.ok_or_else(|| {
                            reject(
                                "circle requires r",
                                vec![json!({"op": "add_primitive", "kind": "circle", "r": 0.1})],
                            )
                        })?;
                        (r, r)
                    }
                    PrimitiveKind::Ellipse | PrimitiveKind::Rect => {
                        let kind_name = if matches!(kind, PrimitiveKind::Rect) {
                            "rect"
                        } else {
                            "ellipse"
                        };
                        let rx = rx.ok_or_else(|| {
                            reject(
                                format!("{kind_name} requires rx and ry"),
                                vec![json!({"op": "add_primitive", "kind": kind_name, "rx": 0.2, "ry": 0.1})],
                            )
                        })?;
                        let ry = ry.ok_or_else(|| {
                            reject(
                                format!("{kind_name} requires rx and ry"),
                                vec![json!({"op": "add_primitive", "kind": kind_name, "rx": 0.2, "ry": 0.1})],
                            )
                        })?;
                        (rx, ry)
                    }
                };
                let (dw, dh) = space_divisors(*coordinate_space, &scene.canvas)?;
                let spec = PrimitiveSpec {
                    kind: *kind,
                    cx: center[0] / dw,
                    cy: center[1] / dh,
                    rx: rw / dw,
                    ry: rh / dh,
                    rot: rot.unwrap_or(0.0),
                };
                validate_primitive(spec.cx, spec.cy, spec.rx, spec.ry, spec.rot)?;
                let style = style.clone().unwrap_or_default();
                validate_style(&style)?;
                let geometry = Geometry {
                    kind: GeometryKind::Bezier,
                    control_points: primitive_points(&spec),
                    closure: Closure::Closed,
                };
                let economy_cost = EconomyCost::from_geometry(&geometry, &scene.canvas);
                let st = Stroke {
                    id: StrokeId::from(id.clone()),
                    geometry,
                    dynamics: Dynamics::default(),
                    brush: Brush::default(),
                    semantic_candidates: vec![],
                    intent: StrokeIntent::default(),
                    economy_cost,
                    state: StrokeState::default(),
                    layer: layer.clone().unwrap_or_else(|| "content".into()),
                    z: z.unwrap_or(0),
                    parent: parent.clone().map(ElementId::from),
                    provenance: Provenance {
                        actor: ctx.actor.into(),
                        ..Default::default()
                    },
                    style,
                    primitive: Some(spec),
                    detached: false,
                };
                fx.added.push(id.clone());
                fx.touched.insert(ElementId::from(id.clone()));
                scene.strokes.insert(st.id.clone(), st);
            }
            Op::SetPrimitive {
                id,
                center,
                r,
                rx,
                ry,
                rot,
                coordinate_space,
                z,
            } => {
                let st = scene
                    .strokes
                    .get_mut(&StrokeId::from(id.clone()))
                    .ok_or_else(|| KernelError::UnknownElement(id.clone()))?;
                // 审稿 P6.5：z 分层更新（即使 detached 也允许——分层非几何编辑）。
                if let Some(zv) = z {
                    st.z = *zv;
                }
                let has_geom = center.is_some()
                    || r.is_some()
                    || rx.is_some()
                    || ry.is_some()
                    || rot.is_some();
                if has_geom {
                    let mut spec = st.primitive.ok_or_else(|| {
                        reject(
                            format!("{id} is not a primitive"),
                            vec![json!({"op": "set_stroke_geometry", "id": id})],
                        )
                    })?;
                    if st.detached {
                        return Err(reject(
                            format!("{id} detached (C-11): edit geometry directly"),
                            vec![json!({"op": "set_stroke_geometry", "id": id})],
                        ));
                    }
                    let (dw, dh) = space_divisors(*coordinate_space, &scene.canvas)?;
                    if let Some(c) = center {
                        spec.cx = c[0] / dw;
                        spec.cy = c[1] / dh;
                    }
                    match spec.kind {
                        PrimitiveKind::Circle => {
                            if let Some(r) = r {
                                spec.rx = *r / dw;
                                spec.ry = *r / dh;
                            }
                        }
                        PrimitiveKind::Ellipse | PrimitiveKind::Rect => {
                            if let Some(v) = rx {
                                spec.rx = *v / dw;
                            }
                            if let Some(v) = ry {
                                spec.ry = *v / dh;
                            }
                        }
                    }
                    if let Some(v) = rot {
                        spec.rot = *v;
                    }
                    validate_primitive(spec.cx, spec.cy, spec.rx, spec.ry, spec.rot)?;
                    st.geometry.control_points = primitive_points(&spec);
                    st.economy_cost = EconomyCost::from_geometry(&st.geometry, &scene.canvas);
                    st.primitive = Some(spec);
                }
                fx.touched.insert(ElementId::from(id.clone()));
            }
            Op::SetPayload { id, payload } => {
                let el = get_el(scene, id)?;
                el.payload = payload.clone();
                fx.touched.insert(ElementId::from(id.clone()));
            }
            Op::Ungroup { id } => {
                let gid = ElementId::from(id.clone());
                let g = scene
                    .elements
                    .get(&gid)
                    .ok_or_else(|| KernelError::UnknownElement(id.clone()))?;
                if g.kind != ElementType::Group {
                    return Err(reject(format!("{id} is not a group"), vec![]));
                }
                let parent = g.parent.clone();
                let members: Vec<ElementId> = scene
                    .elements
                    .values()
                    .filter(|e| e.parent.as_ref() == Some(&gid))
                    .map(|e| e.id.clone())
                    .collect();
                for m in members {
                    if let Some(el) = scene.elements.get_mut(&m) {
                        el.parent = parent.clone();
                    }
                    fx.touched.insert(m);
                }
                scene.elements.remove(&gid);
                fx.removed.push(id.clone());
            }
            Op::Group { id, ids, role } => {
                let gid = id.clone().unwrap_or_else(|| next_id(scene, "el_"));
                scene.elements.insert(
                    ElementId::from(gid.clone()),
                    Element {
                        id: ElementId::from(gid.clone()),
                        kind: ElementType::Group,
                        parent: None,
                        layer: "content".into(),
                        z: scene.elements.len() as i64,
                        semantic_role: role.clone().unwrap_or_else(|| "group".into()),
                        role_description: None,
                        style_resolved: BTreeMap::new(),
                        theme_ref: None,
                        payload: Value::Null,
                        constraints: vec![],
                        state: ElementState::Resolved,
                        generated_from: None,
                        detached: false,
                        provenance: Provenance {
                            actor: ctx.actor.into(),
                            ..Default::default()
                        },
                    },
                );
                for m in ids {
                    let el = get_el(scene, m)?;
                    el.parent = Some(ElementId::from(gid.clone()));
                    fx.touched.insert(ElementId::from(m.clone()));
                }
                fx.added.push(gid.clone());
                fx.touched.insert(ElementId::from(gid));
            }
        }
    }
    Ok(fx)
}

#[allow(clippy::too_many_arguments)]
fn insert_constraint(
    scene: &mut Scene,
    cid: String,
    subject: &str,
    kind: &str,
    object: Option<String>,
    params: Value,
    priority: Priority,
    actor: &str,
) {
    scene.constraints.insert(
        ConstraintId::from(cid.clone()),
        Constraint {
            id: ConstraintId::from(cid),
            kind: kind.into(),
            subject: subject.into(),
            object,
            params,
            priority,
            stay: false,
            status: ConstraintStatus::Satisfied,
            provenance: Provenance {
                actor: actor.into(),
                ..Default::default()
            },
        },
    );
}

/// C-04：目标当前内容指纹。stroke → geometry+dynamics+brush；element → 整体 canonical。
pub fn target_fingerprint(scene: &Scene, target: &str) -> Option<ContentKey> {
    if let Some(st) = scene.strokes.get(&StrokeId::from(target)) {
        return st.content_fingerprint().ok();
    }
    if let Some(el) = scene.elements.get(&ElementId::from(target)) {
        return content_key(el).ok();
    }
    None
}

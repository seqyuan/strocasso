//! VisualDescription 构建（C-03：Kernel 单源 + 降级；C-17：Render 只做 computed）。
//! 描述 = Kernel 状态投影 ⋈ Render computed ⋈ Evidence 证据（查询时 join）。

use crate::ops::target_fingerprint;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use strocasso_evidence::{EvidenceStore, JoinStatus};
use strocasso_solver::{Rect, SolveOutcome};
use strocasso_types::*;

/// Render 后端 trait 已上移至 types（render ✗→ kernel 铁律）。
pub use strocasso_types::RenderBackend;

/// 审稿 P5.2：控制点包围盒（归一化 [x,y,w,h]）。空点列 → 零盒。
pub fn stroke_bbox_norm(pts: &[[f64; 2]]) -> [f64; 4] {
    if pts.is_empty() {
        return [0.0; 4];
    }
    let (mut x0, mut y0) = (f64::INFINITY, f64::INFINITY);
    let (mut x1, mut y1) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for [x, y] in pts {
        x0 = x0.min(*x);
        y0 = y0.min(*y);
        x1 = x1.max(*x);
        y1 = y1.max(*y);
    }
    [x0, y0, x1 - x0, y1 - y0]
}

pub fn region_qualitative(rect: &Rect, canvas: &Canvas) -> String {
    let cx = rect.x + rect.w / 2.0;
    if cx < canvas.w / 3.0 {
        "left_band".into()
    } else if cx < 2.0 * canvas.w / 3.0 {
        "center".into()
    } else {
        "right_band".into()
    }
}

pub(crate) fn constraint_sentence(c: &Constraint) -> String {
    let gap = c.params.get("gap").and_then(Value::as_f64).unwrap_or(0.0);
    let obj = c.object.clone().unwrap_or_else(|| "parent".into());
    match c.kind.as_str() {
        "left_of" => format!("{} 位于 {} 左侧，间距 {}px", c.subject, obj, gap),
        "right_of" => format!("{} 位于 {} 右侧，间距 {}px", c.subject, obj, gap),
        "above" => format!("{} 位于 {} 上方，间距 {}px", c.subject, obj, gap),
        "below" => format!("{} 位于 {} 下方，间距 {}px", c.subject, obj, gap),
        "align_top" => format!("{} 与 {} 顶对齐", c.subject, obj),
        "align_left" => format!("{} 与 {} 左对齐", c.subject, obj),
        "center_in" => format!("{} 居中于 {}", c.subject, obj),
        "fill" => format!("{} 填充 {}", c.subject, obj),
        "size" => {
            let w = c
                .params
                .get("w")
                .map(|v| v.to_string())
                .unwrap_or_else(|| "?".into());
            let h = c
                .params
                .get("h")
                .map(|v| v.to_string())
                .unwrap_or_else(|| "?".into());
            format!("{} 尺寸 {}×{}", c.subject, w, h)
        }
        "absolute" => format!("{} 绝对定位（逃生舱）", c.subject),
        "no_overlap" => format!("{} 与 {} 不重叠", c.subject, obj),
        other => format!("{}: {} → {}", other, c.subject, obj),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build(
    scene: &Scene,
    outcome: &SolveOutcome,
    lod: Lod,
    include_computed: bool,
    render: Option<&dyn RenderBackend>,
    evidence: &dyn EvidenceStore,
    touched: &BTreeSet<ElementId>,
    commit: CommitId,
    region: Option<Rect>,
) -> VisualDescription {
    let mut warnings = Vec::new();

    // layout_summary：关系优先（反馈信息公理）。
    let mut summary = format!(
        "画布 {}×{}{}；{} 个元素，{} 条约束，{} 条笔触。",
        scene.canvas.w,
        scene.canvas.h,
        scene.canvas.unit,
        scene.elements.len(),
        scene.constraints.len(),
        scene.strokes.len()
    );
    for c in scene.constraints.values() {
        summary.push(' ');
        summary.push_str(&constraint_sentence(c));
        summary.push('。');
    }

    let computed_values = if include_computed {
        match render {
            Some(r) => r.computed(scene, &outcome.values).ok(),
            None => {
                warnings.push("render backend unavailable: computed fields not_computed".into());
                None
            }
        }
    } else {
        None
    };

    let zero = [0.0; 4];
    let elements: Vec<ElementView> = scene
        .elements
        .iter()
        // A1a LOD：非 full 级折叠图表内部（只显示 chart 容器）。
        .filter(|(_, el)| lod == Lod::Full || el.generated_from.is_none())
        .filter(|(id, _)| match region {
            Some(r) => outcome
                .values
                .get(id)
                .map(|b| b.x < r.x + r.w && r.x < b.x + b.w && b.y < r.y + r.h && r.y < b.y + b.h)
                .unwrap_or(false),
            None => true,
        })
        .map(|(id, el)| {
            let rect = outcome.values.get(id).copied().unwrap_or_default();
            let (bn, bp) = match lod {
                Lod::Relations => (zero, zero),
                Lod::Regions => (
                    [
                        rect.x / scene.canvas.w,
                        rect.y / scene.canvas.h,
                        rect.w / scene.canvas.w,
                        rect.h / scene.canvas.h,
                    ],
                    zero,
                ),
                Lod::Full => (
                    [
                        rect.x / scene.canvas.w,
                        rect.y / scene.canvas.h,
                        rect.w / scene.canvas.w,
                        rect.h / scene.canvas.h,
                    ],
                    [rect.x, rect.y, rect.w, rect.h],
                ),
            };
            let cstat = scene
                .constraints
                .values()
                .filter(|c| c.subject == id.0)
                .map(|c| {
                    outcome
                        .statuses
                        .get(&c.id)
                        .copied()
                        .unwrap_or(ConstraintStatus::Satisfied)
                })
                .fold(ConstraintStatus::Satisfied, |acc, s| {
                    if s == ConstraintStatus::Violated {
                        ConstraintStatus::Violated
                    } else {
                        acc
                    }
                });
            ElementView {
                id: id.clone(),
                role: el.semantic_role.clone(),
                layer: el.layer.clone(),
                z: el.z,
                region_qualitative: region_qualitative(&rect, &scene.canvas),
                bbox_norm: bn,
                bbox_px: bp,
                visibility: if el.state == ElementState::Deprecated {
                    "hidden"
                } else {
                    "visible"
                }
                .into(),
                occlusion: "none".into(),
                constraint_status: cstat,
                state: el.state,
            }
        })
        .collect();

    let mut metric_sources = BTreeMap::new();
    let strokes: Vec<StrokeView> = if lod == Lod::Relations {
        vec![]
    } else {
        scene
            .strokes
            .values()
            .map(|st| {
                let fp = target_fingerprint(scene, &st.id.0).unwrap_or(ContentKey([0u8; 32]));
                let join = evidence.join(&st.id.0, &fp);
                let (status, source, ambiguity, recog) = match join.status {
                    JoinStatus::Matched => {
                        let e = join.entry.as_ref().unwrap();
                        let tag = match e.kind {
                            EvidenceKind::Judged => SourceTag::Judged {
                                instrument: e.instrument.clone(),
                            },
                            _ => SourceTag::Measured {
                                instrument: e.instrument.clone(),
                            },
                        };
                        // B0：指标在 report.derived（兼容旧顶层格式）。
                        let metric = |name: &str| {
                            join.report.as_ref().and_then(|r| {
                                r.get("derived")
                                    .and_then(|d| d.get(name))
                                    .or_else(|| r.get(name))
                                    .and_then(Value::as_f64)
                            })
                        };
                        let amb = metric("ambiguity_entropy");
                        let recog = metric("recognizability");
                        metric_sources.insert(format!("{}.ambiguity_entropy", st.id), tag.clone());
                        if recog.is_some() {
                            metric_sources
                                .insert(format!("{}.recognizability", st.id), tag.clone());
                        }
                        let es = if e.kind == EvidenceKind::Judged {
                            EvidenceStatus::Judged
                        } else {
                            EvidenceStatus::Measured
                        };
                        (es, Some(tag), amb, recog)
                    }
                    JoinStatus::StaleForCurrentContent => {
                        warnings.push(format!("{} evidence stale_for_current_content", st.id));
                        (EvidenceStatus::StaleForCurrentContent, None, None, None)
                    }
                    JoinStatus::NotMeasured => {
                        if !st.semantic_candidates.is_empty() {
                            warnings.push(format!("{} ambiguity declared-only", st.id));
                        }
                        (EvidenceStatus::NotMeasured, None, None, None)
                    }
                };
                let closure_gap = computed_values.as_ref().and_then(|v| {
                    v.get(&st.id.0)
                        .and_then(|s| s.get("closure_gap").and_then(Value::as_f64))
                });
                if closure_gap.is_some() {
                    metric_sources.insert(
                        format!("{}.closure_gap", st.id),
                        SourceTag::Computed {
                            formula: "geometry_v1".into(),
                        },
                    );
                }
                // economy_cost 内核权威推导（审稿 P1.2）→ computed 标签（C-02）。
                metric_sources.insert(
                    format!("{}.economy_cost", st.id),
                    SourceTag::Computed {
                        formula: ECONOMY_FORMULA.into(),
                    },
                );
                // 审稿 P5.2：几何/样式摘要。bbox/n_ctrl 为 computed:geometry_v1；
                // color/width/fill/closed/z/parent/layer 为 declared（不打标签）。
                let bbox_norm = stroke_bbox_norm(&st.geometry.control_points);
                metric_sources.insert(
                    format!("{}.bbox_norm", st.id),
                    SourceTag::Computed {
                        formula: ECONOMY_FORMULA.into(),
                    },
                );
                metric_sources.insert(
                    format!("{}.n_ctrl", st.id),
                    SourceTag::Computed {
                        formula: ECONOMY_FORMULA.into(),
                    },
                );
                // 审稿 P6.1：subject 为本 stroke 的约束状态折叠。
                let cstat = scene
                    .constraints
                    .values()
                    .filter(|c| c.subject == st.id.0)
                    .map(|c| {
                        outcome
                            .statuses
                            .get(&c.id)
                            .copied()
                            .unwrap_or(ConstraintStatus::Satisfied)
                    })
                    .fold(ConstraintStatus::Satisfied, |acc, s| {
                        if s == ConstraintStatus::Violated {
                            ConstraintStatus::Violated
                        } else {
                            acc
                        }
                    });
                StrokeView {
                    id: st.id.clone(),
                    declared_candidates: st
                        .semantic_candidates
                        .iter()
                        .map(|c| c.role.clone())
                        .collect(),
                    measured_ambiguity: ambiguity,
                    measured_recognizability: recog,
                    measurement_source: source,
                    evidence_ref: join.entry.as_ref().map(|e| e.report_ref.clone()),
                    evidence_status: status,
                    closure_gap,
                    cost: st.economy_cost.total,
                    state: st.state,
                    bbox_norm,
                    color: st.style.color.clone(),
                    width: st.style.width,
                    fill: st.style.fill.clone(),
                    closed: st.geometry.closure == Closure::Closed,
                    n_ctrl: st.economy_cost.n_ctrl,
                    z: st.z,
                    parent: st.parent.as_ref().map(|p| p.0.clone()),
                    layer: st.layer.clone(),
                    constraint_status: cstat,
                    geometry_kind: match st.geometry.kind {
                        GeometryKind::Bezier => "bezier".into(),
                        GeometryKind::Polyline => "polyline".into(),
                    },
                    control_points: st.geometry.control_points.clone(),
                    cap: st.style.cap.map(|c| c.as_str().to_string()),
                    join: st.style.join.map(|j| j.as_str().to_string()),
                }
            })
            .collect()
    };

    let moved_by_solver: Vec<String> = outcome
        .changed
        .iter()
        .filter(|(id, _)| !touched.contains(id))
        .map(|(id, a)| format!("{id}.{}", a.as_str()))
        .collect();

    let mut unresolved: Vec<Unresolved> = scene
        .elements
        .values()
        .filter(|e| e.state == ElementState::Placeholder)
        .map(|e| Unresolved {
            id: e.id.to_string(),
            kind: "placeholder".into(),
        })
        .collect();
    for u in &outcome.underdetermined {
        unresolved.push(Unresolved {
            id: u.clone(),
            kind: "underdetermined".into(),
        });
    }

    let spent: f64 = scene.strokes.values().map(|s| s.economy_cost.total).sum();
    let budget = scene.economy.global_cost_budget;

    let affected_regions: Vec<String> = outcome
        .changed
        .iter()
        .filter_map(|(id, _)| {
            outcome
                .values
                .get(id)
                .map(|r| region_qualitative(r, &scene.canvas))
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    VisualDescription {
        render_id: format!("r_{}", commit),
        commit,
        mode: RenderMode::Summary,
        lod,
        canvas: scene.canvas.clone(),
        layout_summary: summary,
        elements,
        strokes,
        solver_facts: SolverFacts {
            violated: outcome.violated.clone(),
            underdetermined: outcome.underdetermined.clone(),
            moved_by_solver,
        },
        economy: EconomyView {
            budget,
            spent,
            remaining: budget.map(|b| b - spent),
            calibration: "uncalibrated".into(),
        },
        unresolved,
        warnings,
        metric_sources,
        affected_regions,
    }
}

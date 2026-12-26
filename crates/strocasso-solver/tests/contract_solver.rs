//! 求解器契约测试：C-13 稳定性 / C-14 错误契约（solver 层转绿；kernel 层仍 ignored）。

use proptest::prelude::*;
use serde_json::json;
use std::collections::BTreeMap;
use strocasso_solver::{LayoutSolver, SolveError, SOLVER_RULES};
use strocasso_types::*;

fn el(id: &str) -> Element {
    Element {
        id: ElementId::from(id),
        kind: ElementType::Shape,
        parent: None,
        layer: "content".into(),
        z: 0,
        semantic_role: "test".into(),
        role_description: None,
        style_resolved: BTreeMap::new(),
        theme_ref: None,
        payload: serde_json::Value::Null,
        constraints: vec![],
        state: ElementState::Resolved,
        generated_from: None,
        detached: false,
        provenance: Provenance::default(),
    }
}

fn elements(ids: &[&str]) -> BTreeMap<ElementId, Element> {
    ids.iter()
        .map(|id| (ElementId::from(*id), el(id)))
        .collect()
}

fn con(
    id: &str,
    kind: &str,
    subject: &str,
    object: Option<&str>,
    params: serde_json::Value,
    priority: Priority,
) -> Constraint {
    Constraint {
        id: ConstraintId::from(id),
        kind: kind.into(),
        subject: subject.into(),
        object: object.map(|s| s.into()),
        params,
        priority,
        stay: false,
        status: ConstraintStatus::Satisfied,
        provenance: Provenance::default(),
    }
}

fn canvas() -> Canvas {
    Canvas {
        w: 1200.0,
        h: 800.0,
        unit: "px".into(),
    }
}

/// C-13：anchor + stay → 编辑不重排；弱偏好不得移动强锚定元素。
#[test]
fn c13_edit_does_not_rearrange() {
    let els = elements(&["el_main"]);
    let mut solver = LayoutSolver::new(canvas());
    solver.sync_elements(&els).unwrap();
    solver
        .set_constraint(
            &con(
                "c_size",
                "size",
                "el_main",
                None,
                json!({"w": "70%canvas.w", "h": "70%canvas.h"}),
                Priority::Required,
            ),
            &els,
        )
        .unwrap();
    solver
        .set_constraint(
            &con(
                "c_pos",
                "absolute",
                "el_main",
                None,
                json!({"x": 180, "y": 120}),
                Priority::Required,
            ),
            &els,
        )
        .unwrap();
    let out = solver.solve().unwrap();
    let main0 = out.values[&ElementId::from("el_main")];
    assert_eq!(
        (main0.x, main0.y, main0.w, main0.h),
        (180.0, 120.0, 840.0, 560.0)
    );

    // anchor 主图。
    solver
        .set_anchor(&ElementId::from("el_main"), true)
        .unwrap();

    // 添加图例：left_of(main, gap=12, align=top) + size。
    let mut els = els;
    els.insert(ElementId::from("el_legend"), el("el_legend"));
    solver.sync_elements(&els).unwrap();
    solver
        .set_constraint(
            &con(
                "c_legend_size",
                "size",
                "el_legend",
                None,
                json!({"w": 180, "h": 220}),
                Priority::Required,
            ),
            &els,
        )
        .unwrap();
    solver
        .set_constraint(
            &con(
                "c_legend_pos",
                "left_of",
                "el_legend",
                Some("el_main"),
                json!({"gap": 12, "align": "top"}),
                Priority::Required,
            ),
            &els,
        )
        .unwrap();
    let out = solver.solve().unwrap();
    let main1 = out.values[&ElementId::from("el_main")];
    assert_eq!(main1, main0, "C-13：加图例不得移动主图");
    let legend = out.values[&ElementId::from("el_legend")];
    assert!((legend.x + legend.w + 12.0 - main1.x).abs() < 1e-6);
    assert!((legend.y - main1.y).abs() < 1e-6);
    assert!(out.changed.iter().all(|(id, _)| id.0 != "el_main"));

    // 弱偏好（medium）试图移动强锚定主图 → 主图不动，偏好被违反。
    solver
        .set_constraint(
            &con(
                "c_pref",
                "absolute",
                "el_main",
                None,
                json!({"x": 0}),
                Priority::Medium,
            ),
            &els,
        )
        .unwrap();
    let out = solver.solve().unwrap();
    assert_eq!(
        out.values[&ElementId::from("el_main")],
        main0,
        "C-13：strong stay 胜过 medium 偏好"
    );
    assert_eq!(
        out.statuses[&ConstraintId::from("c_pref")],
        ConstraintStatus::Violated
    );
}

/// C-13：弱 stay 保持欠约束自由度不动。
#[test]
fn c13_weak_stay_holds_free_dof() {
    let els = elements(&["el_a", "el_b"]);
    let mut solver = LayoutSolver::new(canvas());
    solver.sync_elements(&els).unwrap();
    solver
        .set_constraint(
            &con(
                "c_ax",
                "absolute",
                "el_a",
                None,
                json!({"x": 50}),
                Priority::Required,
            ),
            &els,
        )
        .unwrap();
    let out = solver.solve().unwrap();
    assert_eq!(out.values[&ElementId::from("el_a")].y, 0.0);
    assert!(out.underdetermined.contains(&"el_a.y".to_string()));

    // 无关编辑：el_b 定位。
    solver
        .set_constraint(
            &con(
                "c_b",
                "absolute",
                "el_b",
                None,
                json!({"x": 300, "y": 400, "w": 10, "h": 10}),
                Priority::Required,
            ),
            &els,
        )
        .unwrap();
    let out = solver.solve().unwrap();
    assert_eq!(
        out.values[&ElementId::from("el_a")].y,
        0.0,
        "C-13：未触碰自由度保持"
    );
}

/// C-14：required 冲突 → 原子拒绝 + 冲突集 + repair_options；状态不变。
#[test]
fn c14_conflict_atomic_rejection() {
    let els = elements(&["el_a"]);
    let mut solver = LayoutSolver::new(canvas());
    solver.sync_elements(&els).unwrap();
    solver
        .set_constraint(
            &con(
                "c1",
                "absolute",
                "el_a",
                None,
                json!({"x": 10}),
                Priority::Required,
            ),
            &els,
        )
        .unwrap();
    solver.solve().unwrap();

    let err = solver
        .set_constraint(
            &con(
                "c2",
                "absolute",
                "el_a",
                None,
                json!({"x": 20}),
                Priority::Required,
            ),
            &els,
        )
        .unwrap_err();
    match err {
        SolveError::Conflict {
            conflicts,
            explanation,
            repair_options,
        } => {
            assert!(conflicts.contains(&ConstraintId::from("c1")));
            assert!(conflicts.contains(&ConstraintId::from("c2")));
            assert!(!explanation.is_empty());
            assert!(!repair_options.is_empty(), "C-14：必须给可执行修复建议");
        }
        other => panic!("expected Conflict, got {other:?}"),
    }
    // 状态不变：el_a.x 仍为 10。
    let out = solver.solve().unwrap();
    assert_eq!(out.values[&ElementId::from("el_a")].x, 10.0);
}

/// 优先级：required 胜过 strong；strong 被违反但可报告。
#[test]
fn priority_required_beats_strong() {
    let els = elements(&["el_a"]);
    let mut solver = LayoutSolver::new(canvas());
    solver.sync_elements(&els).unwrap();
    solver
        .set_constraint(
            &con(
                "c_req",
                "absolute",
                "el_a",
                None,
                json!({"x": 10}),
                Priority::Required,
            ),
            &els,
        )
        .unwrap();
    solver
        .set_constraint(
            &con(
                "c_strong",
                "absolute",
                "el_a",
                None,
                json!({"x": 20}),
                Priority::Strong,
            ),
            &els,
        )
        .unwrap();
    let out = solver.solve().unwrap();
    assert_eq!(out.values[&ElementId::from("el_a")].x, 10.0);
    assert_eq!(
        out.statuses[&ConstraintId::from("c_strong")],
        ConstraintStatus::Violated
    );
    assert_eq!(
        out.statuses[&ConstraintId::from("c_req")],
        ConstraintStatus::Satisfied
    );
}

/// C-14：引用环提交时拒绝。
#[test]
fn c14_cycle_rejected() {
    let els = elements(&["el_a", "el_b"]);
    let mut solver = LayoutSolver::new(canvas());
    solver.sync_elements(&els).unwrap();
    solver
        .set_constraint(
            &con(
                "c1",
                "absolute",
                "el_a",
                None,
                json!({"x": "el_b.x + 1"}),
                Priority::Required,
            ),
            &els,
        )
        .unwrap();
    let err = solver
        .set_constraint(
            &con(
                "c2",
                "absolute",
                "el_b",
                None,
                json!({"x": "el_a.x + 1"}),
                Priority::Required,
            ),
            &els,
        )
        .unwrap_err();
    assert!(matches!(err, SolveError::Cycle { .. }), "got {err:?}");
}

/// C-10：同序列两次构建 → 同解（canonical 字节相等）。
#[test]
fn c10_deterministic_replay() {
    fn build() -> Vec<u8> {
        let els = elements(&["el_a", "el_b"]);
        let mut solver = LayoutSolver::new(canvas());
        solver.sync_elements(&els).unwrap();
        solver
            .set_constraint(
                &con(
                    "c1",
                    "absolute",
                    "el_a",
                    None,
                    json!({"x": 10, "y": 20, "w": 100, "h": 50}),
                    Priority::Required,
                ),
                &els,
            )
            .unwrap();
        solver
            .set_constraint(
                &con(
                    "c2",
                    "left_of",
                    "el_b",
                    Some("el_a"),
                    json!({"gap": 12, "align": "top"}),
                    Priority::Required,
                ),
                &els,
            )
            .unwrap();
        solver
            .set_constraint(
                &con(
                    "c3",
                    "size",
                    "el_b",
                    None,
                    json!({"w": 80, "h": 50}),
                    Priority::Required,
                ),
                &els,
            )
            .unwrap();
        let out = solver.solve().unwrap();
        strocasso_types::canonical_bytes(&out.values).unwrap()
    }
    assert_eq!(build(), build());
    assert_eq!(SOLVER_RULES, "solver_rules_v1");
}

/// no_overlap 解后检查（A0 非线性约束处理）。
#[test]
fn no_overlap_post_solve_check() {
    let els = elements(&["el_a", "el_b"]);
    let mut solver = LayoutSolver::new(canvas());
    solver.sync_elements(&els).unwrap();
    solver
        .set_constraint(
            &con(
                "ca",
                "absolute",
                "el_a",
                None,
                json!({"x": 0, "y": 0, "w": 100, "h": 100}),
                Priority::Required,
            ),
            &els,
        )
        .unwrap();
    solver
        .set_constraint(
            &con(
                "cb",
                "absolute",
                "el_b",
                None,
                json!({"x": 50, "y": 50, "w": 100, "h": 100}),
                Priority::Required,
            ),
            &els,
        )
        .unwrap();
    solver
        .set_constraint(
            &con(
                "cn",
                "no_overlap",
                "el_a",
                Some("el_b"),
                json!({}),
                Priority::Required,
            ),
            &els,
        )
        .unwrap();
    let out = solver.solve().unwrap();
    assert_eq!(
        out.statuses[&ConstraintId::from("cn")],
        ConstraintStatus::Violated
    );
}

proptest! {
    /// C-13 性质：新增无关元素的 required 定位，不移动已有元素。
    #[test]
    fn c13_stability_proptest(
        ax in 0.0f64..500.0, ay in 0.0f64..500.0,
        bx in 0.0f64..500.0, by in 0.0f64..500.0,
        cx in 0.0f64..500.0, cy in 0.0f64..500.0,
    ) {
        let mut els = elements(&["el_a", "el_b"]);
        let mut solver = LayoutSolver::new(canvas());
        solver.sync_elements(&els).unwrap();
        solver.set_constraint(&con("ca", "absolute", "el_a", None, json!({"x": ax, "y": ay, "w": 40, "h": 30}), Priority::Required), &els).unwrap();
        solver.set_constraint(&con("cb", "absolute", "el_b", None, json!({"x": bx, "y": by, "w": 40, "h": 30}), Priority::Required), &els).unwrap();
        let before = solver.solve().unwrap().values;

        els.insert(ElementId::from("el_c"), el("el_c"));
        solver.sync_elements(&els).unwrap();
        solver.set_constraint(&con("cc", "absolute", "el_c", None, json!({"x": cx, "y": cy, "w": 40, "h": 30}), Priority::Required), &els).unwrap();
        let after = solver.solve().unwrap();
        prop_assert_eq!(after.values[&ElementId::from("el_a")], before[&ElementId::from("el_a")]);
        prop_assert_eq!(after.values[&ElementId::from("el_b")], before[&ElementId::from("el_b")]);
    }
}

/// C-14 / IIS v2：不可约不可行子集——重复约束场景下 v1 只报新约束，
/// IIS 必须给出二元最小集，且移除任一成员后其余可行（不可约性）。
#[test]
fn c14_iis_minimal_conflict_set() {
    let els = elements(&["el_a"]);
    let mut solver = LayoutSolver::new(canvas());
    solver.sync_elements(&els).unwrap();
    let c1 = con(
        "c1",
        "absolute",
        "el_a",
        None,
        json!({"x": 10}),
        Priority::Required,
    );
    let c2 = con(
        "c2",
        "absolute",
        "el_a",
        None,
        json!({"x": 10}),
        Priority::Required,
    );
    let c3 = con(
        "c3",
        "absolute",
        "el_a",
        None,
        json!({"x": 20}),
        Priority::Required,
    );
    solver.set_constraint(&c1, &els).unwrap();
    solver.set_constraint(&c2, &els).unwrap();
    let err = solver.set_constraint(&c3, &els).unwrap_err();
    let conflicts = match err {
        SolveError::Conflict { conflicts, .. } => conflicts,
        other => panic!("expected Conflict, got {other:?}"),
    };
    assert!(
        conflicts.contains(&ConstraintId::from("c3")),
        "新约束必在 IIS"
    );
    assert_eq!(
        conflicts.len(),
        2,
        "IIS 最小：新 + 重复者之一，got {conflicts:?}"
    );
    // 不可约性：IIS 子集移除任一成员 → 其余可行（子集性质，非全集）。
    let all = [c1, c2, c3];
    for m in &conflicts {
        let mut s2 = LayoutSolver::new(canvas());
        s2.sync_elements(&els).unwrap();
        for c in &all {
            if conflicts.contains(&c.id) && &c.id != m {
                s2.set_constraint(c, &els)
                    .unwrap_or_else(|e| panic!("IIS minus {m} should be feasible: {e:?}"));
            }
        }
        s2.solve().unwrap();
    }
}

/// 审稿 P6.1：测试用 stroke（中性默认）。
fn stroke(id: &str, pts: Vec<[f64; 2]>) -> Stroke {
    Stroke {
        id: StrokeId::from(id),
        geometry: Geometry {
            kind: GeometryKind::Polyline,
            control_points: pts,
            closure: Closure::Open,
        },
        dynamics: Dynamics::default(),
        brush: Brush::default(),
        style: StrokeStyle::default(),
        primitive: None,
        detached: false,
        semantic_candidates: vec![],
        intent: StrokeIntent::default(),
        economy_cost: EconomyCost::default(),
        state: StrokeState::default(),
        layer: "content".into(),
        z: 0,
        parent: None,
        provenance: Provenance::default(),
    }
}

/// 审稿 P6.1：coincide 锚点约束——stroke 平移求解；锚定参考不动。
#[test]
fn p6_coincide_stroke_anchor_translation() {
    let mut sv = LayoutSolver::new(canvas());
    let els = elements(&[]);
    sv.sync_elements(&els).unwrap();
    let mut strokes = BTreeMap::new();
    strokes.insert(
        StrokeId::from("fork"),
        stroke(
            "fork",
            vec![
                [100.0 / 1200.0, 100.0 / 800.0],
                [200.0 / 1200.0, 300.0 / 800.0],
            ],
        ),
    );
    strokes.insert(
        StrokeId::from("wheel"),
        stroke(
            "wheel",
            vec![
                [550.0 / 1200.0, 350.0 / 800.0],
                [650.0 / 1200.0, 350.0 / 800.0],
                [650.0 / 1200.0, 450.0 / 800.0],
                [550.0 / 1200.0, 450.0 / 800.0],
            ],
        ),
    );
    sv.sync_strokes(&strokes).unwrap();
    sv.set_anchor_stroke(&StrokeId::from("fork"), true).unwrap();
    let c = con(
        "c1",
        "coincide",
        "wheel",
        Some("fork"),
        json!({"subject_anchor":"center","object_anchor":"last"}),
        Priority::Required,
    );
    sv.set_constraint(&c, &els).unwrap();
    let out = sv.solve().unwrap();
    let t = out.stroke_translations[&StrokeId::from("wheel")];
    assert!((t[0] + 400.0).abs() < 1e-6, "tx: {t:?}");
    assert!((t[1] + 100.0).abs() < 1e-6, "ty: {t:?}");
    let tf = out.stroke_translations[&StrokeId::from("fork")];
    assert!(
        tf[0].abs() < 1e-9 && tf[1].abs() < 1e-9,
        "fork anchored: {tf:?}"
    );
    assert_eq!(
        out.statuses[&ConstraintId::from("c1")],
        ConstraintStatus::Satisfied
    );
    assert!(out.stroke_changed.contains(&StrokeId::from("wheel")));
}

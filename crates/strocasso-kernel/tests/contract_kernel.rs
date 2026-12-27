//! 行为层契约测试。编号引用 contracts.md。
//! A0 转绿：C-03/04/06/07/08/12/13/14/15/17。
//! 仍 ignored（后续里程碑）：C-05(A2) / C-11(A1a) / C-16(A1b) / C-18(A2)。

use serde_json::{json, Value};
use std::sync::Arc;
use strocasso_evidence::{EvidenceStore, InMemoryEvidence, NoopEvidence};
use strocasso_fonts::StubMetrics;
use strocasso_gate::LocalGateStub;
use strocasso_kernel::{BranchOp, Kernel, KernelError, Op};
use strocasso_types::*;

fn op(v: Value) -> Op {
    serde_json::from_value(v).unwrap()
}

fn canvas() -> Canvas {
    Canvas {
        w: 1200.0,
        h: 800.0,
        unit: "px".into(),
    }
}

fn kernel_with(evidence: Arc<dyn EvidenceStore>) -> Kernel {
    Kernel::new(
        dag_empty_scene(),
        Arc::new(StubMetrics),
        evidence,
        Arc::new(LocalGateStub::new()),
    )
}

fn dag_empty_scene() -> Scene {
    strocasso_kernel::dag::empty_scene("s_001", canvas())
}

fn kernel() -> Kernel {
    kernel_with(Arc::new(InMemoryEvidence::new()))
}

fn add_main(k: &mut Kernel) {
    k.apply_ops(
        "llm_actor",
        "建立主图",
        vec![
            op(json!({"op": "add_element", "id": "el_main", "role": "main_plot", "type": "shape",
                      "size": {"w": "70%canvas.w", "h": "70%canvas.h"}, "at": {"x": 180, "y": 120}})),
            op(json!({"op": "anchor", "id": "el_main"})),
        ],
        None,
        None,
    )
    .unwrap();
}

/// C-03：describe 单源 + 降级。无 Render/无证据时结构查询不阻塞。
#[test]
fn c03_describe_degrades_without_render() {
    let mut k = kernel_with(Arc::new(NoopEvidence));
    add_main(&mut k);
    let d = k.describe(Lod::Relations, true);
    assert!(!d.layout_summary.is_empty(), "layout_summary 始终可用");
    assert!(
        d.warnings.iter().any(|w| w.contains("not_computed")),
        "Render 不可用 → computed 降级标记"
    );
    // 结构查询不被阻塞：无 render backend 仍返回完整 solver_facts。
    let d2 = k.describe(Lod::Full, false);
    assert!(!d2.elements.is_empty());
}

/// C-04：freeze 校验证据内容键；内容变化后旧证据 stale。
#[test]
fn c04_freeze_validates_content_key() {
    let evidence = Arc::new(InMemoryEvidence::new());
    let mut scene = dag_empty_scene();
    scene
        .strokes
        .insert(StrokeId::from("st_012"), sample_stroke());
    let mut k = Kernel::new(
        scene,
        Arc::new(StubMetrics),
        evidence.clone(),
        Arc::new(LocalGateStub::new()),
    );

    let fp = k.scene().strokes[&StrokeId::from("st_012")]
        .content_fingerprint()
        .unwrap();
    let key = evidence_key(&fp, &json!({"mode": "line_only"}), "sketchclf_v2", Some(1)).unwrap();
    let entry = EvidenceEntry::new(
        key,
        "st_012",
        EvidenceKind::Measured,
        "sketchclf_v2",
        Some(1),
        "object://e/cr_1",
        k.head(),
        ReplayPolicy::Recompute,
    )
    .unwrap();
    evidence
        .put(
            entry,
            json!({"report_id": "cr_1", "ambiguity_entropy": 0.91}),
            &fp,
        )
        .unwrap();

    // 证据匹配 → freeze 成功。
    k.apply_ops(
        "llm_actor", "冻结多义",
        vec![op(json!({"op": "freeze", "targets": ["st_012"], "reason": "保留多义", "evidence": "cr_1"}))],
        None, None,
    )
    .unwrap();
    assert_eq!(
        k.scene().strokes[&StrokeId::from("st_012")].state,
        StrokeState::Frozen
    );

    // 内容变化 → 旧证据 stale → 拒绝。
    k.apply_ops(
        "llm_actor", "改几何",
        vec![op(json!({"op": "set_stroke_geometry", "id": "st_012", "control_points": [[0.9, 0.9], [0.8, 0.8]]}))],
        None, None,
    )
    .unwrap();
    let err = k
        .apply_ops(
            "llm_actor",
            "再冻结",
            vec![op(
                json!({"op": "freeze", "targets": ["st_012"], "reason": "r", "evidence": "cr_1"}),
            )],
            None,
            None,
        )
        .unwrap_err();
    assert!(
        matches!(err, KernelError::EvidenceStale { .. }),
        "got {err:?}"
    );
}

/// C-06：幂等重试语义。
#[test]
fn c06_idempotent_retry_semantics() {
    let mut k = kernel();
    let ops = vec![op(
        json!({"op": "add_element", "id": "el_a", "role": "box", "at": {"x": 10, "y": 20}}),
    )];
    let ops_value = serde_json::to_value(&ops).unwrap();
    let key = IdempotencyKey::new(
        "llm_actor",
        SceneId::from("s_001"),
        ops_value.as_array().unwrap(),
    )
    .unwrap();
    let base = k.head();

    let r1 = k
        .apply_ops(
            "llm_actor",
            "t",
            ops.clone(),
            Some(base.clone()),
            Some(key.clone()),
        )
        .unwrap();
    assert_eq!(r1.status, TxStatus::Committed);

    // 响应丢失后重试：同键同 ops，base 已过期 → 返回原结果 + current_head。
    let r2 = k
        .apply_ops(
            "llm_actor",
            "t",
            ops.clone(),
            Some(base.clone()),
            Some(key.clone()),
        )
        .unwrap();
    assert_eq!(r2.result_commit, r1.result_commit, "同键同 ops 返回原结果");
    assert_eq!(
        r2.current_head,
        Some(k.head()),
        "附 current_head 供客户端重规划"
    );

    // 同键不同 ops（伪造 ops_hash）→ 拒绝 reuse。
    let forged = IdempotencyKey {
        actor: "llm_actor".into(),
        scene: SceneId::from("s_001"),
        ops_hash: ContentKey::from_bytes(b"different-ops"),
    };
    let err = k
        .apply_ops("llm_actor", "t", ops, Some(base), Some(forged))
        .unwrap_err();
    assert!(matches!(err, KernelError::IdempotencyKeyReuse));
}

/// C-07：证据写入不移动 head、不失效并发 base。
#[test]
fn c07_evidence_write_does_not_move_head() {
    let evidence = Arc::new(InMemoryEvidence::new());
    let mut k = kernel_with(evidence.clone());
    add_main(&mut k);
    let head = k.head();

    let fp = ContentKey::from_bytes(b"some-content");
    let entry = EvidenceEntry::new(
        ContentKey::from_bytes(b"key"),
        "el_main",
        EvidenceKind::Measured,
        "sketchclf_v2",
        None,
        "object://e/1",
        head.clone(),
        ReplayPolicy::Recompute,
    )
    .unwrap();
    evidence
        .put(entry, json!({"report_id": "cr_x"}), &fp)
        .unwrap();

    assert_eq!(k.head(), head, "C-07：测量不移动 head");
    // 并发 base 仍然有效。
    k.apply_ops(
        "llm_actor",
        "后续编辑",
        vec![op(
            json!({"op": "add_element", "id": "el_b", "role": "box", "at": {"x": 1, "y": 1}}),
        )],
        Some(head),
        None,
    )
    .unwrap();
}

/// C-08：闸门生命周期（kernel 集成）。
#[test]
fn c08_gate_lifecycle() {
    let mut k = kernel();
    k.apply_ops(
        "llm_actor",
        "t",
        vec![op(
            json!({"op": "add_element", "id": "el_x", "role": "box"}),
        )],
        None,
        None,
    )
    .unwrap();

    // 无 token 硬删除 → gate_required + request_id。
    let err = k
        .apply_ops(
            "llm_actor",
            "删",
            vec![op(
                json!({"op": "remove_element", "id": "el_x", "mode": "hard"}),
            )],
            None,
            None,
        )
        .unwrap_err();
    let rid = match err {
        KernelError::GateRequired { request_id, .. } => request_id,
        other => panic!("expected GateRequired, got {other:?}"),
    };
    // agent 自签被拒。
    assert!(k.gate().approve(&rid, "llm_actor").is_err());
    // 人工签发 → token。
    let token = k.gate().approve(&rid, "user").unwrap();
    k.apply_ops(
        "llm_actor",
        "删",
        vec![op(
            json!({"op": "remove_element", "id": "el_x", "mode": "hard", "gate_token": token}),
        )],
        None,
        None,
    )
    .unwrap();
    assert!(!k.scene().elements.contains_key(&ElementId::from("el_x")));
}

/// C-12：declared-only 不得 freeze；显式 override 可审计。
#[test]
fn c12_declared_only_cannot_freeze() {
    let mut k = kernel();
    add_main(&mut k);
    let err = k
        .apply_ops(
            "llm_actor",
            "冻结",
            vec![op(
                json!({"op": "freeze", "targets": ["el_main"], "reason": "看起来不错"}),
            )],
            None,
            None,
        )
        .unwrap_err();
    assert!(matches!(err, KernelError::DeclaredOnlyFreeze));

    k.apply_ops(
        "llm_actor", "冻结",
        vec![op(json!({"op": "freeze", "targets": ["el_main"], "reason": "人工确认", "override_reason": "用户口头接受"}))],
        None, None,
    )
    .unwrap();
    let el = &k.scene().elements[&ElementId::from("el_main")];
    assert_eq!(el.state, ElementState::Frozen);
    assert!(
        el.provenance
            .reason
            .as_deref()
            .unwrap()
            .contains("override"),
        "override 入审计"
    );
}

/// C-13：编辑不重排（kernel 层）。
#[test]
fn c13_edit_does_not_rearrange() {
    let mut k = kernel();
    add_main(&mut k);
    let main_before = k
        .describe(Lod::Full, false)
        .elements
        .iter()
        .find(|e| e.id.0 == "el_main")
        .unwrap()
        .bbox_px;

    let r = k.apply_ops(
        "llm_actor", "加图例",
        vec![
            op(json!({"op": "add_element", "id": "el_legend", "role": "legend", "size": {"w": 180, "h": 220}})),
            op(json!({"op": "set_constraint", "subject": "el_legend", "type": "left_of", "object": "el_main",
                      "params": {"gap": 12, "align": "top"}, "priority": "required"})),
        ],
        None, None,
    )
    .unwrap();
    assert!(
        !r.solver_facts
            .moved_by_solver
            .iter()
            .any(|m| m.starts_with("el_main")),
        "C-13：主图不得被动移动"
    );
    let main_after = k
        .describe(Lod::Full, false)
        .elements
        .iter()
        .find(|e| e.id.0 == "el_main")
        .unwrap()
        .bbox_px;
    assert_eq!(main_before, main_after);
}

/// C-14：错误契约（kernel 层）——原子拒绝 + repair_options，状态不变。
#[test]
fn c14_rejection_has_repair_options() {
    let mut k = kernel();
    k.apply_ops(
        "llm_actor",
        "t",
        vec![op(
            json!({"op": "add_element", "id": "el_a", "role": "box", "at": {"x": 10}}),
        )],
        None,
        None,
    )
    .unwrap();
    let head = k.head();
    let err = k.apply_ops(
        "llm_actor", "冲突",
        vec![op(json!({"op": "set_constraint", "subject": "el_a", "type": "absolute", "params": {"x": 20}, "priority": "required"}))],
        None, None,
    )
    .unwrap_err();
    match err {
        KernelError::Rejected { repair_options, .. } => assert!(!repair_options.is_empty()),
        other => panic!("expected Rejected, got {other:?}"),
    }
    assert_eq!(k.head(), head, "C-14：拒绝后状态不变");
}

/// C-15：导入消毒。
#[test]
fn c15_import_sanitize() {
    let mut scene = serde_json::to_value(dag_empty_scene()).unwrap();
    scene["elements"] = json!({});
    // 脚本样内容拒绝。
    let mut evil = scene.clone();
    evil["semantic_index"] = json!({"x": "<script>alert(1)</script>"});
    assert!(matches!(
        Kernel::import_scene(evil),
        Err(KernelError::Sanitize(_))
    ));
    // 控制字符剥离。
    let mut ctrl = scene.clone();
    ctrl["process_archive"] = json!("archive/\u{0007}x.jsonl");
    let ok = Kernel::import_scene(ctrl).unwrap();
    assert!(!ok.process_archive.contains('\u{0007}'));
    // 合法场景通过。
    assert!(Kernel::import_scene(scene).is_ok());
}

/// C-17：缓存不是权威——重建后描述一致。
#[test]
fn c17_cache_not_authority() {
    let mut k = kernel();
    add_main(&mut k);
    let d1 = canonical_bytes(&k.describe(Lod::Full, false)).unwrap();
    k.rebuild_cache();
    let d2 = canonical_bytes(&k.describe(Lod::Full, false)).unwrap();
    assert_eq!(d1, d2, "C-17：从 DAG 状态重建一致");
}

/// 分支/回滚冒烟（A3 完整契约前的最小行为）。
#[test]
fn branch_and_rollback_smoke() {
    let mut k = kernel();
    add_main(&mut k);
    let head = k.head();
    k.apply_ops(
        "llm_actor",
        "t",
        vec![op(
            json!({"op": "add_element", "id": "el_b", "role": "box", "at": {"x": 5, "y": 5}}),
        )],
        None,
        None,
    )
    .unwrap();
    assert!(k.scene().elements.contains_key(&ElementId::from("el_b")));
    k.branch_op("llm_actor", BranchOp::Rollback { commit: k.head() })
        .unwrap();
    assert!(!k.scene().elements.contains_key(&ElementId::from("el_b")));
    assert_eq!(k.head(), head);
    k.branch_op(
        "llm_actor",
        BranchOp::Branch {
            name: "alt".into(),
            from: Some(head.clone()),
        },
    )
    .unwrap();
}

/// resize 替换已有 size 约束，不叠加第二个 required size。
#[test]
fn resize_replaces_size_constraint() {
    let mut k = kernel();
    k.apply_ops("llm_actor", "t", vec![op(json!({"op": "add_element", "id": "el_a", "role": "box", "size": {"w": 100, "h": 50}, "at": {"x": 10, "y": 10}}))], None, None).unwrap();
    k.apply_ops(
        "llm_actor",
        "t",
        vec![op(json!({"op": "resize", "id": "el_a", "w": 200}))],
        None,
        None,
    )
    .unwrap();
    let sizes: Vec<_> = k
        .scene()
        .constraints
        .values()
        .filter(|c| c.subject == "el_a" && c.kind == "size")
        .collect();
    assert_eq!(sizes.len(), 1, "resize 必须替换而非叠加");
    let d = k.describe(Lod::Full, false);
    let b = d
        .elements
        .iter()
        .find(|e| e.id.0 == "el_a")
        .unwrap()
        .bbox_px;
    assert_eq!(b[2], 200.0);
    assert_eq!(b[3], 50.0, "未指定分量保留");
}

/// C-11：图表展开 + detached 幸存 + 外部约束转 placeholder（A1a 转绿）。
#[test]
fn c11_chart_detached_survives_regen() {
    let mut k = kernel();
    let spec = json!({"chart_spec": {
        "data": {"values": [{"c": "a", "v": 10}, {"c": "b", "v": 20}, {"c": "c", "v": 30}]},
        "mark": "bar",
        "encoding": {"x": {"field": "c"}, "y": {"field": "v"}}
    }});
    k.apply_ops("llm_actor", "图表", vec![
        op(json!({"op": "add_element", "id": "el_chart", "role": "chart", "type": "chart",
                  "size": {"w": 600, "h": 400}, "at": {"x": 300, "y": 100}})),
        op(json!({"op": "set_payload", "id": "el_chart", "payload": spec})),
        op(json!({"op": "add_element", "id": "el_ref", "role": "ref", "at": {"x": 50, "y": 50}, "size": {"w": 40, "h": 40}})),
    ], None, None).unwrap();

    // 展开：生成子元素可寻址。
    assert!(k
        .scene()
        .elements
        .contains_key(&ElementId::from("el_chart_bar_0")));
    assert!(k
        .scene()
        .elements
        .contains_key(&ElementId::from("el_chart_bar_2")));
    assert!(k
        .scene()
        .elements
        .contains_key(&ElementId::from("el_chart_xtick_0")));
    assert_eq!(
        k.scene().elements[&ElementId::from("el_chart_bar_0")].generated_from,
        Some(ElementId::from("el_chart"))
    );
    assert_eq!(k.resolve("bar").len(), 3);
    assert!(k.children_of(&ElementId::from("el_chart")).len() >= 10);

    // 用户编辑 bar_0 → detached；bar_1 加外部约束。
    k.apply_ops("user", "编辑", vec![
        op(json!({"op": "set_style", "id": "el_chart_bar_0", "style": {"fill": "#ff0000"}})),
        op(json!({"op": "set_constraint", "id": "c_ext", "subject": "el_chart_bar_1", "type": "align_top", "object": "el_ref", "priority": "strong"})),
    ], None, None).unwrap();
    assert!(k.scene().elements[&ElementId::from("el_chart_bar_0")].detached);

    // 改数据 → 再生成。
    let spec2 = json!({"chart_spec": {
        "data": {"values": [{"c": "a", "v": 50}, {"c": "b", "v": 60}]},
        "mark": "bar",
        "encoding": {"x": {"field": "c"}, "y": {"field": "v"}}
    }});
    let r = k
        .apply_ops(
            "llm_actor",
            "改数据",
            vec![op(
                json!({"op": "set_payload", "id": "el_chart", "payload": spec2}),
            )],
            None,
            None,
        )
        .unwrap();

    // detached bar_0 幸存，样式保留。
    let b0 = &k.scene().elements[&ElementId::from("el_chart_bar_0")];
    assert!(b0.detached);
    assert_eq!(b0.style_resolved["fill"], json!("#ff0000"));
    // bar_1 有外部约束 → placeholder + warning，不静默删除。
    let b1 = &k.scene().elements[&ElementId::from("el_chart_bar_1")];
    assert_eq!(b1.state, ElementState::Placeholder);
    assert!(k
        .scene()
        .constraints
        .contains_key(&ConstraintId::from("c_ext")));
    assert!(r.warnings.iter().any(|w| w.contains("placeholder")));
    // bar_2 无外部约束 → 被再生成移除。
    assert!(!k
        .scene()
        .elements
        .contains_key(&ElementId::from("el_chart_bar_2")));
}

/// A1a：双向寻址闭环 resolve → what_is_at → elements_in_region。
#[test]
fn a1a_addressing_roundtrip() {
    let mut k = kernel();
    add_main(&mut k);
    let ids = k.resolve("main_plot");
    assert_eq!(ids, vec![ElementId::from("el_main")]);
    // 主图中心 (180+420)/1200=0.5, (120+280)/800=0.5
    assert_eq!(k.what_is_at(0.5, 0.5), Some(ElementId::from("el_main")));
    let in_region = k.elements_in_region([0.4, 0.4, 0.2, 0.2]);
    assert!(in_region.contains(&ElementId::from("el_main")));
    assert!(k.elements_in_region([0.0, 0.0, 0.05, 0.05]).is_empty());
}

/// A1a：LOD 折叠图表内部。
#[test]
fn a1a_lod_collapses_chart_internals() {
    let mut k = kernel();
    let spec = json!({"chart_spec": {
        "data": {"values": [{"c": "a", "v": 10}]},
        "mark": "bar", "encoding": {"x": {"field": "c"}, "y": {"field": "v"}}
    }});
    k.apply_ops("llm_actor", "t", vec![
        op(json!({"op": "add_element", "id": "el_chart", "role": "chart", "type": "chart", "size": {"w": 600, "h": 400}, "at": {"x": 300, "y": 100}})),
        op(json!({"op": "set_payload", "id": "el_chart", "payload": spec})),
    ], None, None).unwrap();
    let rel = k.describe(Lod::Relations, false);
    assert!(
        rel.elements.iter().all(|e| e.id.0 != "el_chart_bar_0"),
        "relations 级折叠图表内部"
    );
    assert!(rel.elements.iter().any(|e| e.id.0 == "el_chart"));
    let full = k.describe(Lod::Full, false);
    assert!(
        full.elements.iter().any(|e| e.id.0 == "el_chart_bar_0"),
        "full 级展开"
    );
}

/// A0.5 E4 失败模式改进：欠约束提示。
#[test]
fn a1a_underdetermined_hints() {
    let mut k = kernel();
    let r = k
        .apply_ops(
            "llm_actor",
            "t",
            vec![op(
                json!({"op": "add_element", "id": "el_free", "role": "box"}),
            )],
            None,
            None,
        )
        .unwrap();
    assert!(!r.solver_facts.underdetermined.is_empty());
    assert!(
        r.hints.iter().any(|h| h.contains("弱优先级")),
        "E4 引导提示"
    );
}

/// A1a 验收：复合图表（chart + legend + title）可完成且内部可寻址。
#[test]
fn a1a_composite_chart_layout() {
    let mut k = kernel();
    let spec = json!({"chart_spec": {
        "data": {"values": [{"c": "a", "v": 10}, {"c": "b", "v": 25}, {"c": "c", "v": 15}]},
        "mark": "bar", "encoding": {"x": {"field": "c"}, "y": {"field": "v"}}
    }});
    let r = k.apply_ops("llm_actor", "复合图表", vec![
        op(json!({"op": "add_element", "id": "el_chart", "role": "main_plot", "type": "chart",
                  "size": {"w": "60%canvas.w", "h": "60%canvas.h"}, "at": {"x": 300, "y": 180}})),
        op(json!({"op": "set_payload", "id": "el_chart", "payload": spec})),
        op(json!({"op": "add_element", "id": "el_legend", "role": "legend", "size": {"w": 150, "h": 200}})),
        op(json!({"op": "set_constraint", "subject": "el_legend", "type": "left_of", "object": "el_chart",
                  "params": {"gap": 12, "align": "top"}, "priority": "required"})),
        op(json!({"op": "add_element", "id": "el_title", "role": "title", "type": "text", "text": "季度销量", "fit_content": true})),
        op(json!({"op": "set_constraint", "subject": "el_title", "type": "above", "object": "el_chart",
                  "params": {"gap": 10, "align": "left"}, "priority": "required"})),
    ], None, None).unwrap();
    assert!(r.solver_facts.violated.is_empty(), "复合图表约束全满足");
    let d = k.describe(Lod::Full, false);
    let chart = d.elements.iter().find(|e| e.id.0 == "el_chart").unwrap();
    let legend = d.elements.iter().find(|e| e.id.0 == "el_legend").unwrap();
    assert!(legend.bbox_px[0] + legend.bbox_px[2] <= chart.bbox_px[0] + 1.0);
    // 图表内部可寻址：resolve bar → 3 条；what_is_at 命中 bar。
    assert_eq!(k.resolve("bar").len(), 3);
    let bar0 = d
        .elements
        .iter()
        .find(|e| e.id.0 == "el_chart_bar_0")
        .unwrap();
    let cx = (bar0.bbox_px[0] + bar0.bbox_px[2] / 2.0) / 1200.0;
    let cy = (bar0.bbox_px[1] + bar0.bbox_px[3] / 2.0) / 800.0;
    assert_eq!(
        k.what_is_at(cx, cy),
        Some(ElementId::from("el_chart_bar_0"))
    );
}

// ---- 后续里程碑（保持 ignored，ADR-0004）----

/// C-05：变更型 job 三分支 + 依赖闭包 + reapply 重验（A2 转绿）。
#[test]
fn c05_mutation_job_three_branches() {
    use strocasso_kernel::{MutationOutcome, MutationSpec};
    let mut k = kernel();
    k.apply_ops("llm_actor", "t", vec![
        op(json!({"op": "add_element", "id": "el_a", "role": "a", "at": {"x": 10, "y": 10}, "size": {"w": 100, "h": 50}})),
        op(json!({"op": "add_element", "id": "el_b", "role": "b", "at": {"x": 300, "y": 100}, "size": {"w": 80, "h": 40}})),
    ], None, None).unwrap();
    let base = k.head();
    let spec = |ops: Vec<Op>, base: strocasso_types::CommitId, closure: Vec<&str>| MutationSpec {
        actor: "worker".into(),
        intent: "mutation".into(),
        base_commit: base,
        closure: closure.iter().map(|c| ElementId::from(*c)).collect(),
        ops,
    };
    let move_b = || vec![op(json!({"op": "move", "id": "el_b", "dx": 20, "dy": 0}))];

    // (a) base == head → committed
    let out = k.apply_mutation(spec(move_b(), base.clone(), vec!["el_b"]));
    assert!(matches!(out, MutationOutcome::Committed(_)));
    assert_eq!(out.validation(), MutationValidation::Committed);

    // (b) 闭包外并发编辑 → reapply_on_new_head
    let base2 = k.head();
    k.apply_ops(
        "user",
        "旁路编辑",
        vec![op(json!({"op": "move", "id": "el_a", "dx": 5, "dy": 0}))],
        None,
        None,
    )
    .unwrap();
    let out = k.apply_mutation(spec(move_b(), base2, vec!["el_b"]));
    assert!(matches!(out, MutationOutcome::Reapplied(_)), "got {out:?}");
    assert_eq!(out.validation(), MutationValidation::ReappliedOnNewHead);

    // (c) 闭包内并发编辑 → stale_rejected，head 不被 mutation 移动
    let base3 = k.head();
    k.apply_ops(
        "user",
        "闭包内编辑",
        vec![op(json!({"op": "move", "id": "el_b", "dx": 7, "dy": 0}))],
        None,
        None,
    )
    .unwrap();
    let head_before = k.head();
    let out = k.apply_mutation(spec(move_b(), base3, vec!["el_b"]));
    assert!(matches!(out, MutationOutcome::StaleRejected { .. }));
    assert_eq!(k.head(), head_before);

    // (d) reapply 重验引入新冲突 → stale_rejected（不静默提交）
    let base4 = k.head();
    k.apply_ops("user", "冲突源", vec![
        op(json!({"op": "set_constraint", "id": "c_0004", "subject": "el_b", "type": "absolute", "params": {"x": 500}, "priority": "required"})),
    ], None, None).unwrap();
    let out = k.apply_mutation(spec(
        vec![op(json!({"op": "set_constraint", "subject": "el_b", "type": "absolute", "params": {"x": 600}, "priority": "required"}))],
        base4, vec!["el_a"],
    ));
    match out {
        MutationOutcome::StaleRejected { reason } => {
            assert!(reason.contains("revalidation"), "{reason}")
        }
        other => panic!("expected stale revalidation, got {other:?}"),
    }
}

/// C-16：手势合并——N 次预览零 commit，end 单个 commit（A1b 转绿）。
#[test]
fn c16_gesture_coalescing() {
    use std::sync::Mutex;
    struct CollectSink(Mutex<Vec<strocasso_types::Event>>);
    impl strocasso_types::EventSink for CollectSink {
        fn emit(&self, e: strocasso_types::Event) {
            self.0.lock().unwrap().push(e);
        }
    }
    let sink = Arc::new(CollectSink(Mutex::new(vec![])));
    let mut k = kernel().with_events(sink.clone());
    add_main(&mut k);
    let head0 = k.head();

    let gid = k
        .begin_gesture("canvas_user", &ElementId::from("el_main"))
        .unwrap();
    for i in 1..=10 {
        k.gesture_preview(&gid, i as f64 * 3.0, 0.0).unwrap();
    }
    assert_eq!(k.head(), head0, "C-16：预览不产生 commit");
    let previews = sink
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|e| matches!(e, strocasso_types::Event::GesturePreview { .. }))
        .count();
    assert_eq!(previews, 10, "预览事件广播");

    let r = k.end_gesture(&gid).unwrap();
    assert_ne!(k.head(), head0);
    assert_eq!(r.diff.moved.len(), 1);
    let d = k.describe(Lod::Full, false);
    let b = d
        .elements
        .iter()
        .find(|e| e.id.0 == "el_main")
        .unwrap()
        .bbox_px;
    assert!((b[0] - (180.0 + 30.0)).abs() < 1e-6, "累计位移 30px");
    // 只有一个 gesture commit
    let ended = sink
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|e| {
            matches!(
                e,
                strocasso_types::Event::GestureEnded {
                    commit: Some(_),
                    ..
                }
            )
        })
        .count();
    assert_eq!(ended, 1);

    // cancel 路径：无 commit。
    let g2 = k
        .begin_gesture("canvas_user", &ElementId::from("el_main"))
        .unwrap();
    k.gesture_preview(&g2, 50.0, 50.0).unwrap();
    let h = k.head();
    k.cancel_gesture(&g2);
    assert_eq!(k.head(), h);
}
/// C-18：diffusion 回写只提交内容层（A2 转绿）。
#[test]
fn c18_diffusion_writeback_content_only() {
    let mut k = kernel();
    k.apply_ops("llm_actor", "t", vec![
        op(json!({"op": "add_element", "id": "el_bg", "role": "background", "at": {"x": 0, "y": 0}, "size": {"w": 400, "h": 300}})),
    ], None, None).unwrap();
    let out = k
        .diffusion_writeback(
            &StubDiffusion,
            &ElementId::from("el_bg"),
            "paper texture",
            42,
        )
        .unwrap();
    assert!(matches!(
        out,
        strocasso_kernel::MutationOutcome::Committed(_)
    ));
    let raster = &k.scene().elements[&ElementId::from("el_bg_raster")];
    assert_eq!(raster.kind, ElementType::RasterLayer);
    assert_eq!(raster.payload["source"], "diffusion");
    assert_eq!(raster.payload["artifact_ref"], "stub://diffusion/42");
    assert_eq!(raster.payload["seed"], 42);
    assert!(
        raster.payload.get("measured").is_none(),
        "C-18：measured 不入内容"
    );
    assert!(raster.payload.get("confidence").is_none());
    assert_eq!(raster.parent, Some(ElementId::from("el_bg")));
}

// ---- fixtures ----

fn sample_stroke() -> Stroke {
    Stroke {
        id: StrokeId::from("st_012"),
        geometry: Geometry {
            kind: GeometryKind::Bezier,
            control_points: vec![[0.31, 0.22], [0.4, 0.5], [0.6, 0.7]],
            closure: Closure::Open,
        },
        dynamics: Dynamics {
            speed_profile: "fast_start_slow_end".into(),
            pressure_profile: "taper".into(),
            jitter: 0.3,
            breaks: vec![],
            retrace: false,
            overshoot: 0.1,
        },
        brush: Brush {
            prior: "hand_v3.1".into(),
            seed: 1234,
        },
        style: StrokeStyle::default(),
        primitive: None,
        detached: false,
        semantic_candidates: vec![SemanticCandidate {
            role: "back_contour".into(),
            plausibility: 0.62,
        }],
        intent: StrokeIntent {
            tension: "taut".into(),
            economy: "high".into(),
            ambiguity: "high".into(),
        },
        economy_cost: EconomyCost {
            total: 1.8,
            n_ctrl: 6,
            arc_norm: 0.31,
            curv_energy: 0.44,
        },
        state: StrokeState::Hypothesis,
        layer: "content".into(),
        z: 2,
        parent: None,
        provenance: Provenance::default(),
    }
}

// ===== B0 Critic 栈（ADR-0006）：测量不移动 head / 证据内容键 / freeze 联测 =====

use std::collections::BTreeMap;
use strocasso_evidence::JoinStatus;
use strocasso_kernel::ops::target_fingerprint;

/// 测试替身渲染器：光栅 = 场景内容投影哈希（内容敏感、确定性；非真实 PNG）。
struct MockRender;
impl RenderBackend for MockRender {
    fn computed(&self, _: &Scene, _: &BTreeMap<ElementId, Rect>) -> Result<Value, String> {
        Ok(json!({}))
    }
    fn raster(
        &self,
        scene: &Scene,
        _: &BTreeMap<ElementId, Rect>,
        _: RenderMode,
    ) -> Result<Vec<u8>, String> {
        Ok(content_key(&scene.content_value())
            .unwrap()
            .to_hex()
            .into_bytes())
    }
}

fn critique_kernel() -> (Kernel, Arc<InMemoryEvidence>) {
    let ev = Arc::new(InMemoryEvidence::new());
    let mut scene = dag_empty_scene();
    let mut st = sample_stroke();
    st.semantic_candidates.push(SemanticCandidate {
        role: "arm_contour".into(),
        plausibility: 0.38,
    });
    scene.strokes.insert(StrokeId::from("st_012"), st);
    let k = Kernel::new(
        scene,
        Arc::new(StubMetrics),
        ev.clone(),
        Arc::new(LocalGateStub::new()),
    )
    .with_render(Arc::new(MockRender))
    .with_critic(Arc::new(StubCritic));
    (k, ev)
}

/// C-07（B0 扩展）：critique 全路径不产生 commit、不移动 head、不失效并发 base。
#[test]
fn c07_critique_does_not_move_head() {
    let (mut k, ev) = critique_kernel();
    let head = k.head();
    let report = k
        .request_critique(
            "llm_actor",
            "st_012",
            CriticLoop::Inner,
            CritiqueOpts::default(),
        )
        .unwrap();
    assert_eq!(k.head(), head, "C-07：critique 不移动 head");
    assert_eq!(report.commit, head, "report 只引用 head，不产生新 commit");
    assert!(!report.caveats.is_empty(), "B0 验收：报告带 caveats");
    assert!(report
        .derived
        .get("ambiguity_entropy")
        .and_then(Value::as_f64)
        .is_some());
    assert!(report
        .derived
        .get("recognizability")
        .and_then(Value::as_f64)
        .is_some());
    // 并发 base 仍有效。
    k.apply_ops(
        "llm_actor",
        "后续编辑",
        vec![op(
            json!({"op": "add_element", "id": "el_b", "role": "box", "at": {"x": 1, "y": 1}}),
        )],
        Some(head),
        None,
    )
    .unwrap();
    // 证据按当前指纹 join 匹配。
    let fp = target_fingerprint(k.scene(), "st_012").unwrap();
    assert_eq!(ev.join("st_012", &fp).status, JoinStatus::Matched);
}

/// C-04（B0 扩展）：critique 后内容变更 → 旧证据 stale；freeze 拒绝旧报告。
#[test]
fn c04_critique_stale_after_content_change() {
    let (mut k, ev) = critique_kernel();
    let report = k
        .request_critique(
            "llm_actor",
            "st_012",
            CriticLoop::Inner,
            CritiqueOpts::default(),
        )
        .unwrap();
    k.apply_ops(
        "llm_actor",
        "改几何",
        vec![op(json!({"op": "set_stroke_geometry", "id": "st_012",
                       "control_points": [[0.1, 0.1], [0.9, 0.9]]}))],
        None,
        None,
    )
    .unwrap();
    let fp = target_fingerprint(k.scene(), "st_012").unwrap();
    assert_eq!(
        ev.join("st_012", &fp).status,
        JoinStatus::StaleForCurrentContent
    );
    let err = k
        .apply_ops(
            "llm_actor",
            "冻结",
            vec![op(
                json!({"op": "freeze", "targets": ["st_012"], "reason": "旧证据",
                           "evidence": report.report_id.to_string()}),
            )],
            None,
            None,
        )
        .unwrap_err();
    assert!(matches!(err, KernelError::EvidenceStale { .. }));
}

/// C-12（B0 联测）：measured critique 报告支撑 freeze（无需 override）。
#[test]
fn c12_freeze_with_measured_critique() {
    let (mut k, _) = critique_kernel();
    let report = k
        .request_critique(
            "llm_actor",
            "st_012",
            CriticLoop::Inner,
            CritiqueOpts::default(),
        )
        .unwrap();
    k.apply_ops(
        "llm_actor",
        "冻结",
        vec![op(
            json!({"op": "freeze", "targets": ["st_012"], "reason": "测量达标",
                       "evidence": report.report_id.to_string()}),
        )],
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        k.scene().strokes[&StrokeId::from("st_012")].state,
        StrokeState::Frozen
    );
}

/// C-10（B0）：同内容同仪器同 seed → 同报告键（确定性重放）；judged 只取回。
#[test]
fn b0_critique_replay_deterministic_and_judged_fetch() {
    let (mut k, ev) = critique_kernel();
    let opts = CritiqueOpts {
        seed: Some(7),
        ..Default::default()
    };
    let r1 = k
        .request_critique("llm_actor", "st_012", CriticLoop::Inner, opts.clone())
        .unwrap();
    let r2 = k
        .request_critique("llm_actor", "st_012", CriticLoop::Inner, opts)
        .unwrap();
    assert_eq!(r1.report_id, r2.report_id, "内容寻址：同输入同报告");
    assert_eq!(r1.content_key, r2.content_key);
    // 外环 judged：fetch-only + answers 存档。
    let jopts = CritiqueOpts {
        questions: vec!["闭合是否完整?".into()],
        seed: Some(7),
        roles: None,
    };
    let j = k
        .request_critique("llm_actor", "st_012", CriticLoop::Outer, jopts)
        .unwrap();
    let (entry, stored) = ev.by_report(&j.report_id).unwrap();
    assert_eq!(entry.kind, EvidenceKind::Judged);
    assert_eq!(
        entry.replay_policy,
        ReplayPolicy::Fetch,
        "judged 永不重推导"
    );
    assert_eq!(stored["answers"], j.answers);
    assert_eq!(j.answers.as_array().unwrap().len(), 1);
}

/// B0：describe join measured 双指标 + 来源标签（C-02/C-03）。
#[test]
fn b0_describe_joins_measured_metrics() {
    let (mut k, _) = critique_kernel();
    k.request_critique(
        "llm_actor",
        "st_012",
        CriticLoop::Inner,
        CritiqueOpts::default(),
    )
    .unwrap();
    let d = k.describe(Lod::Full, false);
    let sv = d
        .strokes
        .iter()
        .find(|s| s.id == StrokeId::from("st_012"))
        .unwrap();
    assert!(sv.measured_ambiguity.is_some(), "多义熵 join");
    assert!(sv.measured_recognizability.is_some(), "识别度 join");
    assert_eq!(sv.evidence_status, EvidenceStatus::Measured);
    assert!(d.metric_sources.contains_key("st_012.ambiguity_entropy"));
    assert!(d.metric_sources.contains_key("st_012.recognizability"));
    assert!(matches!(
        d.metric_sources["st_012.recognizability"],
        SourceTag::Measured { .. }
    ));
}

/// B0：无 backend 时 critique 结构化报错；结构查询不被阻塞（C-03）。
#[test]
fn b0_critique_unavailable_degrades_structurally() {
    let mut k = kernel();
    add_main(&mut k);
    let err = k
        .request_critique(
            "llm_actor",
            "el_main",
            CriticLoop::Inner,
            CritiqueOpts::default(),
        )
        .unwrap_err();
    assert!(matches!(
        err,
        KernelError::RenderUnavailable | KernelError::CriticUnavailable
    ));
    assert!(!k.describe(Lod::Relations, false).layout_summary.is_empty());
    // 未知目标 → UnknownElement。
    let (mut k2, _) = critique_kernel();
    let err2 = k2
        .request_critique(
            "llm_actor",
            "st_nope",
            CriticLoop::Inner,
            CritiqueOpts::default(),
        )
        .unwrap_err();
    assert!(matches!(err2, KernelError::UnknownElement(_)));
}

/// P3（ADR-0008）：fit_content 走 Inter metrics_v1；commit pin 记录字体哈希；
/// scene_hash 与 stub 版本不同（版本化迁移，重放回归记录）。
#[test]
fn p3_fit_content_metrics_v1_and_pin() {
    let mut k = Kernel::new(
        dag_empty_scene(),
        Arc::new(strocasso_fonts::InterMetrics::new()),
        Arc::new(InMemoryEvidence::new()),
        Arc::new(LocalGateStub::new()),
    );
    let ops = vec![op(
        json!({"op": "add_element", "id": "el_title", "role": "title",
        "type": "text", "text": "季度销量", "fit_content": true}),
    )];
    k.apply_ops("llm_actor", "标题", ops.clone(), None, None)
        .unwrap();
    let el = &k.scene().elements[&ElementId::from("el_title")];
    assert_eq!(el.kind, ElementType::Text);
    // fit_content 解析记录在 size 约束 params（含 metrics 版本）。
    let c = k
        .scene()
        .constraints
        .values()
        .find(|c| c.subject == "el_title" && c.kind == "size")
        .unwrap();
    assert_eq!(c.params["metrics"], "metrics_v1");
    assert_eq!(c.params["resolved_from"], "fit_content");
    let w = c.params["w"].as_f64().unwrap();
    assert!(
        (w - 4.0 * 12.0).abs() < 1e-6,
        "4 CJK × 1em × 12px fallback: {w}"
    );
    // commit pin（C-10）：字体版本 + 文件哈希。
    let pin = k.head_commit().pinned_versions;
    assert_eq!(pin.font_metrics.as_deref(), Some("metrics_v1"));
    assert_eq!(pin.font_files.len(), 1);
    assert_eq!(pin.font_files.values().next().unwrap().len(), 64);
    // 版本化迁移：同 ops 在 stub 与 Inter 下 scene_hash 不同。
    let mut ks = kernel();
    ks.apply_ops("llm_actor", "标题", ops, None, None).unwrap();
    assert_ne!(
        k.scene().scene_hash().unwrap(),
        ks.scene().scene_hash().unwrap(),
        "metrics 版本迁移必须改变 fit_content scene_hash"
    );
}

// ===== P4：全传递依赖闭包（v1 一跳 → v2 不动点）=====

fn chain_kernel() -> Kernel {
    let mut k = kernel();
    k.apply_ops(
        "llm_actor",
        "链",
        vec![
            op(json!({"op": "add_element", "id": "el_a", "role": "a", "at": {"x": 10, "y": 10}, "size": {"w": 50, "h": 50}})),
            op(json!({"op": "add_element", "id": "el_b", "role": "b", "size": {"w": 50, "h": 50}})),
            op(json!({"op": "add_element", "id": "el_c", "role": "c", "size": {"w": 50, "h": 50}})),
            op(json!({"op": "add_element", "id": "el_d", "role": "d", "size": {"w": 50, "h": 50}})),
            // 约束 ID 字典序与链序相反：单遍扫描必漏远端，闭包须到不动点。
            op(json!({"op": "set_constraint", "id": "c_1cd", "subject": "el_c", "type": "left_of", "object": "el_d", "params": {"gap": 10}, "priority": "required"})),
            op(json!({"op": "set_constraint", "id": "c_2bc", "subject": "el_b", "type": "left_of", "object": "el_c", "params": {"gap": 10}, "priority": "required"})),
            op(json!({"op": "set_constraint", "id": "c_3ab", "subject": "el_a", "type": "left_of", "object": "el_b", "params": {"gap": 10}, "priority": "required"})),
        ],
        None,
        None,
    )
    .unwrap();
    k
}

/// 传递闭包：a 的闭包含两跳外的 d；确定性排序。
#[test]
fn p4_dependency_closure_transitive() {
    let k = chain_kernel();
    let closure = k.dependency_closure(&[ElementId::from("el_a")]);
    let ids: Vec<String> = closure.iter().map(|e| e.0.clone()).collect();
    assert_eq!(ids, vec!["el_a", "el_b", "el_c", "el_d"]);
    // 中间种子同样展开两端。
    let mid = k.dependency_closure(&[ElementId::from("el_b")]);
    let mids: Vec<String> = mid.iter().map(|e| e.0.clone()).collect();
    assert_eq!(mids, vec!["el_a", "el_b", "el_c", "el_d"]);
}

/// C-05 强化：闭包远端（两跳外）变更 → stale_rejected（v1 一跳会漏）。
#[test]
fn c05_mutation_stale_via_transitive_closure() {
    use strocasso_kernel::{MutationOutcome, MutationSpec};
    let mut k = chain_kernel();
    let base = k.head();
    let closure = k.dependency_closure(&[ElementId::from("el_a")]);
    // 远端 el_d 变更（a 的两跳外）。
    k.apply_ops(
        "other_actor",
        "远端编辑",
        vec![op(json!({"op": "resize", "id": "el_d", "w": 80}))],
        None,
        None,
    )
    .unwrap();
    let spec = MutationSpec {
        actor: "worker".into(),
        intent: "t".into(),
        base_commit: base,
        closure,
        ops: vec![op(
            json!({"op": "set_style", "id": "el_a", "style": {"fill": "#ff0000"}}),
        )],
    };
    let out = k.apply_mutation(spec);
    assert!(
        matches!(out, MutationOutcome::StaleRejected { .. }),
        "传递闭包成员变更必须 stale: {out:?}"
    );
}

/// C-17 快照卫生：apply 后内存/持久化的 scene.head 必须等于 store head（不得滞后一个 commit）；
/// commit 内嵌快照携带自身 id（append 回填），历史快照不可改写。
/// 回归护栏：禁止以“回填已存快照”方式修复——那会违反 DAG 不可变性。
#[test]
fn c17_snapshot_head_hygiene() {
    let mut k = kernel();
    add_main(&mut k);
    let head1 = k.head();
    assert_eq!(
        k.scene().head.as_ref(),
        Some(&head1),
        "内存 scene.head 不得滞后（export scene_json 直接序列化 k.scene()）"
    );

    // 再推进一个 commit，排除首次提交的偶合
    k.apply_ops(
        "llm_actor",
        "second",
        vec![op(
            json!({"op": "add_element", "id": "el_b", "role": "box", "type": "shape",
                      "size": {"w": 100, "h": 80}, "at": {"x": 40, "y": 40}}),
        )],
        None,
        None,
    )
    .unwrap();
    let head2 = k.head();
    assert_ne!(head1, head2);
    assert_eq!(k.scene().head.as_ref(), Some(&head2));

    let dir = tempfile::tempdir().unwrap();
    k.save(dir.path()).unwrap();
    // 审稿 P10：rusqlite 持久化——经 store_db 重建验证 head 卫生（同一不变量）。
    let loaded = strocasso_kernel::store_db::load(dir.path()).unwrap();
    assert_eq!(
        loaded.work.scene.head.as_ref(),
        Some(&head2),
        "持久化 scene.head 不得滞后"
    );
    assert_eq!(loaded.store.head("main"), Some(head2.clone()));
    assert_eq!(
        loaded.store.snapshot(&head2).unwrap().0.head,
        Some(head2.clone()),
        "快照携带自身 id"
    );
    assert_eq!(
        loaded.store.snapshot(&head1).unwrap().0.head,
        Some(head1.clone()),
        "历史快照不可改写"
    );
}

/// 审稿 P1.2：最小 AddStroke（id+geometry）中性默认；economy_cost 内核权威推导，
/// declared 值被覆盖；C-02 computed 标签；C-10 确定性。
#[test]
fn c10_stroke_minimal_defaults_and_economy_computed() {
    let mut k = kernel();
    let ops = vec![op(json!({"op": "add_stroke", "stroke": {
        "id": "st_min",
        "geometry": {"type": "polyline", "control_points": [[0.1, 0.1], [0.5, 0.5], [0.9, 0.2]], "closure": "open"}
    }}))];
    k.apply_ops("llm_actor", "minimal stroke", ops.clone(), None, None)
        .unwrap();
    let st = &k.scene().strokes[&StrokeId::from("st_min")];
    // 中性默认
    assert_eq!(st.state, StrokeState::Resolved);
    assert_eq!(st.layer, "content");
    assert_eq!(st.z, 0);
    assert!(st.parent.is_none());
    assert_eq!(st.dynamics.speed_profile, "uniform");
    assert_eq!(st.dynamics.jitter, 0.0);
    assert_eq!(st.brush.prior, "neutral");
    assert_eq!(st.intent.tension, "low");
    assert_eq!(st.intent.economy, "minimal");
    assert!(st.semantic_candidates.is_empty());
    // economy 推导：n_ctrl 正确，total 符合 §8.3 权重公式（由存储分量独立重算）
    assert_eq!(st.economy_cost.n_ctrl, 3);
    assert!(st.economy_cost.arc_norm > 0.0);
    assert!(st.economy_cost.curv_energy > 0.0, "有转角必有曲率能");
    let econ = st.economy_cost.clone();
    let expect_total = 1.0
        + 0.15 * econ.n_ctrl.saturating_sub(4) as f64
        + 2.0 * econ.arc_norm
        + 0.5 * econ.curv_energy;
    assert!((econ.total - expect_total).abs() < 1e-12);

    // C-02：describe 标签 computed:geometry_v1
    let d = k.describe(Lod::Full, false);
    let tag = serde_json::to_value(&d.metric_sources["st_min.economy_cost"]).unwrap();
    assert_eq!(tag["kind"], "computed");
    assert_eq!(tag["formula"], "geometry_v1");

    // declared economy 被内核覆盖（逃生舱仍接受完整形式，但成本不由 caller 定）
    k.apply_ops(
        "llm_actor",
        "full form",
        vec![op(json!({"op": "add_stroke", "stroke": {
            "id": "st_full",
            "geometry": {"type": "polyline", "control_points": [[0.1, 0.1], [0.5, 0.5], [0.9, 0.2]], "closure": "open"},
            "economy_cost": {"total": 999.0, "n_ctrl": 99, "arc_norm": 9.0, "curv_energy": 9.0}
        }}))],
        None,
        None,
    )
    .unwrap();
    let st2 = &k.scene().strokes[&StrokeId::from("st_full")];
    assert_ne!(st2.economy_cost.total, 999.0);
    assert_eq!(st2.economy_cost.n_ctrl, 3);
    assert_eq!(st2.economy_cost.total, econ.total, "同几何同成本");

    // C-10：另一 kernel 重放同 ops → 逐位一致
    let mut k2 = kernel();
    k2.apply_ops("llm_actor", "minimal stroke", ops, None, None)
        .unwrap();
    let st3 = &k2.scene().strokes[&StrokeId::from("st_min")];
    assert_eq!(st3.economy_cost.total, econ.total);
    assert_eq!(st3.economy_cost.arc_norm, econ.arc_norm);
    assert_eq!(st3.economy_cost.curv_energy, econ.curv_energy);
}

/// 几何变更 → economy 同步重推，不得残留旧成本。
#[test]
fn c10_set_stroke_geometry_recomputes_economy() {
    let mut k = kernel();
    k.apply_ops(
        "llm_actor",
        "s",
        vec![op(json!({"op": "add_stroke", "stroke": {
            "id": "st_g",
            "geometry": {"type": "polyline", "control_points": [[0.1, 0.1], [0.5, 0.5]], "closure": "open"}
        }}))],
        None,
        None,
    )
    .unwrap();
    let before = k.scene().strokes[&StrokeId::from("st_g")]
        .economy_cost
        .clone();
    assert_eq!(before.n_ctrl, 2);
    k.apply_ops(
        "llm_actor",
        "reshape",
        vec![op(json!({"op": "set_stroke_geometry", "id": "st_g",
            "control_points": [[0.1, 0.1], [0.3, 0.6], [0.5, 0.5], [0.9, 0.2]]}))],
        None,
        None,
    )
    .unwrap();
    let after = &k.scene().strokes[&StrokeId::from("st_g")].economy_cost;
    assert_eq!(after.n_ctrl, 4);
    assert!(after.curv_energy > 0.0);
    assert_ne!(after.total, before.total);
}

/// 审稿 P1.3：coordinate_space px 换算（canonical 仍归一化，C-10）；
/// 域校验捕获 px 误用（C-14 修复提示）；出血容忍；SetStrokeGeometry 同权校验。
#[test]
fn c14_coordinate_space_px_and_domain() {
    let mut k = kernel(); // canvas 1200×800
                          // px → 归一化
    k.apply_ops(
        "llm_actor",
        "px",
        vec![op(json!({"op": "add_stroke", "coordinate_space": "px", "stroke": {
            "id": "st_px",
            "geometry": {"type": "polyline", "control_points": [[600.0, 400.0], [900.0, 600.0]], "closure": "open"}
        }}))],
        None,
        None,
    )
    .unwrap();
    let pts = &k.scene().strokes[&StrokeId::from("st_px")]
        .geometry
        .control_points;
    assert_eq!(pts, &vec![[0.5, 0.5], [0.75, 0.75]]);

    // set_stroke_geometry 同样支持 px
    k.apply_ops(
        "llm_actor",
        "px2",
        vec![op(
            json!({"op": "set_stroke_geometry", "id": "st_px", "coordinate_space": "px",
            "control_points": [[120.0, 80.0], [240.0, 160.0]]}),
        )],
        None,
        None,
    )
    .unwrap();
    let pts = &k.scene().strokes[&StrokeId::from("st_px")]
        .geometry
        .control_points;
    assert_eq!(pts, &vec![[0.1, 0.1], [0.2, 0.2]]);

    // px 误用为归一化 → 拒绝 + 修复提示
    let err = k
        .apply_ops(
            "llm_actor",
            "bad",
            vec![op(json!({"op": "add_stroke", "stroke": {
                "id": "st_bad",
                "geometry": {"type": "polyline", "control_points": [[400.0, 300.0], [500.0, 400.0]], "closure": "open"}
            }}))],
            None,
            None,
        )
        .unwrap_err();
    match err {
        KernelError::Rejected {
            explanation,
            repair_options,
            ..
        } => {
            assert!(explanation.contains("px"), "解释须指路 coordinate_space");
            assert!(
                serde_json::to_string(&repair_options)
                    .unwrap()
                    .contains("coordinate_space"),
                "C-14 修复选项"
            );
        }
        other => panic!("expected Rejected, got {other:?}"),
    }
    assert!(
        !k.scene().strokes.contains_key(&StrokeId::from("st_bad")),
        "失败状态不变"
    );

    // 出血容忍：[-0.5, 1.5] 内接受，超出拒绝
    for (id, pt, ok) in [
        ("st_bleed_hi", [1.2, 0.5], true),
        ("st_bleed_lo", [-0.4, 0.5], true),
        ("st_out_lo", [-0.6, 0.5], false),
        ("st_out_hi", [0.5, 1.6], false),
    ] {
        let r = k.apply_ops(
            "llm_actor",
            "bleed",
            vec![op(json!({"op": "add_stroke", "stroke": {
                "id": id,
                "geometry": {"type": "polyline", "control_points": [[0.5, 0.5], pt], "closure": "open"}
            }}))],
            None,
            None,
        );
        assert_eq!(r.is_ok(), ok, "{id}");
    }

    // SetStrokeGeometry 非有限值（Rust API 通道；JSON 无法表达 NaN）
    let err = k
        .apply_ops(
            "llm_actor",
            "nan",
            vec![Op::SetStrokeGeometry {
                id: "st_px".into(),
                control_points: vec![[f64::NAN, 0.0]],
                coordinate_space: CoordinateSpace::Normalized,
            }],
            None,
            None,
        )
        .unwrap_err();
    assert!(matches!(err, KernelError::Rejected { .. }));
}

/// 审稿 P1.4：SetCanvas —— 相对约束重缩放、绝对 px 不变、归一化 stroke 不变（C-10）；
/// describe 暴露 canvas；非法尺寸拒绝。
#[test]
fn set_canvas_rescales_relative_keeps_normalized() {
    let mut k = kernel();
    k.apply_ops(
        "llm_actor",
        "setup",
        vec![
            op(json!({"op": "add_element", "id": "rel", "role": "box", "type": "shape",
                      "size": {"w": "50%canvas.w", "h": "25%canvas.h"}, "at": {"x": 100, "y": 100}})),
            op(json!({"op": "add_element", "id": "abs", "role": "box", "type": "shape",
                      "size": {"w": 200, "h": 100}, "at": {"x": 40, "y": 40}})),
            op(json!({"op": "add_stroke", "stroke": {
                "id": "st_c",
                "geometry": {"type": "polyline", "control_points": [[0.25, 0.25], [0.75, 0.75]], "closure": "open"}
            }})),
        ],
        None,
        None,
    )
    .unwrap();
    k.apply_ops(
        "llm_actor",
        "resize canvas",
        vec![op(json!({"op": "set_canvas", "w": 2400, "h": 1600}))],
        None,
        None,
    )
    .unwrap();
    let d = k.describe(Lod::Full, false);
    assert_eq!(d.canvas.w, 2400.0);
    assert_eq!(d.canvas.h, 1600.0);
    let rel = d.elements.iter().find(|e| e.id.0 == "rel").unwrap();
    let abs = d.elements.iter().find(|e| e.id.0 == "abs").unwrap();
    assert!(
        (rel.bbox_px[2] - 1200.0).abs() < 1.0,
        "50%canvas.w 随画布重缩放"
    );
    assert!((abs.bbox_px[2] - 200.0).abs() < 1e-9, "绝对 px 不变");
    let pts = &k.scene().strokes[&StrokeId::from("st_c")]
        .geometry
        .control_points;
    assert_eq!(pts, &vec![[0.25, 0.25], [0.75, 0.75]], "归一化不变（C-10）");

    for (w, h) in [
        (0.0, 800.0),
        (-5.0, 800.0),
        (9000.0, 800.0),
        (1200.0, f64::NAN),
    ] {
        let r = k.apply_ops("a", "bad", vec![Op::SetCanvas { w, h }], None, None);
        assert!(matches!(r, Err(KernelError::Rejected { .. })), "{w}x{h}");
    }
}

/// 审稿 P2.5：declared 样式校验（#RRGGBB / 宽度域）+ 部分更新；失败状态不变。
#[test]
fn stroke_style_declared_validation_and_partial_update() {
    let mut k = kernel();
    let geom =
        json!({"type": "polyline", "control_points": [[0.1, 0.1], [0.5, 0.5]], "closure": "open"});
    // 非法颜色拒绝
    let r = k.apply_ops(
        "a",
        "bad color",
        vec![op(json!({"op": "add_stroke", "stroke": {
            "id": "st_s", "geometry": geom, "style": {"color": "red", "width": 2.0}}}))],
        None,
        None,
    );
    assert!(matches!(r, Err(KernelError::Rejected { .. })));
    // 合法声明
    k.apply_ops(
        "a",
        "ok",
        vec![op(json!({"op": "add_stroke", "stroke": {
            "id": "st_s", "geometry": geom, "style": {"color": "#ff0000", "width": 6.0}}}))],
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        k.scene().strokes[&StrokeId::from("st_s")].style.color,
        "#ff0000"
    );
    // 部分更新：只动 width
    k.apply_ops(
        "a",
        "width",
        vec![op(
            json!({"op": "set_stroke_style", "id": "st_s", "width": 3.0}),
        )],
        None,
        None,
    )
    .unwrap();
    let st = &k.scene().strokes[&StrokeId::from("st_s")];
    assert_eq!(st.style.width, 3.0);
    assert_eq!(st.style.color, "#ff0000");
    // 非法宽度拒绝 + 状态不变
    let r = k.apply_ops(
        "a",
        "bad width",
        vec![op(
            json!({"op": "set_stroke_style", "id": "st_s", "width": 0.0}),
        )],
        None,
        None,
    );
    assert!(matches!(r, Err(KernelError::Rejected { .. })));
    assert_eq!(k.scene().strokes[&StrokeId::from("st_s")].style.width, 3.0);
}

/// 审稿 P2.6：图元内核展开（C-11 generated 语义）+ detached + 再生成 + 域校验。
#[test]
fn c11_primitive_expansion_and_detached() {
    let mut k = kernel();
    k.apply_ops(
        "a",
        "circle",
        vec![op(
            json!({"op": "add_primitive", "id": "circ", "kind": "circle",
                       "center": [0.5, 0.5], "r": 0.2}),
        )],
        None,
        None,
    )
    .unwrap();
    let st = &k.scene().strokes[&StrokeId::from("circ")];
    assert_eq!(st.geometry.control_points.len(), 13, "4 段 cubic");
    assert_eq!(st.geometry.closure, Closure::Closed);
    assert!(st.primitive.is_some());
    assert!(!st.detached);
    assert_eq!(st.economy_cost.n_ctrl, 13);
    // 锚点在圆上
    for idx in [0, 3, 6, 9] {
        let p = st.geometry.control_points[idx];
        let d = ((p[0] - 0.5).powi(2) + (p[1] - 0.5).powi(2)).sqrt();
        assert!((d - 0.2).abs() < 1e-9, "anchor {idx} on circle");
    }

    // px 椭圆
    k.apply_ops(
        "a",
        "ellipse",
        vec![op(
            json!({"op": "add_primitive", "id": "ell", "kind": "ellipse",
                       "coordinate_space": "px", "center": [600, 400], "rx": 300, "ry": 200}),
        )],
        None,
        None,
    )
    .unwrap();
    let spec = k.scene().strokes[&StrokeId::from("ell")].primitive.unwrap();
    assert_eq!((spec.cx, spec.cy, spec.rx, spec.ry), (0.5, 0.5, 0.25, 0.25));

    // 用户编辑几何 → detached（C-11）
    k.apply_ops(
        "a",
        "edit",
        vec![op(json!({"op": "set_stroke_geometry", "id": "circ",
                       "control_points": [[0.3, 0.3], [0.7, 0.7]]}))],
        None,
        None,
    )
    .unwrap();
    assert!(k.scene().strokes[&StrokeId::from("circ")].detached);
    // detached 后 SetPrimitive 拒绝
    let r = k.apply_ops(
        "a",
        "regen",
        vec![op(json!({"op": "set_primitive", "id": "circ", "r": 0.3}))],
        None,
        None,
    );
    assert!(matches!(r, Err(KernelError::Rejected { .. })));

    // 未 detached 的椭圆：规格更新 + 再生成
    k.apply_ops(
        "a",
        "regen ell",
        vec![op(json!({"op": "set_primitive", "id": "ell", "rx": 0.1}))],
        None,
        None,
    )
    .unwrap();
    let st = &k.scene().strokes[&StrokeId::from("ell")];
    assert_eq!(st.primitive.unwrap().rx, 0.1);
    assert!((st.geometry.control_points[0][0] - 0.6).abs() < 1e-9);

    // 非图元 stroke 的 SetPrimitive 拒绝
    k.apply_ops(
        "a",
        "plain",
        vec![op(json!({"op": "add_stroke", "stroke": {
            "id": "plain", "geometry": {"type": "polyline", "control_points": [[0.1, 0.1], [0.5, 0.5]], "closure": "open"}}}))],
        None,
        None,
    )
    .unwrap();
    let r = k.apply_ops(
        "a",
        "bad",
        vec![op(json!({"op": "set_primitive", "id": "plain", "r": 0.1}))],
        None,
        None,
    );
    assert!(matches!(r, Err(KernelError::Rejected { .. })));

    // 域校验：circle 缺 r / r=0 / 中心越界
    for bad in [
        json!({"op": "add_primitive", "id": "b1", "kind": "circle", "center": [0.5, 0.5]}),
        json!({"op": "add_primitive", "id": "b2", "kind": "circle", "center": [0.5, 0.5], "r": 0.0}),
        json!({"op": "add_primitive", "id": "b3", "kind": "circle", "center": [400.0, 300.0], "r": 0.1}),
    ] {
        let r = k.apply_ops("a", "bad", vec![op(bad)], None, None);
        assert!(matches!(r, Err(KernelError::Rejected { .. })));
    }
}

/// 审稿 P3.11 / open_questions #9：单写者过渡锁——第二进程 fail-fast，drop 释放。
#[test]
fn p11_multi_writer_cas() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = kernel();
    add_main(&mut k);
    k.save(dir.path()).unwrap();
    let load = || {
        Kernel::load(
            dir.path(),
            Arc::new(StubMetrics),
            Arc::new(InMemoryEvidence::new()),
            Arc::new(LocalGateStub::new()),
        )
        .unwrap()
    };
    let mut a = load();
    let mut b = load();
    let base = a.head();
    // a 先提交（推进 durable head）。
    let ra = a
        .apply_ops(
            "a",
            "x",
            vec![op(
                json!({"op":"add_element","id":"el_a","role":"box","type":"shape",
                "size":{"w":50,"h":50}}),
            )],
            Some(base.clone()),
            None,
        )
        .unwrap();
    assert_eq!(ra.status, TxStatus::Committed);
    // b 持旧 base 提交 → 同步 durable head 后 base CAS 失败 → stale。
    let rb = b.apply_ops(
        "b",
        "y",
        vec![op(
            json!({"op":"add_element","id":"el_b","role":"box","type":"shape",
            "size":{"w":50,"h":50}}),
        )],
        Some(base.clone()),
        None,
    );
    assert!(
        matches!(rb, Err(KernelError::StaleBase { .. })),
        "并发旧 base 应 stale: {rb:?}"
    );
    // b 基于新 head 重提 → 成功。
    let new_head = a.head();
    let rb2 = b
        .apply_ops(
            "b",
            "y",
            vec![op(
                json!({"op":"add_element","id":"el_b","role":"box","type":"shape",
                "size":{"w":50,"h":50}}),
            )],
            Some(new_head),
            None,
        )
        .unwrap();
    assert_eq!(rb2.status, TxStatus::Committed);
}

/// 审稿 P5.1：set_stroke_style fill/cap/join 部分更新 + null 重置；缺省字段不动。
#[test]
fn p5_set_stroke_style_fill_cap_join() {
    let mut k = kernel();
    k.apply_ops(
        "a",
        "s",
        vec![op(json!({"op":"add_stroke","stroke":{
            "id":"st_s","geometry":{"type":"polyline","control_points":[[0.2,0.2],[0.8,0.8]],"closure":"closed"},
            "style":{"color":"#141414","width":2.0}}}))],
        None,
        None,
    )
    .unwrap();
    k.apply_ops(
        "a",
        "style",
        vec![op(json!({"op":"set_stroke_style","id":"st_s",
            "fill":"#ff0000","cap":"round","join":"bevel"}))],
        None,
        None,
    )
    .unwrap();
    let st = &k.scene().strokes[&StrokeId::from("st_s")];
    assert_eq!(st.style.fill.as_deref(), Some("#ff0000"));
    assert_eq!(st.style.cap, Some(LineCap::Round));
    assert_eq!(st.style.join, Some(LineJoin::Bevel));
    assert_eq!(st.style.color, "#141414", "缺省 color 不动");
    // 只改 width，fill/cap/join 保留
    k.apply_ops(
        "a",
        "w",
        vec![op(json!({"op":"set_stroke_style","id":"st_s","width":6.0}))],
        None,
        None,
    )
    .unwrap();
    let st = &k.scene().strokes[&StrokeId::from("st_s")];
    assert_eq!(st.style.width, 6.0);
    assert_eq!(st.style.fill.as_deref(), Some("#ff0000"));
    // null 重置 fill/cap → 旧行为；未提及的 join 保留
    k.apply_ops(
        "a",
        "reset",
        vec![op(
            json!({"op":"set_stroke_style","id":"st_s","fill":null,"cap":null}),
        )],
        None,
        None,
    )
    .unwrap();
    let st = &k.scene().strokes[&StrokeId::from("st_s")];
    assert!(st.style.fill.is_none());
    assert!(st.style.cap.is_none());
    assert_eq!(st.style.join, Some(LineJoin::Bevel));
}

/// 审稿 P5.1：fill 校验——非法颜色拒绝；"none" 合法。
#[test]
fn p5_fill_validation() {
    let mut k = kernel();
    let err = k.apply_ops(
        "a",
        "bad",
        vec![op(json!({"op":"add_stroke","stroke":{
            "id":"st_b","geometry":{"type":"polyline","control_points":[[0.2,0.2],[0.8,0.8]],"closure":"closed"},
            "style":{"color":"#141414","width":2.0,"fill":"javascript:alert(1)"}}}))],
        None,
        None,
    );
    assert!(err.is_err(), "非法 fill 拒绝");
    k.apply_ops(
        "a",
        "ok",
        vec![op(json!({"op":"add_stroke","stroke":{
            "id":"st_n","geometry":{"type":"polyline","control_points":[[0.2,0.2],[0.8,0.8]],"closure":"closed"},
            "style":{"color":"#141414","width":2.0,"fill":"none"}}}))],
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        k.scene().strokes[&StrokeId::from("st_n")]
            .style
            .fill
            .as_deref(),
        Some("none")
    );
}

/// 审稿 P5.2：describe 笔触摘要（bbox/color/width/closed/n_ctrl/z）+ computed 标签。
#[test]
fn p5_describe_stroke_summary() {
    let mut k = kernel();
    k.apply_ops(
        "a",
        "s",
        vec![op(json!({"op":"add_stroke","stroke":{
            "id":"st_d","geometry":{"type":"polyline","control_points":[[0.25,0.25],[0.75,0.75]],"closure":"open"},
            "style":{"color":"#ff0000","width":3.0},"z":7}}))],
        None,
        None,
    )
    .unwrap();
    let d = k.describe(Lod::Full, false);
    let sv = d
        .strokes
        .iter()
        .find(|s| s.id == StrokeId::from("st_d"))
        .unwrap();
    assert_eq!(sv.color, "#ff0000");
    assert_eq!(sv.width, 3.0);
    assert!(!sv.closed);
    assert_eq!(sv.n_ctrl, 2);
    assert_eq!(sv.z, 7);
    assert_eq!(sv.bbox_norm, [0.25, 0.25, 0.5, 0.5]);
    assert!(d.metric_sources.contains_key("st_d.bbox_norm"));
    assert!(d.layout_summary.contains("1 条笔触"));
}

/// 审稿 P6.1：coincide 约束移动 stroke（轮心=后叉端点）；economy 平移不变；
/// 参考 stroke 锚定不动（C-13）；describe 暴露约束状态。
#[test]
fn p6_coincide_moves_stroke_economy_invariant() {
    let mut k = kernel(); // canvas 1200×800
    k.apply_ops(
        "a",
        "draw",
        vec![
            op(json!({"op":"add_stroke","coordinate_space":"px","stroke":{"id":"fork",
                "geometry":{"type":"polyline","control_points":[[100,100],[200,300]],"closure":"open"}}})),
            op(json!({"op":"add_stroke","coordinate_space":"px","stroke":{"id":"wheel",
                "geometry":{"type":"polyline","control_points":[[550,350],[650,350],[650,450],[550,450]],"closure":"closed"}}})),
            op(json!({"op":"anchor","id":"fork"})),
        ],
        None,
        None,
    )
    .unwrap();
    let wheel_econ_before = k.scene().strokes[&StrokeId::from("wheel")]
        .economy_cost
        .total;
    let fork_pts_before = k.scene().strokes[&StrokeId::from("fork")]
        .geometry
        .control_points
        .clone();
    // coincide: wheel.center = fork.last
    let r = k
        .apply_ops(
            "a",
            "attach",
            vec![op(
                json!({"op":"set_constraint","id":"c_attach","subject":"wheel",
                "type":"coincide","object":"fork",
                "params":{"subject_anchor":"center","object_anchor":"last"},"priority":"required"}),
            )],
            None,
            None,
        )
        .unwrap();
    assert_eq!(r.status, TxStatus::Committed);
    let canvas = k.scene().canvas.clone();
    let wheel = &k.scene().strokes[&StrokeId::from("wheel")];
    let bb = wheel.bbox_px(&canvas);
    let cx = bb[0] + bb[2] / 2.0;
    let cy = bb[1] + bb[3] / 2.0;
    assert!((cx - 200.0).abs() < 1e-3, "wheel center x: {cx}");
    assert!((cy - 300.0).abs() < 1e-3, "wheel center y: {cy}");
    // 平移不改变 economy
    assert!((wheel.economy_cost.total - wheel_econ_before).abs() < 1e-9);
    // fork 锚定不动
    assert_eq!(
        k.scene().strokes[&StrokeId::from("fork")]
            .geometry
            .control_points,
        fork_pts_before
    );
    let d = k.describe(Lod::Full, false);
    let wv = d
        .strokes
        .iter()
        .find(|s| s.id == StrokeId::from("wheel"))
        .unwrap();
    assert_eq!(wv.constraint_status, ConstraintStatus::Satisfied);
}

/// 审稿 P6.1：未触碰 stroke 稳定（C-13）——编辑无关 stroke 不引起其他 stroke 被动移动。
#[test]
fn p6_untouched_stroke_stable() {
    let mut k = kernel();
    k.apply_ops(
        "a",
        "draw",
        vec![
            op(json!({"op":"add_stroke","coordinate_space":"px","stroke":{"id":"s_a",
                "geometry":{"type":"polyline","control_points":[[100,100],[200,200]],"closure":"open"}}})),
            op(json!({"op":"add_stroke","coordinate_space":"px","stroke":{"id":"s_b",
                "geometry":{"type":"polyline","control_points":[[400,400],[500,500]],"closure":"open"}}})),
        ],
        None,
        None,
    )
    .unwrap();
    let b_before = k.scene().strokes[&StrokeId::from("s_b")]
        .geometry
        .control_points
        .clone();
    // 编辑 s_a 几何 → s_b 不受影响
    k.apply_ops(
        "a",
        "edit",
        vec![op(
            json!({"op":"set_stroke_geometry","id":"s_a","coordinate_space":"px",
            "control_points":[[150,150],[250,250]]}),
        )],
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        k.scene().strokes[&StrokeId::from("s_b")]
            .geometry
            .control_points,
        b_before
    );
}

/// 审稿 P6.5：add_primitive 尊重 z/parent/layer（不再恒 0 沉底）；
/// set_primitive 可改 z（detached 亦可，几何编辑仍拒）。
#[test]
fn p6_primitive_z_and_layering() {
    let mut k = kernel();
    k.apply_ops(
        "a",
        "p",
        vec![op(
            json!({"op":"add_primitive","id":"circ","kind":"circle","coordinate_space":"px",
            "center":[600,400],"r":50,"z":9,"parent":"el_main","layer":"overlay",
            "style":{"color":"#e11d48","width":3,"fill":"none"}}),
        )],
        None,
        None,
    )
    .unwrap();
    let st = &k.scene().strokes[&StrokeId::from("circ")];
    assert_eq!(st.z, 9);
    assert_eq!(st.layer, "overlay");
    assert_eq!(st.parent, Some(ElementId::from("el_main")));
    k.apply_ops(
        "a",
        "z",
        vec![op(json!({"op":"set_primitive","id":"circ","z":3}))],
        None,
        None,
    )
    .unwrap();
    assert_eq!(k.scene().strokes[&StrokeId::from("circ")].z, 3);
    // detached 后 z-only 仍可改
    k.apply_ops(
        "a",
        "detach",
        vec![op(json!({"op":"set_stroke_style","id":"circ","width":5.0}))],
        None,
        None,
    )
    .unwrap();
    assert!(k.scene().strokes[&StrokeId::from("circ")].detached);
    k.apply_ops(
        "a",
        "z2",
        vec![op(json!({"op":"set_primitive","id":"circ","z":7}))],
        None,
        None,
    )
    .unwrap();
    assert_eq!(k.scene().strokes[&StrokeId::from("circ")].z, 7);
    // detached 几何编辑拒绝
    let err = k.apply_ops(
        "a",
        "geom",
        vec![op(json!({"op":"set_primitive","id":"circ","r":80}))],
        None,
        None,
    );
    assert!(err.is_err());
}

/// 审稿 P7.1：StrokeDelta 事件携带真实几何/样式（added/updated）。
#[derive(Default)]
struct CaptureSink(std::sync::Mutex<Vec<Event>>);
impl EventSink for CaptureSink {
    fn emit(&self, e: Event) {
        self.0.lock().unwrap().push(e);
    }
}

#[test]
fn p7_stroke_delta_event() {
    let sink = Arc::new(CaptureSink::default());
    let mut k = Kernel::new(
        dag_empty_scene(),
        Arc::new(StubMetrics),
        Arc::new(InMemoryEvidence::new()),
        Arc::new(LocalGateStub::new()),
    )
    .with_events(sink.clone());
    k.apply_ops(
        "a",
        "add",
        vec![op(json!({"op":"add_stroke","stroke":{"id":"s1",
            "geometry":{"type":"polyline","control_points":[[0.1,0.1],[0.5,0.5]],"closure":"open"}}}))],
        None,
        None,
    )
    .unwrap();
    k.apply_ops(
        "a",
        "upd",
        vec![op(json!({"op":"set_stroke_geometry","id":"s1",
            "control_points":[[0.2,0.2],[0.6,0.6]]}))],
        None,
        None,
    )
    .unwrap();
    let evs = sink.0.lock().unwrap();
    let deltas: Vec<&Event> = evs
        .iter()
        .filter(|e| matches!(e, Event::StrokeDelta { .. }))
        .collect();
    assert_eq!(deltas.len(), 2, "add + update 各一个 StrokeDelta");
    match deltas[0] {
        Event::StrokeDelta {
            added,
            updated,
            removed,
            ..
        } => {
            assert_eq!(added.len(), 1);
            assert_eq!(added[0].id, StrokeId::from("s1"));
            assert_eq!(added[0].geometry.control_points.len(), 2);
            assert!(updated.is_empty() && removed.is_empty());
        }
        _ => panic!(),
    }
    match deltas[1] {
        Event::StrokeDelta {
            added,
            updated,
            removed,
            ..
        } => {
            assert!(added.is_empty());
            assert_eq!(updated.len(), 1);
            assert_eq!(updated[0].geometry.control_points[0], [0.2, 0.2]);
            assert!(removed.is_empty());
        }
        _ => panic!(),
    }
}

/// 审稿 P9：流式 diffusion 回写——进度帧 + C-18 内容层 only。
#[test]
fn p9_diffusion_stream_progress_and_content_only() {
    let mut k = kernel();
    add_main(&mut k);
    let mut steps = Vec::new();
    let outcome = k
        .diffusion_writeback_stream(
            &StubDiffusion,
            &ElementId::from("el_main"),
            "fill",
            7,
            &mut |p| steps.push((p.step, p.total)),
        )
        .unwrap();
    assert_eq!(steps, vec![(1, 4), (2, 4), (3, 4), (4, 4)]);
    let raster = k
        .scene()
        .elements
        .get(&ElementId::from("el_main_raster"))
        .unwrap();
    assert_eq!(raster.payload["source"], "diffusion");
    assert_eq!(raster.kind, ElementType::RasterLayer);
    assert!(outcome.tx().is_some());
}

/// 编辑闭环（使用者反馈修复）：remove_stroke / set_z（stroke 与 element）/ 未知字段拒绝。
#[test]
fn feedback_remove_stroke_set_z_and_strict_unknown_fields() {
    let mut k = kernel();
    k.apply_ops(
        "a",
        "两层同 z",
        vec![
            op(json!({"op":"add_stroke","stroke":{"id":"neck_white","z":10,
                "geometry":{"type":"polyline","control_points":[[0.1,0.1],[0.2,0.2]],"closure":"open"}}})),
            op(json!({"op":"add_stroke","stroke":{"id":"neck_base","z":10,
                "geometry":{"type":"polyline","control_points":[[0.3,0.3],[0.4,0.4]],"closure":"open"}}})),
        ],
        None,
        None,
    )
    .unwrap();

    // set_z：stroke 改层级（不必回滚重画）
    k.apply_ops(
        "a",
        "raise white",
        vec![op(json!({"op":"set_z","id":"neck_white","z":20}))],
        None,
        None,
    )
    .unwrap();
    let st = &k.scene().strokes[&StrokeId::from("neck_white")];
    assert_eq!(st.z, 20);
    assert!(!st.detached, "set_z 不是几何编辑，不触发 detached");

    // set_z：element 同权寻址
    add_main(&mut k);
    k.apply_ops(
        "a",
        "el z",
        vec![op(json!({"op":"set_z","id":"el_main","z":-3}))],
        None,
        None,
    )
    .unwrap();
    assert_eq!(k.scene().elements[&ElementId::from("el_main")].z, -3);

    // 未知 id → 结构化拒绝
    let r = k.apply_ops(
        "a",
        "bad id",
        vec![op(json!({"op":"set_z","id":"nope","z":1}))],
        None,
        None,
    );
    assert!(matches!(r, Err(KernelError::UnknownElement(_))));

    // remove_stroke：删除笔触 + 清理引用它的约束（diff.removed 可见）
    k.apply_ops(
        "a",
        "ref",
        vec![op(
            json!({"op":"set_constraint","id":"c_ref","subject":"neck_white","type":"coincide",
            "object":"neck_base","params":{"subject_anchor":"center","object_anchor":"center"},
            "priority":"weak"}),
        )],
        None,
        None,
    )
    .unwrap();
    assert!(k
        .scene()
        .constraints
        .contains_key(&ConstraintId::from("c_ref")));
    let res = k
        .apply_ops(
            "a",
            "del",
            vec![op(json!({"op":"remove_stroke","id":"neck_white"}))],
            None,
            None,
        )
        .unwrap();
    assert!(res.diff.removed.contains(&"neck_white".to_string()));
    assert!(!k
        .scene()
        .strokes
        .contains_key(&StrokeId::from("neck_white")));
    assert!(
        !k.scene()
            .constraints
            .contains_key(&ConstraintId::from("c_ref")),
        "引用被删笔触的约束一并清理"
    );

    // 重复删除 → 拒绝
    let r = k.apply_ops(
        "a",
        "del again",
        vec![op(json!({"op":"remove_stroke","id":"neck_white"}))],
        None,
        None,
    );
    assert!(matches!(r, Err(KernelError::UnknownElement(_))));

    // 未知字段拒绝：set_stroke_style 写 z（以前静默 no-op）；stroke 内拼错字段
    let bad: Result<Op, _> =
        serde_json::from_value(json!({"op":"set_stroke_style","id":"neck_base","z":30}));
    assert!(
        bad.is_err(),
        "set_stroke_style 的未知字段 z 必须拒绝而非静默成功"
    );
    let bad: Result<Op, _> = serde_json::from_value(json!({
        "op":"add_stroke",
        "stroke":{"id":"s_bad","z_index":3,
            "geometry":{"type":"polyline","control_points":[[0.1,0.1]],"closure":"open"}}
    }));
    assert!(bad.is_err(), "stroke 内未知字段必须拒绝");
    let bad: Result<Op, _> =
        serde_json::from_value(json!({"op":"remove_stroke","id":"x","bogus":1}));
    assert!(bad.is_err(), "op 顶层未知字段必须拒绝");
}

/// 使用者反馈修复：图元旋转（rot，度，顺时针）与矩形图元（kind=rect，rx/ry 半宽半高）。
#[test]
fn feedback_primitive_rot_and_rect() {
    let mut k = kernel();
    // 旋转椭圆：rot=90 → 起点 (cx+rx, cy) 绕中心转到 (cx, cy+rx)（屏幕顺时针）
    k.apply_ops(
        "a",
        "rot ellipse",
        vec![op(
            json!({"op":"add_primitive","id":"ell_rot","kind":"ellipse",
            "center":[0.5,0.5],"rx":0.3,"ry":0.1,"rot":90}),
        )],
        None,
        None,
    )
    .unwrap();
    let st = &k.scene().strokes[&StrokeId::from("ell_rot")];
    let p0 = st.geometry.control_points[0];
    assert!(
        (p0[0] - 0.5).abs() < 1e-9 && (p0[1] - 0.8).abs() < 1e-9,
        "rotated anchor: {p0:?}"
    );
    assert_eq!(st.primitive.unwrap().rot, 90.0);

    // 矩形：13 控制点（4 段直线 cubic），闭合，四角就位
    k.apply_ops(
        "a",
        "rect",
        vec![op(json!({"op":"add_primitive","id":"box","kind":"rect",
            "center":[0.5,0.5],"rx":0.2,"ry":0.1}))],
        None,
        None,
    )
    .unwrap();
    let st = &k.scene().strokes[&StrokeId::from("box")];
    assert_eq!(st.geometry.control_points.len(), 13);
    assert_eq!(st.geometry.closure, Closure::Closed);
    let has = |x: f64, y: f64| {
        st.geometry
            .control_points
            .iter()
            .any(|p| (p[0] - x).abs() < 1e-9 && (p[1] - y).abs() < 1e-9)
    };
    assert!(
        has(0.3, 0.4) && has(0.7, 0.4) && has(0.7, 0.6) && has(0.3, 0.6),
        "rect corners: {:?}",
        st.geometry.control_points
    );

    // set_primitive 改 rot / rx / ry → 再生成
    k.apply_ops(
        "a",
        "rot update",
        vec![op(
            json!({"op":"set_primitive","id":"box","rot":90,"rx":0.2,"ry":0.05}),
        )],
        None,
        None,
    )
    .unwrap();
    let st = &k.scene().strokes[&StrokeId::from("box")];
    let sp = st.primitive.unwrap();
    assert_eq!((sp.rot, sp.rx, sp.ry), (90.0, 0.2, 0.05));
    // 旋转 90° 后 0.2×0.05 的横矩形变竖矩形：角点 (0.45,0.3)/(0.55,0.3)/(0.55,0.7)/(0.45,0.7)
    let has = |x: f64, y: f64| {
        st.geometry
            .control_points
            .iter()
            .any(|p| (p[0] - x).abs() < 1e-9 && (p[1] - y).abs() < 1e-9)
    };
    assert!(
        has(0.45, 0.3) && has(0.55, 0.3) && has(0.55, 0.7) && has(0.45, 0.7),
        "rotated rect corners: {:?}",
        st.geometry.control_points
    );

    // rect 缺 rx/ry → 拒绝
    let r = k.apply_ops(
        "a",
        "bad rect",
        vec![op(
            json!({"op":"add_primitive","id":"b","kind":"rect","center":[0.5,0.5],"rx":0.1}),
        )],
        None,
        None,
    );
    assert!(matches!(r, Err(KernelError::Rejected { .. })));
}

/// review：apply_ops dry_run（validate_ops）不提交/不移动 head；undo_last/redo 简写；
/// redo 栈随 workstate 持久化；op schema 每个变体带 example。
#[test]
fn review_validate_ops_undo_redo_and_schema_examples() {
    let mut k = kernel();
    let ops = vec![op(json!({"op":"add_stroke","stroke":{"id":"s1",
        "geometry":{"type":"polyline","control_points":[[0.1,0.1],[0.2,0.2]],"closure":"open"}}}))];
    let head0 = k.head();

    // 干跑：有效 → valid + diff，但 head/scene 不变
    let rep = k.validate_ops("a", &ops, None).unwrap();
    assert!(rep.valid);
    assert!(rep.diff.added.contains(&"s1".to_string()));
    assert_eq!(k.head(), head0);
    assert!(k.scene().strokes.is_empty());

    // 干跑：域校验失败 → 与提交路径同一套结构化拒绝
    let bad = vec![op(json!({"op":"add_stroke","stroke":{"id":"bad",
        "geometry":{"type":"polyline","control_points":[[9.0,9.0],[0.2,0.2]],"closure":"open"}}}))];
    assert!(matches!(
        k.validate_ops("a", &bad, None),
        Err(KernelError::Rejected { .. })
    ));
    assert_eq!(k.head(), head0);

    // 提交 3 笔
    k.apply_ops("a", "c1", ops.clone(), None, None).unwrap();
    let head1 = k.head();
    // 干跑：过期 base 拒绝（同 retry-on-stale 语义）
    assert!(matches!(
        k.validate_ops("a", &ops, Some(head0)),
        Err(KernelError::StaleBase { .. })
    ));
    k.apply_ops(
        "a",
        "c2",
        vec![op(json!({"op":"set_z","id":"s1","z":10}))],
        None,
        None,
    )
    .unwrap();
    k.apply_ops(
        "a",
        "c3",
        vec![op(json!({"op":"set_z","id":"s1","z":20}))],
        None,
        None,
    )
    .unwrap();
    let head3 = k.head();
    assert_eq!(k.scene().strokes[&StrokeId::from("s1")].z, 20);

    // undo_last 2 → 回到 head1；场景回到 z=0
    let r = k
        .branch_op("a", BranchOp::UndoLast { steps: Some(2) })
        .unwrap();
    assert_eq!(r["head"], json!(head1));
    assert_eq!(k.head(), head1);
    assert_eq!(k.scene().strokes[&StrokeId::from("s1")].z, 0);
    // redo → head3（z=20）
    let r = k.branch_op("a", BranchOp::Redo).unwrap();
    assert_eq!(r["head"], json!(head3));
    assert_eq!(k.head(), head3);
    assert_eq!(k.scene().strokes[&StrokeId::from("s1")].z, 20);
    // redo 栈空 → 结构化拒绝
    assert!(matches!(
        k.branch_op("a", BranchOp::Redo),
        Err(KernelError::Rejected { .. })
    ));
    // undo_last 到初始 commit → 拒绝（无 parent）
    assert!(matches!(
        k.branch_op("a", BranchOp::UndoLast { steps: Some(99) }),
        Err(KernelError::Rejected { .. })
    ));
    assert_eq!(k.head(), head3, "失败不得改 head");

    // 新提交清空 redo 栈
    k.branch_op("a", BranchOp::UndoLast { steps: None })
        .unwrap();
    k.apply_ops(
        "a",
        "new",
        vec![op(json!({"op":"set_z","id":"s1","z":30}))],
        None,
        None,
    )
    .unwrap();
    assert!(matches!(
        k.branch_op("a", BranchOp::Redo),
        Err(KernelError::Rejected { .. })
    ));

    // redo 栈持久化：rollback 后重载 → redo 仍可用
    let dir = tempfile::tempdir().unwrap();
    let mut kp = kernel();
    kp.apply_ops("a", "c1", ops.clone(), None, None).unwrap();
    let h1 = kp.head();
    kp.apply_ops(
        "a",
        "c2",
        vec![op(json!({"op":"set_z","id":"s1","z":5}))],
        None,
        None,
    )
    .unwrap();
    let h2 = kp.head();
    kp.save(dir.path()).unwrap();
    let load = || {
        Kernel::load(
            dir.path(),
            Arc::new(StubMetrics),
            Arc::new(InMemoryEvidence::new()),
            Arc::new(LocalGateStub::new()),
        )
        .unwrap()
    };
    let mut k1 = load();
    let r = k1
        .branch_op("a", BranchOp::Rollback { commit: h2.clone() })
        .unwrap();
    assert_eq!(r["head"], json!(h1));
    let mut k2 = load();
    let r = k2.branch_op("a", BranchOp::Redo).unwrap();
    assert_eq!(r["head"], json!(h2));

    // op schema：每个变体都有 example，且 example 的 op 与变体一致
    let schema = strocasso_kernel::op_schema_value();
    let variants = schema["oneOf"].as_array().unwrap();
    assert!(variants.len() >= 23, "variants: {}", variants.len());
    for v in variants {
        let name = v["properties"]["op"]["enum"][0].as_str().unwrap();
        let ex = &v["examples"][0];
        assert!(ex.is_object(), "{name} missing example");
        assert_eq!(ex["op"], json!(name), "{name} example op mismatch");
    }
}

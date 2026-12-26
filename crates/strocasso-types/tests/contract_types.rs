//! 类型层契约测试（绿）。编号引用 contracts.md。
//! 行为层契约测试见 strocasso-kernel/tests/contract_kernel.rs（ignored，待实现）。

use proptest::prelude::*;
use serde_json::json;
use strocasso_types::*;

/// C-01：内容 schema 不得含 measured/confidence。
#[test]
fn c01_no_measured_in_content_schemas() {
    for (name, schema) in schema_specs() {
        if matches!(name, "stroke" | "element" | "scene") {
            let v = serde_json::to_value(&schema).unwrap();
            let s = v.to_string();
            assert!(
                !s.contains("\"measured\""),
                "{name} schema 含 measured 字段，违反 C-01"
            );
            assert!(
                !s.contains("\"confidence\""),
                "{name} schema 含 confidence 字段，违反 C-01"
            );
        }
    }
}

/// C-02：四源标签序列化往返 + declared 不可作为 freeze 依据。
#[test]
fn c02_source_tag_roundtrip() {
    let tags = vec![
        SourceTag::Computed {
            formula: "geometry_v1".into(),
        },
        SourceTag::Measured {
            instrument: "sketchclf_v2".into(),
        },
        SourceTag::Judged {
            instrument: "vlm_x".into(),
        },
        SourceTag::Declared {
            actor: "llm".into(),
        },
    ];
    for t in &tags {
        let s = serde_json::to_string(t).unwrap();
        let back: SourceTag = serde_json::from_str(&s).unwrap();
        assert_eq!(&back, t);
    }
    assert!(
        !tags[0].admissible_as_freeze_evidence(),
        "computed 不是感知证据"
    );
    assert!(!tags[3].admissible_as_freeze_evidence());
    assert!(tags[1].admissible_as_freeze_evidence());
    assert!(tags[2].admissible_as_freeze_evidence());
    assert!(tags[3].is_declared());
}

/// C-04：内容指纹随内容变化；证据键叠加 instrument/seed。
#[test]
fn c04_stroke_fingerprint_tracks_content() {
    let mut s = sample_stroke();
    let k1 = s.content_fingerprint().unwrap();
    s.geometry.control_points[0][0] += 0.01;
    let k2 = s.content_fingerprint().unwrap();
    assert_ne!(k1, k2, "几何变化必须改变内容指纹");

    let ctx = json!({"mode": "line_only", "resolution": 512});
    let e1 = evidence_key(&k1, &ctx, "sketchclf_v2", Some(1234)).unwrap();
    let e2 = evidence_key(&k1, &ctx, "sketchclf_v2", Some(1234)).unwrap();
    let e3 = evidence_key(&k1, &ctx, "sketchclf_v2", Some(4321)).unwrap();
    assert_eq!(e1, e2);
    assert_ne!(e1, e3, "seed 变化必须改变证据键");
}

/// C-06：幂等键三元组绑定。
#[test]
fn c06_idempotency_key_binding() {
    let ops_a = vec![json!({"op": "add_element", "role": "legend"})];
    let ops_b = vec![json!({"op": "add_element", "role": "title"})];
    let scene = SceneId::from("s_001");

    let k1 = IdempotencyKey::new("llm", scene.clone(), &ops_a).unwrap();
    let k2 = IdempotencyKey::new("llm", scene.clone(), &ops_a).unwrap();
    let k3 = IdempotencyKey::new("llm", scene.clone(), &ops_b).unwrap();
    let k4 = IdempotencyKey::new("llm", SceneId::from("s_002"), &ops_a).unwrap();
    let k5 = IdempotencyKey::new("user", scene.clone(), &ops_a).unwrap();

    assert_eq!(k1, k2, "同 actor/scene/ops → 同键");
    assert_ne!(k1, k3, "不同 ops → 不同键（同键异 ops 应拒绝 reuse）");
    assert_ne!(k1, k4, "不同 scene → 不同键");
    assert_ne!(k1, k5, "不同 actor → 不同键");

    let s = serde_json::to_string(&k1).unwrap();
    let back: IdempotencyKey = serde_json::from_str(&s).unwrap();
    assert_eq!(back, k1);
}

/// C-08：审批状态机穷尽转移。
#[test]
fn c08_approval_state_machine() {
    use ApprovalState::*;
    let all = [Pending, Approved, Denied, Expired, Revoked];
    for a in &all {
        for b in &all {
            let allowed = a.can_transition_to(b);
            let expected = matches!(
                (a, b),
                (Pending, Approved | Denied | Expired | Revoked) | (Approved, Revoked | Expired)
            );
            assert_eq!(allowed, expected, "{a:?} -> {b:?}");
        }
    }
    assert!(Denied.is_terminal() && Expired.is_terminal() && Revoked.is_terminal());
    assert!(!Pending.is_terminal() && !Approved.is_terminal());
}

/// C-10：canonical 确定性 + scene_hash 内容投影。
#[test]
fn c10_canonical_determinism() {
    let mut scene = sample_scene();
    let h1 = scene.scene_hash().unwrap();
    // head/branch/索引元数据变化不影响 scene_hash（内容投影）。
    scene.head = Some(CommitId::from("cm_9999"));
    scene.branch = "other".into();
    scene.spatial_index.rebuilt_at = Some(CommitId::from("cm_9999"));
    let h2 = scene.scene_hash().unwrap();
    assert_eq!(h1, h2, "scene_hash 不得覆盖 head/branch/索引元数据");
    // 内容变化必须改变 hash。
    scene.canvas.w = 1000.0;
    assert_ne!(h1, scene.scene_hash().unwrap());
}

/// C-10：judged 证据必须 fetch；computed 必须 recompute。
#[test]
fn c10_replay_policy_judged_fetch() {
    let key = ContentKey::from_bytes(b"test");
    let commit = CommitId::from("cm_0001");
    assert!(EvidenceEntry::new(
        key,
        "st_012",
        EvidenceKind::Judged,
        "vlm_x",
        None,
        "object://e/1",
        commit.clone(),
        ReplayPolicy::Recompute
    )
    .is_err());
    assert!(EvidenceEntry::new(
        key,
        "st_012",
        EvidenceKind::Judged,
        "vlm_x",
        None,
        "object://e/1",
        commit.clone(),
        ReplayPolicy::Fetch
    )
    .is_ok());
    assert!(EvidenceEntry::new(
        key,
        "st_012",
        EvidenceKind::Computed,
        "geometry_v1",
        None,
        "object://e/2",
        commit.clone(),
        ReplayPolicy::Fetch
    )
    .is_err());
    assert!(EvidenceEntry::new(
        key,
        "st_012",
        EvidenceKind::Measured,
        "sketchclf_v2",
        Some(1),
        "object://e/3",
        commit,
        ReplayPolicy::Recompute
    )
    .is_ok());
}

/// C-05：MutationValidation 命名与提交许可。
#[test]
fn c05_mutation_validation_naming() {
    assert_eq!(
        serde_json::to_string(&MutationValidation::ReappliedOnNewHead).unwrap(),
        "\"reapply_on_new_head\""
    );
    assert_eq!(
        serde_json::to_string(&MutationValidation::StaleRejected).unwrap(),
        "\"stale_rejected\""
    );
    assert!(MutationValidation::Committed.allows_commit());
    assert!(MutationValidation::ReappliedOnNewHead.allows_commit());
    assert!(!MutationValidation::StaleRejected.allows_commit());
    assert!(
        JobKind::Suppress.is_mutation()
            && JobKind::Generate.is_mutation()
            && JobKind::Diffusion.is_mutation()
    );
    assert!(!JobKind::Render.is_mutation() && !JobKind::Critique.is_mutation());
}

proptest! {
    /// C-10：canonical roundtrip 幂等（合理数值域）。
    #[test]
    fn c10_canonical_roundtrip_proptest(x in -1.0e6f64..1.0e6f64) {
        let v = json!({"x": x, "nested": [x, x * 0.5]});
        let c1 = canonical_bytes(&v).unwrap();
        let parsed = parse_canonical(std::str::from_utf8(&c1).unwrap()).unwrap();
        let c2 = canonical_bytes(&parsed).unwrap();
        prop_assert_eq!(c1, c2);
    }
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
            breaks: vec![0.42],
            retrace: true,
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

fn sample_scene() -> Scene {
    Scene {
        scene_id: SceneId::from("s_001"),
        head: Some(CommitId::from("cm_0042")),
        branch: "main".into(),
        canvas: Canvas::default(),
        mode: SceneMode::Production,
        process_visibility: ProcessVisibility::default(),
        layers: vec![
            "background".into(),
            "content".into(),
            "annotation".into(),
            "process".into(),
        ],
        elements: Default::default(),
        strokes: [(StrokeId::from("st_012"), sample_stroke())]
            .into_iter()
            .collect(),
        constraints: Default::default(),
        themes: Default::default(),
        economy: Economy::default(),
        spatial_index: SpatialIndexMeta {
            kind: "quadtree".into(),
            rebuilt_at: Some(CommitId::from("cm_0042")),
        },
        semantic_index: Default::default(),
        process_archive: "archive/s_001.jsonl".into(),
        evidence_store: "evidence/s_001/".into(),
        dod: Dod::default(),
    }
}

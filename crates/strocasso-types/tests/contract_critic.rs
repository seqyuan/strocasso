//! B0 Critic 契约测试（types 层）。引用 contracts.md C-01/C-07/C-10 + v0.6.1 §8.3。
//! 仪器可替换（StubCritic ↔ Python sidecar）；公式与确定性在类型层强制。

use proptest::prelude::*;
use serde_json::json;
use std::collections::BTreeMap;
use strocasso_types::*;

fn probs(pairs: &[(&str, f64)]) -> BTreeMap<String, f64> {
    pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

/// §8.3 多义熵：−Σ p·ln p / ln|roles|，归一化 [0,1]。
#[test]
fn b0_entropy_formula_section_8_3() {
    // n 角色均匀分布 → 1（最大多义）。
    let u = probs(&[("a", 0.25), ("b", 0.25), ("c", 0.25), ("d", 0.25)]);
    assert!((normalized_entropy(&u) - 1.0).abs() < 1e-9);
    // 单角色 → 0（无多义）；空 → 0。
    assert_eq!(normalized_entropy(&probs(&[("a", 1.0)])), 0.0);
    assert_eq!(normalized_entropy(&probs(&[])), 0.0);
    // 手算对照：0.9/0.1 二元分布。
    let p = probs(&[("a", 0.9), ("b", 0.1)]);
    let h = -(0.9f64 * 0.9f64.ln() + 0.1 * 0.1f64.ln()) / 2f64.ln();
    assert!((normalized_entropy(&p) - h).abs() < 1e-9);
    // 防御归一化：Σp≠1 时先归一再算。
    let p2 = probs(&[("a", 4.5), ("b", 0.5)]);
    assert!((normalized_entropy(&p2) - normalized_entropy(&p)).abs() < 1e-9);
    // 零概率角色不参与求和，但 |roles| 按词表计：H = ln2 / ln3。
    let p3 = probs(&[("a", 0.5), ("b", 0.5), ("c", 0.0)]);
    assert!((normalized_entropy(&p3) - 2f64.ln() / 3f64.ln()).abs() < 1e-9);
}

/// 识别度 = max p(role)。
#[test]
fn b0_recognizability_is_max_prob() {
    let p = probs(&[("a", 0.2), ("b", 0.7), ("c", 0.1)]);
    assert!((recognizability(&p) - 0.7).abs() < 1e-12);
    assert_eq!(recognizability(&probs(&[])), 0.0);
}

fn req(png: &str) -> CriticRequest {
    CriticRequest {
        target: "st_012".into(),
        png_base64: png.into(),
        render_context: json!({"mode": "line_only"}),
        roles: vec![
            "back_contour".into(),
            "arm_contour".into(),
            "leg_contour".into(),
        ],
        seed: Some(42),
        questions: vec![],
    }
}

/// StubCritic：确定性 + 内容敏感 + 分布归一 + caveats 非空（B0 验收）。
#[test]
fn b0_stub_recognizer_deterministic_and_content_sensitive() {
    let c = StubCritic;
    let r1 = c.recognize(&req("pngA")).unwrap();
    let r2 = c.recognize(&req("pngA")).unwrap();
    assert_eq!(r1.role_probs, r2.role_probs, "同输入同分布（确定性）");
    let r3 = c.recognize(&req("pngB")).unwrap();
    assert_ne!(r1.role_probs, r3.role_probs, "内容变 → 测量变");
    let sum: f64 = r1.role_probs.values().sum();
    assert!((sum - 1.0).abs() < 1e-9, "Σp=1");
    assert_eq!(r1.role_probs.len(), 3, "覆盖全词表");
    assert!(!r1.caveats.is_empty(), "B0：报告必须带 caveats");
    assert!(r1.instrument.contains("stub"), "stub 仪器不可冒充真实测量");
    // 空词表拒绝。
    let mut bad = req("x");
    bad.roles = vec![];
    assert!(c.recognize(&bad).is_err());
}

/// 外环 judged：answers 与 questions 对齐；caveats 非空。
#[test]
fn b0_stub_judgement_answers_align_questions() {
    let mut r = req("pngA");
    r.questions = vec!["闭合是否完整?".into(), "张力是否足够?".into()];
    let j = StubCritic.judge(&r).unwrap();
    assert_eq!(j.answers.as_array().unwrap().len(), 2);
    assert!(!j.caveats.is_empty());
    assert!(j.instrument.contains("stub"));
}

/// CriticRequest 跨 sidecar 边界序列化往返；questions 缺省为空。
#[test]
fn b0_critic_request_schema_roundtrip() {
    let r = req("x");
    let v = serde_json::to_value(&r).unwrap();
    let back: CriticRequest = serde_json::from_value(v).unwrap();
    assert_eq!(back.png_base64, r.png_base64);
    assert_eq!(back.roles, r.roles);
    let v2 = json!({"target": "t", "png_base64": "x", "render_context": {}, "roles": ["a"], "seed": null});
    let r2: CriticRequest = serde_json::from_value(v2).unwrap();
    assert!(r2.questions.is_empty());
}

/// C-10 集成：judged 证据必须 fetch-only；measured 允许 recompute。
#[test]
fn b0_judged_evidence_fetch_only_integration() {
    let j = StubCritic.judge(&req("x")).unwrap();
    let key = ContentKey::from_bytes(b"k");
    assert!(
        EvidenceEntry::new(
            key,
            "st_012",
            EvidenceKind::Judged,
            j.instrument.clone(),
            None,
            "object://e/x",
            CommitId::from("cm_1"),
            ReplayPolicy::Recompute
        )
        .is_err(),
        "judged 永不重推导"
    );
    assert!(EvidenceEntry::new(
        key,
        "st_012",
        EvidenceKind::Judged,
        j.instrument,
        None,
        "object://e/x",
        CommitId::from("cm_1"),
        ReplayPolicy::Fetch
    )
    .is_ok());
}

proptest! {
    /// 归一化熵恒在 [0,1]（任意正权重分布）。
    #[test]
    fn b0_entropy_range_proptest(w in proptest::array::uniform3(0.01f64..10.0)) {
        let p = probs(&[("a", w[0]), ("b", w[1]), ("c", w[2])]);
        let h = normalized_entropy(&p);
        prop_assert!((0.0..=1.0 + 1e-9).contains(&h), "entropy {h} out of [0,1]");
    }
}

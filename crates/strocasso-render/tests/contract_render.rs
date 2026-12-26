//! C-15 SVG 导出消毒契约测试（导出半）。自生成 SVG：文本 XML escape、颜色白名单、
//! 无 script/外部引用/远程实体；确定性输出。

use serde_json::json;
use std::collections::BTreeMap;
use strocasso_render::export_svg;
use strocasso_types::*;

fn canvas() -> Canvas {
    Canvas {
        w: 1200.0,
        h: 800.0,
        unit: "px".into(),
    }
}

fn hostile_scene() -> Scene {
    let mut s = strocasso_kernel::dag::empty_scene("s_svg", canvas());
    let el = Element {
        id: ElementId::from("el_evil"),
        kind: ElementType::Text,
        parent: None,
        layer: "content".into(),
        z: 1,
        semantic_role: "javascript:alert(2)".into(),
        role_description: None,
        style_resolved: BTreeMap::from([
            (
                "fill".to_string(),
                json!("url(http://evil.example/x.svg#p)"),
            ),
            ("font_size".to_string(), json!(14.0)),
        ]),
        theme_ref: None,
        payload: json!({"text": "<script>alert(1)</script> & \"quotes\" 'x'"}),
        constraints: vec![],
        state: ElementState::Hypothesis,
        generated_from: None,
        detached: false,
        provenance: Provenance::default(),
    };
    s.elements.insert(el.id.clone(), el);
    let box_el = Element {
        id: ElementId::from("el_box"),
        kind: ElementType::Shape,
        parent: None,
        layer: "content".into(),
        z: 0,
        semantic_role: "box".into(),
        role_description: None,
        style_resolved: BTreeMap::from([("fill".to_string(), json!("#c7d2fe"))]),
        theme_ref: None,
        payload: serde_json::Value::Null,
        constraints: vec![],
        state: ElementState::Hypothesis,
        generated_from: None,
        detached: false,
        provenance: Provenance::default(),
    };
    s.elements.insert(box_el.id.clone(), box_el);
    let st = Stroke {
        id: StrokeId::from("st_ok"),
        geometry: Geometry {
            kind: GeometryKind::Polyline,
            control_points: vec![[0.1, 0.1], [0.5, 0.2], [0.8, 0.6]],
            closure: Closure::Closed,
        },
        dynamics: Dynamics {
            speed_profile: "steady".into(),
            pressure_profile: "uniform".into(),
            jitter: 0.0,
            breaks: vec![],
            retrace: false,
            overshoot: 0.0,
        },
        brush: Brush {
            prior: "hand_v3.1".into(),
            seed: 1,
        },
        style: StrokeStyle::default(),
        primitive: None,
        detached: false,
        semantic_candidates: vec![],
        intent: StrokeIntent {
            tension: "calm".into(),
            economy: "high".into(),
            ambiguity: "low".into(),
        },
        economy_cost: EconomyCost {
            total: 1.0,
            n_ctrl: 3,
            arc_norm: 0.2,
            curv_energy: 0.1,
        },
        state: StrokeState::Hypothesis,
        layer: "content".into(),
        z: 2,
        parent: None,
        provenance: Provenance::default(),
    };
    s.strokes.insert(st.id.clone(), st);
    s
}

/// C-15：恶意内容不得以可执行形式进入 SVG。
#[test]
fn c15_svg_export_sanitize() {
    let s = hostile_scene();
    let values = BTreeMap::from([
        (
            ElementId::from("el_evil"),
            Rect {
                x: 100.0,
                y: 100.0,
                w: 300.0,
                h: 40.0,
            },
        ),
        (
            ElementId::from("el_box"),
            Rect {
                x: 200.0,
                y: 300.0,
                w: 400.0,
                h: 200.0,
            },
        ),
    ]);
    let svg = export_svg(&s, &values).unwrap();
    assert!(
        svg.starts_with("<svg"),
        "got: {}",
        &svg[..80.min(svg.len())]
    );
    assert!(!svg.contains("<script"), "script 标签必须被 escape");
    assert!(!svg.contains("javascript:"));
    assert!(!svg.contains("http://evil.example"), "外部引用不得进入");
    assert!(!svg.contains("xlink:href"));
    assert!(!svg.contains("<!ENTITY"));
    assert!(!svg.contains("url("), "fill url() 必须落回白名单默认色");
    assert!(svg.contains("&lt;script&gt;"), "文本 XML escape");
    assert!(svg.contains("&amp;"));
    assert!(svg.contains("&quot;"));
    // 正常几何仍在。
    assert!(svg.contains("<rect"));
    assert!(svg.contains("<path"));
    assert!(svg.contains("Z"), "闭合 stroke → Z");
    // 确定性。
    assert_eq!(svg, export_svg(&s, &values).unwrap());
}

/// 空场景导出合法 SVG。
#[test]
fn c15_svg_export_empty_scene() {
    let s = strocasso_kernel::dag::empty_scene("s_empty", canvas());
    let svg = export_svg(&s, &BTreeMap::new()).unwrap();
    assert!(svg.contains("viewBox=\"0 0 1200 800\""));
    assert!(svg.trim_end().ends_with("</svg>"));
}

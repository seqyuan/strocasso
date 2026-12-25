//! 图表展开（C-11）：chart_spec 提交时展开为可寻址元素；再生成检查约束引用；
//! detached 幸存；被覆盖元素有外部约束 → placeholder + warning，不静默删除。
//!
//! A1a 子集：bar mark，categorical x / quantitative y，Vega-Lite 风格 spec。
//! 展开约束与元素 provenance.tier="generated"；外部约束指 tier≠generated 的引用。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use strocasso_fonts::FontMetrics;
use strocasso_types::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExpansionRec {
    pub spec_hash: ContentKey,
    pub bbox: Rect,
}

pub fn chart_spec_hash(el: &Element) -> Option<ContentKey> {
    if el.kind != ElementType::Chart {
        return None;
    }
    let spec = el.payload.get("chart_spec")?;
    content_key(spec).ok()
}

fn rect_close(a: &Rect, b: &Rect) -> bool {
    (a.x - b.x).abs() < 0.5
        && (a.y - b.y).abs() < 0.5
        && (a.w - b.w).abs() < 0.5
        && (a.h - b.h).abs() < 0.5
}

fn nice_ceil(v: f64) -> f64 {
    if v <= 0.0 {
        return 1.0;
    }
    let exp = v.log10().floor();
    let base = 10f64.powf(exp);
    for m in [1.0, 2.0, 5.0, 10.0] {
        if m * base >= v {
            return m * base;
        }
    }
    10.0 * base
}

struct Child {
    id: String,
    role: String,
    rect: Rect,
    kind: ElementType,
    payload: serde_json::Value,
    fill: Option<String>,
}

/// 同步一个图表的展开子树。返回 (是否变更, warnings)。
pub fn sync_chart(
    scene: &mut Scene,
    chart_id: &ElementId,
    bbox: &Rect,
    rec: Option<&ExpansionRec>,
    fonts: &dyn FontMetrics,
) -> (bool, Vec<String>) {
    let Some(hash) = scene.elements.get(chart_id).and_then(chart_spec_hash) else {
        return (false, vec![]);
    };
    if let Some(r) = rec {
        if r.spec_hash == hash && rect_close(&r.bbox, bbox) {
            return (false, vec![]);
        }
    }
    let mut warnings = Vec::new();
    let cid_str = chart_id.0.clone();

    // 1. 旧生成子元素处置。
    let old: Vec<ElementId> = scene
        .elements
        .values()
        .filter(|e| e.generated_from.as_ref() == Some(chart_id))
        .map(|e| e.id.clone())
        .collect();
    for cid in old {
        if scene
            .elements
            .get(&cid)
            .map(|e| e.detached)
            .unwrap_or(false)
        {
            continue; // detached：保留元素与其约束，幸存
        }
        let refs: Vec<(ConstraintId, bool)> = scene
            .constraints
            .iter()
            .filter(|(_, c)| c.subject == cid.0 || c.object.as_deref() == Some(cid.0.as_str()))
            .map(|(k, c)| (k.clone(), c.provenance.tier.as_deref() == Some("generated")))
            .collect();
        let has_external = refs.iter().any(|(_, gen)| !gen);
        for (k, gen) in &refs {
            if *gen {
                scene.constraints.remove(k);
            }
        }
        if has_external {
            if let Some(el) = scene.elements.get_mut(&cid) {
                el.state = ElementState::Placeholder;
                el.generated_from = None;
                el.provenance.reason =
                    Some("regen: external constraints preserved as placeholder".into());
            }
            warnings.push(format!(
                "{cid} had external constraints; converted to placeholder (C-11: 不静默删除)"
            ));
        } else {
            scene.elements.remove(&cid);
        }
    }

    // 2. 生成新子元素。
    let spec = scene.elements[chart_id].payload["chart_spec"].clone();
    let mark = spec.get("mark").and_then(|v| v.as_str()).unwrap_or("bar");
    let values = spec["data"]["values"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let xf = spec["encoding"]["x"]["field"].as_str().unwrap_or("x");
    let yf = spec["encoding"]["y"]["field"].as_str().unwrap_or("y");
    let (ml, mr, mt, mb) = (60.0, 10.0, 10.0, 40.0);
    let plot = Rect {
        x: bbox.x + ml,
        y: bbox.y + mt,
        w: (bbox.w - ml - mr).max(1.0),
        h: (bbox.h - mt - mb).max(1.0),
    };
    let mut children = vec![Child {
        id: format!("{cid_str}_frame"),
        role: "plot_area".into(),
        rect: plot,
        kind: ElementType::Shape,
        payload: serde_json::Value::Null,
        fill: Some("#fafafa".into()),
    }];
    if mark != "bar" {
        warnings.push(format!("mark '{mark}' unsupported in A1a; frame only"));
    } else if !values.is_empty() {
        let ymax = values
            .iter()
            .filter_map(|r| r.get(yf).and_then(|v| v.as_f64()))
            .fold(0.0f64, f64::max);
        let nice = nice_ceil(ymax);
        let n = values.len();
        let band = plot.w / n as f64;
        for (i, row) in values.iter().enumerate() {
            let yv = row.get(yf).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let bh = (yv / nice) * plot.h;
            children.push(Child {
                id: format!("{cid_str}_bar_{i}"),
                role: "bar".into(),
                rect: Rect {
                    x: plot.x + i as f64 * band + 0.15 * band,
                    y: plot.y + plot.h - bh,
                    w: 0.7 * band,
                    h: bh.max(0.5),
                },
                kind: ElementType::Shape,
                payload: serde_json::json!({"datum": row}),
                fill: Some("#4c78a8".into()),
            });
            let label = row
                .get(xf)
                .map(|v| match v {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_default();
            let ts = fonts.measure(&label, 11.0);
            children.push(Child {
                id: format!("{cid_str}_xtick_{i}"),
                role: "tick_label".into(),
                rect: Rect {
                    x: plot.x + i as f64 * band + band / 2.0 - ts.w / 2.0,
                    y: plot.y + plot.h + 6.0,
                    w: ts.w,
                    h: ts.h,
                },
                kind: ElementType::Text,
                payload: serde_json::json!({"text": label}),
                fill: None,
            });
        }
        for j in 0..=4 {
            let v = nice * j as f64 / 4.0;
            let label = format!("{}", v as i64);
            let ts = fonts.measure(&label, 11.0);
            children.push(Child {
                id: format!("{cid_str}_ytick_{j}"),
                role: "tick_label".into(),
                rect: Rect {
                    x: plot.x - ts.w - 8.0,
                    y: plot.y + plot.h - (j as f64 / 4.0) * plot.h - ts.h / 2.0,
                    w: ts.w,
                    h: ts.h,
                },
                kind: ElementType::Text,
                payload: serde_json::json!({"text": label}),
                fill: None,
            });
        }
        children.push(Child {
            id: format!("{cid_str}_xaxis"),
            role: "axis".into(),
            rect: Rect {
                x: plot.x,
                y: plot.y + plot.h,
                w: plot.w,
                h: 1.0,
            },
            kind: ElementType::Shape,
            payload: serde_json::Value::Null,
            fill: Some("#333333".into()),
        });
        children.push(Child {
            id: format!("{cid_str}_yaxis"),
            role: "axis".into(),
            rect: Rect {
                x: plot.x,
                y: plot.y,
                w: 1.0,
                h: plot.h,
            },
            kind: ElementType::Shape,
            payload: serde_json::Value::Null,
            fill: Some("#333333".into()),
        });
    }

    let base_z = scene.elements.get(chart_id).map(|e| e.z).unwrap_or(0);
    for (i, ch) in children.iter().enumerate() {
        let eid = ElementId::from(ch.id.clone());
        if scene.elements.contains_key(&eid) {
            // ID 被幸存元素（detached/placeholder）占用：跳过，不覆盖（C-11）。
            warnings.push(format!(
                "{} occupied by survivor; regeneration skipped for this child",
                ch.id
            ));
            continue;
        }
        let mut style = BTreeMap::new();
        if let Some(f) = &ch.fill {
            style.insert("fill".to_string(), serde_json::Value::String(f.clone()));
        }
        scene.elements.insert(
            eid.clone(),
            Element {
                id: eid.clone(),
                kind: ch.kind,
                parent: Some(chart_id.clone()),
                layer: "content".into(),
                z: base_z + 1 + i as i64,
                semantic_role: ch.role.clone(),
                role_description: None,
                style_resolved: style,
                theme_ref: None,
                payload: ch.payload.clone(),
                constraints: vec![],
                state: ElementState::Resolved,
                generated_from: Some(chart_id.clone()),
                detached: false,
                provenance: Provenance {
                    actor: "chart_expansion".into(),
                    tier: Some("generated".into()),
                    ..Default::default()
                },
            },
        );
        let con_id = ConstraintId::from(format!("gen_{}_{}", cid_str, i));
        scene.constraints.insert(
            con_id.clone(),
            Constraint {
                id: con_id,
                kind: "absolute".into(),
                subject: ch.id.clone(),
                object: None,
                params: serde_json::json!({"x": ch.rect.x, "y": ch.rect.y, "w": ch.rect.w, "h": ch.rect.h}),
                priority: Priority::Required,
                stay: false,
                status: ConstraintStatus::Satisfied,
                provenance: Provenance {
                    actor: "chart_expansion".into(),
                    tier: Some("generated".into()),
                    ..Default::default()
                },
            },
        );
    }
    (true, warnings)
}

/// 删除图表时级联清理非 detached 生成子元素。
pub fn cascade_remove(scene: &mut Scene, chart_id: &ElementId) {
    let children: Vec<ElementId> = scene
        .elements
        .values()
        .filter(|e| e.generated_from.as_ref() == Some(chart_id) && !e.detached)
        .map(|e| e.id.clone())
        .collect();
    for cid in children {
        let cons: Vec<ConstraintId> = scene
            .constraints
            .iter()
            .filter(|(_, c)| c.subject == cid.0 || c.object.as_deref() == Some(cid.0.as_str()))
            .map(|(k, _)| k.clone())
            .collect();
        for k in cons {
            scene.constraints.remove(&k);
        }
        scene.elements.remove(&cid);
    }
}

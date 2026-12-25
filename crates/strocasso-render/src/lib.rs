//! # strocasso-render
//!
//! headless 渲染：tiny-skia 纯 Rust，无 GPU、无系统字体依赖 → 跨平台像素确定（C-10）。
//! **不产出 VisualDescription**（描述归 Kernel，C-17）；只产出光栅 + computed 几何量。
//!
//! A0 限制（诚实声明）：
//! - 文本元素画占位框（真实字形渲染待 Inter 入库 + resvg，A1，open_questions #6）。
//! - computed 几何量为 geometry_v1 近似：弧长=控制多边形长；曲率能量=离散转角和/弧长。
//! - stroke 控制点按归一化坐标解释（×canvas）。

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Mutex;
use strocasso_types::{
    ElementId, ElementState, ElementType, Rect, RenderBackend, RenderMode, Scene, StrokeState,
};
use tiny_skia::{Color, Paint, PathBuilder, Pixmap, Rect as SkRect, Transform};

pub const RENDERER_VERSION: &str = "renderer_v1";

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("invalid canvas")]
    InvalidCanvas,
    #[error("png encode: {0}")]
    Png(String),
    #[error("unsupported mode for A0 raster: {0:?} (summary/diff are kernel-side)")]
    UnsupportedMode(RenderMode),
}

pub struct HeadlessRenderer {
    cache: Mutex<BTreeMap<String, Vec<u8>>>,
}

impl HeadlessRenderer {
    pub fn new() -> Self {
        Self {
            cache: Mutex::new(BTreeMap::new()),
        }
    }

    fn cache_key(scene: &Scene, mode: RenderMode) -> String {
        let hash = scene
            .scene_hash()
            .map(|h| h.to_hex())
            .unwrap_or_else(|_| "nohash".into());
        format!("{RENDERER_VERSION}:{hash}:{mode:?}")
    }

    /// 渲染 PNG 字节（内容寻址缓存；缓存不是权威，C-17）。
    pub fn render_png(
        &self,
        scene: &Scene,
        values: &BTreeMap<ElementId, Rect>,
        mode: RenderMode,
    ) -> Result<Vec<u8>, RenderError> {
        let key = Self::cache_key(scene, mode);
        if let Some(hit) = self.cache.lock().unwrap().get(&key) {
            return Ok(hit.clone());
        }
        let pixmap = self.pixmap(scene, values, mode)?;
        let bytes = pixmap
            .encode_png()
            .map_err(|e| RenderError::Png(e.to_string()))?;
        self.cache.lock().unwrap().insert(key, bytes.clone());
        Ok(bytes)
    }

    pub fn pixmap(
        &self,
        scene: &Scene,
        values: &BTreeMap<ElementId, Rect>,
        mode: RenderMode,
    ) -> Result<Pixmap, RenderError> {
        let w = scene.canvas.w as u32;
        let h = scene.canvas.h as u32;
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            return Err(RenderError::InvalidCanvas);
        }
        let mut pm = Pixmap::new(w, h).ok_or(RenderError::InvalidCanvas)?;
        pm.fill(Color::WHITE);
        match mode {
            RenderMode::Summary | RenderMode::Diff => {
                return Err(RenderError::UnsupportedMode(mode))
            }
            RenderMode::LineOnly | RenderMode::AmbiguityOverlay | RenderMode::Underdrawing => {
                self.draw_strokes(&mut pm, scene, mode);
            }
            RenderMode::Draft | RenderMode::Debug | RenderMode::Formal => {
                if mode != RenderMode::Draft {
                    self.draw_elements(&mut pm, scene, values, true);
                }
                self.draw_elements(&mut pm, scene, values, false);
                self.draw_strokes(&mut pm, scene, mode);
            }
        }
        Ok(pm)
    }

    fn draw_elements(
        &self,
        pm: &mut Pixmap,
        scene: &Scene,
        values: &BTreeMap<ElementId, Rect>,
        fill: bool,
    ) {
        for (id, el) in &scene.elements {
            if el.state == ElementState::Deprecated || el.kind == ElementType::Group {
                continue;
            }
            let Some(r) = values.get(id) else { continue };
            let Some(rect) = SkRect::from_xywh(r.x as f32, r.y as f32, r.w as f32, r.h as f32)
            else {
                continue;
            };
            let mut paint = Paint::default();
            if fill && el.kind != ElementType::Text {
                paint.set_color(parse_color(
                    el.style_resolved
                        .get("fill")
                        .and_then(Value::as_str)
                        .unwrap_or("#e8e8e8"),
                ));
            } else {
                paint.set_color(Color::from_rgba8(0, 0, 0, 0));
            }
            pm.fill_rect(rect, &paint, Transform::identity(), None);
            // 边框（draft/text 占位框）。
            let mut pb = PathBuilder::new();
            pb.push_rect(rect);
            if let Some(path) = pb.finish() {
                let mut sp = Paint::default();
                sp.set_color(Color::from_rgba8(60, 60, 60, 255));
                let stroke = tiny_skia::Stroke {
                    width: 1.0,
                    ..Default::default()
                };
                pm.stroke_path(&path, &sp, &stroke, Transform::identity(), None);
            }
        }
    }

    fn draw_strokes(&self, pm: &mut Pixmap, scene: &Scene, mode: RenderMode) {
        for st in scene.strokes.values() {
            if st.state == StrokeState::Deprecated {
                continue;
            }
            let ghost = st.state == StrokeState::Ghost;
            if ghost && mode != RenderMode::Underdrawing {
                continue;
            }
            let pts: Vec<(f32, f32)> = st
                .geometry
                .control_points
                .iter()
                .map(|[x, y]| ((*x * scene.canvas.w) as f32, (*y * scene.canvas.h) as f32))
                .collect();
            if pts.len() < 2 {
                continue;
            }
            let mut pb = PathBuilder::new();
            pb.move_to(pts[0].0, pts[0].1);
            match st.geometry.kind {
                strocasso_types::GeometryKind::Bezier => {
                    let mut i = 1;
                    while i + 2 < pts.len() {
                        pb.cubic_to(
                            pts[i].0,
                            pts[i].1,
                            pts[i + 1].0,
                            pts[i + 1].1,
                            pts[i + 2].0,
                            pts[i + 2].1,
                        );
                        i += 3;
                    }
                    while i < pts.len() {
                        pb.line_to(pts[i].0, pts[i].1);
                        i += 1;
                    }
                }
                strocasso_types::GeometryKind::Polyline => {
                    for p in &pts[1..] {
                        pb.line_to(p.0, p.1);
                    }
                }
            }
            if st.geometry.closure == strocasso_types::Closure::Closed {
                pb.close();
            }
            if let Some(path) = pb.finish() {
                let mut sp = Paint::default();
                let alpha = if ghost { 90 } else { 255 };
                sp.set_color(Color::from_rgba8(20, 20, 20, alpha));
                let stroke = tiny_skia::Stroke {
                    width: 2.0,
                    ..Default::default()
                };
                pm.stroke_path(&path, &sp, &stroke, Transform::identity(), None);
            }
        }
    }

    /// 墨迹覆盖率（computed，geometry_v1）。
    pub fn ink_coverage(&self, scene: &Scene) -> Result<f64, RenderError> {
        let pm = self.pixmap(scene, &BTreeMap::new(), RenderMode::LineOnly)?;
        let total = (pm.width() * pm.height()) as f64;
        let covered = pm.pixels().iter().filter(|p| p.alpha() > 0).count() as f64;
        Ok(covered / total)
    }
}

impl Default for HeadlessRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderBackend for HeadlessRenderer {
    fn computed(
        &self,
        scene: &Scene,
        _values: &BTreeMap<ElementId, Rect>,
    ) -> Result<Value, String> {
        let diag = (scene.canvas.w.powi(2) + scene.canvas.h.powi(2)).sqrt();
        let mut out = serde_json::Map::new();
        for st in scene.strokes.values() {
            let pts = &st.geometry.control_points;
            if pts.len() < 2 {
                continue;
            }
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
            let gap = if st.geometry.closure == strocasso_types::Closure::Closed {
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
            out.insert(
                st.id.to_string(),
                json!({
                    "closure_gap": gap,
                    "arc_norm": if diag > 0.0 { len_px / diag } else { 0.0 },
                    "curv_energy": if len_px > 0.0 { turn / len_px } else { 0.0 },
                }),
            );
        }
        let ink = self.ink_coverage(scene).map_err(|e| e.to_string())?;
        out.insert("ink_coverage".into(), json!(ink));
        Ok(Value::Object(out))
    }

    /// B0：Critic 光栅通道（line_only 等）——确定性 PNG，只在此显式调用。
    fn raster(
        &self,
        scene: &Scene,
        values: &BTreeMap<ElementId, Rect>,
        mode: RenderMode,
    ) -> Result<Vec<u8>, String> {
        self.render_png(scene, values, mode)
            .map_err(|e| e.to_string())
    }

    /// C-15：SVG 导出（消毒）。
    fn export_svg(
        &self,
        scene: &Scene,
        values: &BTreeMap<ElementId, Rect>,
    ) -> Result<String, String> {
        export_svg(scene, values).map_err(|e| e.to_string())
    }
}

/// C-15：SVG 导出（导出半）。自生成干净 SVG：文本 XML escape、颜色白名单、
/// 无 script/外部引用/远程实体。确定性：元素 (z,id) 排序，stroke 按 ID 序。
/// 文本画基线近似（y + font_size）；ghost stroke 以 opacity 0.35 保留（过程可见性）。
pub fn export_svg(
    scene: &Scene,
    values: &BTreeMap<ElementId, Rect>,
) -> Result<String, RenderError> {
    let w = scene.canvas.w;
    let h = scene.canvas.h;
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return Err(RenderError::InvalidCanvas);
    }
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\n"
    );
    let mut els: Vec<_> = scene.elements.iter().collect();
    els.sort_by(|a, b| a.1.z.cmp(&b.1.z).then_with(|| a.0.cmp(b.0)));
    for (id, el) in els {
        if el.state == ElementState::Deprecated || el.kind == ElementType::Group {
            continue;
        }
        let Some(r) = values.get(id) else { continue };
        if el.kind == ElementType::Text {
            let text = el.payload.get("text").and_then(Value::as_str).unwrap_or("");
            let fs = el
                .style_resolved
                .get("font_size")
                .and_then(Value::as_f64)
                .unwrap_or(12.0);
            out.push_str(&format!(
                "  <text x=\"{}\" y=\"{}\" font-size=\"{fs}\" fill=\"#141414\">{}</text>\n",
                r.x,
                r.y + fs,
                xml_escape(text)
            ));
        } else {
            let fill = validated_color(
                el.style_resolved
                    .get("fill")
                    .and_then(Value::as_str)
                    .unwrap_or("#e8e8e8"),
            );
            out.push_str(&format!(
                "  <rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"{fill}\" stroke=\"#3c3c3c\" stroke-width=\"1\"/>\n",
                r.x, r.y, r.w, r.h
            ));
        }
    }
    for st in scene.strokes.values() {
        if st.state == StrokeState::Deprecated {
            continue;
        }
        let pts: Vec<(f64, f64)> = st
            .geometry
            .control_points
            .iter()
            .map(|[x, y]| (x * scene.canvas.w, y * scene.canvas.h))
            .collect();
        if pts.len() < 2 {
            continue;
        }
        let mut d = format!("M {} {}", pts[0].0, pts[0].1);
        match st.geometry.kind {
            strocasso_types::GeometryKind::Bezier => {
                let mut i = 1;
                while i + 2 < pts.len() {
                    d.push_str(&format!(
                        " C {} {} {} {} {} {}",
                        pts[i].0,
                        pts[i].1,
                        pts[i + 1].0,
                        pts[i + 1].1,
                        pts[i + 2].0,
                        pts[i + 2].1
                    ));
                    i += 3;
                }
                while i < pts.len() {
                    d.push_str(&format!(" L {} {}", pts[i].0, pts[i].1));
                    i += 1;
                }
            }
            strocasso_types::GeometryKind::Polyline => {
                for p in &pts[1..] {
                    d.push_str(&format!(" L {} {}", p.0, p.1));
                }
            }
        }
        if st.geometry.closure == strocasso_types::Closure::Closed {
            d.push_str(" Z");
        }
        let opacity = if st.state == StrokeState::Ghost {
            " opacity=\"0.35\""
        } else {
            ""
        };
        out.push_str(&format!(
            "  <path d=\"{d}\" fill=\"none\" stroke=\"#141414\" stroke-width=\"2\"{opacity}/>\n"
        ));
    }
    out.push_str("</svg>\n");
    Ok(out)
}

/// XML 文本 escape（C-15）：控制字符剥离（\n\t 保留）。
fn xml_escape(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => o.push(c),
        }
    }
    o
}

/// 颜色白名单：仅 #RRGGBB 通过；url()/javascript:/expression 等一律落回默认灰。
fn validated_color(s: &str) -> String {
    let t = s.trim();
    if t.len() == 7 && t.starts_with('#') && t[1..].chars().all(|c| c.is_ascii_hexdigit()) {
        t.to_lowercase()
    } else {
        "#e8e8e8".into()
    }
}

fn parse_color(s: &str) -> Color {
    let hex = s.trim_start_matches('#');
    if hex.len() == 6 {
        if let Ok(v) = u32::from_str_radix(hex, 16) {
            return Color::from_rgba8((v >> 16) as u8, (v >> 8) as u8, v as u8, 255);
        }
    }
    Color::from_rgba8(200, 200, 200, 255)
}

#[cfg(test)]
mod tests {
    use super::*;
    use strocasso_types::*;

    fn scene_with_stroke(closure: Closure) -> Scene {
        let mut s = strocasso_kernel_test_scene();
        s.strokes.insert(
            StrokeId::from("st_1"),
            Stroke {
                id: StrokeId::from("st_1"),
                geometry: Geometry {
                    kind: GeometryKind::Polyline,
                    control_points: vec![[0.1, 0.1], [0.5, 0.2], [0.8, 0.6]],
                    closure,
                },
                dynamics: Dynamics {
                    speed_profile: "const".into(),
                    pressure_profile: "flat".into(),
                    jitter: 0.0,
                    breaks: vec![],
                    retrace: false,
                    overshoot: 0.0,
                },
                brush: Brush {
                    prior: "test".into(),
                    seed: 1,
                },
                semantic_candidates: vec![],
                intent: StrokeIntent {
                    tension: "taut".into(),
                    economy: "high".into(),
                    ambiguity: "low".into(),
                },
                economy_cost: EconomyCost {
                    total: 1.0,
                    n_ctrl: 3,
                    arc_norm: 0.5,
                    curv_energy: 0.1,
                },
                state: StrokeState::Hypothesis,
                layer: "content".into(),
                z: 1,
                parent: None,
                provenance: Provenance::default(),
            },
        );
        s
    }

    fn strocasso_kernel_test_scene() -> Scene {
        Scene {
            scene_id: SceneId::from("s_render"),
            head: None,
            branch: "main".into(),
            canvas: Canvas {
                w: 400.0,
                h: 300.0,
                unit: "px".into(),
            },
            mode: SceneMode::Production,
            process_visibility: ProcessVisibility::default(),
            layers: vec!["content".into()],
            elements: BTreeMap::new(),
            strokes: BTreeMap::new(),
            constraints: BTreeMap::new(),
            themes: BTreeMap::new(),
            economy: Economy::default(),
            spatial_index: SpatialIndexMeta {
                kind: "quadtree".into(),
                rebuilt_at: None,
            },
            semantic_index: BTreeMap::new(),
            process_archive: "a".into(),
            evidence_store: "e".into(),
            dod: Dod::default(),
        }
    }

    #[test]
    fn deterministic_pixels_and_cache() {
        let r = HeadlessRenderer::new();
        let s = scene_with_stroke(Closure::Open);
        let a = r
            .render_png(&s, &BTreeMap::new(), RenderMode::LineOnly)
            .unwrap();
        let b = r
            .render_png(&s, &BTreeMap::new(), RenderMode::LineOnly)
            .unwrap();
        assert_eq!(a, b, "同输入同像素（C-10）");
        assert!(!a.is_empty());
    }

    #[test]
    fn computed_closure_gap() {
        let r = HeadlessRenderer::new();
        let open = scene_with_stroke(Closure::Open);
        let closed = scene_with_stroke(Closure::Closed);
        let co = r.computed(&open, &BTreeMap::new()).unwrap();
        let cc = r.computed(&closed, &BTreeMap::new()).unwrap();
        assert!(co["st_1"]["closure_gap"].as_f64().unwrap() > 0.0);
        assert_eq!(cc["st_1"]["closure_gap"].as_f64().unwrap(), 0.0);
        assert!(co["ink_coverage"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn summary_mode_is_kernel_side() {
        let r = HeadlessRenderer::new();
        let s = scene_with_stroke(Closure::Open);
        assert!(matches!(
            r.render_png(&s, &BTreeMap::new(), RenderMode::Summary),
            Err(RenderError::UnsupportedMode(_))
        ));
    }
}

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
use std::sync::{Arc, Mutex};
use strocasso_types::{
    geometry_metrics, Element, ElementId, ElementState, ElementType, GlyphSource, PathCmd, Rect,
    RenderBackend, RenderMode, Scene, StrokeState,
};
use tiny_skia::{
    Color, FillRule, FilterQuality, Paint, PathBuilder, Pixmap, PixmapPaint, Rect as SkRect,
    Transform,
};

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
    glyphs: Option<Arc<dyn GlyphSource>>,
}

impl HeadlessRenderer {
    pub fn new() -> Self {
        Self {
            cache: Mutex::new(BTreeMap::new()),
            glyphs: None,
        }
    }

    /// 注入字形源（审稿 P2.7a）；不注入则文本落回占位框（诚实降级）。
    pub fn with_glyphs(mut self, glyphs: Arc<dyn GlyphSource>) -> Self {
        self.glyphs = Some(glyphs);
        self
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

    /// 渲染 PNG；`max_px` = 最长边像素上限（缩略图；None 或 ≥原图 → 原尺寸）。
    /// 缩略图不进内容寻址缓存（缓存键不含尺寸；直接由 pixmap 缩放编码）。
    pub fn render_png_sized(
        &self,
        scene: &Scene,
        values: &BTreeMap<ElementId, Rect>,
        mode: RenderMode,
        max_px: Option<u32>,
    ) -> Result<Vec<u8>, RenderError> {
        let Some(max_px) = max_px.filter(|m| *m > 0) else {
            return self.render_png(scene, values, mode);
        };
        let pixmap = self.pixmap(scene, values, mode)?;
        let scaled = scale_pixmap(&pixmap, max_px);
        scaled
            .encode_png()
            .map_err(|e| RenderError::Png(e.to_string()))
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
                    self.draw_elements(&mut pm, scene, values, true, mode);
                }
                self.draw_elements(&mut pm, scene, values, false, mode);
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
        mode: RenderMode,
    ) {
        for (id, el) in &scene.elements {
            if el.state == ElementState::Deprecated || el.kind == ElementType::Group {
                continue;
            }
            let Some(r) = values.get(id) else { continue };
            // 字形渲染（P2.7a）：Formal/Debug + 字形源；Draft/无源 → 占位框。
            if el.kind == ElementType::Text
                && matches!(mode, RenderMode::Formal | RenderMode::Debug)
                && self.glyphs.is_some()
            {
                if fill {
                    self.draw_text(pm, el, r);
                }
                continue;
            }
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

    /// 字形渲染（审稿 P2.7a）：拉丁轮廓填充；CJK notdef → 1em 占位框（fallback_v1）。
    /// 基线 = y + font_size（与 SVG 导出约定一致）；多行按行高推进。
    fn draw_text(&self, pm: &mut Pixmap, el: &Element, r: &Rect) {
        let Some(glyphs) = &self.glyphs else { return };
        let text = el.payload.get("text").and_then(Value::as_str).unwrap_or("");
        let fs = el
            .style_resolved
            .get("font_size")
            .and_then(Value::as_f64)
            .unwrap_or(12.0);
        let color = parse_color(
            el.style_resolved
                .get("color")
                .and_then(Value::as_str)
                .unwrap_or("#141414"),
        );
        let lh = glyphs.line_height(fs);
        let mut paint = Paint::default();
        paint.set_color(color);
        for (li, line) in text.split('\n').enumerate() {
            let baseline = r.y + fs + li as f64 * lh;
            let mut pen = r.x;
            for g in glyphs.glyph_outlines(line, fs) {
                if g.notdef {
                    if let Some(rect) = SkRect::from_xywh(
                        pen as f32,
                        (baseline - fs) as f32,
                        g.advance as f32,
                        fs as f32,
                    ) {
                        let mut pb = PathBuilder::new();
                        pb.push_rect(rect);
                        if let Some(path) = pb.finish() {
                            let mut bp = Paint::default();
                            bp.set_color(Color::from_rgba8(120, 120, 120, 255));
                            let stroke = tiny_skia::Stroke {
                                width: 1.0,
                                ..Default::default()
                            };
                            pm.stroke_path(&path, &bp, &stroke, Transform::identity(), None);
                        }
                    }
                } else if !g.cmds.is_empty() {
                    let mut pb = PathBuilder::new();
                    for cmd in &g.cmds {
                        match *cmd {
                            PathCmd::MoveTo(x, y) => {
                                pb.move_to((pen + x) as f32, (baseline + y) as f32)
                            }
                            PathCmd::LineTo(x, y) => {
                                pb.line_to((pen + x) as f32, (baseline + y) as f32)
                            }
                            PathCmd::QuadTo(x1, y1, x, y) => pb.quad_to(
                                (pen + x1) as f32,
                                (baseline + y1) as f32,
                                (pen + x) as f32,
                                (baseline + y) as f32,
                            ),
                            PathCmd::CubicTo(x1, y1, x2, y2, x, y) => pb.cubic_to(
                                (pen + x1) as f32,
                                (baseline + y1) as f32,
                                (pen + x2) as f32,
                                (baseline + y2) as f32,
                                (pen + x) as f32,
                                (baseline + y) as f32,
                            ),
                            PathCmd::Close => pb.close(),
                        }
                    }
                    if let Some(path) = pb.finish() {
                        pm.fill_path(
                            &path,
                            &paint,
                            FillRule::Winding,
                            Transform::identity(),
                            None,
                        );
                    }
                }
                pen += g.advance;
            }
        }
    }

    fn draw_strokes(&self, pm: &mut Pixmap, scene: &Scene, mode: RenderMode) {
        // 审稿 P5.1：绘制顺序 = (z, id)，与元素一致；z 缺省 0 → 退化为 id 字典序（旧行为）。
        let mut ordered: Vec<&strocasso_types::Stroke> = scene.strokes.values().collect();
        ordered.sort_by(|a, b| a.z.cmp(&b.z).then_with(|| a.id.cmp(&b.id)));
        for st in ordered {
            self.draw_one_stroke(pm, scene, st, mode);
        }
    }

    /// 审稿 P8.1：单笔绘制（渐进渲染复用）。deprecated/ghost/少于 2 点 → 跳过。
    fn draw_one_stroke(
        &self,
        pm: &mut Pixmap,
        scene: &Scene,
        st: &strocasso_types::Stroke,
        mode: RenderMode,
    ) {
        if st.state == StrokeState::Deprecated {
            return;
        }
        let ghost = st.state == StrokeState::Ghost;
        if ghost && mode != RenderMode::Underdrawing {
            return;
        }
        let pts: Vec<(f32, f32)> = st
            .geometry
            .control_points
            .iter()
            .map(|[x, y]| ((*x * scene.canvas.w) as f32, (*y * scene.canvas.h) as f32))
            .collect();
        if pts.len() < 2 {
            return;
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
            let alpha = if ghost { 90 } else { 255 };
            let mut c = parse_color(&st.style.color);
            c.set_alpha(alpha as f32 / 255.0);
            if st.geometry.closure == strocasso_types::Closure::Closed {
                let fill_color = match &st.style.fill {
                    None => Some(c),
                    Some(f) if f == "none" => None,
                    Some(f) => {
                        let mut fc = parse_color(f);
                        fc.set_alpha(alpha as f32 / 255.0);
                        Some(fc)
                    }
                };
                if let Some(fc) = fill_color {
                    let mut fp = Paint::default();
                    fp.set_color(fc);
                    pm.fill_path(&path, &fp, FillRule::Winding, Transform::identity(), None);
                }
            }
            let mut sp = Paint::default();
            sp.set_color(c);
            let stroke = tiny_skia::Stroke {
                width: st.style.width as f32,
                line_cap: map_cap(st.style.cap),
                line_join: map_join(st.style.join),
                ..Default::default()
            };
            pm.stroke_path(&path, &sp, &stroke, Transform::identity(), None);
        }
    }

    /// 审稿 P8.1：渐进光栅——逐批绘制 stroke，每批回调部分帧 (drawn, total, png)。
    /// max_frames 节流帧数（编码成本）。返回最终整帧。过程帧非权威（不缓存，C-17）。
    pub fn render_progressive(
        &self,
        scene: &Scene,
        values: &BTreeMap<ElementId, Rect>,
        mode: RenderMode,
        max_frames: usize,
        mut on_frame: impl FnMut(usize, usize, Vec<u8>),
    ) -> Result<Vec<u8>, RenderError> {
        let w = scene.canvas.w as u32;
        let h = scene.canvas.h as u32;
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            return Err(RenderError::InvalidCanvas);
        }
        let mut pm = Pixmap::new(w, h).ok_or(RenderError::InvalidCanvas)?;
        pm.fill(Color::WHITE);
        match mode {
            RenderMode::Draft => {
                self.draw_elements(&mut pm, scene, values, false, mode);
            }
            RenderMode::Debug | RenderMode::Formal => {
                self.draw_elements(&mut pm, scene, values, true, mode);
                self.draw_elements(&mut pm, scene, values, false, mode);
            }
            _ => {}
        }
        let mut ordered: Vec<&strocasso_types::Stroke> = scene.strokes.values().collect();
        ordered.sort_by(|a, b| a.z.cmp(&b.z).then_with(|| a.id.cmp(&b.id)));
        let total = ordered.len();
        let batch = (total / max_frames.max(1)).max(1);
        for (i, st) in ordered.iter().enumerate() {
            self.draw_one_stroke(&mut pm, scene, st, mode);
            if (i + 1) % batch == 0 || i + 1 == total {
                if let Ok(bytes) = pm.encode_png() {
                    on_frame(i + 1, total, bytes);
                }
            }
        }
        pm.encode_png().map_err(|e| RenderError::Png(e.to_string()))
    }

    /// 墨迹覆盖率（computed，geometry_v1）。
    /// 墨迹覆盖率（computed，geometry_v1）。
    /// 非白像素计数：白底不透明（alpha=255），alpha>0 判据会恒计 1.0（潜在缺陷，
    /// 由 declared 样式测试暴露）。
    pub fn ink_coverage(&self, scene: &Scene) -> Result<f64, RenderError> {
        let pm = self.pixmap(scene, &BTreeMap::new(), RenderMode::LineOnly)?;
        let total = (pm.width() * pm.height()) as f64;
        let covered = pm
            .pixels()
            .iter()
            .filter(|p| p.red() < 255 || p.green() < 255 || p.blue() < 255)
            .count() as f64;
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
        let mut out = serde_json::Map::new();
        for st in scene.strokes.values() {
            if st.geometry.control_points.len() < 2 {
                continue;
            }
            // 单一事实源：与 kernel economy 推导共用 types::geometry_metrics。
            let m = geometry_metrics(&st.geometry, &scene.canvas);
            out.insert(
                st.id.to_string(),
                json!({
                    "closure_gap": m.closure_gap,
                    "arc_norm": m.arc_norm,
                    "curv_energy": m.curv_energy,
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

    /// 预览瘦身：最长边 ≤ max_px 的缩略图（双线性缩放）。
    fn raster_sized(
        &self,
        scene: &Scene,
        values: &BTreeMap<ElementId, Rect>,
        mode: RenderMode,
        max_px: Option<u32>,
    ) -> Result<Vec<u8>, String> {
        self.render_png_sized(scene, values, mode, max_px)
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

/// 缩略图缩放：最长边缩到 max_px（双线性；白底）。原图已 ≤max_px → 克隆原图。
fn scale_pixmap(src: &Pixmap, max_px: u32) -> Pixmap {
    let (w, h) = (src.width(), src.height());
    let longest = w.max(h);
    if longest <= max_px {
        return src.clone();
    }
    let s = max_px as f32 / longest as f32;
    let nw = ((w as f32 * s).round() as u32).max(1);
    let nh = ((h as f32 * s).round() as u32).max(1);
    let Some(mut out) = Pixmap::new(nw, nh) else {
        return src.clone();
    };
    out.fill(Color::WHITE);
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..Default::default()
    };
    out.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &paint,
        Transform::from_scale(s, s),
        None,
    );
    out
}

/// C-15：SVG 导出（导出半）。自生成干净 SVG：文本 XML escape、颜色白名单、
/// 无 script/外部引用/远程实体。确定性：元素 (z,id) 排序，stroke (z,id) 排序（审稿 P5.1）。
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
    let mut strokes: Vec<&strocasso_types::Stroke> = scene.strokes.values().collect();
    strokes.sort_by(|a, b| a.z.cmp(&b.z).then_with(|| a.id.cmp(&b.id)));
    for st in strokes {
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
        let color = validated_color(&st.style.color);
        let width = st.style.width;
        let fill = if st.geometry.closure != strocasso_types::Closure::Closed {
            "none".into()
        } else {
            match &st.style.fill {
                None => validated_color(&st.style.color),
                Some(f) if f == "none" => "none".into(),
                Some(f) => validated_color(f),
            }
        };
        let cap = match st.style.cap {
            Some(strocasso_types::LineCap::Round) => " stroke-linecap=\"round\"",
            Some(strocasso_types::LineCap::Square) => " stroke-linecap=\"square\"",
            _ => "",
        };
        let join = match st.style.join {
            Some(strocasso_types::LineJoin::Round) => " stroke-linejoin=\"round\"",
            Some(strocasso_types::LineJoin::Bevel) => " stroke-linejoin=\"bevel\"",
            _ => "",
        };
        out.push_str(&format!(
            "  <path d=\"{d}\" fill=\"{fill}\" stroke=\"{color}\" stroke-width=\"{width}\"{cap}{join}{opacity}/>\n"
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

/// 审稿 P5.1：线帽/连接映射（None = tiny-skia 默认，旧行为）。
fn map_cap(c: Option<strocasso_types::LineCap>) -> tiny_skia::LineCap {
    match c {
        Some(strocasso_types::LineCap::Round) => tiny_skia::LineCap::Round,
        Some(strocasso_types::LineCap::Square) => tiny_skia::LineCap::Square,
        _ => tiny_skia::LineCap::Butt,
    }
}

fn map_join(j: Option<strocasso_types::LineJoin>) -> tiny_skia::LineJoin {
    match j {
        Some(strocasso_types::LineJoin::Round) => tiny_skia::LineJoin::Round,
        Some(strocasso_types::LineJoin::Bevel) => tiny_skia::LineJoin::Bevel,
        _ => tiny_skia::LineJoin::Miter,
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
                style: StrokeStyle::default(),
                primitive: None,
                detached: false,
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

    pub(crate) fn strocasso_kernel_test_scene() -> Scene {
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

    /// 审稿 P2.5：declared 样式被渲染消费；默认 = 旧行为；确定性保持。
    #[test]
    fn declared_style_consumed_and_deterministic() {
        let r = HeadlessRenderer::new();
        let mut s = scene_with_stroke(Closure::Open);
        let ink_def = r.ink_coverage(&s).unwrap();
        {
            let st = s.strokes.get_mut(&StrokeId::from("st_1")).unwrap();
            st.style = StrokeStyle {
                color: "#ff0000".into(),
                width: 6.0,
                ..Default::default()
            };
        }
        let pm = r
            .pixmap(&s, &BTreeMap::new(), RenderMode::LineOnly)
            .unwrap();
        // 首段中点 (120,45) 必被 6px 红笔覆盖
        let p = pm.pixel(120, 45).expect("pixel in canvas");
        assert!(p.red() > 200 && p.green() < 100, "declared red: {p:?}");
        let ink_red = r.ink_coverage(&s).unwrap();
        assert!(ink_red > ink_def, "宽笔墨迹覆盖率更高");
        let a = r
            .render_png(&s, &BTreeMap::new(), RenderMode::LineOnly)
            .unwrap();
        let b = r
            .render_png(&s, &BTreeMap::new(), RenderMode::LineOnly)
            .unwrap();
        assert_eq!(a, b, "declared 样式不破坏确定性（C-10）");
    }

    /// C-15：SVG 导出消费 declared 样式；非法颜色白名单兜底。
    #[test]
    fn svg_export_declared_style_and_whitelist() {
        let mut s = scene_with_stroke(Closure::Open);
        {
            let st = s.strokes.get_mut(&StrokeId::from("st_1")).unwrap();
            st.style = StrokeStyle {
                color: "#FF0000".into(),
                width: 5.0,
                ..Default::default()
            };
        }
        let svg = export_svg(&s, &BTreeMap::new()).unwrap();
        assert!(
            svg.contains("stroke=\"#ff0000\""),
            "declared 颜色（小写化）"
        );
        assert!(svg.contains("stroke-width=\"5\""));
        {
            let st = s.strokes.get_mut(&StrokeId::from("st_1")).unwrap();
            st.style.color = "javascript:alert(1)".into();
        }
        let svg2 = export_svg(&s, &BTreeMap::new()).unwrap();
        assert!(svg2.contains("stroke=\"#e8e8e8\""), "白名单兜底");
        assert!(!svg2.contains("javascript"));
    }
}

#[cfg(test)]
mod fill_tests {
    use super::*;
    use strocasso_types::*;

    /// 审稿 P2.6：闭合 stroke 以 declared 颜色填充；SVG 同步。
    #[test]
    fn closed_stroke_filled_with_declared_color() {
        let r = HeadlessRenderer::new();
        let mut s = tests::strocasso_kernel_test_scene();
        s.strokes.insert(
            StrokeId::from("st_fill"),
            Stroke {
                id: StrokeId::from("st_fill"),
                geometry: Geometry {
                    kind: GeometryKind::Polyline,
                    control_points: vec![[0.2, 0.2], [0.8, 0.2], [0.8, 0.8], [0.2, 0.8]],
                    closure: Closure::Closed,
                },
                dynamics: Dynamics::default(),
                brush: Brush::default(),
                semantic_candidates: vec![],
                intent: StrokeIntent::default(),
                economy_cost: EconomyCost::default(),
                state: StrokeState::default(),
                layer: "content".into(),
                z: 0,
                parent: None,
                provenance: Provenance::default(),
                style: StrokeStyle {
                    color: "#0000ff".into(),
                    width: 2.0,
                    ..Default::default()
                },
                primitive: None,
                detached: false,
            },
        );
        let pm = r
            .pixmap(&s, &BTreeMap::new(), RenderMode::LineOnly)
            .unwrap();
        let p = pm.pixel(200, 150).expect("center pixel");
        assert!(p.blue() > 200 && p.red() < 100, "closed fill blue: {p:?}");
        let svg = export_svg(&s, &BTreeMap::new()).unwrap();
        assert!(svg.contains("fill=\"#0000ff\""), "SVG closed fill");
    }

    /// 审稿 P5.1：fill 与描边色分离——内部填充色 ≠ 边缘描边色。
    #[test]
    fn fill_separate_from_stroke_color() {
        let r = HeadlessRenderer::new();
        let mut s = tests::strocasso_kernel_test_scene();
        s.strokes.insert(
            StrokeId::from("st_sep"),
            Stroke {
                id: StrokeId::from("st_sep"),
                geometry: Geometry {
                    kind: GeometryKind::Polyline,
                    control_points: vec![[0.2, 0.2], [0.8, 0.2], [0.8, 0.8], [0.2, 0.8]],
                    closure: Closure::Closed,
                },
                style: StrokeStyle {
                    color: "#0000ff".into(),
                    width: 8.0,
                    fill: Some("#ff0000".into()),
                    ..Default::default()
                },
                ..stroke_defaults()
            },
        );
        let pm = r
            .pixmap(&s, &BTreeMap::new(), RenderMode::LineOnly)
            .unwrap();
        let center = pm.pixel(200, 150).expect("center");
        assert!(
            center.red() > 200 && center.blue() < 100,
            "fill red: {center:?}"
        );
        let edge = pm.pixel(80, 150).expect("left edge");
        assert!(
            edge.blue() > 200 && edge.red() < 100,
            "stroke blue: {edge:?}"
        );
        let svg = export_svg(&s, &BTreeMap::new()).unwrap();
        assert!(svg.contains("fill=\"#ff0000\"") && svg.contains("stroke=\"#0000ff\""));
    }

    /// 审稿 P5.1：fill="none" 只描边不填充；SVG 同步。
    #[test]
    fn fill_none_means_outline_only() {
        let r = HeadlessRenderer::new();
        let mut s = tests::strocasso_kernel_test_scene();
        s.strokes.insert(
            StrokeId::from("st_none"),
            Stroke {
                id: StrokeId::from("st_none"),
                geometry: Geometry {
                    kind: GeometryKind::Polyline,
                    control_points: vec![[0.2, 0.2], [0.8, 0.2], [0.8, 0.8], [0.2, 0.8]],
                    closure: Closure::Closed,
                },
                style: StrokeStyle {
                    color: "#0000ff".into(),
                    width: 2.0,
                    fill: Some("none".into()),
                    ..Default::default()
                },
                ..stroke_defaults()
            },
        );
        let pm = r
            .pixmap(&s, &BTreeMap::new(), RenderMode::LineOnly)
            .unwrap();
        let center = pm.pixel(200, 150).expect("center");
        assert!(
            center.red() > 250 && center.green() > 250 && center.blue() > 250,
            "no fill: {center:?}"
        );
        let svg = export_svg(&s, &BTreeMap::new()).unwrap();
        assert!(svg.contains("fill=\"none\""), "SVG fill none");
    }

    /// 审稿 P5.1：绘制顺序 = (z, id)，z 高者覆盖；缺省 z=0 退化为 id 序。
    #[test]
    fn z_order_overrides_id_order() {
        let r = HeadlessRenderer::new();
        let mut s = tests::strocasso_kernel_test_scene();
        // a_id 字典序在前但 z 低；z_id 字典序在后但 z 高 → 中心应为 z_id 颜色。
        for (id, z, color) in [("a_low", 0, "#ff0000"), ("z_high", 5, "#00ff00")] {
            s.strokes.insert(
                StrokeId::from(id),
                Stroke {
                    id: StrokeId::from(id),
                    geometry: Geometry {
                        kind: GeometryKind::Polyline,
                        control_points: vec![[0.2, 0.2], [0.8, 0.2], [0.8, 0.8], [0.2, 0.8]],
                        closure: Closure::Closed,
                    },
                    style: StrokeStyle {
                        color: color.into(),
                        width: 2.0,
                        ..Default::default()
                    },
                    z,
                    ..stroke_defaults()
                },
            );
        }
        let pm = r
            .pixmap(&s, &BTreeMap::new(), RenderMode::LineOnly)
            .unwrap();
        let p = pm.pixel(200, 150).expect("center");
        assert!(p.green() > 200 && p.red() < 100, "z_high on top: {p:?}");
        let svg = export_svg(&s, &BTreeMap::new()).unwrap();
        // SVG path 无 id 属性，用颜色出现顺序验证 (z,id) 排序：red(z0) 先 green(z5) 后。
        let red = svg.find("#ff0000").unwrap();
        let green = svg.find("#00ff00").unwrap();
        assert!(red < green, "SVG (z,id) 排序");
    }

    /// 审稿 P5.1：线帽/连接进 SVG。
    #[test]
    fn cap_and_join_in_svg() {
        let mut s = tests::strocasso_kernel_test_scene();
        s.strokes.insert(
            StrokeId::from("st_cap"),
            Stroke {
                id: StrokeId::from("st_cap"),
                geometry: Geometry {
                    kind: GeometryKind::Polyline,
                    control_points: vec![[0.1, 0.1], [0.5, 0.5]],
                    closure: Closure::Open,
                },
                style: StrokeStyle {
                    color: "#141414".into(),
                    width: 4.0,
                    cap: Some(LineCap::Round),
                    join: Some(LineJoin::Round),
                    ..Default::default()
                },
                ..stroke_defaults()
            },
        );
        let svg = export_svg(&s, &BTreeMap::new()).unwrap();
        assert!(svg.contains("stroke-linecap=\"round\""));
        assert!(svg.contains("stroke-linejoin=\"round\""));
    }

    /// 审稿 P8.1：渐进帧逐批增长，终帧 == 整帧渲染。
    #[test]
    fn p8_progressive_frames_grow_to_full() {
        let r = HeadlessRenderer::new();
        let mut s = tests::strocasso_kernel_test_scene();
        for i in 0..6 {
            let id = format!("st_{i}");
            s.strokes.insert(
                StrokeId::from(id.clone()),
                Stroke {
                    id: StrokeId::from(id.clone()),
                    geometry: Geometry {
                        kind: GeometryKind::Polyline,
                        control_points: vec![
                            [0.1 + 0.05 * i as f64, 0.1],
                            [0.2 + 0.05 * i as f64, 0.8],
                        ],
                        closure: Closure::Open,
                    },
                    style: StrokeStyle {
                        color: "#141414".into(),
                        width: 3.0,
                        ..Default::default()
                    },
                    ..stroke_defaults()
                },
            );
        }
        let mut frames = Vec::new();
        let final_png = r
            .render_progressive(&s, &BTreeMap::new(), RenderMode::LineOnly, 3, |d, t, b| {
                frames.push((d, t, b));
            })
            .unwrap();
        assert!(frames.len() >= 2, "多帧: {}", frames.len());
        assert!(frames.iter().all(|(_, t, _)| *t == 6));
        assert!(frames.windows(2).all(|w| w[0].0 < w[1].0), "drawn 递增");
        assert_eq!(frames.last().unwrap().0, 6);
        let full = r
            .render_png(&s, &BTreeMap::new(), RenderMode::LineOnly)
            .unwrap();
        assert_eq!(final_png, full, "渐进终帧 == 整帧");
    }

    /// 测试用 Stroke 中性默认（除 id/geometry/style/z 外）。
    fn stroke_defaults() -> Stroke {
        Stroke {
            id: StrokeId::from("_"),
            geometry: Geometry {
                kind: GeometryKind::Polyline,
                control_points: vec![[0.0, 0.0], [1.0, 1.0]],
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
}

#[cfg(test)]
mod glyph_tests {
    use super::*;
    use std::sync::Arc;
    use strocasso_fonts::InterMetrics;
    use strocasso_types::*;

    fn text_scene() -> (Scene, BTreeMap<ElementId, Rect>) {
        let mut s = tests::strocasso_kernel_test_scene();
        let el = Element {
            id: ElementId::from("t1"),
            kind: ElementType::Text,
            parent: None,
            layer: "content".into(),
            z: 0,
            semantic_role: "label".into(),
            role_description: None,
            style_resolved: BTreeMap::from([("font_size".to_string(), json!(40.0))]),
            theme_ref: None,
            payload: json!({"text": "HI"}),
            constraints: vec![],
            state: ElementState::Resolved,
            generated_from: None,
            detached: false,
            provenance: Provenance::default(),
        };
        s.elements.insert(el.id.clone(), el);
        let values = BTreeMap::from([(
            ElementId::from("t1"),
            Rect {
                x: 50.0,
                y: 50.0,
                w: 200.0,
                h: 60.0,
            },
        )]);
        (s, values)
    }

    fn dark_pixels(pm: &Pixmap) -> usize {
        pm.pixels()
            .iter()
            .filter(|p| p.red() < 128 && p.green() < 128 && p.blue() < 128)
            .count()
    }

    /// 内部区域（排除占位边框）：字形墨迹的真实判据。
    fn interior_dark(pm: &Pixmap) -> usize {
        let w = pm.width();
        pm.pixels()
            .iter()
            .enumerate()
            .filter(|(i, p)| {
                let x = *i as u32 % w;
                let y = *i as u32 / w;
                x > 55
                    && x < 245
                    && y > 55
                    && y < 105
                    && p.red() < 128
                    && p.green() < 128
                    && p.blue() < 128
            })
            .count()
    }

    /// 审稿 P2.7a：Formal 渲染真实字形（墨迹远超占位边框）；Draft/无源降级；确定性。
    #[test]
    fn formal_renders_latin_glyphs() {
        let (s, v) = text_scene();
        let with = HeadlessRenderer::new().with_glyphs(Arc::new(InterMetrics::new()));
        let without = HeadlessRenderer::new();
        let pm_g = with.pixmap(&s, &v, RenderMode::Formal).unwrap();
        let pm_p = without.pixmap(&s, &v, RenderMode::Formal).unwrap();
        assert!(
            interior_dark(&pm_g) > 100,
            "字形墨迹应在内部区域: {}",
            interior_dark(&pm_g)
        );
        assert_eq!(interior_dark(&pm_p), 0, "无源只有占位边框");
        let a = with.render_png(&s, &v, RenderMode::Formal).unwrap();
        let b = with.render_png(&s, &v, RenderMode::Formal).unwrap();
        assert_eq!(a, b, "字形渲染确定性（C-10）");
        let pm_d = with.pixmap(&s, &v, RenderMode::Draft).unwrap();
        assert_eq!(interior_dark(&pm_d), 0, "Draft 保持占位");
        let _ = dark_pixels(&pm_g);
    }

    /// CJK：notdef 1em 占位框（灰边），诚实降级而非乱码。
    #[test]
    fn cjk_notdef_placeholder_honest() {
        let (mut s, v) = text_scene();
        s.elements.get_mut(&ElementId::from("t1")).unwrap().payload = json!({"text": "中文"});
        let r = HeadlessRenderer::new().with_glyphs(Arc::new(InterMetrics::new()));
        let pm = r.pixmap(&s, &v, RenderMode::Formal).unwrap();
        let gray = pm
            .pixels()
            .iter()
            .filter(|p| p.red() > 100 && p.red() < 160 && p.green() > 100 && p.green() < 160)
            .count();
        assert!(gray > 50, "notdef 占位框存在");
    }
}

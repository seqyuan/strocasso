//! # strocasso-fonts
//!
//! 字体度量是 **Kernel 的同步依赖**（v0.6 §5.11）：`fit_content` 在提交时被求解器需要，
//! 不得依赖异步渲染服务。Render 复用同一实现。
//!
//! P3（ADR-0008）：`InterMetrics`（metrics_v1，ttf-parser + rustybuzz，Inter OFL 内嵌）；
//! `StubMetrics` 保留为诚实占位（测试/回退）。字体文件哈希入 `pinned_versions.font_files`（C-10）。

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextSize {
    pub w: f64,
    pub h: f64,
}

/// 度量接口（对象安全，kernel 持有 Arc<dyn FontMetrics>）。
pub trait FontMetrics: Send + Sync {
    fn version(&self) -> &str;
    fn measure(&self, text: &str, font_size: f64) -> TextSize;
    /// 字体 pin（C-10）：默认无文件（stub）；实装提供哈希清单。
    fn pin(&self) -> FontPin {
        FontPin {
            metrics_version: self.version().to_owned(),
            files: BTreeMap::new(),
        }
    }
}

/// 确定性占位度量：ASCII 0.6em，非 ASCII（含 CJK）1.0em，行高 1.2em。
/// **不是真实字体度量**——版本化标注，替换需重放回归。
pub struct StubMetrics;

impl FontMetrics for StubMetrics {
    fn version(&self) -> &str {
        "metrics_stub_v1"
    }
    fn measure(&self, text: &str, font_size: f64) -> TextSize {
        let em: f64 = text
            .chars()
            .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
            .sum();
        TextSize {
            w: em * font_size,
            h: 1.2 * font_size,
        }
    }
}

/// 字体 pin 清单（C-10）：文件路径 → sha256 + 度量实现版本。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FontPin {
    pub metrics_version: String,
    pub files: BTreeMap<String, String>,
}

/// Inter 可变字体（OFL-1.1，google/fonts 镜像，jsdelivr 下载）。
/// 内嵌 = 形态 A 单二进制自包含，无系统字体依赖；哈希见 assets/fonts/manifest.json。
const INTER_TTF: &[u8] = include_bytes!("../../../assets/fonts/InterVariable.ttf");

/// metrics_v1：Inter 默认实例（wght=400, opsz=14）。
/// 策略：覆盖字符段 rustybuzz shaping（kerning/liga 默认开启）；
/// 未覆盖字符（Inter 无 CJK）1.0em/字（fallback_v1，与 stub 约定一致，诚实声明）。
/// 行高 = (hhea ascender − descender + lineGap) / upem；多行 = 行数 × 行高。
pub struct InterMetrics;

impl Default for InterMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl InterMetrics {
    pub const VERSION: &'static str = "metrics_v1";
    pub const FONT_PATH: &'static str = "assets/fonts/InterVariable.ttf";

    pub fn new() -> Self {
        Self
    }

    fn face_line_height(face: &ttf_parser::Face, font_size: f64) -> f64 {
        let upem = f64::from(face.units_per_em());
        f64::from(face.ascender() - face.descender() + face.line_gap()) / upem * font_size
    }

    fn measure_line(face: &ttf_parser::Face, line: &str, font_size: f64) -> f64 {
        let upem = f64::from(face.units_per_em());
        let mut width = 0.0;
        let mut run = String::new();
        let mut run_covered = true;
        for c in line.chars() {
            let covered = face.glyph_index(c).is_some();
            if run.is_empty() {
                run_covered = covered;
            }
            if covered != run_covered {
                width += Self::run_width(&run, run_covered, upem, font_size);
                run.clear();
                run_covered = covered;
            }
            run.push(c);
        }
        if !run.is_empty() {
            width += Self::run_width(&run, run_covered, upem, font_size);
        }
        width
    }

    fn run_width(run: &str, covered: bool, upem: f64, font_size: f64) -> f64 {
        if !covered {
            // fallback_v1：未覆盖字符 1.0em（全角约定）。
            return run.chars().count() as f64 * font_size;
        }
        let face = rustybuzz::Face::from_slice(INTER_TTF, 0).expect("Inter face");
        let mut buf = rustybuzz::UnicodeBuffer::new();
        buf.push_str(run);
        let out = rustybuzz::shape(&face, &[], buf);
        let adv: i32 = out.glyph_positions().iter().map(|p| p.x_advance).sum();
        f64::from(adv) / upem * font_size
    }
}

impl FontMetrics for InterMetrics {
    fn version(&self) -> &str {
        Self::VERSION
    }

    fn measure(&self, text: &str, font_size: f64) -> TextSize {
        let face = ttf_parser::Face::parse(INTER_TTF, 0).expect("Inter parse");
        let lh = Self::face_line_height(&face, font_size);
        let mut max_w = 0.0f64;
        let mut n_lines = 0usize;
        for line in text.split('\n') {
            n_lines += 1;
            max_w = max_w.max(Self::measure_line(&face, line, font_size));
        }
        TextSize {
            w: max_w,
            h: lh * n_lines.max(1) as f64,
        }
    }

    fn pin(&self) -> FontPin {
        FontPin {
            metrics_version: Self::VERSION.to_owned(),
            files: BTreeMap::from([(
                Self::FONT_PATH.to_owned(),
                format!("{:x}", Sha256::digest(INTER_TTF)),
            )]),
        }
    }
}

// ---- 字形轮廓（审稿 P2.7a）：metrics → glyphs。Inter 已内嵌，渲染器经 types::GlyphSource 消费 ----

use strocasso_types::{GlyphSource, PathCmd, PlacedGlyph};

/// ttf-parser 轮廓收集：字体单位 → px，y 翻转（字体 y-up → 屏幕 y-down）。
struct OutlineCollector {
    scale: f64,
    cmds: Vec<PathCmd>,
}

impl ttf_parser::OutlineBuilder for OutlineCollector {
    fn move_to(&mut self, x: f32, y: f32) {
        self.cmds.push(PathCmd::MoveTo(
            f64::from(x) * self.scale,
            -f64::from(y) * self.scale,
        ));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.cmds.push(PathCmd::LineTo(
            f64::from(x) * self.scale,
            -f64::from(y) * self.scale,
        ));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.cmds.push(PathCmd::QuadTo(
            f64::from(x1) * self.scale,
            -f64::from(y1) * self.scale,
            f64::from(x) * self.scale,
            -f64::from(y) * self.scale,
        ));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.cmds.push(PathCmd::CubicTo(
            f64::from(x1) * self.scale,
            -f64::from(y1) * self.scale,
            f64::from(x2) * self.scale,
            -f64::from(y2) * self.scale,
            f64::from(x) * self.scale,
            -f64::from(y) * self.scale,
        ));
    }
    fn close(&mut self) {
        self.cmds.push(PathCmd::Close);
    }
}

impl InterMetrics {
    /// 覆盖段 shaping → 轮廓；未覆盖段逐字 1em notdef（fallback_v1，与度量约定一致）。
    fn flush_glyph_run(
        run: &str,
        covered: bool,
        face: &ttf_parser::Face,
        scale: f64,
        font_size: f64,
        out: &mut Vec<PlacedGlyph>,
    ) {
        if run.is_empty() {
            return;
        }
        if !covered {
            for _ in run.chars() {
                out.push(PlacedGlyph {
                    advance: font_size,
                    notdef: true,
                    cmds: vec![],
                });
            }
            return;
        }
        let rb = rustybuzz::Face::from_slice(INTER_TTF, 0).expect("Inter face");
        let mut buf = rustybuzz::UnicodeBuffer::new();
        buf.push_str(run);
        let shaped = rustybuzz::shape(&rb, &[], buf);
        for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
            if info.glyph_id == 0 {
                out.push(PlacedGlyph {
                    advance: font_size,
                    notdef: true,
                    cmds: vec![],
                });
                continue;
            }
            let mut coll = OutlineCollector {
                scale,
                cmds: vec![],
            };
            face.outline_glyph(ttf_parser::GlyphId(info.glyph_id as u16), &mut coll);
            out.push(PlacedGlyph {
                advance: f64::from(pos.x_advance) * scale,
                notdef: false,
                cmds: coll.cmds,
            });
        }
    }
}

impl GlyphSource for InterMetrics {
    fn glyph_outlines(&self, text: &str, font_size: f64) -> Vec<PlacedGlyph> {
        let face = ttf_parser::Face::parse(INTER_TTF, 0).expect("Inter parse");
        let scale = font_size / f64::from(face.units_per_em());
        let mut out = Vec::new();
        let mut run = String::new();
        let mut run_covered = true;
        for c in text.chars() {
            let covered = face.glyph_index(c).is_some();
            if run.is_empty() {
                run_covered = covered;
            }
            if covered != run_covered {
                Self::flush_glyph_run(&run, run_covered, &face, scale, font_size, &mut out);
                run.clear();
                run_covered = covered;
            }
            run.push(c);
        }
        Self::flush_glyph_run(&run, run_covered, &face, scale, font_size, &mut out);
        out
    }

    fn line_height(&self, font_size: f64) -> f64 {
        let face = ttf_parser::Face::parse(INTER_TTF, 0).expect("Inter parse");
        Self::face_line_height(&face, font_size)
    }
}

impl GlyphSource for StubMetrics {
    fn glyph_outlines(&self, _text: &str, _font_size: f64) -> Vec<PlacedGlyph> {
        vec![] // stub 无轮廓 → 渲染器落回占位框（诚实降级）
    }
    fn line_height(&self, font_size: f64) -> f64 {
        1.2 * font_size
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_deterministic() {
        let m = StubMetrics;
        let a = m.measure("图例 legend", 12.0);
        let b = m.measure("图例 legend", 12.0);
        assert_eq!(a, b);
        // 2 CJK + 1 space + 6 ascii = 2*1.0 + 7*0.6 = 6.2em
        assert!((a.w - 6.2 * 12.0).abs() < 1e-9);
        assert!((a.h - 14.4).abs() < 1e-9);
        assert_eq!(m.version(), "metrics_stub_v1");
    }
}

#[cfg(test)]
mod glyph_tests {
    use super::*;

    /// 审稿 P2.7a：拉丁轮廓实装；空格仅 advance；CJK notdef 1em（fallback_v1）；确定性。
    #[test]
    fn p27a_glyph_outlines_latin_and_cjk_fallback() {
        let m = InterMetrics::new();
        let g = m.glyph_outlines("A", 40.0);
        assert_eq!(g.len(), 1);
        assert!(g[0].advance > 0.0);
        assert!(!g[0].cmds.is_empty(), "拉丁字形有轮廓");
        assert!(!g[0].notdef);
        assert_eq!(g, m.glyph_outlines("A", 40.0), "确定性（C-10）");

        let sp = m.glyph_outlines(" ", 40.0);
        assert!(sp[0].advance > 0.0 && sp[0].cmds.is_empty() && !sp[0].notdef);

        let cjk = m.glyph_outlines("中文", 40.0);
        assert_eq!(cjk.len(), 2);
        assert!(cjk
            .iter()
            .all(|g| g.notdef && (g.advance - 40.0).abs() < 1e-9));

        let mix = m.glyph_outlines("A中", 40.0);
        assert_eq!(mix.len(), 2);
        assert!(!mix[0].notdef && mix[1].notdef);

        assert!(m.line_height(40.0) > 40.0);
        assert!(StubMetrics.glyph_outlines("A", 40.0).is_empty());
    }
}

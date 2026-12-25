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

    fn line_height(face: &ttf_parser::Face, font_size: f64) -> f64 {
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
        let lh = Self::line_height(&face, font_size);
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

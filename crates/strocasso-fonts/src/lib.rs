//! # strocasso-fonts
//!
//! 字体度量是 **Kernel 的同步依赖**（v0.6 §5.11）：`fit_content` 在提交时被求解器需要，
//! 不得依赖异步渲染服务。Render 复用同一实现。
//!
//! A0：`StubMetrics`（metrics_stub_v1，确定性占位）；Inter（OFL）入库后换 ttf-parser 实现，
//! 字体文件哈希入 `pinned_versions.font_files`（C-10）。见 open_questions #6。

use serde::{Deserialize, Serialize};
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

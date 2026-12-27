//! 渲染契约（types 层定义，kernel 与 render 共同依赖——避免 render ✗→ kernel 铁律自相矛盾）。

use crate::{ElementId, RenderMode, Scene};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// 布局属性（契约层）。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Attr {
    X,
    Y,
    W,
    H,
}

impl Attr {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "x" => Some(Self::X),
            "y" => Some(Self::Y),
            "w" => Some(Self::W),
            "h" => Some(Self::H),
            _ => None,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::W => "w",
            Self::H => "h",
        }
    }
}

/// 布局矩形（求解器输出 / 渲染输入）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

const OVERLAP_EPS: f64 = 1e-6;

impl Rect {
    pub fn get(&self, a: Attr) -> f64 {
        match a {
            Attr::X => self.x,
            Attr::Y => self.y,
            Attr::W => self.w,
            Attr::H => self.h,
        }
    }

    pub fn overlaps(&self, other: &Rect) -> bool {
        self.x < other.x + other.w - OVERLAP_EPS
            && other.x < self.x + self.w - OVERLAP_EPS
            && self.y < other.y + other.h - OVERLAP_EPS
            && other.y < self.y + self.h - OVERLAP_EPS
    }
}

/// Render 后端 trait：kernel 定义需求，render crate 实现，cli 装配。
/// Render 只做光栅 + computed 几何量，不产出 VisualDescription（C-17）。
pub trait RenderBackend: Send + Sync {
    fn computed(&self, scene: &Scene, values: &BTreeMap<ElementId, Rect>) -> Result<Value, String>;

    /// B0：Critic 需要光栅（PNG 字节，line_only 等模式）。默认不支持——
    /// 结构查询永不依赖此方法（C-03）；仅显式 critique 触发。
    fn raster(
        &self,
        _scene: &Scene,
        _values: &BTreeMap<ElementId, Rect>,
        _mode: RenderMode,
    ) -> Result<Vec<u8>, String> {
        Err("raster_not_supported".into())
    }

    /// 预览瘦身：`max_px` = 最长边像素上限（None = 原尺寸）。默认退化为 raster
    /// （mock/第三方后端无需实现缩放）。
    fn raster_sized(
        &self,
        scene: &Scene,
        values: &BTreeMap<ElementId, Rect>,
        mode: RenderMode,
        max_px: Option<u32>,
    ) -> Result<Vec<u8>, String> {
        let _ = max_px;
        self.raster(scene, values, mode)
    }

    /// C-15：SVG 导出（消毒）。默认不支持；实装在 render。
    fn export_svg(
        &self,
        _scene: &Scene,
        _values: &BTreeMap<ElementId, Rect>,
    ) -> Result<String, String> {
        Err("svg_export_not_supported".into())
    }
}

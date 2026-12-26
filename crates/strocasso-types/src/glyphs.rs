//! 字形轮廓契约（审稿 P2.7a）：fonts 实现，render 消费。
//! C-17：render 只依赖 types——轮廓接口必须在契约层。
//! 坐标约定：字形局部坐标，y 向下（屏幕系），原点 = 笔位（基线左端）。
//! geometry_v1 近似：忽略 shaping x/y_offset（Inter 拉丁基本文本罕见）；
//! 基线放置 y + font_size（与 SVG 导出约定一致）。

/// 轮廓路径命令（已缩放至 px，y 翻转）。
#[derive(Debug, Clone, PartialEq)]
pub enum PathCmd {
    MoveTo(f64, f64),
    LineTo(f64, f64),
    QuadTo(f64, f64, f64, f64),
    CubicTo(f64, f64, f64, f64, f64, f64),
    Close,
}

/// 单字形放置结果。
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedGlyph {
    /// 笔 advance（px）。
    pub advance: f64,
    /// 未覆盖字符（如 Inter 无 CJK）：渲染 1em 占位框（fallback_v1，诚实声明）。
    pub notdef: bool,
    /// 轮廓命令；空格等无轮廓字形为空（仅 advance）。
    pub cmds: Vec<PathCmd>,
}

/// 字形源（对象安全；render 持 Option<Arc<dyn GlyphSource>>）。
pub trait GlyphSource: Send + Sync {
    /// 单行文本 → 字形序列（shaping：kerning/liga 默认开启）。
    fn glyph_outlines(&self, text: &str, font_size: f64) -> Vec<PlacedGlyph>;
    /// 行高（px）。
    fn line_height(&self, font_size: f64) -> f64;
}

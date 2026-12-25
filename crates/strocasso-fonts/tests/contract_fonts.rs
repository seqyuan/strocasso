//! P3 字体实装契约测试（metrics_v1）。引用 C-10（pin/重放）+ v0.6 §5.11（同步依赖）。
//! 先红后绿：Inter 实装替换 StubMetrics；StubMetrics 保留为诚实占位（测试/回退）。

use strocasso_fonts::{FontMetrics, FontPin, InterMetrics, StubMetrics};

/// 确定性：同输入同输出；跨实例一致（重放前提，C-10）。
#[test]
fn p3_inter_deterministic() {
    let m1 = InterMetrics::new();
    let m2 = InterMetrics::new();
    for (text, fs) in [
        ("legend", 12.0),
        ("季度销量", 16.0),
        ("图例 legend", 12.0),
        ("", 12.0),
    ] {
        let a = m1.measure(text, fs);
        let b = m1.measure(text, fs);
        let c = m2.measure(text, fs);
        assert_eq!(a, b, "same instance: {text:?}");
        assert_eq!(a, c, "cross instance: {text:?}");
    }
}

/// ASCII 宽度合理区间（Inter 比例字体，非 stub 的固定 0.6em）。
#[test]
fn p3_inter_ascii_plausible() {
    let m = InterMetrics::new();
    let ts = m.measure("legend", 12.0);
    let em_sum = 6.0 * 12.0;
    assert!(ts.w > 0.3 * em_sum && ts.w < 1.0 * em_sum, "w={}", ts.w);
    assert!(ts.h > 1.0 * 12.0 && ts.h < 1.5 * 12.0, "h={}", ts.h);
    // 比例字体：iiii 窄于 WWWW。
    assert!(m.measure("iiii", 12.0).w < m.measure("WWWW", 12.0).w);
    // 字号线性缩放。
    let a = m.measure("legend", 12.0);
    let b = m.measure("legend", 24.0);
    assert!((b.w - 2.0 * a.w).abs() < 1e-6);
}

/// CJK 回退策略（Inter 无 CJK 字形）：未覆盖字符 1.0em/字（fallback_v1，与 stub 约定一致）。
#[test]
fn p3_inter_cjk_fallback() {
    let m = InterMetrics::new();
    let ts = m.measure("季度销量", 16.0);
    assert!((ts.w - 4.0 * 16.0).abs() < 1e-6, "4 CJK × 1em: w={}", ts.w);
    // 混排：CJK 段 1em + Latin 段 shaping。
    let mixed = m.measure("图例 legend", 12.0);
    assert!(mixed.w > 2.0 * 12.0, "至少 2em CJK: w={}", mixed.w);
    assert!(mixed.w < 2.0 * 12.0 + 7.0 * 0.7 * 12.0);
}

/// 多行：宽 = 最宽行；高 = 行数 × 行高。
#[test]
fn p3_inter_multiline() {
    let m = InterMetrics::new();
    let one = m.measure("bb", 12.0);
    let two = m.measure("a\nbb", 12.0);
    assert!((two.w - one.w).abs() < 1e-6);
    assert!((two.h - 2.0 * one.h).abs() < 1e-6);
}

/// 版本 + pin 清单（C-10）：manifest 与内嵌字体哈希一致（漂移即红）。
#[test]
fn p3_inter_version_and_pin_match_manifest() {
    let m = InterMetrics::new();
    assert_eq!(m.version(), "metrics_v1");
    let pin: FontPin = m.pin();
    assert_eq!(pin.metrics_version, "metrics_v1");
    let manifest_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/fonts/manifest.json"
    );
    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["metrics_version"], "metrics_v1");
    let files = manifest["files"].as_object().unwrap();
    assert_eq!(pin.files.len(), files.len());
    for (k, v) in &pin.files {
        let fname = k.rsplit('/').next().unwrap();
        assert_eq!(v, files[fname].as_str().unwrap(), "hash drift: {k}");
        assert_eq!(v.len(), 64);
    }
}

/// stub 保留：版本串诚实标注，pin 无文件。
#[test]
fn p3_stub_still_honest() {
    let s = StubMetrics;
    assert_eq!(s.version(), "metrics_stub_v1");
    assert!(s.pin().files.is_empty());
    // 实装与 stub 必须不同（否则实装无意义）。
    let a = InterMetrics::new().measure("legend", 12.0);
    let b = s.measure("legend", 12.0);
    assert_ne!(a.w, b.w);
}

# ADR-0008: P3 字体实装——Inter OFL 内嵌 + metrics_v1（ttf-parser/rustybuzz）

- 状态：已接受（2026-12，续接会话；P3 按"依次"执行）
- 上下文：A0 起字体度量为 StubMetrics（metrics_stub_v1，ASCII 0.6em/非 ASCII 1.0em 占位）。
  fit_content 在提交时需要同步度量（v0.6 §5.11，kernel 同步依赖）；C-10 要求 font_metrics
  与 font_files 哈希入 pinned_versions。open_questions #6 既定方向：Inter（OFL）。
- 决策：
  1. **字体文件**：InterVariable.ttf（google/fonts ofl/inter，jsdelivr CDN 下载——
     raw.githubusercontent 与 GitHub release assets 本机实测停滞，jsdelivr ~77KB/s 可用）。
     入 `assets/fonts/`（876576 字节，sha256 29160a80…）+ OFL.txt + manifest.json。
  2. **内嵌**：`include_bytes!` 编译期嵌入 fonts crate——形态 A 单二进制自包含，
     无系统字体/运行时文件依赖（headless 确定性精神延续）。manifest 与内嵌哈希一致性
     由契约测试强制（漂移即红）。
  3. **度量策略 metrics_v1**：Inter 默认实例（wght=400, opsz=14；variations 暂不暴露）。
     覆盖字符段 → rustybuzz shaping（kerning/liga 默认，script 自动推断）；
     未覆盖字符（Inter 无 CJK 字形）→ **1.0em/字 fallback_v1**（全角约定，与 stub 一致，
     诚实声明于文档/caveats）。行高 = (hhea ascender − descender + lineGap)/upem；
     多行 = 最宽行 × 行数行高。纯整数 advance + 末端 f64 除法 → 确定性。
  4. **pin 流**：FontMetrics trait 增 `pin()` 默认方法（stub 无文件）；InterMetrics 覆写
     返回哈希清单。Kernel 构造时从 fonts.pin() 建 PinnedVersions，CommitStore::new/append
     随每个 commit 记录（历史 commit 保留各自版本——重放审计）。
  5. **组合根切换**：cli/mcp 装配 InterMetrics；StubMetrics 保留（测试基准/诚实回退）。
     kernel/rest 测试仍可用 Stub（装配自由）。
  6. **迁移记录**：fit_content 场景 scene_hash 随 metrics 版本变化（w/h + metrics 串入
     style/constraint params → 内容投影）。回归测试断言 stub 与 Inter 的 scene_hash 不同。
     **影响面核实：eval fixtures 零 fit_content → A0.5 重放不受影响**；kernel 复合图表
     测试只断言相对约束，不受绝对尺寸影响。
- 理由：
  - Inter：OFL 许可、开源、比例字体质量高、可变字体单文件覆盖字重；google/fonts 镜像可信。
  - 内嵌 vs 运行时加载：单二进制分发（release.yml 打包）无需附带字体路径；876KB 代价可接受。
  - CJK fallback 1em：Inter 无 CJK 是事实；假装 shaping 出 CJK 宽度不诚实。全角 1em 是
     确定性约定，B3 可换 CJK 字体（Noto Sans SC）+ 多字体 pin——届时 metrics_v2。
- 代价：二进制 +876KB；CJK 文本宽度是约定非真实字形度量（文档声明）；可变字体实例
  固定（字重变化需求出现时再暴露 variations API + 版本升级）。
- 备选：运行时加载 assets/fonts（分发复杂化）；静态 Inter-Regular.ttf（release zip 33MB
  且 assets 通道停滞）；Noto Sans SC 全覆盖（文件 ~10MB+，初期收益不抵体积）。
- 验证：fonts 6 契约测试（确定性/ASCII 比例/CJK fallback/多行/pin-manifest 一致/stub 诚实）
  + kernel p3_fit_content_metrics_v1_and_pin（metrics 版本记录 + commit pin + scene_hash 迁移）。
  全套 85 绿。rustybuzz 0.20 API：UnicodeBuffer::push_str + shape 按值传 buffer（自动
  guess_segment_properties）。
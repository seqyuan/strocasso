# ADR-0007: 发布与文档站——ennote 模式矩阵发布 + MkDocs Material Pages

- 状态：已接受（2026-12，续接会话；用户指示参考 seqyuan/ennote .github 并以框架建 Pages）
- 上下文：P2 发布需要 tag 触发的自动二进制发布 + 文档站。repo-engineering §7 设计为
  cargo-dist 三平台 + checksums。实测 cargo-dist 二进制下载通道
  （objects.githubusercontent.com）本机停滞不可用，无法本地生成/验证其 workflow。
  兄弟仓库 seqyuan/ennote 已有生产验证的发布安全骨架与 MkDocs Material Pages 模式。
- 决策：
  1. **release.yml**：采纳 ennote 安全骨架——CI 绿门禁（tag SHA 须有绿色 CI push run，
     例外走仓库变量/dispatch 理由并入 release notes 审计）、tag ref 断言、tag==workspace
     版本校验、Sigstore keyless provenance 认证、SHA256SUMS、softprops gh-release
     （fail_on_unmatched_files）、action SHA 钉死。构建步骤为 cargo 矩阵
     （linux-gnu / macos x86_64+aarch64 / windows-msvc），打包二进制+双许可+README。
     **cargo-dist 延后**（通道可用后可重新评估；本 workflow 不依赖其运行时）。
  2. **pages.yml + MkDocs Material**：与 ennote 同框架。`manual/` 策展页，
     contracts/实验报告/ADR/部署经 mkdocs-include-markdown-plugin 拉取仓库源文件
     （单一事实源，不复制不漂移）；`mkdocs build --strict`（断链即失败）；
     官方 upload-pages-artifact + deploy-pages；路径过滤含 include 源。
  3. **secret-scan.yml**（gitleaks + SARIF）与 **dependabot.yml**（cargo + github-actions，
     weekly）沿用 ennote 模式。
  4. crates.io 初期 `publish=false`（workspace.package 继承，全部 13 crate）。
- 理由：
  - ennote 骨架经过真实事故淬炼（v0.15.0 红 CI 发布教训）；安全机制与语言无关，直接移植。
  - 手写矩阵完全可本地审查，不依赖下载通道；cargo-dist 的价值（installer/多格式）
    在单二进制 CLI 初期收益有限。
  - MkDocs Material 与 ennote 一致：用户已熟悉，python 现成，中文支持好，
     include 插件保住"schemas/文档单一事实源"精神。
- 代价：release.yml 手工维护（cargo-dist 升级红利暂不享受）；Pages 需仓库 Settings
  启用 GitHub Actions 源（用户操作）；站点 URL 暂定 seqyuan/strocasso（仓库名待用户确认，
  mkdocs.yml site_url/repo_url 与 Cargo.toml repository 需同步更新）。
- 备选：cargo-dist（下载通道不可用，延后）；VitePress/Docusaurus（需 node 生态，
  与 ennote 不一致，收益不抵切换成本）；mdBook（Rust 原生但主题/搜索/中文弱于 Material）。
## 修正案（v0.1.0 首次发布实测）

- macos-13 标签已退役（job 永久排队）；macOS runner 容量紧张时 queued job 被取消（零 steps）。
- 矩阵调整：macOS 双架构共用 macos-latest（ARM runner 交叉编译 x86_64-apple-darwin，
  纯 Rust 依赖可行）；macOS 标记 **optional**（continue-on-error），linux+windows 为必需
  （release job 显式断言）。缺失可选平台入 release notes 审计，后续版本补齐——
  runner 容量问题不阻塞发布，但缺失必须可见（不静默）。

## 修正案二（公版安装实测）

- v0.1.0 linux-gnu 产物在 glibc 2.28 主机无法运行（ubuntu-latest 构建链接 glibc ≥2.39）。
  安装回退：从同 tag 本地 `cargo build --release`（功能等价，非字节同一产物）。
- 根治方向：linux 目标改 musl 静态链接（x86_64-unknown-linux-musl；依赖全纯 Rust，
  无 C 构建脚本，可行性高）——v0.1.1 评估实施（open_questions #15）。

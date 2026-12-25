# Strocasso

[![CI](https://github.com/seqyuan/strocasso/actions/workflows/ci.yml/badge.svg)](https://github.com/seqyuan/strocasso/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/seqyuan/strocasso)](https://github.com/seqyuan/strocasso/releases)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](LICENSE-MIT)

面向 LLM/agent 的可操控构图系统：**带语义的约束事务状态机；渲染是查询函数，感知是证据函数。**

> **核心假设已实证**（A0.5）：盲 actor 仅凭结构化描述修复布局错误成功率 **96.7%**，零误判，描述信息增益 **+21.1pp**；比直写 SVG 基线高 30pp。视觉通道仅 +3.3pp——actor 可以盲，系统不盲。

## 文档导航

| 文档 | 内容 |
|---|---|
| [`contracts.md`](contracts.md) | **最高验收依据**：C-01…C-18 契约不变量 + 测试索引（全部绿） |
| [`docs/design-v0.7.md`](docs/design-v0.7.md) | 收敛稿：依赖图、验收矩阵、A0.5 最小内核范围、实现状态 |
| [`docs/design-v0.6.1.md`](docs/design-v0.6.1.md) | 设计理据与架构论述 |
| [`docs/repo-engineering.md`](docs/repo-engineering.md) | 语言选型（Rust）与仓库工程 |
| [`eval/results/a0_5_report.md`](eval/results/a0_5_report.md) | 证伪实验最终报告 |
| [`eval/results/b0_report.md`](eval/results/b0_report.md) | B0 校准：艺术线条 vs QuickDraw 域差 |
| [`api/mcp_tools.yaml`](api/mcp_tools.yaml) · [`api/cli.md`](api/cli.md) | 接口参考 |
| [`deploy/form_a.md`](deploy/form_a.md) | 形态 A 部署 |
| [`docs/adr/`](docs/adr/) | 决策记录 0001–0008 |

## 状态

v0.6.1 → A0 → A0.5（通过）→ A1a → A1b → A2 → v0.7 **全部完成**。
**85 测试绿 / 0 失败 / 0 ignored；18 条契约全部有绿测试。**
Track B **B0 测量层完成**（CLIP 内环 + VLM 外环 + 域差校准，ADR-0006）；B1+ 待启动，独立预算。
P2 发布工程本地就绪（release/pages/secret-scan/dependabot，ADR-0007）；待远程仓库创建与 push 授权。
P3 **字体实装完成**（Inter OFL 内嵌 + metrics_v1，ADR-0008）；StubMetrics 保留测试/回退。

## 快速开始

```bash
source ../bin/env.sh                      # Rust 工具链（大盘安装）
cargo test --workspace                    # 契约测试
cargo build -p strocasso-cli

target/debug/strocasso --store .strocasso init
target/debug/strocasso --store .strocasso serve        # MCP stdio（agent）
target/debug/strocasso --store .strocasso serve-http   # REST/WS + 画布（人）
```

## 架构（crate = 契约边界）

```text
types ← solver / fonts / evidence / gate ← kernel ← jobs ← mcp / rest ← cli
render ← types（kernel ✗→ render；RenderBackend trait 在 types）
```

形态 A 单二进制宿主多组件；拆服务 = trait 实现换 RPC，领域代码零改动。

## 仓库布局

```text
crates/        12 个 crate（types/solver/fonts/evidence/gate/kernel/render/jobs/mcp/rest/cli + xtask）
schemas/       由 types 经 schemars 生成（CI 校验漂移即红）
contracts.md   契约不变量
eval/          A0.5 协议 + harness + B0 校准（零依赖 Python）+ fixtures + 结果
sidecar/       B0 Critic 仪器（Python：CLIP 内环 + VLM 外环，ADR-0001/0006）
api/ deploy/   接口与部署参考
docs/          设计文档 + ADR
```

## 文档站（MkDocs Material，ADR-0007）

```bash
../bin/venv-docs/bin/mkdocs build --strict   # → _site/（本地预览：mkdocs serve）
```

push main 后由 `.github/workflows/pages.yml` 发布 GitHub Pages（需仓库 Settings → Pages → Source: GitHub Actions）。
策展页在 `manual/`；contracts/报告/ADR/部署经 include 插件拉取源文件（单一事实源）。

## 发布（tag 触发，ADR-0007）

`v*` tag → CI 绿门禁 + 版本校验 → cargo 三平台矩阵 → SHA256SUMS + Sigstore provenance → GitHub Release。
安全骨架移植自 seqyuan/ennote（红 CI 不得发布；例外入 release notes 审计）。crates.io 初期 publish=false。

## 许可

MIT OR Apache-2.0。

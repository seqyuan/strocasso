# 开发

## 门禁（每次实现后全套）

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings \
  && cargo test --workspace \
  && cargo run -p xtask -- schema-gen && git diff --exit-code schemas/ \
  && cargo run -p xtask -- dep-check
```

CI（`.github/workflows/ci.yml`）在 push/PR 时跑同一套；schemas 与 Rust 类型漂移即红（ADR-0002）；
依赖铁律违反即红（contracts.md）。

## 工作方式

- 小提交；每个契约点**先写测试再实现**（红→绿，ADR-0004）。
- 重要决策写 ADR；不确定处写 `open_questions.md` 并给最小默认。
- 不静默改设计；不新增组件/租户模型/轨道（除非 ADR + 确认）。

## 仓库布局

```text
crates/        12 crate（契约边界 = crate 边界）
schemas/       由 types 经 schemars 生成（勿手写）
contracts.md   契约不变量 C-01…C-18（最高验收依据）
eval/          A0.5 协议 + harness + B0 校准（零依赖 Python）+ 结果
sidecar/       B0 Critic 仪器（Python：CLIP 内环 + VLM 外环）
manual/        文档站策展页（本 Pages 站点）
api/ deploy/   接口与部署参考
docs/          设计文档 + ADR
```

## 测试分层

| 层 | 位置 | 内容 |
|---|---|---|
| 类型层 | `crates/strocasso-types/tests/` | canonical/四源/幂等键/状态机/重放策略/§8.3 熵公式（含 proptest） |
| 行为层 | `crates/strocasso-kernel/tests/` | C-03/04/05/06/07/08/11/12/13/14/15/16/17/18 + B0 critique 路径 |
| 端到端 | `crates/strocasso-cli/tests/`、`rest/tests/` | CLI 冒烟、MCP stdio、REST/WS 手势、B0 critique e2e |
| 实验 | `eval/harness/`、`eval/b0_calibration/` | A0.5 盲回路（stdlib）、B0 域差校准（stdlib） |

## 环境注意

- Rust 工具链装大盘（home 配额限制）；`source ../bin/env.sh` 激活；rsproxy 镜像。
- Python sidecar venv 与 HF 缓存均落大盘；home 零写入。
- reqwest 用 `rustls-tls`（系统无 OpenSSL 头文件）。
- 思考模型端点必须 `enable_thinking:false`。
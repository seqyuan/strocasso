# Strocasso

面向 LLM/agent 的可操控构图系统：**带语义的约束事务状态机；渲染是查询函数，感知是证据函数。**

- 设计文档：[`docs/design-v0.6.md`](docs/design-v0.6.md)
- 契约不变量（最高验收依据）：[`contracts.md`](contracts.md)
- 仓库工程设计：[`docs/repo-engineering.md`](docs/repo-engineering.md)
- 开放问题与最小默认：[`open_questions.md`](open_questions.md)

## 状态

| 里程碑 | 状态 |
|---|---|
| v0.6.1 契约一致性修订（文档 + contracts.md + 类型 + schema） | ✅ 完成 |
| A0 形态 A：solver / fonts / evidence / gate / kernel（10 行为契约绿） | ✅ 完成 |
| A0 形态 A：render / cli / mcp（A0 冒烟 + MCP 端到端绿） | ✅ 完成 |
| A0.5 盲回路证伪：T1=96.7% 增益+21.1pp，判定通过 | ✅ 完成 |
| A1a 内核深化（场景图/索引/寻址/图表展开/LOD，C-11 绿） | ✅ 完成 |
| A1b 接口按需（jobs/事件总线/REST/WS/手势 C-16/最小画布） | ✅ 完成 |
| A2（C-05 三分支/C-18 内容层回写/Gate 策略预授权/证据库文件实装） | ✅ 完成 |
| v0.7 文档收敛（contracts 引用化 + 依赖图 + 验收矩阵） | ⬜ |
| A1a 内核深化 / A1b 接口按需 | ⬜ |

## 快速开始

```bash
# 工具链（安装在大盘，避开 home 配额；见 docs/repo-engineering.md）
source ../bin/env.sh

cargo test --workspace          # 契约测试（类型层绿；行为层 ignored 待实现）
cargo run -p xtask -- schema-gen   # 从 Rust 类型生成 schemas/（单一事实源）
cargo run -p xtask -- dep-check    # 依赖铁律检查
```

## 架构边界（crate = 契约边界）

```text
types ← solver / fonts / evidence / gate ← kernel ← jobs ← mcp ← cli
render ← types, fonts（独立；kernel ✗→ render）
agent 只经 MCP/CLI 契约，与外部 actor 同权
```

形态 A 允许单二进制宿主多组件（进程可合，边界不可合）；拆服务 = 换 trait 实现为 RPC。

## 许可

MIT OR Apache-2.0（Rust 惯例双许可）。

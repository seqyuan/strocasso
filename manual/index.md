# Strocasso

**面向 LLM/agent 的可操控构图系统**：带语义的约束事务状态机。渲染是查询函数，感知是证据函数。

!!! quote "核心命题"
    约束即接口 · 渲染即查询 · 感知即证据 · 场景图为骨 · 稳定性优先 · 完成是模式

## 已实证的证据

| 实验 | 结论 |
|---|---|
| **A0.5 盲回路证伪**（通过） | 盲 actor 仅凭结构化描述修复布局错误：**96.7%** 成功率，零误判，信息增益 **+21.1pp**；比直写 SVG 基线高 30pp。视觉通道仅 +3.3pp——**actor 可以盲，系统不盲**。 |
| **B0 Critic 校准**（测量层验收） | CLIP 零样本内环 + VLM 外环；艺术线条 vs QuickDraw 域差已量化（同管线 248 样本）；确定性复核通过；测量不移动 head。 |

## 系统是什么

- **构图 = 约束事务**：LLM 提交 ops（元素/约束/笔画），Cassowary 增量求解，原子提交或结构化拒绝（conflicts + repair_options）。
- **commit DAG 是权威**：head CAS、分支/回滚/采纳、幂等键、乐观并发。渲染缓存与证据库都不是权威。
- **描述单源**：`describe` 由 Kernel 直接服务，结构查询永不被渲染/证据阻塞；测量与评审是外置证据，查询时 join，四源（computed/measured/judged/declared）不混写。
- **感知即证据**：Critic 内环（CLIP 零样本，廉价确定性）+ 外环（VLM 问卷，judged）+ 人工闸门；报告内容寻址存档，重放只取回。
- **形态 A 单二进制**：进程可合，边界不可合。拆服务 = trait 实现换 RPC，领域代码零改动。

## 快速开始

```bash
cargo build -p strocasso-cli
target/debug/strocasso --store .strocasso init
target/debug/strocasso --store .strocasso serve        # MCP stdio（agent 接入）
target/debug/strocasso --store .strocasso serve-http   # REST/WS + 画布（人机同编）
```

任何 MCP 客户端（pi/annovibe、workbuddy、Claude Desktop 等）经 `serve` 接入 6 工具面
（`apply_ops / query / branch_op / freeze / export / scene_info`）与 2 份文档资源
（`strocasso://docs/cookbook.md`、`strocasso://docs/mcp_tools.yaml`）。

## 深入

- [架构](architecture.md)：依赖铁律与 crate 边界
- [契约](contracts.md)：C-01…C-18 不变量（最高验收依据）
- [接口](api/cli.md)：CLI 与 [MCP 工具面](api/mcp.md)
- [实验](eval/a05.md)：[A0.5 证伪](eval/a05.md) 与 [B0 校准](eval/b0.md)
- [决策记录](adr.md)：ADR 0001–0007
- [部署](deploy.md) · [开发](development.md)

## 许可

MIT OR Apache-2.0。
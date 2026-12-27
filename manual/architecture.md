# 架构

收敛稿全文见仓库 [`docs/design-v0.7.md`](https://github.com/seqyuan/strocasso/blob/main/docs/design-v0.7.md)；设计理据见 `docs/design-v0.6.1.md`。本页是策展摘要。

## crate 依赖图（xtask dep-check 强制，仅生产依赖）

```text
                        ┌─────────────────┐
                        │ strocasso-types │  契约层：内容类型/canonical/事件/trait
                        └────────┬────────┘
          ┌──────────┬───────────┼───────────┬──────────┐
          ▼          ▼           ▼           ▼          ▼
       solver     fonts      evidence      gate     render
          └──────────┴───────────┼───────────┘          │
                                 ▼                      │
                              kernel ◀──────────────────┘  (render ✗→ kernel；
                                 │                          kernel ✗→ render，
                                 ▼                          RenderBackend trait 在 types)
                               jobs
                                 │
          ┌──────────────────────┼──────────────────────┐
          ▼                      ▼                      ▼
         mcp                   rest                    cli
   (agent 适配器)          (UI 适配器+画布)        (组合根，可装配全部)
```

## 依赖铁律（违反即 CI 红）

- `types` 无内部依赖；`solver/fonts/evidence/gate` 只依赖 types；`render` 只 types/fonts。
- `kernel` 白名单：types/solver/fonts/evidence/gate（✗→ render/jobs/mcp/rest）。
- `jobs` 只 types/kernel；`mcp` ✗→ render；agent ✗→ kernel 内部。
- 适配器（mcp/rest/cli）可装配 domain crate——**装配不是耦合，权威仍在 kernel**。
- dev/build 依赖不受铁律限制（测试装配自由）。

## 形态 A / B

形态 A：全部组件宿主于 `strocasso serve` / `serve-http` 单二进制（ADR-0003）。

```text
Reference Agent ──MCP stdio──▶ MCP Server ─┐
Canvas UI ──REST/WS──▶ REST Server ────────┼──▶ Kernel（权威 Scene/DAG）
CLI ──进程内──▶ 组合根 ────────────────────┘        │
                                    ┌───────────────┼───────────────┐
                                    ▼               ▼               ▼
                              Render Service   Critic Service   Diffusion Worker
                              (headless)       (Track B)        (Track B sidecar)
                                    └───────────────┼───────────────┘
                                                    ▼
                                     Object Storage / Evidence Store
```

拆服务 = trait 实现换 RPC，领域代码零改动。Critic/Diffusion 的 ML 实装在 Python sidecar
（ADR-0001/0006），Rust 侧仅 trait 边界——**进程可合，边界不可合**。

## 12 crates

| crate | 职责 |
|---|---|
| types | 契约类型：内容（无 measured 字段）/canonical_v1/事件/RenderBackend/CriticBackend/DiffusionWorker |
| solver | Cassowary 增量布局：优先级/stay/anchor/冲突诊断/环检测（solver_rules_v1） |
| fonts | FontMetrics：InterMetrics（metrics_v1，Inter OFL 内嵌，ttf-parser+rustybuzz）+ StubMetrics 回退 |
| evidence | 内容寻址证据库：put 不返回 CommitId（C-07 类型强制）/join 按当前指纹 |
| gate | 审批状态机 + 单次 token + agent 不可自签 + 策略预授权（C-08） |
| kernel | 场景权威：commit DAG/head CAS/apply_ops/幂等/describe 单源/图表展开/手势合并 |
| render | tiny-skia headless 确定性光栅 + computed 几何量（geometry_v1） |
| jobs | 长任务句柄 + 事件总线；变更型 job 三分支验证（C-05）；SidecarCritic 适配器 |
| mcp | rmcp 6 工具 + 文档资源（agent 适配器） |
| rest | axum REST/WS + 最小画布（UI 适配器） |
| cli | 组合根：init/apply/describe/render/critique/info/gate/serve/serve-http |
| xtask | schema-gen（schemas 单一事实源）+ dep-check（依赖铁律） |
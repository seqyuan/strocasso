# ADR-0003: 形态 A 单二进制，crate 边界不可合

- 状态：已接受
- 上下文：v0.5 禁"单体 agent 绘图平台"（状态与 actor 锁死在一个进程）；形态 A 需最快证伪。
- 决策：`strocasso serve` 单二进制宿主 kernel+render+mcp+gate stub，组件间为进程内 trait 实现。crate 依赖铁律由 xtask dep-check 强制（kernel ✗→ render 等）。将来拆服务 = trait 实现换 RPC，领域代码零改动。
- 判据：禁的是*状态权威与 actor 耦合*，不是进程数量。进程可合，边界不可合。

# ADR-0001: 系统语言选 Rust，研究/分析用 Python sidecar

- 状态：已接受（2026-12）
- 上下文：design-v0.6 的承重契约是确定性重放、契约即类型、ID 引用模型、headless 确定性渲染、长驻服务内核。
- 决策：Rust workspace 实现系统（types/solver/fonts/kernel/render/gate/evidence/jobs/mcp/agent/cli）；A0.5 实验分析与 Track B ML 研究用 Python，走 CLI/JSONL/job 契约边界。
- 理由：
  1. 无 fast-math/不重结合浮点/无 GC → 确定性重放可保证；tiny-skia/resvg 纯 Rust 渲染栈无 GPU/系统字体依赖。
  2. 契约可编译期强制：内容类型无 measured 字段、SourceTag 枚举、IdempotencyKey 三元组构造即绑定、MutationValidation 使静默提交不可表达。
  3. ID 引用数据模型 borrow-friendly（Scene 拥有 HashMap，ID 是键）。
  4. A0 生态全覆盖：cassowary、rmcp、rustybuzz/ttf-parser、clap、schemars。
- 代价：编译时间；冲突解释需自建（ADR 另立）；ML 生态弱 → sidecar 隔离。
- 备选：Python（确定性/契约弱）、Go（渲染栈需 cgo，破坏确定性）、TS（数值/求解弱）。详见 docs/repo-engineering.md §1。

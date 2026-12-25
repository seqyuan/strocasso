# ADR-0002: JSON Schema 从 Rust 类型生成（单一事实源）

- 状态：已接受
- 上下文：v0.6 交付物含 schemas/*.schema.json；手写 schema 与代码/文档三张皮是已知风险。
- 决策：`strocasso-types` 是唯一事实源；`schemars` derive + `xtask schema-gen` 生成 schemas/；CI `git diff --exit-code schemas/` 校验同步，漂移即红。
- 后果：schema 变更 = 类型变更 = 契约变更，需过契约测试与 contracts.md 编号引用。

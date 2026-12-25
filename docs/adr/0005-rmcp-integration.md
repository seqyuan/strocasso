# ADR-0005: MCP 用 rmcp 3.17；工具返回 JSON 文本；schemars 双版本共存

- 状态：已接受
- 上下文：rmcp 已演进至 3.17（API：`#[tool_router]`/`#[tool_handler]`/`Parameters<T>`）；其 schemars 为 1.x，本仓库 types 用 0.8。
- 决策：
  1. MCP 适配器用官方 rmcp（server + macros + transport-io），stdio 传输（形态 A）。
  2. 工具参数结构体在 mcp crate 内用 `rmcp::schemars::JsonSchema`（1.x）派生；内容类型 schema 仍由 types 的 0.8 生成——两版本共存，边界清晰。
  3. A0 工具返回 **JSON 文本**（`Result<String, String>`），错误为结构化 JSON 字符串（含 repair_options）。structured output（Json<T> + schema）待 A1b，避免跨版本 JsonSchema 约束。
  4. 长任务 A0 同步返回；Job 化在 A2（C-05）。query 的 render/critique/propose_strokes/job 在 A0 返回结构化 not_available_in_A0。
- 验证：cli/tests/mcp_smoke.rs 端到端（initialize → tools/list=6 → apply_ops committed → describe → scene_info）。

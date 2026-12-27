# MCP 工具面（6 工具 + 2 文档资源）

权威状态在 Kernel；MCP 是 agent 接口，不是唯一接口（REST/WS 给 UI，CLI 给 CI）。
机器可读定义：[`api/mcp_tools.yaml`](https://github.com/seqyuan/strocasso/blob/main/api/mcp_tools.yaml)。
错误为结构化 JSON（含 `repair_options`，C-14）。

- `tools/list` 内嵌完整 Op 联合 JSON Schema（schemars 自包含，**每个变体带 `examples`**）；
  **未知字段一律拒绝**（`deny_unknown_fields`，拼错字段名不会静默成功）。
- 所有工具都接受可选 `store` 参数（目标 store 目录；缺省=服务 `--store`；不存在/空目录自动
  init 新场景）——换图不必改 mcp.json 或重启服务。
- 宿主未加载 MCP 时的官方降级路径：`strocasso call <tool> --json '<args>'`（复用同一套处理器）；
  `strocasso selfcheck` 一次验证 store 可读/可写、MCP 装配、6 工具 + 2 资源、scene_info 可读。
- `resources/list` + `resources/read` 暴露两份文档（编译期嵌入二进制，无需访问仓库/网络）：
  - `strocasso://docs/cookbook.md`（作画 cookbook，text/markdown）
  - `strocasso://docs/mcp_tools.yaml`（本工具面参考，application/yaml）

```bash
strocasso serve --store <dir>    # MCP stdio
```

| 工具 | 说明 |
|---|---|
| `apply_ops` | 原子批量事务：diff + solver_facts + warnings + hints；retry-on-stale（非 rebase）；幂等键 (actor, scene, ops_hash)。`dry_run:true` 只校验+求解不提交；`preview_max_px` 缩略图；`preview_path` 预览落盘（不回 base64）；`store` 选 store |
| `query` | 结构查询永不阻塞渲染/证据（C-03）；critique 测量不移动 head（C-07）。`render{max_px?, path?}` 支持缩略图与落盘返回路径 |
| `branch_op` | 扁平参数（顶层 `branch_op` 标签，无嵌套 `op`）：branch / rollback（**撤销该 commit**，head := commit.parent）/ undo_last{steps?}（撤销最近 N 个 commit）/ redo（重放最近 rollback/undo_last，redo 栈持久化）/ adopt（闸门）/ diff |
| `freeze` | 感知冻结需 measured/judged 证据 report_id 或显式 override（审计）；declared-only 不得 freeze（C-12） |
| `export` | 闸门 op：agent 不可自签 token（C-08） |
| `scene_info` | head/branch/mode/layers/economy/dod（可带 `store`） |

## 编辑闭环 ops

`apply_ops` 的 Op 联合支持就地修整，不必整组回滚重画：

| op | 形状 | 说明 |
|---|---|---|
| `remove_stroke` | `{id}` | 删除笔触；引用它的约束一并清理，记入 `diff.removed` |
| `set_z` | `{id, z}` | 改绘制层级（stroke 或 element 皆可）；不改几何、不触发 detached |
| `set_stroke_style` | `{id, color?, width?, fill?, cap?, join?}` | 部分更新；`z` 不在此 op（用 `set_z`），写 z 会被未知字段校验拒绝 |
| `add_primitive` / `set_primitive` | `kind: circle\|ellipse\|rect`、`rot?` | 圆/椭圆/矩形展开为闭合 bezier；`rot` 单位度、屏幕顺时针为正；`rect` 的 `rx`/`ry` 为半宽/半高 |

绘制顺序 = `(z, id)`：`z` 大者后画；同 z 按 id 字典序。控制遮挡请用 `z`/`set_z`，不要靠 id 命名。

## 预览与干跑

- `apply_ops{ops, dry_run:true}`：在克隆工作副本上执行+求解（含图表展开），返回
  `{status:"dry_run", valid:true, diff, solver_facts, warnings, hints, head}`；不提交、
  不移动 head、不写去重表；拒绝契约（C-14）与提交路径一致。
- 预览体积控制：`preview_max_px`（最长边缩略图）或 `preview_path`（写 PNG 返回
  `preview_path`/`preview_bytes`，不回 base64）；`query{kind:"render", params:{path, max_px}}` 同权。

## query kinds

| kind | params | 返回 |
|---|---|---|
| `describe` | lod, include_computed, region? | VisualDescription（Kernel 单源） |
| `what_is_at` | x_norm, y_norm | 命中元素 |
| `explain_constraint` | id | 状态 + 解释 + repair_options |
| `list_unresolved` / `resolve` | — / text | 未决项 / 文本寻址 |
| `diff_commits` | a, b | 结构化 diff |
| `elements_in_region` / `children_of` | region / id | 空间/语义遍历 |
| `critique` | target, loop?, questions?, seed?, roles? | CriticReport 同步（内环廉价） |
| `request_critique` | target, loop?（缺省 outer）, questions? | `{job_id, poll}`（外环 VLM 异步） |
| `job` | id | `{job, result}` 轮询 |

## B0 Critic 仪器

- 内环：CLIP ViT-B/32 零样本（`line_only` 光栅 → role 分布 → 识别度 + §8.3 归一化熵），measured，可重算。
- 外环：VLM 结构化问卷（qwen4-max 视觉），judged，重放只取回。
- 触发策略：freeze 前 / suppress 内 / 里程碑 / 显式 request_critique；**普通编辑不触发 VLM**。
- 校准与 caveats：[B0 报告](../eval/b0.md)。
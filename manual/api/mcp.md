# MCP 工具面（6 端点）

权威状态在 Kernel；MCP 是 agent 接口，不是唯一接口（REST/WS 给 UI，CLI 给 CI）。
机器可读定义：[`api/mcp_tools.yaml`](https://github.com/seqyuan/strocasso/blob/main/api/mcp_tools.yaml)。
错误为结构化 JSON（含 `repair_options`，C-14）。

```bash
strocasso serve --store <dir>    # MCP stdio
```

| 工具 | 说明 |
|---|---|
| `apply_ops` | 原子批量事务：diff + solver_facts + warnings + hints；retry-on-stale（非 rebase）；幂等键 (actor, scene, ops_hash) |
| `query` | 结构查询永不阻塞渲染/证据（C-03）；critique 测量不移动 head（C-07） |
| `branch_op` | branch / rollback / adopt（闸门）/ diff |
| `freeze` | 感知冻结需 measured/judged 证据 report_id 或显式 override（审计）；declared-only 不得 freeze（C-12） |
| `export` | 闸门 op：agent 不可自签 token（C-08） |
| `scene_info` | head/branch/mode/layers/economy/dod |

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
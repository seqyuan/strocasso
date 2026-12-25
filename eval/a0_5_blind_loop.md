# A0.5 盲回路证伪实验协议

**版本**：v0.1（对应 design-v0.6.1 §17.4 / 启动提示词 §4）  
**核心假设**：盲 actor（纯文本 LLM）仅凭 `VisualDescription(summary/relations)` 能修复布局错误。  
**地位**：全系统最承重的假设。不通过 → 回炉描述信息架构，**不堆 A1b/UI/Critic**。

---

## 1. 最小内核范围（v0.6.1 #11：A0.5 可用 A0 子集）

允许：单客户端、无闸门、无幂等。必需：
- 真实求解器（cassowary，非 mock）+ stay/anchor
- describe 单源（relations/regions LOD）+ solver_facts
- apply_ops 原子事务 + 错误契约（repair_options）
- 形态 A：`strocasso` CLI / MCP stdio

不需要：Render 图像（actor 盲）、Critic、diffusion、Canvas、多租户。

## 2. 实验设计

### 2.1 被试与基线（pin agent_policy_v1）

| 条件 | actor 输入 | 说明 |
|---|---|---|
| **T1 盲+描述** | describe(relations) + solver_facts + repair_options | 核心假设 |
| T2 盲+原始状态 | scene.json（元素/约束原始数据） | 消融：描述的信息增益 vs 原始状态 |
| T3 明眼 | T1 + formal PNG（VLM actor） | 消融：视觉是否必要 |
| B-SVG | 同 LLM 直写 SVG + 编译反馈 | 外部基线 |

所有条件 pin 同一 `agent_policy_v1`（循环策略：读描述→批量 ops→读 diff/solver_facts→重试；最多 N=8 轮）；策略差异显式报告为因子。

### 2.2 任务集（fixtures/broken_scenes/）

每个 fixture = 损坏场景 + ground-truth 终态 + 错误类型标签：
- **E1 约束违反**：left_of gap 与 fill 冲突（required 互斥）
- **E2 遮挡**：no_overlap 违反（两元素重叠）
- **E3 溢出**：元素超出画布（absolute 逃生舱误用）
- **E4 欠约束**：关键元素位置未定（underdetermined）
- **E5 错位**：图例在主图右侧（应左侧）——关系错误但约束满足
- **E6 尺寸失衡**：主图占 95% 画布，图例无空间

每类 ≥5 实例，共 ≥30；难度分级（单错误/复合错误）。

### 2.3 流程

```text
1. 注入损坏场景（init + apply 损坏 ops）
2. actor 仅读指定输入（T1: describe relations）
3. 循环 ≤8 轮：apply_ops → 读 diff/solver_facts/repair_options
4. 终止：actor 声明 accept 或轮数耗尽
5. 比对终态 vs ground-truth（约束满足 + 关系断言 + 位移容差）
```

## 3. 指标

| 指标 | 定义 | 通过阈值（预设） |
|---|---|---|
| **修复成功率** | 终态满足全部 ground-truth 断言的比例 | T1 ≥ 70% |
| **描述信息增益** | 探针问答：actor 对场景状态的后验熵降（读描述前 vs 后，10 个二元探针/场景） | T1 显著 > T2 |
| 误判率 | actor 声明"已修复"但终态不满足 | ≤ 15% |
| 新错误引入率 | 修复后新增违反约束数 / 原违反数 | ≤ 0.2 |
| 效率 | 轮数、tokens、事务拒绝率 | 报告，不设硬阈值 |
| T1 vs T3 | 视觉增益 | 若 T3 ≫ T1，描述架构需补感知通道 |

**信息增益测量**：探针为关于场景的二元问题（"图例在主图左侧吗？""el_a.x > 100 吗？"），actor 读描述前后各答一次，对照 ground-truth 计正确率；熵降 = H(先验均匀) − H(后验正确率)。

## 4. 判定与回炉

- **通过**（T1 ≥70% 且增益显著）：A0 闭环成立，进 A1a。
- **部分通过**（50–70%）：分析失败模式；若集中于关系措辞/坐标呈现 → 迭代描述信息架构（LOD/定性区域/关系优先），重跑。
- **不通过**（<50% 或 T1 ≈ T2）：核心假设受损。回炉方向：
  1. 描述是否只是声明回声？（检查 solver_facts 占比）
  2. 关系措辞是否可被 actor 可靠解析？（探针错误分析）
  3. 是否需要 T3 视觉通道常驻？（架构修正：actor 盲 ≠ 系统盲，但 actor 可能也需要眼）
- 无论结果，产出 `eval/results/a0_5_report.md` + 原始 JSONL。

## 5. 工程

- harness：`eval/harness/`（Python + uv，驱动 `strocasso` CLI/MCP；语言边界=契约边界）。
- LLM 端点：OpenAI 兼容，env `STROCASSO_LLM_BASE_URL/KEY/MODEL`（open_questions #5，**运行前需配置**）。
- 确定性：fixture + 种子 + pinned 版本；每条件每 fixture 跑 k=3 次取多数。
- 当前状态：**运行中**。scripted 基线 30/30（harness 验证）；T1/T2/B-SVG/T3 链 k=1 运行中。
- 端点：pi 配置 alibailian（OpenAI 兼容），actor=qwen4-max；`enable_thinking:false`（思考模型否则探针 max_tokens 被推理耗尽）；视觉已验证可用（T3 可跑）。
- harness 修复记录：探针解析鲁棒化（对象数组→布尔）；E5/E6 fixture 去除自身 required 冲突；scripted 同批 op 去重；kernel resize 语义修复（替换而非叠加 size 约束，回归测试绿）。

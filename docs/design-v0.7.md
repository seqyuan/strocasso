# Strocasso 设计文档 v0.7（收敛稿）

**版本**：v0.7（文档收敛，基于 v0.6.1）  
**性质**：本稿只做收敛，**不新增组件、不新增租户模型、不新增轨道**。  
**规范性引用**：

| 文档 | 地位 |
|---|---|
| `contracts.md` | **最高验收依据**：C-01…C-18 契约不变量 + 测试索引（全部绿） |
| `docs/design-v0.6.1.md` | 设计理据与架构论述（v0.6 部署架构 + v0.6.1 契约清理） |
| `docs/adr/0001…0005` | 决策记录（语言/schemas 单源/形态 A 单二进制/测试骨架/rmcp） |
| `eval/a0_5_blind_loop.md` + `eval/results/a0_5_report.md` | 核心假设证伪实验协议与结果（**通过**） |
| `docs/repo-engineering.md` | 仓库工程与语言选型论证 |

设计关键词不变：约束即接口、渲染即查询、感知即证据、场景图为骨、索引为用、稳定性优先、事务回滚、双向寻址、成本预算、可测多义、局部 diffusion、完成是模式、过程可见性跨模式、内核服务化、单租户。

---

## 1. 实现状态（截至 v0.7）

**91 测试绿 / 0 失败 / 0 ignored；18 条契约全部有绿测试。** 40 commits（含 B0 测量层 + P3 字体 + P4 本地鲁棒性项 + 依赖审查）。

| 里程碑 | 状态 | 关键验证 |
|---|---|---|
| v0.6.1 契约清理 | ✅ | 11 条落到文档 + schema + 类型 |
| A0 形态 A 最小闭环 | ✅ | `cli::smoke`（布局/稳定/幂等/渲染）+ `cli::mcp_smoke`（stdio 6 工具端到端） |
| **A0.5 盲回路证伪** | ✅ **通过** | T1=96.7%（≥70%），信息增益 +21.1pp（>+10pp），零误判 |
| A1a 内核深化 | ✅ | C-11 图表展开/detached/placeholder；复合图表验收；寻址闭环；LOD |
| A1b 接口按需 | ✅ | C-16 手势合并；jobs/事件总线；REST/WS；最小画布 |
| A2 | ✅ | C-05 三分支+依赖闭包；C-18 内容层回写；Gate 策略预授权；FsEvidenceStore |
| v0.7 文档收敛 | ✅ | 本稿 + api/ + deploy/ |
| Track B B0 测量层 | ✅ | CLIP 零样本内环 + qwen4-max VLM 外环 + QuickDraw 域差校准（ADR-0006；eval/results/b0_report.md） |

### 1.1 诚实声明：stub 与未竟项

| 项 | 现状 | 后续 |
|---|---|---|
| 字体度量 | ✅ `InterMetrics`（metrics_v1，Inter OFL 内嵌，ttf-parser+rustybuzz，ADR-0008）；StubMetrics 保留测试/回退 | CJK 1em fallback 约定；variations 未暴露 |
| diffusion worker | `StubDiffusion`（确定性占位产物） | Track B GPU sidecar，走 `DiffusionWorker` trait |
| 元数据存储 | `state.json` + `gate.json`（原子 tmp+rename） | rusqlite head CAS + 内容寻址对象（存储契约已定义，v0.6 §5.5） |
| SVG 导出消毒 | ✅ 导入+导出全绿（C-15）：render::export_svg 消毒 + MCP/CLI 闸门导出 | — |
| A0.5 鲁棒性 | k=1、单模型（qwen4-max）、30 fixtures | k=3 多数表决 + 跨模型复现（可选） |
| 冲突诊断 | ✅ IIS v2（删除过滤，不可约子集；open_questions #3 关闭） | — |
| 依赖闭包 | ✅ 全传递闭包（BFS 不动点，与约束 ID 序无关） | — |
| Track B B0 | 测量层完成：CLIP 内环 + VLM 外环 + 域差校准；B1+ 未启动 | ADR-0006；eval/results/b0_report.md |

---

## 2. 依赖图

### 2.1 crate 级（xtask dep-check 强制，生产依赖）

```text
                        ┌─────────────────┐
                        │ strocasso-types │  契约层：内容类型/canonical/事件/diffusion trait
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
                                                    
   xtask ──→ types（schema-gen / dep-check）
```

**铁律**（违反即 CI 红）：
- `types` 无内部依赖；`solver/fonts/evidence/gate` 只依赖 types；`render` 只 types/fonts。
- `kernel` 白名单：types/solver/fonts/evidence/gate（✗→ render/jobs/mcp/rest）。
- `jobs` 只 types/kernel；`mcp` ✗→ render；`agent`（未来参考 agent crate）✗→ kernel 内部。
- 适配器（mcp/rest/cli）可装配 domain crate——装配不是耦合，权威仍在 kernel。
- dev/build 依赖不受铁律限制（测试装配自由）。

### 2.2 服务级（形态 B 拆分路径）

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

形态 A：以上全部宿主于 `strocasso serve` / `serve-http` 单二进制（ADR-0003：进程可合，边界不可合）。拆服务 = trait 实现换 RPC，领域代码零改动。

---

## 3. 验收矩阵

| 契约 | 不变量（摘要） | 绿测试 | 里程碑 |
|---|---|---|---|
| C-01 | 内容无 measured/confidence | types::c01 | v0.6.1 |
| C-02 | 四源不混写 | types::c02 | v0.6.1 |
| C-03 | describe 单源+降级 | kernel::c03 | A0 |
| C-04 | 证据内容哈希匹配+freeze 校验 | types::c04 + kernel::c04 | A0/A2 |
| C-05 | 变更型 job 三分支+闭包+重验 | kernel::c05 + jobs::mutation_smoke | A2 |
| C-06 | 幂等键三元组语义 | types::c06 + kernel::c06 | A0 |
| C-07 | 测量不移动 head | kernel::c07 | A0 |
| C-08 | 闸门闭环+策略预授权 | types::c08 + gate::c08×2 + kernel::c08 | A0/A2 |
| C-09 | 单租户≠单用户 | 架构约束（无租户字段/隔离层） | 持续 |
| C-10 | canonical+pin+重放三分 | types::c10×2 + solver::c10 + proptest | A0 |
| C-11 | 图表展开/detached/placeholder | kernel::c11 + a1a_composite | A1a |
| C-12 | declared-only 不得 freeze | kernel::c12 | A0 |
| C-13 | stay 稳定性 | solver::c13×3 + kernel::c13 | A0 |
| C-14 | 错误契约+环检测 | solver::c14×2 + kernel::c14 | A0 |
| C-15 | 导入消毒（导出消毒待 SVG 导出） | kernel::c15 | A0 |
| C-16 | 手势合并 | kernel::c16 + rest::rest_smoke | A1b |
| C-17 | 权威边界/缓存非权威 | dep-check + kernel::c17 | A0 |
| C-18 | diffusion 内容层回写 | kernel::c18 | A2 |

里程碑验收（非契约）：A0 冒烟 ✅ · A0.5 判定通过 ✅ · A1a 复合图表 ✅ · A1b 人机同编（REST 手势+WS）✅ · A2 stale 产物存档 ✅。

---

## 4. A0.5 独立最小内核范围

**核心假设**：盲 actor 仅凭 `VisualDescription(summary/relations)` 能修复布局错误。

### 4.1 最小必需（A0 子集即可）

- 真实 cassowary 求解器 + stay/anchor（**非 mock**）
- describe 单源（relations/regions LOD）+ solver_facts
- apply_ops 原子事务 + 错误契约（repair_options）
- 形态 A 接入（CLI 或 MCP stdio）

### 4.2 允许省略

单客户端、**无闸门、无幂等**、无 Render 图像、无 Critic、无 diffusion、无 Canvas、无多租户。

### 4.3 判定记录（首轮，k=1）

| 条件 | 成功率 | 误判 | 信息增益 |
|---|---|---|---|
| T1 盲+描述 | **96.7%** | 0% | **+21.1pp** |
| T2 原始状态 | 93.3% | 6.7% | +11.1pp |
| T3 明眼 | 100% | 0% | +21.3pp |
| B-SVG | 66.7% | 0% | — |

**判定：通过**（T1≥70% 且增益>+10pp）。视觉仅 +3.3pp → "actor 盲、系统不盲"成立。
失败模式 E4_00（欠约束修复引入冲突）→ hints 引导已实装（`a1a_underdetermined_hints`）。

### 4.4 复现

```bash
source ../bin/env.sh && cargo build -p strocasso-cli
cd eval/harness
python3 run.py --condition scripted          # harness 验证（30/30）
python3 run.py --condition T1 --k 3          # 鲁棒性 pass（需 LLM 端点，见 open_questions #5）
python3 compare.py                           # 跨条件汇总与判定
```

不通过时的回炉方向见 `eval/a0_5_blind_loop.md` §4（描述回声检查/关系措辞/视觉通道）。

---

## 5. Track B 准入（不阻塞于 A，独立预算）

- **B0 闸门**：Critic Service（识别模型内环 + VLM 外环 + 人工闸门）+ 证据库契约（内容寻址/judged 存档，**已实装** FsEvidenceStore）+ 校准集（QuickDraw 域差）。B0 未验收前 B1+ 不得宣称感知指标。
  **状态：B0 测量层已验收**（eval/results/b0_report.md）：域差已量化（艺术 vs QuickDraw 同管线）、确定性复核通过、caveats 齐备、测量不移动 head。B1+ 可引用感知指标，**须带报告 caveats（recognizability_floor 按角色校准，不可用全局阈值）**。
- B1：Prior 引擎 T1 模板 + T2 检索+变形 + 成本预算 + suppress 优化器（**变更型 job 通道已就绪**，C-05）。
- B2：T3 生成优化（Python sidecar，可微渲染+识别损失）+ ghost/underdrawing 美学。
- B3：人工评估 + 成本权重校准 + 语料增长 + 先验偏见审计。
- 解耦规则不变：B 验收不依赖 A 产品指标；A 硬指标不覆盖 B；共享内核变更双轨回归但不阻塞 B。

---

## 6. v0.6.1 → v0.7 变更说明

仅收敛，无新增：
1. 契约论述从设计文档**抽取至 contracts.md**（本稿引用，不重复）。
2. 新增依赖图（§2）与验收矩阵（§3）。
3. A0.5 最小内核范围独立成节（§4），含判定记录与复现命令。
4. 实现状态与 stub/未竟项诚实声明（§1.1）。
5. 补齐 api/（mcp_tools.yaml、cli.md）与 deploy/form_a.md。
6. 不新增组件、不新增租户模型、不新增轨道。

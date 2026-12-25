# LLM 可操控构图系统设计文档

**版本**：v0.4（思辨修订稿，基于 v0.3 评审）  
**定位**：面向普通大语言模型的通用构图/绘图辅助系统  
**核心命题**：LLM 不擅长精确坐标与一次性全局规划，擅长意图表达、关系声明、逐步试探与文本读取。系统把“构图”定义为：**带语义的约束事务状态机；渲染是它的查询函数，感知是它的证据函数**。

**v0.4 修订主轴**：
1. **完成是模式，过程可见性是跨模式属性**：production 默认 accept，但也可保留 ghost/underdrawing/archive；exploration 不自动冻结。
2. **感知即证据，不是测量主义**：感知决策必须引用 `measured/judged` 或显式 override；探索阶段 `declared-only` 合法但不得 freeze；`declared` 是意图，不是证据。
3. **识别度下限是任务级可选 DoD**：Track A 可设；Track B 默认不设单一阈值，改用“测量报告 + 多义保留率 + 人工/评审判断”。
4. **双轨解耦**：B 验收不依赖 A 产品指标；A 硬指标不覆盖 B；共享内核变更双轨回归，但不阻塞 B 研究节奏。
5. **Critic 是证据不是真理**：廉价识别器内环，VLM 外环；多评审交叉、人工抽检、仪器版本可重放；Track B 早期接受“测量不完美但可审计”。
6. **A0.5 证伪实验加描述信息增益指标**：用最小真实求解器，避免 mock 过度简化导致 false negative。
7. **逃生舱中性记录但监控**：`absolute()`、`propose_points()` 合法低摩擦；不作为错误指标，但与结果质量做相关性分析。
8. **成本函数校准前只做相对比较**：Track A 不把成本预算当硬验收；Track B 标注 `uncalibrated`。
9. **多义语义分离**：`plausibility` 是独立可信度，`ambiguity_entropy` 是识别模型分布熵；描述中 `declared/measured/judged` 分区呈现。
10. **保留 v0.3 工程纠偏**：场景图为骨、索引为用、stay 稳定性、分层 Prior、成本预算、commit DAG、错误契约、6 端点工具面。

---

## 0. 摘要

现有 SVG、matplotlib、MATLAB 图形系统均默认“人类是精确构造者”：坐标是主要接口，渲染是编辑之后的终态，隐式状态依赖调用顺序。LLM 是“逐步试探的意图表达者”：空间推理弱、需要即时反馈、会犯错、会回滚、依赖显式上下文。

本系统不把 LLM 当作“渲染器”，而把它当作**构图意图的规划者**。系统维护显式场景状态（场景图 + 约束集 + Stroke + 图层）、commit DAG 与派生空间索引；LLM 通过意图级原语操作状态，通过渲染查询读取结构化视觉描述。

v0.4 的诚实化修正：

- **actor 可以盲，系统不能盲**：描述优先呈现求解器事实与证据事实，而不是声明的回声。
- **但测量不是审美本身**：Critic 报告是证据，不是真理；探索阶段允许 `declared-only` 假设，只是不得据此 freeze。
- **工程轨道不绑架研究轨道**：Track A 可独立交付；Track B 有独立验收与预算。
- diffusion 仅作为局部渲染器，不接管全局结构。

设计关键词：**约束即接口、渲染即查询、感知即证据、场景图为骨、索引为用、稳定性优先、事务回滚、双向寻址、成本预算、可测多义、局部 diffusion、完成是模式、过程可见性跨模式**。

---

## 1. 背景与问题

### 1.1 现有系统底层假设

| 系统 | 权威表示 | 主要接口 | 隐含假设 | 对 LLM 的失配 |
|---|---|---|---|---|
| SVG | XML 文档树 | 坐标/属性 | 编写者已知最终画面 | 需全局规划、无查询接口、隐式继承 |
| matplotlib | 对象树 + 状态机 | 命令序列 | 用户给数据、库管美学 | 调用顺序依赖、布局事后调整、错误延迟 |
| MATLAB 图形 | 句柄对象 | 句柄属性 | 交互式探索 | 句柄状态隐含、无事务语义 |
| 全图 T2I | 像素/潜变量 | 提示词 | 一次生成可接受 | 结构不可控、元素不可编辑、过程不可审计 |
| LLM 直写 SVG/代码 | 文本程序 | 坐标/代码 | 编译错误即反馈 | 反馈不含感知信息；空间计算仍压给 LLM |

### 1.2 核心失配

1. **坐标是主要接口**：LLM 被迫做不擅长的精确空间计算。
2. **渲染是终态**：LLM 无法“边想边看”，错误累积到渲染才暴露。
3. **隐式状态**：CSS 继承、当前 axes、句柄栈不在 LLM 显式上下文中。
4. **无事务语义**：改坏只能重来，试错成本高。
5. **文本表示与视觉表示割裂**：LLM 说的词无法精确对应画面元素。
6. **线条被当作几何路径**：现有系统不表达动作先验、经济性、多义、重描、留白。
7. **反馈无新信息**：若描述只是声明的回声，回路退化为自我认证。感知属性必须由独立证据源产出。

### 1.3 与既有工作的关系

| 既有工作 | 本系统吸收什么 | 本系统不同在哪 |
|---|---|---|
| Cassowary 增量约束求解 | 优先级 + stay 约束 + 增量求解 | 面向意图原语封装，冲突解释返回 LLM |
| Vega-Lite 声明式图表语法 | 图表元素直接采纳其子集为 payload | 图表只是元素类型之一，统一进事务/寻址 |
| SketchRNN / CLIPasso / DiffSketching | 笔画生成与“可微渲染+视觉损失”优化思路 | 生成器降级为可替换 Prior 引擎的一层，不拥有全局结构 |
| QuickDraw 识别模型 / CLIP | 廉价识别度与多义熵测量 | 作为 Critic 组件常驻回路，而非离线评估 |
| 无障碍树（accessibility tree） | “构图的屏幕阅读器表示”信息架构 | 描述关系优先、定性区域、分级 LOD |

---

## 2. 设计目标与非目标

### 2.1 目标

- 普通文本 LLM 可通过意图与关系完成构图，不依赖视觉能力（**actor 盲，系统不盲**）。
- 每个视觉元素可语义寻址、视觉寻址、可 diff、可回滚。
- 渲染是推理循环内建查询，返回图像 + 结构化视觉描述；感知量由 Critic 测量并带来源标签。
- 编辑保持布局稳定：最小变更，不重排未触碰的内容。
- 支持“先固定画框 → 粗层轮廓 → 自适应细化 → 局部精修”的生成过程。
- 支持擦除/添加/替换/冻结/分支/采纳等编辑原语。
- diffusion 只在局部需要写实合成或背景修复时介入。
- 过程可复现（种子 + 模型版本固定）、可审计、可人机接力。
- Stroke 级手势线条：动作先验、成本预算、可测多义、ghost/重描、留白与未决状态。
- “简单线条”是受控简化：成本函数 + 可选识别度下限约束下的优化，不是低分辨率或风格滤镜。
- **v0.4**：过程可见性跨 production/exploration；探索阶段 `declared-only` 合法但不得 freeze。

### 2.2 非目标

- 不做像素级专业绘画软件替代品。
- 不追求一次提示生成最终成品。
- 不要求 LLM 直接写 SVG path 或 matplotlib 代码（但保留中性逃生舱）。
- 不把 diffusion 全图生成作为主路径。
- 不强制四叉树；空间索引是实现细节，可替换。
- 不把“毕加索式简化”实现为“无思考模式”；简化必须是高承诺压缩。
- 不产出无来源的感知数字；`tension: 0.78` 这类伪精度被禁止。
- **v0.4**：不把“测量”当作唯一审美裁判；不把 Track B 降级为 Track A 的附属。

### 2.3 双轨范围与解耦规则

| 轨道 | 内容 | 性质 | 依赖 |
|---|---|---|---|
| **Track A** | 图表、示意图、布局、编辑、事务、人机协作 | 工程，可客观评估 | 无感知依赖 |
| **Track B** | 表现性极简线条、手势、多义、ghost 美学 | 研究，需感知证据 | Critic 栈（B0）先行 |

**解耦规则**：
- 两轨共享 Scene/事务/求解器内核；B 的美学词汇不得进入 A 的验收标准。
- **B 的验收不依赖 A 的产品指标；A 的硬指标不覆盖 B。**
- 共享内核变更需双轨回归，但回归不阻塞 B 的研究节奏；B 有独立预算与里程碑。
- B0 未验收前，B1+ 不得宣称任何感知指标；Track A 交付不等待 Track B。

---

## 3. 设计原则

1. **约束即接口，不是坐标**：LLM 声明关系，求解器算坐标。
2. **渲染即查询，不是终态**：`render()` 返回图像与结构化视觉描述。
3. **感知即证据，不是测量主义**：每个感知量标注来源 `measured:<仪器版本>` / `judged:<评审模型/人>` / `declared:<actor>` / `computed:<公式版本>`。决策若依据感知量，须引用 `measured/judged` 或显式 override；`declared` 是意图，不是证据。
4. **反馈信息公理**：反馈价值 = 其中包含 actor 尚不知道的信息量。描述优先呈现求解器事实与证据事实，而非声明回声。
5. **状态即画布，不是文档**：显式场景状态 + commit DAG；主题解析为显式值。
6. **场景图为骨，索引为用**：语义层级（组/父子）是权威结构；空间索引派生、可重建、不作为身份。
7. **稳定性优先**：已求解坐标自动生成弱 stay 约束；编辑遵循最小变更；显式 `anchor` 提升为强 stay。
8. **擦除与添加统一于事务与遮罩**：意图层区分，底层共享求解/inpainting 机制。
9. **完成是模式，过程可见性跨模式**：`production` 默认 accept，但可保留 ghost/archive；`exploration` 保留假设、不自动合并。ghost 与 process archive 不是 exploration 专属。
10. **双向寻址**：语义描述 ↔ 元素 ID ↔ 视觉区域，可互相解析。
11. **逃生舱中性但可监控**：`absolute()`、`propose_points()` 合法且低摩擦；按结果质量评估，不作为错误指标；长期依赖进入 warnings 与相关性分析。
12. **过程可审计**：每次操作有事务、diff、受影响区域、provenance、种子、模型版本。
13. **局部 diffusion，不做全局失控**：遮罩来自元素边界、索引区域或用户指定。
14. **手脑分离，手有回退**：动作先验由分层 Prior 引擎提供；词表外有明确降级路径，系统不死锁。
15. **少不是空，是抑制；抑制是优化**：成本函数计量；识别度下限是可选约束，不是全局验收。
16. **多义可测但不强求**：声明候选是意图，测量熵是证据；冻结多义需依据（测量报告或显式人工 override）。
17. **错误可见**：ghost 是场景内容，process archive 是过程证据，二者与 commit 历史正交。
18. **观看者完成需验收，但验收标准因轨而异**：留白、不闭合、图底歧义是合法输出；Track A 用任务级识别度下限；Track B 用测量报告 + 多义保留率 + 人工/评审判断。

---

## 4. 核心概念与术语

| 术语 | 定义 |
|---|---|
| Scene | 当前构图状态的权威表示：场景图、元素、约束、Stroke、图层、主题、预算、head commit、mode |
| Scene Graph | 语义层级权威：组/父子关系，不透明 ID；与空间位置解耦 |
| Spatial Index | 派生空间索引（四叉树或 R-tree）：服务 affected_regions、命中测试、LOD、遮罩；按需重建，不是身份 |
| Element | 可渲染元素：形状、文本、图表（声明式 payload）、图像、光栅层、组 |
| Stroke | 手势线条：几何 + 动作动力学 + 声明候选 + 测量报告 + 成本 + 状态 |
| Stroke Prior Engine | 分层笔画引擎：参数模板 / 检索+变形 / 生成优化；版本化、可替换、有回退 |
| Constraint | 关系约束：left_of、align_top、gap、fill、center_in、no_overlap、must_not_occlude 等；带优先级 |
| Stay Constraint | 自动生成的最小变更约束：保持已求解坐标不变，弱优先级；anchor 提升为强 |
| Layer | 显式有序图层：background / content / annotation / process；元素有 layer + z |
| SemanticTag | 语义标签：role（本体词表内）、description（自由文本回退）、provenance |
| Transaction | 原子操作单元：base/result commit、diff、受影响区域、拒绝时含冲突解释与修复建议 |
| Commit DAG | 版本模型：commit 含 parents、branch、scene_hash、种子；分支/采纳/重放的基础 |
| RenderQuery | 渲染查询：模式、区域、分辨率、LOD、是否返回描述 |
| VisualDescription | 结构化视觉描述：关系优先、定性区域、归一化坐标、求解器事实、证据事实、来源标签 |
| Perceptual Critic | 感知证据组件：识别模型 + VLM 评审 + 人工闸门；产出 CriticReport |
| CriticReport | 证据报告：方法、版本、种子、问题、分数、置信度、区域；是证据不是真理 |
| Recognizability | 识别度：目标 role 的识别概率 / VLM 判读；任务级可选下限 |
| Measured Ambiguity | 可测多义：识别模型在候选 role 分布上的归一化熵 |
| Economy Cost | 几何成本函数：控制点数 + 归一化弧长 + 曲率能量；预算按成本计 |
| Placeholder | 占位符：语义角色 + 提示 + 待定内容 + hint_size |
| Freeze / Accept | 显式冻结/接受：将状态标记为决策；production 中 accept 即 freeze |
| Exploration Mode | 探索模式：保留多分支，不自动冻结，不自动合并；任务级超时 + 人工闸门 |
| Ghost | 被擦除/重描的线条痕迹，场景内容，process 图层可渲染 |
| Process Archive | 追加-only 过程证据库：ghost 痕迹归档，回滚不丢失 |
| Provenance | 操作来源：actor、时间、tx、理由、先验版本、种子、模型版本、Critic 报告引用 |
| Definition of Done | 任务级完成定义：约束满足 + 可选识别度下限 + 显式 accept/freeze + 证据要求 |

---

## 5. 系统架构

```text
┌──────────────────────────────────────────────────────────────┐
│ Actor LLM（纯文本，盲）                                        │
│ 意图 → 批量事务 → 读描述/证据 → 下一步                          │
└──────────────────────────────────────────────────────────────┘
        │ apply_ops / query / branch_op / freeze / export
        ▼
┌──────────────────┐
│ Tool Layer (MCP) │  少量端点，批量 op，结构化错误+修复建议
└──────────────────┘
        │
        ▼
┌──────────────────┐     ┌──────────────────┐
│ Transaction Mgr  │────▶│ Scene State      │
│ commit DAG/分支  │     │ 场景图+约束+Stroke │
│ 乐观并发/闸门    │     │ +图层+主题+预算    │
└──────────────────┘     └──────────────────┘
        │                        │
        ▼                        ├───────────────┐
┌──────────────────┐             ▼               ▼
│ Constraint Solver│     ┌──────────────┐ ┌──────────────────┐
│ Cassowary 式     │     │ Spatial Index│ │ Stroke Prior     │
│ 优先级+stay      │     │ 派生/可重建  │ │ Engine（分层）   │
│ 增量/冲突解释    │     │ 四叉树|R-tree│ │ 模板/检索/生成   │
└──────────────────┘     └──────────────┘ └──────────────────┘
        │                        │               │
        └────────────┬───────────┴───────────────┘
                     ▼
             ┌──────────────┐      图像      ┌──────────────────┐
             │ Renderer     │───────────────▶│ Perceptual Critic│
             │ 多模式渲染   │                │ 识别模型+VLM+人工│
             │ +Description │◀───────────────│ → CriticReport   │
             └──────────────┘  证据回写(带来源)└──────────────────┘
                     │
             ┌──────────────┐
             │ Diffusion    │  局部 inpainting / 墨迹纸面
             │ Local Render │  种子+模型版本固定
             └──────────────┘
```

要点：
- **图像有消费者**：Critic 与人。actor 只读文本。
- **证据回写**：CriticReport 中的测量值写入 Stroke/Element 的 `measured` 字段，带来源标签，进入后续描述。
- **Critic 调用有触发策略**（§8.4），不是每次事务都跑。
- **Critic 是证据不是真理**：多评审交叉、人工抽检、仪器版本可重放。
- 工具层通过 MCP 或等价协议暴露；LLM 只选工具、填参数、读结果、决定下一步。

---

## 6. 数据模型

### 6.1 Scene

```json
{
  "scene_id": "s_001",
  "head": "cm_0042",
  "branch": "main",
  "canvas": {"w": 1200, "h": 800, "unit": "px"},
  "mode": "production",
  "process_visibility": {"ghost": "hidden_in_formal", "archive": "always"},
  "layers": ["background", "content", "annotation", "process"],
  "elements": {},
  "strokes": {},
  "constraints": {},
  "themes": {"default": {"resolved_at": "cm_0001"}},
  "economy": {"global_cost_budget": null, "region_budgets": {}},
  "spatial_index": {"kind": "quadtree", "rebuilt_at": "cm_0042"},
  "semantic_index": {},
  "process_archive": "archive/s_001.jsonl",
  "dod": {"recognizability_floor": null, "required_constraints": [], "evidence_required": false}
}
```

- **`process_visibility` 跨模式存在**：production 也可选择保留 ghost/archive；不是 exploration 专属。
- **`dod.recognizability_floor` 是可选**：Track A 可设；Track B 默认 null，改用证据报告 + 人工/评审判断。

### 6.2 Commit（版本模型）

```json
{
  "commit_id": "cm_0043",
  "parents": ["cm_0042"],
  "branch": "main",
  "tx_id": "tx_019",
  "scene_hash": "sha256:...",
  "seeds": {"jitter": 1234, "prior": 1234, "diffusion": null},
  "pinned_versions": {"prior": "hand_v3.1", "recognizer": null, "diffusion": null}
}
```

- 版本是 **DAG**，不是线性整数；每分支有 head。
- 重放一致 = 同日志 + 同种子 + 同 pinned 版本 → 同 scene_hash。

### 6.3 Element

```json
{
  "id": "el_legend_01",
  "type": "group|shape|text|chart|image|raster_layer",
  "parent": "g_root",
  "layer": "content",
  "z": 3,
  "semantic_role": "legend",
  "role_description": null,
  "style_resolved": {"fill": "#333", "font": "Inter-12"},
  "theme_ref": "default",
  "payload": {"chart_spec": null, "text": null, "data": null},
  "constraints": ["c_001", "c_002"],
  "state": "resolved",
  "measured": {},
  "provenance": {"tx": "tx_019", "actor": "llm"}
}
```

- **主题显式化**：`style_resolved` 是提交时解析后的值；描述中呈现解析值，无运行时隐式继承。
- **图表元素**：`payload.chart_spec` 采纳 Vega-Lite 子集，不手工摆刻度。
- **文本元素**：字体度量服务提供确定性尺寸；`fit_content` 依赖它。

### 6.4 Stroke

```json
{
  "id": "st_012",
  "geometry": {"type": "bezier", "control_points": [[0.31, 0.22], "..."], "closure": "open"},
  "dynamics": {
    "speed_profile": "fast_start_slow_end",
    "pressure_profile": "taper",
    "jitter": 0.3,
    "breaks": [0.42, 0.71],
    "retrace": true,
    "overshoot": 0.1
  },
  "brush": {"prior": "hand_v3.1", "seed": 1234},
  "semantic_candidates": [
    {"role": "back_contour", "plausibility": 0.62},
    {"role": "arm_axis", "plausibility": 0.55}
  ],
  "intent": {"tension": "taut", "economy": "high", "ambiguity": "high"},
  "measured": {
    "ambiguity_entropy": 0.91,
    "recognizability": {"target_role": "seated_person", "p": 0.78},
    "recognizer": "sketchclf_v2",
    "judged_by": null,
    "at_commit": "cm_0042"
  },
  "economy_cost": {"total": 1.8, "n_ctrl": 6, "arc_norm": 0.31, "curv_energy": 0.44},
  "state": "hypothesis|resolved|ghost|frozen|deprecated",
  "layer": "content",
  "z": 2,
  "parent": "g_figure",
  "provenance": {"prior": "hand_v3.1", "tx": "tx_021", "actor": "llm", "tier": "retrieval"}
}
```

要点：
- `semantic_candidates` 是**声明**，`plausibility` 为独立可信度（非分布，不要求和为 1）。
- `measured` 是**证据**，由 Critic 写入，带仪器版本与 commit；无测量则为空，描述中显示 `not_measured`。
- `intent.tension` 是声明意图（`taut|relaxed|...`），不存储无来源的张力数值；几何代理量单独报告。
- 几何坐标由 Prior 引擎/求解器产生；LLM 通过逃生舱 `propose_points` 提供控制点时同样合法。
- **`plausibility` 与 `ambiguity_entropy` 不混写**：前者是声明可信度，后者是识别模型分布熵。

### 6.5 Constraint

```json
{
  "id": "c_001",
  "type": "left_of",
  "subject": "el_legend_01",
  "object": "el_plot_area",
  "params": {"gap": 12, "align": "top"},
  "priority": "required|strong|medium|weak",
  "stay": false,
  "status": "satisfied|violated|conflicted",
  "provenance": {"tx": "tx_019"}
}
```

### 6.6 Transaction

```json
{
  "tx_id": "tx_019",
  "actor": "llm",
  "intent": "在左侧添加图例，主图保持不动",
  "ops": [{"op": "add_element", "...": "..."}, {"op": "set_constraint", "...": "..."}],
  "base_commit": "cm_0042",
  "result_commit": "cm_0043",
  "status": "committed|rejected",
  "diff": {"added": ["el_legend_01"], "moved": [], "affected_regions": ["left_band"]},
  "rejection": {"conflicts": ["c_007"], "explanation": "...", "repair_options": ["..."]}
}
```

- 默认**多 op 一事务**，减少往返。
- 拒绝是原子的：场景不变，返回冲突解释与修复建议（错误契约见 §10.4）。

### 6.7 VisualDescription（v0.4）

```json
{
  "render_id": "r_101",
  "commit": "cm_0043",
  "mode": "draft|formal|debug|summary|line_only|ambiguity_overlay|underdrawing",
  "lod": "relations|regions|full",
  "layout_summary": "图例位于主图左侧，间距12px；主图占画布中央约70%，位置未变",
  "elements": [
    {
      "id": "el_legend_01",
      "role": "legend",
      "layer": "content",
      "z": 3,
      "region_qualitative": "left_band",
      "bbox_norm": [0.03, 0.08, 0.18, 0.30],
      "bbox_px": [40, 60, 180, 220],
      "visibility": "visible",
      "occlusion": "none",
      "constraint_status": "satisfied",
      "state": "resolved"
    }
  ],
  "strokes": [
    {
      "id": "st_012",
      "declared_candidates": ["back_contour", "arm_axis"],
      "measured_ambiguity": 0.91,
      "measurement_source": "measured:sketchclf_v2",
      "closure_gap": 0.12,
      "cost": 1.8,
      "state": "hypothesis",
      "evidence_status": "measured|judged|declared_only|not_measured"
    }
  ],
  "solver_facts": {"violated": [], "underdetermined": ["el_legend_01.height"], "moved_by_solver": []},
  "economy": {"budget": 12.0, "spent": 7.4, "remaining": 4.6, "calibration": "uncalibrated"},
  "unresolved": [{"id": "ph_data", "kind": "placeholder"}],
  "warnings": ["st_012 ambiguity not yet frozen", "declared-only branch"],
  "metric_sources": {
    "ambiguity_entropy": "measured:sketchclf_v2",
    "closure_gap": "computed:geometry_v1",
    "tension": "declared:llm"
  },
  "affected_regions": ["left_band", "center"]
}
```

信息架构规则：
1. **关系优先**：`layout_summary` 用自然语言关系与定性区域。
2. **归一化坐标为主**，px 为辅。
3. **分级 LOD**：`relations` → `regions` → `full`，按 token 预算自动降级。
4. **求解器事实与证据事实分区呈现**；`declared/measured/judged` 不混写。
5. 每次事务后自动返回轻量 `affected_regions + solver_facts`。
6. **`evidence_status` 显式标注**：`declared_only` 可用于探索，但不得作为 freeze 依据。

### 6.8 CriticReport

```json
{
  "report_id": "cr_007",
  "commit": "cm_0043",
  "method": "recognizer|vlm|human",
  "instrument": "sketchclf_v2 | vlm_x | user",
  "seed": 1234,
  "questions": ["能否读出坐着的人？", "st_012 可读为哪些角色？"],
  "answers": [
    {"target": "scene", "recognizability": {"seated_person": 0.78}},
    {"target": "st_012", "role_distribution": {"back_contour": 0.44, "arm_axis": 0.39, "other": 0.17}}
  ],
  "derived": {"ambiguity_entropy_norm": 0.91},
  "confidence": 0.8,
  "regions": ["center"],
  "caveats": ["recognizer domain shift vs artistic strokes", "single instrument"]
}
```

- **报告是证据不是真理**：`caveats` 必填；重要决策多评审交叉。
- Track B 早期允许 `confidence` 较低，但必须可审计、可重放。

---

## 7. 操作原语与 API

### 7.1 工具面（MCP，6 个端点）

```text
apply_ops(intent, ops[], base_commit?, mode_hint?) -> tx_result
    # 批量事务；乐观并发：base_commit 不匹配则拒绝+rebase指引
query(kind, params) -> result
    # kind: render | describe | resolve | what_is_at | explain_constraint
    #       | list_unresolved | list_ambiguities | propose_strokes | critique
    #       | diff | scene_info | list_layers
branch_op(op, params) -> result
    # op: branch | adopt_branch | cherry_pick | rollback | diff_commits
freeze(targets[], reason, evidence?) -> tx_result
    # production 中 accept 是 freeze 的别名；exploration 中需 evidence 或人工确认
export(format, gate_token?) -> artifact
    # SVG | PNG | scene.json | commit_log.jsonl | process_archive.jsonl
scene_info() -> head, branch, mode, budget, dod, layers, process_visibility
```

设计理由：~35 个独立工具会推高工具选择错误率；合并为少量端点 + op 联合，默认批量，错误结构化并附修复建议。

### 7.2 构图 op（apply_ops 内）

```text
add_element(type, role, anchor?, size?, style?, parent?, layer?, payload?)
remove_element(id, mode="semantic|visual")        # 硬删除需闸门
replace_element(id, new_spec)
set_style(id, style_patch)                        # 直接操作，解析后显式存储
set_semantic_role(id, role, description?)         # 词表外 role 走 description 回退
move(id, relative_to, dx_norm, dy_norm)           # 相对微调，生成弱约束
resize(id, w?, h?, fit?)
set_layer(id, layer) / raise(id) / lower(id)
group(ids[], role?) / ungroup(group_id)
annotate(target, text, anchor?)
set_constraint(subject, type, object?, params, priority?)
remove_constraint(id)
anchor(id)                                        # stay 提升为 strong
align(ids[], mode) / distribute(ids[], axis, gap?)
set_theme(theme_spec)                             # 全场景重解析，diff 可见
placeholder(role, hint, region?, hint_size?)
set_mode("production|exploration", dod?)
set_process_visibility({"ghost": "...", "archive": "..."})
accept(targets[]) / freeze(targets[], reason) / unfreeze(id)
```

### 7.3 Stroke op

```text
propose_strokes(intent, region, budget?, ambiguity?, prior?, tier?)   # query，无状态变更
    -> candidates[]（含 feasibility、cost 预估、tier、seed）| fallback_suggestion
gesture(role, target, economy?, ambiguity?, closure?, break?, retrace?, ghost?)
    -> stroke_id
add_stroke(candidate_id)
propose_points(role, region, control_points[])     # 逃生舱：合法，中性记录，长期依赖进 warnings
adjust_stroke(id, hint="肩部更松|整体收紧|端点延伸")
redraw(id, variant="looser|tighter|broken")
suppress_detail(region, cost_budget, keep_roles?, recognizability_floor?)
    -> 优化结果：保留/ghost/合并清单 + 证据报告；Track A 不作硬验收
allow_ambiguity(id, candidates[])                  # 声明意图
freeze_ambiguity(id, chosen_role, evidence?)       # 需测量报告或显式 override+理由
erase_to_ghost(id)                                 # 状态→ghost，同时写入 process_archive
promote_ghost(id) / archive_ghosts(region?)
set_stroke_budget(region, max_cost, max_count?)    # 主预算按成本；校准前标注 uncalibrated
set_hand_prior(prior_id, seed?)
request_critique(targets[], questions[])           # query，触发 Critic（§8.4）
```

### 7.4 查询

```text
render(mode, region?, resolution?, lod?, include_description=true) -> image? + VisualDescription
describe(region?, lod?, filter={role?, state?}) -> VisualDescription
resolve(description_text) -> ids + bboxes
what_is_at(x_norm, y_norm) -> id + role + bbox
explain_constraint(id) -> status + explanation + repair_options
list_unresolved(region?) / list_ambiguities(region?, measured_only?)
critique(targets[], questions[]) -> CriticReport
diff(commit_a, commit_b) -> structured_diff
```

### 7.5 约束语言

```text
left_of / right_of / above / below (subject, object, gap?, align?)
align_top / align_left / center_in
fill(parent) / fit_content / no_overlap(ids[]) / must_not_occlude(a, b)
relative_to(target, dx, dy)
absolute(x, y, w, h)          # 逃生舱，标记 absolute_override=true，中性评估
```

**表达式文法**：
- 数值 + 单位：`12px`、`70%canvas`、`0.7*parent.w`
- 运算：`+ - * /`，操作数限于数值、单位量、`element.attr` 引用
- 引用图必须无环（提交时 DAG 检查）
- `fit_content`：文本→字体度量；stroke→几何 bbox；chart→spec 内在尺寸；placeholder→`hint_size` 或默认
- 优先级：`required > strong > medium > weak`；stay 默认 weak，anchor 后 strong

---

## 8. 渲染即查询，感知即证据

### 8.1 渲染模式

| 模式 | 用途 | 输出 |
|---|---|---|
| `draft` | 早期结构检查 | 线框 + 语义标签 + 占位符 |
| `formal` | 正式视觉 | 完整渲染图像 |
| `debug` | 约束/遮挡/边界框 | 叠加约束可视化、bbox、z-order |
| `summary` | 不产生图像 | 纯文本结构化描述 |
| `diff` | 比较两个 commit | 受影响区域 + 元素级 diff |
| `line_only` | 线条级检查 | 线条 + 候选、闭合缺口、成本、断点、重描、负空间 |
| `ambiguity_overlay` | 多义检查 | 叠加声明候选与测量熵 |
| `underdrawing` | 过程检查 | ghost + archive 痕迹 |

### 8.2 度量来源四分法（v0.4 核心）

| 来源标签 | 含义 | 例 |
|---|---|---|
| `computed:<公式版本>` | 确定性几何计算 | closure_gap、arc_norm、curv_energy、ink_coverage |
| `measured:<仪器版本>` | 识别模型测量 | recognizability、ambiguity_entropy |
| `judged:<模型/人>` | VLM 或人工评审 | “张力是否足够”、构图平衡 |
| `declared:<actor>` | LLM 声明的意图 | intent.tension、semantic_candidates |

**规则**：
- 描述与决策依据中，四类不得混写；`declared` 永远不能冒充 `measured`。
- 感知决策若依据感知量，必须引用 `measured/judged` 报告或显式人工 override。
- **探索阶段 `declared-only` 合法**：可用于假设、分支比较、草稿；但不得据此 `freeze` 为最终决策。
- 长期 `declared-only` 的多义进入 warnings，不直接判错。
- **Critic 报告是证据不是真理**：重要决策多评审交叉 + 人工抽检；仪器版本可重放。

### 8.3 可计算几何量（公式定义）

```text
ink_coverage(R)      = 墨迹像素数 / R 像素数（笔画经 brush 模型光栅化）
negative_space(st)   = 1 − ink_coverage(dilate(stroke_neighborhood(st), r))
closure_gap(st)      = ‖end − start‖ / arc_length(st)   （闭合则 0）
slenderness(st)      = arc_length / chord_length
curv_energy(st)      = ∫ κ² ds / arc_length              （归一化曲率能量）
arc_norm(st)         = arc_length / canvas_diagonal
economy_cost(st)     = 1 + 0.15·max(0, n_ctrl − 4) + 2·arc_norm + 0.5·curv_energy
                     # 默认权重，未校准；Track B 用人工判断校准；Track A 不作硬验收
ambiguity_entropy(st)= −Σ p(role)·log p(role) / log|roles|   （识别模型分布，归一化）
```

`tension` 不再有单一数值：报告 `slenderness / curv_energy / closure_gap` 三代理量 + 可选 `judged` 评审。

### 8.4 Perceptual Critic

**组成**（可插拔）：
1. **识别模型**：QuickDraw 式 sketch 分类器或 CLIP 零样本，输入 `line_only` 光栅；产出 role 分布 → 识别度、多义熵。廉价、确定性（固定权重+种子）。用于内环。
2. **VLM 评审**：结构化问卷（“能否读出 X？哪条线承担 Y？留白是否产生可读张力？”）→ CriticReport。贵，按触发，用于外环。
3. **人工闸门**：最终验收与校准抽检。

**触发策略**（控制成本）：
- `freeze/accept` 前（若 DoD 含识别度下限或证据要求）；
- `suppress_detail` 优化内部（识别度是可选约束，必须测）；
- `freeze_ambiguity` 前；
- 任务里程碑 / 显式 `request_critique`；
- 普通编辑事务**不**触发 VLM，仅几何计算。

**证据规则**：
- 识别模型存在域差（QuickDraw ≠ 艺术线条），Track B 需校准。
- 重要决策多评审交叉 + 人工抽检；所有报告带仪器版本，可重放。
- Track B 早期接受“测量不完美但可审计”；不因单一仪器低置信度否定探索分支。
- **廉价识别器内环，VLM 外环**：避免 `suppress_detail` 反复调用昂贵 VLM。

### 8.5 关键约束

- actor LLM 只读描述即可决策结构问题；感知问题读 CriticReport。
- `render(summary)` 无图像完成结构推理。
- 每次事务自动返回 `affected_regions + solver_facts`。
- `line_only` 返回 `economy` 与测量/未测量状态，LLM 据此决定继续、抑制、请求证据或冻结。
- **`declared-only` 分支可存在，但冻结需证据或显式 override**。

---

## 9. 空间组织：场景图为骨，索引为用

### 9.1 权威结构：场景图

- 语义层级 = 组/父子（`g_figure → st_012`），**不透明 ID**，与空间位置解耦。
- 一条轮廓线横跨多个空间区域时，归属由语义父节点决定，无歧义。
- `group/ungroup` 是 LLM 的语义组织原语。

### 9.2 派生结构：空间索引

- 四叉树或 R-tree，**提交后惰性重建**，服务于：
  - `affected_regions` 计算
  - `what_is_at` 命中测试
  - 描述 LOD 与区域查询
  - 局部 diffusion 遮罩
- 索引节点**不是身份**：区域引用是查询，不是持久 ID；split/merge 是索引内部行为，对 LLM 透明。
- 粒度自适应：内容密集处细，平滑处粗；`describe(region, lod)` 控制读取粒度。
- v0.2 的 `split_node/merge_nodes` 原语**移除**；LLM 用 `group` 组织语义，用 `describe(region)` 控制注意力。

### 9.3 固定画框与粗层轮廓

- 根画框由任务显式固定；粗层用关系约束建立区域假设：

```text
add_element(role="main_plot", anchor=center(canvas), size=70%canvas)
```

- 粗层轮廓是可推翻的假设（production 中求解成功即 `resolved`，但可被后续事务修改；exploration 中保持 `hypothesis`）。

### 9.4 图层与遮挡

- Scene 持有显式有序图层：`background / content / annotation / process`。
- 元素有 `layer + z`；`set_layer/raise/lower` 原语；合成顺序确定性。
- `must_not_occlude(a, b)` 约束；遮挡由渲染器计算并写入描述（求解器事实）。
- ghost 默认在 `process` 图层，`underdrawing` 模式可见，`formal` 默认隐藏（可配置）。
- **v0.4**：`process_visibility` 是跨模式属性；production 也可选择保留过程证据。

---

## 10. 约束求解器

### 10.1 算法与优先级

- Cassowary 式增量线性约束求解；优先级 `required/strong/medium/weak`。
- **stay 约束自动生成**：每个已求解坐标分量生成 weak stay → 最小变更。
- `anchor(id)` 将 stay 提升为 strong；被锚定元素在编辑中不动。

### 10.2 稳定性需求

- 添加图例不得重排主图：求解器在满足新约束的前提下最小化对已有坐标的扰动。
- `solver_facts.moved_by_solver` 列出被动移动的元素；若超出预期，LLM 可 anchor 后重试。
- 增量求解：只重算受影响约束分量；索引区域用于界定影响范围。

### 10.3 欠约束与过约束

- 欠约束：stay + 默认值补齐；`solver_facts.underdetermined` 列出，提示 LLM 补充意图。
- 过约束/冲突：**原子拒绝**，不自动降级 required。

### 10.4 错误契约

```json
{
  "status": "rejected",
  "conflicts": [{"constraints": ["c_007", "c_012"], "reason": "gap 与 fill 互斥"}],
  "explanation": "图例宽度 fit_content 与 left_of gap=12 在左带宽度不足时冲突",
  "repair_options": [
    {"op": "set_constraint", "params": {"gap": 8}},
    {"op": "resize", "params": {"w": "fit_content", "max": "20%canvas"}}
  ]
}
```

- 所有失败返回结构化解释 + 可执行修复建议；`explain_constraint` 随时可查。
- 环依赖在提交时检测并拒绝。

---

## 11. Stroke 系统：分层 Prior 引擎

### 11.1 四个必答问题

**Q1 来源**：三层混合引擎，逐层降级。

| 层 | 机制 | 成本 | 覆盖 | 轨道 |
|---|---|---|---|---|
| T1 参数模板 | 结构角色（axis/contour/gesture 基元）的参数化生成，确定性+种子 | 极低 | 骨架类角色 | B1 |
| T2 检索+变形 | 授权/用户贡献笔画语料库检索，控制点优化拟合目标区域与角色 | 中 | 语料覆盖内 | B1 |
| T3 生成优化 | 可微渲染 + 识别/嵌入损失（CLIPasso 式），成本预算作正则项 | 高 | 开放意图 | B2 |

**Q2 覆盖**：role 本体起始词表 + 自由文本 description 回退。词表外意图走回退阶梯。

**Q3 参数如何生效**：
- `economy` → T3 目标函数正则项 / T1-T2 候选成本过滤；
- `ambiguity=high` → 候选选择偏好**测量熵高**的笔画（识别模型实测，不是声明）；
- `closure/break/retrace` → brush/dynamics 渲染参数；
- 所有层输出带 `tier + seed + prior_version`，入 provenance。

**Q4 失败回退**（系统不死锁）：

```text
propose_strokes 无可行候选
  → fallback_suggestion:
     1) T1 模板组合近似
     2) propose_points 逃生舱：LLM 给控制点草图 → adjust_stroke/redraw 精修
     3) 几何基元降级，标记 degraded=true，描述中显式告知
```

### 11.2 经济性：成本预算，不是条数预算

- 主预算按 `economy_cost`；条数上限仅为可选副约束。
- 防 Goodhart：6 条各 50 控制点的曲线会超预算，即使条数达标。
- `suppress_detail(region, cost_budget, keep_roles?, recognizability_floor?)` 定义为**优化问题**：

```text
minimize  Σ cost(保留笔画)
subject to  recognizability(target_role) ≥ floor   # 可选，measured，Critic 在环
            必需角色保留（keep_roles）
            预算内
输出：保留 / ghost / 合并 清单 + 证据报告
```

- 抑制不是按 role 过滤：role 是声明，识别度是证据。
- **v0.4**：成本函数默认权重是假设；校准前 Track B 只做相对比较；Track A 不把成本预算当硬验收。

### 11.3 多义：声明 + 测量

- `allow_ambiguity` 声明意图候选；`request_critique` 测量 role 分布熵。
- `freeze_ambiguity` 需引用 CriticReport，或显式 override + 理由（入 provenance，可审计）。
- 防滥用：描述中 `declared` 与 `measured` 分离呈现；长期 declared-only 的多义进入 warnings。
- **v0.4**：`plausibility` 是独立可信度，不是分布；`ambiguity_entropy` 是识别模型分布熵；两者不得混写。

### 11.4 Ghost 与过程证据

- `erase_to_ghost`：stroke 状态 → ghost（场景内容，process 图层），**同时**追加 process_archive（证据）。
- ghost 与 commit 历史正交：rollback 回滚内容（含该 tx 产生的 ghost），但 archive 不回滚——过程证据不丢失。
- 防膨胀：`archive_ghosts(region)` 清理场景内 ghost 至 archive；`process` 图层默认 formal 不可见。
- `underdrawing` 渲染 ghost + 可选 archive 叠加。
- **v0.4**：ghost/archive 不是 exploration 专属；production 可通过 `process_visibility` 保留。

### 11.5 手脑分离的边界

- 手（引擎）：生成候选、执行变形、施加动力学。
- 脑（LLM）：选择、抑制、保留多义、冻结、分支比较。
- Critic（眼）：测量识别度与多义，为脑提供证据；**证据不是真理**。
- 引擎不拥有全局布局决策权；diffusion 同理。

---

## 12. 擦除与添加

### 12.1 意图层区分

- **添加**：插入元素/占位符/笔画，遮罩 = 新内容边界或指定区域。
- **擦除**：标记 `deprecated` 或 `placeholder`；遮罩 = 被移除区域；需背景修复或重求解。
- **替换**：先擦除语义再添加，共享同一事务。
- **擦除线条**：`erase_to_ghost`，重开区域假设，保留痕迹。

### 12.2 底层统一

共享：事务管理、增量求解、影响区域计算、遮罩生成、局部 diffusion、描述更新。

**擦除不是填回背景色，而是把已成立的假设重新打开**：状态回到 placeholder/hypothesis，等待后续求解。

---

## 13. Diffusion 局部渲染器

### 13.1 调用条件

- 叶区域需要写实纹理合成；擦除后背景修复；用户要求风格化局部；矢量不足以表达语义；墨迹扩散/纸面纹理/晕染。

### 13.2 输入

- 区域底图 + 遮罩（元素边界/索引区域/用户指定）
- 语义提示：role + description + style
- 约束：不得越界、`must_not_occlude`
- 可选 stroke 候选作结构引导；**diffusion 不拥有全局布局决策权**
- **种子 + 模型版本固定**，入 provenance

### 13.3 输出与回写

- 光栅层绑定目标元素，`source="diffusion"` 显式标记。
- 可选重矢量化；不可靠则保留 raster_layer。
- 更新 measured/confidence/provenance/affected_regions。
- 墨迹/纹理作为 raster_layer 叠加，不替代 Stroke 的语义与多义状态。
- 编辑边界：光栅层内容不可语义寻址到内部；编辑以整层替换/重修复为单位，描述中明示。

---

## 14. LLM 交互循环与示例

### 14.1 循环

```text
1. 读任务 DoD 与当前描述（relations LOD）
2. 批量 apply_ops（多 op 一事务）
3. 读 diff + solver_facts + affected_regions
4. 需要时 render/describe（选模式与 LOD）
5. 感知决策点：request_critique → 读 CriticReport
6. accept/freeze；或 branch 比较；失败读 repair_options 重试
```

### 14.2 示例一：图表（Track A，稳定性演示）

```text
apply_ops(intent="建立主图", ops=[
  add_element(type="chart", role="main_plot", payload={chart_spec: ...},
              anchor=center(canvas), size=70%canvas),
  anchor("el_main_plot")
]) -> cm_0002, solver_facts: satisfied

apply_ops(intent="左侧加图例，主图不动", ops=[
  add_element(type="legend", role="legend",
              anchor=left_of("el_main_plot"), gap=12, size=fit_content),
  set_constraint(..., priority="strong")
]) -> cm_0003
   diff: added=[el_legend], moved_by_solver=[]     # stay+anchor 保证主图不动
   solver_facts: underdetermined=[legend.height]

render(summary) -> "图例在主图左侧，间距12；主图位置未变；图例高度待数据"
```

### 14.3 示例二：极简坐着的人（Track B，证据在环）

```text
set_mode("exploration", dod={recognizability_floor: null, evidence_required: true})
set_stroke_budget(region=figure, max_cost=12.0)
propose_strokes(intent="坐姿轴线", region=figure, tier="T1+T2")
  -> 4 候选（含 cost 预估、feasibility）
apply_ops([add_stroke(c1), add_stroke(c3)])          # 脑选 2 条
render(line_only) -> cost spent=3.2, ambiguity not_measured
request_critique([scene, st_012], ["能否读出坐着的人？", "st_012 的角色分布？"])
  -> CriticReport: recognizability=0.71, ambiguity_entropy=0.91 (measured:sketchclf_v2)
suppress_detail(region=figure, cost_budget=12.0, recognizability_floor=0.6)
  -> 优化保留 5 笔，cost=9.8，recognizability=0.68（measured）
allow_ambiguity(st_012, ["back_contour", "arm_axis"])  # 声明保留多义
erase_to_ghost(st_007)                                 # 痕迹入 archive
branch("looser") / branch("tighter") → redraw 比较
request_critique → judged:"looser 张力更足"
freeze(st_012, reason="保留多义", evidence=cr_007)
accept(scene, evidence=cr_009)                         # 证据达标，探索结束
```

### 14.4 探索模式

```text
set_mode("exploration")
branch_op("branch", {from: "cm_0003"}) -> branch_a
# branch_a 中尝试另一布局；不自动合并
query("diff_commits", {a: "main", b: "branch_a"})
branch_op("adopt_branch", {branch: "branch_a", gate_token: ...})  # 显式采纳，需闸门
```

**v0.4 规则**：探索分支可 `declared-only`；冻结/采纳需证据或显式 override。生产模式也可通过 `process_visibility` 保留 ghost/archive。

---

## 15. 事务、分支、回滚与 Provenance

- 每次 apply_ops 原子提交或原子拒绝；commit DAG 记录 parents/branch/scene_hash。
- `rollback(commit)` 回到该 commit 前状态（内容回滚，archive 不回滚）。
- `branch(from_commit)` 并行方案；`adopt_branch` 显式采纳（闸门）；`cherry_pick(commits)` 选择性合并。
- `diff_commits` 返回元素级与区域级差异。
- **并发**：乐观并发控制。apply_ops 携带 base_commit；不匹配 → 拒绝 + 当前 head + rebase 指引。
- **确定性**：jitter/prior/diffusion 种子入 commit；模型版本 pinned；重放 = 同日志+同种子+同版本 → 同 scene_hash。
- provenance：actor、时间、tx、理由、先验版本、种子、模型版本、Critic 报告引用。
- 导出：`scene.json + commit_log.jsonl + process_archive.jsonl`，可复现可审计。

---

## 16. 人机协作与工具层

- 用户与 LLM 操作同一 Scene；用户可直接编辑元素、约束、Stroke；乐观并发串行化。
- MCP 6 端点；错误结构化 + 修复建议。
- 闸门：硬删除、export、adopt_branch、freeze_ambiguity override 需显式确认或策略授权。
- 多模型 failover：工具层可路由不同 actor LLM，Scene 与 Critic 不变。
- 导出：SVG（结构）、PNG（渲染）、scene.json、commit_log.jsonl、process_archive.jsonl。
- Stroke Prior 可替换、可版本化；用户笔迹可入 T2 语料（授权与许可记录）。
- Critic 仪器可替换、可版本化；人工评审始终可用。
- **v0.4**：逃生舱使用中性记录，进入相关性分析；长期依赖进入 warnings。

---

## 17. 评估

### 17.1 基线（必须 beating 的便宜替代）

| 基线 | 说明 |
|---|---|
| B-SVG | 同 LLM 直写 SVG，编译/渲染错误当反馈 |
| B-Code | 同 LLM 写 matplotlib/TikZ 代码 + 执行反馈 |
| B-VLM | VLM + 图像循环（无结构化状态） |
| B-Ours-ablated | 本系统消融版本 |

### 17.2 消融

- 去描述（仅图像，VLM actor）；去空间索引；去成本预算；去 Critic（仅 declared）；去 stay 约束。
- 每个部件必须证明付得起自己的复杂度。

### 17.3 指标（结果导向）

- **任务成功率** success@k（DoD 达成：约束满足 + 可选识别度下限 + 显式 accept/证据）。
- **效率**：edits-to-accept、tokens/task、wall-time、事务拒绝率。
- **结构正确性**：约束满足率、遮挡违规数。
- **稳定性**：编辑后未触碰元素位移量（stay 有效性）。
- **可编辑性**：元素级修改成功率、diff 可读性。
- **可复现性**：重放 scene_hash 一致率。
- **感知质量**：识别度下限通过率、测量多义保留率、人工抽检评分；Track B 用证据报告 + 人工/评审判断，不默认单一阈值。
- **逃生舱使用**：中性记录，与结果质量做相关分析，**不作为错误指标**；长期依赖进 warnings。
- **过程可见性**：ghost/archive 可按需显示与审计；跨模式可用。
- **人机接力**：用户接管后修改成本。
- **Critic 证据质量**：多评审一致性、域差校准、报告可重放率。

### 17.4 先行证伪实验（A0.5，一周级）

> 用**最小真实求解器 + 纯文本描述**，测“盲 LLM 能否仅凭描述修复布局错误”，并直接测**描述信息增益**。

指标：
- actor 对场景状态的后验熵降低；
- 布局错误修复成功率；
- 误判率 / 修复引入新错误率；
- `declared` 与 `measured` 分离是否帮助决策。

避免 mock 过度简化导致 false negative；若不通过，回炉描述信息架构，而非继续堆里程碑。

### 17.5 测试集

- 图表类：柱状/折线/复合图（Vega-Lite 子集 payload）。
- 示意图类：流程图、架构图、教学图解。
- 绘画类（Track B）：极简人物、开放轮廓、多义线条、ghost 重描、预算抑制。
- 编辑类：添加/擦除/替换/分支比较/采纳。
- 回归集：固定提示 + 固定种子 + pinned 版本，比较 scene_hash 与指标。
- 识别器校准集：艺术线条 vs QuickDraw 域差测量（B0）。

---

## 18. 里程碑（双轨）

### Track A：工程（无感知依赖，可独立交付）

| 阶段 | 内容 | 验收 |
|---|---|---|
| A0 | Scene + commit DAG + 事务 + Cassowary 式求解（stay/优先级/错误契约）+ 图层 + summary/draft + 文本度量 | 普通 LLM 完成简单布局；编辑不重排 |
| **A0.5** | **盲回路证伪实验（§17.4）** | **核心假设通过或回炉描述架构** |
| A1 | 场景图 + 派生空间索引 + 双向寻址 + 图表子系统（Vega-Lite 子集）+ LOD 描述 | 粗层轮廓与局部细化；复合图表可完成 |
| A2 | 擦除/添加统一 + 局部 diffusion 回写（确定性）+ 主题显式化 | 局部修复不破坏全局；重放一致 |
| A3 | 分支/采纳/exploration + MCP 6 端点 + 乐观并发 + 闸门 | 可审计、可复现、可接管 |
| A4 | 评估 harness + 基线 + 消融 + 回归 + 性能 | beating B-SVG/B-Code 有统计证据 |

### Track B：研究（依赖 Critic 栈）

| 阶段 | 内容 | 验收 |
|---|---|---|
| B0 | Critic 栈：识别模型 + VLM 问卷 + 几何公式 + 来源标签 + 校准集 | 多义熵/识别度可测可重放；域差已知；报告有 caveats |
| B1 | Prior 引擎 T1+T2 + 成本预算 + suppress 优化器（可选识别度在环）+ 回退阶梯 | 极简线条任务受控完成；词表外不死锁 |
| B2 | T3 生成优化 + ghost/underdrawing + exploration 美学 + 分支比较 | 开放意图可生成；过程可审计 |
| B3 | 人工评估 + 成本权重校准 + 语料增长 + 先验偏见审计 | 指标与人工判断相关性达标 |

**闸门规则**：
- B0 未验收前，B1+ 不得宣称任何感知指标；Track A 交付不等待 Track B。
- **B 的验收不依赖 A 的产品指标；A 的硬指标不覆盖 B。**
- 共享内核变更需双轨回归，但不阻塞 B 的研究节奏；B 有独立预算与里程碑。
- Track B 默认 DoD：证据报告存在 + 多义保留/人工评审；识别度下限是任务级可选，不是全局阈值。

---

## 19. 风险与开放问题

1. **求解规模**：增量求解 + 影响区域界定；超大场景需分区求解。
2. **语义标签漂移**：起始本体词表 + description 回退 + 置信度；定期审计。
3. **描述 schema 稳定性**：版本化 schema；描述与图像一致性抽检。
4. **光栅/矢量编辑边界**：raster_layer 整层编辑语义已定义，内部不可寻址是显式契约。
5. **索引重建成本**：惰性重建 + 增量更新；索引不是身份，重建无副作用。
6. **上下文长度**：LOD 分级 + affected_regions + token 预算自动降级。
7. **终止性**：DoD + production 默认 accept；exploration 任务级超时 + 人工闸门。
8. **不可逆动作**：硬删除/export/adopt/override 闸门。
9. **多义滥用**：declared/measured 分离 + warnings + freeze 需证据；`plausibility` 与熵不混写。
10. **先验偏见**：版本化、可替换、可关闭、T2 语料许可审计。
11. **成本函数校准**：默认权重是假设；校准前 Track B 只做相对比较，Track A 不作硬验收；标注 `uncalibrated`。
12. **ghost 膨胀**：archive 清理 + process 图层默认隐藏；跨模式可见性可配置。
13. **Critic 成本与时延**：识别模型廉价内环，VLM 按需外环；避免优化器反复调用昂贵 VLM。
14. **Critic 偏差与域差**：识别器域差校准集；多评审交叉；人工抽检；报告带仪器版本；**报告是证据不是真理**。
15. **T3 研究风险**：生成优化可能不收敛或风格坍缩；T1/T2 + 逃生舱保证系统始终可用。
16. **双轨耦合**：B 的美学词汇不得进入 A 的验收；共享内核变更双轨回归但不阻塞 B。
17. **（v0.4 新增）测量主义**：来源标签与识别度下限可能压扁审美判断；保留 `judged:human` 与质性评估。
18. **（v0.4 新增）工程轨道绑架研究轨道**：A 的硬指标不覆盖 B；B 有独立预算与验收。
19. **（v0.4 新增）未完成性工具化**：ghost/archive 跨模式可用，不只在 exploration 有价值。
20. **（v0.4 新增）逃生舱退化**：中性记录但监控相关性；长期依赖进 warnings，防止 LLM 退回直写坐标。

---

## 20. 结语

本系统把构图从“构造精确几何”转变为“声明意图与关系，由系统求解、测量并查询渲染”。

v0.4 的诚实化修正：**actor 可以盲，系统不能盲；但测量不是审美本身。** 渲染是思考的每一次呼吸，氧气是求解器事实与感知证据，不是声明的回声。场景图提供语义骨架，空间索引提供查询能力，稳定性保证编辑不摧毁心智模型，分层 Prior 引擎保证手始终有回退，成本函数与可选识别度下限保证“少”是压缩而非空洞，Critic 保证“多义”与“留白”有证据而非修辞。

同时，系统不把“完成”当作唯一本体：**完成是模式，过程可见性是跨模式属性**。production 可以 accept，也可以保留 ghost/archive；exploration 保留假设，但不自动合并。Track A 与 Track B 共享内核，但验收解耦：工程轨道不绑架研究轨道。

系统不替 LLM“随便画几笔”，而是让它在成本预算、证据报告、动作先验与显式完成协议之下，决定哪几笔值得存在。

毕加索的六笔是四十年功力的压缩终点。本系统不假装拥有那四十年——它把压缩拆成可测量的约束、可替换的先验、可审计的决策，让每一笔的存在理由都能被质询。但测量是证据，不是审美本身；系统最终要保留的，是“是什么”与“还能是什么”并存的未决空间。

---

## 附录 A：v0.3 → v0.4 变更对照

| 评审/思辨点 | v0.4 变更 | 章节 |
|---|---|---|
| 未完成性被工具化 | 完成是模式，过程可见性跨模式；production 可保留 ghost/archive | §3.9, §6.1, §11.4, §14.4 |
| 感知决策绝对化 | 感知即证据；探索期 declared-only 合法但不得 freeze | §3.3, §6.7, §8.2 |
| 识别度下限全局化 | 任务级可选 DoD；Track B 默认不设单一阈值 | §2.3, §6.1, §17.3, §18 |
| 双轨闸门可能绑架 B | B 验收不依赖 A 产品指标；A 硬指标不覆盖 B；共享内核双轨回归但不阻塞 B | §2.3, §18 |
| Critic 过度工程化 | 报告是证据不是真理；廉价识别器内环，VLM 外环；多评审交叉/人工抽检 | §8.4, §6.8 |
| A0.5 mock 过度简化 | 加描述信息增益指标；最小真实求解器 | §17.4 |
| 逃生舱不监控 | 中性记录但相关性分析；长期依赖进 warnings | §3.11, §17.3, §19 |
| 成本函数未校准 | 校准前只做相对比较；Track A 不作硬验收 | §8.3, §11.2, §19 |
| 多义语义混写 | plausibility 与 ambiguity_entropy 分离；declared/measured/judged 分区 | §6.4, §6.7, §8.2, §11.3 |
| 测量主义风险 | 保留 judged:human 与质性评估 | §3.3, §17.3, §19 |
| 工程轨道绑架研究轨道 | 双轨独立预算/验收；共享内核回归不阻塞 B | §2.3, §18 |
| Critic 成本/偏差 | 内环/外环；域差校准；人工抽检 | §8.4, §19 |

## 附录 B：建议落盘文件

```text
docs/design-v0.4.md            # 本文档
schemas/scene.schema.json
schemas/stroke.schema.json
schemas/constraint.schema.json
schemas/commit.schema.json
schemas/visual_description.schema.json
schemas/critic_report.schema.json
examples/tx_sequence.jsonl     # Track A 图表事务序列
examples/stroke_sequence.jsonl # Track B 线条事务序列（含 CriticReport）
eval/baselines.md              # B-SVG / B-Code / B-VLM 协议
eval/a0_5_blind_loop.md        # 先行证伪实验协议（含描述信息增益）
eval/track_b_dod.md            # Track B 任务级 DoD 与证据要求
```

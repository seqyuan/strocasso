# LLM 可操控构图系统设计文档

**版本**：v0.6.1（契约一致性修订，基于 v0.6）  
**规范性索引**：`contracts.md`（C-01…C-18）；类型层强制见 `strocasso-types`；schemas 由类型生成（ADR-0002）。

**v0.6.1 修订主轴**（逐条落到文档与 schema，对应启动提示词 §2）：
1. diffusion 回写只提交内容层；measured/confidence 入证据库（C-01/C-18）。
2. describe join 降级：not_computed/not_measured；include_computed=true 才触发 Render；结构查询不被阻塞（C-03）。
3. 证据 join 匹配当前内容哈希；旧证据标 stale_for_current_content；freeze 校验内容键（C-04）。
4. 变更型 job 验证范围 = 依赖闭包；自动路径改名 reapply_on_new_head；reapply 后重验约束，新冲突转 stale（C-05）。
5. 幂等键绑定 (actor, scene, ops_hash)；同键异 ops 拒绝 reuse；异 base 同键返原结果+current_head（C-06）。
6. pinned_versions 增加 font_metrics/font_files 哈希；canonical/求解器规则版本化（C-10）。
7. 单租户 ≠ 单用户：一个信任域，多客户端、多 scene、可能多用户（C-09）。
8. 策略预授权：版本化、可审计、显式开关；高风险 op 默认人工；agent 不得修改策略（C-08）。
9. 审批状态机 pending/approved/denied/expired/revoked；拒绝也审计（C-08）。
10. 再生成前检查约束引用；detached 保留约束；被覆盖元素有外部约束转 placeholder/warning（C-11）。
11. 依赖顺序：A0.5 可用 A0 子集（单客户端、无闸门、无幂等也可）；Track A 证据库可先建空壳，A2 不依赖 Critic；B0 依赖证据库契约。  
**定位**：面向普通大语言模型的通用构图/绘图辅助系统。产品形态是 **构图内核服务 + MCP 接口 + 参考 agent 客户端 + 可选交互画布**，不是单体“agent 绘图系统”。默认单租户部署（多客户端 ≠ 多租户）。  
**核心命题**：LLM 不擅长精确坐标与一次性全局规划，擅长意图表达、关系声明、逐步试探与文本读取。系统把“构图”定义为：**带语义的约束事务状态机；渲染是它的查询函数，感知是它的证据函数**。

**v0.6 修订主轴**：
1. **内容/证据分离**：`measured` 移出 scene 内容；证据存于内容寻址证据库，描述查询时 join。测量不产生 commit、不移动 head、不失效缓存与并发 base。
2. **变更型 job 事务契约**：suppress_detail/T3 生成/diffusion 回写 pin base_commit + 目标区域；完成时三分支验证（提交 / 安全 rebase / stale 拒绝）。
3. **描述单源**：`describe` 由 Kernel 直接服务（solver_facts 是状态投影）；Render Service 只做光栅化 + computed 几何量；字体度量是 Kernel 的同步依赖。
4. **retry-on-stale 正名 + 幂等**：拒绝 payload 附 `changes_since_base` 摘要；apply_ops 携带 idempotency_key；UI 拖拽手势合并为单 commit + WS 临时预览。
5. **闸门闭环**：审批请求生命周期（gate_required + request_id → 人工/策略签发 → 单次 token → 重试）；策略预授权 ≠ agent 自签；形态 A 用本地 gate stub。
6. **单租户默认**：移除多租户/租户隔离；资源上限改名为防失控 agent 保护；新增威胁模型小节（actor 不可信、导入消毒、导出消毒）。
7. **图表展开契约**：chart_spec 提交时展开为可寻址元素（generated_from）；用户编辑过的生成元素标 detached，再生成时幸存。
8. **存储与确定性契约**：内容寻址对象先写 + head 单行 CAS；周期快照 + 增量 op 链；canonical JSON + 求解器确定性；重放三分（computed 重算 / measured 重算或取回 / judged 工件只取回）。
9. **里程碑重排**：A1 拆为 A1a（内核）/A1b（接口按需）；乐观并发与幂等提前到 A0。
10. **参考 agent 策略版本化**：agent_policy_vN 是实验仪器的一部分，跨基线 pin；MCP job 用 notifications/long-poll；CLI 命名统一为 strocasso。
11. **保留 v0.5 部署架构与 v0.4 全部修正**：内核服务化、渲染独立、Critic 证据服务、Diffusion worker、Job/Event Bus、双轨解耦、感知即证据、完成是模式、过程可见性跨模式、stay 稳定性、分层 Prior、成本预算、commit DAG、错误契约、6 端点工具面。

---

## 0. 摘要

现有 SVG、matplotlib、MATLAB 图形系统均默认“人类是精确构造者”：坐标是主要接口，渲染是编辑之后的终态，隐式状态依赖调用顺序。LLM 是“逐步试探的意图表达者”：空间推理弱、需要即时反馈、会犯错、会回滚、依赖显式上下文。

本系统不把 LLM 当作“渲染器”，而把它当作**构图意图的规划者**。系统维护显式场景状态（场景图 + 约束集 + Stroke + 图层）、commit DAG 与派生空间索引；LLM 通过意图级原语操作状态，通过渲染查询读取结构化视觉描述。

v0.5 明确部署边界：

- **构图内核服务**持有权威 Scene、事务、commit DAG、求解器、空间索引、Prior 引擎、闸门、对象存储与证据库；`describe` 由内核直接服务。
- **MCP Server** 把 6 个端点暴露给 agent；agent 是无状态客户端。
- **Render Service** 是独立 headless 服务，产出光栅图像 + computed 几何量；`VisualDescription` 由 Kernel 生成（§5.11）；不塞进 agent 进程。
- **Critic Service** 是独立证据服务；识别器内环，VLM 外环，人工闸门走 UI；报告存入内容寻址证据库，不产生内容 commit。
- **Diffusion Worker** 是独立 GPU worker；种子与模型版本入 commit。
- **交互式画布**是可选客户端，用于人机协作、直接操作、分支比较、闸门确认；不是渲染端的替代。
- 长任务走 Job + Event Bus；变更型 job 钉住 base_commit，完成时三分支验证；闸门 token 独立签发，agent 不能自签；默认单租户。

设计关键词：**约束即接口、渲染即查询、感知即证据、场景图为骨、索引为用、稳定性优先、事务回滚、双向寻址、成本预算、可测多义、局部 diffusion、完成是模式、过程可见性跨模式、内核服务化、MCP 接口、渲染独立、闸门独立、内容证据分离、变更型 job 契约、描述单源、单租户**。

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
| 单体 agent 绘图 | agent 进程内状态 | 工具调用 | 单用户、单进程可接受 | actor 锁死、审计重放难、人机协作难、Critic/渲染耦合 |

### 1.2 核心失配

1. **坐标是主要接口**：LLM 被迫做不擅长的精确空间计算。
2. **渲染是终态**：LLM 无法“边想边看”，错误累积到渲染才暴露。
3. **隐式状态**：CSS 继承、当前 axes、句柄栈不在 LLM 显式上下文中。
4. **无事务语义**：改坏只能重来，试错成本高。
5. **文本表示与视觉表示割裂**：LLM 说的词无法精确对应画面元素。
6. **线条被当作几何路径**：现有系统不表达动作先验、经济性、多义、重描、留白。
7. **反馈无新信息**：若描述只是声明的回声，回路退化为自我认证。感知属性必须由独立证据源产出。
8. **部署耦合**：把 agent loop、状态、渲染、Critic 塞进一个进程，会锁死 actor、阻碍人机协作、破坏审计重放。

### 1.3 与既有工作的关系

| 既有工作 | 本系统吸收什么 | 本系统不同在哪 |
|---|---|---|
| Cassowary 增量约束求解 | 优先级 + stay 约束 + 增量求解 | 面向意图原语封装，冲突解释返回 LLM |
| Vega-Lite 声明式图表语法 | 图表元素直接采纳其子集为 payload | 图表只是元素类型之一，统一进事务/寻址 |
| SketchRNN / CLIPasso / DiffSketching | 笔画生成与“可微渲染+视觉损失”优化思路 | 生成器降级为可替换 Prior 引擎的一层，不拥有全局结构 |
| QuickDraw 识别模型 / CLIP | 廉价识别度与多义熵测量 | 作为 Critic 组件常驻回路，而非离线评估 |
| 无障碍树（accessibility tree） | “构图的屏幕阅读器表示”信息架构 | 描述关系优先、定性区域、分级 LOD |
| MCP / 工具调用生态 | 统一 agent 工具接口 | 不是唯一接口；长任务异步化；闸门不经过 MCP 自签 |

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
- 过程可见性跨 production/exploration；探索阶段 `declared-only` 合法但不得 freeze。
- **v0.5**：内核服务化；Scene 权威在服务端；客户端无状态；MCP 给 agent，REST/WS 给 UI，CLI 给 CI。
- **v0.5**：渲染端必需且独立；交互式画布可选但推荐；Critic 与 Diffusion 独立服务。
- **v0.5**：长任务异步化；闸门独立签发；支持多模型 failover 与人机同编。

### 2.2 非目标

- 不做像素级专业绘画软件替代品。
- 不追求一次提示生成最终成品。
- 不要求 LLM 直接写 SVG path 或 matplotlib 代码（但保留中性逃生舱）。
- 不把 diffusion 全图生成作为主路径。
- 不强制四叉树；空间索引是实现细节，可替换。
- 不把“毕加索式简化”实现为“无思考模式”；简化必须是高承诺压缩。
- 不产出无来源的感知数字；`tension: 0.78` 这类伪精度被禁止。
- 不把“测量”当作唯一审美裁判；不把 Track B 降级为 Track A 的附属。
- **v0.5**：不做单体 agent 绘图进程；不把渲染塞进 agent；不把 MCP 当唯一接口；不把闸门交给 agent 自签。
- **v0.6**：不做多租户 SaaS 隔离；单租户默认，预留 scene_id 命名空间与认证钩子；资源上限是防失控 agent，不是租户配额。
- **v0.6.1 澄清（C-09）**：单租户 ≠ 单用户——一个信任域，多客户端、多 scene、可能多用户；不做跨租户隔离机器。

### 2.3 双轨范围与解耦规则

| 轨道 | 内容 | 性质 | 依赖 |
|---|---|---|---|
| **Track A** | 图表、示意图、布局、编辑、事务、人机协作 | 工程，可客观评估 | 无感知依赖 |
| **Track B** | 表现性极简线条、手势、多义、ghost 美学 | 研究，需感知证据 | Critic 栈（B0）先行 |

**解耦规则**：
- 两轨共享 Scene/事务/求解器内核；B 的美学词汇不得进入 A 的验收标准。
- B 的验收不依赖 A 的产品指标；A 的硬指标不覆盖 B。
- 共享内核变更需双轨回归，但回归不阻塞 B 的研究节奏；B 有独立预算与里程碑。
- B0 未验收前，B1+ 不得宣称任何感知指标；Track A 交付不等待 Track B。

---

## 3. 设计原则

1. **约束即接口，不是坐标**：LLM 声明关系，求解器算坐标。
2. **渲染即查询，不是终态**：`render()` 返回图像与结构化视觉描述。
3. **感知即证据，不是测量主义**：感知量标注 `measured/judged/declared/computed`；决策若依据感知量，须引用 `measured/judged` 或显式 override；`declared` 是意图，不是证据。
4. **反馈信息公理**：反馈价值 = actor 尚不知道的信息量。描述优先呈现求解器事实与证据事实，而非声明回声。
5. **状态即画布，不是文档**：显式场景状态 + commit DAG；主题解析为显式值。
6. **场景图为骨，索引为用**：语义层级是权威；空间索引派生、可重建、不作为身份。
7. **稳定性优先**：已求解坐标自动生成弱 stay 约束；编辑遵循最小变更；`anchor` 提升为强 stay。
8. **擦除与添加统一于事务与遮罩**：意图层区分，底层共享求解/inpainting 机制。
9. **完成是模式，过程可见性跨模式**：production 默认 accept，但可保留 ghost/archive；exploration 保留假设、不自动合并。
10. **双向寻址**：语义描述 ↔ 元素 ID ↔ 视觉区域，可互相解析。
11. **逃生舱中性但可监控**：`absolute()`、`propose_points()` 合法低摩擦；按结果质量评估，不作为错误指标；长期依赖进 warnings。
12. **过程可审计**：每次操作有事务、diff、受影响区域、provenance、种子、模型版本。
13. **局部 diffusion，不做全局失控**：遮罩来自元素边界、索引区域或用户指定。
14. **手脑分离，手有回退**：动作先验由分层 Prior 引擎提供；词表外有明确降级路径，系统不死锁。
15. **少不是空，是抑制；抑制是优化**：成本函数计量；识别度下限是可选约束，不是全局验收。
16. **多义可测但不强求**：声明候选是意图，测量熵是证据；冻结多义需依据。
17. **错误可见**：ghost 是场景内容，process archive 是过程证据，二者与 commit 历史正交。
18. **观看者完成需验收，但验收标准因轨而异**：Track A 用任务级识别度下限；Track B 用证据报告 + 多义保留率 + 人工/评审判断。
19. **v0.5 内核服务化**：Scene 权威在服务端；agent/UI/CLI 无状态；乐观并发。
20. **v0.5 渲染独立**：headless Render Service 是系统眼睛；actor 不需要视觉；交互式画布可选。
21. **v0.5 MCP 不是唯一接口**：MCP 给 agent；REST/WS 给 UI；CLI 给 CI；同一内核多协议。
22. **v0.5 长任务异步化**：MCP 同步调用有限；Job + Event Bus；幂等与可重放。
23. **v0.5 闸门独立**：硬删除/export/adopt/override 由 Gate Service/UI 签发 token；agent 不能自签。
24. **v0.5 不做单体**：单体只用于 demo；平台形态必须服务化，避免锁死 actor 与审计。
25. **v0.6 内容证据分离**：scene 只含内容与决策；测量/评审证据存于内容寻址证据库，查询时 join；测量不移动 head、不失效缓存与并发 base。
26. **v0.6 变更型 job 钉住 base**：suppress/T3/diffusion 回写等长时变更任务 pin base_commit + 目标区域；完成时三分支验证（提交/安全 rebase/stale 拒绝）。
27. **v0.6 单租户默认**：多客户端 ≠ 多租户；闸门防的是 actor 不可信，不是租户越权；资源上限防失控 agent。

---

## 4. 核心概念与术语

| 术语 | 定义 |
|---|---|
| Scene | 当前构图状态的权威表示：场景图、元素、约束、Stroke、图层、主题、预算、head commit、mode |
| Scene Graph | 语义层级权威：组/父子关系，不透明 ID；与空间位置解耦 |
| Spatial Index | 派生空间索引（四叉树或 R-tree）：服务 affected_regions、命中测试、LOD、遮罩；按需重建，不是身份 |
| Element | 可渲染元素：形状、文本、图表（声明式 payload）、图像、光栅层、组 |
| Stroke | 手势线条：几何 + 动作动力学 + 声明候选 + 成本 + 状态；测量证据外置于证据库，查询时 join |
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
| CriticReport | 证据报告：方法、版本、种子、问题、分数、置信度、区域；是证据不是真理；存于证据库，judged 为不可变工件 |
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
| **Kernel Service** | **v0.5** 构图内核服务：Scene、事务、commit DAG、求解器、索引、Prior、闸门、对象存储、证据库；直接服务 describe；字体度量同步依赖（v0.6） |
| **MCP Server** | **v0.5** agent 工具接口层：6 端点 + op 联合；无权威状态 |
| **Render Service** | **v0.5** 独立 headless 渲染服务：光栅化 + computed 几何量；VisualDescription 由 Kernel 生成（v0.6）；可缓存、可重放 |
| **Critic Service** | **v0.5** 独立证据服务：识别器内环、VLM 外环、人工闸门；产出 CriticReport |
| **Diffusion Worker** | **v0.5** 独立局部渲染 worker：inpainting/墨迹/纸面；种子与模型版本固定 |
| **Canvas Client** | **v0.5** 可选交互式画布：人机协作、直接操作、分支比较、闸门确认 |
| **Reference Agent** | **v0.5** 参考 agent 客户端：纯文本 actor，调 MCP，读描述/证据 |
| **Gate Service** | **v0.5** 闸门服务：硬删除/export/adopt/override token 签发与策略 |
| **Job / Event Bus** | **v0.5** 长任务句柄与事件总线：poll/subscribe、幂等、审计 |
| **Object Storage** | **v0.5** 对象存储：scene.json、commit_log、process_archive、渲染缓存 |
| **Evidence Store** | **v0.6** 内容寻址证据库：键=hash(目标内容+brush+渲染上下文+instrument+seed)；存 CriticReport/computed 缓存；追加-only，不入 scene_hash |
| **Mutation Job** | **v0.6** 变更型长任务（suppress_detail/T3 生成/diffusion 回写）：pin base_commit+目标区域，完成时三分支验证 |
| **Approval Request** | **v0.6** 闸门审批请求：gate_required+request_id → 人工/策略签发 → 短时效单次 token → 重试 |
| **Generated Elements** | **v0.6** 图表 spec 提交时展开的真实元素：generated_from provenance；用户编辑后标 detached，再生成时幸存 |
| **Agent Policy** | **v0.6** 参考 agent 循环策略（prompt+LOD/critique/freeze 启发式）：版本化实验因子，跨基线 pin |

---

## 5. 系统架构与部署

### 5.1 逻辑架构

```text
┌──────────────────────────────────────────────────────────────┐
│ 客户端层                                                     │
│  ┌──────────────┐  ┌──────────────┐  ┌──────────────────┐   │
│  │ Reference    │  │ Canvas UI    │  │ CLI / CI / 测试   │   │
│  │ Agent (盲)   │  │ (人机协作/闸门)│  │ harness          │   │
│  └──────┬───────┘  └──────┬───────┘  └────────┬─────────┘   │
└─────────┼─────────────────┼───────────────────┼─────────────┘
          │ MCP             │ REST/WS           │ CLI
          ▼                 ▼                   ▼
┌──────────────────────────────────────────────────────────────┐
│ 接口层                                                       │
│  MCP Server（6 端点，工具调用）                               │
│  REST/WebSocket（UI、订阅、长任务、闸门 token）                │
│  CLI（CI、回归、离线重放）                                    │
└──────────────────────────────────────────────────────────────┘
          │
          ▼
┌──────────────────────────────────────────────────────────────┐
│ 构图内核服务（权威状态）                                      │
│  Transaction Mgr / Commit DAG / Scene State / Solver         │
│  Spatial Index / Stroke Prior Engine / Auth & Gate           │
│  Describe / Evidence Store / Font Metrics（同步）             │
│  Object Storage（scene.json, commit_log, process_archive）    │
└──────────────────────────────────────────────────────────────┘
          │
          ├──────────────▶ Render Service（headless，多模式）    │
          ├──────────────▶ Critic Service（识别/VLM/人工）       │
          ├──────────────▶ Diffusion Worker（局部，GPU）         │
          └──────────────▶ Event Bus（任务状态、订阅、审计）      │
```

要点：
- **图像有消费者**：Critic 与人。actor 只读文本。
- **证据入库**：CriticReport 存入内容寻址证据库；描述在查询时 join 证据并带来源标签；测量不产生内容 commit、不移动 head（v0.6）。
- **Critic 调用有触发策略**（§8.4），不是每次事务都跑。
- **Critic 是证据不是真理**：多评审交叉、人工抽检、仪器版本可重放。
- 工具层通过 MCP 或等价协议暴露；LLM 只选工具、填参数、读结果、决定下一步。

### 5.2 进程/服务边界

| 组件 | 是否必需 | 持有状态 | 说明 |
|---|---|---|---|
| Kernel Service | 必需 | **权威 Scene / commit DAG / 索引 / 闸门 / 对象存储 / 证据库** | 唯一权威状态；describe 由内核直接服务；客户端不缓存权威 |
| MCP Server | 必需（接 agent） | 无 | 6 端点；长任务返回 job 句柄 |
| Render Service | **必需** | 无状态，可缓存 | headless；输入 scene_hash + mode + region + lod + seeds；输出图像 + computed 几何量；描述归 Kernel（v0.6） |
| Critic Service | Track B 必需；Track A 可选 | 无状态/异步 | 识别器内环；VLM 外环；人工闸门走 UI；报告入证据库，不回写 scene 内容 |
| Diffusion Worker | 可选 | 无状态 | 独立 GPU；种子/模型版本入 commit |
| Canvas Client | 可选但推荐 | 客户端视图 | 人机协作、直接操作、闸门确认；乐观并发 |
| Reference Agent | 推荐 | 无状态 | 纯文本 actor；调 MCP；读描述/证据 |
| Gate Service | 必需（有不可逆动作时） | 策略/token/审批请求 | 硬删除、export、adopt、override；agent 不能自签；形态 A 用本地 stub（v0.6） |
| Event Bus | 推荐 | 事件日志 | 长任务、订阅、审计；幂等 |
| Object Storage | 必需 | 持久对象 | scene.json、commit_log、process_archive、渲染缓存 |
| Evidence Store | Track B 必需；Track A 可选 | 追加-only 证据 | 内容寻址；CriticReport/computed 缓存；不入 scene_hash；judged 工件只取回不重推导 |

### 5.3 接口层：MCP、REST/WS、CLI

**MCP 给 agent**：
- 6 端点：`apply_ops`、`query`、`branch_op`、`freeze`、`export`、`scene_info`。
- `apply_ops` 携带 `idempotency_key`；响应丢失后重试，Kernel 去重表返回原结果（v0.6）。
- MCP 工具调用偏同步；长事务/Critic/diffusion 返回 `job_id`；job 状态优先用 MCP notifications / long-poll，`query(kind="job")` 轮询为兑底，避免烧 token。
- `query` 的 kind 联合用 oneOf schema + 每 kind 示例，降低参数错误率。
- MCP resources 可暴露 scene/description/commit log/evidence 的只读视图；权威状态仍在 Kernel。
- **MCP 不做闸门签发**；`export/adopt/override` 需要 Gate token；无 token 调用返回 `gate_required + request_id`（§5.7）。

**REST/WebSocket 给 UI**：
- 直接操作、预览、分支比较、闸门确认、长任务订阅。
- 乐观并发：携带 `base_commit` 与 `idempotency_key`；冲突返回当前 head + `changes_since_base` 摘要 + retry-on-stale 指引（v0.6）。
- WebSocket 推送：job 状态、CriticReport、diff、affected_regions。

**CLI 给 CI/测试**：
- 离线重放、回归、基线对比、导出审计包。
- 同内核 API；不绕过闸门策略。

**原则**：同一内核多协议；MCP 不是唯一接口；权威状态只在 Kernel；客户端无状态。

### 5.4 渲染端定位

**渲染端必需**，但它是独立 headless Render Service，不是 agent 内部视觉模块，也不等于必须有浏览器画布。

必需能力：
1. 多模式渲染：`draft/formal/summary/line_only/debug/diff/underdrawing/ambiguity_overlay`。
2. 输出图像 + computed 几何量；`VisualDescription` 由 Kernel 生成（§5.11），Render 不产出描述。
3. 字体度量：Kernel 进程内库/sidecar，提交时同步可用（fit_content）；Render 复用同一实现保证一致（v0.6）。
4. 几何光栅化：Stroke brush 模型、ink coverage、negative space、closure gap 等 computed 量。
5. Critic 输入光栅：`line_only` 给识别模型；`formal` 给 VLM/人。
6. 导出：SVG/PNG/scene.json/commit_log/process_archive。
7. 确定性：种子、pinned 版本、scene_hash；同输入同输出；缓存键含 scene_hash/mode/region/lod/seeds/versions。

可选但推荐：
- 交互式画布：人直接拖拽/编辑、预览、闸门确认、分支比较。
- 流式/订阅：长事务、Critic 异步报告、diff 推送。
- 客户端 LOD 预览：大场景只拉 relations/regions。

不需要：
- actor LLM 看图；actor 读 `VisualDescription` 和 `CriticReport`。
- 把渲染塞进 agent 进程。
- diffusion 参与全局结构。

### 5.5 状态与一致性

- **Scene 权威在 Kernel Service**；agent/UI/CLI 只持有视图。
- 每次 `apply_ops` 携带 `base_commit` 与 `idempotency_key`；base 不匹配 → 原子拒绝 + 当前 head + `changes_since_base` 摘要 + retry-on-stale 指引（v0.6，不称 rebase）。
- **幂等键语义（v0.6.1，C-06）**：键绑定 `(actor, scene, ops_hash)`。同键同 ops → 返回原结果（含原 base/result）；同键不同 ops 或不同 scene → 拒绝 `idempotency_key_reuse`；base 不同但键相同 → 返回原结果并附 `current_head`，客户端决定是否重规划。
- commit DAG 记录 parents/branch/scene_hash/种子/pinned 版本（含字体文件哈希）。
- **存储契约（v0.6）**：不可变内容寻址对象先写；元数据数据库单行 CAS 移动 head；周期全量快照 + 快照间增量 op 链；`scene.json` 导出是快照视图。
- **规范化序列化（v0.6）**：scene_hash 基于 canonical JSON（键序固定、浮点定精度 6 位）；求解器固定 epsilon + 确定性主元序（或有理数），保证跨平台重放一致。
- **证据库（v0.6）**：内容寻址、追加-only；测量/评审不产生内容 commit、不移动 head；描述查询时 join。
- 渲染缓存可重建；缓存键含 scene_hash/mode/region/lod/seeds/versions；证据缓存键含内容哈希+instrument+seed；不把缓存当权威。
- 闸门 token 由 Gate Service 签发；短时效、单次 nonce、绑定 actor/操作/目标/scene/commit 范围；审计入 provenance。

### 5.6 长任务与异步

- MCP 同步调用有限；长事务、Critic VLM、Diffusion、批量渲染返回 `job_id`。
- Job 状态：`queued/running/succeeded/failed/cancelled`；带幂等键、重试策略、超时、审计。
- Event Bus 推送；客户端可 poll/subscribe。
- 失败返回结构化错误 + 修复建议；可重放。
- **Job 分两类（v0.6）**：查询/产物型（render/critique/export/replay）与变更型（suppress_detail/T3 生成/diffusion 回写）。
- **变更型 job 事务契约（v0.6.1）**：pin `base_commit` + **依赖闭包/影响区域**（不只目标区域）；完成时三分支验证：
  - (a) base 仍是 head → `committed`；
  - (b) base 过期但依赖闭包内容未变 → `reapply_on_new_head`（**不叫 rebase**）；reapply 后**必须重新验证约束与 solver_facts**，引入新冲突则转 (c)；
  - (c) 依赖闭包已变或重验冲突 → `stale_rejected`，拒绝提交；产物仍入证据库；返回冲突 + 重跑选项。**不得静默提交。**
- 异步不改变事务语义：提交仍在 Kernel 原子完成；渲染/Critic 是查询/证据任务，证据入库不移动 head。

### 5.7 闸门与安全

- 硬删除、export、adopt_branch、freeze_ambiguity override 需 Gate token。（v0.6：移除跨租户项，单租户默认）
- **审批请求生命周期（v0.6.1）**：状态机 `pending/approved/denied/expired/revoked`（穷尽转移，拒绝也审计）。无 token 调用闸门 op → 拒绝 `{gate_required, request_id, op, target}` → 人工（UI/CLI）或策略签发 → 短时效、单次 nonce token（绑定 actor/op/target/scene/commit 范围）→ 客户端重试。
- **策略预授权 ≠ agent 自签（v0.6.1）**：agent 不得铸造 token，**不得修改策略**；策略服务可按 actor×op×目标模式×配额×TTL 预授权签发，供 CI/无人值守链路；策略**版本化、可审计、显式开关**；高风险 op（硬删除/export/adopt/override）**默认不走预授权，需人工审批**。
- token 传递走 env/stdin/文件，不走 argv（防进程列表泄漏）。
- 资源上限（v0.6 改名）：每场景/每会话的元素/笔画/job/分辨率/求解器规模上限，防失控 agent，不是租户配额。
- 形态 A 无独立 Gate Service：本地 gate stub（CLI 人工确认或 dev 策略），接口契约相同。
- 审计：谁在何时以何 token/审批执行了何不可逆动作。
- 威胁模型见 §5.12。

### 5.8 两种部署形态

**形态 A：最小闭环（A0/A0.5 验证）**

```text
MCP Server + Kernel(Scene/Solver/Describe/Font Metrics) + headless Renderer + CLI Reference Agent + 本地 Gate Stub
```

- 不需要 UI，不需要 Critic（Track A）；闸门用本地 stub（CLI 确认/dev 策略）。
- A0.5 盲回路：CLI agent 读 `summary/relations` 描述修布局；renderer 产出描述与可选图。
- 验证核心假设：描述信息增益、stay 稳定性、错误契约。
- 最快证伪路径；单体只允许作为临时 demo，不作为平台形态。

**形态 B：平台形态（A1+ / Track B）**

```text
MCP Server + REST/WS + Kernel + Render Service
+ Critic Service + Diffusion Worker + Canvas UI + Reference Agent
+ Gate Service + Event Bus + Object Storage
```

- UI 做人机协作、闸门、分支比较、直接操作。
- Critic 异步出报告；识别器内环，VLM 外环。
- Diffusion 独立 GPU worker。
- 资源上限（防失控 agent）、对象存储、事件总线、证据库；单租户默认。

### 5.9 不做什么

- 不做单体 agent 绘图进程作为平台形态。
- 不把渲染塞进 agent；不把 Critic 塞进 agent 上下文循环。
- 不把 MCP 当唯一接口；不让 agent 自签闸门。
- 不让 diffusion 参与全局结构。
- 不把渲染缓存当权威状态。
- 不做多租户隔离（v0.6）：单租户默认；预留 scene_id 命名空间与认证钩子，隔离机器不预建。单租户 ≠ 单用户（v0.6.1）：一个信任域内多客户端、多 scene、可能多用户。

### 5.10 架构决策记录（ADR 摘要）

| 决策 | 选择 | 理由 |
|---|---|---|
| 产品形态 | 内核服务 + MCP + 参考 agent + 可选画布 | 可替换 actor、人机协作、审计重放 |
| 渲染端 | 必需，独立 headless | Critic/人/导出需要；actor 不需视觉 |
| 状态权威 | Kernel 服务端 | 乐观并发、分支、审计、多客户端 |
| 接口 | MCP + REST/WS + CLI | agent/UI/CI 各有最优协议 |
| 长任务 | Job + Event Bus | MCP 同步限制；可重放/幂等 |
| 闸门 | 独立 Gate Service | agent 不能自签不可逆动作 |
| Critic | 独立证据服务 | 成本/时延/可替换/可重放 |
| Diffusion | 独立 worker | GPU 隔离；种子/版本固定 |
| 初期部署 | 形态 A | 最快证伪核心假设；避免过早平台化 |
| 内容/证据分离（v0.6） | 证据库内容寻址，不入 scene_hash | 测量不移动 head、不失效缓存与并发 base |
| 变更型 job（v0.6） | pin base + 三分支验证 | 长任务与并发编辑共存 |
| 描述所有权（v0.6） | Kernel 服务 describe | solver_facts 是状态投影；避免第二事实源 |
| 租户模型（v0.6） | 单租户默认 | 多客户端 ≠ 多租户；YAGNI |
| 幂等（v0.6） | apply_ops idempotency_key + job 幂等键 | 响应丢失重试安全 |

---

### 5.11 描述所有权与字体度量（v0.6）

- **describe/summary 由 Kernel 直接服务**：`layout_summary/solver_facts/economy/warnings` 是权威状态 + 求解器输出的投影，不是渲染产物；agent 的结构查询不绕道渲染服务。
- **Render Service 只产出**：光栅图像 + computed 几何量（ink_coverage/negative_space/closure_gap 等）。
- **VisualDescription = 三方 join**：Kernel 状态投影 ⋈ Render computed ⋈ Evidence Store 证据；查询时组装，带来源标签。
- **字体度量是 Kernel 的同步依赖**：`fit_content` 在提交时被求解器需要；进程内库/sidecar，Render 复用同一实现；不得依赖异步渲染服务。
- **缓存粒度分离**：描述按 commit 缓存；光栅按 scene_hash+mode+region+lod+seeds+versions；证据按内容哈希+instrument+seed。
- **降级契约（v0.6.1，C-03）**：describe 默认不触发 Render；`include_computed=true` 才触发。Render 不可用 → computed 字段标 `not_computed`；Evidence Store 不可用 → 测量字段标 `not_measured`。**结构查询（solver_facts/layout_summary）永不被渲染或证据阻塞。**

### 5.12 威胁模型（单租户，v0.6）

信任边界：**actor LLM 是部分不可信组件**（会幻觉、会被任务文本注入）；**导入的外部场景是不可信数据**。闸门防的是 actor，不是租户。

| 威胁 | 对策 |
|---|---|
| 描述/标注文本携带注入指令喂回 actor | 文本作为数据分隔处理；外部 scene.json 导入时消毒 |
| SVG 导出携带脚本/外部实体 | 导出消毒：剥离 script/外部引用/远程实体 |
| diffusion 提示注入 | role/description 提示策略过滤 |
| 失控 agent 刷爆资源 | 每场景/每会话上限：元素/笔画/job/分辨率/求解器规模；队列限额 |
| 本机越权访问 Kernel | localhost 绑定 + 本地 token；token 走 env/stdin 不走 argv |
| gate token 重放 | 单次 nonce + 短 TTL + 绑定 actor/op/target/scene/commit 范围 |
| 未来托管需求 | 预留 scene_id 命名空间 + 认证钩子；隔离机器不预建（YAGNI） |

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
  "evidence_store": "evidence/s_001/",
  "dod": {"recognizability_floor": null, "required_constraints": [], "evidence_required": false}
}
```

### 6.2 Commit

```json
{
  "commit_id": "cm_0043",
  "parents": ["cm_0042"],
  "branch": "main",
  "tx_id": "tx_019",
  "scene_hash": "sha256:...",
  "seeds": {"jitter": 1234, "prior": 1234, "diffusion": null},
  "pinned_versions": {"prior": "hand_v3.1", "recognizer": null, "diffusion": null, "font_metrics": "metrics_v1", "font_files": {"assets/fonts/Inter-Regular.ttf": "sha256:..."}, "solver_rules": "solver_rules_v1", "canonical": "canonical_v1"}
}
```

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
  "provenance": {"tx": "tx_019", "actor": "llm"}
}
```

要点（v0.6）：
- **主题显式化**：`style_resolved` 是提交时解析后的值；`theme_ref` 仅记录出处；无运行时隐式继承。
- **图表元素（展开契约）**：`payload.chart_spec` 采纳 Vega-Lite 子集；提交时展开为真实元素（轴/刻度/标签/图例），带 `generated_from` provenance，可寻址可编辑；spec/data 变更时再生成子树；用户编辑过的生成元素自动标 `detached`，再生成时幸存（其余覆盖丢失并警告）。见 §9.5。
- **文本元素**：字体度量（Kernel 同步依赖）提供确定性尺寸；`fit_content` 依赖它。
- **测量证据不入内容**：Element 无 `measured` 字段；证据存于证据库，描述查询时 join（§6.10）。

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
  "economy_cost": {"total": 1.8, "n_ctrl": 6, "arc_norm": 0.31, "curv_energy": 0.44},
  "state": "hypothesis|resolved|ghost|frozen|deprecated",
  "layer": "content",
  "z": 2,
  "parent": "g_figure",
  "provenance": {"prior": "hand_v3.1", "tx": "tx_021", "actor": "llm", "tier": "retrieval"}
}
```

要点：
- `semantic_candidates` 是声明；`plausibility` 是独立可信度，不是分布。
- **测量证据外置（v0.6）**：`measured` 不在 Stroke 内容中；证据库键=hash(geometry+dynamics+brush+渲染上下文+instrument+seed)；描述查询时 join；无证据显示 `not_measured`；freeze 决策把 report_id 记入 provenance。
- `intent.tension` 是声明意图；几何代理量单独报告。
- `plausibility` 与 `ambiguity_entropy` 不混写。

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

### 6.7 VisualDescription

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
      "evidence_ref": "evidence://sha256:...",
      "closure_gap": 0.12,
      "cost": 1.8,
      "state": "hypothesis",
      "evidence_status": "measured|judged|declared_only|not_measured|not_computed|stale_for_current_content"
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
1. 关系优先：`layout_summary` 用自然语言关系与定性区域。
2. 归一化坐标为主，px 为辅。
3. 分级 LOD：`relations → regions → full`，按 token 预算自动降级。
4. 求解器事实与证据事实分区呈现；`declared/measured/judged` 不混写。
5. 每次事务后自动返回轻量 `affected_regions + solver_facts`。
6. `evidence_status` 显式标注：`declared_only` 可用于探索，但不得作为 freeze 依据。
7. **证据 join（v0.6）**：描述中 measured/judged 字段是查询时从证据库 join 的投影，不入 scene_hash；测量不移动 head。

### 6.8 CriticReport

```json
{
  "report_id": "cr_007",
  "content_key": "sha256:...",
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

- **存储与重放（v0.6）**：报告存于证据库（内容寻址）；`judged` 报告是不可变工件，重放只取回、永不重推导（VLM API 跨时间不保证同输出）；`measured` 可重算或按内容哈希取回。

### 6.9 Job（v0.5 新增，v0.6 扩展）

```json
{
  "job_id": "job_001",
  "kind": "render|critique|diffusion|export|replay|suppress|generate",
  "status": "queued|running|succeeded|failed|cancelled",
  "idempotency_key": "tx_019:render:formal",
  "input_hash": "sha256:...",
  "result_ref": "object://renders/r_101",
  "error": null,
  "mutation": {
    "base_commit": "cm_0042",
    "target_regions": ["figure"],
    "dependency_closure": ["figure", "el_axis_01"],
    "validation": "committed|reapply_on_new_head|stale_rejected",
    "result_commit": "cm_0044"
  },
  "provenance": {"actor": "llm", "tx": "tx_019", "base_commit": "cm_0042", "idempotency_key": "tx_019"}
}
```

- `mutation` 块仅变更型 job 填写；查询/产物型为 null。三分支验证见 §5.6；产物无论提交与否均入证据库/对象存储。

### 6.10 Evidence Entry（v0.6 新增）

```json
{
  "content_key": "sha256:...",
  "target": "st_012",
  "kind": "computed|measured|judged",
  "instrument": "geometry_v1 | sketchclf_v2 | vlm_x | user",
  "seed": 1234,
  "report_ref": "object://evidence/cr_007",
  "created_at_commit": "cm_0042",
  "replay_policy": "recompute|fetch"
}
```

- 键 = hash(目标内容 + brush + 渲染上下文 + instrument + seed)；同内容同仪器命中缓存。
- `judged` 与 diffusion 产物：`replay_policy=fetch`，不可变工件，永不重推导。
- 证据库追加-only；TTL/归档策略防膨胀（§19.30）。
- **join 匹配（v0.6.1，C-04）**：描述 join 按**当前**内容哈希匹配；不匹配标 `stale_for_current_content`。`freeze` 引用 report_id 时校验内容键仍匹配当前内容，否则要求重新测量或显式 override。

---

## 7. 操作原语与 API

### 7.1 MCP 工具面（6 端点）

```text
apply_ops(intent, ops[], base_commit?, idempotency_key?, mode_hint?) -> tx_result | job_id
    # idempotency_key：响应丢失重试时返回原结果（Kernel 去重表）；变更型 op 可返回 job_id（§5.6）
query(kind, params) -> result
    # kind: render | describe | resolve | what_is_at | explain_constraint
    #       | list_unresolved | list_ambiguities | propose_strokes | critique
    #       | diff | scene_info | list_layers | job
branch_op(op, params) -> result
    # op: branch | adopt_branch | cherry_pick | rollback | diff_commits
freeze(targets[], reason, evidence?) -> tx_result
export(format, gate_token?) -> artifact | job_id
scene_info() -> head, branch, mode, budget, dod, layers, process_visibility
```

- job 状态优先用 MCP notifications / long-poll；`query(kind="job")` 轮询为兑底。
- `query` 的 kind 联合用 oneOf schema + 每 kind 示例，降低参数错误率。
- 闸门 op 无 token → `gate_required + request_id`（§5.7）。

### 7.2 REST/WS（UI）

```text
GET  /scene/{id}?lod=
POST /scene/{id}/apply_ops
GET  /scene/{id}/describe
GET  /scene/{id}/render/{mode}
GET  /jobs/{job_id}
WS   /events
POST /gate/token
POST /branches/adopt
```

### 7.3 CLI（CI/测试）

```text
strocasso apply --scene s_001 --ops ops.jsonl --base cm_0042 --idempotency-key tx_019
strocasso render --mode summary --lod relations
strocasso critique --targets scene,st_012
strocasso replay --log commit_log.jsonl --seeds ...
strocasso export --format audit_bundle --gate-token-env GATE_TOKEN   # token 走 env，不走 argv
strocasso gate approve --request req_001                              # 形态 A 本地 stub：人工审批
```

### 7.4 构图 op（apply_ops 内）

```text
add_element(type, role, anchor?, size?, style?, parent?, layer?, payload?)
remove_element(id, mode="semantic|visual")        # 硬删除需闸门
replace_element(id, new_spec)
set_style(id, style_patch)
set_semantic_role(id, role, description?)
move(id, relative_to, dx_norm, dy_norm)
resize(id, w?, h?, fit?)
set_layer(id, layer) / raise(id) / lower(id)
group(ids[], role?) / ungroup(group_id)
annotate(target, text, anchor?)
set_constraint(subject, type, object?, params, priority?)
remove_constraint(id)
anchor(id)
align(ids[], mode) / distribute(ids[], axis, gap?)
set_theme(theme_spec)
placeholder(role, hint, region?, hint_size?)
set_mode("production|exploration", dod?)
set_process_visibility({"ghost": "...", "archive": "..."})
accept(targets[]) / freeze(targets[], reason) / unfreeze(id)
```

### 7.5 Stroke op

```text
propose_strokes(intent, region, budget?, ambiguity?, prior?, tier?)   # query
    -> candidates[] | fallback_suggestion
gesture(role, target, economy?, ambiguity?, closure?, break?, retrace?, ghost?)
    -> stroke_id
add_stroke(candidate_id)
propose_points(role, region, control_points[])     # 逃生舱，中性记录
adjust_stroke(id, hint="肩部更松|整体收紧|端点延伸")
redraw(id, variant="looser|tighter|broken")
suppress_detail(region, cost_budget, keep_roles?, recognizability_floor?)   # 变更型 job：pin base，三分支验证（§5.6）
allow_ambiguity(id, candidates[])
freeze_ambiguity(id, chosen_role, evidence?)
erase_to_ghost(id)
promote_ghost(id) / archive_ghosts(region?)
set_stroke_budget(region, max_cost, max_count?)
set_hand_prior(prior_id, seed?)
request_critique(targets[], questions[])           # query，返回 job_id 或 report
```

### 7.6 查询

```text
render(mode, region?, resolution?, lod?, include_description=true) -> image? + VisualDescription | job_id
describe(region?, lod?, filter={role?, state?}) -> VisualDescription   # Kernel 直接服务，不经 Render
resolve(description_text) -> ids + bboxes
what_is_at(x_norm, y_norm) -> id + role + bbox
explain_constraint(id) -> status + explanation + repair_options
list_unresolved(region?) / list_ambiguities(region?, measured_only?)
critique(targets[], questions[]) -> CriticReport | job_id
diff(commit_a, commit_b) -> structured_diff
job(job_id) -> status + result_ref
```

### 7.7 约束语言

```text
left_of / right_of / above / below (subject, object, gap?, align?)
align_top / align_left / center_in
fill(parent) / fit_content / no_overlap(ids[]) / must_not_occlude(a, b)
relative_to(target, dx, dy)
absolute(x, y, w, h)          # 逃生舱，标记 absolute_override=true，中性评估
```

表达式文法：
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

### 8.2 度量来源四分法

| 来源标签 | 含义 | 例 |
|---|---|---|
| `computed:<公式版本>` | 确定性几何计算 | closure_gap、arc_norm、curv_energy、ink_coverage |
| `measured:<仪器版本>` | 识别模型测量 | recognizability、ambiguity_entropy |
| `judged:<模型/人>` | VLM 或人工评审 | “张力是否足够”、构图平衡 |
| `declared:<actor>` | LLM 声明的意图 | intent.tension、semantic_candidates |

规则：
- 描述与决策依据中，四类不得混写；`declared` 永远不能冒充 `measured`。
- 感知决策若依据感知量，必须引用 `measured/judged` 报告或显式人工 override。
- 探索阶段 `declared-only` 合法：可用于假设、分支比较、草稿；但不得据此 `freeze`。
- 长期 `declared-only` 的多义进入 warnings。
- Critic 报告是证据不是真理：重要决策多评审交叉 + 人工抽检；仪器版本可重放。

### 8.3 可计算几何量

```text
ink_coverage(R)      = 墨迹像素数 / R 像素数
negative_space(st)   = 1 − ink_coverage(dilate(stroke_neighborhood(st), r))
closure_gap(st)      = ‖end − start‖ / arc_length(st)   （闭合则 0）
slenderness(st)      = arc_length / chord_length
curv_energy(st)      = ∫ κ² ds / arc_length
arc_norm(st)         = arc_length / canvas_diagonal
economy_cost(st)     = 1 + 0.15·max(0, n_ctrl − 4) + 2·arc_norm + 0.5·curv_energy
                     # 默认权重，未校准；Track A 不作硬验收
ambiguity_entropy(st)= −Σ p(role)·log p(role) / log|roles|
```

`tension` 不再有单一数值：报告 `slenderness / curv_energy / closure_gap` 三代理量 + 可选 `judged` 评审。

### 8.4 Perceptual Critic

组成：
1. 识别模型：QuickDraw 式 sketch 分类器或 CLIP 零样本，输入 `line_only` 光栅；廉价、确定性；内环。
2. VLM 评审：结构化问卷；贵，按触发；外环。
3. 人工闸门：最终验收与校准抽检。

触发策略：
- `freeze/accept` 前（若 DoD 含识别度下限或证据要求）；
- `suppress_detail` 优化内部（给定 recognizability_floor 时必须测；未给定可跳过）；
- `freeze_ambiguity` 前；
- 任务里程碑 / 显式 `request_critique`；
- 普通编辑事务不触发 VLM，仅几何计算。

证据规则：
- 识别模型存在域差；Track B 需校准。
- 重要决策多评审交叉 + 人工抽检；报告带仪器版本，可重放。
- Track B 早期接受“测量不完美但可审计”。
- 廉价识别器内环，VLM 外环；避免优化器反复调用昂贵 VLM。
- **Critic 独立服务（v0.6）**：异步返回 CriticReport；报告存入内容寻址证据库；描述查询时 join 带来源；测量不产生内容 commit、不移动 head。
- **重放三分（v0.6）**：computed 重算；measured 重算或按内容哈希取回；judged/diffusion 工件只取回存档，永不重推导。

### 8.5 关键约束

- actor LLM 只读描述即可决策结构问题；感知问题读 CriticReport。
- `render(summary)` 无图像完成结构推理。
- 每次事务自动返回 `affected_regions + solver_facts`。
- `line_only` 返回 `economy` 与测量/未测量状态。
- `declared-only` 分支可存在，但冻结需证据或显式 override。
- 测量不移动 head；证据查询时 join；并发 base 与渲染缓存不受 critique 影响（v0.6）。

---

## 9. 空间组织：场景图为骨，索引为用

### 9.1 权威结构：场景图

- 语义层级 = 组/父子（`g_figure → st_012`），不透明 ID，与空间位置解耦。
- 一条轮廓线横跨多个空间区域时，归属由语义父节点决定，无歧义。
- `group/ungroup` 是 LLM 的语义组织原语。

### 9.2 派生结构：空间索引

- 四叉树或 R-tree，提交后惰性重建，服务于：
  - `affected_regions` 计算
  - `what_is_at` 命中测试
  - 描述 LOD 与区域查询
  - 局部 diffusion 遮罩
- 索引节点不是身份：区域引用是查询，不是持久 ID；split/merge 是索引内部行为，对 LLM 透明。
- 粒度自适应：内容密集处细，平滑处粗；`describe(region, lod)` 控制读取粒度。
- v0.2 的 `split_node/merge_nodes` 原语移除；LLM 用 `group` 组织语义，用 `describe(region)` 控制注意力。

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
- `process_visibility` 是跨模式属性；production 也可选择保留过程证据。

### 9.5 图表元素展开（v0.6）

- `chart_spec` 提交时展开为真实场景元素：axes/ticks/labels/legend，带 `generated_from: el_chart` provenance。
- 展开元素可寻址、可 `set_style`/annotate，与 §2.1“每个视觉元素可语义寻址”一致。
- spec/data 变更 → **再生成前检查约束引用**（v0.6.1，C-11）；用户编辑过的生成元素自动标 `detached`，**保留其约束**，再生成时幸存；被覆盖元素若有外部约束引用 → 转 placeholder 或报 warning，**不静默删除**；无外部约束的覆盖被再生成覆盖并返回警告。
- 展开增加元素数量：LOD 描述默认折叠图表内部（relations/regions 级只显示 chart 整体），full 级展开。

---

## 10. 约束求解器

### 10.1 算法与优先级

- Cassowary 式增量线性约束求解；优先级 `required/strong/medium/weak`。
- stay 约束自动生成：每个已求解坐标分量生成 weak stay → 最小变更。
- `anchor(id)` 将 stay 提升为 strong；被锚定元素在编辑中不动。
- **确定性（v0.6）**：固定 epsilon + 确定性主元序（或有理数算术）；跨平台重放一致；浮点规范化见 §5.5。

### 10.2 稳定性需求

- 添加图例不得重排主图：求解器在满足新约束的前提下最小化对已有坐标的扰动。
- `solver_facts.moved_by_solver` 列出被动移动的元素；若超出预期，LLM 可 anchor 后重试。
- 增量求解：只重算受影响约束分量；索引区域用于界定影响范围。

### 10.3 欠约束与过约束

- 欠约束：stay + 默认值补齐；`solver_facts.underdetermined` 列出，提示 LLM 补充意图。
- 过约束/冲突：原子拒绝，不自动降级 required。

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
- `ambiguity=high` → 候选选择偏好测量熵高的笔画（识别模型实测，不是声明）；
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
- `suppress_detail(region, cost_budget, keep_roles?, recognizability_floor?)` 定义为优化问题：

```text
minimize  Σ cost(保留笔画)
subject to  recognizability(target_role) ≥ floor   # 可选，measured，Critic 在环
            必需角色保留（keep_roles）
            预算内
输出：保留 / ghost / 合并 清单 + 证据报告
```

- 抑制不是按 role 过滤：role 是声明，识别度是证据。
- **执行契约（v0.6.1）**：suppress_detail 是变更型 job：pin base_commit + **依赖闭包**，优化器内部按需调用识别器（内环），完成时三分支验证（§5.6，reapply 后重验约束）；产物清单与证据报告入证据库。
- 成本函数默认权重是假设；校准前 Track B 只做相对比较；Track A 不把成本预算当硬验收。

### 11.3 多义：声明 + 测量

- `allow_ambiguity` 声明意图候选；`request_critique` 测量 role 分布熵。
- `freeze_ambiguity` 需引用 CriticReport，或显式 override + 理由（入 provenance，可审计）。
- 描述中 `declared` 与 `measured` 分离呈现；长期 declared-only 的多义进入 warnings。
- `plausibility` 是独立可信度，不是分布；`ambiguity_entropy` 是识别模型分布熵；两者不得混写。

### 11.4 Ghost 与过程证据

- `erase_to_ghost`：stroke 状态 → ghost（场景内容，process 图层），同时追加 process_archive（证据）。
- ghost 与 commit 历史正交：rollback 回滚内容（含该 tx 产生的 ghost），但 archive 不回滚。
- 防膨胀：`archive_ghosts(region)` 清理场景内 ghost 至 archive；`process` 图层默认 formal 不可见。
- `underdrawing` 渲染 ghost + 可选 archive 叠加。
- ghost/archive 不是 exploration 专属；production 可通过 `process_visibility` 保留。

### 11.5 手脑分离的边界

- 手（引擎）：生成候选、执行变形、施加动力学。
- 脑（LLM）：选择、抑制、保留多义、冻结、分支比较。
- Critic（眼）：测量识别度与多义，为脑提供证据；证据不是真理。
- 引擎不拥有全局布局决策权；diffusion 同理。
- Prior 引擎是 Kernel 的插件/服务，可版本化、可替换、可异步。

---

## 12. 擦除与添加

### 12.1 意图层区分

- 添加：插入元素/占位符/笔画，遮罩 = 新内容边界或指定区域。
- 擦除：标记 `deprecated` 或 `placeholder`；遮罩 = 被移除区域；需背景修复或重求解。
- 替换：先擦除语义再添加，共享同一事务。
- 擦除线条：`erase_to_ghost`，重开区域假设，保留痕迹。

### 12.2 底层统一

共享：事务管理、增量求解、影响区域计算、遮罩生成、局部 diffusion、描述更新。

擦除不是填回背景色，而是把已成立的假设重新打开：状态回到 placeholder/hypothesis，等待后续求解。

---

## 13. Diffusion 局部渲染器

### 13.1 调用条件

- 叶区域需要写实纹理合成；擦除后背景修复；用户要求风格化局部；矢量不足以表达语义；墨迹扩散/纸面纹理/晕染。

### 13.2 输入

- 区域底图 + 遮罩（元素边界/索引区域/用户指定）
- 语义提示：role + description + style
- 约束：不得越界、`must_not_occlude`
- 可选 stroke 候选作结构引导；diffusion 不拥有全局布局决策权
- 种子 + 模型版本固定，入 provenance

### 13.3 输出与回写

- 光栅层绑定目标元素，`source="diffusion"` 显式标记。
- 可选重矢量化；不可靠则保留 raster_layer。
- 回写内容层 only（v0.6.1，C-18）：`source="diffusion"`、`artifact_ref`、`provenance`、`affected_regions`；`measured/confidence` 入证据库，不入内容。
- 墨迹/纹理作为 raster_layer 叠加，不替代 Stroke 的语义与多义状态。
- 编辑边界：光栅层内容不可语义寻址到内部；编辑以整层替换/重修复为单位，描述中明示。
- Diffusion 是独立 worker；**回写契约（v0.6.1）**：job pin base_commit + **依赖闭包**；完成时三分支验证（§5.6）——base 仍是 head 则 committed；闭包未变则 reapply_on_new_head（重验约束，新冲突转 stale）；闭包已变或重验冲突则 stale_rejected，产物入证据库供重跑。光栅产物无论提交与否均存档。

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

探索分支可 `declared-only`；冻结/采纳需证据或显式 override。生产模式也可通过 `process_visibility` 保留 ghost/archive。

### 14.5 人机同编示例（v0.5）

```text
Agent: apply_ops(..., base_commit="cm_0043", idempotency_key="tx_020")
       -> 拒绝，head=cm_0044
       error: {"explanation":"base_commit stale (retry-on-stale)",
               "changes_since_base":{"moved":["el_legend"],"added":[]},
               "repair_options":["重读描述后基于 cm_0044 重规划"]}
UI: 用户拖动图例 -> 拖拽期间 WS 临时预览（非权威）；手势结束合并为单个 commit cm_0045
Agent: query(describe, lod="relations") -> 发现用户有意移动；重规划而非盲目重放
Agent: apply_ops(..., base_commit="cm_0045", idempotency_key="tx_021") -> 提交
       # 若 tx_020 响应丢失后重试：同 idempotency_key 返回原结果，不会误报失败
```

乐观并发串行化（retry-on-stale，非 rebase）；UI 手势合并为一 commit；普通编辑不需要闸门；不可逆动作需要。

---

## 15. 事务、分支、回滚与 Provenance

- 每次 apply_ops 原子提交或原子拒绝；commit DAG 记录 parents/branch/scene_hash。
- `rollback(commit)` 回到该 commit 前状态（内容回滚，archive 不回滚）。
- `branch(from_commit)` 并行方案；`adopt_branch` 显式采纳（闸门）；`cherry_pick(commits)` 选择性合并。
- `diff_commits` 返回元素级与区域级差异。
- 并发：乐观并发（retry-on-stale）。apply_ops 携带 base_commit + idempotency_key；base 不匹配 → 拒绝 + 当前 head + changes_since_base 摘要；幂等键保证响应丢失重试安全。UI 拖拽手势合并为单 commit，拖拽期间 WS 预览非权威。
- 确定性：jitter/prior/diffusion 种子入 commit；模型/字体版本 pinned；canonical JSON + 求解器确定性（§5.5）。
- **重放三分（v0.6）**：computed 重算；measured 重算或按内容哈希取回（仪器 pin）；judged/diffusion 工件只取回存档，永不重推导。重放一致 = 同日志+同种子+同版本+同证据工件 → 同 scene_hash。
- **内容/证据分离（v0.6）**：证据库追加-only、内容寻址；测量不产生 commit、不移动 head；freeze/accept 把 evidence report_id 记入 provenance（决策是内容）。
- provenance：actor、时间、tx、理由、先验版本、种子、模型版本、Critic 报告引用、gate token 引用、job id。
- 导出：`scene.json + commit_log.jsonl + process_archive.jsonl + evidence_index.jsonl`，可复现可审计。

---

## 16. 人机协作与工具层

- 用户与 LLM 操作同一 Scene；用户可通过 Canvas UI 直接编辑元素、约束、Stroke；乐观并发串行化。
- MCP 6 端点给 agent；REST/WS 给 UI；CLI 给 CI；错误结构化 + 修复建议。
- 闸门：硬删除、export、adopt_branch、freeze_ambiguity override 需 Gate token；agent 不能自签。
- 多模型 failover：工具层/参考 agent 可路由不同 actor LLM，Scene 与 Critic 不变。
- 导出：SVG（结构）、PNG（渲染）、scene.json、commit_log.jsonl、process_archive.jsonl、audit_bundle。
- Stroke Prior 可替换、可版本化；用户笔迹可入 T2 语料（授权与许可记录）。
- Critic 仪器可替换、可版本化；人工评审始终可用。
- 逃生舱使用中性记录，进入相关性分析；长期依赖进入 warnings。
- 长任务：Job + Event Bus；幂等键；超时/重试/取消；审计。
- **参考 agent 策略版本化（v0.6）**：循环策略（prompt + LOD/critique/freeze 启发式）是实验仪器的一部分，`agent_policy_vN` 跨基线 pin，作为实验因子报告。
- 闸门审批生命周期与策略预授权见 §5.7；token 走 env/stdin；资源上限防失控 agent（§5.12）。

---

## 17. 评估

### 17.1 基线

| 基线 | 说明 |
|---|---|
| B-SVG | 同 LLM 直写 SVG，编译/渲染错误当反馈 |
| B-Code | 同 LLM 写 matplotlib/TikZ 代码 + 执行反馈 |
| B-VLM | VLM + 图像循环（无结构化状态） |
| B-Ours-ablated | 本系统消融版本 |
| B-Monolith（v0.5） | 单体 agent 绘图 demo，对比可替换 actor/人机协作/审计成本 |

**基线公平性（v0.6）**：所有基线 pin 同一 `agent_policy_vN`（或显式报告策略差异为实验因子）；否则测的是策略差而非接口差。

### 17.2 消融

- 去描述（仅图像，VLM actor）；去空间索引；去成本预算；去 Critic（仅 declared）；去 stay 约束；去服务化（单体）对比。

### 17.3 指标

- 任务成功率 success@k（DoD 达成：约束满足 + 可选识别度下限 + 显式 accept/证据）。
- 效率：edits-to-accept、tokens/task、wall-time、事务拒绝率、job 时延。
- 结构正确性：约束满足率、遮挡违规数。
- 稳定性：编辑后未触碰元素位移量（stay 有效性）。
- 可编辑性：元素级修改成功率、diff 可读性。
- 可复现性：重放 scene_hash 一致率；渲染缓存命中一致性。
- 感知质量：识别度下限通过率、测量多义保留率、人工抽检评分；Track B 用证据报告 + 人工/评审判断。
- 逃生舱使用：中性记录，与结果质量做相关分析，不作为错误指标；长期依赖进 warnings。
- 过程可见性：ghost/archive 可按需显示与审计；跨模式可用。
- 人机接力：用户接管后修改成本；并发冲突率。
- Critic 证据质量：多评审一致性、域差校准、报告可重放率。
- **v0.5 部署指标**：MCP 调用成功率、长任务完成率、job 重试率、闸门越权拒绝率、渲染缓存命中率、客户端 stale 冲突率。
- **v0.6 契约指标**：变更型 job stale 拒绝率、证据缓存命中率、幂等去重命中数、retry-on-stale 后重规划成功率、闸门审批时延。

### 17.4 先行证伪实验（A0.5）

> 用最小真实求解器 + 纯文本描述，测“盲 LLM 能否仅凭描述修复布局错误”，并直接测描述信息增益。

指标：
- actor 对场景状态的后验熵降低；
- 布局错误修复成功率；
- 误判率 / 修复引入新错误率；
- `declared` 与 `measured` 分离是否帮助决策；
- 形态 A（MCP + headless renderer + CLI agent）是否足够跑通闭环。

避免 mock 过度简化导致 false negative；若不通过，回炉描述信息架构，而非继续堆里程碑。

### 17.5 测试集

- 图表类：柱状/折线/复合图（Vega-Lite 子集 payload）。
- 示意图类：流程图、架构图、教学图解。
- 绘画类（Track B）：极简人物、开放轮廓、多义线条、ghost 重描、预算抑制。
- 编辑类：添加/擦除/替换/分支比较/采纳。
- 回归集：固定提示 + 固定种子 + pinned 版本，比较 scene_hash 与指标。
- 识别器校准集：艺术线条 vs QuickDraw 域差测量（B0）。
- **v0.5 部署测试**：MCP 长任务、并发编辑、闸门 token、渲染缓存一致性、事件重放、多模型 failover。
- **v0.6 契约测试**：幂等重试（响应丢失）、变更型 job 三分支（head 移动/区域未变/区域已变）、证据 join 不移动 head、judged 工件重放取回、图表再生成与 detached 幸存、外部场景导入消毒、手势合并。

---

## 18. 里程碑（双轨 + 部署）

### Track A：工程（无感知依赖，可独立交付）

| 阶段 | 内容 | 验收 |
|---|---|---|
| A0 | **形态 A**：MCP Server + Kernel（Scene/事务/commit DAG/Cassowary 式求解/stay/错误契约/图层/**乐观并发 CAS/幂等键/canonical 序列化/字体度量库**）+ headless Renderer + CLI Reference Agent + **本地 Gate Stub** + summary/draft | 普通 LLM 完成简单布局；编辑不重排；闭环可跑；重试安全 |
| A0.5 | 盲回路证伪实验（§17.4） | 核心假设通过或回炉描述架构 |
| A1a | **内核深化**：场景图 + 派生索引 + 双向寻址 + 图表展开子系统（generated_from/detached）+ LOD + describe 单源 | 粗层轮廓与局部细化；复合图表可完成；图表内部可寻址 |
| A1b | **接口按需**：REST/WS + Canvas UI（手势合并）+ Render 缓存 + Job/Event Bus | 人机同编可跑；长任务可订阅；组件按需引入，不捆绑 |
| A2 | 擦除/添加统一 + Diffusion Worker 异步回写（**变更型 job 三分支契约**）+ 主题显式化 + Gate Service（审批生命周期/策略预授权）+ **证据库** | 局部修复不破坏全局；重放一致；闸门可审计；测量不移动 head |
| A3 | 分支/采纳/exploration + MCP 6 端点（notifications/oneOf）+ 多模型 failover + agent_policy 版本化 | 可审计、可复现、可接管 |
| A4 | 评估 harness + 基线 + 消融 + 回归 + 性能 + 部署指标 | beating B-SVG/B-Code/B-Monolith 有统计证据 |

### Track B：研究（依赖 Critic 栈）

| 阶段 | 内容 | 验收 |
|---|---|---|
| B0 | Critic Service：识别模型 + VLM 问卷 + 几何公式 + 来源标签 + 校准集 + 异步报告 + **证据库接入（内容寻址/judged 工件存档）** | 多义熵/识别度可测可重放；域差已知；报告有 caveats；测量不移动 head |
| B1 | Prior 引擎 T1+T2 + 成本预算 + suppress 优化器（**变更型 job**，可选识别度在环）+ 回退阶梯 | 极简线条任务受控完成；词表外不死锁 |
| B2 | T3 生成优化 + ghost/underdrawing + exploration 美学 + 分支比较 | 开放意图可生成；过程可审计 |
| B3 | 人工评估 + 成本权重校准 + 语料增长 + 先验偏见审计 | 指标与人工判断相关性达标 |

闸门规则：
- B0 未验收前，B1+ 不得宣称任何感知指标；Track A 交付不等待 Track B。
- B 的验收不依赖 A 的产品指标；A 的硬指标不覆盖 B。
- 共享内核变更需双轨回归，但不阻塞 B 的研究节奏；B 有独立预算与里程碑。
- Track B 默认 DoD：证据报告存在 + 多义保留/人工评审；识别度下限是任务级可选。
- **v0.5**：形态 A 只用于 A0/A0.5；A1+ 必须形态 B 服务化；单体 demo 不作为平台验收。
- **v0.6**：A1 拆为 A1a/A1b，接口组件按需引入；乐观并发与幂等在 A0 就位（廉价 CAS，不等到 A3）。
- **v0.6.1 依赖顺序**：A0.5 可用 A0 子集（单客户端、无闸门、无幂等也可），只测描述信息增益与修布局；Track A 证据库可先建空壳（noop），A2 验收不依赖 Critic；B0 验收依赖证据库契约（内容寻址/judged 存档）。

---

## 19. 风险与开放问题

1. 求解规模：增量求解 + 影响区域界定；超大场景需分区求解。
2. 语义标签漂移：起始本体词表 + description 回退 + 置信度；定期审计。
3. 描述 schema 稳定性：版本化 schema；描述与图像一致性抽检。
4. 光栅/矢量编辑边界：raster_layer 整层编辑语义已定义，内部不可寻址是显式契约。
5. 索引重建成本：惰性重建 + 增量更新；索引不是身份，重建无副作用。
6. 上下文长度：LOD 分级 + affected_regions + token 预算自动降级。
7. 终止性：DoD + production 默认 accept；exploration 任务级超时 + 人工闸门。
8. 不可逆动作：硬删除/export/adopt/override 闸门；token 审计。
9. 多义滥用：declared/measured 分离 + warnings + freeze 需证据；`plausibility` 与熵不混写。
10. 先验偏见：版本化、可替换、可关闭、T2 语料许可审计。
11. 成本函数校准：默认权重是假设；校准前 Track B 只做相对比较，Track A 不作硬验收；标注 `uncalibrated`。
12. ghost 膨胀：archive 清理 + process 图层默认隐藏；跨模式可见性可配置。
13. Critic 成本与时延：识别模型廉价内环，VLM 按需外环；避免优化器反复调用昂贵 VLM。
14. Critic 偏差与域差：识别器域差校准集；多评审交叉；人工抽检；报告带仪器版本；报告是证据不是真理。
15. T3 研究风险：生成优化可能不收敛或风格坍缩；T1/T2 + 逃生舱保证系统始终可用。
16. 双轨耦合：B 的美学词汇不得进入 A 的验收；共享内核变更双轨回归但不阻塞 B。
17. 测量主义：来源标签与识别度下限可能压扁审美判断；保留 `judged:human` 与质性评估。
18. 工程轨道绑架研究轨道：A 的硬指标不覆盖 B；B 有独立预算与验收。
19. 未完成性工具化：ghost/archive 跨模式可用，不只在 exploration 有价值。
20. 逃生舱退化：中性记录但监控相关性；长期依赖进 warnings，防止 LLM 退回直写坐标。
21. **v0.5 MCP 同步限制**：长事务/Critic/diffusion 必须 Job 化；MCP 工具返回 job_id；避免超时。
22. **v0.5 渲染缓存一致性**：缓存键含 scene_hash/mode/region/lod/seeds/versions；缓存不是权威。
23. **客户端 stale（v0.6 更新）**：retry-on-stale + changes_since_base 摘要 + 幂等键；UI 手势合并为单 commit；高并发下变更型 job 用三分支验证，必要时区域租约。
24. **v0.5 Job/事件幂等**：幂等键、重试、取消、事件顺序；审计。
25. **v0.5 闸门安全**：token 短时效、绑定操作/目标、不可自签；越权拒绝。
26. **失控 agent 资源耗尽（v0.6 替换多租户项）**：每场景/每会话资源上限（元素/笔画/job/分辨率/求解器规模）；job 队列限额；外部场景导入消毒；单租户默认，不做租户隔离。
27. **v0.5 渲染确定性跨环境**：字体、GPU、diffusion 版本；pinned 版本 + 哈希；不可复现则标记。
28. **v0.5 过早平台化**：先用形态 A 验证 A0.5；平台组件按需引入，避免复杂度压垮假设验证。
29. **v0.5 单体诱惑**：demo 可单体，平台不可；单体锁死 actor/人机协作/审计。
30. **v0.6 证据库增长**：内容寻址去重 + TTL/归档策略；judged 工件永久存档但可冷存储。
31. **v0.6 变更型 job stale 率**：高并发编辑下优化器结果易过期；三分支验证 + 区域未变判定；必要时短租约。
32. **v0.6 规范化漂移**：canonical JSON 规则与求解器 epsilon 版本化；schema 迁移需重放回归。
33. **v0.6 agent 策略混淆**：基线对比 pin agent_policy_vN；策略差异显式报告为实验因子。

---

## 20. 结语

本系统把构图从“构造精确几何”转变为“声明意图与关系，由系统求解、测量并查询渲染”。

v0.5 的部署诚实化：**内核是服务，MCP 是接口，agent 是客户端，渲染是系统眼睛——不是 agent 的眼睛。** 不做单体 agent 绘图系统；Scene 权威在服务端；agent/UI/CLI 无状态；渲染端必需但独立；Critic 是证据服务；Diffusion 是局部 worker；闸门独立签发；长任务异步化。

v0.4 的诚实化修正继续保留：actor 可以盲，系统不能盲；但测量不是审美本身。完成是模式，过程可见性是跨模式属性。Track A 与 Track B 共享内核，但验收解耦。

v0.6 的契约诚实化：**内容与证据分离，测量不移动 head；变更型 job 有事务边界；描述有单一事实源；闸门有审批闭环；单租户是默认，多客户端不是多租户。** 服务化的代价不是组件数量，而是边界上的语义——本版把语义补齐。

系统不替 LLM“随便画几笔”，而是让它在成本预算、证据报告、动作先验与显式完成协议之下，决定哪几笔值得存在。

毕加索的六笔是四十年功力的压缩终点。本系统不假装拥有那四十年——它把压缩拆成可测量的约束、可替换的先验、可审计的决策，让每一笔的存在理由都能被质询。但测量是证据，不是审美本身；系统最终要保留的，是“是什么”与“还能是什么”并存的未决空间。

---

## 附录 A：v0.5 → v0.6 变更对照

| 评审点 | v0.6 变更 | 章节 |
|---|---|---|
| P0 证据回写污染 DAG/缓存/并发 | 内容/证据分离：measured 移出 scene；内容寻址证据库；描述查询时 join；重放三分 | §3.25, §5.5, §5.11, §6.4, §6.10, §8.4, §15 |
| P0 变更型 job 无事务契约 | pin base_commit+目标区域；完成时三分支验证（提交/安全 rebase/stale 拒绝）；suppress/T3/diffusion 回写统一 | §3.26, §5.6, §6.9, §11.2, §13.3 |
| P0 描述所有权错位 | describe 归 Kernel；Render 只做光栅+computed；字体度量为 Kernel 同步依赖；三方 join | §5.2, §5.4, §5.11, §7.6 |
| P0 rebase 名不副实/无幂等 | retry-on-stale 正名 + changes_since_base 摘要；apply_ops idempotency_key；UI 手势合并+WS 预览 | §5.5, §7.1, §14.5, §15 |
| P1 形态 A 闸门死锁 | 审批请求生命周期；策略预授权≠自签；本地 gate stub；token 走 env/单次 nonce | §5.7, §5.8, §7.3 |
| P1 A1 过载/过早平台化 | A1 拆 A1a/A1b；乐观并发与幂等提前至 A0 | §18 |
| P1 图表寻址边界 | chart_spec 提交时展开；generated_from/detached；LOD 折叠 | §6.3, §9.5 |
| P1 存储/确定性未定义 | 对象先写+head CAS；快照+增量链；canonical JSON；求解器确定性；字体哈希 pin | §5.5, §10.1, §15 |
| P2 多租户范围蔓延 | 移除多租户/租户隔离（5 处）；单租户默认；资源上限改名防失控 agent；威胁模型小节 | §2.2, §3.27, §5.7, §5.8, §5.9, §5.12, §19.26 |
| P2 威胁模型缺位 | actor 不可信/导入消毒/导出消毒/资源上限/本机认证/token 防重放 | §5.12 |
| P2 参考 agent 策略混淆 | agent_policy_vN 版本化，跨基线 pin，实验因子报告 | §16, §17.1 |
| P2 措辞/命名/MCP 细节 | “可选约束必须测”修正；micasso→strocasso；notifications/long-poll；oneOf schema | §7.1, §7.3, §8.4 |
| 证据库/契约新风险 | 证据增长、job stale 率、规范化漂移、策略混淆 | §19.30–33 |

## 附录 A2：v0.6 → v0.6.1 契约一致性修订

| # | 修订 | 章节 | 契约编号 |
|---|---|---|---|
| 1 | diffusion 回写只提交内容层 | §13.3 | C-01/C-18 |
| 2 | describe join 降级（not_computed/not_measured/include_computed） | §5.11, §6.7 | C-03 |
| 3 | 证据 join 匹配当前内容哈希 + freeze 校验 | §6.10 | C-04 |
| 4 | 依赖闭包 + reapply_on_new_head + 重验约束 | §5.6, §6.9, §11.2, §13.3 | C-05 |
| 5 | 幂等键三元组语义 | §5.5 | C-06 |
| 6 | font_metrics/font_files pin + 规则版本化 | §6.2 | C-10 |
| 7 | 单租户 ≠ 单用户 | §2.2, §5.9 | C-09 |
| 8 | 预授权版本化/显式开关/高风险默认人工/agent 不改策略 | §5.7 | C-08 |
| 9 | 审批状态机 + 拒绝审计 | §5.7 | C-08 |
| 10 | detached 约束保留 + 外部约束转 placeholder | §9.5 | C-11 |
| 11 | A0.5 可用 A0 子集；证据库空壳；B0 依赖证据契约 | §18 | — |

类型层强制与测试索引见 `contracts.md`；schema 变更见 `schemas/`（schemars 生成）。

## 附录 B：建议落盘文件

```text
docs/design-v0.6.md              # 本文档
schemas/scene.schema.json
schemas/stroke.schema.json       # 无 measured 字段（证据外置）
schemas/constraint.schema.json
schemas/commit.schema.json
schemas/visual_description.schema.json
schemas/critic_report.schema.json
schemas/job.schema.json          # 含 mutation 块
schemas/evidence_entry.schema.json
api/mcp_tools.yaml               # 6 端点 + op 联合 + oneOf + idempotency_key
api/rest_openapi.yaml            # UI REST/WS（含审批请求端点）
api/cli.md                       # strocasso CLI 协议
deploy/form_a.md                 # 形态 A 最小闭环（含本地 gate stub）
deploy/form_b.md                 # 形态 B 平台（单租户）
eval/baselines.md                # agent_policy pin 规则
eval/a0_5_blind_loop.md
eval/track_b_dod.md
eval/agent_policy.md             # 参考 agent 策略版本化
ontology/roles.yaml              # role 起始词表（下一轮产出）
prior/t1_templates.md            # T1 模板规格（下一轮产出）
examples/tx_sequence.jsonl
examples/stroke_sequence.jsonl
```

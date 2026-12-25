# Strocasso 仓库工程设计（GitHub 可发布）

**版本**：v0.1  
**对应**：`docs/design-v0.6.md` + 《Strocasso 启动提示词 v0.1.0》  
**问题**：(1) Rust 是否合适；(2) 可发布仓库的软件包工程如何组织。  
**结论先行**：**Rust 合适，且对内核层接近最优**；最终形态是 **Rust workspace（系统）+ Python sidecar（eval 分析/Track B 研究）**，多语言边界恰好落在 v0.6 已定义的 CLI/JSONL/job 契约上。

---

## 1. 语言选型

### 1.1 判定依据：本系统的承重需求

v0.6 的契约不变量中，有五条直接决定语言选型权重：

1. **确定性重放**：同日志+同种子+同版本 → 同 scene_hash（canonical JSON、固定 epsilon、确定性主元序、字体哈希 pin）。
2. **契约即类型**：declared/measured/judged/computed 不混写；内容无 measured；证据内容寻址；幂等键绑定；审批状态机。
3. **ID 引用数据模型**：场景图/commit DAG 全部用不透明 ID 引用，无指针共享。
4. **headless 渲染确定性**：跨平台同输入同像素（无 GPU、无系统字体依赖）。
5. **长期运行的服务内核**：并发、内存安全、无 GC 停顿。

### 1.2 组件适配矩阵

| 组件 | Rust 适配 | 关键 crate | 备注 |
|---|---|---|---|
| 约束求解器 | ★★★★★ | `cassowary`（ratatui 维护的纯 Rust Cassowary） | 原生支持 required/strong/medium/weak + stay + 增量；**冲突解释（最小冲突集）需自建一层**，见 §5.2 |
| 内核/事务/DAG | ★★★★★ | `serde`/`serde_json`/`rusqlite`/`sha2`/`slotmap` | ID 引用模型天然 borrow-friendly：Scene 拥有 HashMap，ID 是键，无需 Rc/RefCell |
| canonical JSON + 哈希 | ★★★★★ | `serde_json` + BTreeMap + 定点序列化 | 规则可版本化、可测试 |
| MCP Server | ★★★★☆ | `rmcp`（官方 Rust SDK） | stdio + streamable HTTP；tools/resources/notifications 齐全 |
| headless 渲染 | ★★★★★ | `tiny-skia` + `resvg`/`usvg` | **纯 Rust、无 GPU、无系统依赖**，为确定性光栅化设计；比 cairo/skia 绑定更适合重放契约 |
| 字体度量 | ★★★★★ | `rustybuzz` + `ttf-parser` + `fontdb` | 纯 Rust shaping/度量；kernel 与 render 共享同一实现（v0.6 §5.11 要求） |
| CLI | ★★★★★ | `clap` | 无争议 |
| 参考 agent | ★★★★☆ | `reqwest` + `tokio` | 薄客户端（读描述→批量 ops→重试）；策略版本化是配置不是代码 |
| JSON Schema | ★★★★★ | `schemars` | **从 Rust 类型生成 schemas/，单一事实源**，CI 校验同步 |
| A0.5 实验分析 | ★★☆☆☆ | — | 熵/统计/绘图用 Python 更省力；走 CLI+JSONL 边界 |
| Track B T3（可微渲染+CLIP） | ★★☆☆☆ | `candle`/`ort` 可做推理 | 训练/优化生态在 Python；**放在 job/服务边界之后的 sidecar**，v0.6 已预留该边界 |
| Critic 识别器推理 | ★★★☆☆ | `ort`（ONNX）/`candle` | A0 不做；B0 时可选 Rust 推理或 Python sidecar |

### 1.3 Rust 的特定红利：契约在编译期不可违反

| v0.6/v0.6.1 契约 | Rust 编码 | 违反后果 |
|---|---|---|
| 内容无 `measured` | 内容类型**根本没有该字段**；证据是独立 `EvidenceEntry` | 编译错误 |
| 四类来源不混写 | `enum SourceTag { Computed(..), Measured(..), Judged(..), Declared(..) }`，描述字段带标签 | 编译错误 |
| 证据匹配当前内容哈希 | `ContentKey([u8;32])` newtype；join 函数签名要求 current key | 类型不匹配 |
| 幂等键绑定 (actor, scene, ops_hash) | `IdempotencyKey` 结构体三字段，构造即绑定 | 无法伪造单字段键 |
| 审批状态机 | `enum ApprovalState { Pending, Approved, Denied, Expired, Revoked }` + 穷尽匹配转移 | 漏态编译警告 |
| 变更型 job 三分支 | `enum MutationValidation { Committed, ReappliedOnNewHead, StaleRejected }`，提交路径只接受前两者 | 静默提交不可表达 |
| declared 不得 freeze | `freeze(evidence: EvidenceRef)` 与 `freeze_override(reason, actor)` 是两个函数 | 无证据 freeze 走显式 override 通道 |
| 测量不移动 head | 证据写入 API 不返回 CommitId，签名上无法提交 | 编译期隔离 |

这是 Python/Go/TS 都给不了的：**契约测试守行为，类型系统守结构**。

### 1.4 代价与弱点（诚实列出）

1. **编译时间与迭代速度**：实验性 agent 策略调优在 Rust 里比 Python 慢。对策：策略是版本化配置（TOML/模板），不是代码；eval 分析在 Python。
2. **冲突解释需自建**：cassowary crate 报告 required 冲突，但最小冲突集+repair_options 需要诊断层（v1 用贪心移除法，见 §5.2）。
3. **ML 研究生态弱**：T3 生成优化、识别器训练不在 Rust 做。对策：job/服务边界后的 Python sidecar（架构已预留）。
4. **学习曲线**：团队 Rust 熟练度未知 → open_questions，最小默认"可行"；types-first、小 PR 降低风险。
5. **工具链已就位**：stable 1.101.0 安装于 `commander_test/bin`（避开 home 配额），`source bin/env.sh` 激活；官方 CDN 本机实测 ~50KB/s，已配 rsproxy 镜像。

### 1.5 替代方案对比

| 方案 | 优势 | 对本系统的致命弱点 |
|---|---|---|
| Python 全栈 | 迭代快、ML 生态、eval 顺手 | 确定性/重放难保证（浮点序列化、库版本漂移）；GIL 与长驻服务性能；类型契约弱；打包分发痛苦 |
| Go 全栈（本机已装 1.26） | 服务简单、并发好、单二进制 | 求解器/纯 Rust 级确定性渲染生态缺（需 cgo 绑定，破坏确定性）；泛型表达力弱，契约类型化收益小；数值计算摩擦 |
| TypeScript 全栈 | MCP/UI 生态好 | 求解器与 headless 确定性渲染弱；number 精度模型不适合重放契约；内核长驻性能一般 |
| **Rust 系统 + Python sidecar（推荐）** | 内核确定性+类型契约+纯 Rust 渲染栈；研究/分析在 Python | 双工具链；边界需纪律（恰好 v0.6 已定义边界） |

**判定**：合适。系统的承重墙（确定性、契约、求解、渲染）正是 Rust 的强项；弱项（ML 研究、实验分析）已被架构隔离在边界之外。

---

## 2. 仓库布局

```text
strocasso/
├── Cargo.toml                    # workspace；[workspace.dependencies]；统一 version
├── rust-toolchain.toml           # pin stable 版本（确定性前提）
├── rustfmt.toml / clippy.toml / deny.toml
├── LICENSE-MIT / LICENSE-APACHE  # Rust 惯例双许可
├── README.md / CONTRIBUTING.md / CHANGELOG.md / SECURITY.md
├── contracts.md                  # 契约不变量（v0.7 抽取，提前占位，测试引用它）
├── open_questions.md             # 不确定处 + 最小默认（启动提示词 §9）
├── crates/
│   ├── strocasso-types/          # 内容类型 + canonical JSON + ContentKey + SourceTag
│   ├── strocasso-solver/         # cassowary 封装 + stay/anchor + 冲突诊断 + 表达式文法
│   ├── strocasso-fonts/          # rustybuzz/ttf-parser 度量；kernel 与 render 共享
│   ├── strocasso-evidence/       # EvidenceStore trait + 内容寻址实现 + noop（Track A）
│   ├── strocasso-gate/           # Gate trait + 审批状态机 + 本地 stub
│   ├── strocasso-kernel/         # Scene/DAG/head CAS/apply_ops/去重/describe/派生索引
│   ├── strocasso-render/         # tiny-skia/resvg headless；computed 几何量；渲染缓存
│   ├── strocasso-jobs/           # job 管理 + 变更型三分支（依赖闭包）+ 事件 trait
│   ├── strocasso-mcp/            # rmcp 6 工具 + oneOf(schemars) + notifications
│   ├── strocasso-agent/          # 参考 agent + agent_policy 版本化加载
│   └── strocasso-cli/            # strocasso 二进制（组合根）
├── schemas/                      # ★ 由 schemars 从 types 生成，CI 校验同步，不手写
├── api/                          # mcp_tools.yaml / cli.md /（rest_openapi.yaml @A1b）
├── docs/                         # design-v0.6.md / adr/ / deploy/ / repo-engineering.md
├── eval/                         # a0_5_blind_loop.md + harness/(Python,uv) + results/
├── examples/                     # tx_sequence.jsonl / stroke_sequence.jsonl
├── fixtures/                     # golden scenes / 重放向量 / 契约测试向量 / 损坏场景
├── assets/fonts/                 # pin 字体文件 + hash manifest（OFL 许可）
├── policies/                     # agent_policy_v1.toml ...（版本化实验因子）
├── xtask/                        # schema-gen / smoke / 依赖方向检查 / replay-check
└── .github/workflows/            # ci.yml / release.yml / schema-check.yml
```

---

## 3. Crate 划分与依赖规则

### 3.1 职责与依赖

| crate | 职责 | 内部依赖 | A0 必需 |
|---|---|---|---|
| types | 内容类型、canonical JSON、内容哈希、来源标签、ID newtype | 无 | ✅ |
| solver | 增量求解、优先级/stay/anchor、冲突诊断、表达式解析 | types | ✅ |
| fonts | 字体度量（同步）、字体哈希 manifest | types | ✅ |
| evidence | EvidenceStore trait；内容寻址 fs 实现；noop | types | ✅（noop 空壳） |
| gate | Gate trait、审批状态机、token 类型、本地 stub | types | ✅（stub） |
| kernel | Scene 状态、commit DAG、head CAS、apply_ops、幂等去重、describe（relations 优先/LOD）、派生索引 | types, solver, fonts, evidence(trait), gate(trait) | ✅ |
| render | 光栅化（draft/formal/line_only）、computed 几何量、缓存 | types, fonts | ✅ |
| jobs | job 句柄、变更型三分支验证（依赖闭包）、事件 trait | types, kernel | ✅（最小同步实现） |
| mcp | rmcp 适配器：6 工具、oneOf schema、notifications | types, kernel, jobs | ✅ |
| agent | LLM 客户端、策略加载、读描述→批量 ops→重试循环 | types + 客户端协议 | ✅（A0.5 用） |
| cli | `strocasso` 二进制：serve/apply/describe/render/replay/export/gate/agent | 全部（组合根） | ✅ |

### 3.2 依赖方向铁律（xtask 检查，CI 强制）

```text
types ← solver / fonts / evidence / gate ← kernel ← jobs ← mcp ← cli
                                  render ←──────────────────────┘
kernel ✗→ render（描述不依赖渲染；字体经 fonts 共享）
agent  ✗→ kernel 内部（只经 MCP/CLI 契约，与外部 actor 同权）
```

- **kernel 不得依赖 render**：v0.6 §5.11 描述单源的代码化。
- **agent 不得依赖 kernel 内部**：参考 agent 与任何外部 actor 走同一契约，否则 A0.5 测的是特权客户端。
- 用 `xtask dep-check`（解析 `cargo metadata`）在 CI 中强制；违反即红。

### 3.3 进程可合，边界不可合

形态 A 允许**单二进制** `strocasso serve` 宿主 kernel+render+mcp+gate stub（进程内 trait 实现）。这不违反"不做单体平台"——v0.5 禁的是*状态与 actor 锁死在一个进程*，不是进程数量。将来拆服务 = 把 trait 实现换成 RPC，领域代码零改动。**crate 边界是契约，进程边界是部署选择。**

---

## 4. 数据与存储工程

- **元数据**：`rusqlite`（单文件、嵌入式）——head 单行 CAS（`UPDATE ... WHERE head=?` 检查受影响行数）、幂等去重表、审批请求表、job 表。
- **对象**：内容寻址文件系统（`objects/sha256/xx/xxxx...`），不可变；**先写对象，后 CAS head**（v0.6 §5.5 存储契约的字面实现）。
- **快照策略**：周期全量 scene 快照 + 快照间增量 op 链；`scene.json` 导出是快照视图。
- **canonical JSON（canonical_v1）**：键序固定（BTreeMap）、浮点定点 6 位十进制序列化、无空白；规则本身带版本号入 commit。
- **证据库**：`evidence/<content_key>/<instrument>/<seed>.json`；judged 工件永久存档（可冷存储）；Track A 用 noop 实现，接口先立。

---

## 5. 确定性工程

### 5.1 工具链与数值

- `rust-toolchain.toml` pin stable；CI 与 release 均 `--locked`。
- Rust 无 fast-math、不重结合浮点：同源码同输入 → 同 IEEE754 运算序列。
- 求解器坐标内存中 f64，**canonical 序列化时定点化**；epsilon 与主元序规则版本化（`solver_rules_v1`）。
- 跨平台重放 CI gate：同一 fixture 在 ubuntu/macos/windows 重放，scene_hash 必须相等。

### 5.2 求解器

- 基于 `cassowary` crate：Strength 四级、stay 约束（每个已求解坐标弱 stay）、anchor 提升 strong、增量 add/remove。
- **冲突诊断层（自建）**：required 冲突时，贪心移除法定位最小冲突集 v1；输出 `conflicts + explanation + repair_options`（错误契约）。v2 再做 IIS 精化。
- 表达式文法（`12px`/`70%canvas`/`0.7*parent.w`）：手写递归下降或 `winnow`；提交时引用图环检测。
- proptest 性质：**未触碰元素位移 = 0**（stay 有效性）；canonical roundtrip 幂等。

### 5.3 渲染与字体

- `tiny-skia` 纯 Rust 光栅化：无 GPU、无系统字体、跨平台像素一致。
- 字体文件入 `assets/fonts/`（默认 Inter，OFL 许可），hash manifest 写入 `pinned_versions.font_files`；`fontdb` 只加载 pin 字体，不扫系统。
- 渲染缓存键：scene_hash/mode/region/lod/seeds/versions；缓存可全删重建。
- 所有随机性（jitter/prior/diffusion）种子入 commit。

---

## 6. 测试策略（先写测试，对应启动提示词 §9/§10）

| 验收点 | 测试位置 | 手段 |
|---|---|---|
| 幂等重试（响应丢失/同键异 ops 拒绝/异 base 返原结果+current_head） | kernel/tests/contract_idempotency.rs | 集成 |
| 变更型 job 三分支 + 依赖闭包 + reapply 后重验约束 | jobs/tests/contract_mutation.rs | 集成 |
| 证据 join 不移动 head；旧证据标 stale_for_current_content | evidence+kernel/tests/contract_evidence.rs | 集成 |
| judged 工件重放只取回 | kernel/tests/contract_replay.rs | golden |
| 图表 detached 幸存；被覆盖元素外部约束转 placeholder/warning | kernel/tests/contract_chart.rs | 集成（A1a） |
| 外部场景导入消毒 | types/tests/contract_sanitize.rs | 单元 |
| 手势合并（A1b） | jobs/tests/contract_gesture.rs | 集成 |
| 描述降级（Render/Evidence 不可用 → not_computed/not_measured，结构查询不阻塞） | kernel/tests/contract_describe_degrade.rs | 集成 |
| freeze 校验内容键匹配 | kernel/tests/contract_freeze.rs | 集成 |
| 求解稳定性（未触碰不动） | solver/tests/proptest_stability.rs | proptest |
| VisualDescription 黄金快照 | kernel/tests/snapshots/ | insta |
| 跨平台重放一致 | xtask replay-check + CI matrix | fixture |
| A0 冒烟 | xtask smoke-a0 | 脚本：建图→加图例→主图不动→重试安全 |

原则：**每个契约点先红后绿**；contracts.md 的每条不变量至少一个命名测试引用其编号。

---

## 7. CI/CD 与发布

### 7.1 工作流

- **ci.yml**（PR/push）：matrix ubuntu/macos/windows × pinned toolchain；`fmt --check`、`clippy -D warnings`、`cargo test --workspace --locked`、schema 同步检查、dep-check、跨平台 replay gate。
- **schema-check.yml**：`xtask schema-gen` 后 `git diff --exit-code schemas/`——**schemas 与 Rust 类型漂移即红**。
- **release.yml**（tag `v*`）：`cargo-dist` 构建 strocasso 三平台二进制 + checksums + GitHub Release；可选 crates.io 发布（初期全部 `publish=false`，契约稳定后再开放 types/kernel）。

### 7.2 版本与治理

- workspace 统一版本 `0.x.y`；契约破坏性变更升 minor（0.x 期）并记 CHANGELOG。
- Conventional Commits + `git-cliff` 生成 changelog。
- `cargo-deny`（licenses/advisories/bans）+ dependabot + SECURITY.md。
- ADR：`docs/adr/NNNN-*.md`；重要决策（语言选型、cassowary 冲突诊断 v1、单二进制形态 A、schemas 生成制）各立一篇，不静默改设计。
- 许可：MIT/Apache-2.0 双许可（Rust 惯例，利于 crates.io 生态兼容）。

---

## 8. 里程碑 → 工程映射

| 里程碑 | crate/目录动作 | 验收 |
|---|---|---|
| v0.6.1 | types 编码契约（无 measured/来源标签/幂等键结构/审批态）；contracts.md；schemas 生成；§13.3 diffusion 回写只提交内容层 | 契约测试先红 |
| A0 | solver/fonts/kernel/render/gate-stub/mcp/cli 最小实现；evidence noop；jobs 同步最小 | 冒烟：普通 LLM 完成简单布局；编辑不重排；重试安全 |
| A0.5 | eval/harness（Python,uv）+ fixtures 损坏场景 + policies/agent_policy_v1 | 协议+结果+回炉建议；不通过则停 |
| A1a | kernel：派生索引/双向寻址/图表展开(generated_from/detached)/LOD | 复合图表；图表内部可寻址 |
| A1b | 新 crate：strocasso-rest（axum+WS）；jobs 异步化+事件总线；web/（Canvas，TS，独立包） | 人机同编；手势合并；组件按需 |
| Track B | evidence 实装；critic sidecar（Python 或 ort）；prior 引擎 T1/T2（Rust）T3（Python sidecar，job 契约） | B0 闸门先行 |

---

## 9. A0.5 实验工程

- **harness**：`eval/harness/`（Python + uv，独立 pyproject，不进 Cargo workspace）。驱动 `strocasso` CLI/MCP，语言边界 = 契约边界。
- **fixtures**：`fixtures/broken_scenes/`——已知布局错误 + 已知修复目标（约束违反/遮挡/溢出），每个带 ground-truth 终态。
- **流程**：注入损坏 → agent 仅读 `describe(summary/relations)` → 批量 ops 修复 → 比对终态。
- **指标输出**：`eval/results/*.jsonl`——修复成功率、误判率、新错误引入率、描述信息增益（探针问答后验熵降）、tokens/事务数。
- **公平性**：所有基线 pin 同一 `agent_policy_vN`；策略差异显式报告为因子。
- **判定**：不通过 → 回炉描述信息架构（LOD/关系措辞/归一化坐标），不堆 A1b。

---

## 10. 风险与开放问题（最小默认）

| # | 问题 | 最小默认 |
|---|---|---|
| 1 | 工具链（已解决） | stable 1.101.0 装于 `commander_test/bin/{rustup,cargo}`，home 零写入；`source bin/env.sh`；rsproxy 镜像（dist + sparse 索引）；冒烟已过 |
| 2 | 团队 Rust 熟练度未知 | 默认可行；types-first + 小 PR + clippy 严格模式降风险 |
| 3 | cassowary 无最小冲突集 | 贪心移除诊断 v1；repair_options 先覆盖常见冲突模式 |
| 4 | T3/Critic ML 生态 | Python sidecar 走 job 契约；Rust 侧仅 trait 边界 |
| 5 | LLM provider | OpenAI 兼容端点，env 配置（STROCASSO_LLM_BASE_URL/KEY/MODEL） |
| 6 | 字体选择 | Inter（OFL）；hash manifest pin |
| 7 | 许可/仓库名 | MIT/Apache-2.0；github.com/<org>/strocasso |
| 8 | Go 备选（本机已装） | 不推荐：确定性渲染栈与类型契约收益损失大；若团队强烈偏好 Go，内核可行但需 cgo 渲染绑定，重放契约风险上升 |
| 9 | SQLite vs 纯文件 | rusqlite（head CAS/去重/审批天然需要事务）；对象仍走内容寻址文件 |

全部同步写入 `open_questions.md`，不猜需求。

---

## 11. 启动顺序（前十个提交）

1. repo init：workspace + CI 骨架 + LICENSE/README/contracts.md 占位 + open_questions.md
2. `strocasso-types`：内容类型（无 measured）+ canonical_v1 + ContentKey + SourceTag；schemars → schemas/
3. 契约测试骨架（全红）+ ADR-0001 语言选型
4. `strocasso-solver`：cassowary 封装 + stay/anchor + 贪心冲突诊断 + proptest
5. `strocasso-fonts` + `strocasso-kernel` 最小：DAG/head CAS/apply_ops/去重/describe(relations)
6. `strocasso-render`：tiny-skia draft/formal + computed 几何量
7. `strocasso-gate` stub + `strocasso-mcp` 6 工具（oneOf + notifications）
8. `strocasso-cli` + `strocasso-agent` + xtask smoke-a0（A0 冒烟绿）
9. `eval/harness` + fixtures + A0.5 运行 → 结果与结论
10. v0.6.1 文档修订落地 + v0.7 收敛（引用 contracts.md）

**优先级不变**：contracts.md > A0 Kernel > A0.5 > 其他。

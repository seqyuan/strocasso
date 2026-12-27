# Open Questions（最小默认）

不确定处写在这里，不猜需求。每项给最小默认，改动需 ADR。

| # | 问题 | 最小默认 | 状态 |
|---|---|---|---|
| 1 | Rust 工具链位置 | 已装 `commander_test/bin/{rustup,cargo}`（避开 home 1G 配额）；`source bin/env.sh`；rsproxy 镜像 | ✅ 已解决 |
| 2 | 团队 Rust 熟练度 | 默认可行；types-first + 小 PR + clippy 严格 | 开放 |
| 3 | cassowary 最小冲突集 | ✅ IIS v2（删除过滤，不可约不可行子集，确定性序）；repair_options = 降优先级 + 成员移除 | ✅ 已解决（P4） |
| 4 | T3/Critic ML 生态 | Python sidecar 走 CLI/JSONL 契约；Rust 侧仅 trait 边界（CriticBackend 入 types）；内环 CLIP 零样本 + 外环 qwen4-max VLM | ✅ ADR-0006（B0） |
| 5 | LLM provider | 已用 pi 配置 alibailian（qwen4-max，OpenAI 兼容，enable_thinking:false，视觉可用）；harness 运行时读 models.json，不硬编码 | ✅ A0.5 已用 |
| 6 | 字体选择 | ✅ P3 实装：InterVariable.ttf 入库 + metrics_v1（ttf-parser/rustybuzz，ADR-0008）；StubMetrics 保留测试/回退；CJK 1em fallback 约定 | ✅ 已解决 |
| 7 | 许可/仓库名 | MIT/Apache-2.0 已定；仓库名工作假设 seqyuan/strocasso（mkdocs.yml 已用），待用户确认后同步 Cargo.toml repository | 待确认 |
| 8 | Go 备选 | 不推荐（确定性渲染栈/类型契约损失）；见 repo-engineering §1.5 | 已判定 |
| 9 | 元数据存储 | rusqlite（head CAS/去重/审批）+ 内容寻址文件对象为终态；A0 用 state.json。**过渡已落地（v0.1.3）**：store 目录 advisory flock 单写者，第二进程 fail-fast（StoreLocked），drop 释放；跨进程 lost-update 关闭。**审稿 P5.5**：serve-http 写 endpoint.json，CLI 遇 StoreLocked 自动转发 REST（验活后），单写者不变量保留、CLI 退化为客户端。**CRDT 权威化：ADR-0009 已接受采纳 A**（Captain 裁决）——CRDT 仅作合并工具（P8.2）不入权威，维持乐观并发+单写者。**P10 已落 redb 存储终态**：meta.redb（head 行级 CAS + commits/meta 表）+ 每 commit 快照文件替代 state.json；存量自动迁移。选 redb（纯 Rust）而非 rusqlite——bundled sqlite 需 musl-gcc（本机缺），redb 零 C 依赖保 musl 静态（#15）。flock 保留作活会话单写者守卫（P5.5/P7 不动）。**P11 多写者切换已落**：移除 flock，redb 写事务跨进程序列化 + head CAS 乐观并发；apply_ops/branch_op 自动 CAS 持久化（含 dedup）+事件发射；serve DB watcher 轮询 durable head，外部直写→重载+发 Committed/StrokeDelta（reactor 渲染，画布可见）；CLI 直写不再转发（P5.5 转发降为 dormant fallback）。live 验证并发直写+watcher 同步 | 已判定（A 采纳；P10 存储 + P11 多写者已落） |
| 10 | 契约测试骨架形态 | 行为测试先写为 `#[ignore]`（ADR-0004）；A0 已转绿 12，余 4（A2/A1a/A1b） | 进行中 |
| 11 | canonical 浮点精度 | 定点 6 位小数（canonical_v1）；求解器内存 f64 | 已判定 |
| 12 | scene_hash 覆盖范围 | 内容投影，不含 head/branch/索引元数据/存储引用 | 已判定 |
| 13 | A0.5 鲁棒性 | k=1 首轮已通过（裕度大）；k=3 多数表决 + 跨模型复现为可选后续 | 开放 |
| 14 | E4 欠约束修复引导 | repair_options 增加"弱优先级补自由度"提示（A0.5 失败模式分析） | 开放（A1a 顺带） |
| 15 | Release Linux glibc 兼容 | 根治已实施：x86_64-unknown-linux-musl 静态目标（零 C 依赖）；本机 static-pie 验证通过，glibc 2.28 可跑；CI 矩阵已加，待 v0.1.1 发布。注：审稿 P5.5 后 reqwest 亦为 CLI 运行时依赖（blocking、default-features=false、无 TLS，纯 Rust），musl 静态不受影响 | 已解决（待发布） |
| 16 | 笔触语义接入 solver + critic 默认接线 | **P6 已落**：P6.1 stroke 以平移自由度接入 solver（coincide 锚点约束「轮心=后叉端点」+ relative_to/absolute/align，anchor 接 stroke，economy 平移不变，C-13 稳定，describe constraint_status）；P6.3 critic sidecar 自动探测（配置 python+脚本在→sidecar，否则 stub 仪器串显式标注）；P6.4 回放（/commits + render-at-commit + 画布时间轴滑块）。**余 P6.2**：group/role 寻址（describe/critique/freeze 按部件聚合） | 进行中（P6.2 余） |
| 17 | 实时流式成像（人机共视） | **P7/P8/P9 已落**：P7 StrokeDelta 向量差 + RenderReady 推送 + SSE + 画布增量渲染；P8.1 渐进光栅帧；P8.2 strocasso-crdt（Loro 合并引擎 + /crdt/merge）；P9 流式扩散（DiffusionProgress + inpaint_stream + SidecarDiffusion + sidecar/diffusion.py + /diffuse job，C-18 回写）。**权威约束**：CRDT 为合并层非权威（C-17），权威化需 ADR。**决策**：ADR-0009 已采纳 A（CRDT 仅合并工具不入权威）；real diffusers 后端为**按需启用、非必须**（Captain 同意：核心是矢量构图，diffusion 仅局部精修增强；需 GPU/模型时设 STROCASSO_DIFFUSION=real，代码无需改） | 已闭环（real 模型按需） |

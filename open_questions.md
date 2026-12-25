# Open Questions（最小默认）

不确定处写在这里，不猜需求。每项给最小默认，改动需 ADR。

| # | 问题 | 最小默认 | 状态 |
|---|---|---|---|
| 1 | Rust 工具链位置 | 已装 `commander_test/bin/{rustup,cargo}`（避开 home 1G 配额）；`source bin/env.sh`；rsproxy 镜像 | ✅ 已解决 |
| 2 | 团队 Rust 熟练度 | 默认可行；types-first + 小 PR + clippy 严格 | 开放 |
| 3 | cassowary 最小冲突集 | 贪心移除诊断 v1；repair_options 先覆盖常见模式 | 开放（A0） |
| 4 | T3/Critic ML 生态 | Python sidecar 走 job 契约；Rust 侧仅 trait 边界 | 开放（Track B） |
| 5 | LLM provider | OpenAI 兼容端点；env：STROCASSO_LLM_BASE_URL/KEY/MODEL | 开放（A0.5） |
| 6 | 字体选择 | Inter（OFL）；hash manifest pin；未入库前用占位度量 | 开放（A0） |
| 7 | 许可/仓库名 | MIT/Apache-2.0；github.com/strocasso/strocasso（占位） | 开放 |
| 8 | Go 备选 | 不推荐（确定性渲染栈/类型契约损失）；见 repo-engineering §1.5 | 已判定 |
| 9 | 元数据存储 | rusqlite（head CAS/去重/审批）+ 内容寻址文件对象 | 已判定 |
| 10 | 契约测试骨架形态 | 行为测试先写为 `#[ignore]`（CI 绿、红测试可追踪），实现落地即去 ignore；类型层测试直接绿 | 已判定（ADR-0004） |
| 11 | canonical 浮点精度 | 定点 6 位小数（canonical_v1）；求解器内存 f64 | 已判定 |
| 12 | scene_hash 覆盖范围 | 内容投影（elements/strokes/constraints/canvas/layers/themes/economy/mode/dod/process_visibility），不含 head/branch/索引元数据/存储引用 | 已判定 |

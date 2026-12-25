# ADR-0006: B0 Critic 栈实现路径——Python sidecar + CLIP 零样本内环 + VLM 外环

- 状态：已接受（2026-12，续接会话；用户确认"依次做吧"采纳推荐方案 A）
- 上下文：Track B B0 要求"感知即证据"从契约走向实测量（v0.6.1 §8.4，v0.7 §5）。
  证据地基已实装（CriticReport 类型、evidence_key、FsEvidenceStore、describe join NotMeasured）；
  缺仪器本身与编排路径。MCP `query(kind=critique)` 仍为 not_available_in_A0。
- 决策：
  1. **内环识别器**：CLIP ViT-B/32 零样本（openai/clip-vit-base-patch32），输入 `line_only` 光栅，
     role 词表提示模板 `"a line drawing of a {role}"` → softmax p(role)。
     识别度 = max p；多义熵 = §8.3 归一化熵 −Σ p·ln p / ln|roles|。免训练、CPU 可推理。
  2. **外环 VLM**：alibailian qwen4-max 视觉（A0.5 已验证端点，`enable_thinking:false`），
     结构化问卷 → judged CriticReport。凭据运行时读 pi models.json，不硬编码。
  3. **语言边界**（ADR-0001 延续）：两环都在 Python sidecar（`sidecar/critic.py`），
     走 stdin/stdout JSON 契约；Rust 侧仅 trait 边界。
  4. **trait 边界**：`CriticBackend` trait + `CriticRequest/Recognition/Judgement` + 确定性
     `StubCritic` 入 types（仿 RenderBackend/DiffusionWorker 先例）。kernel 经
     `with_critic` 注入编排 `request_critique`；`RenderBackend` 增 `raster` 默认方法
     （默认 Err，结构查询永不依赖，C-03 不变）。dep-check 零新边。
  5. **sidecar 适配器**：`SidecarCritic` 入 jobs crate（只依赖 types + std::process），
     cli/mcp 组合根装配。MCP 内环同步（廉价）；外环经 JobManager 异步（JobKind::Critique 已存在）。
  6. **证据持久化**：CLI/MCP 从 InMemoryEvidence 切换到 `FsEvidenceStore(<store>/evidence/)`——
     judged 工件跨进程重放只取回（C-10）的前提。测量不产生 commit、不移动 head（C-07）。
  7. **确定性与重放**：内环 measured = 固定权重+预处理+CPU float32；instrument 版本串含模型
     revision；evidence_key(fingerprint, render_ctx, instrument, seed) 内容寻址。
     measured 重算或取回；judged 只取回。跨平台位级一致不承诺（measured 允许重算）。
  8. **环境与下载**（home 1G 配额，零写入）：venv `bin/venv-b0`；PIP_CACHE_DIR/HF_HOME/TMPDIR
     落 `bin/cache/`；pip 走 tuna；torch 显式 pin `2.9.1+cpu`（aliyun pytorch-wheels；不 pin 会
     解析到 pypi CUDA 轮子）；模型走 HF_ENDPOINT=hf-mirror.com（huggingface.co 直连实测超时）。
- 理由：
  - CLIP 零样本以最小代价满足 B0 全部验收（可测可重放/域差已知/caveats/head 不动）；
    QuickDraw CNN 需数据集+训练管线+345类→role 映射，周期显著拉长，列为 B0 后可选精化。
  - 域差是 B0 要*测量*的对象而非要*消除*的对象：校准集 = 艺术线条（本系统 stroke 渲染）
    vs QuickDraw 样本，报告识别度/熵分布差与 top-1 准确率。
  - trait 入 types + 组合根装配 = 形态 A 单二进制不变，拆服务时换 RPC 实现零领域改动。
- 代价：CLIP 对线条艺术存在域差（校准报告量化，报告强制 caveats）；sidecar 进程每次调用
  加载模型（~秒级，B0 可接受；常驻 serve 模式是后续优化）；torch CPU 跨平台位级差异由
  measured 重算策略吸收。
- 备选：QuickDraw 小 CNN（训练成本）；onnxruntime + 预导出 CLIP ONNX（仓库可达性不确定）；
  Rust ort/candle（ML 生态弱，ADR-0001 已判定 sidecar）。
- 验收映射：C-07 扩展至 critique 路径；C-04 critique 后内容变更 → stale；C-12 critique 证据
  支撑 freeze；C-10 judged fetch-only + 内容寻址重放；§8.3 熵公式类型层单测。
  B0 未验收前 B1+ 不得宣称感知指标（v0.7 §5 不变）。
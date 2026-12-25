# B0 Critic sidecar（ADR-0006）

Python ML 边界（ADR-0001）：Rust 侧仅 `CriticBackend` trait（types）+ `SidecarCritic`
适配器（jobs）；本目录是仪器实装。协议 = stdin/stdout 单 JSON（`CriticRequest` →
`Recognition`/`Judgement`）。

## 子命令

```bash
python3 sidecar/critic.py recognize  < request.json   # 内环：CLIP 零样本 → role 分布（measured）
python3 sidecar/critic.py judge      < request.json   # 外环：VLM 问卷 → answers（judged）
python3 sidecar/critic.py version                     # 仪器版本
```

## 环境（home 1G 配额，零写入）

- venv：`commander_test/bin/venv-b0`（大盘）；安装走 tuna pypi + aliyun pytorch-wheels/cpu。
- `HF_HOME`：Rust 适配器默认 `<store>/cache/hf`；手动运行时 export 到大盘目录。
  未设时脚本回退 `sidecar/.hf_cache`（已 gitignore）。
- `HF_ENDPOINT`：缺省 `https://hf-mirror.com`（huggingface.co 直连本机实测超时）。
- VLM 凭据：`STROCASSO_LLM_BASE_URL/KEY` 或 pi `~/.pi/agent/models.json`（只读），
  provider alibailian / qwen4-max，`enable_thinking:false`。

## CLI 接入

```bash
STROCASSO_CRITIC=sidecar \
STROCASSO_SIDECAR_PYTHON=../bin/venv-b0/bin/python \
HF_HOME=../bin/cache/hf \
strocasso critique st_012 --seed 7
```

缺省 `STROCASSO_CRITIC` 未设 → StubCritic（诚实占位，仪器串含 stub，caveats 声明）。

## 确定性

固定权重 + 固定预处理 + CPU float32；instrument 串含模型 revision（`_commit_hash`）。
跨平台位级一致不承诺——measured 重放 = 重算或按内容哈希取回（C-10）；judged 只取回。
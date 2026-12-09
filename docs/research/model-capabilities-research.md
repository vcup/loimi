# 联网调研：DeepSeek V4 Flash/Pro、MiniMax M4、Step 5 的能力、成本与路由

**调研日期**：2026-12-09（UTC+9）
**调研问题**：Loimi 复审与实现路由所用的四个具名模型，在编码、Agent、长上下文、多模态、推理、成本与稳定性上的**官方自报事实**、**第三方盲测位置**和**本会话观察**分别是什么？哪些结论可以直接支撑实现/修复/复审的分工，哪些必须标注为不可比或未验证？
**证据等级**：
- `[官方]` 厂商模型卡、API 文档、发布材料、技术报告原文（附一手 URL）
- `[第三方]` 独立评测机构（Artificial Analysis）、LMArena 原始榜单数据集（附一手 URL 与快照日期）
- `[本会话]` 本次会话在 Loimi 仓库中实际读到的审查记录与配置（附仓库路径），**不是**对模型的独立实测
- `[NV]` 未验证：本轮无法取得一手来源或数据自相矛盾

**范围声明**：本文只写调研文档。不修改代码、配置、manifest，不签署任何批准。文中的"官方自报"一律指厂商自己发布的数字，**不因多家厂商都自报就变成可比**；第 8 节专门说明为什么不能跨模型直接横比。

**当前政策说明（2026-12-10，task-131 起）**：本轮的发布必需复审已收敛为只有 `deepseek-official/deepseek-flash`，由同一 Flash 以三个独立上下文 + 异构 prompt 承担集成/证据、WebUI/无障碍、Rust/API/形式化视角。下文所有关于满分四模型分工的结论（尤其"结论摘要"第 9 条与 §8）是**调研当时的历史判断**，保留原文不改写；当前政策与历史判断的差异见 [model-routing](./model-routing.md) 与 [v0.2.0 复审记录 §11](./v0.2.0-review-record.md#11-v020-三视角审查锚点)。MiniMax-M4、Step-5 与 V4 Pro 的能力事实仍然有效，只是不再是发布必需模型。

---

## 结论摘要

**四家厂商在 2026 年下半年把"1M 上下文"做成了共同基线，但四个模型在榜单上被测的东西完全不同：DeepSeek V4.1-Flash 只按文本对话与编码被盲测，MiniMax M4 只出现在 Agent 系列榜，Step 5 只以 Preview 身份上榜。因此"谁更强"在本轮材料里没有可回答的形式；可回答的是"哪个模型在哪条具名证据链上被第三方测过"。**

与本项目直接相关的九条：

1. **`deepseek-flash` 是移动别名，不是版本。** 官方定价页写明 `deepseek-flash` 当前对应 **DeepSeek-V4.1-Flash-1017**，且旧的 `deepseek-v4-flash` / `deepseek-v4-flash-vision-exp` 名称仍被接受但已改路由 [官方](https://api-docs.deepseek.com/quick_start/pricing/)。复审记录里写的模型名**不能**证明被审的是哪一版权重。
2. **`deepseek-v4-pro` 的版本归属出现了官方内部矛盾。** 2026-09-10 发布说明称"自 9 月 14 日起所有 `deepseek-v4-pro` 请求路由到 V4.1-Flash，直至 V4.1-Pro 发布"[官方](https://api-docs.deepseek.com/news/news260910/)；但同一份 Change Log 随后又称"决定继续提供服务、计费不变"[官方](https://api-docs.deepseek.com/updates/)，当前定价页仍把 `deepseek-v4-pro` 标为 **DeepSeek-V4-Pro-0813** 且有自己的单价 [官方](https://api-docs.deepseek.com/quick_start/pricing/)。**本项目把 V4 Pro 当"确定性更强的第四双眼睛"时，必须每次显式核对返回的模型版本，不能假设它就是 0813。**
3. **DeepSeek 自家已公开把 V4.1-Flash 排在 V4-Pro 前面**："多方测试显示 V4.1-Flash 在性能、成本、速度与总耗时上优于 V4-Pro；我们正在淘汰 V4-Pro。"[官方](https://api-docs.deepseek.com/news/news260910/) 这与本项目"V4 Pro 用于更难的因果复核"的经验分工**方向相反**，需要在 §8 处理。
4. **MiniMax M4 目前没有可下载权重。** 官方 README 只写 "We will release the weights soon." [官方](https://github.com/MiniMax-AI/MiniMax-M4)；Hugging Face `MiniMaxAI` 组织下截至本轮**没有** M4 仓库（本轮只找到第三方 distill/pretrain 仓库）[本会话，HF API `https://huggingface.co/api/models?author=MiniMaxAI`]。对外只有 API 可用 [官方](https://platform.minimax.io/docs/guides/text-generation.md)。
5. **Step 5 的权重只到 Preview。** `stepfun-ai` 在 HF 上只有 `Step-5-Preview` / `-BF16` / `-NVFP4`，没有正式 `Step-5` [本会话，HF API `https://huggingface.co/api/models?author=stepfun-ai`]；正式 `step-5` 是 API 模型 ID [官方](https://platform.stepfun.ai/docs/en/guides/models/step-5)。所以"Step 5 可离线/可复现"当前**不成立**。
6. **四个模型的 1M 上下文都是官方自报能力，只有 DeepSeek 公布了 1M 场景的质量数字。** V4-Pro-Max 自报 MRCR 1M 83.5、CorpusQA 1M 62.0；V4-Flash-Max 78.7 / 60.5 [官方模型卡](https://huggingface.co/deepseek-ai/DeepSeek-V4-Flash)。MiniMax 与 Step 5 本轮**找不到**同类的 1M 长上下文质量分数 → `[NV]`。
7. **第三方综合智力榜（Artificial Analysis，同一 Index v5.0.2）排序为 M4 47 > Step 5 40 > V4.1-Flash-1017 32 > V4-Pro-0813 23**，但**每任务成本与耗时同时是 M4 最高**（$1.74 / 19.6 分钟），V4.1-Flash 最低（$0.60 / 11.3 分钟）[第三方](https://artificialanalysis.ai/models/minimax-m4)、[第三方](https://artificialanalysis.ai/models/step-5)、[第三方](https://artificialanalysis.ai/models/deepseek-v4-1-flash-1017)、[第三方](https://artificialanalysis.ai/models/deepseek-v4-pro)。"更聪明"与"更适合当复审"不是同一件事。
8. **LMArena Agent 榜里 M4 的编码/工作子项靠前，但 bash 可靠性与工具效率子项落后。** M4：agent overall 1194.2（#17）、code 子项 1240.3（#12）、work 1205.7（#16），但 bash 可靠性 −0.0601（#60）、tool efficiency 1044.0（#60）；per-task p50 成本 $0.72、输出 80k tokens [第三方原始数据集](https://huggingface.co/datasets/lmarena-ai/leaderboard-dataset)（快照 2026-12-04）。对"审 shell/清理/失败路径"这类任务，这是**反向**信号。
9. **本项目的默认必需复审集（Flash + MiniMax + Step-5）与第三方数据一致的部分是**：Flash 便宜且编码/agent 中游偏上，适合做高频集成与证据链主审；MiniMax 适合用户可见面与整合面；Step-5 适合复杂 Rust/API 与状态机。**不一致的部分**是：V4-Pro 在第三方数据上已明显落后于 V4.1-Flash，把它当"最强因果复核"缺乏外部支持，只应保留为本会话观察到的那条具体经验（多 VM 标记归属、receipt 身份、清理范围），而不是一般化的能力假设。（此处"默认必需复审集"是本轮调研时的判断；该集合已于 2026-12-10 由 task-131 收敛为仅 Flash 三视角，历史判断保留不改写。）

---

## 1. 模型身份、形态与许可（先固定"我们到底在调谁"）

| 项目内的名字 | 厂商 + API 模型 ID | 当前实际模型 | 权重可得 | 许可 | 一手来源 |
| --- | --- | --- | --- | --- | --- |
| `deepseek-official/deepseek-flash` | DeepSeek，`deepseek-flash` | **DeepSeek-V4.1-Flash-1017**（旧的 `deepseek-v4-flash`、`deepseek-v4-flash-vision-exp` 仍接受但已改路由） | 是（HF 开放权重） | MIT | [官方定价页](https://api-docs.deepseek.com/quick_start/pricing/)、[官方 1017 发布](https://api-docs.deepseek.com/news/news261017/)、[HF 模型卡](https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1017) |
| `deepseek-official/deepseek-v4-pro` | DeepSeek，`deepseek-v4-pro` | **DeepSeek-V4-Pro-0813**（但见 §1.1 的路由矛盾） | 是 | MIT | [官方定价页](https://api-docs.deepseek.com/quick_start/pricing/)、[HF 0813 模型卡](https://huggingface.co/deepseek-ai/DeepSeek-V4-Pro-0813) |
| `workbuddy/minimax-m4` | MiniMax，`MiniMax-M4` | MiniMax M4 | **否**（"weights soon"） | 宣称 open-weight；API 侧标注 MiniMax Community License | [官方 README](https://github.com/MiniMax-AI/MiniMax-M4)、[官方发布博客](https://www.minimax.io/blog/m4)、[API 文档](https://platform.minimax.io/docs/guides/text-generation.md) |
| `workbuddy/step-5` | StepFun，`step-5` | Step 5（正式版，API） | **仅 Preview 有权重** | StepFun Model License 1.0（Apache-2.0 风格 + 归属/商用附加条件） | [官方模型页](https://platform.stepfun.ai/docs/en/guides/models/step-5)、[HF Preview 模型卡](https://huggingface.co/stepfun-ai/Step-5-Preview) |

### 1.1 DeepSeek 的版本漂移（对本项目证据链是实质风险）

- `deepseek-v4-pro` 在 2026-09-10 发布说明中被要求"自 9 月 14 日起全部路由到 V4.1-Flash，直至 V4.1-Pro 发布"[官方](https://api-docs.deepseek.com/news/news260910/)。
- 同一份 Change Log 在 2026-09-10 条目下又写"应需求继续提供 V4 Pro 服务，计费不变"[官方](https://api-docs.deepseek.com/updates/)。
- 当前定价页把 `deepseek-v4-pro` 标为 **DeepSeek-V4-Pro-0813**，单价独立于 Flash [官方](https://api-docs.deepseek.com/quick_start/pricing/)。
- **可执行结论**：这两处官方文本互相矛盾，本轮无法判定线上到底路由到哪一版 → 对 `deepseek-v4-pro` 标 `[NV]`（版本身份未验证）。任何"由 V4 Pro 批准"的复审记录，若要绑定权重身份，必须记录响应里的模型版本或加做版本探针；**仅写模型别名不足以复现**。

### 1.2 权重可得性（决定能否"可复现复审"）

- Hugging Face `MiniMaxAI` 组织最新条目为 `MiniMax-H3-Image-PE`(2026-11-08)、`MiniMax-M3.1-Flash`(2026-10-17)，**无 M4** [本会话，`https://huggingface.co/api/models?author=MiniMaxAI`]。
- Hugging Face `stepfun-ai` 组织最新条目为 `Step-5-Preview-NVFP4` / `-BF16` / `Step-5-Preview`，**无正式 `Step-5`** [本会话，`https://huggingface.co/api/models?author=stepfun-ai`]。
- **含义**：本项目若需要在隔离环境复跑同一个模型、或需要固定权重哈希，当前只有 DeepSeek 两档与 Step-5-Preview 可行；M4 与正式 Step 5 只能按 API 行为记录，不能绑定权重。

---

## 2. 编码能力

### 2.1 官方自报

| 事实 | 数值 | 来源 |
| --- | --- | --- |
| V4.1-Flash-1017 的编码/Agent 自报成绩 | DeepSWE v1.1 **77.0**、ProgramBench **29.1**、NL2Repo-Bench **68.2**、Terminal-Bench 4.0 **42.3**、Automation-Bench v1.0.6 **60.5**、Agents' Last Exam **35.4**、Apex Bench v1.1 **72.1**（TB4.0 用 Claude Code harness；DeepSWE 用 Mini-SWE-V2） | [官方 1017 发布](https://api-docs.deepseek.com/news/news261017/)、[HF 模型卡](https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1017) |
| V4-Pro-Max 的编码自报 | LiveCodeBench **93.5**、Codeforces **3206**、SWE Verified **80.6**、SWE Pro **55.4**、SWE Multilingual **76.2**、Terminal Bench 2.0 **67.9** | [官方 V4 模型卡](https://huggingface.co/deepseek-ai/DeepSeek-V4-Flash) |
| V4-Flash-Max 的编码自报 | LiveCodeBench **91.6**、Codeforces **3052**、SWE Verified **79.0**、SWE Pro **52.6**、Terminal Bench 2.0 **56.9** | 同上 |
| V4 系列训练与架构依据 | 混合注意力 CSA + HCA、mHC、Muon；>32T tokens；1M 场景下 V4-Pro 单 token 推理 FLOPs 为 V3.2 的 **27%**、KV cache **10%** | [技术报告 arXiv:2606.19348](https://arxiv.org/abs/2606.19348) |
| V4.1-Flash 架构 | 552B MoE **因果编码器-解码器**：输入 8B 激活、输出 16B 激活；KV cache 需 HBM 为上一代 1/4、SSD 1/8 | [官方 09-10 发布](https://api-docs.deepseek.com/news/news260910/)、[技术报告 arXiv:2609.19969](https://arxiv.org/abs/2609.19969) |
| M4 的编码自报 | 官方博客只给定性表述（"在编码…达到国内与开源模型前沿"），量化表以图片发布，本轮**未取到机器可读数字** | [官方博客](https://www.minimax.io/blog/m4) |
| Step 5 的编码自报 | 官方模型卡/模型页把编码列为一级能力（跨语言编写、调试、测试、仓库级导航），量化表同为图片，本轮**未取到机器可读数字** | [HF Preview 模型卡](https://huggingface.co/stepfun-ai/Step-5-Preview)、[官方模型页](https://platform.stepfun.ai/docs/en/guides/models/step-5) |

> 说明：M4 与 Step 5 的 benchmark 表在官方页面以图片形式给出，本轮无法从一手页面解析出可比数字；凡转述自第三方媒体（如 SWE-Marathon 440、OSWorld 800、FrontierCode-AA 2.0 33.0 等）的数字，本文一律标 `[NV]`，不计入结论。

### 2.2 第三方盲测（LMArena，原始数据集）

LMArena 按**人类偏好盲测**打分，规模与口径见 §7。编码相关：

| 榜单/快照 | 模型 | 分数 | 排名 | 票数 | 来源 |
| --- | --- | --- | --- | --- | --- |
| text_style_control / coding / 2026-11-22 | DeepSeek-V4.1-Flash-20260910 (Max) | 1525.0 | #32 | 3,693 | [数据集](https://huggingface.co/datasets/lmarena-ai/leaderboard-dataset) |
| text_style_control / coding / 2026-11-22 | DeepSeek-V4-Pro (High, 20260813) | 1502.5 | #82 | 2,739 | 同上 |
| text_style_control / coding / 2026-11-22 | Step 5 Preview | 1504.2 | #78 | 2,938 | 同上 |
| text / coding / 2026-11-22 | Step 5 Preview | 1481.3 | #60 | 2,938 | 同上 |
| agent_capability / code / 2026-12-04 | MiniMax-M4 | 1240.3（指数） | #12 | 3,315 sessions | 同上 |
| agent_capability / code / 2026-12-04 | DeepSeek-V4.1-Flash-20261017 (Max) | 1123.2 | #35 | 39,832 sessions | 同上 |
| agent_capability / code / 2026-12-04 | DeepSeek-V4-Pro (High) | 1085.0 | #52 | 2,007 sessions | 同上 |
| agent_capability / code / 2026-12-04 | Step 5 Preview | 1072.5 | #54 | 4,779 sessions | 同上 |
| webdev / overall / 2026-12-04 | DeepSeek-V4.1-Flash-20261017 (Max) | 1660.4 | #23 | 21,418 | 同上 |
| webdev / overall / 2026-12-04 | Step 5 Preview (High) | 1571.6 | #54 | 8,962 | 同上 |

**注意两条不能混用的事实**：(a) `text_style_control` 用的是 Bradley-Terry Elo（≈1440–1530 区间），`agent_capability` 用的是 0–1000+ 指数（≈1000–1200 区间），**两列不可相减**；(b) text 榜里出现的是 **20260910** 版 Flash，**不是**本项目在用的 1017 版（本轮 `1017` 在 `text` 与 `text_style_control` 两个 latest 快照中均为 0 行）[本会话，`filter` 查询返回 `num_rows_total: 0`]。因此"Flash 在 LMArena 文本榜的位置"严格说只属于 0910 版。

---

## 3. Agent 能力

### 3.1 第三方：LMArena Agent 系列（这是本轮唯一覆盖 M4 的 blind/半盲榜）

快照 2026-12-04，`agent` 与 `agent_capability` 两个 config [数据集](https://huggingface.co/datasets/lmarena-ai/leaderboard-dataset)：

| 模型 | agent overall | chat | code | work | 每任务 p50 成本 | 每任务输出 tokens |
| --- | --- | --- | --- | --- | --- | --- |
| MiniMax-M4 | **1194.2（#17）** | 1158.4（#19） | **1240.3（#12）** | 1205.7（#16） | **$0.72** | 80,252 |
| DeepSeek-V4.1-Flash-20261017 (Max) | 1102.0（#35） | 1081.7（#33） | 1123.2（#35） | 1105.4（#35） | **$0.172** | 105,363 |
| DeepSeek-V4-Pro (High, 20260813) | 1074.1（#49） | 1036.5（#51） | 1085.0（#52） | 1084.2（#50） | 未公布 | 未公布 |
| Step 5 Preview | 1043.9（#57） | 1000.8（#61） | 1072.5（#54） | 1056.9（#53） | $0.691 | 51,316 |

**子信号（同一快照，M4 的短板在这里）**：

| 子信号 config | MiniMax-M4 | 说明 |
| --- | --- | --- |
| `agent_steerability` overall | **+0.1151（#12）** | 用户需要"纠正/操舵"的程度，越正越好；M4 在四个模型里唯一显著为正 |
| `agent_bash_reliability` overall | **−0.0601（#60）** | 模型自己执行的 shell 命令失败率，越正越好；M4 落后于多数同场模型 |
| `agent_tool_efficiency` overall | 1044.0（#60） | 工具调用效率指数；同场最高为 1240（Claude Sonnet 5 High） |

> 这三条对本项目很关键：**"agent 综合靠前"不等于"shell/清理/失败路径可靠"**。本项目复审要看的恰恰是后者（失败关闭、清理 postcheck、receipt 身份）。M4 在这三项上排在 60 名附近，与它在 code 子项 #12 形成明确反差。

### 3.2 官方自报的 Agent

| 事实 | 来源 |
| --- | --- |
| V4-Pro GA 定位为"Agent 能力大幅增强"，支持 low/high/max 三档 effort，原生支持 OpenAI Responses API 并为 Codex 适配 | [官方 GA 发布](https://api-docs.deepseek.com/news/news260813/)、[Change Log](https://api-docs.deepseek.com/updates/) |
| V4 系列被官方描述为已接入 Claude Code、OpenClaw、OpenCode 等 agent | [官方 V4 Preview 发布](https://api-docs.deepseek.com/news/news260424/) |
| 第三方工具侧接入事实：WorkBuddy/CodeBuddy 通过 OpenAI 兼容 Chat Completions 接入 `deepseek-flash` | [官方集成文档](https://api-docs.deepseek.com/quick_start/agent_integrations/workbuddy/) |
| M4 官方强调"多步、工具化企业工作流"，RL 采用 28 个领域专家 + 多教师在线蒸馏（MOPD）；RL 算力约等于预训练的 20% | [官方博客](https://www.minimax.io/blog/m4)、[官方 README](https://github.com/MiniMax-AI/MiniMax-M4) |
| Step 5 官方定位"面向真实世界 Agentic 任务的旗舰基座"，支持函数调用与结构化输出 | [官方模型页](https://platform.stepfun.ai/docs/en/guides/models/step-5)、[官方模型卡](https://huggingface.co/stepfun-ai/Step-5-Preview) |
| Step 5 Preview 训练侧公开了大量 agentic RL 细节（零训练-推理偏差的 bitwise 对齐、rollout 重放、样本丢弃率 <1%、上下文压缩纳入策略训练） | [官方技术博客](https://platform.stepfun.ai/blog/inside-step-5-preview) |

---

## 4. 长上下文

| 模型 | 官方上下文 | 官方最大输出 | 1M 场景质量（官方自报） | 来源 |
| --- | --- | --- | --- | --- |
| `deepseek-flash`（V4.1-Flash-1017） | 1M | **384K** | 无独立 1M 质量分数；V4-Flash-Max 有 MRCR 1M 78.7 / CorpusQA 1M 60.5（属 V4 代） | [定价页](https://api-docs.deepseek.com/quick_start/pricing/)、[V4 模型卡](https://huggingface.co/deepseek-ai/DeepSeek-V4-Flash) |
| `deepseek-v4-pro`（V4-Pro-0813） | 1M | **384K** | MRCR 1M **83.5**（MMR）、CorpusQA 1M **62.0**（ACC） | [定价页](https://api-docs.deepseek.com/quick_start/pricing/)、[V4 模型卡](https://huggingface.co/deepseek-ai/DeepSeek-V4-Flash) |
| MiniMax M4 | 1M | 文档未单列 | `[NV]` 未取到 | [API 文档](https://platform.minimax.io/docs/guides/text-generation.md)、[官方博客](https://www.minimax.io/blog/m4) |
| Step 5 | 1M | **64K** | `[NV]` 未取到 | [官方模型页](https://platform.stepfun.ai/docs/en/guides/models/step-5) |

补充的官方机制事实：

- DeepSeek 的 1M 效率主张有可核查的量化锚点：1M 设置下 V4-Pro 只需 V3.2 的 27% 单 token FLOPs 与 10% KV cache [官方](https://arxiv.org/abs/2606.19348)；V4.1-Flash 更进一步把 KV cache 压到上一代 **1/4 HBM / 1/8 SSD**，并用 MXFP4 量化主 KV cache [官方](https://api-docs.deepseek.com/news/news260910/)、[技术报告 arXiv:2609.19969](https://arxiv.org/abs/2609.19969)。
- MiniMax 的 1M 效率主张依赖两个自研组件：全部 68 层注意力使用 MSA2（KV 共享 MQA + 块稀疏 + 压缩多头索引 + 提前两层索引预测，单 token KV 容量较上代降 4 倍），以及把大部分 KV cache 卸载到 SSD 的 MFlashKV [官方](https://www.minimax.io/blog/m4)。**这些是自报机制，不是实测**。
- Step 5 走"窄而深"：92 层 transformer block，3:1 交错 Gated SWA 与稀疏全注意力（Sparse GQA，块大小 8、top-k 4096 即 512 块，索引开销降 8×）[官方](https://platform.stepfun.ai/blog/inside-step-5-preview)。
- **Step 5 模型卡与 API 文档对"最大输出"不一致**：HF 卡写 "Maximum Output: Up to 1M tokens"，API 文档写最大输出 **64K**[官方](https://huggingface.co/stepfun-ai/Step-5-Preview)、[官方](https://platform.stepfun.ai/docs/en/guides/models/step-5)。实际以 API 文档的 64K 为准；卡上的 1M 应理解为"输入+输出合并计入 1M 窗口"的表述含混。这是**官方内部不一致**，本项目引用时须以 API 文档为准并注明。

---

## 5. 多模态 / 视觉

| 模型 | 官方输入模态 | 关键限制 | 来源 |
| --- | --- | --- | --- |
| `deepseek-flash` | **文本 + 图像**（V4.1-Flash 原生多模态视觉理解） | 旧的 vision-exp 名称已改路由 | [定价页 Vision ✓](https://api-docs.deepseek.com/quick_start/pricing/)、[09-10 发布](https://api-docs.deepseek.com/news/news260910/)、[HF 卡 pipeline_tag=image-text-to-text](https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1017) |
| `deepseek-v4-pro` | **纯文本** | 定价页明确 `Vision: Not supported` | [定价页](https://api-docs.deepseek.com/quick_start/pricing/) |
| MiniMax M4 | 文本 + 图像（第三方确认）；官方称 "natively multimodal"，视频输入仅见第三方转述 | 官方 API 文档未逐项列出 M4 的输入模态与限额 → 视频输入 `[NV]` | [AA 模型页](https://artificialanalysis.ai/models/minimax-m4)、[官方博客](https://www.minimax.io/blog/m4) |
| Step 5 / Preview | **文本 + 图像 + 视频**，单请求最多 60 张图，`low`/`high` 两档 detail；视频支持 MP4/QuickTime/Matroska，单个 MP4 <128MB、建议 ≤5 分钟 | — | [官方模型页](https://platform.stepfun.ai/docs/en/guides/models/step-5)、[官方模型页 Preview](https://platform.stepfun.ai/docs/en/guides/models/step-5-preview) |

第三方视觉榜（LMArena `vision_style_control`，快照 2026-11-25）[数据集](https://huggingface.co/datasets/lmarena-ai/leaderboard-dataset)：

| 模型 | overall | OCR 子项 |
| --- | --- | --- |
| DeepSeek-V4.1-Flash-20260910 (Max) | 1262.1（#45） | 1273.7（#48） |
| Step 5 Preview | 1246.5（#61） | 1266.4（#51） |
| MiniMax-M3（M4 未上榜） | 1230.8（#74） | 1243.3（#76） |

> `deepseek-v4-pro` 与 MiniMax M4 在该榜**没有行**，不能凭该榜断言它们的视觉强弱。

---

## 6. 推理、成本与稳定性

### 6.1 推理档位（配置事实，直接影响复审可复现性）

| 模型 | effort 取值 | 默认 | 能否关闭思考 | 来源 |
| --- | --- | --- | --- | --- |
| `deepseek-flash` / `deepseek-v4-pro` | `low` / `high` / `max`（请求值 minimal/low→low，medium/high/xhigh→high，ultra→max） | `high`，且思考默认开启 | 可（`thinking.type=disabled`） | [官方 Thinking Mode 文档](https://api-docs.deepseek.com/guides/thinking_mode/) |
| MiniMax-M4 | `low` / `medium` / `high` / `xhigh` / `max` | **`max`** | **不可**；送 `disabled` 或 `none` 返回 400 | [官方 Model Invocation](https://platform.minimax.io/docs/guides/text-generation.md) |
| Step 5（正式） | `low` / `medium` / `high` / `xhigh` / `max` | 文档未写默认 | 文档未写 | [官方模型页](https://platform.stepfun.ai/docs/en/guides/models/step-5) |
| Step 5 Preview | `low` / `medium` / `high` | 文档未写默认 | 文档未写 | [官方模型页 Preview](https://platform.stepfun.ai/docs/en/guides/models/step-5-preview) |

**复审含义**：M4 的 effort 默认 `max` 且**不能降为"不思考"**，最低只能到 `low`。同一候选的复审耗时与 token 成本主要由该默认值决定；若复审脚本不显式传 `effort`，M4 会跑在最贵档。DeepSeek 默认 `high` 且可关闭思考，Step 5 默认值未公开——三者**默认行为不同**，不能用同一超时预算。

### 6.2 官方定价（USD / 1M tokens）

| 模型 | 输入（cache miss） | 输入（cache hit） | 输出 | 备注 | 来源 |
| --- | --- | --- | --- | --- | --- |
| `deepseek-flash` | 峰值 **$0.30** / 低谷 **$0.15** | 峰值 $0.006 / 低谷 $0.003 | 峰值 **$1.20** / 低谷 **$0.60** | 低谷价为峰值 50%；峰值时段 01:00–04:00 与 06:00–10:00 UTC 工作日 | [定价页](https://api-docs.deepseek.com/quick_start/pricing/) |
| `deepseek-v4-pro` | 峰值 **$1.32** / 低谷 **$0.66** | 峰值 $0.044 / 低谷 $0.022 | 峰值 **$3.96** / 低谷 **$1.98** | 同上 | [定价页](https://api-docs.deepseek.com/quick_start/pricing/) |
| MiniMax-M4 | **$0.80** | $0.05 | **$3.10** | 无峰谷差；M3 遗留模型另有 50% 折扣 | [官方定价](https://platform.minimax.io/docs/pricing/overview.md)、[官方博客](https://www.minimax.io/blog/m4) |
| `step-5` / `step-5-preview` | **$1.00** | $0.10 | **$2.70** | 缓存未命中价含写入成本；输出 token 含思考过程 | [官方 Pricing and Rate Limits](https://platform.stepfun.ai/docs/en/guides/pricing/details) |

按"输入:输出 = 3:1"粗算的混合价（本会话算术，非官方）：`deepseek-flash` 峰值 ≈ $0.53、低谷 ≈ $0.26；`deepseek-v4-pro` 峰值 ≈ $1.98、低谷 ≈ $0.99；M4 ≈ $1.375；Step 5 ≈ $1.425。**DeepSeek Flash 的低谷价与另外三家相差一个档位。**

### 6.3 第三方成本与速度（Artificial Analysis，同一 Index v5.0.2）

| 模型 | Intelligence Index | 排名 | 首 token 时间 | 输出速度 | 每任务耗时 | 每任务成本 | 输出 tokens | 模态 | 来源 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| MiniMax-M4 (Max) | **47** | #41/101 | 76.38 s | 127 tok/s | **19.6 min** | **$1.74** | 143M（非常啰嗦） | 文本+图像 | [AA](https://artificialanalysis.ai/models/minimax-m4) |
| Step 5 | **40** | #59/101 | **28.24 s** | 115 tok/s | **7.7 min** | $1.48 | 79.8M | 文本+图像 | [AA](https://artificialanalysis.ai/models/step-5) |
| DeepSeek V4.1 Flash 1017 (Max) | **32** | #5/37（同类） | 32.88 s | **206 tok/s** | 11.3 min | **$0.60** | 174M（非常啰嗦） | 文本+图像 | [AA](https://artificialanalysis.ai/models/deepseek-v4-1-flash-1017) |
| DeepSeek V4 Pro 0813 (Max) | **23** | #22/37（同类） | 50.48 s | 94 tok/s | 17.5 min | $1.77 | 119M | 纯文本 | [AA](https://artificialanalysis.ai/models/deepseek-v4-pro) |

四个模型的 AA Index 读数与 §3.1 的 LMArena Agent 指数**方向不一致**：AA 上 M4 领先、Step 5 次之、V4-Pro 垫底；LMArena Agent 上同样是 M4 > V4.1-Flash > V4-Pro > Step 5 Preview。两把尺子在"V4-Pro 落在 V4.1-Flash 之后"这一点上一致，在"Step 5 的位置"上分歧（AA 40 高于 Flash 32，LMArena Agent 1043.9 低于 Flash 1102.0）。**分歧本身说明这两个分数测的不是同一件事**，不应择一作为"模型强弱"的判决。

### 6.4 稳定性与可用性（只写能证实的）

| 事实 | 数值/机制 | 来源 |
| --- | --- | --- |
| DeepSeek 并发上限（按账号） | `deepseek-flash` **2500**、`deepseek-v4-pro` **500**；超限返回 HTTP 429；可免费申请扩容 | [Rate Limit & Isolation](https://api-docs.deepseek.com/quick_start/rate_limit/) |
| DeepSeek 长请求保活 | 未开始推理时持续返回空行/SSE `: keep-alive`；**10 分钟未开始推理服务器断开连接** | 同上 |
| DeepSeek 隔离能力 | `user_id` 可做内容安全、KVCache 与调度隔离 | 同上 |
| StepFun 分级限流（个人账号） | V0（<$15）并发 5 / RPM 100 / TPM 2M，逐级升至 V4（≥$1500）并发 130 / RPM 2600 / TPM 50M；Step Plan 按 Credit 计量 | [Pricing and Rate Limits](https://platform.stepfun.ai/docs/en/guides/pricing/details) |
| MiniMax effort 语义约束 | 思考不可关闭，`disabled`/`none` → 400 `requires adaptive thinking` | [Model Invocation](https://platform.minimax.io/docs/guides/text-generation.md) |
| 三家状态页 | `status.deepseek.com`、`status.minimax.io` 本轮返回页面外壳，**未取到机器可读的历史可用率或事故数据** → 稳定性 SLA `[NV]` | 本轮抓取结果 |

> **不能写的东西**：本轮没有取到任何一家的月度可用率、事故时长或 p99 延迟分布。因此本文**不对"哪家更稳"下结论**；只记录上表的限流/超时/思考约束这些"会直接影响复审超时与失败重试"的机制事实。

---

## 7. 榜单口径与可读性（为什么这些数字不能混着用）

- **LMArena 文本榜**：故意匿名 1v1 人类投票，Bradley-Terry 拟合，Elo 式量表，风格控制（`text_style_control`）。票数与置信区间随模型差异巨大（同一快照内 `DeepSeek-V4-Pro` 56,644 票、`Step 5 Preview` 12,270 票，而 `DeepSeek-V4.1-Flash-20260910 (Max)` 仅 13,471 票、部分条目低至数百票），**样本量不同不可当同等确定**，跨榜单比票数更是无意义（文本榜单位是 vote，Agent 榜单位是 session）。
- **Agent 系列**：`score` 为指数而非 Elo（平均模型≈1000），由 Task Completion / Praise vs Complaint / Steerability / Bash Reliability 四信号合成；`session_count`、`cost_per_task_p50`、`output_tokens_per_task_p50` 同列给出。M4 的 code 子项 1240 与 Step 5 的 text coding Elo 1504 **是两把尺子**。
- **Artificial Analysis**：机构自跑 harness（Index v5.0.2 含 9 项评测），按 reasoning effort 分档统计，并给出 per-task 成本/耗时/token 量。这是目前**唯一一个四个模型都有读数的同一把尺子**，但它是"机构自跑 + 厂商 effort 档位不同（三家默认或选用的 effort 不完全一致）"，仍不是盲测。
- **官方自报**：benchmark 集合、harness（如 TB4.0 用 Claude Code、DeepSWE 用 Mini-SWE-V2）、提示与 effort 由厂商自选；**同一 benchmark 名字在不同厂商间不可横向比较**。
- 本轮无法比较的项：M4 与正式 Step 5 的 1M 长上下文质量（无第三方 scores）、三家的编码"官方自报 vs 官方自报"（同一 benchmark 名不同 harness）。

---

## 8. 对本项目：实现 / 修复 / 复审的路由建议

前提：以下建议**只基于本轮一手材料 + 本会话读到的仓库记录**，不替代 [`docs/research/model-routing.md`](./model-routing.md) 的既有合同，也不静默改动 `config/verification.json` 或 `config/review-manifest.json` 的必需模型集。任何路由变更仍须走配置修订与发布合同（见 [验证编排 §5.2](../verification-orchestration.md#52-发布版本与证据门槛)）。

### 8.1 按任务的建议

| 任务类型 | 建议主模型 | 依据（外部 + 本会话） | 需要保留的边界 |
| --- | --- | --- | --- |
| **实现（Rust/Aya、状态机、CLI）** | Step 5（现 `config/verification.json` 的 `implementation`） | 官方把"仓库级软件工程 + 长程 agentic"设为一级定位 [官方](https://platform.stepfun.ai/docs/en/guides/models/step-5)；AA 每任务耗时最短 7.7 min，适合高频迭代 [第三方](https://artificialanalysis.ai/models/step-5) | 权重仅 Preview 可得，正式 `step-5` 不可离线复现；最大输出 64K |
| **实现/修复（大批量、成本敏感、集成层）** | DeepSeek Flash | 混合价低谷约 $0.26/1M，AA 每任务 $0.60 为四者最低、206 tok/s 最快 [官方定价](https://api-docs.deepseek.com/quick_start/pricing/)、[AA](https://artificialanalysis.ai/models/deepseek-v4-1-flash-1017) | 别名漂移（§1.1）：记录必须写清 1017 |
| **复审主审：聚合入口、失败关闭、证据/模板绑定、文档合同** | DeepSeek Flash | 本会话记录显示 Flash 在通用验证第一轮给 3 blocker/4 major，覆盖 VM 失败误分类、内部绝对链接静默跳过、形式化差分可禁用 [本会话：`docs/research/verification-review-record.md` §1] | 外部数据只说明它便宜快，**不证明它擅长发现这类问题**；这条主要是本会话经验 |
| **复审：WebUI / 视觉 / 交互 / 无障碍** | MiniMax M4 + Flash | M4 在 LMArena `agent_steerability` 为 +0.1151（#12）且 chat/work 子项靠前，符合"用户可见面"取向 [数据集](https://huggingface.co/datasets/lmarena-ai/leaderboard-dataset)；Flash 复核 wire 合同与证据 [本会话 `model-routing.md`] | M4 思考不可关闭且默认 `max` → 复审最慢最贵一档（AA 19.6 min/task）；必须显式设 `effort` |
| **复审：复杂 Rust/API、身份归属、生命周期** | Step 5 + Flash | 本会话 map-in-map/timer 轮次中 Step-5 指出 inner map 身份不能由 `loaded_maps()` 差集证明、detach 前写 `detached=true`、ticks BTF 类型未证 [本会话：`r2-map-in-map-review-record.md`、`r2-bpf-timer-review-record.md`] | 这是本会话经验，外部榜单无对应维度；不得外推为"Step 5 = 更强审查者" |
| **复审：多 VM 因果、receipt 身份、清理范围、证明边界** | V4 Pro（按需增派） | 本会话记录：V4 Pro 在通用验证第一轮唯一 blocker 是单标记可伪造 VM 通过，并在后续轮次最早给出"批准（带 minor）"[本会话：`verification-review-record.md` §1/§4] | **与外部证据冲突**：V4 Pro 的 AA Index 23 低于 V4.1-Flash 32，且 DeepSeek 官方称 V4.1-Flash 已优于 V4-Pro [官方](https://api-docs.deepseek.com/news/news260910/)。建议把 V4 Pro 的角色限定为"**证据范围与因果边界的专项审阅**"，而不是"综合能力更强的终审" |
| **任何"离线/可复现"复审** | 仅 DeepSeek 两档或 Step-5-Preview | 权重可得性见 §1.2 [HF API] | M4 与正式 Step 5 无法绑定权重哈希 |

### 8.2 三条硬约束（比选型更重要）

1. **模型别名不是版本。** `deepseek-flash`、`deepseek-v4-pro`、`step-5` 都会随厂商更新指代新权重 [官方定价页](https://api-docs.deepseek.com/quick_start/pricing/)；`deepseek-v4-pro` 甚至存在官方路由矛盾（§1.1）。复审记录的"模型名 + 批准"若未绑定权重/版本，**不能作为可复现的批准依据**。建议在复审报告里至少记录：实际模型版本字符串、effort 档、以及该次运行的 token/成本读数。
2. **思考档位必须在脚本里显式固定。** M4 默认 `max` 且不可关闭，DeepSeek 默认 `high` 可关闭 [官方](https://platform.minimax.io/docs/guides/text-generation.md)、[官方](https://api-docs.deepseek.com/guides/thinking_mode/)。按 AA 的 per-task 读数，用同一超时/预算跑四家复审会失真：M4 19.6 min / $1.74，Step 5 7.7 min / $1.48，Flash 11.3 min / $0.60，V4-Pro 17.5 min / $1.77（M4 的耗时约为 Step 5 的 2.5 倍、成本约为 Flash 的 2.9 倍）。
3. **不要用"综合智力"选复审。** AA 上 M4 47 > Step 5 40 > Flash 32 > V4-Pro 23，但复审产出取决于**是否愿意做失败关闭、身份、清理与证据绑定这类具体检查**——这在任何综合榜上都没有维度。M4 在 Agent 榜的 bash 可靠性与工具效率排到 #60 附近，恰好提醒了这一点 [数据集](https://huggingface.co/datasets/lmarena-ai/leaderboard-dataset)。

### 8.3 不建议做的事

- 不建议**仅凭第三方榜单**把必需复审集从 Flash + MiniMax + Step-5 扩大到全四模型：本轮数据不支持"多调用一个模型就多一份独立信号"，且 M4/Step 5 的边际成本最高。
- 不建议把 V4 Pro 当"默认更强的第四审"：官方已自陈 V4.1-Flash 在性能/成本/速度上优于 V4-Pro [官方](https://api-docs.deepseek.com/news/news260910/)，AA Index 亦如此 [第三方](https://artificialanalysis.ai/models/deepseek-v4-pro)。
- 不建议在复审记录中使用"SWE-bench X 分"这类来自媒体转述、无法回溯 harness 的数字；本文一律未采信。

---

## 9. 未验证与已知缺口

1. **M4 与 Step 5 的官方量化 benchmark 数字未取到机器可读版本**（官方以图片发布），因此本文没有把它们放进任何比较表 → `[NV]`。
2. **`deepseek-v4-pro` 的线上实际权重版本未验证**（官方文本自相矛盾，§1.1）→ `[NV]`。
3. **M4 的视频输入**只有二手转述；官方 API 文档未逐项列出 M4 模态与限额 → `[NV]`。
4. **三家都没有可引用的可用率/SLA 数据**；本轮状态页只返回外壳 → `[NV]`。
5. **LMArena `text` 榜缺 1017 版 Flash**，也缺 M4 与正式 Step 5；所以"文本对话质量"这一维度对本项目四个模型**只有部分覆盖**。
6. **Step 5 最大输出**在模型卡（1M）与 API 文档（64K）间不一致，本文以 API 文档为准并记录冲突。
7. 本文**没有**做任何跨模型的复跑对比实验；所有"本会话观察"来自 Loimi 仓库里已保存的审查记录与配置，不是本轮新测。

---

## 10. 一手来源清单

官方（厂商域名 / 官方仓库）：
- [DeepSeek Models & Pricing](https://api-docs.deepseek.com/quick_start/pricing/)
- [DeepSeek Thinking Mode](https://api-docs.deepseek.com/guides/thinking_mode/)
- [DeepSeek Rate Limit & Isolation](https://api-docs.deepseek.com/quick_start/rate_limit/)
- [DeepSeek Change Log](https://api-docs.deepseek.com/updates/)
- [DeepSeek-V4 Preview Release 2026/04/24](https://api-docs.deepseek.com/news/news260424/)
- [DeepSeek-V4-Pro GA Release 2026/08/13](https://api-docs.deepseek.com/news/news260813/)
- [DeepSeek-V4-Flash-Vision-Exp 2026/08/21](https://api-docs.deepseek.com/news/news260821/)
- [DeepSeek-V4.1-Flash 2026/09/10](https://api-docs.deepseek.com/news/news260910/)
- [DeepSeek-V4.1-Flash-1017 2026/10/17](https://api-docs.deepseek.com/news/news261017/)
- [WorkBuddy/CodeBuddy 集成](https://api-docs.deepseek.com/quick_start/agent_integrations/workbuddy/)
- [DeepSeek-V4 HF 模型卡（含 Pro/Flash 评测表）](https://huggingface.co/deepseek-ai/DeepSeek-V4-Flash)
- [DeepSeek-V4.1-Flash-1017 HF 模型卡](https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1017)
- [arXiv:2606.19348 DeepSeek-V4 技术报告](https://arxiv.org/abs/2606.19348)
- [arXiv:2609.19969 DeepSeek-V4.1-Flash 技术报告](https://arxiv.org/abs/2609.19969)
- [MiniMax M4 发布博客](https://www.minimax.io/blog/m4)
- [MiniMax-AI/MiniMax-M4 官方仓库 + 技术报告](https://github.com/MiniMax-AI/MiniMax-M4)
- [MiniMax Model Invocation（M4 effort/思考约束）](https://platform.minimax.io/docs/guides/text-generation.md)
- [MiniMax Models 概览](https://platform.minimax.io/docs/guides/models-intro.md)
- [MiniMax 定价总览](https://platform.minimax.io/docs/pricing/overview.md)
- [MiniMax 模型发布记录](https://platform.minimax.io/docs/release-notes/models)
- [StepFun Step 5 模型页](https://platform.stepfun.ai/docs/en/guides/models/step-5)
- [StepFun Step 5 Preview 模型页](https://platform.stepfun.ai/docs/en/guides/models/step-5-preview)
- [StepFun Pricing and Rate Limits](https://platform.stepfun.ai/docs/en/guides/pricing/details)
- [StepFun「Inside Step 5 Preview」技术博客](https://platform.stepfun.ai/blog/inside-step-5-preview)
- [stepfun-ai/Step-5-Preview HF 模型卡](https://huggingface.co/stepfun-ai/Step-5-Preview)

第三方（评测机构 / 榜单原始数据集）：
- [Artificial Analysis · MiniMax-M4](https://artificialanalysis.ai/models/minimax-m4)
- [Artificial Analysis · Step 5](https://artificialanalysis.ai/models/step-5)
- [Artificial Analysis · DeepSeek V4.1 Flash 1017](https://artificialanalysis.ai/models/deepseek-v4-1-flash-1017)
- [Artificial Analysis · DeepSeek V4 Pro 0813](https://artificialanalysis.ai/models/deepseek-v4-pro)
- [LMArena 官方榜单数据集（CC BY 4.0，含 `agent`、`agent_capability`、`agent_steerability`、`agent_bash_reliability`、`agent_tool_efficiency`、`text`、`text_style_control`、`webdev`、`vision_style_control` 等 config）](https://huggingface.co/datasets/lmarena-ai/leaderboard-dataset)

本项目内（本会话观察，非模型实测）：
- [模型路由与复审经验](./model-routing.md)
- [验证基座独立审查记录](./verification-review-record.md)
- [map-in-map 独立复审记录](./r2-map-in-map-review-record.md)
- [bpf_timer 独立复审记录](./r2-bpf-timer-review-record.md)
- [v0.1.0 发布记录](../product/v0.1.0-release-record.md)
- [验证编排与组织策略](../verification-orchestration.md)

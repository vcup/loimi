# 验证基座独立审查记录

状态：**验证基座历史记录。** 本文 §6 的“四模型 approved / 89 项测试 / git_dirty=false”属于早期基座候选，不代表 v0.1.0 当前候选；v0.1.0 的复审与最终状态以 [v0.1.0 复审记录](./v0.1.0-review-record.md) 为准。本记录保留每轮独立审查的发现、处置和批准状态，不把早期批准当作最终候选批准。模型分工与签署门槛见[验证编排与组织策略](../verification-orchestration.md)。

## 1. 第一轮审查矩阵

| 模型 | 独立上下文 | 本地检查 | 结论 | 主要发现 |
| --- | --- | --- | --- | --- |
| `workbuddy/minimax-m4` | `review-minimax` | static/formal/build 通过；真实 VM 证据与清理复核通过 | 有条件批准 | 6 major：VM 失败分类、清理幂等、超时预算、审查记录语义、形式化不变量自指、清理后复查 |
| `workbuddy/step-5` | `review-step5` | static/formal/build 通过 | **不批准** | 2 blocker：策略可弱化、内部绝对链接搬迁后失效；3 major：结构化签署、virsh 超时、形式化 oracle 自指 |
| `deepseek-official/deepseek-flash` | `review-flash` | static/formal/build 与独立真实 VM 复跑通过 | **不批准** | 3 blocker：VM 失败误归 unavailable、内部绝对链接静默跳过、形式化差分可被禁用；4 major |
| `deepseek-official/deepseek-v4-pro` | `review-pro` | static/formal/build 通过；VM 证据真实性复核通过 | **不批准** | 1 blocker：单独 `LOIMI_VM_RESULT=0` 可伪造 VM 通过；2 major：VM 构建源码不可复现、结果 schema 需收紧 |

四份审查均为独立只读上下文，未修改被审文件。第一轮结论用于驱动修复，不进入最终批准 manifest。

## 2. 修复处置

| 主题 | 处置 | 复验要求 |
| --- | --- | --- |
| 策略不变式 | 强制四项检查 `required=true`、禁止 skip、审查必须 approved | 弱化配置公开 CLI 回归 |
| VM 结果分类 | 解析完整生命周期；真实 run 失败记 failed，只有显式 unavailable 才记 unavailable | 假 virsh 正反例与真实 KVM |
| 结构化签署 | formal 校验状态、反例、差分和不变式；VM 校验身份、阶段、退出码与清理 | 缺失/矛盾结果不得通过 |
| 串口防伪 | 要求 static/formal/build 三个阶段退出码按序出现，并与总结位掩码一致 | 单标记、乱序、阶段非零而总结为零均失败 |
| 超时与清理 | virsh 单次超时、TERM/INT 清理、延长清理宽限、down 幂等并复查资源消失 | hung-virsh、残留 receipt、清理失败测试 |
| 形式化 oracle | 独立规范优先级表 + 真实 runner 差分 + 注入分歧负向测试 | 禁用差分必须被测试抓住 |
| 文档链接 | 仓库内绝对链接改相对；检查器将旧根前缀映射当前 root；外部绝对路径单列 | 搬迁 checkout 与干净 VM |
| 可复现 VM 构建 | `harness/vm/` 纳入 init 与 initramfs 构建源码，产物保持可丢弃 | 从源码重建并绑定哈希 |
| Makefile 政策 | 检测静默跳过、缺 `.PHONY`、配置命令漂移与不安全 clean 路径 | 负向 policy 测试 |

## 3. 第二轮最终候选复审

| 模型 | 结论 | 主要发现 |
| --- | --- | --- |
| `workbuddy/minimax-m4` | 不批准 | lifecycle 成功 schema 错配；VM 证据早于最终修复；哈希绑定与清理细节不足 |
| `workbuddy/step-5` | 不批准 | 策略仍可弱化；结构化 schema 不完整；部分清理可误报 passed |
| `deepseek-official/deepseek-flash` | 不批准 | lifecycle schema 错配；审查占位/anchor 可绕过；清理预算与 autolink 漏检 |
| `deepseek-official/deepseek-v4-pro` | 不批准 | lifecycle schema 错配；最终证据未绑定相对路径修复；默认 kernel 不可达 |

第二轮 findings 已进入修复：验证器读取真实 `result.exit_code` 并严格校验阶段/掩码/清理；策略精确不变式与 `verify-policy` 前置；审查占位/anchor 校验；部分创建未知结果保留 receipt；串口行锚点；默认 kernel/session 一键入口；内核/initramfs 哈希绑定；180s 清理宽限；autolink 与扩大文档扫描。裸 `make verify-vm` 已用最终源码真实通过 80 项测试和三阶段全 0。

## 4. 第三轮复审

| 模型 | 结论 | 主要发现 |
| --- | --- | --- |
| `workbuddy/minimax-m4` | 不批准 | VM 阶段码/mask/direct command 签署缺口；默认串口覆盖导致重跑失败 |
| `workbuddy/step-5` | 不批准 | 外部 manifest 绕过；VM 阶段码未重算；formal schema 不完整 |
| `deepseek-official/deepseek-flash` | 不批准 | 一键入口重跑失败；默认环境前置条件未文档化 |
| `deepseek-official/deepseek-v4-pro` | 批准（带 major 建议） | lifecycle schema 与真实证据已闭合；建议签署器重算 mask |

第三轮修复已完成：签署器强制阶段码全 0、重算 failure-mask、拒绝 direct command；formal 固定完整 schema；生产 manifest 路径固定；每次 make 生成唯一 run 路径；文档目标去重；initramfs build manifest 与源文件哈希绑定。当前 85 项测试通过，正在进行连续两次真实 KVM 一键复跑。

## 5. 第四轮复审

| 模型 | 结论 | 主要发现 |
| --- | --- | --- |
| `workbuddy/minimax-m4` | 不批准 | build manifest 可选、review manifest CLI 旁路、bool 类型混淆 |
| `workbuddy/step-5` | 不批准 | build manifest 可选且未校验证书完整性 |
| `deepseek-official/deepseek-flash` | 不批准 | make clean 新 run-id 找不到旧 receipt 却删除 evidence；manifest 绑定可选 |
| `deepseek-official/deepseek-v4-pro` | 批准（带 minor） | mask 重算已关闭；建议显式排除 bool |

第四轮修复已完成：direct 强制完整 build manifest 校验；生产入口移除 review manifest CLI 旁路；bool 类型显式排除；`make clean` 先扫描新旧 run-id receipts 并按身份清理，失败保留 evidence，成功后才删除 evidence 与 run-id initramfs。裸 `make verify` 已取得 static/formal/build/vm 四类全 passed、仅审查清单 blocked 的当前聚合证据。

## 6. 最终复验

<a id="minimax-m4"></a>
<a id="step-5"></a>
<a id="deepseek-flash"></a>
<a id="deepseek-v4-pro"></a>

最终复验必须绑定修复后的候选，并重复四模型独立审查。只有四份最终审查均为 `approved`、`blockers=0`，且 static/formal/build/真实 VM 当前证据全部通过，才更新[审查 manifest](../../config/review-manifest.json)并签署聚合通过。

| 模型 | 最终审查状态 | 报告位置 |
| --- | --- | --- |
| `workbuddy/minimax-m4` | approved / blockers=0 / majors=0 | 本记录最终章节 |
| `workbuddy/step-5` | approved / blockers=0 / majors=0 | 本记录最终章节 |
| `deepseek-official/deepseek-flash` | approved / blockers=0 / majors=0 | 本记录最终章节 |
| `deepseek-official/deepseek-v4-pro` | approved / blockers=0 / majors=0 | 本记录最终章节 |

最终 delta 复审确认：build manifest 元数据强制校验无回归；89 项测试、static/formal/build 均通过。四个模型均已批准，生产 manifest 已更新。

最终裸 `make verify` 签署通过：static/formal/build/vm 四类全 `passed`，review `passed`，`counterexamples=[]`，退出码 0。当前有效聚合证据固定为 `artifacts/verification/evidence.json`；其 `environment.git_head` 绑定当前提交且 `git_dirty=false`，VM 字段绑定该次实际 run-id、三阶段全 0、build manifest 与清理 postcheck。详细字段见[真实 VM 实测报告](./verification-vm-run.md)。

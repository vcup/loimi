---
status: proposed
---

# MCP 作为外部 seam，Agent 作为受限调用者

Loimi 通过 MCP 暴露管理、诊断、智能协作和应用制作的 typed 能力，但不把 MCP 变成跨领域命令总线。MCP server 是外部 adapter；模型推理由 Agent host 负责，领域校验、CAS、执行、提交点和结果仍归原 owner。

Agent 的主要价值是处理不固定部分：澄清意图、搜索可行计划、生成反例、制作候选产物、按证据缺口调整调查并解释结果。它不能签发自己的授权、认可自己的插件或把文本总结当作领域完成证据。管理 `plan/execute/inspect` 与诊断 `query/watch/record/replay` 继续是控制与证据 seam。

相较“每个领域暴露一包 tools + 全局上下文”，该选择需要少量任务、授权、证据引用和 runbook 支撑记录，却避免调用者理解所有领域内部状态。相较自由文本 shell/PTY 或全自动生产控制，它保留可审查计划、最小授权、分域效果和恢复能力。

低风险、边界可由 owner 判定的重复操作可使用 envelope 授权；生产变更、native 准备/发布、TLS 范围变化、在线重放及不可逆迁移仍绑定精确计划与材料。Agent 可准备签名请求，但生产签名钥匙和发布者认可属于独立外部发布流程。

本决定扩展产品能力，不改变全 Rust、自有业务归插件、普通设备无需 CA、上游优先和 trusted native 非沙箱等约束。具体对象、机会地图和验收见[智能协作设计](../models/assistance/design.md)。

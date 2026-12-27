# loimi 工程指引

loimi 目前处于快速迭代阶段，架构决策以系统整体最优为目标，不考虑任何兼容性。

独立技术探针放在 `probes/<名称>/`，每个探针使用稳定的独立目录。首次随正式版发布计为第一版，开发版不计。第三次正式发布后、第四次正式发布前移除探针及专用工具，保留研究记录，把仍有价值的产品断言迁入产品测试。

主代理将大部分一线调查、实现与测试分派给并行 subagent，负责集成与复审。把目标、现状、约束和可质疑的设计判断传给各组，记录写入范围与依赖。优先隔离 KVM，保护宿主网络和已有工作。

默认交付单个 `loimi` 可执行文件，嵌入 WebUI 和 ownct eBPF 对象，同时保留 WebUI 独立打包。尽量减少运行时依赖，包括内核模块。彻底移除旧 netfilter 实现、构建选项、部署和测试路径，不保留回退后端。

## 命名

产品名统一写作小写 `loimi`；不使用首字母大写、全大写或其他大小写形式，也不使用 `loomi` 等错误拼写。文档、界面、CLI 输出、日志、服务描述与用户可见文本均按此书写。

代码标识符、环境变量、协议标记与文件格式标记按各自语言和协议惯例书写，不受产品名大小写规则约束；例如环境变量 `LOIMI_CONFIG`、订阅缓存格式标记 `LOIMI-SUB-1` 保留原样。

配置目录为 `/etc/loimi`，默认配置文件为 `/etc/loimi/loimi.kdl`，状态根为 `/var/lib/loimi`，运行目录为 `/run/loimi`。不保留 `loomi` 路径、文件名、服务名或兼容链接。

## 代码风格

配置文件和仓库源码统一使用两个空格缩进；文档中的代码示例同样使用两个空格。当前仓库部分文件仍为四空格，重构时统一改为两空格。

## Agent skills

### Issue tracker

缺陷与需求记录在 GitHub 仓库 `vcup/loimi` 的 Issues 中（通过 `gh` CLI）。见 `docs/agents/issue-tracker.md`。

### Triage labels

五个分诊角色使用默认标签字符串。见 `docs/agents/triage-labels.md`。

### Domain docs

多上下文仓库：根 `GLOSSARY-MAP.md` 指向各模型的 `docs/models/*/GLOSSARY.md`，系统级 ADR 在 `docs/adr/`。见 `docs/agents/domain.md`。


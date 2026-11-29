---
status: accepted
---

# 全部 Loimi 程序源码采用 Rust

用户明确要求包括 eBPF 在内的全部 Loimi 程序源码采用 Rust，因此不采用此前建议的 C eBPF 产品实现，也不以原版 Go dae 作为最终用户态。此要求覆盖网络、各协议、应用插件、管理及 UI 的自有程序源码；参考项目的 C/Go 可用于行为分析与隔离差分验证，符合条件的 Rust 源码和设计可复用。需要改动参考仓库时，先复制到 `.scratch/extra-src`，原项目保持只读。

Rust FFI 调用约定不改变源码语言；Rust wrapper、vendor 路径或预编译 object 也不能把上游 C/Go 数据面变成符合要求的产品实现。构建审计须追踪自有与生成代码、嵌入产物及其来源，并单列外部库、系统和构建工具的依赖关系。这不是声称 Linux、编译器或全部第三方依赖均以 Rust 编写，也不因存在 FFI 就选定新的非 Rust 产品依赖。

内核 verifier、数据布局、挂点、连接状态与旧内核程序退休的 Rust 实现必须作为最早技术验收之一，不能等网络功能迁移完成才检验。编译或加载成功不证明包行为、在途状态安全或性能等价。用户接受 GPL/AGPL 开源发布，但来源、派生关系和每个构件的许可证条件仍分别登记；翻译成 Rust 不消除这些义务，也不保证许可证组合相容。

此决定已接受，技术实现仍待验证。完整功能与任意协议范围见 [需求](</home/vcup/projects/loimi/docs/requirements.md>)，候选路线及 G0–G6 见 [Rust 数据面研究](</home/vcup/projects/loimi/docs/research/rust-dataplane.md>)；通用缺口按 [上游优先决定](</home/vcup/projects/loimi/docs/adr/0003-upstream-first.md>)修复，不以 C/Go 或删功能作为退出方案。

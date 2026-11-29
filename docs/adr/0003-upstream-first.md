---
status: accepted
---

# 通用缺陷与能力缺口优先更新上游 crate

用户明确要求“不适应需求的，应该更新上游 crate”。around 的通用签名准入、注册对象存活期与版本切换缺口，以及所选 Rust eBPF 库的通用能力缺口，应在对应上游 crate 修复并附带通用回归测试。编译器或 linker 的生成能力缺口归对应 rustc/LLVM/bpf-linker 项目，不能把生产者缺口误作 loader 缺陷。Loimi 保留网络、各协议的领域 SDK/adapter、协调和策略，以及应用插件的业务语义；不长期维护重复的 loader、注册框架或私有运行时。通用 runtime 不解释协议会话，网络资源协调不拥有全部领域状态。

正式实施在 `.scratch/extra-src` 副本中准备可独立审阅的上游改动，原参考库保持只读。Loimi 可临时固定补丁 commit，但须记录准确来源、上游 issue/提交关联、未合入差异、回归与下游集成结果，以及替换为含修复版本的条件；替换后仍需验证。上游接纳时间不由本项目承诺，临时固定版本不能成为无退出路径的永久分叉。

此决定不要求照搬上游所有内部算法：普通 maps 等 Rust 等价方案可替代 arena，但完整行为、恢复和性能仍分别验收。所选路径真实需要的通用缺口应修上游；既不为未选算法强造需求，也不以等待上游为理由删功能或回退 C/Go。上游合入、版本号和编译成功都不代替实际验收。

此决定已接受，修复与验证尚未完成。范围见 [需求](</home/vcup/projects/loimi/docs/requirements.md>)，全 Rust 构件边界见 [ADR 0002](</home/vcup/projects/loimi/docs/adr/0002-rust-source-and-reference-reuse.md>)；具体能力归属和 gates 见 [Rust 数据面研究](</home/vcup/projects/loimi/docs/research/rust-dataplane.md>)与 [around 研究](</home/vcup/projects/loimi/docs/research/around.md>)。

# Changelog

本文件遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)；版本号遵循 [Semantic Versioning](https://semver.org/lang/zh-CN/)。日期表示工程发布日期，不代表产品成熟度或验收完成。

## [Unreleased]

## [0.1.0] - 2026-12-08

### Added

- 交付 v0.1.0 首个生产垂直切片：`loimi-core`/`loimi` 的 TOML 配置校验、Linux 接口观察、DNS A/AAAA 解析、状态 API 与 `serve`/`status` CLI，包含具名失败错误与观测元数据。
- 交付 Leptos CSR 管理 WebUI 的凭据门、总览、接口表格/拓扑与 DNS 单次查询；包含证据抽屉、只读状态呈现、主题和响应式布局，以及真实 Chrome/Chromium 浏览器验收（当前证据为 Chrome 157）。
- 交付 gateway/client/upstream 三 VM 真实 KVM 场景、角色化 initramfs、串口证据、资源清理与证据门禁；以静态地址和共享 mcast L2 验证最小管理/DNS/HTTP 闭环，不表示完整网络底座。
- 建立 Rust workspace、固定依赖和公开 CLI/Make 测试缝。
- 建立 static/formal/build/真实 libvirt VM 验证编排、JSON 证据及安全清理入口。
- 增加 TCX ingress、map-in-map 双槽与 `bpf_timer` 回调 primitive 探针，并在记录环境中取得真实 KVM 证据；探针隔离在独立 `probes/` workspace、lockfile 与 `target/probes/`，不进入生产依赖。

# Loimi 自动变更日志工具选型

目标是用一个命令从 Git 历史还原整个产品的日志。所有包共用一个版本。开发版和正式版各自分组。检查与生成须可在本地运行，无需发布到软件包仓库。

## 候选工具

| 工具 | 生成与版本职责 | 适用范围 |
| --- | --- | --- |
| [git-cliff](https://git-cliff.org/docs/configuration/git/) | 依据标签分组，可配置 Conventional Commits 分类与自定义模板 | 适合从完整 Git 历史独立重建产品日志 |
| [Cocogitto](https://docs.cocogitto.io/guide/bump.html) | 提供自动升版、提交检查、日志与钩子 | 适合由提交规范同时决定版本与日志的项目 |
| [release-plz](https://release-plz.dev/docs/config) | 支持 `git_only`、版本组、包级变更日志 | 适合需要编排多个 Rust 包发布的项目 |
| [cargo-release](https://github.com/crate-ci/cargo-release/blob/master/docs/reference.md) | 支持共享版本、签名与发布钩子 | 适合管理 Cargo 工作区版本，日志仍需配套生成器 |
| [conventional-changelog CLI](https://raw.githubusercontent.com/conventional-changelog/conventional-changelog/0cdedf882b7d2c86ea8e03ce0c4fafc597fa2108/website/src/content/docs/conventional-changelog/cli.mdx) | 文档所示版本支持 `--from`、`--to` 和 `--stdout` | 能指定范围，但要引入 Node 工具链并确认安装版本支持这些选项。 |

## 选择与实测

选择 git-cliff 2.14.2。它能直接处理标签和提交、输出 Markdown，生成日志无需先升版，也无需执行 Cargo 发布。采用[项目模板](../../cliff.toml)集中定义分类、作用域和破坏性变更标记。其他候选根据官方资料评估，未逐一安装。

- [命令行参数](https://git-cliff.org/docs/usage/args/)中的 `--with-commit` 可在签名前模拟即将创建的升版提交。模板隐藏该条目，用候选版本号标记未发布分组。实际创建标签后再次生成，结果应逐字节一致。
- 在本仓库实测，启用拓扑排序时 `--unreleased` 会重复展示三个旧版本。关闭这一选项后，已打标签的 HEAD 只显示未发布标题。
- 当前仓库没有 v0.4.1 标签。保留[原始版本记录](../product/changelog-archive.md)，只修正存档后的相对链接。生成文件按实际标签分组，不推断历史发布日期。
- 在临时 Git 仓库验证连续开发版、正式版、次版本、主版本、签名失败、生成器失败和手动改动日志后的检测。

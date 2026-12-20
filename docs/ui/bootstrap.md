# Loimi 管理 UI：首次启动与引导

状态：**设计提案；v0.7.0 起进入实现；v0.8.0 重设计引导/登录/设置视图**。用户已裁定机制方向，本文记录该机制与实现要点。远程/无头生命周期（TLS、远程恢复、会话）的验收见 [v0.7.0 验收](../product/v0.7.0-acceptance.md)。

> **v0.8.0 说明**：`/bootstrap`（V-01）、`/login`（V-02，含 `/settings` 会话管理别名）的**界面与路由已按 v0.8.0 重设计**（见 [`view-design.md`](./view-design.md) 的 V-01/V-02 与 [`visual-spec.md`](./visual-spec.md) §6）；**认证合同不变**：token 在启动日志中给出、无期限直至首个管理员建成、建成后 `/bootstrap` 与 bootstrap API 不可用（404 `bootstrap_unavailable`）、不自动登录、单管理员、服务端会话 cookie（`loimi_session`，HttpOnly/SameSite=Strict/HTTPS 时 Secure）+ CSRF（`loimi_csrf` → `X-Loimi-CSRF`）+ `Origin` 校验、TOTP/一次性恢复码、本地与 `--remote`（TLS + Bearer）恢复。本文 §1–§10 的认证合同继续有效；旧界面文案与旧页面结构以新视图为准。

## 1. 裁定

> **UI 生成默认的随机 token 附加到 URL 内，进入管理页面创建账号密码后失效。**

| 补充裁定 | 内容 |
| --- | --- |
| token 时效 | 无期限，直到账号建立；进程重启后仍有效 |
| token 使用次数 | **不限**。有用户之前可无限次使用 |
| 完成后 | 不自动登录，要求用新凭据重新登录 |
| 用户模型 | **单管理员**，不考虑多用户 |
| 部署假设 | Loimi 通常无头运行，管理员在主机之外操作；引导、登录与恢复都不要求本机浏览器或本机终端 |

## 2. 机制

整个机制只有一个判定条件：

```
token 有效  ⟺  (token 匹配) 且 (系统中不存在任何用户)
```

没有消耗标记、没有一次性语义、没有并发竞态处理。第一个用户建成之后，这个条件永久为假，token 自然失效——不需要额外的作废动作。

**这样做的好处**：

- 不需要 `consumed` 字段与状态机；
- 不需要 CAS、事务、回滚补偿；
- 用户第一次填错、想改用户名、提交失败重试，都不受影响——只要还没建成用户，链接一直可用；
- 实现就是一次查询 + 一次比较。

## 3. Token 规格

| 项 | 值 | 说明 |
| --- | --- | --- |
| 熵 | 192 bit（24 随机字节） | 防止枚举 |
| 长度 | 32 字符（base64url） | 24 字节编码为 32 个 URL 安全字符，直接放 query |
| 字符集 | `A-Za-z0-9-_` | URL 安全，直接放 query |
| 有效期 | 无 | 直到账号建立 |
| 使用次数 | 不限 | 直到账号建立 |
| 比较方式 | 对输入求 sha256 后与存储值常量时间比较 | 文件不存明文 |

## 4. 存储

```
<state_dir>/bootstrap.json      权限 0o600（目录 0700）
  schema_version // 1
  token_hash     // sha256(token)，不存明文
  created_at
```

**只存 hash**：token 明文只在启动日志里出现一次；文件里再存一份明文就多一个泄露面。校验时对输入求 hash 再比较。

同一 state dir 还保存 `account.json`（PBKDF2-HMAC-SHA256 210000 次迭代的版本化密码记录、TOTP 密钥、恢复码哈希）、`sessions.json`（会话哈希、公开 ID 与 CSRF）和 `login-state.json`（失败、退避与锁定）；目录 0700、文件 0600、原子写并 fsync。

`<state_dir>` 取 `management.state-dir`（绝对路径）；未设置时优先取 `network.state-path` 的绝对父目录下 `management`，否则取配置文件父目录下 `.loomi-state`。systemd 安装器生成的最小配置显式写 `/var/lib/loomi/management`，落在 `StateDirectory=loomi` 内，不写只读的 `%d/loomi.kdl`。

**进程启动时**：若文件存在则直接复用（不重新生成）。若不存在则生成并写入。

明文 token 无法从文件恢复，所以丢失后只能轮换——见 §6。

## 5. 流程

```
首次启动
   │
   ├─ bootstrap.json 存在？ 是 → 复用；否 → 生成并写入
   ├─ 输出到启动日志（仅此一次）：
   │     Loimi 尚未完成管理员设置。请打开：
   │     https://<host>:<port>/bootstrap?t=<token>
   │     设置完成后该链接立即失效。
   │     如链接已丢失，在服务器执行：loimi admin reset-bootstrap
   │     或经 TLS 远程执行：loimi admin reset-bootstrap --remote
   │
   ▼
访问 /bootstrap?t=<token>
   │
   ├─ 判定：token 匹配？且无任何用户？
   │     ├─ 否 → 显示"链接无效或已完成设置"，给出恢复路径（§6）
   │     └─ 是 → 显示引导页（同时把 token 从地址栏移除，§8）
   │
   ▼
引导页
   │
   ├─ 用户名
   ├─ 密码（规则见 §7）
   ├─ 提交
   │
   ▼
创建成功 → 跳转 /login?reason=setup-complete
         → 登录页提示"管理员已创建，请用刚才设置的凭据登录"
         → 用新凭据登录成功 → /overview
```

管理接口返回 `bootstrap_available` 仅表示"无用户且 `bootstrap.json` 存在"；有用户后 `/bootstrap` 与 bootstrap API 都不可用（404 `bootstrap_unavailable`）。URL 的主机部分取 `management.public-url`（已配置时），否则取当前请求的 scheme 与 Host；HTTPS 由 `management.tls` 提供。重启后若 `bootstrap.json` 已存在，明文 token 无法从文件恢复，启动日志会提示执行 `loimi admin reset-bootstrap`；HTTPS 未启用时启动日志会明确提示连接未加密。`/bootstrap`、`/login` 与认证 API 响应带 `Referrer-Policy: no-referrer`。

**终点是登录页，不是控制台首页**：强制用户用新密码成功登录一次，确认凭据确实可用，避免"设置成功却登录不了"的孤立状态。

## 6. 恢复

Loimi 通常无头运行，管理员在主机之外操作，因此每条恢复动作**同时有本地与远程两条路径**；远程路径要求管理连接启用 TLS 并使用 Bearer 管理令牌。两条路径不互为替代：远程可用时不必登录主机，管理面完全不可达时仍可回到本地逃生。

| 情形 | 本地（不经网络） | 远程（TLS + Bearer 管理令牌） |
| --- | --- | --- |
| 链接丢了（日志滚了、浏览器换了） | `loimi admin reset-bootstrap` 生成新 token 并打印；旧的随之失效；已有用户时拒绝并指向 `reset-password` | `loimi admin reset-bootstrap --remote` 调 `POST /api/v1/admin/reset-bootstrap`，只在响应中返回一次 `bootstrap_url` 与 token；已有用户返回 409 `already_configured` |
| 已建成用户，忘记密码 | `loomi admin reset-password [--username NAME]`：**交互式读两遍**（或 `--password-stdin`），**不接收命令行密码参数**（进程列表会泄露），执行前显示将失效的会话数 | `loomi admin reset-password --remote`（同样交互或 `--password-stdin`）调 `POST /api/v1/admin/reset-password`，返回 `revoked_sessions`；用户名不匹配返回 404 `username_mismatch` |
| 账号被锁定或 TOTP/恢复码都丢失 | 同上；重置同时清空 TOTP、恢复码与失败计数 | 同上；返回 `revoked_sessions` |
| 怀疑会话泄露，只想踢掉所有会话 | `loimi admin revoke-sessions` | `loimi admin revoke-sessions --remote` 调 `POST /api/v1/admin/revoke-sessions`，返回 `revoked_sessions` |

远程命令复用 CLI 的 `--server`、`--ca` 与配置中的 TLS 地址，**拒绝非回环明文 HTTP**，不提供跳过证书校验的选项。`/api/v1/admin/*` 只接受 Bearer 管理令牌，拒绝会话 cookie（`bearer_required`）；非 TLS 远程请求返回 `tls_required`。管理 API 的 `reset-password` 只接受新密码字段；密码不由命令行参数传递。

本地命令**不经过管理 API**，因此在管理面不可用、TLS 配置错误或会话全部失效时仍然可用。UI 不能是唯一入口——这是原始设计要求（[runtime-composition §3](../runtime-composition.md) 控制面自恢复）的落实；本地路径与远程路径并存，而不是二选一。

任何"链接无效"的页面都必须同时显示本地命令与远程命令（或可直接执行的远程动作），而不是只给一个红色错误。

## 7. 账号规则

**用户名**：字母、数字、`.`、`-`、`_`；不区分大小写。

**密码**（2026-12-06 已裁定，依据 NIST SP 800-63B-4 Rev 4；见 `design-framework.md` §7.4 R-35）：

| 项 | 规则 | 依据 |
| --- | --- | --- |
| 长度 | **15–128 字符** | 63B-4 §3.1.1.2：单因子密码最小 15、最大允许 ≥64；15 取代旧值 12 |
| 组合规则 | **无**（不强制大小写/数字/符号混合） | 63B-4：组合规则降低熵且促使用户可预测变换（`Password1!`） |
| 过期 | **无** | 63B-4：不得强制周期性更换 |
| blocklist | **完整比对**，命中时**给出拒绝理由**（"该密码出现在已知泄露库中"），不是只给通用错误 | 63B-4：拒绝须给理由 |
| 字符处理 | **Unicode 全支持 + NFC 归一** | 63B-4：须接受任意可打印 Unicode 并对归一化形式比较 |
| 禁项 | 不得要求 hint；**禁止知识型验证（KBA）** | 63B-4 |
| 可用性 | **允许粘贴**、**允许显示（眼睛切换）** | 63B-4：密码管理器必须可用 |
| 强度提示 | **实时提示**（辅助，不作阻断依据） | 本项目保留 |
| 权威 | 前后端同一套规则，**后端为权威** | 本项目保留 |

**登录限速**（新增，同属 R-35）：连续失败 5 次 → **指数退避 30s、60s、120s…上限 3600s**；连续失败 20 次 → **锁定并指向 `reset-password`**（直到重置才解除）；与 TOTP/恢复码失败共用同一计数。`totp_required` 不计失败。理由：单管理员模型下，登录入口是唯一在线暴力破解面，而 `reset-password` 是本地与远程（`--remote`）逃生路径（§6）——两者必须连起来。

限速在服务端生效：返回 `429 rate_limited` 并带 `retry_after_seconds`；锁定返回具名 `locked`，提示执行 `reset-password`（本地或 `--remote`）。失败统一返回通用 `invalid_credentials`，不泄露用户名是否存在。浏览器认证使用服务端会话 cookie（`loimi_session`：`HttpOnly`、`SameSite=Strict`、`Path=/`、HTTPS 时 `Secure`，12 小时）与 CSRF 令牌（`loimi_csrf` 非 HttpOnly、`SameSite=Strict`）；非 `GET/HEAD/OPTIONS` 的 cookie 请求需 `X-Loimi-CSRF` 等于 cookie 且 `Origin` 与当前 scheme+Host（或 `public_url`）一致，否则返回 `csrf_failed`/`origin_invalid`。Bearer 请求不受 cookie CSRF 路径约束。会话 ID 为 256 位随机数，只存哈希；支持多会话列表/撤销。WebUI 不再把管理令牌写入 `sessionStorage` 或 `localStorage`。

**没有"稍后设置"**：引导页不可跳过。原始文档明确禁止默认凭据与开放地址。

## 8. 工程注意

| 项 | 做法 | 理由 |
| --- | --- | --- |
| 引导成功后清 URL | `history.replaceState` | 一行代码，避免 token 留在自己浏览器的历史里 |
| 不向外部发 Referer | `Referrer-Policy: no-referrer` | 同上 |
| 有用户后 `/bootstrap` 返回 404 | — | 避免误以为还能再次引导 |
| `bootstrap.json` `0o600`，目录 `0700` | 只存 hash | 常规做法 |
| 非回环管理监听必须启用 TLS | `management.tls` 缺失时 `config check` 与启动拒绝 | 密码、会话 cookie 与 Bearer 令牌不裸奔过网 |
| 回环明文仍允许 | quickstart/本地开发保留 `http://127.0.0.1`；此时页面显示"连接未加密" | 密码确实明文过网，这是真实提示 |

引导窗口很短、配置者全程在场、此时系统里没有任何值得攻击的东西。因此**不做**过期、不做防扫描伪装、不做复杂竞态处理。

## 9. 单管理员的连带影响

| 面 | 结果 |
| --- | --- |
| 认证模型 | 一个账号，无角色、无权限组、无邀请流程；**可选 TOTP（默认关闭）+ 一次性恢复码**（启用 TOTP 时必须生成，防单管理员锁死） |
| 密码重置 | 走本地命令或经 TLS + Bearer 管理令牌的远程 admin 命令；没有"忘记密码"自助流程（单用户时没有第二个人能帮你） |
| 会话 | 可有多个并发会话（多设备），都属于同一账号；"退出所有设备"是有用功能 |
| L-UI-01 / D-API-01 的 UI 面 | 收敛为：登录页、设置页（改密码、会话管理）、引导页。无用户管理页 |
| A-ASSIST-01 的授权 | 仍需要——Agent 的执行授权是"管理调用者"层面的，与多用户无关 |

## 10. 仍未决

> **2026-12-06：本节原 3 项已全部裁定**（→ `design-framework.md` §7.4 R-35），保留原文供核对。

1. ~~密码强度规则的最终值（§7 是建议）。~~ **已裁定**：见 §7 表格（15–128 / 无组合规则 / 无过期 / blocklist 完整比对+给理由 / Unicode+NFC / 禁 hint+KBA / 允许粘贴+显示 / 登录限速）。
2. ~~是否在设置页提供 TOTP（引导页不强制）。~~ **已裁定：提供 TOTP，默认关闭，引导页不强制，启用时必须生成一次性恢复码。**
3. ~~`reset-bootstrap` 与 `reset-password` 的具体命令形态与是否需要二次确认。~~ **已裁定**：`loimi admin <verb>` 动词位置固定；确认靠交互不靠 flag；`reset-bootstrap` **无需**二次确认（引导窗口内系统无值得攻击对象）；`reset-password` **需显示将失效的会话数**，且不接收命令行密码参数。

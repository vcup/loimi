# 独立部署 WebUI

在仓库根目录执行 `make webui-package`。构建需要 Make、Python 3、Rust/Cargo、`wasm32-unknown-unknown` 标准库、匹配的 wasm-bindgen 工具和 Trunk（验证版本 0.22.2）。只构建前端，无需 `loimi` 可执行文件。默认交付仍是内嵌 WebUI 的单个 `loimi` 二进制；独立打包供反向代理或静态站点部署使用。

```sh
make webui-package
sha256sum target/loimi-webui.tar.gz | tee target/webui.sha256
make webui-package
sha256sum -c target/webui.sha256
tar tzf target/loimi-webui.tar.gz
```

相同输入和工具链下，包内文件排序、权限、属主和时间固定。打包器仅收录入口 HTML、CSS、JS 和 Wasm，核对入口中的 SHA-384 和归档内容。拒绝符号链接、PEM 私钥标记及常见明文 Bearer 令牌。检查无法识别所有秘密，勿向前端注入凭据。

**v0.8.0 构建产物**：Trunk 产出 `design-tokens-*.css` + `style-*.css`（以及 `loimi-webui-*.js`、`loimi-webui-*_bg.wasm` 与 `index.html`）；**不再有 `charts.css`**，`webui/style.css` 是 `webui/css/*.css` 的合成结果（`python3 webui/build_css.py`）。打包器 [`tests/webui/package_dist.py`](../../tests/webui/package_dist.py) 按 `index.html`、`design-tokens-*.css`、`style-*.css`、`loimi-webui-*.js`、`loimi-webui-*_bg.wasm` 各恰一份收录。`webui/build_views.py`、`build_tokens.py`、`build_css.py` 的 `--check` 已包含在 `make webui-build` 中。

## 静态站点

用 `tar xzf target/loimi-webui.tar.gz -C /srv/loimi-ui` 解压到预先创建的空目录。静态服务器以该目录为站点根目录，资源路径从 `/` 开始。浏览器需支持 ES 模块和 WebAssembly。实际管理功能需要同源 API；推荐由 Nginx 或其他反向代理在 **HTTPS** server 块中同时提供静态文件与 `/api/`，将 `loimi_api` 配置为受信任的后端 upstream。

```nginx
root /srv/loimi-ui;
include mime.types;
location ^~ /api/ {
    proxy_pass https://loimi_api;
    proxy_http_version 1.1;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_read_timeout 3600s;   # SSE /api/v1/observability/stream
    proxy_buffering off;
}
location ~ \.(js|css|wasm)$ { try_files $uri =404; }
location / { try_files $uri /index.html; }
```

确认 MIME 表为 `.wasm` 设置 `application/wasm`。直接打开并刷新 `/network/interfaces`，应显示接口页。缺失的静态资源应返回 404，`/api/v1/status` 应保留后端响应和认证要求，不能返回入口 HTML。

**路由表（v0.8.0）**：嵌入式壳的 `SPA_ROUTES` 共 55 条——39 个规范视图路由、11 个非视图域根（`/network`、`/dns`、`/routing`、`/egress`、`/http`、`/traffic`、`/trust`、`/runtime`、`/observability`、`/integrations`、`/system`；`/overview` 已是视图路由）、`/settings`、`/maintenance`、`/runtime/capabilities/{id}`、`/runtime/operations/{id}`、`/`。旧路由（`/network/routes`、`/wan`、`/lan`、`/dns/resolve`、`/proxy`、`/operations`）**已不存在**；未列入 `SPA_ROUTES` 的路径由服务端返回 404（JSON 错误 envelope，不静默渲染入口）；已列入但客户端无法解析的路径由客户端渲染具名「未找到」页。

## 认证、Cookie、CSRF 与 TLS

WebUI 不再把管理令牌存入 `sessionStorage` 或 `localStorage`。登录通过 `POST /api/v1/auth/login` 建立服务端会话，浏览器自动携带同源 cookie：

- `loimi_session`：`HttpOnly`、`SameSite=Strict`，HTTPS 时 `Secure`；页面脚本不可读。
- `loimi_csrf`：非 `HttpOnly`、`SameSite=Strict`，HTTPS 时 `Secure`；前端从该 cookie 读取 CSRF 令牌，对非 GET 请求附加 `X-loimi-CSRF` 请求头。
- 非 `GET/HEAD/OPTIONS` 的 cookie 认证请求还校验 `Origin`；跨站或伪造来源被拒绝。
- 退出登录调用 `POST /api/v1/auth/logout`，服务端撤销会话并清 cookie，前端清本地状态。

因此独立部署必须满足：

1. **同源**：静态站点与 `/api/` 在同一 origin（同一 scheme、主机、端口）。不要让静态页从另一个 origin 调 API；否则 `SameSite=Strict` cookie 不会发送，CSRF 与 Origin 校验也会失败。
2. **HTTPS**：远程管理必须 TLS。反向代理终止 TLS 时，浏览器到代理使用 HTTPS；loimi 后端 `management.tls` 也应启用，或后端只在受信回环/内网由代理访问。`Secure` cookie 需要 HTTPS 才能回传；纯 HTTP 下页面会提示连接未加密，且远程监听会被 loimi 拒绝。
3. **代理头与来源校验**：保留原始 `Host`；loimi 当前**不读取** `X-Forwarded-Proto`，其 `tls` 标志来自 `management.tls` 配置、Origin 校验使用配置的 `public-url` 或 `Host` +（`tls` 存在时 https，否则 http）。若代理终止 TLS 而后端未启用 `management.tls`，浏览器 `Origin: https://…` 会与后端推导的 `http` 不匹配（`origin_invalid`）；因此请在 `management.public-url` 写入外部 `https://` 地址，或让后端也启用 `management.tls`。如代理修改路径或剥离前缀，需保证 `/api/v1/...` 原样到达后端。
4. **流式响应**：`/api/v1/observability/stream` 是 SSE，代理需关闭缓冲并放宽读超时；否则图表只显示陈旧快照或断开。
5. **Cookie 路径**：cookie 默认路径为 `/`，由浏览器同源发送；代理不应改写 `Set-Cookie`。`Secure` 属性由 loimi 根据配置是否启用 `management.tls` 决定（不是按单次连接判断）；启用 TLS 配置即带 `Secure`。

## 首次引导与远程恢复

引导链接由 loimi 启动日志或 `loimi admin reset-bootstrap --remote` 给出；浏览器打开 `https://<站点>/bootstrap?t=<token>`。页面从 URL 读取 token，成功后用 `history.replaceState` 清除；响应带 `Referrer-Policy: no-referrer`。引导页不依赖静态站点目录可写，也不把 token 发送到第三方。v0.8.0 中 `/bootstrap` 是 V-01（`首次引导`）、`/login` 是 V-02（`登录与管理会话`，`/settings` 为同一视图的会话管理别名），界面已重设计，认证合同与响应头不变（见 [`docs/ui/bootstrap.md`](../ui/bootstrap.md)）。

独立站点部署时，恢复路径仍同时存在：本地 `loimi admin reset-bootstrap|reset-password|revoke-sessions` 与远程 `--remote`（经 TLS + Bearer）。静态站点不得缓存引导/登录页为可离线写入口，也不得把管理令牌写入静态资源。

## 验证

- 在代理后打开 `/bootstrap?t=<token>` 建号，确认不自动登录、跳 `/login?reason=setup-complete`、token 从地址栏消失。
- 登录后检查响应头与浏览器存储：`loimi_session` 为 HttpOnly，存储中无管理令牌；非 GET 请求带 `X-loimi-CSRF` 且成功，去掉后失败。
- 刷新 `/egress/groups`、`/runtime/operations`、`/maintenance`、`/settings` 深链不返回 404；SSE 在代理后持续更新。
- 刷新任意域根（如 `/dns`）落到该域首视图（`/dns/views`）；刷新旧路由（如 `/proxy`）不再返回旧页面。
- 从外部机器用 `loimi --server https://<站点> --ca <证书> status` 验证同一管理 API。

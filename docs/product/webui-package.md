# 独立部署 WebUI

在仓库根目录执行 `make webui-package`。构建需要 Make、Python 3、Rust/Cargo、`wasm32-unknown-unknown` 标准库、匹配的 wasm-bindgen 工具和 Trunk（验证版本 0.22.2）。只构建前端，无需 `loimi` 可执行文件。

```sh
make webui-package
sha256sum target/loimi-webui.tar.gz | tee target/webui.sha256
make webui-package
sha256sum -c target/webui.sha256
tar tzf target/loimi-webui.tar.gz
```

相同输入和工具链下，包内文件排序、权限、属主和时间固定。打包器仅收录入口 HTML、两份 CSS、JS 和 Wasm，核对入口中的 SHA-384 和归档内容。拒绝符号链接、PEM 私钥标记及常见明文 Bearer 令牌。检查无法识别所有秘密，勿向前端注入凭据。

## 静态站点

用 `tar xzf target/loimi-webui.tar.gz -C /srv/loimi-ui` 解压到预先创建的空目录。静态服务器以该目录为站点根目录，资源路径从 `/` 开始。浏览器需支持 ES 模块和 WebAssembly。实际管理功能需要同源 API，以下 Nginx 片段放入 HTTPS server 块，将 `loimi_api` 配置为受信任的后端 upstream。

```nginx
root /srv/loimi-ui;
include mime.types;
location ^~ /api/ { proxy_pass http://loimi_api; }
location ~ \.(js|css|wasm)$ { try_files $uri =404; }
location / { try_files $uri /index.html; }
```

确认 MIME 表为 `.wasm` 设置 `application/wasm`。直接打开并刷新 `/network/interfaces`，应显示接口页。缺失的静态资源应返回 404，`/api/v1/status` 应保留后端响应和认证要求，不能返回入口 HTML。

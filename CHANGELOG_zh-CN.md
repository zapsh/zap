# Zap 更新日志（中文版）

> 文档源：`CHANGELOG_zh-CN.md`（位于仓库根）。  
> 由 `build.sh` 拷贝到 `data/www/html/CHANGELOG_zh-CN.md`，  
> 后端 `GET /api/docs/changelog?lang=zh-CN` 渲染为 HTML 后展示。
> 完整英文版参见 [`CHANGELOG.md`](./CHANGELOG.md)。

## v1.8.8（2026-12-21）

### 新增

- **系统设置 → 下载源** 新增“GitHub 加速模板”，留空直连，支持 `{URL}` / `{ENC}` / `{PATH}` 三种占位符；只填代理域名时自动按路径透传补全。
- GitHub 加速模板同时用于 fnm 安装、系统更新和商店源同步；包体、`.sha256`、`.sig` 统一走代理，校验逻辑不变。
- 商店源管理增加 GitHub 通道加速支持，`{PATH}` 兼容 `codeload.github.com`。
- 集群节点“进程快照”空态改为显示真实失败原因（HTTP 403、Token 过期、接口不存在等），不再一律提示“需要管理员 Token”。
- 下载源页面补充本地目录 `file:///opt/zap-pkg` 格式说明，以及三种 GitHub 模板的完整示例和链接预览。
- 容器运行时完善 Podman 支持：可配置 `podman_socket` 与 `podman_rootless`，支持 rootless socket；状态接口返回 `runtime` / `rootless` / `user_usable`；`ZAP_CONTAINER_RUNTIME` 可临时覆盖设置。
- podman-compose 项目标签 `io.podman.compose.project` 与 Docker Compose 标签同时兼容。
- 安装脚本新增 `--install-runtime <none|docker|podman>` / `ZAP_INSTALL_RUNTIME`，可自动安装 Podman 与 podman-compose 并启用 `podman.socket`；卸载脚本新增 `--purge-runtime`。
- 新增 `data/services/podman.yaml`，Podman 配置改为在「服务配置 → Podman」中管理 `/etc/containers/*.conf`。
- 新增 Docker → Podman 迁移工具：支持镜像（`docker save` → `podman load`）与数据卷（busybox tar 中转），页面提供入口。
- 新增普通用户独立 Podman rootless 命名空间准备接口 `POST /docker/user-ns/ensure`；普通用户所有容器请求携带 `owner_user`，zapexec 按 uid 自动切到各自 socket，CLI 同步设置 `CONTAINER_HOST` / `XDG_RUNTIME_DIR`，管理员仍用全局 socket。
- 文件管理器工具栏新增「下载管理器」：支持把远程 URL 作为后台任务下载到用户目录，退出登录后继续运行，可在任务面板看进度 / 日志、取消、查看结果文件。
- 「计算大小」按钮改为仅显示图标，文字提示保留在 title 中。

### 修复

- 修复终端 `Ctrl+Shift+V` 粘贴多出 `^[[200~` / `^[[201~` 的问题，粘贴只发送纯文本。
- 修复 `zapupgrade` 使用 GitHub 渠道时缺少 `/download/v<版本>/` 导致 404 的问题。
- 修复在线升级下载阶段点击取消无效的问题，取消后立即终止并落为已取消。
- 升级下载新增 10 分钟无进展自动中止、网络中断按 `Range` 断点续传、最多 4 次重试。
- `.sha256` / `.sig` / `latest.txt` 等小文件遇到瞬时网络错误（EAGAIN、超时、5xx）自动重试，404 与校验失败仍直接失败。
- 重启后自动清理“已请求取消但仍显示进行中”的旧升级任务。
- 修复 GitHub 加速模板输入框点击清除后前端报错的问题。
- 优化下载源页面的提示排版、占位符说明逐行显示。
- 修复切换容器运行时后 zapexec 仍复用旧连接的问题，客户端按 socket 缓存，切换后自动重连。
- 普通用户容器权限收紧为仅 Podman rootless 可用；rootful Podman 不再对普通用户放开。
- 容器状态、镜像构建日志与 Compose 错误文案改为运行时中立，不再一律显示 Docker。
- 四层转发（Nginx stream）新增系统级端口占用检测，避免规则写入后 nginx reload 失败。

> 生效说明：以上后端改动需要重新编译并部署 `zapd`、`zapexec`、`zapupgrade` 和前端；节点表会自动补充 `top_processes_error` 列。

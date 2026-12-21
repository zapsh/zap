# 常见问题（FAQ）

> 文档源：`FAQ_zh-CN.md`（位于仓库根）。  
> 由 `build.sh` 拷贝到 `data/www/html/FAQ_zh-CN.md`，  
> 后端 `GET /api/docs/faq?lang=zh-CN` 渲染为 HTML 后展示。

## Q1：如何修改端口

- 修改 zap.yaml 文件
  修改 
  ```yaml
  server:
    address: 0.0.0.0
    port: 2663
    #如果设置为 zap , 后端访问必须加前缀 : https://<server>:port/zap, 否则404
    url_prefix: ""
  ```

## Q2：GitHub 源升级报 404 怎么办？

旧版 `zapupgrade` 会拼出错误地址：

```text
https://github.com/zapsh/zap/releases/zap-v1.8.3-linux-amd64.tar.gz
```

正确地址必须包含 tag 目录：

```text
https://github.com/zapsh/zap/releases/download/v1.8.3/zap-v1.8.3-linux-amd64.tar.gz
```

源码已修复，但需要重新编译并替换服务器上的 `zapupgrade` 才会生效：

```bash
cd /home/zap/code/zap
cargo build -p zapupgrade --release
sudo install -m 0755 target/release/zapupgrade /usr/local/zap/zapupgrade
```

## Q3：GitHub 下载慢、校验文件下载失败怎么办？

在 **系统设置 → 下载源** 配置“GitHub 加速模板”。留空表示直连 GitHub；配置后同时用于 fnm 安装、系统更新和商店源同步。

支持三种占位符：

```text
https://domain.com/{URL}        完整原始地址，原样插入（前缀代理）
https://domain.com/?url={ENC}   URL 编码后的地址（query string 代理）
https://domain.com/{PATH}       去掉 github.com / codeload.github.com 的路径（路径透传代理）
```

只填代理域名（如 `https://gh.zap.dev`）会自动按 `{PATH}` 补全。包体、`.sha256`、`.sig` 都走同一模板，校验逻辑不变。

## Q4：在线升级卡在下载，点取消没反应？

新版已处理：

- 下载阶段可响应取消，不再等整包下载完。
- 连续 10 分钟没有字节进展会自动中止。
- 网络中断后按 `Range` 断点续传，最多重试 4 次。
- 旧的“已请求取消但仍显示进行中”任务在重启后会自动落为已取消。

如果服务器仍出现旧行为，请确认已重新部署新版 `zapd`。

## Q5：离线环境下载源本地目录怎么写？

可填绝对路径或 `file://` 形式，保存后会统一规范为：

```text
file:///opt/zap-pkg
```

目录需放在面板所在机器上，并按包的原有目录结构预放源码包。

## Q6：集群节点看不到“进程快照”怎么办？

进程快照不是主控 admin 登录态决定的，而是主控使用节点管理里保存的 **节点 API Token** 访问节点 Admin 接口 `/system/config/processes` 采集的。

注意：

- “接管这台机器”不会签发或升级节点 Token。
- “测试连接”通过也不会写入 Token，必须点 **保存** 才会签发。
- Token 必须由节点的管理员账号签发，且未过期、未被下线。

新版会在空态显示真实失败原因（如 HTTP 403、Token 过期、接口不存在）。排查后到 **集群 → 节点管理 → 编辑节点**，用节点管理员账号密码重新保存一次，等待约 15 秒采集即可。

## Q7：终端 `Ctrl+Shift+V` 粘贴多出 `^[[200~` 怎么办？

这是 bracketed paste 标记被显示在命令行里。新版终端已统一关闭该包装，粘贴只发送纯文本。重新构建并部署前端后生效。

## Q8：Docker / Podman 运行时怎么选？普通用户能用容器吗？

在 **系统设置 → 运行环境 → 容器运行时** 选择 `auto` / `docker` / `podman`。也可用环境变量 `ZAP_CONTAINER_RUNTIME` 临时覆盖（不改面板设置）。

- `auto`：优先 docker，没有 docker 才用 podman。
- 选 Podman 时可填 `podman_socket`：
  - rootful：`/run/podman/podman.sock`
  - rootless：`/run/user/<uid>/podman/podman.sock`
- socket 位于 `/run/user/` 会自动识别为 rootless，也可手动开启 `podman_rootless`。

普通用户只有 **Podman rootless** 时才能使用容器功能；Docker 和 rootful Podman 下容器以 root 运行、没有用户隔离，容器能力仍仅管理员可用。切换运行时后无需重启 zapexec，客户端会按新 socket 自动重连。

## Q9：安装脚本能自动装 Podman 吗？

可以：

```bash
sudo bash scripts/install.sh --install-runtime podman
sudo ZAP_INSTALL_RUNTIME=podman bash scripts/install.sh
```

`docker` 同理；默认 `none`，不改变旧机器行为。卸载时默认不删除系统容器运行时，如需清理：

```bash
sudo bash scripts/uninstall.sh --purge-runtime
```

Podman 配置在 **服务配置 → Podman** 中管理（`/etc/containers/*.conf`），不再套用 Docker 的 `daemon.json`。

## Q10：怎么把 Docker 的镜像 / 数据卷迁到 Podman？

在容器管理页面点 **迁移到 Podman**，选择“镜像”或“数据卷”，每行填一个镜像引用或卷名即可。镜像走 `docker save` → `podman load`；卷通过临时 busybox 容器中转 tar。也可调用 `POST /docker/migrate`。

## Q11：普通用户如何获得独立的 Podman 命名空间？

管理员为指定用户准备：

```bash
curl -X POST https://<server>:2663/api/docker/user-ns/ensure \
  -H 'Authorization: Bearer <admin-token>' \
  -H 'Content-Type: application/json' \
  -d '{"user":"alice"}'
```

会在该用户 home 下写独立的 `containers.conf` / `storage.conf`，准备 `/run/user/<uid>/podman/podman.sock` 并启动 rootless system service。

就绪后，普通用户的所有容器请求都会携带 `owner_user`，`zapexec` 按该用户的 uid 自动切到自己的 rootless socket；镜像构建、Compose 等 CLI 同步设置 `CONTAINER_HOST` / `XDG_RUNTIME_DIR`。管理员仍使用面板配置的全局 socket。未就绪时普通用户的容器接口会明确拒绝。

## Q12：四层转发端口被占用怎么办？

新增或修改 Nginx stream 规则时会同时检查：

- 面板库里是否已有相同 `listen_ip:port/protocol` 规则；
- 系统层面该端口是否已被其它进程监听（TCP 用 bind 探测，UDP 同理）。

冲突会直接返回具体错误，建议停用占用服务或更换端口。

## Q13：文件管理器的「下载管理器」是什么？支持离线下载吗？

工具栏的下载管理器图标打开后台下载任务面板。点「新建下载」填入远程 URL（可选文件名与保存目录，默认保存到家目录下的 `Downloads`），服务端会把文件流式写入目标账号目录。

下载登记在通用任务队列（`kind=download`），**退出登录或关闭页面都不会中断**；重新登录后可以在面板里看进度、日志、取消任务，成功后点「查看文件」直接跳到所在目录。仅允许 http/https 公网地址（含重定向逐跳校验），内网地址会被拒绝，目标目录仍受文件管理原有的用户沙箱限制。面板进程重启后，未完成的任务会落为失败并写清原因，需重新提交。

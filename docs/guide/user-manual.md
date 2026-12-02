---
title: 
---

# 用户手册

> 文档源：`USER_MANUAL_zh-CN.md`（位于仓库根）。  
> 由 `build.sh` 拷贝到 `data/www/html/USER_MANUAL_zh-CN.md`，  
> 后端 `GET /api/docs/manual?lang=zh-CN` 渲染为 HTML 后展示。

## 安装 / 升级

详见 [升级指南](./upgrade.md)。

## 常用入口

| 功能 | 入口 | 备注 |
|---|---|---|
| 添加站点 | 站点 → 添加站点 | 支持 PHP / 反向代理 / 静态 |
| 部署证书 | SSL/TLS | 申请 + 部署一键完成 |
| 定时任务 | 文档 → 用户手册 / 定时任务 | cron 表达式 |
| 文件管理 | 文件管理 | 远端服务器 + 桌面客户端 |
| 应用商店 | 应用商店 | 一键安装 GitHub 上架的应用 |
| 下载源 | 系统设置 → Zap 设置 → 下载源 | 应用商店取源码包的地址，可切国内 / Cloudflare / 本地目录 |
| 纳管 / 接管节点 | 集群 → 节点管理 / 监控大屏 | 手工 Token 或账号密码自动签发 |

## 集群（受管节点 / 节点视图）

入口：**集群 → 节点管理**（纳管）与 **集群 → 监控大屏**（总览）。主控给每台节点存一份加密凭据，指标由主控每 15 秒采样落库；节点离线时曲线断开，但主控自身不受影响。

### 添加节点：两种凭据方式

| 方式 | 填写内容 | 适用 |
|---|---|---|
| API Token（手工） | 先在节点「个人中心 → API Token」创建 `zap_` 开头的 Token，再填到主控 | 节点上已有**管理员账号签发**的 Token |
| 账号密码（自动签发） | 填节点登录账号、密码（开了两步验证还要填验证码） | 新装好的面板还没登录创建 Token。保存时主控登录节点并签发一个长效 Token，密码不落库 |

- 节点 Token 必须属于**管理员账号**：添加 / 测试时会校验 `/user/info` 角色。网络速率与 Top 10 进程快照来自节点的 Admin 接口，普通用户 Token 会被当场拒绝。
- 「测试」按钮：Token 模式读取节点系统信息并校验管理员权限；账号密码模式只验证能否登录，**不签发 Token**，可重复点击。
- Token 加密存储且从不回显；在节点上删除或过期后，编辑节点重填账号密码即可自动换发。
- 接管时的权限以**该节点上 Token 所属账号**为准：只看监控可用普通用户 Token；要在节点视图里改站点 / 文件 / 进程，请用该节点管理员账号签发的 Token。

### 接管节点

在节点列表或监控大屏点「接管」：整页重载后，左侧菜单、登录身份与权限都由该节点提供，页面上的读写、终端、下载都发生在那台机器上。

- 只读浏览要求主控账号有 `system.monitor:view`；写操作、终端和 WebSocket 还需要 `node:edit`。
- 主控自有接口（登录、节点台账、开发 Token 等）不会转发；顶栏「返回主控」可随时退出。
- 节点 Token 失效只影响节点侧请求：回「集群 → 节点管理」更新凭据即可，不会把主控踢回登录页。

### 分组、筛选与批量操作

- 「分组管理」可新增 / 改名 / 删除分组；删除分组只把节点变为「未分组」，不会删除节点。节点列表和监控大屏都能按分组过滤。
- 列表支持按名称 / 地址 / IP / 备注搜索，按状态、在线状态、分组筛选，按名称 / CPU / 内存 / 最近在线排序。
- 勾选多台节点可批量启停、批量改分组、批量下发**已有的应用商店脚本**（不执行任意命令）；结果逐台返回。

### 凭据到期与告警

- 添加节点时可选 Token 有效期（天）；列表显示「正常 / 未知 / 失效 / 已过期」，失效或过期时点「轮换凭据」用账号密码重新签发。
- 「告警设置」可配置 CPU / 内存 / 磁盘阈值、离线时长与冷却时间，可选邮件通知管理员；每分钟巡检一次，告警记录在「告警记录」里查看。同一节点同类告警在冷却期内只通知一次。
- 采样数据保留 14 天，由每日清理任务处理。

### 归属与权限

- 每台节点有归属用户：管理员可查看全部节点并指派归属；其他角色只能查看、操作自己名下的节点，接管代理同样按归属校验。
- 只读浏览要求 `system.monitor:view`；写操作与终端还需要 `node:edit`。

## 下载源（含离线环境）

应用商店安装软件时要从镜像取源码包（nginx / php / mysql / pcre2 等）。**这个地址是可配的**，
在「系统设置 → Zap 设置 → 下载源」里改，三种形态：

| 形态 | 取值 | 适用 |
|---|---|---|
| 国内镜像（默认） | `https://mirrors.zap.cn/pkg` | 国内机器 |
| Cloudflare 镜像 | `https://mirrors.zap.sh/pkg` | 海外机器，或国内源不通时 |
| 本地目录 | `/opt/zap-pkg`（保存后规范为 `file:///opt/zap-pkg`） | **离线机房**：没有外网 |

本地目录的目录结构与镜像一致，照着镜像的子路径放即可：

```text
/opt/zap-pkg/nginx/nginx-1.28.0.tar.gz
/opt/zap-pkg/php/php-8.3.6.tar.gz
/opt/zap-pkg/openssl/openssl-3.5.6.tar.gz
/opt/zap-pkg/mariadb/mariadb-11.4.5-….tar.gz
```

要点：

- 目录必须**预先存在**（否则保存时会拒绝：避免配了个空路径，装包时才发现取不到）
- 改动只对**下一次**安装生效，正在跑的任务不受影响
- 配置落在 `{ZAP_PATH}/data/mirror.yaml`（zapd 写、zapexec 读），手工改也生效
- 第三方包仓库的脚本若不读 `pkg_mirror`，仍会用它自己写死的地址

## 应用部署（Application Manager）

入口：**站点 → 应用管理**。把 Git 仓库或站点目录里的程序托管起来：Python / Node.js / 通用跑成 systemd
常驻进程并自动反代到站点域名下；静态站点只构建产物、由 nginx 直接发文件（不起进程）。
支持类型：**Python / Node.js / 静态站点 / 通用**。

### 通用流程

1. 选代码来源：Git 仓库（可指定分支、子目录、浅克隆深度）或直接使用站点已有目录。
2. 填**构建命令**（可选）：部署时先执行，如 `npm run build`、`go build -o bin/app .`、`cargo build --release`。
3. 填**启动命令 / 入口**：运行时如何拉起进程。
4. 应用需监听 **`PORT` 环境变量**：面板会自动分配端口并注入 `PORT=xxxx`，nginx 反代打到 `127.0.0.1:PORT`。

### 静态站点：没有进程，也就没有启停与自启

纯 HTML，或 VitePress / Vite / Hugo 这类**构建一次产出静态文件**的站点，选「静态站点」。它和另外三种
类型的根本区别是：**产物由 nginx 直接发文件，面板不托管任何进程**。因此部署向导里这几项对它没有意义，
会直接不显示：端口、启动命令、开机自启；应用列表里也不提供启动 / 停止 / 重启，状态列显示「静态文件」，
更新内容走「重新部署」（重新构建并切换产物目录）。

静态站点只需要两个信息：

| 字段     | 作用                                                             |
| -------- | ---------------------------------------------------------------- |
| 构建命令 | 产出静态文件，如 `npm run build`、`docs:build`；纯 HTML 可留空   |
| 产物目录 | 构建后作为站点 web_root 的目录；留空则自动找 `dist` / `build` / `public` / `_site` / `out` |

「环境变量」对静态站点**只在构建期生效**（`VITE_*`、`NODE_ENV`、`BASE_URL` 这类构建期变量），
运行时没有进程可读它。

### 依赖安装

打开「安装依赖」后，面板按**仓库里写了什么**决定用哪个管理器，而不是写死 npm：

| 依据（自上而下，先命中先用）  | 执行                                              |
| ----------------------------- | ------------------------------------------------- |
| `package.json` 的 `packageManager` | 按声明用 npm / pnpm / yarn / bun（冻结安装）     |
| `bun.lock` / `bun.lockb`      | `bun install --frozen-lockfile`                   |
| `pnpm-lock.yaml`              | `pnpm install --frozen-lockfile`                  |
| `yarn.lock`                   | v1：`yarn install --frozen-lockfile`；berry(v2+)：`yarn install --immutable` |
| `package-lock.json`           | `npm ci`                                          |
| 只有 `package.json`           | `npm install`                                     |

Python 侧依次认：`requirements.txt`（`pip install -r`，装了 uv 就走 `uv pip`）→ `uv.lock`（`uv sync`）
→ `pyproject.toml`（`uv pip install -r pyproject.toml`）。

- 判出来的管理器**机器上没装**时退回 npm，并在部署日志里写清原因和补救办法
  （管理员执行 `corepack enable pnpm`，或用下面的自定义命令）。
- 静态站点走同一套：以前只有 `yarn.lock` 的仓库跑 `npm ci` 会直接失败（`npm ci` 要求
  package-lock.json），现在按锁文件选管理器。
- monorepo、换源、只装生产依赖、清单文件名不是 `requirements.txt` 这类项目差异，填
  **自定义依赖命令**：填了就照办（等同打开开关），例如 `pnpm install --prod`、
  `npx yarn install --frozen-lockfile`、`pip install -i https://mirrors.aliyun.com/pypi/simple/ -r requirements-prod.txt`。
- 依赖命令与构建命令一样以**站点用户**身份在工作目录执行，PATH 里已并入常见工具链目录。
- 表单里的**环境变量**会注入依赖安装与构建命令（私有源 token、`NODE_ENV` 这类装包 / 构建期变量），
  常驻进程另外还能在运行时读到；`HOME` / `PATH` 等平台占用的名字会被忽略。

### 编译型应用（Go / Rust / Java 等）：选「通用」

编译型语言不单列类型。面板对它们只需要知道两件事——**怎么编译**、**产物在哪**，
正好就是「构建命令」和「启动命令」这两个框：

| 语言   | 构建命令                  | 启动命令                     |
| ------ | ------------------------- | ---------------------------- |
| Go     | `go build -o bin/app .`   | `./bin/app`                  |
| Rust   | `cargo build --release`   | `./target/release/app`       |
| Java   | 留空（在外部打包）        | `java -jar app.jar`          |

- 构建命令以站点用户身份执行，面板会把常见工具链目录并进 PATH：`/usr/local/bin`、
  `/usr/local/go/bin`、`~/.cargo/bin`、`~/go/bin`、`~/.local/bin`（只拼真实存在的目录）。
  工具链装在别处时不用改面板，把路径写进命令本身即可：`PATH=/opt/go/bin:$PATH go build -o bin/app .`。
- **运行时是工作目录下的原生二进制**，不再需要工具链；相对启动命令按 systemd 的
  `WorkingDirectory` 解析，写 `./bin/app` 就行。
- 依赖预取不用单独开关：`go build` / `cargo build` 自己会拉，需要单独预取就把
  `go mod download` / `cargo fetch` 写在构建命令前面。
- 这与 Python / Node 不同——后两者由平台用 uv / fnm 自动安装多版本，编译型语言用哪个版本
  取决于服务器装了哪个，由管理员自行安装。
- 应用必须读取 `PORT` 环境变量并绑定 `127.0.0.1`（与 Python / Node 约定一致）。
- 工具链由管理员自行安装。**推荐装到 `/usr/local/bin`**（系统级、全局可读），这样所有站点用户
  （部署以站点归属的 unix 用户运行，非 root）都能用到。rustup 默认把工具链装到 `~/.cargo/bin`
  （仅当前用户），需要软链到全局：

  ```bash
  # Rust：rustup 默认装在 /root/.cargo，软链到全局
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
  ln -s /root/.cargo/bin/cargo  /usr/local/bin/cargo
  ln -s /root/.cargo/bin/rustc  /usr/local/bin/rustc
  ln -s /root/.cargo/bin/rustup /usr/local/bin/rustup

  # Go：官方包默认在 /usr/local/go，软链 bin 到全局
  ln -s /usr/local/go/bin/go /usr/local/bin/go
  ```

- 注意：Rust release 构建较慢（视机器而定）；Go（CGO）/ Rust 链接阶段需要 `cc` 等 C 工具链；
  备份站点时建议排除 `target/` 目录。

### 通用部署（自定义命令 / 上传 jar）

「通用」类型不猜任何东西：构建命令与**启动命令**都由你写，平台只负责把它托管成 systemd 服务并反代。
适合上传的 `jar` 包、编译型语言（见上一节）、或任何解释器 / 语言（只要你把运行所需文件放进工作目录）。

- 应用类型选「通用」；**启动命令必填**，例如 `java -jar app.jar`、或任意可执行脚本 / 解释器命令。
- 代码来源选「站点已有目录」：先用**文件管理**把 `app.jar` / 脚本传到该站点目录，再把工作目录指向它（而不是 Git 仓库）。
- 构建命令（可选）：部署时先跑，例如 `unzip app.zip`、`chmod +x bin/app`，留空则不构建。
- 同样要读取 **`PORT` 环境变量**并绑定 `127.0.0.1`（与 Python / Node 约定一致），否则反代不通。
- 注意：启动命令以**站点用户**身份执行，需保证该用户对工作目录与产物有读 / 执行权限。

> 通用部署权限面比 Python / Node 更广（可执行任意命令），默认**不开放**：需在套餐里勾选「通用」类型，由管理员放行。

### 套餐能力控制

应用管理的总开关是套餐里的「允许应用管理」；**允许部署的类型**在套餐中勾选
（Python / Node.js / 静态站点 / 通用），留空 = 不限制（允许全部已支持类型）。

此外，应用管理拆出了**独立权限点**（`app:view` 查看 / `app:deploy` 部署 / `app:manage` 启停重启 / `app:delete` 删除），
默认授予内置「普通用户」角色；管理员可在「系统 → 角色权限」里按角色细分，
例如允许某角色改站点配置但禁止其部署应用、或仅允许查看应用而不允许删除。

## 反馈

遇到问题请收集 `data/zap.log` 与浏览器 Network 截图，发到 issue tracker。
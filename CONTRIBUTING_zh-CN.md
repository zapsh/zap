# 参与贡献 / 开发文档

本文覆盖从搭建 fork 到提交 PR 的完整流程：仓库结构、分支模型、本地运行、代码检查、发布打包。

在线版见 [参与贡献](./docs/guide/contributing.md)，本地起服务细节见 [本地开发](./docs/guide/development.md)。

## 1. 仓库结构

Rust workspace（根 `Cargo.toml`）：

| Crate | 作用 |
| --- | --- |
| `zapd` | 主服务：面板后端 + REST API，通过 `rust-embed` 内嵌 `web/dist` |
| `zapexec` | root 特权守护进程（unix socket `data/run/sock/exec.sock`） |
| `zapctl` | 命令行工具 |
| `zapupgrade` | 系统升级器 |
| `zap-proto` / `zap-crypto` / `zap-platform` | 公共协议 / 加密 / 平台抽象 |

前端 `web/`：Vue 3 + Vite + Element Plus + Pinia。
脚本：`pr.sh`（fork 分支开发与 PR 流程）、`rundev.sh`（本地开发）、`release.sh`（版本发布）、`build.sh`（发布打包）、`scripts/`（install / uninstall / systemd / offline-pack）。

## 2. 仓库模型

| 远程 | 地址 | 用途 |
| --- | --- | --- |
| `origin` | `git@github.com:<你的用户名>/zap.git` | 你的 fork，日常推送 |
| `upstream` | `git@github.com:zapsh/zap.git` | 官方主库，只拉取 |

```bash
git clone git@github.com:<你的用户名>/zap.git
cd zap
git remote add upstream git@github.com:zapsh/zap.git
git fetch --tags upstream
```

> `main` 建议跟踪 `upstream/main`，这样 `git pull` 就是同步主库，推送时显式写 `git push origin main`。
> 若跟踪的是 `origin/main`，同步必须显式写 `git pull --tags upstream main` —— 裸 `git pull` 只会拉自己的 fork。

## 3. 分支模型

- **`main` 只做上游镜像**：不写代码、不直接提交。
- 一个改动一个分支（`feature/xxx` / `fix/xxx`），从最新的 `upstream/main` 切出。
- 分支推到 `origin`，通过 PR 合入 `upstream`，合并后删除。

## 4. 日常开发流程

### 4.1 推荐：用 `pr.sh` 一键走完 fork 开发流程

`pr.sh` 是 fork 专用的分支开发工具，把「同步上游 → 开分支 → 提交/rebase → 推 fork → 开 PR 到主库 → 合并后清理」串成 4 条命令。它只做 git 分支操作，**不改版本号、不打 tag**（发布走 `release.sh`）。

#### 第 0 步：一次性准备

```bash
# 克隆自己的 fork（已克隆可跳过）
git clone git@github.com:<你的用户名>/zap.git
cd zap

# 添加官方主库为 upstream（pr.sh 首次运行时也会自动按 origin 协议补上）
git remote add upstream git@github.com:zapsh/zap.git
git fetch --tags upstream

# 建议让 main 跟踪 upstream/main
git branch --set-upstream-to=upstream/main main

# 推荐安装 GitHub CLI 并登录：--finish 可自动开 PR（不装也可，会给出手动链接）
# 安装见 https://cli.github.com/
gh auth login
```

`pr.sh` 从 `origin` 自动解析你的 fork 用户名（如 `bufw/zap`），PR 始终朝向官方主库 `zapsh/zap`。可用环境变量 `BASE_BRANCH`（默认 `main`）、`UPSTREAM_REPO`（默认 `zapsh/zap`）覆盖。`./pr.sh --help` 查看用法。

#### 第 1 步：同步上游并开分支

```bash
./pr.sh --sync                    # 仅同步：upstream/main -> 本地 main -> 推到 fork（可选，--start 内部已做）
./pr.sh --start feat/xxx          # 从最新 upstream/main 创建并切换到开发分支
```

`--start` 会先 `fetch upstream`、快进本地 `main`、把最新 `main` 推到你的 fork，再 `checkout -b <分支名>`，保证分支基于官方最新代码。**分支名必填**，建议 `feat/xxx`、`fix/xxx`、`docs/xxx` 风格。

> 若工作区有未提交改动，会随切换带到新分支；若本地 `main` 有自己误提交的 commit 导致与 upstream 分叉，`--sync`/`--start` 会报 ff-only 失败，按 4.2 节处理。

#### 第 2 步：开发 + 提交前检查

```bash
# 编码... 然后按第 6 节跑检查
./rundev.sh --check
```

#### 第 3 步：提交、推送并开 PR

```bash
./pr.sh --finish "feat: xxx"
```

这一条命令依次完成：

1. 把**所有**未提交改动（含新增文件）一起 `git add -A` 并提交，提交信息取参数（不传且终端交互时会询问；工作区干净时无需传）。
2. `fetch upstream`，若官方 `main` 有新提交则自动 `rebase upstream/main`，避免 PR 落后产生冲突（冲突时解决后 `git rebase --continue`，再重跑 `--finish`）。
3. `git push -u --force-with-lease origin <分支名>` 推到你的 fork。
4. 已登录 `gh` 时自动执行 `gh pr create --repo zapsh/zap --base main --head <你的用户名>:<分支名> --fill` 开 PR；未安装/未登录 `gh` 时打印手动链接：

   ```
   https://github.com/zapsh/zap/compare/main...<你的用户名>:<分支名>
   ```
   打开后确认 Base 为 `zapsh/zap` 的 `main`、Compare 为你的 fork 分支，提交即可。

> PR 开着期间上游又前进了，用 rebase 同步（不要 merge）：
> ```bash
> git fetch upstream
> git rebase upstream/main
> git push --force-with-lease origin feat/xxx
> ```

#### 第 3 步补充：PR 提交后微修（`--amend`）

PR 已提交、评审中需要改一两行或补个文件时，不必新建 commit，用 `--amend` 把改动并入**最后一个 commit** 并强推，PR 会自动更新：

```bash
./pr.sh --amend                  # 并入上一个 commit，保留原提交信息
./pr.sh --amend "fix: 处理评审意见"  # 并入上一个 commit，同时改提交信息
```

- 会把工作区所有改动（含新增文件）一起并入；工作区干净时若带消息，则只改提交信息。
- 用 `git push --force-with-lease` 强推：远端分支若被他人更新会拒绝覆盖，避免误伤。
- **PR 一旦合并，`--amend` 会自动拒绝**（通过 `gh` 查 PR 状态，或检测提交是否已进 `upstream/main`），避免微修落到已关闭的 PR 上变成僵尸分支；此时应 `./pr.sh --start <branch>` 开新分支。
- 若分支有多个 commit，`--amend` 只改最后一个（HEAD）；要改更早的提交需手动 `git rebase -i`。

#### 第 4 步：PR 合并后收尾

```bash
./pr.sh --land
```

回到已合并的开发分支目录执行：切回 `main` → 同步 `upstream/main` 并推到 fork → 删除本地分支与 fork 上的远端分支（squash 合并也能正确处理）。完成后即可 `./pr.sh --start <新分支>` 开始下一个任务。

### 4.2 手动 git 流程（等价命令）

```bash
# ① 开工前同步上游
git checkout main
git pull --tags upstream main
git push origin main

# ② 开分支
git checkout -b feature/xxx

# ③ 开发提交
git add -A && git commit -m "feat: xxx"

# ④ 推送并开 PR（bufw/zap → zapsh/zap）
git push -u origin feature/xxx

# ⑤ PR 未合、上游又更新了：rebase 而不是 merge
git fetch upstream
git rebase upstream/main
git push --force-with-lease origin feature/xxx
```

误提交到 `main`：`git reset --soft HEAD~1` 保留改动（再 `git stash` + 切分支），`--hard` 丢弃。提交不会真丢，`git reflog` 里能捞回来。

## 5. 本地运行

```bash
./rundev.sh                # 构建前端 + 后端，启动 zapexec(root) + zapd
./rundev.sh --skip-web     # 跳过前端构建（只改 Rust）
./rundev.sh --skip-build   # 跳过 cargo build（只改前端）
./rundev.sh --release      # release 构建
./rundev.sh --reset-db     # 删库重建（改了表结构时）
./rundev.sh --check        # 只跑 fmt + clippy，不构建不启动
./rundev.sh --fmt          # 只自动格式化
./rundev.sh --clippy-fix   # 只自动修 clippy 告警
./rundev.sh --check-code   # 构建流程内跑 fmt + clippy
./rundev.sh --admin-user zapops --admin-pass secret
```

- 地址 `https://127.0.0.1:2663`（自签证书），默认管理员 `admin / 123456`，**仅在首次建库时生效**。
- 开发配置首次运行生成在 `data/run/zap.dev.yaml`。
- `zapexec` 需要 root，脚本用 `sudo` 启动；`Ctrl+C` 停止全部服务。
- `ZAP_PATH` 必须指向仓库根目录（脚本已注入），否则 `zapd` 与 `zapexec` 数据目录错位，典型症状是插件日志流报「非法日志路径」。

前端单独开发：

```bash
cd web
npm install          # 首次
npm run dev          # vite 热更新
npm run type-check   # vue-tsc 类型检查
npm run format       # prettier
npm run build:prod   # 生产构建 -> web/dist
```

## 6. 提交前必跑

```bash
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cd web && npm run type-check
```

或 `./rundev.sh --check`。

## 7. 提交规范

- 系统级变更一律通过 `zapexec` 白名单动词实现，**不要新增任意 shell 执行入口**。
- 前端改动同步更新 `web/src/i18n/locales/` 下的 `zh-CN.ts` 与 `en-US.ts`（缺 key 编译失败）。
- 文档改动中英双语同步（`docs/` 与根目录 `*_zh-CN.md` / `.md`）。

## 8. 发布打包

```bash
export COS_ID=xxx COS_KEY=xxx
./build.sh
```

**必须先构建前端再 `cargo build`**（`rust-embed` 会把 `web/dist` 编进二进制），否则页脚 / 系统更新页版本会落后一个发布。版本号取自根 `Cargo.toml` 的 `[workspace.package].version`，产物 `dist/zap-v<version>-linux-<arch>.tar.gz`。

## 9. 速查表

| 场景 | 命令 |
| --- | --- |
| 同步上游（推荐） | `./pr.sh --sync` |
| 开功能分支（推荐） | `./pr.sh --start feat/xxx` |
| 提交 + 推送 + 开 PR（推荐） | `./pr.sh --finish "feat: xxx"` |
| PR 微修并入上个 commit（推荐） | `./pr.sh --amend ["msg"]` |
| PR 合并后收尾（推荐） | `./pr.sh --land` |
| 同步上游（手动） | `git checkout main && git pull --tags upstream main && git push origin main` |
| 开功能分支（手动） | `git checkout -b feature/xxx` |
| 同步 PR 分支 | `git fetch upstream && git rebase upstream/main` |
| 起服务 | `./rundev.sh` |
| 只改前端 | `./rundev.sh --skip-build` + `cd web && npm run dev` |
| 只改 Rust | `./rundev.sh --skip-web` |
| 库坏了 | `./rundev.sh --reset-db` |
| 提交前检查 | `./rundev.sh --check` |
| 撤销误提交 | `git reset --soft HEAD~1` |
| 找回丢失提交 | `git reflog` → `git cherry-pick <sha>` |
| fork 历史被上游重写 | `git push --force-with-lease origin main` |

## 10. 许可

ZAP 采用 [AGPL-3.0](./LICENSE) 许可。提交 PR 即视为同意以相同许可授权你的贡献。

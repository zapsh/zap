# Contributing / Development Guide

Everything from setting up a fork to opening a PR: repository layout, branch model, running locally, checks and release packaging.

Online version: [Contributing](./docs/en/guide/contributing.md); running the stack: [Local Development](./docs/en/guide/development.md).

## 1. Repository Layout

Rust workspace (root `Cargo.toml`):

| Crate | Purpose |
| --- | --- |
| `zapd` | Main service: panel backend + REST API, embeds `web/dist` via `rust-embed` |
| `zapexec` | Root-privileged daemon (unix socket `data/run/sock/exec.sock`) |
| `zapctl` | CLI tool |
| `zapupgrade` | System upgrader |
| `zap-proto` / `zap-crypto` / `zap-platform` | Shared protocol / crypto / platform layer |

Frontend `web/`: Vue 3 + Vite + Element Plus + Pinia.
Scripts: `pr.sh` (fork branch & PR workflow), `rundev.sh` (local development), `release.sh` (version release), `build.sh` (release packaging), `scripts/` (install / uninstall / systemd / offline-pack).

## 2. Repository Model

| Remote | URL | Purpose |
| --- | --- | --- |
| `origin` | `git@github.com:<your-user>/zap.git` | Your fork — push here |
| `upstream` | `git@github.com:zapsh/zap.git` | Official repository — pull only |

```bash
git clone git@github.com:<your-user>/zap.git
cd zap
git remote add upstream git@github.com:zapsh/zap.git
git fetch --tags upstream
```

> Tracking `upstream/main` on `main` is recommended: `git pull` then means "sync with the official repo", and you push explicitly with `git push origin main`.
> If `main` tracks `origin/main`, syncing must be explicit: `git pull --tags upstream main`. A bare `git pull` only fetches your own fork.

## 3. Branch Model

- **`main` is a mirror of upstream only** — never commit to it.
- One branch per change (`feature/xxx` / `fix/xxx`), cut from the latest `upstream/main`.
- Push the branch to `origin`, merge upstream through a PR, delete the branch afterwards.

## 4. Day-to-Day Workflow

### 4.1 Recommended: one-command fork workflow with `pr.sh`

`pr.sh` is a fork-specific branch tool that chains "sync upstream → create branch → commit/rebase → push fork → open PR against upstream → clean up after merge" into 4 commands. It only performs git branch operations — **it never changes version numbers or creates tags** (releases use `release.sh`).

#### Step 0: One-time setup

```bash
# Clone your fork (skip if already cloned)
git clone git@github.com:<your-user>/zap.git
cd zap

# Add the official repo as upstream (pr.sh also adds it automatically on first run,
# matching origin's protocol)
git remote add upstream git@github.com:zapsh/zap.git
git fetch --tags upstream

# Recommended: make main track upstream/main
git branch --set-upstream-to=upstream/main main

# Recommended: install GitHub CLI and log in so --finish can open the PR automatically
# (optional — without it you get a manual PR link)
# See https://cli.github.com/
gh auth login
```

`pr.sh` infers your fork owner from `origin` (e.g. `bufw/zap`) and always targets the official repo `zapsh/zap` for PRs. Override with env vars `BASE_BRANCH` (default `main`) and `UPSTREAM_REPO` (default `zapsh/zap`). Run `./pr.sh --help` for usage.

#### Step 1: Sync upstream and create a branch

```bash
./pr.sh --sync                    # sync only: upstream/main -> local main -> push to fork (optional; --start does this)
./pr.sh --start feat/xxx          # create and switch to a branch from the latest upstream/main
```

`--start` fetches `upstream`, fast-forwards local `main`, pushes the latest `main` to your fork, then runs `checkout -b <branch>`, so your branch is based on the latest official code. **The branch name is required**; `feat/xxx`, `fix/xxx`, `docs/xxx` are recommended.

> Uncommitted changes are carried over to the new branch. If local `main` has your own commits that diverged from upstream, `--sync`/`--start` fails with a ff-only error — see section 4.2.

#### Step 2: Develop + run checks

```bash
# code... then run the checks from section 6
./rundev.sh --check
```

#### Step 3: Commit, push, and open a PR

```bash
./pr.sh --finish "feat: xxx"
```

This single command does the following in order:

1. Stages and commits **all** uncommitted changes (including new files) with the given message (if omitted on an interactive terminal, it prompts; if the tree is clean, no message is needed).
2. Fetches `upstream` and automatically `rebase upstream/main` if the official `main` has moved on, avoiding an outdated PR (on conflicts, resolve them, `git rebase --continue`, then re-run `--finish`).
3. Pushes to your fork with `git push -u --force-with-lease origin <branch>`.
4. With `gh` authenticated, runs `gh pr create --repo zapsh/zap --base main --head <your-user>:<branch> --fill` to open the PR; otherwise prints a manual link:

   ```
   https://github.com/zapsh/zap/compare/main...<your-user>:<branch>
   ```
   Open it, confirm Base is `zapsh/zap`'s `main` and Compare is your fork branch, then submit.

> If upstream advances while the PR is open, rebase (do not merge):
> ```bash
> git fetch upstream
> git rebase upstream/main
> git push --force-with-lease origin feat/xxx
> ```

#### Step 3 addendum: small fixes after the PR is opened (`--amend`)

When review calls for a one-line fix or a missing file, don't create a new commit — use `--amend` to fold the changes into the **last commit** and force-push; the open PR updates automatically:

```bash
./pr.sh --amend                       # fold into last commit, keep original message
./pr.sh --amend "fix: address review"  # fold into last commit and change the message
```

- Stages all working-tree changes (including new files). With a clean tree and a message given, only the commit message is updated.
- Force-pushes with `git push --force-with-lease`, which refuses to overwrite if someone else updated the remote branch.
- **Once the PR is merged, `--amend` refuses to run** (checks PR state via `gh`, or whether the commits are already in `upstream/main`), preventing stray commits on a closed PR — start a new branch with `./pr.sh --start <branch>` instead.
- If the branch has multiple commits, `--amend` only rewrites the last one (HEAD); for earlier commits use `git rebase -i` manually.

#### Step 4: Clean up after the PR is merged

```bash
./pr.sh --land
```

Run from the merged development branch directory: switches to `main`, syncs `upstream/main` and pushes to your fork, then deletes both the local branch and the remote branch on your fork (squash merges are handled too). You can then `./pr.sh --start <new-branch>` for the next task.

### 4.2 Manual git workflow (equivalent commands)

```bash
# 1. Sync with upstream before you start
git checkout main
git pull --tags upstream main
git push origin main

# 2. Create a branch
git checkout -b feature/xxx

# 3. Develop and commit
git add -A && git commit -m "feat: xxx"

# 4. Push and open a PR (bufw/zap -> zapsh/zap)
git push -u origin feature/xxx

# 5. Upstream moved while the PR is open: rebase, don't merge
git fetch upstream
git rebase upstream/main
git push --force-with-lease origin feature/xxx
```

Committed to `main` by mistake? `git reset --soft HEAD~1` keeps the changes (then `git stash` and switch branches), `--hard` discards them. Nothing is really lost — `git reflog` will find it.

## 5. Running Locally

```bash
./rundev.sh                # Build frontend + backend, start zapexec (root) + zapd
./rundev.sh --skip-web     # Skip the frontend build (Rust-only work)
./rundev.sh --skip-build   # Skip cargo build (frontend-only work)
./rundev.sh --release      # Release build
./rundev.sh --reset-db     # Delete and recreate the dev database
./rundev.sh --check        # fmt + clippy only, no build, no services
./rundev.sh --fmt          # Auto-format and exit
./rundev.sh --clippy-fix   # Auto-fix clippy warnings and exit
./rundev.sh --check-code   # Run fmt + clippy inside the build flow
./rundev.sh --admin-user zapops --admin-pass secret
```

- Panel URL `https://127.0.0.1:2663` (self-signed cert); default admin `admin / 123456`, **only applied when the database is created for the first time**.
- The dev config is generated at `data/run/zap.dev.yaml` on first run.
- `zapexec` requires root and is started via `sudo`; `Ctrl+C` stops everything.
- `ZAP_PATH` must point at the repo root (already injected by the script), otherwise `zapd` and `zapexec` resolve different data directories — the classic symptom is plugin log streams failing with "invalid log path".

Frontend-only development:

```bash
cd web
npm install          # first time
npm run dev          # vite with HMR
npm run type-check   # vue-tsc
npm run format       # prettier
npm run build:prod   # production build -> web/dist
```

## 6. Checks Before Submitting

```bash
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cd web && npm run type-check
```

Or simply `./rundev.sh --check`.

## 7. Submission Rules

- System-level changes must go through `zapexec`'s whitelisted verbs — **never introduce an arbitrary shell execution entry point**.
- Frontend changes must update both `zh-CN.ts` and `en-US.ts` under `web/src/i18n/locales/` (missing keys fail the build).
- Documentation changes must be bilingual (`docs/` and the `*_zh-CN.md` / `.md` pairs in the repo root).

## 8. Release Packaging

```bash
export COS_ID=xxx COS_KEY=xxx
./build.sh
```

**The frontend must be built before `cargo build`** (`rust-embed` bakes `web/dist` into the binary), otherwise the version shown in the footer / system-update page lags one release behind. The version comes from `[workspace.package].version` in the root `Cargo.toml`; artifacts land in `dist/zap-v<version>-linux-<arch>.tar.gz`.

## 9. Cheat Sheet

| Task | Command |
| --- | --- |
| Sync with upstream (recommended) | `./pr.sh --sync` |
| Start a feature branch (recommended) | `./pr.sh --start feat/xxx` |
| Commit + push + open PR (recommended) | `./pr.sh --finish "feat: xxx"` |
| Fold small fixes into last commit (recommended) | `./pr.sh --amend ["msg"]` |
| Clean up after merge (recommended) | `./pr.sh --land` |
| Sync with upstream (manual) | `git checkout main && git pull --tags upstream main && git push origin main` |
| Start a feature branch (manual) | `git checkout -b feature/xxx` |
| Rebase an open PR branch | `git fetch upstream && git rebase upstream/main` |
| Run the stack | `./rundev.sh` |
| Frontend-only work | `./rundev.sh --skip-build` + `cd web && npm run dev` |
| Rust-only work | `./rundev.sh --skip-web` |
| Broken database | `./rundev.sh --reset-db` |
| Pre-submit checks | `./rundev.sh --check` |
| Undo a bad commit | `git reset --soft HEAD~1` |
| Recover a lost commit | `git reflog` → `git cherry-pick <sha>` |
| Upstream rewrote history | `git push --force-with-lease origin main` |

## 10. License

ZAP is licensed under [AGPL-3.0](./LICENSE). Submitting a PR means you agree to license your contribution under the same license.

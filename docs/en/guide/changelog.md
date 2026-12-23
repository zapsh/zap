---
title: Changelog
---

# Changelog

> Source document: `CHANGELOG.md` (repository root).  
> For the Chinese version see [更新日志](/guide/changelog).

## v1.8.8 (2026-12-21)

### Added

- Added **GitHub proxy template** under **System Settings → Download Source**. Blank means direct GitHub; `{URL}`, `{ENC}`, and `{PATH}` are supported. A bare proxy domain is auto-completed as a path-passthrough template.
- The proxy template now applies to fnm installation, system updates, and store source sync. Packages, `.sha256`, and `.sig` all use the same template; verification is unchanged.
- Store source sync now uses the GitHub proxy template; `{PATH}` also supports `codeload.github.com`.
- Cluster node process-snapshot empty state now shows the real failure reason (HTTP 403, expired token, missing endpoint, etc.) instead of always saying "requires an admin token".
- Download source page now documents the local directory format (`file:///opt/zap-pkg`) and shows full examples plus a live URL preview for all proxy placeholders.
- Improved Podman support: configurable `podman_socket` and `podman_rootless` (rootless sockets supported), status now returns `runtime` / `rootless` / `user_usable`, and `ZAP_CONTAINER_RUNTIME` can temporarily override settings.
- Compose project detection accepts both `com.docker.compose.project` and `io.podman.compose.project`.
- Installer supports `--install-runtime <none|docker|podman>` / `ZAP_INSTALL_RUNTIME`; Podman and podman-compose can be installed automatically with `podman.socket` enabled. Uninstaller adds `--purge-runtime`.
- Added `data/services/podman.yaml`; Podman configuration is now managed under Service Config → Podman via `/etc/containers/*.conf`.
- Added a Docker → Podman migration tool for images (`docker save` → `podman load`) and volumes (tar copy via busybox), with a panel entry point.
- Added per-user Podman rootless namespace setup via `POST /docker/user-ns/ensure`. All container requests from regular users now carry `owner_user`; `zapexec` routes them to the user's socket by uid, CLI calls receive `CONTAINER_HOST` / `XDG_RUNTIME_DIR`, and administrators keep using the global socket.
- Added a **Download Manager** icon to the file manager toolbar. Remote URLs are now downloaded as background tasks into the user's directory and keep running after logout; progress, logs, cancellation, and result files are available from the task panel.
- The file manager's **Compute size** button is now icon-only, with the label kept in the tooltip.

### Fixed

- Fixed terminal paste showing `^[[200~` / `^[[201~`; pasted text is now sent as plain text only.
- Fixed `zapupgrade` 404 on GitHub channel by including `/download/v<version>/` in release URLs.
- Fixed upgrade cancellation during download; cancel now stops the task immediately and marks it canceled.
- Upgrade downloads now abort after 10 minutes without progress, resume via `Range` after interruption, and retry up to 4 times.
- Small files (`.sha256`, `.sig`, `latest.txt`) now retry on transient network errors (EAGAIN, timeouts, 5xx); 404 and verification failures still fail immediately.
- Old upgrade tasks stuck at "cancel requested" are finalized after restart.
- Fixed frontend error when clearing the GitHub proxy template select.
- Improved download source page layout with per-line placeholder examples and clearer hints.
- Fixed `zapexec` reusing stale connections after switching container runtimes; clients are now cached per socket and reconnect automatically.
- Tightened container access for regular users to Podman rootless only; rootful Podman no longer exposes containers to them.
- Container status, build logs, and Compose errors are now runtime-neutral instead of always saying Docker.
- Nginx stream rules now detect OS-level port conflicts before save, avoiding failed reloads.

> Deployment note: rebuild and redeploy `zapd`, `zapexec`, `zapupgrade`, and the frontend. The `nodes` table will gain a `top_processes_error` column automatically.

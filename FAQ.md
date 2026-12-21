# Frequently Asked Questions (FAQ)

> Source document: `FAQ_zh-CN.md` (located at the root of the repository).
> Copied by `build.sh` to `data/www/html/FAQ_zh-CN.md`.
> The backend `GET /api/docs/faq?lang=zh-CN` is rendered into HTML and displayed.

## Q1: How to modify the port

- Modify the zap.yaml file
  ```yaml
  server:
  address: 0.0.0.0
  port: 2663
  # If set to 'zap', the backend access must include the prefix: https://<server>:port/zap; otherwise 404 error
  url_prefix: ""
  ```

## Q2: GitHub upgrade returns 404

Old `zapupgrade` builds an invalid URL:

```text
https://github.com/zapsh/zap/releases/zap-v1.8.3-linux-amd64.tar.gz
```

The correct URL must include the tag directory:

```text
https://github.com/zapsh/zap/releases/download/v1.8.3/zap-v1.8.3-linux-amd64.tar.gz
```

The source is fixed, but the binary on the server must be rebuilt and replaced:

```bash
cd /home/zap/code/zap
cargo build -p zapupgrade --release
sudo install -m 0755 target/release/zapupgrade /usr/local/zap/zapupgrade
```

## Q3: GitHub downloads are slow or the checksum file fails

Set **GitHub proxy template** under **System Settings → Download Source**. Blank means direct GitHub. Once set, it applies to fnm installation, system updates, and store source sync.

Supported placeholders:

```text
https://domain.com/{URL}         full original URL, inserted as-is (prefix proxy)
https://domain.com/?url={ENC}    URL-encoded address (query-string proxy)
https://domain.com/{PATH}        path without github.com / codeload.github.com (path-passthrough proxy)
```

A bare domain such as `https://gh.zap.dev` is auto-completed with `{PATH}`. The package, `.sha256`, and `.sig` all use the same template; verification is unchanged.

## Q4: Upgrade stuck downloading, cancel has no effect

Recent fixes:

- Downloads respond to cancel without waiting for the full package.
- No progress for 10 minutes aborts the upgrade.
- Interrupted downloads resume with `Range`, up to 4 retries.
- Old tasks stuck at "cancel requested" are finalized after restart.

Redeploy `zapd` if the old behavior persists.

## Q5: Local directory format for download source

Use an absolute path or `file://`; it is normalized on save:

```text
file:///opt/zap-pkg
```

The directory must exist on the panel host and keep the original package layout.

## Q6: Cluster node shows no process snapshot

The snapshot is collected by the controller using the **node API token** stored in node management to call the node Admin endpoint `/system/config/processes`; it does not depend on the controller's admin session.

Notes:

- "Take over this machine" does not issue or upgrade a node token.
- A successful "Test" does not store a token; you must click **Save**.
- The token must be issued by a node administrator and must not be expired or revoked.

The empty state now shows the real reason (HTTP 403, expired token, missing endpoint, etc.). Re-save the node with node admin credentials under **Cluster → Nodes → Edit**, then wait about 15 seconds.

## Q7: Terminal paste shows `^[[200~`

Those are bracketed-paste markers leaking into the command line. Recent terminals disable bracketed-paste wrapping and send plain text only. Rebuild and redeploy the frontend to apply.

## Q8: How do I choose Docker or Podman? Can regular users use containers?

Select `auto` / `docker` / `podman` under **System Settings → Runtime Environment → Container Runtime**. The environment variable `ZAP_CONTAINER_RUNTIME` can temporarily override it without changing panel settings.

- `auto`: prefer docker, fall back to podman.
- For Podman, set `podman_socket`:
  - rootful: `/run/podman/podman.sock`
  - rootless: `/run/user/<uid>/podman/podman.sock`
- Sockets under `/run/user/` are detected as rootless automatically; `podman_rootless` can also be enabled manually.

Regular users may use containers only with **Podman rootless**. Docker and rootful Podman run containers as root with no user isolation, so container access stays admin-only. Switching runtimes no longer requires restarting `zapexec`; the client reconnects using the new socket.

## Q9: Can the installer set up Podman automatically?

Yes:

```bash
sudo bash scripts/install.sh --install-runtime podman
sudo ZAP_INSTALL_RUNTIME=podman bash scripts/install.sh
```

`docker` works the same way; the default is `none` to preserve existing behavior. Uninstall does not remove system container runtimes by default. To remove them:

```bash
sudo bash scripts/uninstall.sh --purge-runtime
```

Podman configuration is managed under **Service Config → Podman** (`/etc/containers/*.conf`) instead of Docker's `daemon.json`.

## Q10: How do I migrate Docker images or volumes to Podman?

Open the container page and click **Migrate to Podman**, choose Images or Volumes, then enter one image reference or volume name per line. Images use `docker save` → `podman load`; volumes are copied via tar through a temporary busybox container. The same operation is available as `POST /docker/migrate`.

## Q11: How does a regular user get an isolated Podman namespace?

An administrator prepares it for the user:

```bash
curl -X POST https://<server>:2663/api/docker/user-ns/ensure \
  -H 'Authorization: Bearer <admin-token>' \
  -H 'Content-Type: application/json' \
  -d '{"user":"alice"}'
```

This writes per-user `containers.conf` / `storage.conf` under the user's home, prepares `/run/user/<uid>/podman/podman.sock`, and starts the rootless system service.

Once ready, every container request from that user carries `owner_user`; `zapexec` routes it to the user's own rootless socket by uid. Image builds, Compose, and other CLI calls also receive `CONTAINER_HOST` / `XDG_RUNTIME_DIR`. Administrators keep using the global socket configured in the panel. Container APIs reject regular users until this namespace is ready.

## Q12: What if a stream proxy port is already in use?

Creating or updating an Nginx stream rule now validates both:

- duplicate `listen_ip:port/protocol` rules in the panel database;
- actual OS-level listeners (TCP bind probe, and UDP for udp rules).

Conflicts return a specific error; stop the occupying service or choose another port.

## Q13: What is the Download Manager in the file manager? Does it work offline?

The download-manager icon in the toolbar opens the background download panel. Click **New download**, enter a remote URL (optionally a file name and destination directory; the default is `Downloads` under the home directory), and the server streams the file into that account's directory.

Downloads are registered in the shared task queue (`kind=download`) and **keep running after logout or after the browser tab is closed**. Sign in again to see progress and logs, cancel a task, or click **Open file** on a completed task to jump to its directory. Only public http/https URLs are allowed (redirects are revalidated hop by hop); internal addresses are rejected, and the destination is still constrained by the file-manager sandbox. Downloads unfinished when the panel process restarts are marked failed with an explanatory log entry and need to be submitted again.
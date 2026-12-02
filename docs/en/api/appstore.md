---
title: App Store
---

# App Store

> Install, run and inspect store apps and scripts

## GET `/appstore/store`

Store source status (ref / content digest / package count / channel)

```bash
curl -X GET "https://<host>/api/appstore/store" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/store/check`

Check the store for updates (query only; async task, returns `task_id`)

```bash
curl -X POST "https://<host>/api/appstore/store/check" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/store/sync`

Sync the store to the latest (download source archive → verify content digest → atomically swap into `official/`; async task, returns `task_id`)

```bash
curl -X POST "https://<host>/api/appstore/store/sync" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{"ref_name":"v1.2.3"}'   # optional; defaults to latest
```

## POST `/appstore/store/upload`

Upload a store source archive (`.tar.gz` / `.tgz` / `.zip`, multipart, ≤ 64 MiB; for offline / private distribution)

```bash
curl -X POST "https://<host>/api/appstore/store/upload" \
  -H "Authorization: Bearer <token>" \
  -F "file=@appstore-v1.2.3.tar.gz" \
  -F "ref=v1.2.3" \
  -F "digest=<optional content digest sha256>"
```

## GET `/appstore/packages`

List installable apps / packages

```bash
curl -X GET "https://<host>/api/appstore/packages" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/install`

Install an app

```bash
curl -X POST "https://<host>/api/appstore/install" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/uninstall`

Uninstall an app

```bash
curl -X POST "https://<host>/api/appstore/uninstall" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/upgrade`

Upgrade an app

```bash
curl -X POST "https://<host>/api/appstore/upgrade" \
  -H "Authorization: Bearer <token>"
```

## GET `/appstore/scripts/tree`

Script file tree

```bash
curl -X GET "https://<host>/api/appstore/scripts/tree" \
  -H "Authorization: Bearer <token>"
```

## GET `/appstore/script/read`

Read a script

```bash
curl -X GET "https://<host>/api/appstore/script/read" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/script/write`

Save a script

```bash
curl -X POST "https://<host>/api/appstore/script/write" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/script/run`

Run a script / install task

```bash
curl -X POST "https://<host>/api/appstore/script/run" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/script/stop`

Stop a running task

```bash
curl -X POST "https://<host>/api/appstore/script/stop" \
  -H "Authorization: Bearer <token>"
```

## GET `/appstore/runs`

Past runs

```bash
curl -X GET "https://<host>/api/appstore/runs" \
  -H "Authorization: Bearer <token>"
```

## GET `/appstore/log/{run_id}`

Run log

```bash
curl -X GET "https://<host>/api/appstore/log/{run_id}" \
  -H "Authorization: Bearer <token>"
```

## WS `/appstore/ws/{run_id}`

WebSocket live log stream

```bash
curl -X WS "https://<host>/api/appstore/ws/{run_id}" \
  -H "Authorization: Bearer <token>"
```


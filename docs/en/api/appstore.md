---
title: App Store
---

# App Store

> Install, run and inspect Git-sourced apps and scripts

## GET `/appstore/repos`

List Git repository sources

```bash
curl -X GET "https://<host>/api/appstore/repos" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/repos/add`

Add a repository source

```bash
curl -X POST "https://<host>/api/appstore/repos/add" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/repos/remove`

Remove a repository source

```bash
curl -X POST "https://<host>/api/appstore/repos/remove" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/repos/update`

Update a repository source

```bash
curl -X POST "https://<host>/api/appstore/repos/update" \
  -H "Authorization: Bearer <token>"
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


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

Check the store for updates (query only; async task, returns task_id)

```bash
curl -X POST "https://<host>/api/appstore/store/check" \
  -H "Authorization: Bearer <token>"
```

## POST `/appstore/store/sync`

Sync the store to the latest (download source archive → verify content digest → atomically swap into official/; async task, returns task_id)

```bash
curl -X POST "https://<host>/api/appstore/store/sync" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "ref_name": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| ref_name | string | No | Pin a ref / tag; empty uses the latest |

## POST `/appstore/store/upload`

Upload a store source archive (multipart, ≤ 64 MiB; for offline / private distribution)

```bash
curl -X POST "https://<host>/api/appstore/store/upload" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "file": "<file>",
     "ref": "<string>",
     "digest": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| file | file | Yes | Source archive: .tar.gz / .tgz / .zip |
| ref | string | No | Version label; empty becomes upload-&lt;timestamp&gt; |
| digest | string | No | Expected content digest (sha256); empty is computed and pinned from the unpacked tree |

## GET `/appstore/custom/tree`

Custom package tree (data/appstore/custom/, admin only)

```bash
curl -X GET "https://<host>/api/appstore/custom/tree" \
  -H "Authorization: Bearer <token>"
```

## GET `/appstore/custom/read`

Read a custom package file (text, up to 1 MiB)

```bash
curl -X GET "https://<host>/api/appstore/custom/read" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| path | string | Yes | File path relative to custom/ |

## POST `/appstore/custom/mkdir`

Create a folder inside the custom package tree

```bash
curl -X POST "https://<host>/api/appstore/custom/mkdir" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "path": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| path | string | Yes | Directory path relative to custom/ |

## POST `/appstore/custom/write`

Save a custom package file (.sh gets 755, everything else 644)

```bash
curl -X POST "https://<host>/api/appstore/custom/write" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "path": "<string>",
     "content": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| path | string | Yes | File path relative to custom/ |
| content | string | Yes | Full file content |

## POST `/appstore/custom/delete`

Delete a custom file or directory (the custom/ root is protected)

```bash
curl -X POST "https://<host>/api/appstore/custom/delete" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "path": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| path | string | Yes | Path relative to custom/ |

## POST `/appstore/custom/upload`

Upload a custom package archive (each package atomically swapped into custom/, overriding same-name packages)

```bash
curl -X POST "https://<host>/api/appstore/custom/upload" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "file": "<file>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| file | file | Yes | Source archive: .tar.gz / .tgz / .zip containing a &lt;category&gt;/&lt;name&gt;/app.yaml layout |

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


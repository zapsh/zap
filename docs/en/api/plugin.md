---
title: Plugins
---

# Plugins

> Install, uninstall, list and run Lua plugins; permission points plugin:view / run / install / uninstall

## GET `/plugin/list`

List plugins (all under the system-level $ZAP_PATH/plugins)

```bash
curl -X GET "https://<host>/api/plugin/list" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| slot | string | No | Filter by ui.placement slot, e.g. site.detail; empty returns everything |
| scope | string | No | Filter by run scope: site / system |

## GET `/plugin/ui`

Read the plugin's own HTML UI (rendered by the front end inside a sandboxed iframe)

```bash
curl -X GET "https://<host>/api/plugin/ui" \
  -H "Authorization: Bearer <token>"
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| name | string | Yes | Plugin name |
| level | string | No | user (default) / system |

## POST `/plugin/run`

Run a plugin (asynchronous plugins return task_id + log_path)

```bash
curl -X POST "https://<host>/api/plugin/run" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "name": "<string>",
     "action": "<string>",
     "site_id": "<number>",
     "options": "<object>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| name | string | Yes | Plugin name (directory name) |
| action | string | No | Action key from manifest.actions, defaults to run |
| site_id | number | No | Required for scope=site plugins; used to resolve the site root and Linux account |
| options | object | No | Run options, keyed by the name entries in manifest.options |

## POST `/plugin/install`

Install an uploaded plugin package (multipart: level / force / name / file)

```bash
curl -X POST "https://<host>/api/plugin/install" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "level": "<string>",
     "force": "<string>",
     "name": "<string>",
     "file": "<file>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| level | string | No | user (default, any logged-in user) / system (admin only) |
| force | string | No | Overwrite a plugin with the same name when true |
| name | string | No | Plugin name; falls back to the manifest name when empty |
| file | file | Yes | Plugin package: .zip / .tar.gz / .tgz / .tar |

## POST `/plugin/install-git`

Install a plugin from a Git repository

```bash
curl -X POST "https://<host>/api/plugin/install-git" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "url": "<string>",
     "level": "<string>",
     "git_ref": "<string>",
     "name": "<string>",
     "force": "<bool>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| url | string | Yes | Repository URL: http(s):// / ssh:// / git@ |
| level | string | No | user (default) / system (admin only) |
| git_ref | string | No | Branch / tag; empty uses the default branch |
| name | string | No | Plugin name; falls back to the manifest name when empty |
| force | bool | No | Overwrite a plugin with the same name |

## POST `/plugin/uninstall`

Uninstall a plugin (removes the whole plugin directory)

```bash
curl -X POST "https://<host>/api/plugin/uninstall" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "name": "<string>",
     "level": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| name | string | Yes | Plugin name |
| level | string | No | user (default) / system (admin only) |

## GET `/plugin/watch`

Asynchronous plugin log stream (SSE, ?token=&log_path=)

```bash
curl -X GET "https://<host>/api/plugin/watch" \
  -H "Authorization: Bearer <token>"
```

## POST `/plugin/cancel`

Cancel a running asynchronous plugin (writes a cancellation sentinel file)

```bash
curl -X POST "https://<host>/api/plugin/cancel" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "token": "<string>",
     "task_id": "<string>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| token | string | Yes | JWT (EventSource cannot set custom headers, so it goes in the query) |
| task_id | string | Yes | The task_id returned by plugin/run |


---
title: Development (API Tokens)
---

# Development (API Tokens)

> These endpoints are the data source of this page

## GET `/dev/api-token/list`

List the current account's API tokens (prefix only, never the full value)

```bash
curl -X GET "https://<host>/api/dev/api-token/list" \
  -H "Authorization: Bearer <token>"
```

## POST `/dev/api-token/create`

Create an API token; the full value is returned once, in the creation response

```bash
curl -X POST "https://<host>/api/dev/api-token/create" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "name": "<string>",
     "expire_days": "<int>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| name | string | No | Display name |
| expire_days | int | No | Validity in days; omitted or 0 means it never expires |

## POST `/dev/api-token/update`

Change the remark or the enabled state

```bash
curl -X POST "https://<host>/api/dev/api-token/update" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "id": "<int>",
     "name": "<string>",
     "status": "<int>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Token ID |
| name | string | No | New remark |
| status | int | No | 1 enables, 0 disables |

## POST `/dev/api-token/delete`

Revoke (delete) an API token

```bash
curl -X POST "https://<host>/api/dev/api-token/delete" \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
     "id": "<int>"
   }'
```

| Parameter | Type | Required | Description |
| --- | --- | :-: | --- |
| id | int | Yes | Token ID |

## GET `/dev/api-docs`

API documentation data (this very page)

```bash
curl -X GET "https://<host>/api/dev/api-docs" \
  -H "Authorization: Bearer <token>"
```

